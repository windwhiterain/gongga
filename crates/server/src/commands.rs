//! The command surface: catalog and dispatch.
//! See `docs/notes/server-commands.md`.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use protocol::{
    Args, CommandSpec, CommandTarget, CompletionSource, Event, LogLevel, REPLAY_TURN,
    ResponseEvent, ResponsePart, ToolAnswerEvent, ToolStream, TurnOutcome,
};
use serde_json::json;

use tokio_util::sync::CancellationToken;

use crate::agent::Agent;
use crate::bus::EventBus;
use crate::session::{SessionHandle, SessionManager};
use crate::store::{Dream, Kind, MessageRow, PendingTask, Store, ToolResultRender, Transcript};

/// How long `cancel` waits before pulling the plug, so the acknowledgement
/// still reaches whoever asked for it.
const SHUTDOWN_NOTICE: Duration = Duration::from_millis(250);

/// How long one command may run before the harness calls it a bug.
///
/// # Invariant
///
/// SPEC `## Server Cmd`: running out of this clock is a harness bug, never a refusal of
/// the call. The number is `CALL_TIMEOUT_MS`, which no caller reads or is told. It exists
/// because a command that waits on a mechanism used to hold its caller for as long as the
/// mechanism did.
const COMMAND_TIMEOUT: Duration = Duration::from_millis(crate::config::CALL_TIMEOUT_MS);

/// The commands whose own argument is the clock, and that are therefore not cut here.
///
/// # Invariant
///
/// `input_channel` waits as its `wait` says; `cancel` is the stop itself.
/// A skill is bounded by the skill runner instead.
const OWN_CLOCK: &[&str] = &["input_channel", "cancel", "evolve"];

/// The required heartbeat notice from the content.
fn keepalive_notice() -> Option<String> {
    crate::prompts::shared()
        .text(crate::prompts::KEEPALIVE_NOTICE)
        .filter(|text| !text.trim().is_empty())
}

#[derive(Clone)]
pub struct Dispatch {
    pub agent: Arc<Agent>,
    pub sessions: SessionManager,
    pub store: Store,
    pub bus: EventBus,
    /// What sessions asked to be told about, and the matcher that tells them.
    pub subscriptions: Arc<crate::subscriptions::Subscriptions>,
    /// The jobs scheduled to run commands at a wall-clock instant.
    pub schedules: Arc<crate::schedule::Schedules>,
    /// Commands registered by scripts, and the way to run one.
    pub scripts: Arc<crate::script::Scripts>,
    /// Commands the content declares: a skill's function, published under its own name.
    pub declared: Arc<crate::content_commands::ContentCommands>,
    /// The machine's LLM roster: what `set_session --model` is checked against.
    pub providers: crate::providers::Handle,
    /// Set as soon as cancellation starts, before the delayed socket shutdown.
    pub shutting_down: Arc<AtomicBool>,
    /// Pulled after the cancel acknowledgement has had a chance to leave.
    pub shutdown: CancellationToken,
}

/// Who asked for a command, as far as the server can tell.
///
/// # Invariant
///
/// One place answers "who": a log row about an act of the server's own takes its
/// words from here, so the same act asked two ways is told apart in the record.
/// A client names itself (`ClientInfo::label`) and says the session its shell was
/// in; a stop that never crossed the wire has no client to name, and says which
/// ask reached the process. See `docs/notes/server-commands.md`.
#[derive(Debug, Clone)]
pub enum Origin {
    /// A client asked: its label, its peer, the session it ran from and the program
    /// that started it, where those are known.
    Client {
        label: String,
        peer: SocketAddr,
        session: Option<String>,
        /// What started the client, as `name/pid`: the one fact a `cancel` row needs
        /// and the client's own pid cannot give.
        parent: Option<String>,
    },
    /// No client asked: a signal reached this process, or the process it follows ended.
    Signal { reason: String },
    /// A tool ran it, through the command layer.
    ///
    /// # Invariant
    ///
    /// What a person may do, a tool may: the `gongga` skill is that promise.
    /// `call_id` is the model call that invoked the command, when a model call did:
    /// a command that anchors on its calling row (a checkpoint) reads it here.
    Tool {
        session: String,
        call_id: Option<String>,
    },
}

impl Origin {
    /// The session the command was run from, when a shell ran it.
    ///
    /// # Invariant
    ///
    /// An empty name is no name: the Python client sends an unset
    /// `GONGGA_SESSION` as `""`, and the operator -- the caller that names no
    /// session -- is the one privilege the mode guard treats differently.
    pub fn session(&self) -> Option<&str> {
        match self {
            Origin::Client { session, .. } => {
                session.as_deref().filter(|name| !name.trim().is_empty())
            }
            Origin::Tool { session, .. } => Some(session.as_str()),
            Origin::Signal { .. } => None,
        }
    }

    /// The model call that invoked this command, when a tool ran it.
    pub fn call_id(&self) -> Option<&str> {
        match self {
            Origin::Tool { call_id, .. } => call_id.as_deref(),
            _ => None,
        }
    }

    /// Who asked, in the words a log row keeps for it.
    pub fn describe(&self) -> String {
        match self {
            Origin::Client {
                label,
                peer,
                session,
                parent,
                ..
            } => {
                let started = match parent.as_deref().map(str::trim) {
                    Some(parent) if !parent.is_empty() => format!(" (started by {parent})"),
                    _ => String::new(),
                };
                match session.as_deref().map(str::trim) {
                    Some(session) if !session.is_empty() => {
                        format!("{label} at {peer}, from session {session}{started}")
                    }
                    _ => format!("{label} at {peer}{started}"),
                }
            }
            Origin::Signal { reason } => reason.clone(),
            Origin::Tool { session, .. } => format!("a tool in session {session}"),
        }
    }
}

/// A durable turn plus the session slot reserved before any task is spawned.
struct TurnWork {
    session: crate::session::SessionHandle,
    tasks: Vec<i64>,
    epoch: u64,
    gate: tokio::sync::OwnedMutexGuard<()>,
}

/// Hands one durable turn to the agent.
///
/// # Invariant
///
/// A turn's survival is its pending row in the database, not an in-memory count:
/// `cancel` interrupts the turn and the process leaves without waiting for it, and
/// the next start resumes whatever the row still owes. See
/// `docs/notes/server-commands.md`.
fn spawn_turn(d: &Dispatch, work: TurnWork) {
    if d.shutting_down.load(Ordering::SeqCst) {
        // The turn's pending row stays in the database, so the next start owes it.
        return;
    }
    let agent = d.agent.clone();
    let sessions = d.sessions.clone();
    let bus = d.bus.clone();
    // The epilogue reads the session's current tuning: a turn may change it.
    let keepalive_d = Arc::new(d.clone());
    let keepalive_session = work.session.clone();
    tokio::spawn(async move {
        let session = work.session.clone();
        let (outcome, interrupted) = agent
            .run_turn(&work.session, work.tasks, work.epoch, work.gate)
            .await;
        // SPEC's card: what the worktree holds now that the turn is quiet, then the
        // row that moved.
        read_worktree_state(&keepalive_d, &session).await;
        publish_sessions(&keepalive_d);
        // What the turn queued behind itself is this turn's to finish, and the
        // gate is free here without being taken.
        if session.has_move() {
            if let Some(gate) = session.try_claim() {
                match sessions.apply_queued_move(&session).await {
                    Some(Ok(report)) => bus.publish(Event::Log {
                        index: None,
                        level: LogLevel::Info,
                        message: format!(
                            "{}: moved at the end of its turn, {} shell(s) ended",
                            session.name(),
                            report.ended
                        ),
                        session: None,
                    }),
                    Some(Err(e)) => bus.publish(Event::Log {
                        index: None,
                        level: LogLevel::Error,
                        message: format!("{}: the queued move failed: {e}", session.name()),
                        session: None,
                    }),
                    None => {}
                }
                drop(gate);
            }
        }
        // SPEC's Dreaming: a dream is disposable, and its true end discards it.
        if let Some(source_id) = keepalive_session.dream_of() {
            if outcome != TurnOutcome::Cancelled || interrupted {
                discard_dream(&keepalive_d, &keepalive_session).await;
                // The dream kept the source's cache warm; its end starts the
                // second countdown. A live dream owns the source's next fire.
                arm_source_after_dream(&keepalive_d, source_id);
                return;
            }
        }
        // SPEC's Goal owns the next turn while it runs, so it is asked first.
        if goal_after_turn(&keepalive_d, &keepalive_session, outcome, interrupted).await {
            return;
        }
        // Each turn schedules the next notice, so the chain has no last one.
        arm_keepalive(keepalive_d, keepalive_session);
    });
}

/// The generation a heartbeat's fire belongs to; `None` is generation 0.
fn keepalive_generation(d: &Dispatch, session: &SessionHandle) -> i64 {
    d.store
        .latest_checkpoint_id(session.id())
        .ok()
        .flatten()
        .unwrap_or(0)
}

/// Starts the source's second countdown, from the dream's true end.
///
/// # Invariant
///
/// The dream held the source's whole prefix, so the cache stayed warm for the
/// dream's whole life; the next window begins here, not at the dream's spawn.
/// Resolves by id because the dream may have been renamed while it ran. See
/// `docs/notes/server-dream.md`.
fn arm_source_after_dream(d: &Arc<Dispatch>, source_id: i64) {
    let Ok(Some(name)) = d.store.name_of_session(source_id) else {
        return;
    };
    let Ok(source) = d.sessions.get(&name) else {
        return;
    };
    arm_keepalive(d.clone(), source);
}

/// Arms the next heartbeat from the session's current tuning.
///
/// # Invariant
///
/// The timer fires only inside `[lower, upper)` of the cache window. No usage row moves
/// it, and a live dream owns the source's countdown. The session owns one cancellable
/// timer: a new turn, replacement, or deletion retires it. The notice is written only
/// under a claimed gate; a busy session drops it.
pub(crate) fn arm_keepalive(d: Arc<Dispatch>, session: SessionHandle) -> bool {
    if session.is_deleted() {
        return false;
    }
    let tuning = session.tuning();
    let muted = d
        .store
        .keepalive_handoff_at(session.id())
        .unwrap_or(None)
        .is_some();
    if !tuning.dream || muted || session.busy() || session.dream_of().is_some() {
        return false;
    }
    // A live dream owns the source's next countdown. Its true end arms it.
    if d.store
        .dreams_of(session.id())
        .is_ok_and(|dreams| !dreams.is_empty())
    {
        return false;
    }
    // The session's model, not the server's default: the TTL is the model's.
    let default_model = d.agent.config.now().model.model();
    let model = tuning.model.clone().unwrap_or(default_model);
    let tier = tuning.cache_tier.clone();
    let lower_ms = d.agent.cache_fire_after_ms(&model, tier.as_deref());
    let upper_ms = d.agent.cache_window_ms(&model, tier.as_deref());
    if lower_ms == 0 || upper_ms <= lower_ms {
        return false;
    }
    let armed_generation = keepalive_generation(&d, &session);
    let armed_turn = session.turn_epoch();
    let armed_mute = d.store.keepalive_handoff_at(session.id()).unwrap_or(None);
    // The timer is the timeline: it starts here, when the cache was last warmed, and no
    // usage row moves it.
    let armed_at = crate::store::now_millis();
    let Some((timer_generation, cancel)) = session.start_keepalive(armed_turn) else {
        return false;
    };
    tokio::spawn(async move {
        // A live dream owns the countdown: its requests keep the prefix hot, so the source
        // fires nothing.
        if d.store
            .dreams_of(session.id())
            .is_ok_and(|dreams| !dreams.is_empty())
        {
            session.finish_keepalive(timer_generation);
            return;
        }
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                session.finish_keepalive(timer_generation);
                return;
            }
            _ = tokio::time::sleep(Duration::from_millis(lower_ms)) => {}
        }
        session.finish_keepalive(timer_generation);
        if session.is_deleted() || cancel.is_cancelled() {
            return;
        }
        // A dream may have started during the wait, so the source owes no timer while one
        // lives, not even at wake.
        if d.store
            .dreams_of(session.id())
            .is_ok_and(|dreams| !dreams.is_empty())
        {
            return;
        }
        // Fire only inside the band: too early is a warm cache, too late a cold one.
        // Neither keeps the timer.
        let elapsed = crate::store::now_millis().saturating_sub(armed_at).max(0) as u64;
        if elapsed < lower_ms || elapsed >= upper_ms {
            return;
        }
        // Claim before the write: a busy session drops the notice, never an inbox row.
        let Some(gate) = session.try_claim() else {
            return;
        };
        if session.is_deleted()
            || cancel.is_cancelled()
            || session.turn_epoch() != armed_turn
            || !session.tuning().dream
            || d.store.keepalive_handoff_at(session.id()).unwrap_or(None) != armed_mute
            || keepalive_generation(&d, &session) != armed_generation
            || d.shutting_down.load(Ordering::SeqCst)
            || d.shutdown.is_cancelled()
        {
            return;
        }
        let Some(notice) = keepalive_notice() else {
            tracing::warn!(
                session = %session.name(),
                "the required keepalive notice template is missing"
            );
            return;
        };
        let message = match expand_message(d.as_ref(), &session, notice).await {
            Ok(message) => message.by_harness(),
            Err(e) => {
                tracing::warn!(
                    session = %session.name(), error = %e,
                    "the keepalive notice was not expanded"
                );
                return;
            }
        };
        if session.is_deleted() || cancel.is_cancelled() {
            return;
        }
        d.agent.log_event(
            Some(session.id()),
            "keepalive_notice",
            &json!({"generation": armed_generation}),
        );
        let said = turn_under_gate(
            d.as_ref(),
            session.clone(),
            session.name(),
            &message,
            None,
            gate,
        );
        if !said.ok {
            tracing::warn!(
                session = %session.name(), answer = %said.message,
                "the keepalive turn was not recorded"
            );
        }
    });
    true
}

/// Discards a dream whose turn truly ended, through the whole delete machinery.
async fn discard_dream(d: &Dispatch, session: &SessionHandle) {
    if session.is_deleted() {
        return;
    }
    let name = session.name().to_string();
    // On the source: the dream's own events are deleted with its row.
    d.agent
        .log_event(session.dream_of(), "dream_discard", &json!({"dream": name}));
    // A dream owns no worktree: the clone never copies one.
    let (was_busy, dropped) = prepare_delete(d, &name);
    let said = finish_delete(d, &name, was_busy, dropped, None).await;
    if !said.ok {
        tracing::warn!(session = %name, answer = %said.message, "the dream was not discarded");
    }
}

/// What makes a session owe a turn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Recovery {
    /// The inbox rows carry it.
    Inbox,
    /// SPEC's cancel flag.
    Canceled,
}

/// Claims one idle session; an inject-only recovery gets a durable turn row before
/// its inbox is delivered.
///
/// # Invariant
///
/// An `Inbox` claim acts on rows read after the gate is held, never on the sweep's
/// snapshot: a delivery or `finish_turn` may have removed them, and a turn started
/// for them would have nothing to read.
fn claim_recovery(
    d: &Dispatch,
    session: crate::session::SessionHandle,
    why: Recovery,
) -> Option<TurnWork> {
    let epoch = session.cancel_epoch();
    let gate = session.try_claim()?;
    if session.is_deleted() {
        return None;
    }
    let mut tasks: Vec<i64> = Vec::new();
    if why == Recovery::Inbox {
        let kept = match d.store.pending_tasks_of(session.name()) {
            Ok(kept) => kept,
            Err(e) => {
                tracing::warn!(
                    session = %session.name(), error = %e,
                    "could not read the pending work this claim would start"
                );
                return None;
            }
        };
        if !owes_a_turn(&kept) {
            return None;
        }
        tasks.extend(
            kept.iter()
                .filter(|task| task.kind == "turn")
                .map(|task| task.id),
        );
    }
    // SPEC: restart consumes the flag and continues -- this claim is that restart.
    if let Err(e) = d.store.record_stop(session.id(), false, None) {
        tracing::warn!(
            session = %session.name(), error = %e,
            "could not clear the flags this start continued"
        );
    }
    if tasks.is_empty() {
        match d
            .store
            .add_pending_task(session.name(), "turn", &json!({"session": session.name()}))
        {
            Ok(id) => tasks.push(id),
            Err(e) => {
                tracing::warn!(session = %session.name(), error = %e, "could not record recovered turn");
                return None;
            }
        }
    }
    Some(TurnWork {
        session,
        tasks,
        epoch,
        gate,
    })
}

/// The result of one command, sent back as a `cmd_result` event.
///
/// # Invariant
///
/// `events` go to the requesting connection before the result, and nowhere else:
/// they are the command's answer in the vocabulary every client already renders,
/// not a broadcast about it.
#[derive(Debug)]
pub struct Outcome {
    pub ok: bool,
    pub message: String,
    pub data: Option<serde_json::Value>,
    /// One JSON Pointer in the tool-facing `Result` to append below its JSON.
    pub unescape: Option<String>,
    /// The events this answer is made of, each with the number it was stored at.
    ///
    /// # Invariant
    ///
    /// A row that came off the store goes out with its own `index`, because a client
    /// that keeps the server's state must key the row by that number: a row sent
    /// without one can only be appended where it arrived, never placed. Only a row
    /// that is not stored yet -- the stream still being written -- goes out with
    /// `None`. See `SPEC.md`, "Client".
    pub events: Vec<(Option<u64>, Event)>,
}

impl Outcome {
    pub fn ok(message: impl Into<String>) -> Self {
        Self {
            ok: true,
            message: message.into(),
            data: None,
            unescape: None,
            events: Vec::new(),
        }
    }

    pub fn ok_with(message: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            ok: true,
            message: message.into(),
            data: Some(data),
            unescape: None,
            events: Vec::new(),
        }
    }

    pub fn err(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            data: None,
            unescape: None,
            events: Vec::new(),
        }
    }

    /// Attaches the rows this command answers with, oldest first.
    pub fn with_events(mut self, events: Vec<(Option<u64>, Event)>) -> Self {
        self.events = events;
        self
    }

    /// States the one result path this command wants projected below its JSON.
    pub fn with_unescape(mut self, path: Option<String>) -> Self {
        if path.is_some() {
            self.unescape = path;
        }
        self
    }
}

/// The commands the server runs itself.
///
/// # Invariant
///
/// Not the whole catalog: `Dispatch::catalog` adds the client's commands and
/// whatever scripts registered. One list, built once per greeting.
pub fn server_catalog(remotes: &[String]) -> Vec<CommandSpec> {
    build_server_catalog(remotes)
}

/// The native catalog without peer-specific completion values.
///
/// # Invariant
///
/// Only `set_session` and `new_session` embed the remote roster. Every other
/// native command validates against this one immutable table, so dispatch does
/// not rebuild schemas and descriptions for each message or transcript read.
pub(crate) fn server_catalog_static() -> &'static [CommandSpec] {
    static CATALOG: std::sync::OnceLock<Vec<CommandSpec>> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| build_server_catalog(&[]))
}

fn build_server_catalog(remotes: &[String]) -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "send_message".into(),
            description: "Send a message to a session; `continue=false` writes context only.".into(),
            args: vec![
                arg(
                    "message",
                    "The message text.",
                    true,
                    Some("text"),
                    CompletionSource::None,
                ),
                // SPEC: `--message <message> --session <session>`; the payload leads.
                kind_arg(
                    "session",
                    "Target session. Required: there is no implicit default.",
                    true,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                kind_arg(
                    "continue",
                    "False writes the row into the session's context without starting a turn.",
                    false,
                    "bool",
                    Some("true|false"),
                    CompletionSource::Static(vec!["true".into(), "false".into()]),
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "mute_keepalive".into(),
            description: "Mute this session's keepalive timer until a message arrives.".into(),
            args: vec![
                kind_arg(
                    "session",
                    "The session whose timer is muted. Omitted means the caller's session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                kind_arg(
                    "mute",
                    "False clears the mute; omitted or true mutes the timer.",
                    false,
                    "bool",
                    Some("true|false"),
                    CompletionSource::Static(vec!["true".into(), "false".into()]),
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "set_raw_sse".into(),
            description: "Enable or disable raw SSE recording for subsequent model requests."
                .into(),
            args: vec![kind_arg(
                "enabled",
                "Whether raw SSE responses should be written under <home>/raw-sse.",
                true,
                "bool",
                Some("true|false"),
                CompletionSource::Static(vec!["true".into(), "false".into()]),
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "new_session".into(),
            description: "Create a session under a name nobody holds, and refuse the call \
                      when one already does: the verb a caller uses to start its own."
                .into(),
            args: session_config_args(remotes, false)
                .into_iter()
                .filter(|argument| argument.name != "must_create")
                .collect(),
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "set_session".into(),
            description:
                "Create the session if it does not exist, and apply the given settings to \
                      it. Settings omitted now are left as they are."
                    .into(),
            args: session_config_args(remotes, true),
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "list_paths".into(),
            description: "List one directory, for a front-end completing `--cwd`. The path \
                      names its machine, as every path does. Not a tool the model needs: the \
                      paths of a session's own shell are read by running `ls` in it."
                .into(),
            args: vec![
                arg(
                    "path",
                    "The directory to list: `remote://<name>/<path>` for a peer, bare or \
                     `remote://local/<path>` for this machine. Empty is where the target's \
                     shell starts.",
                    false,
                    Some("path"),
                    // What this command answers is exactly what it would list.
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "read_path".into(),
            description: "Read one chunk of a regular file for a front-end opening a path. \
                      The path names its machine, as every path does. Never echoed into \
                      the command pane."
                .into(),
            args: vec![
                arg(
                    "path",
                    "The absolute path to read, spelled as that machine spells it.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                arg(
                    "offset",
                    "Byte offset to read from; omitted reads from the beginning.",
                    false,
                    Some("int"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "del_session".into(),
            description: "Delete a session and everything under that path: its shells, its \
                      channels and its transcript. A path that names a directory deletes 
                      every session below it."
                .into(),
            args: vec![kind_arg(
                "path",
                "Session to delete, or the directory whose sessions all go.",
                true,
                "session",
                Some("name"),
                CompletionSource::Sessions,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "ls_session".into(),
            description: "List sessions by the prefix of their name: what each runs, \
                      where it stands, and how full its context is."
                .into(),
            args: vec![pos(
                "path",
                "The sessions whose name starts this way. Omitted is every one.",
                false,
                Some("path"),
                CompletionSource::None,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "interrupt_session".into(),
            description: "Stop the turn one session is running: a tool that is waiting is \
                      ended and its result handed back, the stream stops, and everything 
                      received is kept. Nothing is owed to a restart -- `cancel` is the verb 
                      that continues a turn, not this one. The session's dream timer is muted \
                      until its next message. Background jobs keep running."
                .into(),
            args: vec![kind_pos(
                "id",
                "Session whose turn should stop.",
                true,
                "session",
                Some("name"),
                CompletionSource::Sessions,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "set_goal".into(),
            description: "Give a session a standing instruction, or change the state of the \
                      one it holds. A running goal is a chain the server keeps going: every \
                      turn it ends starts the next one until somebody pauses it, deletes it, \
                      or its session's turn fails or is interrupted. SPEC's `## Goal`."
                .into(),
            args: vec![
                // SPEC: `prompt` leads, and a call that omits it re-states the state of
                // the goal already there.
                arg(
                    "prompt",
                    "The standing instruction to keep answering -- what to do, not how to \
                     start. It is stated once: the turns after the first one carry the goal \
                     notice, which asks where the goal stands and what is left of it.",
                    false,
                    Some("text"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "The session whose goal this is. Omitted means the caller's session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                kind_arg(
                    "paused",
                    "Whether the goal is paused. Omitted is `false`: the goal runs, and a \
                     paused one continues at once with a fresh turn. `true` keeps the prompt \
                     and starts no turn.",
                    false,
                    "bool",
                    Some("true|false"),
                    CompletionSource::Static(vec!["true".into(), "false".into()]),
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "ls_goal".into(),
            description: "List the goals whose session names sit under a path, as `{session, \
                      prompt, state, updated_at}`. A session with no goal is not a row."
                .into(),
            args: vec![kind_pos(
                "path",
                "Only goals of sessions named under this path, e.g. `work/` for every one \
                 of that subtree. Omitted lists every goal this home holds.",
                false,
                "path",
                Some("path"),
                CompletionSource::Sessions,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "del_goal".into(),
            description: "Drop a session's goal and stop continuing it. The turns it already \
                      answered stay in the transcript."
                .into(),
            args: vec![kind_arg(
                "session",
                "The session whose goal to drop. Omitted means the caller's session.",
                false,
                "session",
                Some("name"),
                CompletionSource::Sessions,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "set_state".into(),
            description: "Keep one JSON document under a namespace and a key, for a skill \
                      or another owner that has its own state: on a session, or on the \
                      instance. A skill's namespace is `skill/<name>`. Every write bumps \
                      the row's rev, which `rev` can pin as a compare-and-swap."
                .into(),
            args: vec![
                pos(
                    "namespace",
                    "The owner's space: `skill/<name>` for a skill's own state.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                pos(
                    "key",
                    "The row's name inside the namespace, as `/`-separated segments: \
                     `tabs/1` is a row of its own.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                arg(
                    "value",
                    "The document to keep, as any JSON value: an object, an array, a \
                     string, a number, a boolean or null.",
                    true,
                    Some("json"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "The session the row belongs to. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                arg(
                    "instance",
                    "`true` keeps the row on the instance rather than on a session; \
                     `session` must not be named with it.",
                    false,
                    Some("true|false"),
                    CompletionSource::None,
                ),
                arg(
                    "rev",
                    "Compare-and-swap: write only while the row is at this rev. `0` \
                     writes only while the key is not there yet.",
                    false,
                    Some("n"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "get_state".into(),
            description: "Read one stored JSON document: the answer's `data` is \
                      `{namespace, session, key, value, rev, updated_at}`. A key that \
                      holds no row is refused, naming the scope."
                .into(),
            args: vec![
                pos(
                    "namespace",
                    "The space to read from.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                pos(
                    "key",
                    "The row to read.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "The session whose row it is. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                arg(
                    "instance",
                    "`true` reads the instance's row instead of a session's.",
                    false,
                    Some("true|false"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "ls_state".into(),
            description: "List the keys one namespace holds for a scope, in key order, as \
                      `{key, rev, updated_at}` -- the values are `get_state`'s."
                .into(),
            args: vec![
                pos(
                    "namespace",
                    "The space to list.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                pos(
                    "prefix",
                    "Only keys at or under this path; omitted lists every key of the scope.",
                    false,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "The session whose rows to list. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                arg(
                    "instance",
                    "`true` lists the instance's rows instead of a session's.",
                    false,
                    Some("true|false"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "del_state".into(),
            description: "Drop a key and everything under it, or the whole namespace for \
                      one scope when no key is named. Rows of a session go with the \
                      session too."
                .into(),
            args: vec![
                pos(
                    "namespace",
                    "The space to drop from.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                pos(
                    "key",
                    "The key, or the path whose keys all go; omitted drops every key of \
                     the namespace in that scope.",
                    false,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "The session whose rows to drop. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                arg(
                    "instance",
                    "`true` drops the instance's rows instead of a session's.",
                    false,
                    Some("true|false"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "set_alias".into(),
            description: "Register one model's habitual argument name for one tool's \
                      parameter: a call by that model stating the alias is read as the \
                      parameter. One alias per (model, tool, parameter); registering \
                      again overwrites. The alias must not be a name the tool already \
                      declares. A new session's tool schema notes the alias; a session \
                      already running accepts it through the call layer at once."
                .into(),
            args: vec![
                pos(
                    "model",
                    "The model the habit belongs to, `provider/model` as the session \
                     row spells it.",
                    true,
                    Some("provider/model"),
                    CompletionSource::None,
                ),
                pos(
                    "tool",
                    "The tool whose parameter is aliased.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                pos(
                    "parameter",
                    "The parameter the tool declares.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                pos(
                    "alias",
                    "The habitual name to accept for it; must not be a parameter the \
                     tool already declares.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "set_session_alias".into(),
            description: "Register one model's habitual argument name for one tool's \
                      parameter, for the model a session runs on: a call by that model \
                      stating the alias is read as the parameter. The model is read from \
                      the session's row, so the model never names itself. One alias per \
                      (model, tool, parameter); registering again overwrites. The alias \
                      must not be a name the tool already declares. A new session's tool \
                      schema notes the alias; a session already running accepts it \
                      through the call layer at once."
                .into(),
            args: vec![
                pos(
                    "tool",
                    "The tool whose parameter is aliased.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                pos(
                    "parameter",
                    "The parameter the tool declares.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                pos(
                    "alias",
                    "The habitual name to accept for it; must not be a parameter the \
                     tool already declares.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "The session whose model the alias belongs to. Omitted is the \
                     caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "ls_alias".into(),
            description: "List the argument aliases one model holds, or every alias this \
                      home holds when no model is named."
                .into(),
            args: vec![arg(
                "model",
                "The model whose aliases to list; omitted lists every model's.",
                false,
                Some("provider/model"),
                CompletionSource::None,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "del_alias".into(),
            description: "Drop one model's alias for one tool's parameter. Later calls \
                      must state the parameter's own name again."
                .into(),
            args: vec![
                pos(
                    "model",
                    "The model the alias belongs to, `provider/model`.",
                    true,
                    Some("provider/model"),
                    CompletionSource::None,
                ),
                pos(
                    "tool",
                    "The tool whose parameter's alias goes.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                pos(
                    "parameter",
                    "The parameter whose alias goes.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "cancel".into(),
            description: "Interrupt every running turn and shut the server down at once. SPEC: \
                      every running session that is not waiting is flagged, and the next start 
                      continues it. This is the only stop that lets background jobs go: they are 
                      processes of their own, outlive this server and are adopted on the next 
                      start. Any other stop -- a signal, a killed process -- ends every job it 
                      started with it. 
                      Channels are ended too unless `keep_alive` asks for them: their programs 
                      are processes of their own, and one left running is adopted by the next 
                      start instead of the session losing the shell it was using."
                .into(),
            args: vec![arg(
                "keep_alive",
                "`true` leaves every channel's program running so the next start adopts it; \
                 a channel that is not kept ends with this server.",
                false,
                Some("true|false"),
                CompletionSource::None,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "events".into(),
            description: "Read the server's event log: one row per thing that happened, oldest \
                      first, as `{id, kind, payload}`. A cursor, not a transcript -- keep the 
                      last id and ask again from there."
                .into(),
            args: vec![
                arg(
                    "since",
                    "Return rows after this log id, exclusive. Omit for the whole log; pass the \
                     `last_id` of the previous answer to continue where it stopped.",
                    false,
                    Some("id"),
                    CompletionSource::None,
                ),
                arg(
                    "kind",
                    "Only this kind of row, e.g. `turn_end`, `turn_failed`, `turn_interrupted`, \
                     `tool_result`, `step_timing`.",
                    false,
                    Some("kind"),
                    CompletionSource::None,
                ),
                arg(
                    "session",
                    "Only rows about this session. Rows that belong to no session (a start, a \
                     migration, an evolve request) are left out when a session is named explicitly; the caller's own session, applied when none is named, still shows them.",
                    false,
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                arg(
                    "limit",
                    "At most this many rows, oldest first. The default is 200.",
                    false,
                    Some("n"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "subscribe".into(),
            description: "Name a subscription over the event stream and ask for it to be \
                      armed. It answers at once -- it does not wait for a match. A match 
                      runs `cmds` in `session`: one command or several, in order, the same 
                      door the `gongga_cli` tool uses."
                .into(),
            args: vec![
                pos(
                    "pattern",
                    "A regex, matched against an event's name -- a log row's `kind` \
                     (`turn_end`, `turn_failed`, `turn_interrupted`, `tool_result`, \
                     `context_notice`) or another event's own (`status`, `usage`, `sessions`, \
                     `log`, `cmd_result`) -- and against `name:session` when the event is about \
                     a session, so `turn_end:child` is one session's successful turn. \
                     Unanchored, so write `^turn_end$` for exactly one name.",
                    true,
                    Some("pattern"),
                    CompletionSource::None,
                ),
                pos(
                    "cmds",
                    "What a match runs, in order: one command, or a list of them. Each is a \
                     command's name, or the whole call as an object, \
                     `{\"name\": \"send_message\", \"args\": {\"message\": \"hi\"}}`. A string \
                     argument may name a field of the event that matched -- `{event.answer}`, \
                     `{event.session}` -- which is put there before the command runs; the first \
                     refusal stops the rest.",
                    true,
                    Some("cmds"),
                    CompletionSource::None,
                ),
                pos(
                    "session",
                    "The session a match runs in. A tool call leaves it to the caller, \
                     which is the session it is arm ing from.",
                    false,
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                arg(
                    "id",
                    "The name it is armed and dropped by. Arming a name again replaces \
                     what it held. Omit it to be given one, which `ls_subscription` 
                     reports.",
                    false,
                    Some("name"),
                    CompletionSource::None,
                ),
                arg(
                    "persistant",
                    "`true` keeps the subscription armed after it fires, so every later \
                     match is news too. Without it one match is the whole subscription.",
                    false,
                    Some("true|false"),
                    CompletionSource::Static(
                        protocol::SHOW_VALUES
                            .iter()
                            .map(|v| v.to_string())
                            .collect(),
                    ),
                ),
                arg(
                    "when",
                    "Extra conditions on the matched event, an object of event field to \
                     the value it must equal -- `{\"outcome\": \"done\", \"mode\": \"all\"}` \
                     fires only for a turn that ended done in all mode. Every stated field \
                     must match; a field the event does not have fails the match.",
                    false,
                    Some("object"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "ls_subscription".into(),
            description: "List a session's armed subscriptions: the name each is dropped \
                      by, its pattern, and the command a match runs."
                .into(),
            args: vec![
                pos(
                    "path",
                    "The subscriptions whose name starts this way. Omitted is every one \
                     the session has.",
                    false,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "Session whose subscriptions to list. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "del_subscription".into(),
            description: "Drop one named subscription: the caller's own, unless the call \
                      says whose."
                .into(),
            args: vec![
                pos(
                    "path",
                    "The name it was armed by, or the path whose subscriptions all go.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "Session that armed it. The caller's own when the call says nothing.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "set_schedule".into(),
            description: "State a job that runs commands at a wall-clock instant, and again \
                      every `days`. The id is the job: calling this again with the same id \
                      states that job again rather than adding a second one. `window` says how \
                      long past that instant the fire may still run. The job outlives this \
                      call, a restart and a `cancel`, until `del_schedule` stops it. SPEC's \
                      `## Server Cmd`."
                .into(),
            args: vec![
                pos(
                    "id",
                    "The job's own name: a path, so `/wake/1` and `wake/1/` are one job. It \
                     is the id `ls_schedule` lists and `del_schedule` stops by.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                arg(
                    "time",
                    "Milliseconds from this call until the first fire. The job stores the \
                     instant it names, so a restart waits only what is left of it.",
                    true,
                    Some("ms"),
                    CompletionSource::None,
                ),
                arg(
                    "days",
                    "The period in whole days. `0` fires once and the job is done.",
                    true,
                    Some("days"),
                    CompletionSource::None,
                ),
                arg(
                    "window",
                    "Milliseconds past the instant a fire is still owed: the fire's interval is \
                     `[fire, fire + window]`, and waking outside it drops that fire -- nothing \
                     runs, and a repeating job's next fire keeps its own instant. Omitted is no \
                     bound, so the fire runs however late the machine wakes.",
                    false,
                    Some("ms"),
                    CompletionSource::None,
                ),
                pos(
                    "cmds",
                    "What a fire runs, in order: one command, or a list of them, each a \
                     command's name or the whole call as an object. The commands run in the \
                     caller's session, and an argument of sticky kind `session` one leaves \
                     out is stated as that session; the first refusal stops the rest -- the \
                     same rule `subscribe` gives its own list.",
                    true,
                    Some("cmds"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "ls_schedule".into(),
            description: "List the scheduled jobs whose own id is below a path: each \
                      job's id, its session, when it next fires, its period, and the \
                      commands it runs."
                .into(),
            args: vec![pos(
                "path",
                "The jobs whose id starts this way -- what is *below* the path, so `/wake` \
                 names `/wake/1`. Omitted is every job.",
                false,
                Some("path"),
                CompletionSource::None,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "del_schedule".into(),
            description: "Stop the one scheduled job *at* an id: no job below it goes with \
                      it, and a fire already running is not undone, only a later one."
                .into(),
            args: vec![pos(
                "id",
                "The job's id, as `set_schedule` and `ls_schedule` report it.",
                true,
                Some("path"),
                CompletionSource::None,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "trigger_event".into(),
            description: "Publish one event under a chosen name, so the subscriptions whose \
                      pattern matches it fire. The row lands in the event log like any 
                      other, which is how a matcher sees it."
                .into(),
            args: vec![pos(
                "event",
                "The name the event is published under; a subscription's pattern is \
                 matched against it.",
                true,
                Some("name"),
                CompletionSource::None,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "evolve".into(),
            description: "Replace the running server, client, or TUI with a build of this \
                      checkout, without reopening the window. `stage` builds and copies the \
                      binaries aside; `swap` (with `stamp`) proves the successor on a snapshot of the \
                      home, starts it outside this server, then cancels -- the turn is \
                      preserved and the successor resumes it. `status` reports what is staged \
                      and who is waiting; `clean` ends superseded successors. ui includes \
                      client; client/UI needs an owner TUI pid."
                .into(),
            args: vec![
                pos(
                    "verb",
                    "stage: build and stage a handover; swap: apply a staged handover; \
                     status: report what is staged and who is waiting; clean: end abandoned \
                     successors.",
                    true,
                    Some("stage|swap|status|clean"),
                    CompletionSource::None,
                ),
                pos(
                    "stamp",
                    "The stage to swap, as `stage` reports it. Only the newest stage may \
                     take the home.",
                    false,
                    Some("stamp"),
                    CompletionSource::None,
                ),
                arg(
                    "parts",
                    "Comma-separated selection: server,client,ui. ui includes client. \
                     Omitted is server.",
                    false,
                    Some("server,client,ui"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "owner",
                    "The Windows pid of the TUI that owns the client to replace; omitted \
                     is this server's own --parent.",
                    false,
                    "int",
                    Some("pid"),
                    CompletionSource::None,
                ),
                arg(
                    "clean",
                    "stage: the successor runs `mbx clean` after the old server is gone, \
                     before it binds.",
                    false,
                    None,
                    CompletionSource::None,
                ),
                arg(
                    "artifacts",
                    "clean: also delete the staged files of every stamp but the current one.",
                    false,
                    None,
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "request_evolve".into(),
            description: "Ask one local UI to replace the selected client/UI processes from a \
                      staged build. The request is an event-log record, so the wire protocol \
                      does not change."
                .into(),
            args: vec![
                kind_arg(
                    "owner",
                    "The Windows pid of the TUI that owns the client to replace.",
                    true,
                    "int",
                    Some("pid"),
                    CompletionSource::None,
                ),
                arg(
                    "parts",
                    "Comma-separated selection: server,client,ui. ui includes client.",
                    true,
                    Some("server,client,ui"),
                    CompletionSource::None,
                ),
                arg(
                    "build",
                    "The build every staged binary reports from --version.",
                    true,
                    Some("build"),
                    CompletionSource::None,
                ),
                arg(
                    "client",
                    "Absolute path to the staged gongga-client binary.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                arg(
                    "tui",
                    "Absolute path to the staged gongga-tui binary beside the client.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "update_providers".into(),
            description: "Re-read providers.toml and keys.toml, then republish the model \
                      table and command catalog. Call it after editing either file."
                .into(),
            args: vec![],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "update_skills".into(),
            description: "Re-read the skill declarations and republish the command catalog. \
                      Call it after editing a skill; the harness calls it after it writes them."
                .into(),
            args: vec![],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "update_config".into(),
            description: "Re-read config.toml and refresh the tool registry and prompt \
                      templates derived from it. Republish the command catalog only when \
                      it changed. Call it after editing the config."
                .into(),
            args: vec![],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "update_remotes".into(),
            description: "Re-read this machine's remotes file and publish any changed names. \
                      Call it after editing a remote; the file is never watched."
                .into(),
            args: vec![],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "update_ship".into(),
            description: "Fetch and settle the shipped content, then re-read the skills it \
                      installed and republish the catalog."
                .into(),
            args: vec![],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "update_agents".into(),
            description: "Sync the community checkout, link its skills and republish the \
                      command catalog. Call it after changing community files."
                .into(),
            args: vec![],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "new_channel".into(),
            description: "Start a program under this session and give it a name: the \
                      command layer's own door to what the `exec` tool does."
                .into(),
            args: vec![
                pos(
                    "id",
                    "The name it is called by: a path in this session's namespace.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                pos(
                    "name",
                    "The program, as a `[channel.<name>]` row names it.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                arg(
                    "cwd",
                    "Where its program runs, and so which machine: a `remote://<name>/<path>` \
                     there, a bare or omitted one the session's own directory. A relative \
                     directory is read from the session's directory.",
                    false,
                    Some("path"),
                    CompletionSource::Paths,
                ),
                arg(
                    "persistent",
                    "`true` keeps the channel after command exit or a successful `until` match; \
                     without it either event ends the channel. Timeout and interruption \
                     never end it. Read only at startup; later calls inherit it.",
                    false,
                    Some("true|false"),
                    CompletionSource::Static(
                        protocol::SHOW_VALUES
                            .iter()
                            .map(|v| v.to_string())
                            .collect(),
                    ),
                ),
                kind_arg(
                    "session",
                    "Session that owns it. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "new_channel_id".into(),
            description: "A channel name nobody holds: the first `<prefix>/<n>` in this \
                      session that is free. Ask here before `new_channel`, which refuses \
                      a name already in use."
                .into(),
            args: vec![
                pos(
                    "prefix",
                    "The namespace to mint in: the id is `<prefix>/<n>` for the smallest \
                     free n. Omitted is `/channel`.",
                    false,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "Session whose channels decide what is taken. Omitted is the caller's.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "input_channel".into(),
            description: "Write a line into a channel and answer with the part of what it \
                      said that nobody had read. A non-persistent channel ends after \
                      command exit or a successful `until` match; timeout and interruption \
                      leave it running."
                .into(),
            args: vec![
                pos(
                    "id",
                    "The channel to write into.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                pos(
                    "input",
                    "The words to write. A `[channel.<name>]` row decides the framing.",
                    true,
                    Some("input"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "Session that owns it. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                arg(
                    "wait",
                    "How long to wait for the answer, in milliseconds. A limit on waiting, \
                     not on the program: what has not arrived stays unread for the next 
                     call. Defaults to 30000.",
                    false,
                    Some("ms"),
                    CompletionSource::None,
                ),
                arg(
                    "until",
                    "A marker to stop at. The window ends before it, and `matched` says \
                     whether it was there.",
                    false,
                    Some("text"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "ls_channel".into(),
            description: "List a session's channels: the name each one is called, what it \
                      runs, and how much of what it said nobody has read."
                .into(),
            args: vec![
                pos(
                    "path",
                    "The channels whose name starts this way. Omitted is every channel \
                     the session has.",
                    false,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "Session whose channels to list. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "del_channel".into(),
            description: "End a channel's program and forget the name, and do the same for \
                      every channel under that path. A channel that had already ended is 
                      only forgotten."
                .into(),
            args: vec![
                pos(
                    "id",
                    "Channel to end, or the path whose channels all go.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "Session that owns it. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "rename_channel".into(),
            description: "Give a channel another name. Nothing on disk moves: the name \
                      is this server's, not a path."
                .into(),
            args: vec![
                pos(
                    "id",
                    "The name it has now.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                pos(
                    "new_id",
                    "The name it takes.",
                    true,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "Session that owns it. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "get_trajectory".into(),
            description: "Read the transcript: a range of row indexes, oldest first. \
                     Each row arrives as the event it was published as, before the result."
                .into(),
            args: vec![
                pos(
                    "range",
                    "Which rows, as a closed range of row indexes: `-1` the newest \
                     row, `-5:` the newest five, `5:10` rows 5 through 10, `:10` the first 
                     ten, `5:` from 5 on. A negative number counts from the end; both ends 
                     inclusive, a missing end means the newest, and a range past the end is 
                     just the rows that exist. Omitted is the whole transcript.",
                    false,
                    Some("begin:end"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "Session to read. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                arg(
                    "replay",
                    "`true` sends the transcript as a window draws it, and says which \
                     point of the stream the answer is a picture of: the rows a window 
                     shows, the operator's own messages as their own lines, and the 
                     answer still being written. A window that reconnected asks this 
                     way; a person reading asks without it.",
                    false,
                    Some("true|false"),
                    CompletionSource::Static(
                        protocol::SHOW_VALUES
                            .iter()
                            .map(|v| v.to_string())
                            .collect(),
                    ),
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "clone_session".into(),
            description: "Copy a session's transcript into a name that is free, row for row, \
                      at the same `index`. The copy reads exactly as the source does; a turn 
                      it runs later is its own."
                .into(),
            args: vec![
                kind_arg(
                    "id",
                    "The session to copy. It keeps its own rows: a clone reads the source, \
                     it does not take anything away.",
                    true,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                pos(
                    "new_id",
                    "The name the copy takes. It must be free: a copy that joined an \
                     existing transcript would be two conversations under one name.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "dream_of",
                    "True marks the copy as a dreamer: its true turn end discards it, so \
                     it must never delete itself mid-turn.",
                    false,
                    "bool",
                    Some("true|false"),
                    CompletionSource::Static(vec!["true".into(), "false".into()]),
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "sync_session".into(),
            description: "Re-send a session's state as deltas after its rows were written                       directly: the session row, then each row in the range as the event it                       was published as, then where the transcript ends. A stamp that moved                       backwards is a cut, which a window answers by forgetting and refilling."
                .into(),
            args: vec![
                kind_arg(
                    "id",
                    "The session to re-sync. Its rows are already written; this only tells                      every window what changed.",
                    true,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
                pos(
                    "trajectory",
                    "Which rows to re-send, as a closed range of row indexes: `-5:` the                      newest five, `5:10` rows 5 through 10, `5:` from 5 on. A negative number                      counts from the end; both ends inclusive. Omitted is the whole transcript.",
                    false,
                    Some("begin:end"),
                    CompletionSource::None,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "list_skills".into(),
            description: "Every skill a session can open, for a front-end's completion: \
                      `name` is what a skill call's `skill` and `@skill(...)` take, `path` is the \
                      `SKILL.md` it names, and `bucket` says which root it came from."
                .into(),
            args: vec![kind_pos(
                "session",
                "Whose skills: its directory is the `project` layer, and the machine \
                 it stands on decides whether that layer is read at all. Omitted is the \
                 caller's own session.",
                false,
                "session",
                Some("name"),
                CompletionSource::Sessions,
            )],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "ls_skill".into(),
            description: "List the skills a session can open, one row per skill, under \
                      `path`. A row's `id` is the skill's own name, and `bucket` says \
                      which layer it came from: `session` for the session's own imports, \
                      `project` for the checkout's own, `harness` for the home's, \
                      `general` for the machine's. A path is either a skill's name or a \
                      bucket's word, so `ls_skill harness` is every skill the home \
                      installed and no path is every skill there is."
                .into(),
            args: vec![
                pos(
                    "path",
                    "Where to look: a skill's name, or a bucket's word (`session`, \
                     `harness`, `general`, `project`), or nothing for all of them. Matched \
                     by component, so `har` matches nothing.",
                    false,
                    Some("path"),
                    CompletionSource::None,
                ),
                kind_pos(
                    "session",
                    "Whose skills: its directory is the `project` layer, and the machine \
                     it stands on decides whether that layer is read at all. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "import_skill".into(),
            description: "Import a skill at any path into this session's own namespace: \
                      the directory must hold a readable SKILL.md. The import is a row \
                      of this session only -- it shadows an installed name here and \
                      nowhere else, and `del_skill` takes it back. A second import of \
                      the same name states it again with the new path."
                .into(),
            args: vec![
                pos(
                    "path",
                    "The directory holding SKILL.md, in any path spelling: a bare path \
                     is read where the session stands, `remote://<name>/<abs>` on that \
                     machine.",
                    true,
                    Some("path"),
                    CompletionSource::Paths,
                ),
                pos(
                    "name",
                    "The address the import answers to. Omitted is the name the header \
                     declares, else the directory's own.",
                    false,
                    Some("name"),
                    CompletionSource::None,
                ),
                kind_pos(
                    "session",
                    "Whose namespace the import enters. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "del_skill".into(),
            description: "Remove one import from this session's namespace. Installed \
                      layers are untouched: a name the import shadowed resolves to the \
                      installed skill again. `ls_skill session` lists what can be removed."
                .into(),
            args: vec![
                pos(
                    "name",
                    "The import's own address, as `ls_skill session` spells it.",
                    true,
                    Some("name"),
                    CompletionSource::None,
                ),
                kind_pos(
                    "session",
                    "Whose namespace the import leaves. Omitted is the caller's own session.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "live_compact".into(),
            description: "Fold the transcript at this call in cut mode: `settled` accumulates, \
                          `next` is the open work cut at the next checkpoint. A tool call is one \
                          invocation surface; the model reaches it through gongga_cli."
                .into(),
            args: vec![
                arg(
                    "settled",
                    "The closed record of what a later turn cannot recover: decisions, paths, \
                     identifiers, facts. Accumulates across checkpoints; keep it short.",
                    true,
                    Some("text"),
                    CompletionSource::None,
                ),
                arg(
                    "next",
                    "The tasks still to do, stored as a user turn after the checkpoint and cut \
                     at the next one. Omit when nothing is open.",
                    false,
                    Some("text"),
                    CompletionSource::None,
                ),
                arg(
                    "continue",
                    "False writes the checkpoint without starting another request; omitted is true.",
                    false,
                    Some("true|false"),
                    CompletionSource::Static(vec!["true".into(), "false".into()]),
                ),
                kind_arg(
                    "session",
                    "The session it runs as; omitted is the caller's own.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "memorize".into(),
            description: "Commit a mask checkpoint: summarize the segment since the previous \
                          checkpoint without cutting the canonical tape. Reached through gongga_cli."
                .into(),
            args: vec![
                arg(
                    "summary",
                    "A short summary of the segment: decisions, paths, identifiers, facts. The \
                     original span stays on the tape but becomes masked after the commit.",
                    true,
                    Some("text"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "The session it runs as; omitted is the caller's own.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
        CommandSpec {
            unescape: None,
            skill: None,
            target: CommandTarget::Server,
            name: "recall".into(),
            description: "Unmask the original spans of memory blocks in mask mode, by id. The \
                          harness bounds the unmasked set and reports automatic displacement. \
                          Reached through gongga_cli."
                .into(),
            args: vec![
                arg(
                    "ids",
                    "Memory ids returned by memorize, in the order they take effect.",
                    true,
                    Some("id"),
                    CompletionSource::None,
                ),
                kind_arg(
                    "session",
                    "The session it runs as; omitted is the caller's own.",
                    false,
                    "session",
                    Some("name"),
                    CompletionSource::Sessions,
                ),
            ],
        },
    ]
}

/// SPEC's `config: SessionConfig`, or -- for the command whose argument is a struct
/// update -- `SessionConfig{..}`.
///
/// # Invariant
///
/// One shape, two readings, chosen by the argument. `set_session` states changes: sticky entries cannot fill it, and the object may be absent. `new_session` takes a value: required fields are filled, and the object is required because a session needs a model.
fn config_arg(remotes: &[String], update: bool) -> protocol::ArgSpec {
    // The fields skills declare, named here so a call reading the catalog sees every key.
    let declared = crate::extensions::Registry::load().named();
    let mut description = String::from(
        "The session's settings as SPEC's SessionConfig, one JSON object: model_config (model as {provider, model}, thinking, ctx_limit like 70%, cache_tier, and the live_compact and prefix_cache_plan that belong to a model), workspace (cwd, worktree), dream, harness_control. ",
    );
    if !declared.is_empty() {
        let listed: Vec<String> = declared
            .iter()
            .map(|(field, skill)| format!("`{field}` (declared by the `{skill}` skill)"))
            .collect();
        description.push_str(&format!(
            "A skill also declares fields here: {}; each is validated against the schema its skill declares, and `null` clears it. ",
            listed.join(", ")
        ));
    }
    description.push_str(
        "Every field is optional: a set_session delta keeps what it does not name, and a new session takes the configured defaults. cache_tier takes none to clear. `workspace.cwd` says both where the session works and which machine: `remote://<name>/<absolute path>` moves it to that peer. worktree is read when the session is created and never after: it makes a branch and a worktree of that name in the repository the cwd sits in, and the session works in it.",
    );
    let mut spec = arg(
        "config",
        &description,
        !update,
        Some("json"),
        CompletionSource::None,
    )
    .with_schema(crate::session_config::schema(remotes));
    // SPEC: `SessionConfig := {...} # sticky`, so the whole object is one entry.
    spec.kind = Some("config".into());
    spec.update = update;
    spec
}

/// A flag argument, spelled `--name <value>`.
fn arg(
    name: &str,
    description: &str,
    required: bool,
    value_hint: Option<&str>,
    completions: CompletionSource,
) -> protocol::ArgSpec {
    arg_spec(
        name,
        description,
        required,
        false,
        None,
        value_hint,
        completions,
    )
}

/// A positional argument, spelled `<name>` in the spec's own order.
fn pos(
    name: &str,
    description: &str,
    required: bool,
    value_hint: Option<&str>,
    completions: CompletionSource,
) -> protocol::ArgSpec {
    arg_spec(
        name,
        description,
        required,
        true,
        None,
        value_hint,
        completions,
    )
}

/// A named argument a sticky entry fills: `kind` is the entry's key.
fn kind_arg(
    name: &str,
    description: &str,
    required: bool,
    kind: &str,
    value_hint: Option<&str>,
    completions: CompletionSource,
) -> protocol::ArgSpec {
    arg_spec(
        name,
        description,
        required,
        false,
        Some(kind),
        value_hint,
        completions,
    )
}

fn kind_pos(
    name: &str,
    description: &str,
    required: bool,
    kind: &str,
    value_hint: Option<&str>,
    completions: CompletionSource,
) -> protocol::ArgSpec {
    let mut spec = pos(name, description, required, value_hint, completions);
    spec.kind = Some(kind.to_string());
    spec
}

fn arg_spec(
    name: &str,
    description: &str,
    required: bool,
    positional: bool,
    kind: Option<&str>,
    value_hint: Option<&str>,
    completions: CompletionSource,
) -> protocol::ArgSpec {
    protocol::ArgSpec {
        // Unconstrained: `skill_commands` fills in what the Python signature states.
        type_of: "any".to_string(),
        name: name.into(),
        description: description.into(),
        required,
        positional,
        kind: kind.map(str::to_string),
        value_hint: value_hint.map(str::to_string),
        completions,
        accepts: None,
        sticky_to: None,
        schema: None,
        update: false,
    }
}

/// The arguments a session is created or re-tuned with: SPEC's `SessionConfig`.
///
/// # Invariant
///
/// One list, because `new_session` and `set_session` differ in one thing only -- whether
/// a name already taken is refused or joined.
fn session_config_args(remotes: &[String], update: bool) -> Vec<protocol::ArgSpec> {
    vec![
        // SPEC: `--id <session>(sticky)`. A sticky entry keys on the kind `session`.
        kind_arg(
            "id",
            "Session to create or reconfigure.",
            true,
            "session",
            Some("name"),
            CompletionSource::Sessions,
        ),
        // SPEC: `config: SessionConfig` -- the nested settings, one JSON object.
        config_arg(remotes, update),
        kind_arg(
            "mode",
            "What this session may call. all (the default) runs tools as this server, with every right this user has; the one shape the harness refuses is a command that looks like a recursive delete of the home it runs in. read runs programs with a Windows write-restricted Low-integrity token: the relay alone writes channel state, the write-shaped tools are refused outright, and a program that writes anyway is still reported. Reads remain this user's reads, including SSH private keys and the home key; network and process visibility are not confined. chat refuses every tool call before it runs and keeps the request's tool head unchanged. A session may only tighten its own mode (all -> read -> chat): widening it, or changing another session's, is the operator's.",
            false,
            "mode",
            Some("all|read|chat"),
            CompletionSource::Static(vec!["all".into(), "read".into(), "chat".into()]),
        ),
        arg(
            "must_create",
            "true refuses the command unless the session does not exist yet, so a caller that means to start its own session cannot join another one's transcript by picking a name that was already taken.",
            false,
            Some("true|false"),
            CompletionSource::Static(
                protocol::SHOW_VALUES
                    .iter()
                    .map(|s| s.to_string())
                    .collect(),
            ),
        ),
    ]
}

/// Runs one command, on behalf of whoever `origin` names.
///
/// # Invariant
///
/// `origin` is not the `session` argument: that one is who the command acts on,
/// while the origin is who asked. `subscribe` needs the session the command was
/// run *from*, and `cancel` needs to be able to say who asked, which is the
/// difference between a window's own goodbye and somebody else's.
/// What a tool can ask the command layer to do: `gongga_cli`, and a row that names one.
///
/// # Invariant
///
/// A trait object, installed once, holding a weak reference to the dispatch: the
/// dispatch owns the agent, and the agent's tools are what call this, so a strong
/// reference would keep the two alive for the life of the process.
pub trait CmdLayer: Send + Sync {
    fn run<'a>(
        &'a self,
        session: &'a str,
        cmd: protocol::Cmd,
        call_id: Option<&'a str>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Outcome> + Send + 'a>>;

    fn deliver_injected<'a>(
        &'a self,
        session: &'a str,
        message: String,
        continue_turn: bool,
        render: Option<ToolResultRender>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>>;
}

static LAYER: std::sync::OnceLock<std::sync::Arc<dyn CmdLayer>> = std::sync::OnceLock::new();

/// Points this process at the command layer. Called once, after the dispatch exists.
pub fn install_layer(layer: std::sync::Arc<dyn CmdLayer>) -> bool {
    LAYER.set(layer).is_ok()
}

/// The command layer, when this process has one: a worker has none, and says so.
pub fn layer() -> Option<std::sync::Arc<dyn CmdLayer>> {
    LAYER.get().cloned()
}

/// Runs one command, and gives up on one that outlives the harness's own clock.
///
/// # Invariant
///
/// SPEC `## Server Cmd`: every command has an internal timeout, and the answer it leaves
/// when that timeout runs out says the fault is the harness's. The catalogue, the
/// required arguments and the handler are all [`run_now`]'s, so this is the one door and
/// no second copy of the dispatch decides anything.
pub async fn dispatch(d: &Dispatch, cmd: &protocol::Cmd, origin: &Origin) -> Outcome {
    let name = cmd.name.as_str();
    // A skill call keeps the skill runner's bound: this clock is not the one it answers to.
    if cmd.skill.is_some() || OWN_CLOCK.contains(&name) {
        return run_now(d, cmd, origin).await;
    }
    match tokio::time::timeout(COMMAND_TIMEOUT, run_now(d, cmd, origin)).await {
        Ok(outcome) => outcome,
        Err(_) => {
            tracing::error!(
                command = %name,
                timeout = ?COMMAND_TIMEOUT,
                "a command ran out of its internal timeout: this is a harness bug"
            );
            Outcome::err(format!(
                "{name} did not answer within {}s and was abandoned: that is a harness \
                 bug, not a refusal of the call",
                COMMAND_TIMEOUT.as_secs()
            ))
        }
    }
}

/// One command, run as far as it goes.
async fn run_now(d: &Dispatch, cmd: &protocol::Cmd, origin: &Origin) -> Outcome {
    let name = cmd.name.as_str();
    let args = &cmd.args;
    // SPEC's `Cmd.skill`: a stated skill routes before any catalog -- `name` is its function.
    if let Some(skill) = cmd.skill.as_deref() {
        return skill_command(d, skill, name, args, origin.session()).await;
    }
    // Native rows validate without rebuilding the skill and script catalog.
    let remote_catalog;
    let native = if matches!(name, "set_session" | "new_session") {
        remote_catalog = server_catalog(&d.sessions.remote_names());
        remote_catalog.as_slice()
    } else {
        server_catalog_static()
    };
    let spec = match native.iter().find(|spec| spec.name == name) {
        Some(_) => match resolve(&native, name, args) {
            Ok(spec) => spec,
            Err(refusal) => return refusal,
        },
        None => match resolve(&d.catalog().await, name, args) {
            Ok(spec) => spec,
            Err(refusal) => return refusal,
        },
    };
    // Invariant: handlers read canonical strings; coercion precedes every handler.
    let mut coerced = args.clone();
    coerce_command_arguments(&spec, &mut coerced);
    let args = &coerced;
    // `offered` controls the tool list, not command access: a model that starts a
    // channel must be able to end it.
    if spec.target == CommandTarget::ServerScript {
        return d
            .scripts
            .run(name, args)
            .await
            .with_unescape(spec.unescape.clone());
    }
    // Before the tool arm: a row forwarding to this name would hand it back for ever.
    if let Some(caller) = origin.session()
        && let Some(refusal) = guard_harness_control(d, name, args, caller)
    {
        return refusal;
    }
    if let Some(route) = d.declared.route(name).await {
        return declared_command(d, &route, args, origin.session())
            .await
            .with_unescape(spec.unescape.clone());
    }
    let outcome = match name {
        "send_message" => send_message(d, args, origin).await,
        "mute_keepalive" => mute_keepalive(d, args, origin).await,
        "set_raw_sse" => set_raw_sse(d, args).await,
        "set_session" => set_session(d, args, origin.session()).await,
        // SPEC `new_session` is `set_session` that refuses a name already taken.
        "new_session" => {
            let mut owned = args.clone();
            owned.insert("must_create", true);
            set_session(d, &owned, origin.session()).await
        }
        "del_session" => del_session(d, args).await,
        "list_paths" => list_paths(d, args).await,
        "read_path" => read_path(d, args).await,
        "list_skills" => list_skills(d, args, origin.session()).await,
        "interrupt_session" => interrupt_session(d, args).await,
        "cancel" => {
            // SPEC's flag: `cancel` takes it, the signal path passes false.
            let keep_alive = match flag_of(args, "keep_alive") {
                Ok(kept) => kept.unwrap_or(false),
                Err(e) => return Outcome::err(e),
            };
            cancel(d, origin, keep_alive).await
        }
        "get_trajectory" => get_trajectory(d, args, origin.session()).await,
        "new_channel" => new_channel(d, args, origin.session()).await,
        "new_channel_id" => new_channel_id(d, args, origin.session()).await,
        "input_channel" => input_channel(d, args, origin.session()).await,
        "rename_channel" => rename_channel(d, args, origin.session()).await,
        "ls_channel" => ls_channel(d, args, origin.session()).await,
        "del_channel" => del_channel(d, args, origin.session()).await,
        "ls_session" => ls_session(d, args).await,
        "clone_session" => clone_session(d, args).await,
        "sync_session" => sync_session(d, args).await,
        "ls_skill" => ls_skill(d, args, origin.session()).await,
        "import_skill" => import_skill(d, args, origin.session()).await,
        "del_skill" => del_skill(d, args, origin.session()).await,
        "events" => events(d, args, origin.session()).await,
        "subscribe" => subscribe(d, args, origin.session()).await,
        "del_subscription" => del_subscription(d, args, origin.session()).await,
        "ls_subscription" => ls_subscription(d, args, origin.session()).await,
        // SPEC's `set_schedule`: commands that run at a wall-clock instant.
        "set_schedule" => set_schedule(d, args, origin).await,
        "ls_schedule" => ls_schedule(d, args).await,
        "del_schedule" => del_schedule(d, args).await,
        "trigger_event" => trigger_event(d, args).await,
        "request_evolve" => request_evolve(d, args).await,
        "evolve" => crate::evolve::command(d, args, origin).await,
        "update_providers" => update_providers(d).await,
        "update_skills" => update_skills(d).await,
        "update_config" => update_config(d).await,
        "update_remotes" => update_remotes(d).await,
        "update_ship" => update_ship(d).await,
        "update_agents" => update_agents(d).await,
        // SPEC's Goal: the standing instruction a session keeps answering.
        "set_goal" => set_goal(d, args, origin).await,
        "ls_goal" => ls_goal(d, args).await,
        "del_goal" => del_goal(d, args, origin).await,
        "set_state" => crate::state::set_state(d, args, origin).await,
        "get_state" => crate::state::get_state(d, args, origin).await,
        "ls_state" => crate::state::ls_state(d, args, origin).await,
        "del_state" => crate::state::del_state(d, args, origin).await,
        "set_alias" => crate::aliases::set_alias(d, args).await,
        "set_session_alias" => crate::aliases::set_session_alias(d, args, origin).await,
        "ls_alias" => crate::aliases::ls_alias(d, args).await,
        "del_alias" => crate::aliases::del_alias(d, args).await,
        // Checkpoints are server cmds; the command commits and stores its own row.
        "live_compact" => crate::checkpoint_cmd::live_compact(d, args, origin).await,
        "memorize" => crate::checkpoint_cmd::memorize(d, args, origin).await,
        "recall" => crate::checkpoint_cmd::recall(d, args, origin).await,
        // Every tool is a command: the registry decides what exists.
        name if d.agent.tools().get(name).is_some() => {
            crate::tool_cmd::dispatch_tool(d, name, args, origin.session()).await
        }
        // Published as a server command but unhandled: a catalog bug, named.
        other => Outcome::err(format!(
            "{other} is published as a server command but has no handler"
        )),
    };
    outcome.with_unescape(spec.unescape.clone())
}

/// Finds the command a call names, or says why it cannot run here.
///
/// # Invariant
///
/// Client commands are refused, not executed: the server cannot change a
/// caller's own state, and saying "unknown" would hide a catalog entry that is
/// right there in the greeting.
/// The one sentence a missing argument gets, so a rule enforced later reads the
/// same as one the catalog could state.
pub fn missing_arguments(name: &str, missing: &[String]) -> String {
    format!(
        "{name} is missing required argument(s): {}",
        missing.join(", ")
    )
}

pub fn resolve(catalog: &[CommandSpec], name: &str, args: &Args) -> Result<CommandSpec, Outcome> {
    let Some(spec) = catalog.iter().find(|c| c.name == name) else {
        return Err(Outcome::err(format!("unknown command {name:?}")));
    };
    if spec.target == CommandTarget::Client {
        return Err(Outcome::err(format!(
            "{name} runs in the client, not here: it changes the caller's own state"
        )));
    }
    let missing: Vec<String> = spec
        .args
        .iter()
        .filter(|a| a.required && !args.contains_key(&a.name))
        .map(|a| a.name.clone())
        .collect();
    if !missing.is_empty() {
        return Err(Outcome::err(missing_arguments(name, &missing)));
    }
    Ok(spec.clone())
}

/// Brings every string-only command argument to its canonical string shape.
fn coerce_command_arguments(spec: &CommandSpec, args: &mut Args) {
    for argument in &spec.args {
        if let Some(value) = args.get_mut(&argument.name) {
            crate::json_schema::coerce_strings(value, &argument_schema(argument));
        }
    }
}

/// The JSON Schema one catalog argument declares, either structured or from SPEC's type.
fn argument_schema(argument: &protocol::ArgSpec) -> serde_json::Value {
    if let Some(schema) = &argument.schema {
        return schema.clone();
    }
    let mut schema = json!({});
    if let Ok(types) = protocol::argtype::schema_types(&argument.type_of)
        && !types.is_empty()
    {
        schema["type"] = json!(types);
    }
    if let Some(items) = protocol::argtype::item_type(&argument.type_of) {
        schema["items"] = json!({ "type": items });
    }
    schema
}

impl Dispatch {
    /// Every command offered, from all four sources: the only list there is.
    pub async fn catalog(&self) -> Vec<CommandSpec> {
        let mut all = server_catalog(&self.sessions.remote_names());
        let tools = self.agent.tools();
        let scripts = self.scripts.commands().await;
        // A name this build implements is not a declaration's to take.
        let mut reserved: Vec<String> = all.iter().map(|spec| spec.name.clone()).collect();
        reserved.extend(scripts.iter().map(|spec| spec.name.clone()));
        reserved.extend(
            tools
                .iter()
                .filter(|tool| tool.forwards_to().is_none())
                .map(|tool| tool.name().to_string()),
        );
        let declared = self
            .declared
            .commands(&crate::content_commands::Publish {
                skills: tools.skills(),
                tools: &tools,
                reserved: &reserved,
            })
            .await;
        all.extend(declared);
        all.extend(crate::tool_cmd::catalog(&tools));
        all.extend(scripts);
        // A skill's functions are rows; one naming a declared command types its arguments.
        let declared_rows = crate::skill_commands::rows(&mut all);
        all.extend(declared_rows);
        // Skill-backed rows take the same sticky session as native commands.
        for spec in &mut all {
            if spec.skill.is_some() && !spec.args.iter().any(|arg| arg.name == "session") {
                spec.args.push(crate::skill_commands::session_arg());
            }
        }
        all
    }

    /// The catalog as clients see it: coercible string-only arguments are published as `any`.
    pub async fn offered_catalog(&self) -> Vec<CommandSpec> {
        let mut commands = self.catalog().await;
        for spec in &mut commands {
            for argument in &mut spec.args {
                let schema = argument_schema(argument);
                if crate::json_schema::requires_string(&schema) {
                    argument.type_of = "any".into();
                } else if protocol::argtype::schema_types(&argument.type_of)
                    .is_ok_and(|types| types == ["array"])
                    && protocol::argtype::item_type(&argument.type_of) == Some("string")
                {
                    argument.type_of = "list[any]".into();
                }
                if let Some(schema) = &mut argument.schema {
                    *schema = crate::json_schema::offered_schema(schema);
                }
            }
        }
        commands
    }
}

fn stated_remote_path(text: &str) -> Result<(Option<String>, String), String> {
    let stated = text.trim();
    if stated.is_empty() {
        return Ok((None, String::new()));
    }
    let stated = crate::space::stated(stated)?;
    Ok((stated.peer().map(str::to_string), stated.tail().to_string()))
}

async fn read_path(d: &Dispatch, args: &Args) -> Outcome {
    let (remote, path) = match stated_remote_path(args.word("path").unwrap_or("")) {
        Ok((remote, path)) if !path.is_empty() => (remote, path),
        Ok(_) => return Outcome::err("read_path needs a file path"),
        Err(why) => return Outcome::err(why),
    };
    let offset = args
        .word("offset")
        .and_then(|word| word.parse::<u64>().ok())
        .unwrap_or(0);
    match d.sessions.read_path(remote.as_deref(), &path, offset).await {
        Ok((bytes, next, eof)) => {
            let count = bytes.len();
            Outcome::ok_with(
                format!("read {count} bytes"),
                json!({
                    "data": crate::base64::encode(&bytes),
                    "offset": next,
                    "eof": eof,
                }),
            )
        }
        Err(error) => Outcome::err(error.to_string()),
    }
}

async fn list_paths(d: &Dispatch, args: &Args) -> Outcome {
    let (remote, path) = match stated_remote_path(args.word("path").unwrap_or("")) {
        Ok(placed) => placed,
        Err(why) => return Outcome::err(why),
    };
    match d.sessions.list_paths(remote.as_deref(), &path).await {
        Ok((read, entries)) => {
            let rows: Vec<serde_json::Value> = entries
                .into_iter()
                .map(|(name, directory)| json!({"name": name, "dir": directory}))
                .collect();
            let count = rows.len();
            // The directory really read, and the machine that read it: an entry is one
            // name after this directory's own slash.
            let named = crate::space::landed(remote.as_deref(), &format!("{read}/"));
            Outcome::ok_with(
                format!("{count} entries in {named:?}"),
                json!({"path": named, "entries": rows}),
            )
        }
        Err(e) => Outcome::err(e.to_string()),
    }
}

/// The session a command runs for: the one it names, else its caller's.
///
/// # Invariant
///
/// SPEC's `session: Session = caller()`: naming a session acts on that one, and omitting
/// it acts on the session the call was run from. See `docs/notes/server-commands.md`.
pub(crate) fn session_of(args: &Args, caller: Option<&str>) -> Option<String> {
    let named = args
        .word("session")
        .map(path_of)
        .filter(|name| !name.is_empty());
    named.or_else(|| caller.map(path_of).filter(|name| !name.is_empty()))
}

/// Whether a native command changes harness state and therefore belongs in history.
///
/// # Invariant
///
/// This is not a tool's workspace `writes` flag. Reads and name minting stay out of
/// the trajectory; state-changing commands are stored for the session they act on.
pub(crate) fn writes_harness_state(name: &str) -> bool {
    matches!(
        name,
        "send_message"
            | "mute_keepalive"
            | "set_raw_sse"
            | "new_session"
            | "set_session"
            | "del_session"
            | "interrupt_session"
            | "set_goal"
            | "del_goal"
            | "cancel"
            | "subscribe"
            | "del_subscription"
            | "set_schedule"
            | "del_schedule"
            | "trigger_event"
            | "request_evolve"
            | "evolve"
            | "new_channel"
            | "input_channel"
            | "del_channel"
            | "rename_channel"
            | "clone_session"
            | "sync_session"
            | "live_compact"
            | "memorize"
            | "recall"
    )
}

/// The session whose history records a harness-state command.
pub(crate) fn trajectory_session(cmd: &protocol::Cmd, caller: Option<&str>) -> Option<String> {
    if let Some(session) = session_of(&cmd.args, caller) {
        return Some(session);
    }
    let named = match cmd.name.as_str() {
        "set_session" | "new_session" | "interrupt_session" | "sync_session" => cmd.args.word("id"),
        "clone_session" => cmd.args.word("new_id"),
        _ => None,
    };
    named.map(path_of).filter(|name| !name.is_empty())
}

/// The session a command acts on, or the sentence a call that has none gets.
///
/// # Invariant
///
/// SPEC's `session = caller()`: a call that names one acts on that one, and a call that
/// names none acts on the session it runs from. One that has neither -- a window with
/// no shell behind it, a signal -- is told so, rather than acting on the empty name.
/// See `docs/notes/server-commands.md`.
pub(crate) fn caller_session(
    name: &str,
    args: &Args,
    caller: Option<&str>,
) -> Result<String, Outcome> {
    match session_of(args, caller) {
        Some(session) => Ok(session),
        None => Err(Outcome::err(format!(
            "{name} acts on a session, and neither the call nor its client named one: \
             name one, or run it from a session's shell, where `$GONGGA_SESSION` is set"
        ))),
    }
}

/// Enforces `harness_control=false` as a namespace boundary, not a sandbox.
pub(crate) fn guard_harness_control(
    d: &Dispatch,
    name: &str,
    args: &Args,
    caller: &str,
) -> Option<Outcome> {
    let Ok(handle) = d.sessions.get(caller) else {
        return None;
    };
    if handle.tuning().harness_control {
        return None;
    }
    let refusal = |what: &str| {
        Some(Outcome::err(format!(
            "harness_control=false confines {name} to the caller namespace {caller:?}; {what}"
        )))
    };
    let named = args.word("session").map(path_of);
    let target = match name {
        "send_message" | "get_trajectory" | "mute_keepalive" | "new_channel" | "new_channel_id"
        | "input_channel" | "rename_channel" | "ls_channel" | "del_channel" | "subscribe"
        | "del_subscription" | "ls_subscription" | "set_goal" | "del_goal" | "import_skill"
        | "del_skill" | "ls_skill" | "set_session_alias" => session_of(args, Some(caller)),
        "set_session" | "new_session" | "interrupt_session" | "sync_session" => {
            args.word("id").map(path_of)
        }
        "del_session" | "ls_session" | "ls_goal" => {
            let path = path_of(args.word("path").unwrap_or_default());
            if path.is_empty() {
                return refusal("an unfiltered server-wide path is not allowed");
            }
            Some(path)
        }
        "clone_session" => {
            for key in ["source", "new_id"] {
                if let Some(target) = args.word(key).map(path_of)
                    && !under(&target, caller)
                {
                    return refusal(&format!("{key}={target:?} is outside the namespace"));
                }
            }
            return None;
        }
        "events" => {
            if named.is_none() {
                return refusal("server-wide events are not allowed");
            }
            named
        }
        "set_state" | "get_state" | "ls_state" | "del_state" => {
            if matches!(crate::commands::flag_of(args, "instance"), Ok(Some(true))) {
                return refusal("instance-wide state is not allowed");
            }
            session_of(args, Some(caller))
        }
        "set_schedule" | "ls_schedule" | "del_schedule" | "trigger_event" | "request_evolve"
        | "evolve" | "update_providers" | "update_skills" | "update_config" | "update_remotes"
        | "update_ship" | "update_agents" | "cancel" | "set_raw_sse" => {
            return refusal("the command controls the whole harness");
        }
        _ => return None,
    };
    if let Some(target) = target
        && !under(&target, caller)
    {
        return refusal(&format!("target {target:?} is outside the namespace"));
    }
    None
}

/// Enables or disables raw SSE recording for every later model attempt.
async fn set_raw_sse(d: &Dispatch, args: &Args) -> Outcome {
    let enabled = match flag_of(args, "enabled") {
        Ok(Some(enabled)) => enabled,
        Ok(None) => return Outcome::err("--enabled is required"),
        Err(error) => return Outcome::err(format!("--enabled: {error}")),
    };
    d.agent.raw_sse.store(enabled, Ordering::SeqCst);
    let dir = crate::llm::raw_sse_dir(&d.agent.home);
    Outcome::ok_with(
        format!(
            "raw SSE recording {}",
            if enabled { "enabled" } else { "disabled" }
        ),
        json!({"enabled": enabled, "dir": dir}),
    )
}

/// Mutes a session's heartbeat, or clears the mute when `mute=false`.
async fn mute_keepalive(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let mute = match flag_of(args, "mute") {
        Ok(value) => value.unwrap_or(true),
        Err(e) => return Outcome::err(format!("--mute: {e}")),
    };
    let Some(name) = session_of(args, origin.session()) else {
        return Outcome::err(
            "mute_keepalive runs for a session: name one, or run it from a session's shell",
        );
    };
    let Ok(Some(row)) = d.store.get_session(&name) else {
        return Outcome::err(format!("no session named {name}"));
    };
    let result = if mute {
        d.store.mark_keepalive_handoff(row.id)
    } else {
        d.store.clear_keepalive_handoff(row.id)
    };
    match result {
        Ok(()) => Outcome::ok(format!(
            "keepalive {} for {name}",
            if mute { "muted" } else { "unmuted" }
        )),
        Err(e) => Outcome::err(format!("could not change the keepalive mute: {e}")),
    }
}

/// Whether the next message to one session is that session's first prompt.
///
/// # Invariant
///
/// The marker is a fact about the session -- no head row yet -- not about the sender: a
/// shim greets as `Origin::Client`, and gating on the origin made every handoff note an
/// `inject`.
fn first_prompt_for(store: &Store, session_id: i64) -> bool {
    store.prompt(session_id).ok().flatten().is_none()
}

async fn send_message(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let Some(message) = args.word("message").map(str::to_string) else {
        return Outcome::err("send_message requires a message");
    };
    let continue_turn = match flag_of(args, "continue") {
        Ok(value) => value.unwrap_or(true),
        Err(e) => return Outcome::err(format!("--continue: {e}")),
    };
    let Some(name) = session_of(args, origin.session()) else {
        return Outcome::err(
            "send_message runs for a session: name one, or run it from a session's shell",
        );
    };
    // A session with no prompt row takes this as its first prompt, whoever sent it.
    let first_prompt = d
        .sessions
        .get(&name)
        .map(|session| first_prompt_for(&d.store, session.id()))
        .unwrap_or(false);
    deliver(d, &name, message, first_prompt, continue_turn, false, None).await
}

/// Resolves a message's `@` references before it is stored.
///
/// # Invariant
///
/// A message is expanded once, so a stored row never carries a reference a later
/// retry would resolve differently. A session whose provider cannot be resolved still
/// takes its message: only the skills are expanded then. A `@file` the prompt row's
/// plan carries stays as written; one it does not, this message carries.
/// See `docs/notes/server-meta.md`.
async fn expand_message(
    d: &Dispatch,
    session: &crate::session::SessionHandle,
    message: String,
) -> Result<crate::meta::Expanded, String> {
    // Where this message's references are read: the machine the session stands on,
    // unless a reference names another.
    let space = session.space();
    let machines = crate::meta::Machines::of(&space, &d.sessions, session.name());
    let llm = d.agent.route(session.name(), &session.tuning()).ok();
    let llm = llm.as_ref().map(|(client, _, _)| client.as_ref());
    let home = session.cwd();
    let prompt = d.store.prompt(session.id()).map_err(|e| e.to_string())?;
    // No head yet: planning assumes a plan to come; opted-out assumes an empty plan.
    let empty: [String; 0] = [];
    let rooted = match prompt.as_ref() {
        Some(row) => Some(row.rooted.as_slice()),
        None => {
            let plan_on = session
                .tuning()
                .prefix_cache_plan
                .unwrap_or(d.agent.config.now().agent.prefix_cache_plan);
            if plan_on {
                None
            } else {
                Some(empty.as_slice())
            }
        }
    };
    Ok(crate::meta::expand(&d.store, &machines, &home, &message, llm, rooted).await)
}

/// Writes one turn under a gate the caller already holds, and runs it.
///
/// # Invariant
///
/// The gate is claimed before the durable write, so a second sender can only
/// inject, never spawn a competing turn.
fn turn_under_gate(
    d: &Dispatch,
    session: SessionHandle,
    name: &str,
    message: &crate::meta::Expanded,
    render: Option<&ToolResultRender>,
    gate: tokio::sync::OwnedMutexGuard<()>,
) -> Outcome {
    let epoch = session.cancel_epoch();
    match d.store.begin_turn(session.id(), name, message, render) {
        Ok((task, rows)) => {
            // Both rows are published before their position: the operator's line
            // and the plan notice behind it, if one landed.
            d.agent.announce_operator_rows(name, rows);
            spawn_turn(
                d,
                TurnWork {
                    session,
                    tasks: vec![task],
                    epoch,
                    gate,
                },
            );
            // Which of the two a wait is: a turn started now, or an inbox row.
            tracing::info!(session = %name, "message accepted: the turn starts now");
            Outcome::ok(format!("message accepted by {name}"))
        }
        Err(e) => Outcome::err(format!("could not record the pending turn: {e}")),
    }
}

/// Delivers one asynchronous result through the ordinary message branch.
///
/// # Invariant
///
/// Channel and detached results use `send_message` and `deliver`, never a private
/// pending-task write, so expansion, queueing and turn ownership have one path.
pub(crate) async fn deliver_injected(
    session: &str,
    message: String,
    continue_turn: bool,
    render: Option<ToolResultRender>,
) -> Result<(), String> {
    let Some(layer) = layer() else {
        return Err("the command layer is not installed".to_string());
    };
    layer
        .deliver_injected(session, message, continue_turn, render)
        .await
}

/// Delivers one asynchronous result through the ordinary message branch.
///
/// # Invariant
///
/// The message text is expanded, queued and delivered exactly like `send_message`.
/// The optional render metadata changes the provider wire item and UI event, never the
/// canonical display text.
pub(crate) async fn deliver_injected_with_render(
    d: &Dispatch,
    session: &str,
    message: String,
    continue_turn: bool,
    render: Option<ToolResultRender>,
) -> Result<(), String> {
    let handle = d.sessions.get(session).map_err(|e| e.to_string())?;
    let first_prompt = first_prompt_for(&d.store, handle.id());
    let outcome = deliver(
        d,
        session,
        message,
        first_prompt,
        continue_turn,
        true,
        render.as_ref(),
    )
    .await;
    if outcome.ok {
        Ok(())
    } else {
        Err(outcome.message)
    }
}

/// Delivers `message`: a turn when free, an inbox row when busy.
///
/// `continue_turn=false` writes context, not a turn.
///
/// # Invariant
///
/// The gate is claimed before the durable write, so a second sender can only
/// inject, never spawn a competing turn. Authorship and render metadata follow every
/// branch: a harness message stays harness-authored, and a late tool result stays a
/// rendered tool result whether it starts a turn, writes context, or queues.
pub(crate) async fn deliver(
    d: &Dispatch,
    name: &str,
    message: String,
    first_prompt: bool,
    continue_turn: bool,
    harness: bool,
    render: Option<&ToolResultRender>,
) -> Outcome {
    let session = match d.sessions.get(name) {
        Ok(s) => s,
        Err(e) => return Outcome::err(e.to_string()),
    };
    if session.is_deleted() {
        return Outcome::err(format!("session {name:?} is being deleted"));
    }
    let message = match expand_message(d, &session, message).await {
        Ok(message) => message.saying(harness),
        Err(e) => return Outcome::err(e),
    };
    // SPEC's `cancel` queues notices: a turn started in the stop window is cut by it.
    if d.shutting_down.load(Ordering::SeqCst) || d.shutdown.is_cancelled() {
        let payload = pending_payload(&message, name, first_prompt, continue_turn, render);
        return match d.store.add_pending_task(&name, "inject", &payload) {
            Ok(_) => {
                tracing::info!(
                    session = %name,
                    "message queued for the next start: the server is stopping"
                );
                Outcome::ok(format!(
                    "message queued for {name}; the server is stopping, so the next start \
                 reads it"
                ))
            }
            Err(e) => Outcome::err(format!("could not record the pending message: {e}")),
        };
    }
    // SPEC: a writing session opens its checkpoint before its first message; a
    // dream opens none.
    if session.mode() == crate::explore::Mode::All
        && session.dream_of().is_none()
        && let Err(e) = d.store.start_live_compact(session.id())
    {
        tracing::warn!(session = %name, error = %e, "could not open the live compact checkpoint");
    }
    if !continue_turn {
        let guard = session.try_claim();
        if guard.is_none() {
            return match d.store.add_pending_task(
                name,
                "inject",
                &pending_payload(&message, name, first_prompt, continue_turn, render),
            ) {
                Ok(_) => {
                    session.note_message();
                    Outcome::ok(format!(
                        "context queued for {name}; the running turn reads it at its next step"
                    ))
                }
                Err(e) => Outcome::err(format!("could not record the pending context: {e}")),
            };
        }
        return match d
            .store
            .append_context(session.id(), &message, first_prompt, render)
        {
            Ok(rows) => {
                d.agent.announce_operator_rows(name, rows);
                tracing::info!(session = %name, "context written: no turn was started");
                Outcome::ok(format!("context written for {name}; no turn was started"))
            }
            Err(e) => Outcome::err(format!("could not write the context: {e}")),
        };
    }
    if let Some(gate) = session.try_claim() {
        turn_under_gate(d, session, name, &message, render, gate)
    } else {
        // A first prompt into an emptied transcript is written now, not queued.
        if first_prompt && d.store.last_index(session.id()).unwrap_or_default() == 0 {
            return match d.store.write_first_prompt(session.id(), &message, render) {
                Ok(rows) => {
                    d.agent.announce_operator_rows(name, rows);
                    tracing::info!(
                        session = %name,
                        "first prompt written now: the running turn reads it at its next request"
                    );
                    Outcome::ok(format!(
                        "first prompt written for {name}; the running turn reads it at its \
                         next request"
                    ))
                }
                Err(e) => Outcome::err(format!("could not write the first prompt: {e}")),
            };
        }
        match d.store.add_pending_task(
            name,
            "inject",
            &pending_payload(&message, name, first_prompt, continue_turn, render),
        ) {
            Ok(_) => {
                session.note_message();
                tracing::info!(
                    session = %name,
                    "message queued: a running turn reads it at its next step boundary"
                );
                Outcome::ok(format!(
                    "message queued for {name}; the running command has been told to stop waiting"
                ))
            }
            Err(e) => Outcome::err(format!("could not record the pending message: {e}")),
        }
    }
}

/// The pending payload for one delivered message.
///
/// # Invariant
///
/// Render metadata is optional and lives beside the unchanged message text. It is
/// consumed by the provider wire item and UI publication, never by canonical display.
fn pending_payload(
    message: &crate::meta::Expanded,
    session: &str,
    first_prompt: bool,
    continue_turn: bool,
    render: Option<&ToolResultRender>,
) -> serde_json::Value {
    let mut payload = message.to_json();
    payload["session"] = json!(session);
    payload["continue"] = json!(continue_turn);
    if first_prompt {
        payload["first_prompt"] = json!(true);
    }
    if let Some(render) = render {
        payload["render"] = json!(render);
    }
    payload
}

/// Creates `name` the way `set_session` does, and answers why not when it will not.
///
/// # Invariant
///
/// A monitor's session comes into being here and nowhere else, so it starts on the
/// model and tuning a person named session starts on, except that monitoring dreams
/// by default. This is `set_session` with a name, a model when the caller drew one,
/// and that one default -- never a second creation path.
pub(crate) async fn create_session(
    d: &Dispatch,
    name: &str,
    model: Option<&str>,
) -> Result<(), String> {
    tuned_session(d, name, model, Some(true)).await
}

/// Applies `model` to a session that already exists, through the same command.
///
/// # Invariant
///
/// One door: a model a caller drew takes exactly the checks `--model` takes, because
/// it is the same body reading it.
pub(crate) async fn retune_session(d: &Dispatch, name: &str, model: &str) -> Result<(), String> {
    tuned_session(d, name, Some(model), None).await
}

async fn tuned_session(
    d: &Dispatch,
    name: &str,
    model: Option<&str>,
    dream: Option<bool>,
) -> Result<(), String> {
    let mut config = match model {
        Some(model) => serde_json::json!({ "model_config": { "model": model } }),
        None => serde_json::json!({}),
    };
    if let Some(dream) = dream {
        config["dream"] = serde_json::json!(dream);
    }
    let mut args = Args::new();
    args.insert("id", name.to_string());
    args.insert("config", config);
    let outcome = set_session(d, &args, None).await;
    if outcome.ok {
        Ok(())
    } else {
        Err(outcome.message)
    }
}

/// SPEC's mode guard: a session may only tighten its own mode.
///
/// # Invariant
///
/// Check modes against rows before writing. A session may only tighten its own mode. A session may not change another's mode, and a creator may not grant a looser mode than its own, including by default. The operator, whom no session names, is unrestricted. `asked` is `None` for an ordinary re-tune, which changes no mode.
fn guard_mode(
    store: &crate::store::Store,
    caller: &str,
    target: &str,
    asked: Option<crate::explore::Mode>,
) -> Result<(), String> {
    let row = store.get_session(target).ok().flatten();
    let Some(row) = row else {
        // A child may not exceed its caller's rights. A missing caller row reads as the default mode.
        let asked = asked.unwrap_or_default();
        let caller_mode = store
            .get_session(caller)
            .ok()
            .flatten()
            .map(|row| row.mode)
            .unwrap_or_default();
        return match asked.looser_than(caller_mode) {
            false => Ok(()),
            true => Err(format!(
                "session {caller} is in mode {} and may not create {target} in {}: a child is \
                 not a widening by another door. The operator can create it, or name a mode at \
                 least as tight",
                caller_mode.as_str(),
                asked.as_str()
            )),
        };
    };
    let Some(asked) = asked else {
        return Ok(());
    };
    if row.name == caller {
        return match asked.looser_than(row.mode) {
            false => Ok(()),
            true => Err(format!(
                "session {caller} is in mode {} and may not widen itself to {}: a session \
                 only tightens its own mode, all -> read -> chat. The operator widens",
                row.mode.as_str(),
                asked.as_str()
            )),
        };
    }
    Err(format!(
        "session {caller} may not change the mode of {target}: a session changes only its own. \
         The operator changes another session's"
    ))
}

async fn set_session(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    // Only id/config/mode/must_create cross the command boundary; flatten's flat names
    // are internal to the handler.
    for name in args.keys() {
        if !matches!(name.as_str(), "id" | "config" | "mode" | "must_create") {
            return Outcome::err(format!(
                "session command has no argument --{name}; session settings belong in --config"
            ));
        }
    }
    let mut owned = args.clone();
    let mut declared = crate::extensions::Patch::default();
    if let Some(raw) = owned.value("config").cloned() {
        match crate::session_config::flatten(&raw, &mut owned) {
            Ok(patch) => declared = patch,
            Err(refusal) => return Outcome::err(refusal),
        }
    }
    let args = &owned;
    let name = path_of(args.word("id").unwrap_or_default());
    // Whether the name is a name at all: the list draws one row per prefix.
    if let Some(refusal) = checked_path("session name", &name) {
        return Outcome::err(refusal);
    }
    // SPEC's `Workspace.worktree`, spelled `none` for a session that makes none.
    let asked_worktree = crate::worktree::requested(args.word("worktree"));
    // A caller that means to start its own session says so: a name collision
    // must never select another one's transcript.
    match flag_of(args, "must_create") {
        Ok(Some(true)) if d.store.get_session(&name).ok().flatten().is_some() => {
            return Outcome::err(format!(
                "a session named {name} already exists, and --must_create refuses to join it; pick a name of your own",
            ));
        }
        Ok(_) => {}
        Err(e) => return Outcome::err(e),
    }
    // Resolve the configured model now: a typo should fail the command that made it.
    let stated = match args.word("model") {
        None => None,
        Some(model) => match resolve_model(d, model) {
            Ok(entry) => Some(entry),
            Err(e) => return Outcome::err(e),
        },
    };
    // Three sources, never the config's `[model]`: what this command names, what
    // the row already carries, then the constant.
    let entry = match stated {
        Some(entry) => entry,
        None => match d.sessions.recorded_model(&name) {
            Some(model) => match resolve_model(d, &model) {
                Ok(entry) => entry,
                Err(e) => return Outcome::err(e),
            },
            None => {
                let stated_default = crate::config::DEFAULT_SESSION_MODEL;
                if stated_default.is_empty() {
                    // The catalog's sentence for a missing model, needed only when nothing
                    // else names one.
                    return Outcome::err(
                        "set_session is missing config.model_config.model, and no default model is configured"
                            .to_string(),
                    );
                }
                match resolve_model(d, stated_default) {
                    Ok(entry) => entry,
                    Err(e) => return Outcome::err(format!("DEFAULT_SESSION_MODEL: {e}")),
                }
            }
        },
    };
    let threshold = match args.word("ctx_limit") {
        None => None,
        Some(raw) => match parse_percent(raw) {
            Ok(v) => Some(v),
            Err(e) => return Outcome::err(e),
        },
    };
    // Absent, stated, stated-as-none: three answers, and only the last sends none.
    let cache_tier: Option<Option<String>> = match args.word("cache_tier") {
        None => None,
        Some(protocol::NONE_VALUE) => Some(None),
        Some(tier) => {
            if !entry.cache_ttl_tiers.contains_key(tier) {
                let mut known = entry.cache_ttl_tiers.keys().cloned().collect::<Vec<_>>();
                known.sort();
                known.push(protocol::NONE_VALUE.to_string());
                return Outcome::err(format!(
                    "config.model_config.cache_tier {tier:?} is not a tier this model declares: {}",
                    known.join(", ")
                ));
            }
            Some(Some(tier.to_string()))
        }
    };
    let dream = match flag_of(args, "dream") {
        Ok(value) => value,
        Err(e) => return Outcome::err(format!("config.dream: {e}")),
    };
    let harness_control = match flag_of(args, "harness_control") {
        Ok(value) => value,
        Err(e) => return Outcome::err(format!("config.harness_control: {e}")),
    };
    if harness_control == Some(true)
        && let Some(caller) = caller
        && let Ok(handle) = d.sessions.get(caller)
        && !handle.tuning().harness_control
    {
        return Outcome::err(
            "a session with harness_control=false cannot grant itself harness_control=true"
                .to_string(),
        );
    }
    // What this session may do to the workspace. Absent keeps what it had.
    let mode = match args.word("mode") {
        None => None,
        Some(raw) => match crate::explore::Mode::parse(raw) {
            Ok(mode) => Some(mode),
            Err(e) => return Outcome::err(format!("--mode: {e}")),
        },
    };
    // A session may only tighten its mode. The operator names no session. This covers commands and the shell's `gongga_cli`.
    if let Some(caller) = caller
        && let Err(refusal) = guard_mode(&d.store, caller, &name, mode)
    {
        return Outcome::err(refusal);
    }
    let live_enabled = match flag_of(args, "live_compact_enabled") {
        Ok(value) => value,
        Err(e) => return Outcome::err(format!("config.model_config.live_compact.enabled: {e}")),
    };
    // Zero would ask at every step; the interval is the threshold, not the switch.
    let live_interval = match count_of(args, "live_compact_interval_tokens") {
        Ok(None) => None,
        Ok(Some(tokens)) if tokens > 0 => Some(tokens as u64),
        Ok(Some(_)) => {
            return Outcome::err(
                "config.model_config.live_compact.interval_tokens takes a positive count of tokens: the interval is the threshold, not the switch"
                    .to_string(),
            );
        }
        Err(e) => {
            return Outcome::err(format!(
                "config.model_config.live_compact.interval_tokens: {e}"
            ));
        }
    };
    let compact_mode = match args.word("live_compact_mode") {
        None => None,
        Some(raw) => match crate::live_compact::CompactMode::parse(raw) {
            Some(mode) => Some(mode),
            None => {
                return Outcome::err(format!(
                    "config.model_config.live_compact.mode must be cut, mask or diff, not {raw:?}"
                ));
            }
        },
    };
    let prefix_plan = match flag_of(args, "prefix_cache_plan") {
        Ok(value) => value,
        Err(e) => return Outcome::err(format!("config.model_config.prefix_cache_plan: {e}")),
    };
    // A percentage needs a window; silently keeping the old budget would lie.
    let context = entry.context.or(d.agent.config.now().model.context);
    if let (Some(percent), None) = (threshold, context) {
        return Outcome::err(format!(
            "config.model_config.ctx_limit {percent}% needs a context window to be a percentage of, and \
         {} is not in the roster with a `context`",
            entry.model
        ));
    }
    // Invariant: `cwd` is a workspace's only placement field. See `server-session-config`.
    let stated_cwd = args.word("cwd").map(str::trim).filter(|c| !c.is_empty());
    let (asked_remote, stated_cwd) = match stated_cwd {
        Some(text) => match crate::space::stated(text) {
            Ok(stated) => (
                crate::session::RemoteAsk::Machine(stated.peer().map(str::to_string)),
                stated.directory().map(str::to_string),
            ),
            Err(why) => return Outcome::err(why),
        },
        None => (crate::session::RemoteAsk::Keep, None),
    };
    let stated_cwd = stated_cwd.as_deref();
    // The declared fields the row already holds: a delta keeps what it does not name.
    let mut stored_extensions: Option<String> = None;
    let (session, moved) = match d.store.get_session(&name).ok().flatten() {
        Some(row) => {
            stored_extensions = row.extensions.clone();
            if let Some(asked) = asked_worktree {
                let recorded = row.worktree.as_deref();
                if recorded != Some(asked) {
                    return Outcome::err(format!(
                        "session {name} was created with {}, and nothing here changes that: a \
                         worktree is made with the session that asked for it",
                        match recorded {
                            Some(worktree) => format!("the worktree {worktree:?}"),
                            None => "no worktree".to_string(),
                        }
                    ));
                }
            }
            let live = d.sessions.peek(&name);
            let here = live
                .as_ref()
                .map(|session| session.cwd())
                .unwrap_or_else(|| std::path::PathBuf::from(&row.cwd));
            let recorded_remote = row.remote.clone();
            let (remote_moves, lands) = match &asked_remote {
                crate::session::RemoteAsk::Keep => (false, recorded_remote.clone()),
                crate::session::RemoteAsk::Machine(named) => {
                    (named != &recorded_remote, named.clone())
                }
            };
            // Read from the destination's side: the session's directory here,
            // the server's on arrival, and the peer's when it moves.
            let to_here = lands.is_none();
            let base = if remote_moves {
                std::env::current_dir().unwrap_or_default()
            } else {
                here.clone()
            };
            let wanted_dir = stated_cwd.map(|asked| match to_here {
                true => crate::session::stated_directory(asked, &base),
                false => std::path::PathBuf::from(asked.trim()),
            });
            let cwd_moves = wanted_dir
                .as_deref()
                .is_some_and(|asked| !same_directory(asked, &here));
            if let Some(worktree) = &row.worktree
                && (remote_moves || cwd_moves)
            {
                return Outcome::err(format!(
                    "session {name} works in the worktree {worktree:?}, which is made with it \
                     and removed with it: it can be neither moved nor left on its own"
                ));
            }
            let session = match live {
                Some(session) => session,
                None => match d.sessions.get(&name) {
                    Ok(session) => session,
                    Err(e) => return Outcome::err(e.to_string()),
                },
            };
            if !remote_moves && !cwd_moves {
                (session, None)
            } else {
                if let Some(directory) = wanted_dir.as_deref() {
                    if let Err(e) = d
                        .sessions
                        .check_placement(lands.as_deref(), directory)
                        .await
                    {
                        return Outcome::err(e.to_string());
                    }
                }
                let stated = wanted_dir
                    .as_ref()
                    .map(|dir| dir.to_string_lossy().into_owned());
                let moved = match d
                    .sessions
                    .relocate(&session, asked_remote.clone(), stated.as_deref())
                    .await
                {
                    Ok(report) => report,
                    Err(e) => return Outcome::err(e.to_string()),
                };
                (session, Some(moved))
            }
        }
        None => {
            // Naming a session creates it: that is the only way to get one.
            let lands = match &asked_remote {
                crate::session::RemoteAsk::Keep => None,
                crate::session::RemoteAsk::Machine(named) => named.clone(),
            };
            // SPEC's `Workspace.worktree`: made in the session's own space, and before
            // its row, so a refusal leaves nothing behind.
            let space = match asked_worktree {
                None => None,
                Some(_) => match d.sessions.space_on(lands.as_deref()) {
                    Ok(space) => Some(space),
                    Err(e) => return Outcome::err(e.to_string()),
                },
            };
            let born = match (asked_worktree, &space) {
                (Some(asked), Some(space)) => {
                    let start = started_at(stated_cwd, space.is_local());
                    match make_worktree(space, &start, asked).await {
                        Ok(path) => Some((asked.to_string(), path)),
                        Err(e) => return Outcome::err(e),
                    }
                }
                _ => None,
            };
            if born.is_none()
                && let Some(stated) = stated_cwd
            {
                let directory = crate::session::placed_directory(
                    stated,
                    lands.as_deref(),
                    &std::env::current_dir().unwrap_or_default(),
                );
                if let Err(e) = d
                    .sessions
                    .check_placement(lands.as_deref(), &directory)
                    .await
                {
                    return Outcome::err(e.to_string());
                }
            }
            // A session born in a worktree works at its root: what it stated is the
            // checkout the branch was made in.
            let directory = born
                .as_ref()
                .map(|(_, path)| path.to_string_lossy().into_owned());
            match d.sessions.ensure_on(
                &name,
                directory.as_deref().or(stated_cwd),
                Some(&entry.model),
                lands.as_deref(),
                asked_worktree,
            ) {
                Ok(session) => (session, None),
                Err(e) => {
                    if let (Some((worktree, path)), Some(space)) = (&born, &space)
                        && let Err(left) = remove_worktree(space, worktree, path).await
                    {
                        tracing::warn!(
                            session = %name, worktree = %worktree, error = %left,
                            "a refused session's worktree was left behind"
                        );
                    }
                    return Outcome::err(e.to_string());
                }
            }
        }
    };

    let mut tuning = session.tuning();
    let mut changed = false;
    // Resolved here and stored, never inferred at display time, so the title and
    // the request read one word.
    let level = match args.word("thinking") {
        // Names no level: clears one earlier, rather than keeping it.
        Some(protocol::THINKING_DEFAULT) => entry.level_in_force(None),
        // Checked against the model this session runs on, so typos fail now.
        Some(raw) => match entry.reasoning_effort(raw) {
            Ok(level) => Some(level),
            Err(message) => return Outcome::err(message),
        },
        None => entry.level_in_force(tuning.thinking_effort.as_deref()),
    };
    if tuning.thinking_effort != level {
        tuning.thinking_effort = level;
        changed = true;
    }
    // Writing the session's own model is what keeps the config's out of its row.
    let model_changed = tuning.model.as_deref() != Some(entry.model.as_str());
    if model_changed {
        tuning.model = Some(entry.model.clone());
        changed = true;
    }
    if let Some(percent) = threshold {
        tuning.context_limit = Some(percent);
        changed = true;
    }
    let cache_changed = dream.is_some() || cache_tier.is_some();
    if let Some(value) = dream {
        tuning.dream = value;
    }
    let control_changed = harness_control.is_some();
    if let Some(value) = harness_control {
        tuning.harness_control = value;
    }
    if let Some(tier) = cache_tier {
        tuning.cache_tier = tier;
    }
    let live_changed = live_enabled.is_some() || live_interval.is_some() || compact_mode.is_some();
    if let Some(value) = live_enabled {
        tuning.live_compact_enabled = Some(value);
    }
    if let Some(tokens) = live_interval {
        tuning.live_compact_interval_tokens = Some(tokens);
    }
    if let Some(mode) = compact_mode {
        tuning.live_compact_mode = Some(mode);
    }
    let plan_changed = prefix_plan.is_some();
    if let Some(value) = prefix_plan {
        tuning.prefix_cache_plan = Some(value);
    }
    // Zero is not a threshold: enabled live compact needs a positive interval.
    let config = d.agent.config.now();
    let live_on = tuning
        .live_compact_enabled
        .unwrap_or(config.agent.live_compact_enabled);
    let live_interval_now = tuning
        .live_compact_interval_tokens
        .unwrap_or(config.agent.live_compact_interval_tokens);
    if live_on && live_interval_now == 0 {
        return Outcome::err(
            concat!(
                "config.model_config.live_compact.interval_tokens is the threshold, not the switch: enable live ",
                "compact only with a positive interval"
            )
            .to_string(),
        );
    }
    let compact_mode_now = tuning
        .live_compact_mode
        .unwrap_or(config.agent.live_compact_mode);
    if compact_mode_now == crate::live_compact::CompactMode::Mask
        && entry.api != crate::llm::MEMORY_MASK_API
    {
        return Outcome::err(format!(
            "memory mask mode requires endpoint api {:?}; use cut mode with this provider",
            crate::llm::MEMORY_MASK_API
        ));
    }
    if changed || cache_changed || live_changed || plan_changed || control_changed {
        // Persist before applying: a restart must restore what turns here read.
        if let Err(e) = d.store.set_session_tuning(
            session.id(),
            Some(&entry.model),
            tuning.context_limit,
            tuning.thinking_effort.as_deref(),
            &entry.model,
        ) {
            return Outcome::err(format!("could not save the session settings: {e}"));
        }
        if control_changed {
            if let Err(e) = d
                .store
                .set_session_harness_control(session.id(), tuning.harness_control)
            {
                return Outcome::err(format!("could not save harness_control: {e}"));
            }
        }
        if model_changed && let Err(e) = d.store.invalidate_memory_tokens(session.id()) {
            return Outcome::err(format!(
                "could not invalidate model-specific memory measurements: {e}"
            ));
        }
        if cache_changed {
            if let Err(e) =
                d.store
                    .set_session_cache(session.id(), tuning.cache_tier.as_deref(), tuning.dream)
            {
                return Outcome::err(format!("could not save the cache settings: {e}"));
            }
        }
        if plan_changed {
            if let Err(e) = d
                .store
                .set_session_prefix_cache_plan(session.id(), tuning.prefix_cache_plan)
            {
                return Outcome::err(format!("could not save the prefix cache plan setting: {e}"));
            }
        }
        if live_changed {
            if let Err(e) = d.store.set_session_live_compact(
                session.id(),
                &name,
                tuning.live_compact_enabled,
                tuning.live_compact_interval_tokens,
                tuning.live_compact_mode,
            ) {
                return Outcome::err(format!("could not save the live compact settings: {e}"));
            }
            if compact_mode_now.uses_mask() {
                let token_limit = entry.unmasked_context.or(entry.context).map(|context| {
                    crate::providers::tokens_for_percent(
                        context,
                        tuning
                            .context_limit
                            .unwrap_or(config.agent.context_limit_percent),
                    )
                });
                match d.store.enforce_limit(session.id(), token_limit, "config") {
                    Ok(enforced) => {
                        if !enforced.auto_masked.is_empty() {
                            d.agent.log_event(
                                Some(session.id()),
                                "memory_limit",
                                &json!({
                                    "cause": "config",
                                    "auto_masked": enforced.auto_masked,
                                    "view_generation": enforced.view_generation,
                                }),
                            );
                        }
                    }
                    Err(e) => {
                        return Outcome::err(format!(
                            "could not enforce the memory visibility limit: {e}"
                        ));
                    }
                }
            }
        }
        session.set_tuning(tuning.clone());
    }
    // A declared field lives in its own column: set replaces, null drops, absent keeps.
    if !declared.is_empty() {
        let merged = match crate::extensions::patched(stored_extensions.as_deref(), &declared) {
            Ok(merged) => merged,
            Err(refusal) => return Outcome::err(refusal),
        };
        if let Err(e) = d
            .store
            .set_session_extensions(session.id(), merged.as_deref())
        {
            return Outcome::err(format!("could not save the session's settings: {e}"));
        }
    }
    // Every mode change says so through the same appended-notice path.
    if let Some(mode) = mode.filter(|mode| *mode != session.mode()) {
        let previous = session.mode();
        // Plan finish (read -> all) opens the starting checkpoint.
        if mode == crate::explore::Mode::All
            && previous == crate::explore::Mode::Read
            && let Err(e) = d.store.start_live_compact(session.id())
        {
            return Outcome::err(format!("could not open the live compact checkpoint: {e:#}"));
        }
        if let Err(e) = d.store.set_session_mode(session.id(), mode.as_str()) {
            return Outcome::err(format!("could not save the session's mode: {e}"));
        }
        session.set_mode(mode);
        crate::explore::prime(session.explore(), session.cwd());
        if let Err(e) = d.store.add_pending_task(
            &name,
            "inject",
            &json!({
                "session": name,
                "message": crate::explore::mode_notice(crate::prompts::shared(), mode),
                "by": crate::store::BY_HARNESS,
                "notice": "explore",
            }),
        ) {
            tracing::warn!(session = %name, error = %e, "could not say the session's mode");
        }
    }
    crate::declared_subscriptions::reconcile(d, &name).await;
    publish_sessions(d);
    // No arm here: a heartbeat is owed only at a turn's end, and this is a config write.

    let cwd = session.cwd();
    // Confirms the write and stops: what the session runs on is its pane's title.
    let message = match &moved {
        None => format!("session is now {name}"),
        // Waiting for the turn answers the one caller that wants a move: the
        // agent, in the turn it is moving out of.
        Some(crate::session::MoveOutcome::Queued(request)) => format!(
            "session {name} will move to {} {} when its turn ends",
            request
                .remote
                .clone()
                .unwrap_or_else(|| "this machine".to_string()),
            match &request.cwd {
                Some(path) => format!("at {path}"),
                None => "where that endpoint starts".to_string(),
            }
        ),
        Some(crate::session::MoveOutcome::Applied(report)) => {
            // Silence is not stopped: a shell whose end could not be proved is said
            // so here, because nothing later will mention it.
            let unproved = match report.unconfirmed.len() {
                0 => String::new(),
                n => format!("; {n} shell(s) may still be running on the machine it left"),
            };
            // A moved remote shell has not connected yet: no directory to name,
            // and "at" and nothing would read as a failure.
            let where_now = if cwd.as_os_str().is_empty() {
                "where its endpoint starts".to_string()
            } else {
                format!("at {}", cwd.display())
            };
            format!(
                "session {name} moved to {} {where_now}, {} shell(s) ended{unproved}",
                d.sessions
                    .recorded_remote(&name)
                    .unwrap_or_else(|| "this machine".to_string()),
                report.ended
            )
        }
    };
    // A queued move has not happened, so the answer carries where the session is,
    // not where it was asked to go.
    let queued = matches!(moved, Some(crate::session::MoveOutcome::Queued(_)));
    Outcome::ok_with(
        message,
        json!({
            "session": name,
            "move_pending": queued,
            "cwd": cwd,
            "remote": d.sessions.recorded_remote(&name),
            "model": tuning.model,
            "context_limit": tuning.context_limit,
            "thinking_effort": tuning.thinking_effort,
            "mode": session.mode().as_str(),
        }),
    )
}

/// Whether two spellings name one directory, so a `--cwd` that agrees is not a move.
///
/// # Invariant
///
/// Comparing paths as strings would refuse `C:/work` against `C:\\work`, which name
/// one directory; this compares what the platform compares.
fn same_directory(spelled: &std::path::Path, actual: &std::path::Path) -> bool {
    if spelled == actual {
        return true;
    }
    // A canonicalising comparison answers "no" for a path that does not exist;
    // this flattens what the platform ignores.
    fn flatten(path: &std::path::Path) -> String {
        let text = path
            .to_string_lossy()
            .replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR)
            .trim_end_matches(std::path::MAIN_SEPARATOR)
            .to_string();
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    }
    flatten(spelled) == flatten(actual)
}

/// `--model` to a roster entry: the pair first, then a bare name.
fn resolve_model(d: &Dispatch, model: &str) -> Result<crate::providers::Entry, String> {
    match d.providers.resolve(model) {
        Ok(choice) => Ok(choice.entry),
        // A bare name is not an error the roster answers twice: the second
        // search runs only when the first found no pair.
        Err(e) => d
            .providers
            .resolve_by_name(model)
            .map(|c| c.entry)
            .ok_or_else(|| format!("model {model}: {e}")),
    }
}

/// One boolean argument: a JSON `true`, or the word a script's own line spells.
///
/// # Invariant
///
/// A boolean is a boolean on the wire; the word is read only because a script's line
/// spells its arguments as text. A stated `null` is the empty value of the type.
pub(crate) fn flag_of(args: &Args, key: &str) -> Result<Option<bool>, String> {
    match args.given(key) {
        protocol::Given::Nothing => Ok(None),
        protocol::Given::Null => Ok(Some(false)),
        protocol::Given::Value(value) => match (value.as_bool(), value.as_str()) {
            (Some(flag), _) => Ok(Some(flag)),
            (None, Some(word)) => parse_bool(word).map(Some),
            (None, None) => Err(format!("`{key}` takes a boolean, and this is {value}")),
        },
    }
}

/// One count argument: a JSON number, or the digits a script's own line spells.
pub(crate) fn count_of(args: &Args, key: &str) -> Result<Option<i64>, String> {
    match args.given(key) {
        protocol::Given::Nothing => Ok(None),
        protocol::Given::Null => Ok(Some(0)),
        protocol::Given::Value(value) => match (value.as_i64(), value.as_str()) {
            (Some(count), _) => Ok(Some(count)),
            (None, Some(word)) => word
                .trim()
                .parse::<i64>()
                .map(Some)
                .map_err(|_| format!("`{key}` takes a number, and {word:?} is not one")),
            (None, None) => Err(format!("`{key}` takes a number, and this is {value}")),
        },
    }
}

fn parse_bool(raw: &str) -> Result<bool, String> {
    match raw.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!(
            "expected {}, not {other:?}",
            protocol::SHOW_VALUES.join(" or ")
        )),
    }
}

/// `30%`, `30`, or `0` for "never notice"; anything else is refused, not rounded.
fn parse_percent(raw: &str) -> Result<u8, String> {
    let trimmed = raw.trim().trim_end_matches('%').trim();
    let value: u16 = trimmed.parse().map_err(|_| {
        format!("config.model_config.ctx_limit takes a percentage like `30%`, got {raw:?}")
    })?;
    if value > 100 {
        return Err(format!(
            "config.model_config.ctx_limit is a percentage of the context window, so it cannot exceed 100%; \
         got {raw}"
        ));
    }
    Ok(value as u8)
}

/// An inclusive window of `index` numbers, `first > last` meaning empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct IndexWindow {
    first: i64,
    last: i64,
}

/// A slice over row indexes; see `docs/notes/server-commands.md`.
fn parse_index_slice(raw: &str, last_index: i64) -> Result<IndexWindow, String> {
    let one = |part: &str, side: &str| -> Result<i64, String> {
        let part = part.trim();
        let n: i64 = part.parse().map_err(|_| {
            format!("range takes row indexes like `5:10` or `-5:`, got {part:?} in the {side}")
        })?;
        // Index starts at 1, so 0 is a typo written either way.
        if n == 0 {
            return Err(format!(
                "range counts row indexes from 1, or from -1 backwards; got 0 in the {side}"
            ));
        }
        // Negative counts back from the tail, like a Python index: -1 is the newest row.
        Ok(if n > 0 {
            n
        } else {
            last_index.saturating_add(n).saturating_add(1)
        })
    };

    let raw = raw.trim();
    // A second colon is a step (`1:2:3`), which names no range here.
    if raw.matches(':').count() > 1 {
        return Err(format!(
            "range takes one `start:end` range, not a step: got {raw:?}"
        ));
    }
    let window = match raw.split_once(':') {
        None => {
            let at = one(raw, "index")?;
            IndexWindow {
                first: at,
                last: at,
            }
        }
        Some((start, end)) => {
            if start.trim().is_empty() && end.trim().is_empty() {
                return Err("range needs a bound on one side, e.g. `-5:` or `:10`".into());
            }
            let first = if start.trim().is_empty() {
                1
            } else {
                one(start, "start")?
            };
            let last = if end.trim().is_empty() {
                last_index
            } else {
                one(end, "end")?
            };
            // Backwards as written is a typo; empty after clamping is an answer.
            if !start.trim().is_empty() && !end.trim().is_empty() && first > last {
                return Err(format!(
                    "range {raw} runs backwards: it starts at {first} and ends at {last}"
                ));
            }
            IndexWindow { first, last }
        }
    };

    // Clamp like a slice: asking for more than exists is fewer rows, not an error.
    let first = window.first.max(1);
    let last = window.last.min(last_index);
    Ok(IndexWindow { first, last })
}

/// A path in a namespace, spelled however the caller spelled it: `/a/b` is `a/b`.
///
/// # Invariant
///
/// A stored name carries no leading slash, so every path a command reads is brought
/// to that shape before it is compared or saved. SPEC spells the default channel
/// `/{bin}/default`, and Git Bash rewrites a leading `/` into one of this machine's.
/// This is the same reading `exec` gives its `id`.
pub(crate) fn path_of(raw: &str) -> String {
    raw.trim().trim_matches('/').to_string()
}

/// Why `name` may not be a `what`'s, or `None` when it may.
///
/// # Invariant
///
/// A name is `/`-separated segments with none of them empty, because the client draws one
/// row per prefix: `a//b` and `a/` have no row to be drawn on. One rule for every
/// path-keyed noun this catalog names -- a session, a schedule id -- so two of them cannot
/// disagree about which spellings are one name. See `docs/notes/server-session.md`.
pub fn checked_path(what: &str, name: &str) -> Option<String> {
    if name.is_empty() {
        return Some(format!("a {what} must not be empty"));
    }
    name.split('/').any(str::is_empty).then(|| {
        format!(
            "`{name}` has an empty segment: a {what} is `/`-separated segments \
             (`a/b/c`), with none of them empty"
        )
    })
}

/// Whether `name` is `path` itself or below it.
///
/// # Invariant
///
/// A path is a component, not a string prefix: `a/b` is under `a`, and `ab` is not.
/// Empty is every path, which is what "list them all" and "delete them all" mean.
pub(crate) fn under(name: &str, path: &str) -> bool {
    let path = path_of(path);
    path.is_empty()
        || name == path
        || name
            .strip_prefix(path.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
}

async fn ls_channel(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("ls_channel", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let prefix = path_of(args.word("path").unwrap_or_default());
    match d.agent.channels.list(&session).await {
        Ok(rows) => {
            let listed: Vec<serde_json::Value> = rows
                .into_iter()
                .filter(|row| row["id"].as_str().is_some_and(|id| under(id, &prefix)))
                .collect();
            if listed.is_empty() {
                return Outcome::ok(format!("{session}: no channel matches {prefix:?}"));
            }
            Outcome::ok(serde_json::Value::Array(listed).to_string())
        }
        Err(why) => Outcome::err(why),
    }
}

async fn del_channel(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("del_channel", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let id = path_of(args.word("id").unwrap_or_default());
    // SPEC: a path takes what is under it, so a name in the middle of one ends
    // every channel below it as well.
    let doomed: Vec<String> = match d.agent.channels.list(&session).await {
        Ok(rows) => rows
            .iter()
            .filter_map(|row| row["id"].as_str())
            .filter(|path| under(path, &id))
            .map(str::to_string)
            .collect(),
        Err(why) => return Outcome::err(why),
    };
    // An exact name is the single-channel case; anything else is a path taking what is
    // under it, even one channel.
    if doomed.iter().any(|path| path != &id) {
        let mut ended = 0;
        let mut failed: Vec<String> = Vec::new();
        for path in &doomed {
            match d.agent.channels.stop(&session, path).await {
                Ok(()) => ended += 1,
                Err(why) => failed.push(format!("{path}: {why}")),
            }
        }
        if failed.is_empty() {
            return Outcome::ok(format!(
                "ended {ended} channel(s) under {id:?}: {}",
                doomed.join(", ")
            ));
        }
        // Said, never dropped: a channel that refused to die is not an ended one.
        return Outcome::err(format!(
            "ended {ended} channel(s) under {id:?}: {}; did not end {}",
            doomed.join(", "),
            failed.join(", ")
        ));
    }
    // `stop` answers `Ok` once the row is gone, whether the program was still running.
    match d.agent.channels.stop(&session, &id).await {
        Ok(()) => Outcome::ok(format!("ended channel {id:?}")),
        Err(why) => Outcome::err(why),
    }
}

async fn rename_channel(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("rename_channel", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let path = path_of(args.word("id").unwrap_or_default());
    let new_path = path_of(args.word("new_id").unwrap_or_default());
    match d.agent.channels.rename(&session, &path, &new_path) {
        Ok(()) => Outcome::ok(format!("{path:?} is now {new_path:?}")),
        Err(why) => Outcome::err(why),
    }
}

async fn new_channel(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("new_channel", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let id = path_of(args.word("id").unwrap_or_default());
    let name = args.word("name").unwrap_or_default().to_string();
    let persistent = match flag_of(args, "persistent") {
        Ok(Some(persistent)) => persistent,
        Ok(None) => false,
        Err(why) => return Outcome::err(format!("--persistent: {why}")),
    };
    let handle = match d.sessions.get(&session) {
        Ok(handle) => handle,
        Err(e) => return Outcome::err(e.to_string()),
    };
    // The machine is the `cwd`'s: a channel runs where the call says, and a bare or omitted
    // `cwd` is the session's own.
    let (remote, cwd, _) = match crate::tools::channel_directory(
        args.word("cwd"),
        handle.remote_name().as_deref(),
        &handle.cwd(),
    ) {
        Ok(directory) => directory,
        Err(why) => return Outcome::err(why),
    };
    match d
        .agent
        .channels
        .start(
            &session,
            &name,
            &[],
            remote.as_deref(),
            &cwd,
            &handle.env(),
            persistent,
            &id,
        )
        .await
    {
        Ok(row) => Outcome::ok_with(
            format!("channel {id:?} started: {name}, pid {}", row.pid),
            json!({"id": id, "session": session, "program": name}),
        ),
        Err(why) => Outcome::err(why),
    }
}

/// The namespace a channel id is minted in when the call names none.
const CHANNEL_NAMESPACE: &str = "/channel";

/// Mints a channel name nobody holds: `<prefix>/<n>`, for the smallest free n.
///
/// # Invariant
///
/// The server is the only party that can say what is taken: `new_channel` refuses a name
/// in use, so a caller that made up its own would be racing every other caller of the
/// session. This is the same door `free_subscription_name` answers with, so both families
/// of names are minted one way (see [`first_free`]).
async fn new_channel_id(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("new_channel_id", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let namespace = args
        .word("prefix")
        .map(path_of)
        .filter(|prefix| !prefix.is_empty())
        .unwrap_or_else(|| CHANNEL_NAMESPACE.to_string());
    let rows = match d.agent.channels.list(&session).await {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(e),
    };
    let taken: std::collections::HashSet<String> = rows
        .iter()
        .filter_map(|row| row.get("id").and_then(|id| id.as_str()).map(str::to_string))
        .collect();
    let Some(id) = first_free(&format!("{namespace}/"), &taken) else {
        return Outcome::err(format!(
            "no free channel name under {namespace:?} in {session}"
        ));
    };
    Outcome::ok_with(
        format!("channel id {id} is free in {session}"),
        json!({"id": id, "session": session}),
    )
}

async fn input_channel(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("input_channel", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let id = path_of(args.word("id").unwrap_or_default());
    let input = args.word("input").unwrap_or_default().to_string();
    // The same question `exec` asks of a line it writes: a readable shape is
    // refused before the program sees it.
    if let Some(refusal) =
        crate::tools::destructive::refuses(crate::prompts::shared(), &d.agent.home, None, &input)
    {
        return Outcome::err(refusal);
    }
    let wait = match count_of(args, "wait") {
        Ok(None) => std::time::Duration::from_millis(30_000),
        Ok(Some(ms)) if ms >= 0 => std::time::Duration::from_millis(ms as u64),
        Ok(Some(ms)) => return Outcome::err(format!("--wait takes milliseconds, not {ms}")),
        Err(e) => return Outcome::err(e),
    };
    let until = args.word("until");
    match d
        .agent
        .channels
        .talk(&session, &id, Some(&input), wait, until, None, None, None)
        .await
    {
        // One `Result`, built by the one builder: `time`, `waited` and the rest.
        Ok(outcome) => {
            if (outcome.matched || outcome.exit.is_some())
                && let Err(why) = d.agent.channels.stop_after_end(&session, &id).await
            {
                return Outcome::err(why);
            }
            Outcome::ok_with(outcome.output.clone(), outcome.to_json())
        }
        Err(why) => Outcome::err(why),
    }
}

async fn ls_session(d: &Dispatch, args: &Args) -> Outcome {
    let prefix = path_of(args.word("path").unwrap_or_default());
    let rows = match d.store.list_sessions() {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(format!("could not read the sessions: {e}")),
    };
    let listed: Vec<serde_json::Value> = rows
        .into_iter()
        .filter(|row| under(&row.name, &prefix))
        .map(|row| {
            json!({
                "name": row.name,
                "status": format!("{:?}", row.status),
                "model": row.model,
                "cwd": row.cwd,
                "context_limit": row.context_limit,
                "thinking_effort": row.thinking_effort,
                "created_at": row.created_at,
                "updated_at": row.updated_at,
            })
        })
        .collect();
    if listed.is_empty() {
        return Outcome::ok(format!("no session matches {prefix:?}"));
    }
    Outcome::ok(serde_json::Value::Array(listed).to_string())
}

async fn ls_subscription(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("ls_subscription", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let prefix = args.word("path").map(str::to_string).unwrap_or_default();
    let rows = match d.store.subscriptions() {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(format!("could not read the subscriptions: {e}")),
    };
    let listed: Vec<serde_json::Value> = rows
        .into_iter()
        .filter(|row| row.session == session && under(&row.name, &prefix))
        .map(|row| {
            json!({
                "subscription": row.name,
                "pattern": row.pattern,
                "persistant": row.persistent,
                "action": row.action,
            })
        })
        .collect();
    if listed.is_empty() {
        return Outcome::ok(format!("{session}: no subscription matches {prefix:?}"));
    }
    Outcome::ok(serde_json::Value::Array(listed).to_string())
}

async fn get_trajectory(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let name = match caller_session("get_trajectory", args, caller) {
        Ok(name) => name,
        Err(refusal) => return refusal,
    };
    let session = match d.sessions.get(&name) {
        Ok(s) => s,
        Err(e) => return Outcome::err(e.to_string()),
    };
    // The one boolean reader: a JSON `true`, or the word a script's line spells.
    let replay = match flag_of(args, "replay") {
        Ok(flags) => flags.unwrap_or(false),
        Err(e) => return Outcome::err(format!("--replay: {e}")),
    };
    if replay {
        return replay_transcript(d, &name, &session, args);
    }
    let last_index = match d.store.last_index(session.id()) {
        Ok(v) => v,
        Err(e) => return Outcome::err(e.to_string()),
    };
    let window = match args.word("range") {
        None => IndexWindow {
            first: 1,
            last: last_index.max(1),
        },
        Some(raw) => match parse_index_slice(raw, last_index) {
            Ok(w) => w,
            Err(e) => return Outcome::err(e),
        },
    };
    // No size judgement: the channel says so if the answer cannot be carried.
    let t = match d
        .store
        .messages_between(session.id(), window.first, window.last)
    {
        Ok(t) => t,
        Err(e) => return Outcome::err(e.to_string()),
    };
    transcript_outcome(&name, t)
}

/// The transcript as a window draws it, plus the answer still being written.
///
/// # Invariant
///
/// A snapshot with its own stream position: rows, streaming parts and number are read
/// inside the bus's gate, so a client can tell which events it receives are already
/// here (`index <= as_of`) and which are news. Without the number a refill repeats or
/// loses the tail of an answer.
///
/// # Invariant
///
/// Only what a window draws: a notice is the server's own line and is skipped, and the
/// operator's messages come back as [`ResponsePart::Input`].
fn replay_transcript(
    d: &Dispatch,
    name: &str,
    session: &crate::session::SessionHandle,
    args: &Args,
) -> Outcome {
    // Read inside the gate, the end included: a later row's event is numbered above.
    let (as_of, read) = d.bus.as_of(|| {
        let last = d.store.last_index(session.id())?;
        let window = match args.word("range") {
            None => IndexWindow {
                first: 1,
                last: last.max(1),
            },
            // A range this build cannot read is a caller's mistake: refused here
            // rather than reported as a store failure.
            Some(raw) => parse_index_slice(raw, last).map_err(anyhow::Error::msg)?,
        };
        let rows = d
            .store
            .messages_between(session.id(), window.first, window.last)?;
        let through = window.last.min(last);
        let open = if through == last {
            session.open_parts()
        } else {
            Vec::new()
        };
        Ok::<_, anyhow::Error>((rows, open, window.first, through))
    });
    let (read, open, first, through) = match read {
        Ok(t) => t,
        Err(e) => return Outcome::err(e.to_string()),
    };
    let mut events: Vec<(Option<u64>, Event)> = read
        .messages
        .iter()
        .filter_map(|row| row_event(name, row).map(|event| (Some(row.index.max(0) as u64), event)))
        .collect();
    // Published and not yet stored: what a window that reconnected has no other copy of.
    for part in &open {
        if part.text.trim().is_empty() {
            continue;
        }
        events.push((
            None,
            Event::Response(ResponseEvent {
                session: name.to_string(),
                turn: part.turn,
                // An open item carries no step of its own: a window that
                // reconnected gets it as the step-0 item it began as.
                step: 0,
                part: part.part,
                text: part.text.clone(),
                done: false,
                item_id: part.item.clone(),
                index: part.index,
                call_id: part.call_id.clone(),
            }),
        ));
    }
    let count = events.len();
    let message = format!(
        "{count} event(s) at index {first}..{} in {name} (transcript ends at index {}, stream at {as_of})",
        read.last_index, read.last_index
    );
    Outcome::ok_with(
        message,
        json!({
            "session": name,
            "status": read.status,
            "last_index": read.last_index,
            "first_index": first,
            "through_index": through,
            "as_of": as_of,
            "replayed": true,
        }),
    )
    .with_events(events)
}

/// Copies one session's transcript into a free name, and tells every client.
///
/// # Invariant
///
/// A client's view of the copy is its view of the source: the session list is published
/// first, then the same rows as the events they streamed as.
/// See `docs/notes/server-commands.md`.
async fn clone_session(d: &Dispatch, args: &Args) -> Outcome {
    let source = path_of(args.word("id").unwrap_or_default());
    let name = path_of(args.word("new_id").unwrap_or_default());
    let dreamer = match flag_of(args, "dream_of") {
        Ok(value) => value.unwrap_or(false),
        Err(e) => return Outcome::err(format!("--dream_of: {e}")),
    };
    let dream = if dreamer {
        match d.store.get_session(&source) {
            Ok(Some(row)) => Some(Dream {
                source: row.id,
                generation: 0,
            }),
            Ok(None) => return Outcome::err(format!("no session named {source}")),
            Err(e) => return Outcome::err(format!("could not read {source}: {e}")),
        }
    } else {
        None
    };
    let report = match d.store.clone_session(&source, &name, dream) {
        Ok(report) => report,
        Err(e) => return Outcome::err(e.to_string()),
    };
    // List, then rows: what a copy written behind the server's back cannot send. See
    // `docs/notes/server-commands.md`.
    publish_sessions(d);
    match d.store.messages_between(report.id, 1, report.last_index) {
        Ok(transcript) => {
            for row in &transcript.messages {
                if let Some(event) = row_event(&name, row) {
                    d.bus.publish(event);
                }
            }
        }
        // The copy is already durable: a failed re-send is a report, not an undo.
        Err(e) => d.bus.publish(Event::Log {
            index: None,
            level: LogLevel::Warn,
            message: format!("{name} was cloned, but its rows were not re-sent: {e}"),
            session: None,
        }),
    }
    tracing::info!(session = %name, source = %source, rows = report.rows, "session cloned");
    Outcome::ok_with(
        format!(
            "cloned {} row(s) of {source} into {name} (transcript ends at index {})",
            report.rows, report.last_index
        ),
        json!({
            "session": source,
            "name": name,
            "rows": report.rows,
            "last_index": report.last_index,
        }),
    )
}

/// Re-sends a session's state as deltas after its rows were written directly.
///
/// # Invariant
///
/// The rows are already durable: this only publishes what a window needs to see them --
/// the same events a clone or a live turn sends -- so a failed re-send is a report, not an
/// undo. The transcript stamp goes last, and a stamp that moved backwards is a cut: a
/// window forgets what it drew and refills. See `docs/notes/server-commands.md`.
async fn sync_session(d: &Dispatch, args: &Args) -> Outcome {
    let name = path_of(args.word("id").unwrap_or_default());
    let session = match d.sessions.get(&name) {
        Ok(s) => s,
        Err(e) => return Outcome::err(e.to_string()),
    };
    let last_index = match d.store.last_index(session.id()) {
        Ok(v) => v,
        Err(e) => return Outcome::err(e.to_string()),
    };
    let window = match args.word("trajectory") {
        None => IndexWindow {
            first: 1,
            last: last_index.max(1),
        },
        Some(raw) => match parse_index_slice(raw, last_index) {
            Ok(w) => w,
            Err(e) => return Outcome::err(e),
        },
    };
    let transcript = match d
        .store
        .messages_between(session.id(), window.first, window.last)
    {
        Ok(t) => t,
        Err(e) => return Outcome::err(e.to_string()),
    };
    // List, then rows, then the stamp: what a write behind the server's back cannot send.
    publish_sessions(d);
    let mut sent = 0usize;
    for row in &transcript.messages {
        if let Some(event) = row_event(&name, row) {
            d.bus.publish(event);
            sent += 1;
        }
    }
    d.bus.publish(Event::Transcript {
        session: name.clone(),
        index: last_index,
        first: None,
    });
    tracing::info!(session = %name, rows = sent, last_index, "session synced");
    Outcome::ok_with(
        format!("synced {name}: re-sent {sent} row(s), transcript ends at index {last_index}"),
        json!({
            "session": name,
            "rows": sent,
            "last_index": last_index,
        }),
    )
}

/// Every skill a session's roots hold: the one walk that `ls_skill` reads too.
async fn list_skills(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let (named, space, cwd) = match session_of(args, caller) {
        Some(session) => match d.sessions.get(&session) {
            Ok(handle) => (session, handle.space(), handle.cwd()),
            Err(e) => return Outcome::err(e.to_string()),
        },
        // No session named: the server's own directory, as such a line reads it.
        None => (
            String::new(),
            crate::space::Space::local(),
            std::env::current_dir().unwrap_or_default(),
        ),
    };
    let imports = crate::tools::skill::imported(&d.sessions, &named).await;
    let rows: Vec<serde_json::Value> = crate::tools::skill::installed_in(&space, &cwd, &imports)
        .await
        .iter()
        .map(crate::tools::skill::found_row)
        .collect();
    Outcome::ok_with(
        format!(
            "{}: {} skill(s)",
            if named.is_empty() {
                "no session"
            } else {
                &named
            },
            rows.len()
        ),
        json!({"session": named, "skills": rows}),
    )
}

/// Every skill this session's roots hold, under `path`.
///
/// See `docs/notes/server-commands.md`.
///
/// # Invariant
///
/// One walk: the same `installed_in` that a skill call and `@skill(...)` read, so a
/// name this lists is a name `Cmd.skill` takes. `path` is a bucket's own word or a
/// skill's name, matched by component (`under`): `harness` is every skill the home
/// installed, `har` is nothing, and a nested skill answers to the directories under it.
async fn ls_skill(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("ls_skill", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let path = path_of(args.word("path").unwrap_or(""));
    let handle = match d.sessions.get(&session) {
        Ok(handle) => handle,
        Err(e) => return Outcome::err(e.to_string()),
    };
    let imports = crate::tools::skill::imported(&d.sessions, &session).await;
    let installed =
        crate::tools::skill::installed_in(&handle.space(), &handle.cwd(), &imports).await;
    let listed: Vec<serde_json::Value> = installed
        .iter()
        .filter(|skill| under(&skill.name, &path) || under(&skill.bucket, &path))
        .map(crate::tools::skill::found_row)
        .collect();
    if listed.is_empty() {
        return Outcome::ok(format!("{session}: no skill matches {path:?}"));
    }
    Outcome::ok(serde_json::Value::Array(listed).to_string())
}

/// SPEC's `import_skill`: a skill at any path, in this session's own namespace.
///
/// # Invariant
///
/// The import is a row of this session, not a file anywhere: nothing is copied or
/// installed, and `del_skill` takes it back whole. The path is validated once here;
/// what the skill *is* at call time stays the runner's one door. A second import of the
/// same name states it again with the new path. The row's delta carries the whole list.
/// See `docs/notes/server-tools-skill.md`.
async fn import_skill(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("import_skill", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let handle = match d.sessions.get(&session) {
        Ok(handle) => handle,
        Err(e) => return Outcome::err(e.to_string()),
    };
    let raw = args.word("path").unwrap_or("").trim();
    if raw.is_empty() {
        return Outcome::err(
            "import_skill needs a path: the directory holding SKILL.md, on any machine \
             this server configures",
        );
    }
    // The path's own machine; a bare one is read where the session stands, a relative
    // one off its cwd (SPEC `## Path`).
    let (space, plain) = match crate::space::machine_of(raw) {
        Some((name, plain)) => match d.sessions.space_on(name) {
            Ok(space) => (space, plain.to_string()),
            Err(e) => {
                return Outcome::err(format!("import_skill cannot reach {raw}: {e:#}"));
            }
        },
        None => (handle.space(), raw.to_string()),
    };
    let dir = space.spell(&handle.cwd(), &plain);
    let dir = dir.trim_end_matches(['/', '\\']).to_string();
    let skill_file = format!("{dir}/SKILL.md");
    let Some(bytes) = space.read_bytes(&skill_file).await else {
        return Outcome::err(format!(
            "{raw} holds no readable SKILL.md: a skill is a directory that states one"
        ));
    };
    let Ok(text) = String::from_utf8(bytes) else {
        return Outcome::err(format!("{skill_file} is not text this server can read"));
    };
    let declared = ::skill::declared_of(&text, &dir);
    let name = match args.word("name").map(str::trim).filter(|n| !n.is_empty()) {
        Some(named) => path_of(named),
        None => declared.0,
    };
    if name.is_empty() {
        return Outcome::err(format!(
            "{raw} declares no name and its directory spells none; state one with `name`"
        ));
    }
    let stored = crate::tools::skill::spelled(space.name(), &dir);
    let mut imports =
        crate::tools::skill::imports_of(d.sessions.skill_imports(&session).as_deref());
    match imports.iter_mut().find(|import| import.name == name) {
        Some(existing) => existing.path = stored.clone(),
        None => imports.push(crate::tools::skill::Imported {
            name: name.clone(),
            path: stored.clone(),
        }),
    }
    if let Err(e) = d.store.set_session_skills(
        handle.id(),
        Some(&crate::tools::skill::imports_json(&imports)),
    ) {
        return Outcome::err(format!("could not store the import: {e:#}"));
    }
    publish_sessions(d);
    Outcome::ok_with(
        format!("{session}: imported {name} from {stored}"),
        json!({"name": name, "path": stored, "bucket": "session"}),
    )
}

/// SPEC's `del_skill`: take one import back, leaving every installed layer untouched.
///
/// # Invariant
///
/// Only this session's row changes: an import that shadows an installed name leaves
/// that name resolving to the installed skill again, which is what the shadow always
/// meant. A name this session never imported is refused, not silently accepted.
async fn del_skill(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let session = match caller_session("del_skill", args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let handle = match d.sessions.get(&session) {
        Ok(handle) => handle,
        Err(e) => return Outcome::err(e.to_string()),
    };
    let name = path_of(args.word("name").unwrap_or(""));
    if name.is_empty() {
        return Outcome::err("del_skill needs a name: the import's own address");
    }
    let mut imports =
        crate::tools::skill::imports_of(d.sessions.skill_imports(&session).as_deref());
    let before = imports.len();
    imports.retain(|import| import.name != name);
    if imports.len() == before {
        return Outcome::err(format!(
            "{session} has no import named {name:?}; `ls_skill session` lists them"
        ));
    }
    let stored = match imports.is_empty() {
        true => None,
        false => Some(crate::tools::skill::imports_json(&imports)),
    };
    if let Err(e) = d.store.set_session_skills(handle.id(), stored.as_deref()) {
        return Outcome::err(format!("could not store the removal: {e:#}"));
    }
    publish_sessions(d);
    Outcome::ok(format!("{session}: import {name} removed"))
}

/// Runs one skill's function as the caller's session: a package's request on its stdin.
///
/// # Invariant
///
/// SPEC's `Cmd.skill`, and the one runner there is: the name is resolved here (a name
/// two roots spell is two skills), and what a skill *is* is decided in one place,
/// [`skill::Skills::run`]. The session argument is taken off before the function binds
/// its keyword arguments; universal tool arguments never reach this command door.
///
/// # Safety
///
/// A command never blocks on a coroutine function: the schema marks which are async,
/// and the refusal names the `exec` channel that may wait. An unmarked function stays
/// with the runner, which drives a coroutine to completion itself. See
/// `docs/notes/server-tools-skill.md`.
async fn skill_command(
    d: &Dispatch,
    id: &str,
    function: &str,
    args: &Args,
    caller: Option<&str>,
) -> Outcome {
    // Invariant: coerce session before skill loading selects it.
    let mut args = args.clone();
    if let Some(session) = args.get_mut("session") {
        crate::json_schema::coerce_strings(session, &json!({ "type": ["string", "null"] }));
    }
    let args = &args;
    let session = match caller_session(function, args, caller) {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let id = path_of(id);
    let handle = match d.sessions.get(&session) {
        Ok(handle) => handle,
        Err(e) => return Outcome::err(e.to_string()),
    };
    let imports = crate::tools::skill::imported(&d.sessions, &session).await;
    let roots = crate::tools::skill::installed_in(&handle.space(), &handle.cwd(), &imports).await;
    // One resolver, and the walk behind it is `ls_skill`'s.
    let Some(found) = roots.iter().find(|skill| skill.name == id) else {
        let known: Vec<String> = roots.iter().map(|skill| skill.name.clone()).collect();
        return Outcome::err(format!(
            "no skill is {id:?} here; `ls_skill` lists {}",
            if known.is_empty() {
                "none".to_string()
            } else {
                known.join(", ")
            }
        ));
    };
    // The program runs here, whatever machine the skill's file is on.
    let skill = ::skill::Skill {
        name: found.name.clone(),
        description: found.description.clone(),
        // The machine is the path's own word: the program runs here, on the plain path.
        path: std::path::PathBuf::from(
            crate::space::machine_of(&found.path)
                .map(|(_, plain)| plain)
                .unwrap_or(&found.path),
        ),
        bucket: crate::tools::skill::bucket_of(&found.bucket),
    };
    // The schema states async functions and one optional result path.
    let document = ::skill::schema_of(skill.dir()).ok();
    let function_schema = document
        .as_ref()
        .and_then(|document| document.get("functions"))
        .and_then(serde_json::Value::as_object)
        .and_then(|functions| functions.get(function));
    // A skill answers its top-level string at /output unless its schema names another path.
    let unescape = function_schema
        .and_then(|schema| schema.get("unescape"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .or_else(|| Some(crate::tools::SKILL_UNESCAPE.to_string()));
    let required = function_schema
        .and_then(|schema| schema.get("harness_control"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    if let Some(caller) = caller
        && let Ok(caller_handle) = d.sessions.get(caller)
        && !caller_handle.tuning().harness_control
    {
        let has_session_parameter = args.contains_key("session")
            || function_schema
                .and_then(|schema| schema.get("properties"))
                .and_then(serde_json::Value::as_object)
                .is_some_and(|properties| properties.contains_key("session"));
        if has_session_parameter {
            if !under(&session, caller) {
                return Outcome::err(format!(
                    "harness_control=false confines {id}.{function} to the caller namespace {caller:?}; target {session:?} is outside the namespace"
                ));
            }
        } else if required {
            return Outcome::err(format!(
                "{id}.{function} requires harness_control=true; caller {caller:?} is restricted"
            ));
        }
    }
    if function_schema
        .and_then(|schema| schema.get("async"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return Outcome::err(format!(
            "{id}.{function} is async; run it through exec with bin=\"gongga_cli\""
        ));
    }
    let table = d.agent.tools();
    let Some(skills) = table.skills() else {
        return Outcome::err(
            "a skill call is not carried: this build was given no skill programs".to_string(),
        );
    };
    let ctx = match crate::tool_cmd::context(&d.agent, &d.sessions, &d.store, &session, function) {
        Ok(ctx) => ctx,
        Err(why) => return Outcome::err(why),
    };
    // `session` is the caller's sticky argument, never the function's own.
    let mut own = args.clone();
    own.remove("session");
    // Invariant: a skill's declared string parameters accept the same coerced input as
    // native command and tool arguments.
    if let Some(schema) = function_schema {
        let mut schema = schema.clone();
        if let Some(defs) = document.as_ref().and_then(|document| document.get("$defs")) {
            schema["$defs"] = defs.clone();
        }
        let mut value = own.as_json();
        crate::json_schema::coerce_strings(&mut value, &schema);
        if let serde_json::Value::Object(table) = value {
            own = table.into_iter().collect();
        }
    }
    let outcome = skills.run(&skill, function, &own.as_json(), &ctx).await;
    match outcome.ok {
        true => Outcome::ok(crate::tools::answer_text(&outcome.output)),
        false => Outcome::err(crate::tools::answer_text(&outcome.output)),
    }
    .with_unescape(unescape)
}

/// Runs one command the content declares: the skill's function, as the caller's session.
///
/// # Invariant
///
/// One implementation: a declared command is a skill call under a shorter name, so this
/// only says which skill and which function. `skill_command` is the door every skill
/// call goes through, and nothing here knows a skill by any other route.
async fn declared_command(
    d: &Dispatch,
    route: &crate::content_commands::Route,
    args: &Args,
    caller: Option<&str>,
) -> Outcome {
    skill_command(d, &route.skill, &route.function, args, caller).await
}

/// Arms a pattern, and answers with what it armed.
///
/// # Invariant
///
/// The session is the caller's, never the `--event` pattern's: a pattern names
/// what to watch, and the caller is who hears about it. Refusing without a caller
/// is deliberate -- a subscription with no addressee would match, fire, and tell
/// nobody, which is the one failure a registry cannot notice by itself.
async fn subscribe(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let pattern = args.word("pattern").unwrap_or("").trim();
    if pattern.is_empty() {
        return Outcome::err(
            "subscribe needs a pattern over event names, e.g. `turn_end`".to_string(),
        );
    }
    let given = session_of(args, caller);
    let Some(session) = given.filter(|name| !name.trim().is_empty()) else {
        return Outcome::err(
            "subscribe notices a session, and neither the call nor its client named one: \
         run it from a session's shell, where `$GONGGA_SESSION` is set",
        );
    };
    let session = session.trim().to_string();
    match d.store.get_session(&session) {
        Ok(Some(_)) => {}
        Ok(None) => return Outcome::err(format!("no session named {session:?} to notice")),
        Err(e) => return Outcome::err(e.to_string()),
    }
    let action = match args.value("cmds") {
        Some(raw) => match parse_cmds(raw) {
            Ok(action) => action,
            Err(why) => return Outcome::err(why),
        },
        None => {
            return Outcome::err(format!(
                "subscribe runs commands on a match: `subscribe <pattern> <cmds>` \
             {session}"
            ));
        }
    };
    let action = match args.value("when") {
        Some(raw) => match raw.as_object() {
            Some(map) => crate::subscriptions::Action {
                when: Some(map.clone()),
                ..action
            },
            None => {
                return Outcome::err(
                    "`when` is an object of event field to the value it must equal".to_string(),
                );
            }
        },
        None => action,
    };
    let persistent = match flag_of(args, "persistant") {
        Ok(value) => value.unwrap_or(false),
        Err(_) => {
            return Outcome::err(format!(
                "--persistant takes {}",
                protocol::SHOW_VALUES.join(" or ")
            ));
        }
    };
    let named = args.word("id").map(path_of).filter(|name| !name.is_empty());
    let name = match named {
        Some(name) => name,
        None => match free_subscription_name(d, &session) {
            Ok(name) => name,
            Err(e) => return Outcome::err(e),
        },
    };
    let names: Vec<&str> = action.cmds.iter().map(|cmd| cmd.name.as_str()).collect();
    let what = names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(" then ");
    match d
        .subscriptions
        .arm(&session, &name, pattern, persistent, Some(action.clone()))
        .await
    {
        Ok(row) => {
            tracing::info!(
                session = %session, subscription = row.id, name = %name, pattern = %pattern,
                cmds = ?names, persistent, "subscribed"
            );
            Outcome::ok_with(
                format!(
                    "subscription `{name}` armed: a match of `{pattern}` runs {what} in \
                 {session}{}",
                    if persistent { ", every time" } else { " once" }
                ),
                json!({
                    "id": row.id,
                    "session": session,
                    "subscription": name,
                    "event": pattern,
                    "cmds": names,
                    "persistant": persistent,
                }),
            )
        }
        Err(e) => Outcome::err(e),
    }
}

/// What a match runs, from the one argument the row gives it.
///
/// # Invariant
///
/// An object is the whole call (`{"name":…,"args":{…}}`), and a bare word is a name
/// with no arguments: the same two shapes `exec` takes for a cmd's `args`.
/// What `cmds` names: one command, or a list of them, each a name or a whole call.
///
/// # Invariant
///
/// A string is a command by name, an object is a call, and an array is the list -- never
/// read as anything else, so a caller that meant a list of one does not get one command
/// with a strange name.
fn parse_cmds(value: &serde_json::Value) -> Result<crate::subscriptions::Action, String> {
    let cmds = match value {
        serde_json::Value::Array(items) => {
            if items.is_empty() {
                return Err("`cmds` needs at least one command to run on a match".to_string());
            }
            items
                .iter()
                .map(parse_one_cmd)
                .collect::<Result<Vec<_>, String>>()?
        }
        one => vec![parse_one_cmd(one)?],
    };
    Ok(crate::subscriptions::Action { cmds, when: None })
}

/// A job's commands, with the session they belong to named where a command leaves it out.
///
/// # Invariant
///
/// SPEC's Sticky rule, run once at registration because a job has no client to run it:
/// an argument the catalog declares sticky `session`, which the call leaves out, is
/// filled with the job's own session. A name this catalog does not know is left as
/// written -- the fire's own refusal is where a command that cannot run says so.
fn named_for(
    session: &str,
    mut action: crate::subscriptions::Action,
    catalog: &[CommandSpec],
) -> crate::subscriptions::Action {
    for cmd in &mut action.cmds {
        let Some(spec) = catalog.iter().find(|spec| spec.name == cmd.name) else {
            continue;
        };
        for arg in &spec.args {
            if arg.kind.as_deref() == Some("session") && !cmd.args.contains_key(&arg.name) {
                cmd.args.insert(arg.name.clone(), json!(session));
            }
        }
    }
    action
}

fn parse_one_cmd(value: &serde_json::Value) -> Result<crate::subscriptions::Command, String> {
    if let Some(text) = value.as_str() {
        let text = text.trim();
        if text.is_empty() {
            return Err("subscribe needs a command to run on a match".to_string());
        }
        return Ok(crate::subscriptions::Command {
            name: text.to_string(),
            args: Args::new(),
            skill: None,
        });
    }
    let name = value
        .get("name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            "a command needs a `name`: {\"name\": \"send_message\", \"args\": {}}".to_string()
        })?;
    let table = match value.get("args") {
        None => Args::new(),
        Some(given) => {
            Args::from_json(given.clone()).map_err(|why| format!("`cmds.args` {why}"))?
        }
    };
    let skill = value
        .get("skill")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|skill| !skill.is_empty())
        .map(str::to_string);
    Ok(crate::subscriptions::Command {
        name: name.to_string(),
        args: table,
        skill,
    })
}

/// The first `<prefix><n>` nobody holds, for the smallest n that is free.
///
/// # Invariant
///
/// The names one session holds are a finite set, so one of `1..` is free; `None` is that
/// arithmetic going wrong, and the caller refuses rather than unwrapping it.
fn first_free(prefix: &str, taken: &std::collections::HashSet<String>) -> Option<String> {
    (1u64..)
        .map(|n| format!("{prefix}{n}"))
        .find(|name| !taken.contains(name.as_str()))
}

/// The first `sub<n>` this session is not using, for a call that named no subscription.
fn free_subscription_name(d: &Dispatch, session: &str) -> Result<String, String> {
    let rows = d
        .store
        .subscriptions()
        .map_err(|e| format!("could not read the armed subscriptions: {e}"))?;
    let taken: std::collections::HashSet<String> = rows
        .into_iter()
        .filter(|row| row.session == session)
        .map(|row| row.name)
        .collect();
    first_free("sub", &taken).ok_or_else(|| "no free subscription name".to_string())
}

/// Drops a subscription, or every one under a path; the caller drops its own.
async fn del_subscription(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let path = path_of(args.word("path").unwrap_or(""));
    let given = session_of(args, caller);
    let Some(caller) = given.filter(|name| !name.trim().is_empty()) else {
        return Outcome::err(
            "del_subscription drops what a session armed, and neither the call nor its \
         client named one: run it from a session's shell, where `$GONGGA_SESSION` is set",
        );
    };
    let caller = caller.trim();
    // SPEC: a path takes what is under it -- `hook/` drops `hook/a` and `hook/a/b`.
    let doomed: Vec<String> = match d.store.subscriptions() {
        Ok(rows) => rows
            .into_iter()
            .filter(|row| row.session == caller && under(&row.name, &path))
            .map(|row| row.name)
            .collect(),
        Err(e) => return Outcome::err(format!("could not read the subscriptions: {e}")),
    };
    if doomed.is_empty() {
        return Outcome::err(format!("no subscription named {path:?} for {caller}"));
    }
    let mut dropped = 0;
    for name in &doomed {
        match d.subscriptions.disarm_name(caller, name).await {
            Ok(n) => dropped += n,
            Err(e) => return Outcome::err(e),
        }
    }
    Outcome::ok(format!(
        "dropped {dropped} subscription(s) under {path:?}: {}",
        doomed.join(", ")
    ))
}

/// `set_schedule`: states a job that runs commands at an instant, and again every `days`.
///
/// # Invariant
///
/// The id is the job. Stating it again updates its time, window, days, and commands rather than adding a row. Write the row before arming the wait, so a stop between them loses no job. Commands run in the caller's session because a command runs as somebody.
async fn set_schedule(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let name = match caller_session("set_schedule", args, origin.session()) {
        Ok(name) => name,
        Err(refusal) => return refusal,
    };
    let id = path_of(args.word("id").unwrap_or_default());
    if let Some(refusal) = checked_path("schedule id", &id) {
        return Outcome::err(refusal);
    }
    let time = match count_of(args, "time") {
        Ok(Some(time)) => time,
        Ok(None) => {
            return Outcome::err(
                "set_schedule needs `time`: how many milliseconds from now the first fire is",
            );
        }
        Err(e) => return Outcome::err(format!("--time: {e}")),
    };
    if time < 0 {
        return Outcome::err(format!(
            "`time` counts forward from this call, and {time} milliseconds is before it"
        ));
    }
    let window = match count_of(args, "window") {
        Ok(Some(window)) if window < 0 => {
            return Outcome::err(format!(
                "`window` is how long past the instant a fire is still owed, and {window} \
                 milliseconds is before it"
            ));
        }
        Ok(Some(window)) => Some(window),
        Ok(None) => None,
        Err(e) => return Outcome::err(format!("--window: {e}")),
    };
    let days = match count_of(args, "days") {
        Ok(Some(days)) => days,
        Ok(None) => return Outcome::err("set_schedule needs `days`: 0 fires once, 1 fires daily"),
        Err(e) => return Outcome::err(format!("--days: {e}")),
    };
    if days < 0 {
        return Outcome::err(format!(
            "`days` is a period, and {days} is not one: 0 fires once"
        ));
    }
    let action = match args.value("cmds") {
        Some(raw) => match parse_cmds(raw) {
            Ok(action) => action,
            Err(why) => return Outcome::err(why),
        },
        None => {
            return Outcome::err(format!(
                "set_schedule runs commands: `set_schedule <id> <time> <days> <cmds> \
                 [--window <ms>]` in {name}"
            ));
        }
    };
    let action = named_for(&name, action, &d.catalog().await);
    let row = match d.store.get_session(&name) {
        Ok(Some(row)) => row,
        Ok(None) => return Outcome::err(format!("no session named {name} to run the job in")),
        Err(e) => return Outcome::err(e.to_string()),
    };
    // Whether this states a job or states it again: the answer and the log both say which.
    let restated = match d.store.schedule(&id) {
        Ok(job) => job.is_some(),
        Err(e) => return Outcome::err(format!("could not read schedule {id:?}: {e}")),
    };
    let fire_at = crate::store::now_millis().saturating_add(time);
    let job = match d.schedules.set(&name, &id, fire_at, window, days, &action) {
        Ok(job) => job,
        Err(e) => return Outcome::err(e),
    };
    d.agent.log_event(
        Some(row.id),
        "schedule_set",
        &json!({
            "id": job.id,
            "session": job.session,
            "fire_at": job.fire_at,
            "window": job.window_ms,
            "days": job.days,
            "restated": restated,
        }),
    );
    let what = job
        .names()
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(" then ");
    let when = crate::clock::at(job.fire_at.max(0) as u64 / 1000);
    let repeat = if days == 0 {
        "once".to_string()
    } else {
        format!("every {days} day(s)")
    };
    let open = match job.window_ms {
        Some(window) => format!("owed until {window} ms past it"),
        None => "owed however late the machine wakes".to_string(),
    };
    Outcome::ok_with(
        format!(
            "schedule {:?} {}: a fire runs {what} in {}, first at {when}, {open}, {repeat}",
            job.id,
            if restated { "restated" } else { "set" },
            job.session
        ),
        job.to_json(),
    )
}

/// `ls_schedule`: the jobs whose own id sits under a path -- a prefix listing.
///
/// # Invariant
///
/// The prefix is the job's **id**, never the session that owns it: the id is the job's own
/// name, so `/wake` names `/wake/1` and `/wake/2` whatever session each runs in. The row
/// states its session, which is who a fire runs in and is not the same question.
async fn ls_schedule(d: &Dispatch, args: &Args) -> Outcome {
    let prefix = path_of(args.word("path").unwrap_or_default());
    let rows = match d.store.schedules() {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(format!("could not read the schedules: {e}")),
    };
    let listed: Vec<serde_json::Value> = rows
        .into_iter()
        .filter(|job| under(&job.id, &prefix))
        .map(|job| job.to_json())
        .collect();
    if listed.is_empty() {
        return Outcome::ok(if prefix.is_empty() {
            "no schedule is set".to_string()
        } else {
            format!("no schedule below {prefix:?}")
        });
    }
    Outcome::ok(serde_json::Value::Array(listed).to_string())
}

/// `del_schedule`: stops the one job **at** an id, and the fires it already ran stay.
///
/// # Invariant
///
/// The path names one job exactly and never a subtree: unlike `ls_schedule`, which asks
/// what is *below* a path, this asks what *is* that path. A job whose id only starts the
/// same way -- `/wake/1` when the call says `/wake` -- is a different job and stays.
async fn del_schedule(d: &Dispatch, args: &Args) -> Outcome {
    let id = path_of(args.word("id").unwrap_or_default());
    if let Some(refusal) = checked_path("schedule id", &id) {
        return Outcome::err(refusal);
    }
    let job = match d.store.schedule(&id) {
        Ok(Some(job)) => job,
        Ok(None) => return Outcome::ok(format!("no schedule {id:?}")),
        Err(e) => return Outcome::err(format!("could not read schedule {id:?}: {e}")),
    };
    match d.store.delete_schedule(&id) {
        Ok(true) => {}
        Ok(false) => return Outcome::ok(format!("no schedule {id:?}")),
        Err(e) => return Outcome::err(format!("could not drop schedule {id:?}: {e}")),
    }
    let session_id = d
        .store
        .get_session(&job.session)
        .ok()
        .flatten()
        .map(|r| r.id);
    d.agent.log_event(
        session_id,
        "schedule_deleted",
        &json!({"id": job.id, "session": job.session}),
    );
    Outcome::ok(format!(
        "dropped schedule {:?} of {}: {}",
        job.id,
        job.session,
        job.names().join(", ")
    ))
}

/// Republishes the model table and the catalog arguments derived from it.
///
/// # Invariant
///
/// This is the one publication door for provider state, whether an explicit
/// `update_providers` call or a finished discovery script asks for it.
pub(crate) async fn republish_providers(d: &Dispatch) {
    tracing::info!("provider roster republished");
    d.bus.publish(protocol::Event::Models {
        models: crate::providers::model_table(),
    });
    d.bus.publish(protocol::Event::Commands {
        commands: d.offered_catalog().await,
    });
}

/// SPEC's `update_providers`: re-read the roster and keystore, then republish.
async fn update_providers(d: &Dispatch) -> Outcome {
    let before = crate::providers::roster().generation();
    let joined = tokio::task::spawn_blocking(crate::providers::refresh).await;
    let catalog = match joined {
        Ok(catalog) => catalog,
        Err(e) => return Outcome::err(format!("the provider refresh did not finish: {e}")),
    };
    let changed = catalog.generation() != before;
    if changed {
        republish_providers(d).await;
    }
    if let Some(problem) = catalog.problem() {
        return Outcome::err(format!(
            "the provider files still do not parse; the last good roster stays in force: {problem}"
        ));
    }
    Outcome::ok(format!(
        "providers and keys re-read at generation {}; models and commands {}",
        catalog.generation(),
        if changed {
            "were republished"
        } else {
            "were unchanged"
        }
    ))
}

/// The harness's refresh after it wrote community files: the roster and the
/// skills both follow through their own doors.
///
/// # Invariant
///
/// The roster republishes only when its facts changed; the catalog always re-reads,
/// because linking may have written skills even when the sync failed.
pub(crate) async fn refresh_community(d: &Dispatch) {
    let before = crate::providers::roster().generation();
    if let Ok(catalog) = tokio::task::spawn_blocking(crate::providers::refresh).await
        && catalog.generation() != before
    {
        republish_providers(d).await;
    }
    refresh_catalog(d).await;
}

/// Republishes the command catalog: the one door every catalog refresh goes through.
///
/// # Invariant
///
/// No stamp check and no poll: a skill's `update_skills` call, or the harness writing the
/// files itself, asks for this. See `docs/notes/server-ship.md`.
pub(crate) async fn refresh_catalog(d: &Dispatch) {
    tracing::info!("catalog republished");
    d.bus.publish(protocol::Event::Commands {
        commands: d.offered_catalog().await,
    });
}

/// What one explicit config read installed.
pub(crate) struct ConfigRefresh {
    pub read: u64,
    pub catalog_changed: bool,
}

/// The one door for a config read and every state derived from it.
///
/// # Invariant
///
/// No reader checks a stamp or polls the file. A successful read installs the
/// config, tool registry and prompt snapshot together; the catalog is republished
/// only when its contents changed. See `docs/notes/server-config.md`.
pub(crate) async fn refresh_config(d: &Dispatch) -> Result<ConfigRefresh, String> {
    let path = d.agent.config.path().to_path_buf();
    let missing = crate::prompts::missing_in(&path);
    if !missing.is_empty() {
        return Err(format!(
            "{} says nothing about {missing:?}; the last good config stands",
            path.display()
        ));
    }
    let before = crate::commands::catalog_value(d.offered_catalog().await);
    let config = d
        .agent
        .config
        .reload()
        .map_err(|e| format!("could not re-read {}: {e:#}", path.display()))?;
    d.agent.refresh_tools(&config);
    crate::prompts::shared().refresh();
    let commands = d.offered_catalog().await;
    let after = crate::commands::catalog_value(commands.clone());
    let catalog_changed = before != after;
    if catalog_changed {
        tracing::info!("config refresh changed the command catalog; republishing");
        d.bus.publish(protocol::Event::Commands { commands });
    }
    tracing::info!(read = config.read, catalog_changed, "config refreshed");
    Ok(ConfigRefresh {
        read: config.read,
        catalog_changed,
    })
}

/// Compares the catalog's wire value without changing its protocol shape.
pub(crate) fn catalog_value(commands: Vec<protocol::CommandSpec>) -> serde_json::Value {
    serde_json::to_value(commands).unwrap_or_default()
}

/// SPEC's `update_config`: install one explicit config read.
async fn update_config(d: &Dispatch) -> Outcome {
    match refresh_config(d).await {
        Ok(report) => Outcome::ok_with(
            format!(
                "config re-read (read {}); command catalog {}",
                report.read,
                if report.catalog_changed {
                    "republished"
                } else {
                    "unchanged"
                }
            ),
            serde_json::json!({
                "read": report.read,
                "catalog_changed": report.catalog_changed,
            }),
        ),
        Err(e) => Outcome::err(e),
    }
}

/// SPEC's `update_skills`: re-read the skill declarations and republish the catalog.
async fn update_skills(d: &Dispatch) -> Outcome {
    refresh_catalog(d).await;
    Outcome::ok("skills re-read; the catalog was republished")
}

/// SPEC's `update_remotes`: re-read the machine's remotes, never watching the file.
async fn update_remotes(d: &Dispatch) -> Outcome {
    let refreshed = match d.sessions.refresh_remotes() {
        Ok(refreshed) => refreshed,
        Err(e) => return Outcome::err(format!("could not update the remotes: {e:#}")),
    };
    if refreshed.names_changed {
        d.bus.publish(protocol::Event::Remotes {
            remotes: refreshed.names.clone(),
        });
    }
    if refreshed.changed {
        Outcome::ok("remotes re-read; the changed view was republished")
    } else {
        Outcome::ok("remotes re-read; nothing changed")
    }
}

/// SPEC's `update_ship`: fetch and settle the shipped content, then re-read its skills.
async fn update_ship(d: &Dispatch) -> Outcome {
    let home = crate::ship::roots().home.clone();
    let joined = tokio::task::spawn_blocking(move || crate::ship::update(&home, None)).await;
    let settled = match joined {
        Ok(result) => result,
        Err(e) => return Outcome::err(format!("the content update did not finish: {e}")),
    };
    match settled {
        Ok(paths) => match refresh_config(d).await {
            Ok(report) => Outcome::ok(format!(
                "content settled at {}; config read {}; catalog {}",
                paths.commit.get(..10).unwrap_or(&paths.commit),
                report.read,
                if report.catalog_changed {
                    "republished"
                } else {
                    "unchanged"
                }
            )),
            Err(e) => Outcome::err(format!("content settled, but its config was refused: {e}")),
        },
        Err(e) => Outcome::err(format!("could not update the shipped content: {e:#}")),
    }
}

/// SPEC's `update_agents`: sync the community checkout, link its skills and re-read them.
async fn update_agents(d: &Dispatch) -> Outcome {
    let roots = crate::agents::Roots::of();
    let joined = tokio::task::spawn_blocking(move || crate::agents::refresh(&roots)).await;
    let result = match joined {
        Ok(result) => result,
        Err(e) => return Outcome::err(format!("the community update did not finish: {e}")),
    };
    // Linking may have written skills even when the sync failed, and the sync
    // may have rewritten the community roster.
    refresh_community(d).await;
    match result {
        Ok((sync, linked)) => Outcome::ok(format!(
            "community content {sync:?}; linked {linked} skills; the catalog was republished"
        )),
        Err(e) => Outcome::err(format!("could not sync the community content: {e:#}")),
    }
}

/// Publishes one event under a chosen name, as a log row every matcher sees.
async fn trigger_event(d: &Dispatch, args: &Args) -> Outcome {
    let event = args.word("event").unwrap_or("").trim();
    if event.is_empty() {
        return Outcome::err("trigger_event needs a name: `trigger_event <event>`");
    }
    d.agent.log_event(None, event, &json!({}));
    Outcome::ok(format!("event `{event}` published"))
}

/// Asks one local window to replace the selected processes from a staged build.
///
/// # Invariant
///
/// The request travels as the event log's existing free-form `Record`, not as a new
/// wire variant. The client still validates the paths and every binary's build before
/// it executes anything; this command only refuses malformed requests and publishes
/// the accepted one.
pub(crate) async fn request_evolve(d: &Dispatch, args: &Args) -> Outcome {
    let Some(owner) = args
        .word("owner")
        .and_then(|word| word.trim().parse::<u32>().ok())
        .filter(|pid| *pid != 0)
    else {
        return Outcome::err("request_evolve needs a non-zero --owner pid");
    };
    // A request to a gone window is a silent no-op once published: refuse it here.
    if !crate::evolve::os::alive(owner) {
        return Outcome::err(format!(
            "request_evolve: owner pid {owner} is not alive; a handover to a gone window can never run"
        ));
    }
    match crate::evolve::os::image(owner).as_deref() {
        Some("gongga-tui" | "gongga-tui.exe") => {}
        other => {
            return Outcome::err(format!(
                "request_evolve: owner pid {owner} is {}, not gongga-tui",
                other.unwrap_or("unknown")
            ));
        }
    }
    let Some(stated) = args.word("parts") else {
        return Outcome::err("request_evolve needs --parts");
    };
    let mut server = false;
    let mut client = false;
    let mut ui = false;
    for part in stated
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
    {
        match part {
            "server" => server = true,
            "client" => client = true,
            "ui" => ui = true,
            other => {
                return Outcome::err(format!(
                    "request_evolve does not know part {other:?}; choose server,client,ui"
                ));
            }
        }
    }
    if ui {
        client = true;
    }
    if !client && !ui {
        return Outcome::err("request_evolve needs client or ui; server-only uses evolve swap");
    }
    let build = args.word("build").unwrap_or("").trim();
    if build.is_empty() {
        return Outcome::err("request_evolve needs --build");
    }
    let named_client = args.word("client").unwrap_or("").trim();
    let named_tui = args.word("tui").unwrap_or("").trim();
    if named_client.is_empty() || named_tui.is_empty() {
        return Outcome::err("request_evolve needs --client and --tui paths");
    }
    let client_path = std::path::PathBuf::from(named_client);
    let tui_path = std::path::PathBuf::from(named_tui);
    if !client_path.is_absolute() || !tui_path.is_absolute() {
        return Outcome::err("request_evolve needs absolute --client and --tui paths");
    }
    let client_path = match client_path.canonicalize() {
        Ok(path) => path,
        Err(error) => return Outcome::err(format!("staged client {named_client:?}: {error}")),
    };
    let tui_path = match tui_path.canonicalize() {
        Ok(path) => path,
        Err(error) => return Outcome::err(format!("staged TUI {named_tui:?}: {error}")),
    };
    if client_path.parent() != tui_path.parent() {
        return Outcome::err("staged client and TUI must be beside one another");
    }
    let named = |path: &std::path::Path| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().starts_with("gongga-client"))
            .unwrap_or(false)
    };
    if !named(&client_path) {
        return Outcome::err("--client does not name a gongga-client binary");
    }
    let named = |path: &std::path::Path| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().starts_with("gongga-tui"))
            .unwrap_or(false)
    };
    if !named(&tui_path) {
        return Outcome::err("--tui does not name a gongga-tui binary");
    }
    let payload = json!({
        "owner": owner,
        "parts": { "server": server, "client": client, "ui": ui },
        "build": build,
        "client": client_path,
        "tui": tui_path,
    });
    d.agent.log_event(None, "evolve", &payload);
    Outcome::ok(format!(
        "requested {stated} evolution for UI pid {owner} from build {build}"
    ))
}

/// `set_goal`: writes a session's standing instruction and starts the turn that answers it.
///
/// # Invariant
///
/// One goal per session, so a second call is the same goal re-stated: a prompt stated now
/// replaces the one in force, and a call that states none changes only the state. See
/// `SPEC.md` `## Goal`.
async fn set_goal(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let name = match caller_session("set_goal", args, origin.session()) {
        Ok(name) => name,
        Err(refusal) => return refusal,
    };
    let stated = args
        .word("prompt")
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string);
    // SPEC: omitted is `false`, so a call that names no switch asks for a running goal.
    let paused = match flag_of(args, "paused") {
        Ok(value) => value.unwrap_or(false),
        Err(e) => return Outcome::err(format!("--paused: {e}")),
    };
    let Ok(Some(row)) = d.store.get_session(&name) else {
        return Outcome::err(format!("no session named {name}"));
    };
    let existing = match d.store.goal_of(row.id) {
        Ok(goal) => goal,
        Err(e) => return Outcome::err(format!("could not read the goal of {name}: {e}")),
    };
    let prompt = match (stated, &existing) {
        (Some(prompt), _) => prompt,
        (None, Some(goal)) => goal.prompt.clone(),
        (None, None) => {
            return Outcome::err(format!(
                "{name} holds no goal: name the prompt this one keeps"
            ));
        }
    };
    let state = if paused {
        crate::goal::State::Paused
    } else {
        crate::goal::State::Running
    };
    if let Err(e) = d.store.set_goal(row.id, &prompt, state) {
        return Outcome::err(format!("could not save the goal: {e}"));
    }
    d.agent
        .log_event(Some(row.id), "goal_set", &json!({"state": state.as_str()}));
    publish_sessions(d);
    let session = match d.sessions.get(&name) {
        Ok(session) => session,
        Err(e) => return Outcome::err(e.to_string()),
    };
    // A paused goal starts nothing; a running one starts the next turn if the session is free.
    let started = state == crate::goal::State::Running && turn_for_goal(d, &session, &name).await;
    let said = match (state, started) {
        (crate::goal::State::Paused, _) => format!("goal of {name} is paused"),
        (crate::goal::State::Running, true) => format!("goal of {name} is running"),
        (crate::goal::State::Running, false) => {
            format!("goal of {name} is running; its next turn starts when the one it owes ends")
        }
    };
    Outcome::ok_with(said, json!({"session": name, "state": state.as_str()}))
}

/// `ls_goal`: the goals whose sessions sit under a path.
async fn ls_goal(d: &Dispatch, args: &Args) -> Outcome {
    let prefix = path_of(args.word("path").unwrap_or_default());
    let rows = match d.store.goals() {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(format!("could not read the goals: {e}")),
    };
    let listed: Vec<serde_json::Value> = rows
        .into_iter()
        .filter(|goal| under(&goal.session, &prefix))
        .map(|goal| goal.to_json())
        .collect();
    if listed.is_empty() {
        return Outcome::ok(if prefix.is_empty() {
            "no session holds a goal".to_string()
        } else {
            format!("no goal below {prefix:?}")
        });
    }
    Outcome::ok(serde_json::Value::Array(listed).to_string())
}

/// `del_goal`: drops a session's goal, and the turns it already answered stay.
async fn del_goal(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let name = match caller_session("del_goal", args, origin.session()) {
        Ok(name) => name,
        Err(refusal) => return refusal,
    };
    let Ok(Some(row)) = d.store.get_session(&name) else {
        return Outcome::err(format!("no session named {name}"));
    };
    match d.store.clear_goal(row.id) {
        Ok(0) => Outcome::ok(format!("{name} holds no goal")),
        Ok(_) => {
            d.agent.log_event(Some(row.id), "goal_deleted", &json!({}));
            publish_sessions(d);
            Outcome::ok(format!("deleted the goal of {name}"))
        }
        Err(e) => Outcome::err(format!("could not delete the goal: {e}")),
    }
}

/// The one sentence a goal turn opens with: the prompt, and how the chain ends.
///
/// # Invariant
///
/// The prompt rides here rather than in the goal's own row alone, because the turn a
/// goal continues reads a message and not the database: SPEC's Goal states the prompt
/// in the notice, and one shape serves the first turn and every turn after it.
fn goal_notice(prompt: &str) -> String {
    crate::prompts::harness_wrap(
        crate::prompts::shared().render(crate::prompts::GOAL_NOTICE, &[("prompt", prompt)]),
    )
}

/// Starts one goal turn when the session is free, and says whether one started.
///
/// # Invariant
///
/// The gate is claimed before anything is written, and a busy session starts nothing: a
/// goal notice is the opening of a turn, never an inject into one, so the chain never
/// hands the same notice to two turns.
async fn turn_for_goal(d: &Dispatch, session: &SessionHandle, name: &str) -> bool {
    if session.busy() || session.is_deleted() || session.dream_of().is_some() {
        return false;
    }
    if d.shutting_down.load(Ordering::SeqCst) || d.shutdown.is_cancelled() {
        return false;
    }
    let Ok(goal) = d.store.goal_of(session.id()) else {
        return false;
    };
    let Some(goal) = goal else {
        return false;
    };
    if goal.state != crate::goal::State::Running {
        return false;
    }
    let Some(gate) = session.try_claim() else {
        return false;
    };
    // The gate can stop being free between the two checks: this one is the claim.
    if session.is_deleted() {
        return false;
    }
    let text = goal_notice(&goal.prompt);
    let message = match expand_message(d, session, text).await {
        Ok(message) => message.by_harness(),
        Err(e) => {
            tracing::warn!(session = %name, error = %e, "the goal notice was not expanded");
            return false;
        }
    };
    d.agent.log_event(
        Some(session.id()),
        "goal_turn",
        &json!({"state": goal.state.as_str()}),
    );
    let said = turn_under_gate(d, session.clone(), name, &message, None, gate);
    if !said.ok {
        tracing::warn!(session = %name, answer = %said.message, "the goal turn was not recorded");
    }
    said.ok
}

/// Pauses a session's goal, and answers whether it was running.
///
/// # Invariant
///
/// Only a running goal is paused, so a second reason for the same end records one event:
/// `interrupt_session` pauses before the turn's epilogue runs, and both would otherwise
/// write the same fact.
fn pause_goal(d: &Dispatch, session_id: i64, name: &str, why: &str) -> bool {
    let Ok(Some(goal)) = d.store.goal_of(session_id) else {
        return false;
    };
    if goal.state != crate::goal::State::Running {
        return false;
    }
    if !d
        .store
        .set_goal_state(session_id, crate::goal::State::Paused)
        .unwrap_or(false)
    {
        return false;
    }
    d.agent.log_event(
        Some(session_id),
        "goal_paused",
        &json!({"why": why, "goal": name}),
    );
    tracing::info!(session = %name, why, "the goal was paused");
    publish_sessions(d);
    true
}

/// The epilogue's half of SPEC's Goal: pause on a bad end, continue on a good one.
///
/// # Invariant
///
/// A failed turn and an interrupted turn pause the goal; a `cancel` does not, because the
/// next start continues the turn it cut and that turn's end is what decides. Returns
/// whether a turn started, so the caller arms no heartbeat behind a busy session.
async fn goal_after_turn(
    d: &Dispatch,
    session: &SessionHandle,
    outcome: TurnOutcome,
    interrupted: bool,
) -> bool {
    match outcome {
        TurnOutcome::Done => turn_for_goal(d, session, session.name()).await,
        TurnOutcome::Failed => {
            let Ok(Some(row)) = d.store.get_session(session.name()) else {
                return false;
            };
            pause_goal(d, row.id, session.name(), "the turn failed");
            false
        }
        // Only `interrupt_session` marks a turn interrupted: a `cancel` leaves it owed.
        TurnOutcome::Cancelled if interrupted => {
            let Ok(Some(row)) = d.store.get_session(session.name()) else {
                return false;
            };
            pause_goal(d, row.id, session.name(), "the turn was interrupted");
            false
        }
        TurnOutcome::Cancelled => false,
    }
}

/// The log, after a cursor: what a subscriber reads, and what a watcher polls.
///
/// # Invariant
///
/// One row in, one event out, and the payload is passed through untouched. This
/// handler knows no kinds -- it cannot, because the point of the log is that a
/// new kind is a row, not a wire change. A payload that is not JSON is kept as a
/// string rather than dropped: a row that exists is a fact, and a reader that
/// cannot parse it is better off seeing that than seeing nothing.
async fn events(d: &Dispatch, args: &Args, caller: Option<&str>) -> Outcome {
    let after = match count_of(args, "since") {
        Ok(None) => 0,
        Ok(Some(n)) if n >= 0 => n,
        Ok(Some(n)) => return Outcome::err(format!("since wants a log id, not {n}")),
        Err(e) => return Outcome::err(e),
    };
    let kind = args.word("kind").filter(|k| !k.is_empty());
    // An explicit session excludes harness-wide rows; the implicit caller keeps them.
    let stated = args
        .word("session")
        .map(path_of)
        .filter(|name| !name.is_empty());
    let include_unscoped = stated.is_none();
    let session = match stated.or_else(|| caller.map(path_of).filter(|name| !name.is_empty())) {
        None => None,
        Some(name) => match d.sessions.get(&name) {
            Ok(s) => Some(s.id()),
            Err(e) => return Outcome::err(e.to_string()),
        },
    };
    let limit = match count_of(args, "limit") {
        Ok(None) => 200,
        Ok(Some(n)) if n > 0 => (n as u32).min(5000),
        Ok(Some(n)) => return Outcome::err(format!("limit wants a count above zero, not {n}")),
        Err(e) => return Outcome::err(e),
    };
    let rows = match d
        .store
        .events_after(after, kind, session, include_unscoped, limit)
    {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(e.to_string()),
    };
    // Names for the rows that have one, read once as a map: one query per row
    // would be silly.
    let names: std::collections::HashMap<i64, String> = match d.sessions.list() {
        Ok(list) => list.into_iter().map(|r| (r.id, r.name)).collect(),
        Err(_) => std::collections::HashMap::new(),
    };
    let mut events = Vec::with_capacity(rows.len());
    let mut last_id = after;
    for row in &rows {
        let payload = serde_json::from_str(&row.payload)
            .unwrap_or_else(|_| serde_json::Value::String(row.payload.clone()));
        last_id = row.id;
        events.push((
            Some(row.index.max(0) as u64),
            Event::Record {
                id: row.id,
                index: row.index,
                session: row.session_id.and_then(|id| names.get(&id).cloned()),
                kind: row.kind.clone(),
                payload,
                at: row.created_at,
            },
        ));
    }
    let message = if rows.is_empty() {
        format!("no rows after id {after}")
    } else {
        format!("{} row(s), id {after}..{last_id}", rows.len())
    };
    Outcome::ok_with(
        message,
        json!({
            "count": rows.len(),
            "last_id": last_id,
            "since": after,
        }),
    )
    .with_events(events)
}

/// The reply `get_trajectory` makes: the window and where the transcript ends.
///
/// # Invariant
///
/// `last_index` and `status` come from the same snapshot as the rows, so the reply
/// answers "these rows, as of this moment" without a second read.
///
/// Split out from the handler so the shape the law names can be asserted without
/// standing up an agent and a bus -- the fields are the contract here, not the I/O.
fn transcript_outcome(name: &str, t: Transcript) -> Outcome {
    let message = if t.messages.is_empty() {
        format!(
            "no rows in that range in {name} (transcript ends at index {})",
            t.last_index
        )
    } else {
        let first = t.messages[0].index;
        let last = t.messages[t.messages.len() - 1].index;
        format!(
            "{} row(s) at index {first}..{last} in {name} (transcript ends at index {})",
            t.messages.len(),
            t.last_index
        )
    };
    let events = t
        .messages
        .iter()
        .filter_map(|row| row_event(name, row).map(|event| (Some(row.index.max(0) as u64), event)))
        .collect();
    // The rows are the events; a long read is many small messages, not one that
    // cannot be carried.
    Outcome::ok_with(
        message,
        json!({
            "session": name,
            "status": t.status,
            "last_index": t.last_index,
        }),
    )
    .with_events(events)
}

/// A stored row goes back out as the event it was published as when it arrived.
///
/// # Invariant
///
/// One arm per [`Kind`], none dropping the row: a kind nobody decided about does not
/// compile, so everything the transcript holds is drawn. `REPLAY_TURN` keeps a re-sent
/// row out of the block a running turn is still writing.
fn row_event(name: &str, row: &MessageRow) -> Option<Event> {
    let said = |part: ResponsePart, call_id: Option<String>| {
        Event::Response(ResponseEvent {
            session: name.to_string(),
            turn: REPLAY_TURN,
            step: row.step.unwrap_or(0),
            part,
            text: row.text.clone(),
            done: true,
            // A row that kept its item's id names the block it belongs to; its own
            // number names it whether or not the id was kept.
            item_id: row.item_id.clone().unwrap_or_default(),
            index: row.index,
            call_id,
        })
    };
    // A rendered row is a tool answer to the UI. The provider alone receives
    // the harness marker added by projection.
    let rendered = |render: &ToolResultRender| {
        Event::ToolAnswer(ToolAnswerEvent {
            session: name.to_string(),
            call_id: render.call_id.clone(),
            index: row.index,
            tool: render.tool.clone(),
            stream: render.stream,
            text: render.text.clone(),
            done: true,
            head: Some(render.head.clone()),
        })
    };
    Some(match Kind::parse(&row.kind) {
        // A failure: the session's own line, on the wire and on replay. `server-agent.md`.
        Some(Kind::Error) => Event::Log {
            index: Some(row.index),
            level: LogLevel::Error,
            message: row.text.clone(),
            session: Some(name.to_string()),
        },
        // A tool's output is addressed by the call that asked for it, never by a turn.
        Some(Kind::ToolResult) => Event::ToolAnswer(ToolAnswerEvent {
            session: name.to_string(),
            call_id: row.call_id.clone().unwrap_or_default(),
            index: row.index,
            tool: row.name.clone().unwrap_or_default(),
            stream: ToolStream::Stdout,
            text: row.text.clone(),
            done: true,
            // A row written before the verdict was kept says nothing about it.
            head: row
                .ok
                .map(|ok| crate::agent::result_head(ok, row.elapsed_ms.unwrap_or(0))),
        }),
        // The call itself, as the item it was asked as: one event, never a stream.
        Some(Kind::ToolCall) => Event::ToolCall(protocol::ToolCallEvent {
            session: name.to_string(),
            call_id: row.call_id.clone().unwrap_or_default(),
            index: row.index,
            head: crate::agent::call_head(row.name.as_deref().unwrap_or_default(), &row.text),
            // A row that kept no start says 0: no earlier moment is claimed.
            started_at: row.started_at.unwrap_or(0),
        }),
        Some(Kind::Reasoning) => said(ResponsePart::Reasoning, None),
        Some(Kind::BuiltinCall) => said(ResponsePart::Activity, None),
        Some(Kind::Command) => match row.head.clone() {
            Some(head) => Event::ToolCall(protocol::ToolCallEvent {
                session: name.to_string(),
                call_id: row
                    .call_id
                    .clone()
                    .unwrap_or_else(|| format!("{}{}", protocol::COMMAND_CALL_PREFIX, row.index)),
                index: row.index,
                head,
                started_at: 0,
            }),
            None => said(ResponsePart::Input, None),
        },
        Some(Kind::CommandResult) => Event::ToolAnswer(ToolAnswerEvent {
            session: name.to_string(),
            call_id: row
                .call_id
                .clone()
                .unwrap_or_else(|| format!("{}{}", protocol::COMMAND_CALL_PREFIX, row.index)),
            index: row.index,
            tool: String::new(),
            stream: ToolStream::Stdout,
            text: String::new(),
            done: true,
            head: Some(row.head.clone().unwrap_or_else(|| {
                let kind = if row.ok.unwrap_or(true) {
                    protocol::HeadKind::Ok
                } else {
                    protocol::HeadKind::Failed
                };
                protocol::Head::new(kind, row.text.clone())
            })),
        }),
        Some(Kind::Text) if row.role.as_deref() == Some("user") => match &row.render {
            Some(render) => rendered(render),
            None if row.harness => said(ResponsePart::Inject, None),
            None => said(ResponsePart::Input, None),
        },
        Some(Kind::Text) => said(ResponsePart::Output, row.call_id.clone()),
        Some(Kind::Inject) => match &row.render {
            Some(render) => rendered(render),
            None if row.harness => said(ResponsePart::Inject, None),
            None => said(ResponsePart::Input, None),
        },
        // The harness's own words, drawn as the harness, not as the operator.
        Some(
            Kind::ThinkingMark
            | Kind::Notice
            | Kind::LiveCompactRequest
            | Kind::System
            | Kind::Tools
            | Kind::Instructions
            | Kind::AgentsMd
            | Kind::PlanRow
            | Kind::Info,
        ) => said(ResponsePart::Inject, None),
        None => said(ResponsePart::Inject, None),
    })
}

/// Where a worktree's repository is looked up: the stated directory, in the spelling
/// of the machine that owns it.
///
/// # Invariant
///
/// This machine reads an absolute path, expanded against this process's directory when
/// it was relative; a peer's directory is passed as written, because only that machine
/// can expand it, and nothing stated is its own default.
fn started_at(stated: Option<&str>, local: bool) -> std::path::PathBuf {
    if !local {
        return std::path::PathBuf::from(stated.unwrap_or_default().trim());
    }
    match stated {
        Some(stated) => {
            crate::session::stated_directory(stated, &std::env::current_dir().unwrap_or_default())
        }
        None => std::env::current_dir().unwrap_or_default(),
    }
}

/// Reads what a session's worktree holds and writes it down, when it owns one.
///
/// # Invariant
///
/// One git call pair at the end of a turn, and nothing on the turn's own path: the
/// numbers a card shows are a reading of a quiet worktree, and a reading that fails
/// leaves the last one standing rather than claiming either answer.
async fn read_worktree_state(d: &Dispatch, session: &crate::session::SessionHandle) {
    let name = session.name().to_string();
    let Ok(Some(row)) = d.store.get_session(&name) else {
        return;
    };
    let Some(worktree) = row.worktree.clone() else {
        return;
    };
    let space = session.space();
    match crate::worktree::state(&space, &worktree, std::path::Path::new(&row.cwd)).await {
        Ok(state) => {
            if let Err(e) = d
                .store
                .set_worktree_state(row.id, state.merged, state.changed)
            {
                tracing::warn!(session = %name, error = %e, "could not record the worktree state");
            }
        }
        Err(e) => tracing::warn!(session = %name, worktree = %worktree, error = %e,
            "could not read the worktree state"),
    }
}

/// Makes a session's worktree, wherever that session's paths live.
async fn make_worktree(
    space: &crate::space::Space,
    start: &std::path::Path,
    name: &str,
) -> Result<std::path::PathBuf, String> {
    crate::worktree::create(space, start, name).await
}

/// Takes a session's worktree away the same way, and answers what went with it.
async fn remove_worktree(
    space: &crate::space::Space,
    name: &str,
    cwd: &std::path::Path,
) -> Result<crate::worktree::Removed, String> {
    crate::worktree::remove(space, name, cwd).await
}

/// Takes away the worktree a session owns, if it owns one.
///
/// # Invariant
///
/// Run before anything of the session is stopped, so a worktree git will not let go
/// leaves the session exactly as it was: interrupted and then not deleted is worse
/// than not deleted, and a branch left behind is one no delete will ever own.
async fn remove_worktree_of(
    d: &Dispatch,
    name: &str,
) -> Result<Option<(String, crate::worktree::Removed)>, String> {
    let Some(row) = d.store.get_session(name).ok().flatten() else {
        return Ok(None);
    };
    let Some(worktree) = row.worktree else {
        return Ok(None);
    };
    let space = d.sessions.space(name).map_err(|e| e.to_string())?;
    let removed = remove_worktree(&space, &worktree, std::path::Path::new(&row.cwd)).await?;
    Ok(Some((worktree, removed)))
}

fn prepare_delete(d: &Dispatch, name: &str) -> (bool, usize) {
    // A delete drops the turn even when it was waiting: nothing of it is kept.
    let interrupted = interrupt(d, name, Stop::Delete);
    if let Some(session) = d.sessions.peek(name) {
        session.mark_deleted();
    }
    interrupted
}

async fn finish_delete(
    d: &Dispatch,
    name: &str,
    was_busy: bool,
    dropped: usize,
    taken: Option<(String, crate::worktree::Removed)>,
) -> Outcome {
    let session = d.sessions.peek(name);
    let _gate = match &session {
        Some(session) => Some(session.claim().await),
        None => None,
    };
    // Its channels are programs it started: each is told to end, and its row goes.
    let channels = d.agent.channels.stop_session(name).await;
    if channels > 0 {
        tracing::info!(session = %name, channels, "channels ended with their session");
    }
    // A delete waits for no process: what it cannot wait for is ended by one task.
    let bash = d.sessions.detached().detach_session(name).await;
    let stopping_bash = bash.len();
    let shells = session.clone();
    if stopping_bash > 0 || shells.is_some() {
        tokio::spawn(async move {
            for mut job in bash {
                if !job.stop().await {
                    tracing::warn!(pid = job.pid, name = %job.name,
                    "a deleted session's background bash did not stop");
                }
            }
            if let Some(shells) = shells {
                shells.closing();
            }
        });
    }
    match d.sessions.delete(name) {
        Ok(true) => {
            // SPEC: a deleted session's bash go with it, and so do its
            // subscriptions -- there is nobody left to tell.
            let forgotten = d.subscriptions.forget_session(name).await;
            publish_sessions(d);
            let mut message = format!("deleted session {name}");
            if stopping_bash > 0 {
                message.push_str(&format!("; stopping {stopping_bash} background bash(es)"));
            }
            if was_busy {
                message.push_str(" (interrupted the running turn)");
            }
            if dropped > 0 {
                message.push_str(&format!("; dropped {dropped} pending task(s)"));
            }
            if forgotten > 0 {
                message.push_str(&format!("; dropped {forgotten} subscription(s)"));
            }
            if let Some((worktree, gone)) = &taken {
                match (&gone.path, gone.branch) {
                    (Some(path), true) => message.push_str(&format!(
                        "; its worktree at {} and the branch {worktree:?} went too",
                        path.display()
                    )),
                    (Some(path), false) => message.push_str(&format!(
                        "; its worktree at {} went too, and the branch {worktree:?} was                          already gone",
                        path.display()
                    )),
                    (None, _) => {
                        message.push_str(&format!("; its worktree {worktree:?} was already gone"))
                    }
                }
            }
            Outcome::ok(message)
        }
        Ok(false) => Outcome::err(format!("no session named {name:?}")),
        Err(e) => Outcome::err(e.to_string()),
    }
}

async fn del_session(d: &Dispatch, args: &Args) -> Outcome {
    let path = path_of(args.word("path").unwrap_or_default());
    let rows = match d.store.list_sessions() {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(format!("could not read the sessions: {e}")),
    };
    let mut doomed: Vec<String> = rows
        .iter()
        .filter(|row| under(&row.name, &path))
        .map(|row| row.name.clone())
        .collect();
    // SPEC's Dreaming: a source's delete discards its dreams, even ones a rename
    // left outside the path.
    let doomed_ids: std::collections::HashSet<i64> = rows
        .iter()
        .filter(|row| under(&row.name, &path))
        .map(|row| row.id)
        .collect();
    let mut seen: std::collections::HashSet<String> = doomed.iter().cloned().collect();
    for row in &rows {
        if row
            .dream_of
            .is_some_and(|source| doomed_ids.contains(&source))
            && seen.insert(row.name.clone())
        {
            doomed.push(row.name.clone());
        }
    }
    let Some((one, below)) = doomed.split_first() else {
        return Outcome::err(format!("no session named {path:?}"));
    };
    if below.is_empty() {
        // SPEC's `Workspace.worktree` goes first: a git that will not take it keeps the
        // session whole.
        let taken = match remove_worktree_of(d, one).await {
            Ok(taken) => taken,
            Err(e) => return Outcome::err(format!("session {one} was not deleted: {e}")),
        };
        let (was_busy, dropped) = prepare_delete(d, one);
        return finish_delete(d, one, was_busy, dropped, taken).await;
    }
    // A path takes what is under it; each delete keeps its own cleanup, so one by one.
    let mut deleted: Vec<&str> = Vec::new();
    let mut refused = Vec::new();
    for name in &doomed {
        let taken = match remove_worktree_of(d, name).await {
            Ok(taken) => taken,
            Err(e) => {
                refused.push(format!("{name}: {e}"));
                continue;
            }
        };
        let (was_busy, dropped) = prepare_delete(d, name);
        match finish_delete(d, name, was_busy, dropped, taken).await {
            outcome if outcome.ok => deleted.push(name),
            outcome => refused.push(format!("{name}: {}", outcome.message)),
        }
    }
    let mut message = if deleted.is_empty() {
        format!("deleted nothing under {path:?}")
    } else {
        format!(
            "deleted {} session(s) under {path:?}: {}",
            deleted.len(),
            deleted.join(", ")
        )
    };
    if !refused.is_empty() {
        message.push_str(&format!(
            "; {} session(s) were left in place: {}",
            refused.len(),
            refused.join("; ")
        ));
    }
    // A path that left a row behind is a refusal: `ok` reports the sentence as
    // done work. `server-commands.md`.
    if refused.is_empty() {
        Outcome::ok(message)
    } else {
        Outcome::err(message)
    }
}

/// Which verb stopped a turn, and what it leaves behind.
///
/// See `docs/notes/server-commands.md`.
///
/// # Invariant
///
/// SPEC splits the three: `cancel` is the only one that writes a flag a restart reads,
/// `interrupt_session` ends the turn where it stands, and a delete owes nothing at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// `cancel`: queue the notices, and let a restart continue this turn.
    Cancel,
    /// `interrupt_session`: end the wait and the loop; the turn is owed nothing, the inbox stays.
    Interrupt,
    /// `del_session`: the rows are going away.
    Delete,
}

/// Stops one session's turn.
///
/// # Invariant
///
/// SPEC gives the canceled flag to `cancel` alone, and `cancel` writes it itself; this
/// fires the token and records which verb fired it, so the turn's own rows and the
/// session's status can say whether a restart continues it.
///
/// The inbox survives every stop but a delete: a queued message is received input,
/// and everything received must be saved to context.
fn interrupt(d: &Dispatch, name: &str, why: Stop) -> (bool, usize) {
    let Some(session) = d.sessions.peek(name) else {
        return (false, 0);
    };
    // Read before the cancel: afterwards there is nothing left to ask.
    let was_busy = session.busy();
    // Only a `cancel` keeps its rows for the next start: that flag is cancel's alone.
    let keeps = why != Stop::Delete;
    if keeps && was_busy {
        match why {
            Stop::Cancel => session.mark_resumable(),
            Stop::Interrupt => session.mark_interrupted(),
            Stop::Delete => {}
        }
    }
    session.cancel();
    // The inbox survives every stop but a delete; only a turn's owed row is ever dropped here.
    let dropped = match why {
        Stop::Delete => d.store.clear_pending_tasks(name).unwrap_or(0),
        _ if was_busy => 0,
        _ => {
            // An idle interrupt has no turn to fold the inbox in; save it to context here.
            if why == Stop::Interrupt {
                let _ = d.agent.deliver_inbox(session.id(), name);
            }
            d.store
                .clear_pending_tasks_except(name, "inject")
                .unwrap_or(0)
        }
    };
    (was_busy, dropped)
}

/// Stops one turn and durably mutes its dream timer.
///
/// # Invariant
///
/// The mute is written before cancellation: the ending turn's epilogue must see it and
/// arm nothing. An idle or unmaterialised session is muted too, because its next turn end
/// owes no heartbeat until a message clears the mute.
async fn interrupt_session(d: &Dispatch, args: &Args) -> Outcome {
    let name = path_of(args.word("id").unwrap_or_default());
    let row = match d.store.get_session(&name) {
        Ok(Some(row)) => row,
        Ok(None) => return Outcome::err(format!("no session named {name:?}")),
        Err(e) => return Outcome::err(e.to_string()),
    };
    let mute_error = match d.store.mark_keepalive_handoff(row.id) {
        Ok(()) => None,
        Err(e) => Some(e.to_string()),
    };
    // `peek`, not `get`: materialising would start shells just to stop nothing.
    if d.sessions.peek(&name).is_none() {
        let mut message = format!("{name} is not running; nothing to interrupt");
        if mute_error.is_none() {
            message.push_str("; keepalive muted");
        }
        return match mute_error {
            Some(e) => Outcome::err(format!("{message}; could not mute keepalive: {e}")),
            None => Outcome::ok(message),
        };
    }
    let (was_busy, dropped) = interrupt(d, &name, Stop::Interrupt);
    // SPEC's Goal: an interrupt is the operator saying stop, so its goal is paused too.
    let paused = pause_goal(d, row.id, &name, "interrupt_session");
    let mut message = if was_busy {
        format!("interrupted {name}; what it received is in its context")
    } else {
        format!("{name} is idle")
    };
    if paused {
        message.push_str("; its goal is paused");
    }
    if dropped > 0 {
        message.push_str(&format!("; dropped {dropped} pending task(s)"));
    }
    match mute_error {
        Some(e) => Outcome::err(format!("{message}; could not mute keepalive: {e}")),
        None => {
            message.push_str("; keepalive muted");
            Outcome::ok(message)
        }
    }
}

/// A stop from outside the protocol: a signal, a dead window, Ctrl-C.
///
/// # Invariant
///
/// It runs the same `cancel`. Only a protocol `cancel` lets jobs go, so this
/// one ends them all. See `docs/notes/server-signal.md`.
pub(crate) async fn stop(d: &Dispatch) {
    // A window that cancelled as it left has already asked; this is the echo.
    if d.shutting_down.load(Ordering::SeqCst) {
        return;
    }
    let reason = crate::signal::reason()
        .unwrap_or("a signal reached the server")
        .to_string();
    let said = cancel(d, &Origin::Signal { reason }, false).await;
    tracing::info!(answer = %said.message, "stopped as a signal asks");
}

/// Interrupts every turn, records who asked, and leaves at once.
///
/// # Invariant
///
/// The record comes before the answer: it is how a window that did *not* ask
/// learns the server is stopping, and its `payload.by` is the only place that
/// says who asked. The status that follows from it states the fact, not the
/// name -- see `docs/notes/server-commands.md`.
pub(crate) async fn cancel(d: &Dispatch, origin: &Origin, keep_alive: bool) -> Outcome {
    // The listen loop keeps dispatching through the notice window.
    d.shutting_down.store(true, Ordering::SeqCst);
    // SPEC: every *running* session; an idle one has nothing to interrupt.
    let running: Vec<_> = d
        .sessions
        .live_sessions()
        .into_iter()
        .filter(|session| session.busy())
        .collect();
    // SPEC's two flags, written per session before anything is interrupted.
    let mut waiting = 0;
    for session in &running {
        let until = session.stop_signal().wait_until();
        waiting += usize::from(until.is_some());
        if let Err(e) = d.store.record_stop(session.id(), until.is_none(), until) {
            tracing::warn!(
                session = %session.name(), error = %e,
                "could not record what this stop leaves the next start"
            );
        }
    }
    for session in &running {
        // The token ends a wait, never a call: see `docs/notes/server-tools-mod.md`.
        interrupt(d, session.name(), Stop::Cancel);
    }
    let pending = d.store.pending_tasks().map(|t| t.len()).unwrap_or(0);
    // SPEC: `keep_alive` detaches every channel -- a job, not a row (`tools::job::arm`).
    let channels = match keep_alive {
        true => {
            // The row carries the flag, so a later stop that asked for nothing spares
            // these too, and the next start takes them over.
            let marked = d.agent.channels.mark_kept().await;
            if marked > 0 {
                tracing::info!(marked, "cancel: every channel was marked to be kept");
            }
            let released = crate::tools::detached::release_detached();
            if released > 0 {
                tracing::info!(released, "cancel: every background tree was let go");
            }
            None
        }
        false => Some(d.agent.channels.stop_every().await),
    };
    let by = origin.describe();
    d.agent.log_event(
        None,
        protocol::SERVER_STOP,
        &json!({
            "by": by,
            "sessions": running.len(),
            "pending": pending,
            "channels": channels.unwrap_or(0),
            "kept_channels": keep_alive,
        }),
    );
    // Wait before shutting down: the acknowledgement is published after this returns.
    let shutdown = d.shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(SHUTDOWN_NOTICE).await;
        shutdown.cancel();
    });
    let channels = match channels {
        Some(ended) => format!("; {ended} channel(s) ended with this server"),
        None => "; every channel was kept alive, and the next start adopts them".to_string(),
    };
    let continuation = match waiting {
        0 => "their turns are kept and the next start continues them".to_string(),
        waiting if waiting == running.len() => {
            "every one was inside `wait`: the next start continues those waits for the time \
         that was left"
                .to_string()
        }
        waiting => format!(
            "{waiting} of them were inside `wait` and the next start continues those waits \
         for the time that was left; the rest continue at once"
        ),
    };
    let said = format!(
        "interrupted {} session(s); {continuation}{channels}",
        running.len()
    );
    tracing::warn!(
        running = running.len(),
        by = %by,
        "the server is stopping: every turn was interrupted"
    );
    Outcome::ok(said)
}

fn recovery_groups(
    tasks: Vec<PendingTask>,
) -> std::collections::BTreeMap<String, Vec<PendingTask>> {
    let mut groups = std::collections::BTreeMap::<String, Vec<PendingTask>>::new();
    for task in tasks {
        if matches!(task.kind.as_str(), "turn" | "inject") {
            groups.entry(task.session.clone()).or_default().push(task);
        }
    }
    groups
}

/// Whether the rows this session holds are news it owes a *turn* for.
///
/// # Invariant
///
/// A normal message or wait notice owes a turn, so an idle session wakes for it.
/// `send_message(continue=false)` is context only: a running turn may read it, but
/// when none remains the inbox sweep writes it without waking the session.
fn owes_a_turn(tasks: &[PendingTask]) -> bool {
    tasks.iter().any(|task| {
        task.kind == "turn"
            || (task.kind == "inject" && !reads_at_its_own_turn(task) && message_continues(task))
    })
}

/// Whether an inbox message asks for another turn when no running turn reads it.
fn message_continues(task: &PendingTask) -> bool {
    task.payload
        .get("continue")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
}

/// Whether an inbox holds context that must be written even though it owes no turn.
fn has_context_only_inject(tasks: &[PendingTask]) -> bool {
    tasks
        .iter()
        .any(|task| task.kind == "inject" && !message_continues(task))
}

/// A row the session reads at its next turn, and never a reason to start one.
///
/// # Invariant
///
/// Two rows are the server talking about news no turn is owed for: `explore` is advice
/// about the turn already running, and SPEC's `cancel` queues what it leaves behind -- a
/// channel that ended while nothing waited on it. An idle session woken by either would
/// be the turn nobody asked for.
fn reads_at_its_own_turn(task: &PendingTask) -> bool {
    task.payload
        .get("queued")
        .and_then(|queued| queued.as_bool())
        == Some(true)
        || task.payload.get("notice").and_then(|kind| kind.as_str()) == Some("explore")
}

/// Wakes each session with stranded work at most once.
pub fn nudge_inboxes(d: &Dispatch) -> usize {
    if d.shutting_down.load(Ordering::SeqCst) || d.shutdown.is_cancelled() {
        return 0;
    }
    let Ok(tasks) = d.store.pending_tasks() else {
        return 0;
    };
    // A stop left this session inside `wait`; its clock decides when it starts.
    let waiting: std::collections::HashMap<String, (i64, i64)> = d
        .store
        .waiting_sessions()
        .unwrap_or_default()
        .into_iter()
        .map(|(id, name, until)| (name, (id, until)))
        .collect();
    let now = crate::store::now_millis();
    let mut started = 0;
    for (name, tasks) in recovery_groups(tasks) {
        if let Some((id, until)) = waiting.get(&name)
            && *until > now
        {
            // A `wait` ends on what arrives; these rows are that, so the clock is done.
            if !owes_a_turn(&tasks) {
                continue;
            }
            if let Err(e) = d.store.record_stop(*id, false, None) {
                tracing::warn!(session = %name, error = %e, "could not clear a wait its news ended");
            }
        }
        let Ok(session) = d.sessions.get(&name) else {
            continue;
        };
        let owed = owes_a_turn(&tasks);
        if !owed {
            if has_context_only_inject(&tasks) && !session.busy() && !session.is_deleted() {
                let _ = d.agent.deliver_inbox(session.id(), &name);
            }
            continue;
        }
        if let Some(work) = claim_recovery(d, session, Recovery::Inbox) {
            spawn_turn(d, work);
            started += 1;
        }
    }
    started
}

/// Repairs only steps the previous process left incomplete.
///
/// # Invariant
///
/// A completed step has already satisfied every transcript repair. Startup therefore
/// visits only `steps.completed = 0`; a clean home does not scan completed transcript
/// rows. See `docs/notes/server-store.md`.
pub fn repair_incomplete_steps(d: &Dispatch) -> usize {
    let Ok(steps) = d.store.incomplete_steps() else {
        return 0;
    };
    let mut repaired = 0;
    for (step_id, _, name) in steps {
        match d.store.repair_step(step_id) {
            Ok(0) => {}
            Ok(count) => {
                tracing::info!(
                    session = %name, step = step_id, count,
                    "repaired the step the last run left incomplete"
                );
                repaired += count;
            }
            Err(e) => tracing::warn!(
                session = %name, step = step_id, error = %e,
                "could not repair the step the last run left incomplete"
            ),
        }
    }
    repaired
}

/// Discards dreams whose true-end discard was lost to the last process exit.
pub async fn sweep_orphan_dreams(d: &Dispatch) -> usize {
    let Ok(orphans) = d.store.orphan_dreams() else {
        return 0;
    };
    let mut swept = 0;
    for (_, name, source, generation) in orphans {
        let (was_busy, dropped) = prepare_delete(d, &name);
        let said = finish_delete(d, &name, was_busy, dropped, None).await;
        if !said.ok {
            tracing::warn!(session = %name, answer = %said.message, "an orphan dream was not discarded");
            continue;
        }
        swept += 1;
        // The generation may dream again, but only if the source still marks it.
        if let Some(generation) = generation {
            if let Err(e) = d.store.reset_dreamed_checkpoint(source, generation) {
                tracing::warn!(session = %name, error = %e, "could not reset the dreamed generation");
            }
        }
        d.agent.log_event(
            None,
            "dream_sweep",
            &json!({"dream": name, "source": source}),
        );
        tracing::info!(session = %name, "orphan dream discarded: its end was lost to a process exit");
    }
    swept
}

pub async fn resume_pending(d: &Dispatch) -> usize {
    let Ok(tasks) = d.store.pending_tasks() else {
        return 0;
    };
    let known: std::collections::HashSet<i64> = tasks
        .iter()
        .filter(|task| matches!(task.kind.as_str(), "turn" | "inject"))
        .map(|task| task.id)
        .collect();
    for task in tasks.iter().filter(|task| !known.contains(&task.id)) {
        let _ = d.store.delete_pending_task(task.id);
    }
    let mut resumed = 0;
    // The sessions this pass already gave a turn, so the flag below adds nothing.
    let mut woken: std::collections::HashSet<String> = std::collections::HashSet::new();
    // A wait still running is a reason not to start this session's rows now.
    let waiting: std::collections::HashMap<String, (i64, i64)> = d
        .store
        .waiting_sessions()
        .unwrap_or_default()
        .into_iter()
        .map(|(id, name, until)| (name, (id, until)))
        .collect();
    let now = crate::store::now_millis();
    for (name, tasks) in recovery_groups(tasks) {
        let Ok(session) = d.sessions.get(&name) else {
            // Only a confirmed missing session may discard owed work.
            if matches!(d.store.get_session(&name), Ok(None)) {
                for task in tasks {
                    let _ = d.store.delete_pending_task(task.id);
                }
            }
            continue;
        };
        // Every row still here is news this build wrote: none is dropped.
        let kept = tasks;
        let owed = owes_a_turn(&kept);
        // Rows already here are the news the wait waited for; with none, the clock decides.
        if let Some((id, until)) = waiting.get(&name)
            && *until > now
        {
            if !owed {
                continue;
            }
            if let Err(e) = d.store.record_stop(*id, false, None) {
                tracing::warn!(session = %name, error = %e, "could not clear a wait its news ended");
            }
        }
        if !owed {
            if has_context_only_inject(&kept) && !session.busy() && !session.is_deleted() {
                let _ = d.agent.deliver_inbox(session.id(), &name);
            }
            continue;
        }
        if let Some(work) = claim_recovery(d, session, Recovery::Inbox) {
            tracing::info!(session = %name, "replaying work left pending");
            spawn_turn(d, work);
            woken.insert(name);
            resumed += 1;
        }
    }
    // SPEC: a restart continues the wait for what was left -- a clock, not a replay.
    for (id, name, until) in d.store.waiting_sessions().unwrap_or_default() {
        let Ok(session) = d.sessions.get(&name) else {
            continue;
        };
        if session.busy() {
            continue;
        }
        let left = until - now;
        let later = Arc::new(d.clone());
        let owed = name.clone();
        tokio::spawn(async move {
            if left > 0 {
                tokio::time::sleep(Duration::from_millis(u64::try_from(left).unwrap_or(0))).await;
            }
            // News may have answered this wait: only the row still being there says
            // this clock is the one that ends it.
            let still = later
                .store
                .waiting_sessions()
                .unwrap_or_default()
                .into_iter()
                .any(|(_, name, _)| name == owed);
            if !still {
                return;
            }
            // Cleared here, not when read: until it fires the row holds a nudge back.
            if let Err(e) = later.store.record_stop(id, false, None) {
                tracing::warn!(session = %owed, error = %e, "could not clear a resumed wait");
            }
            // A stop that arrives during the wait is the newer word: nothing starts.
            if later.shutting_down.load(Ordering::SeqCst) || later.shutdown.is_cancelled() {
                return;
            }
            // A turn started while this one waited is what the wait was for.
            if session.busy() {
                return;
            }
            if let Some(work) = claim_recovery(&later, session, Recovery::Inbox) {
                tracing::info!(
                    session = %owed,
                    waited_ms = left.max(0),
                    "continuing the wait a stop cut short"
                );
                spawn_turn(&later, work);
            }
        });
        resumed += 1;
    }
    // SPEC: "restart will consume and continue session with cancel flag".
    for (id, name) in d.store.canceled_sessions().unwrap_or_default() {
        if woken.contains(&name) {
            continue;
        }
        let Ok(session) = d.sessions.get(&name) else {
            continue;
        };
        if session.busy() {
            continue;
        }
        if let Some(work) = claim_recovery(d, session, Recovery::Canceled) {
            tracing::info!(
                session = %name, id,
                "continuing the turn a stop interrupted"
            );
            spawn_turn(d, work);
            resumed += 1;
        }
    }
    resumed
}

/// Starts the turn each running goal is owed, for the sessions a start left idle.
///
/// # Invariant
///
/// Only at a start, and only for a session that is idle: SPEC's Goal continues at every
/// turn's end, so an idle session holding a running goal is one whose chain a stop cut.
/// A turn already here is not a second one -- `turn_for_goal` claims the same gate.
pub async fn resume_goals(d: &Dispatch) -> usize {
    if d.shutting_down.load(Ordering::SeqCst) || d.shutdown.is_cancelled() {
        return 0;
    }
    let Ok(goals) = d.store.goals() else {
        return 0;
    };
    let mut started = 0;
    for goal in goals {
        if goal.state != crate::goal::State::Running {
            continue;
        }
        let Ok(session) = d.sessions.get(&goal.session) else {
            continue;
        };
        if turn_for_goal(d, &session, &goal.session).await {
            tracing::info!(session = %goal.session, "continuing a goal left running");
            started += 1;
        }
    }
    started
}

/// Fills the published picture from the database, announcing nothing.
///
/// # Invariant
///
/// The picture a greeting hands every client is the one [`publish_sessions`]
/// compares against. A server that started with sessions already in its database
/// would otherwise diff against nothing: it would announce every row as new, and
/// a deletion -- the one change a client cannot work out for itself -- would be
/// the one thing it never heard.
pub fn prime_sessions(d: &Dispatch) {
    let mut published = d.agent.published.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(rows) = d.sessions.list() else {
        return;
    };
    let picture: Vec<protocol::SessionInfo> = rows.iter().map(|r| session_info(d, r)).collect();
    *published = picture;
}

/// Publishes what changed in the session list, one row at a time.
///
/// # Invariant
///
/// A delta, never the table: a change costs one row, and the names that left are
/// published too, because a client cannot tell "gone" from "unchanged". A rename is
/// therefore two rows: the old name gone, the new one stated.
pub fn publish_sessions(d: &Dispatch) {
    let mut last = d.agent.published.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(rows) = d.sessions.list() else {
        return;
    };
    let now: Vec<protocol::SessionInfo> = rows.iter().map(|r| session_info(d, r)).collect();
    for old in last.iter() {
        if !now.iter().any(|new| new.name == old.name) {
            d.bus.publish(Event::SessionGone {
                name: old.name.clone(),
            });
        }
    }
    for row in &now {
        if !last.iter().any(|old| old == row) {
            d.bus.publish(Event::Session {
                session: row.clone(),
            });
        }
    }
    *last = now;
}

/// What a session would send now: its live handle when it has one, else its row.
///
/// # Invariant
///
/// A live handle was materialised from the row, so the two agree. A session nobody
/// has touched since this process started has no handle, and then the row is the
/// only record of what it was told: reading `Tuning::default()` there reports a
/// session that runs on no model at all.
pub(crate) fn stated_tuning(
    live: Option<crate::session::Tuning>,
    row: &crate::store::SessionRow,
) -> crate::session::Tuning {
    match live {
        Some(tuning) => tuning,
        None => crate::session::Tuning {
            model: (!row.model.is_empty()).then(|| row.model.clone()),
            context_limit: row.context_limit,
            thinking_effort: row.thinking_effort.clone(),
            cache_tier: row.cache_tier.clone(),
            dream: row.cache_keepalive,
            harness_control: row.harness_control,
            live_compact_enabled: row.live_compact_enabled,
            live_compact_interval_tokens: row.live_compact_interval_tokens,
            live_compact_mode: row.live_compact_mode,
            prefix_cache_plan: row.prefix_cache_plan,
        },
    }
}

/// SPEC's `SessionConfig` from the session's live tuning, stored row and declared fields.
pub(crate) fn session_config(
    row: &crate::store::SessionRow,
    tuning: &crate::session::Tuning,
) -> serde_json::Value {
    let mut model_config = serde_json::Map::new();
    if let Some(model) = &tuning.model {
        model_config.insert(
            "model".to_string(),
            serde_json::Value::String(model.clone()),
        );
    }
    if let Some(thinking) = &tuning.thinking_effort {
        model_config.insert(
            "thinking".to_string(),
            serde_json::Value::String(thinking.clone()),
        );
    }
    if let Some(context_limit) = tuning.context_limit {
        model_config.insert(
            "ctx_limit".to_string(),
            serde_json::Value::String(format!("{context_limit}%")),
        );
    }
    if let Some(cache_tier) = &tuning.cache_tier {
        model_config.insert(
            "cache_tier".to_string(),
            serde_json::Value::String(cache_tier.clone()),
        );
    }
    if let Some(plan) = tuning.prefix_cache_plan {
        model_config.insert(
            "prefix_cache_plan".to_string(),
            serde_json::Value::Bool(plan),
        );
    }
    let mut live_compact = serde_json::Map::new();
    if let Some(enabled) = tuning.live_compact_enabled {
        live_compact.insert("enabled".to_string(), serde_json::Value::Bool(enabled));
    }
    if let Some(interval) = tuning.live_compact_interval_tokens {
        live_compact.insert(
            "interval_tokens".to_string(),
            serde_json::Value::from(interval),
        );
    }
    if let Some(mode) = tuning.live_compact_mode {
        live_compact.insert(
            "mode".to_string(),
            serde_json::Value::String(mode.as_str().to_string()),
        );
    }
    if !live_compact.is_empty() {
        model_config.insert(
            "live_compact".to_string(),
            serde_json::Value::Object(live_compact),
        );
    }
    let mut workspace = serde_json::Map::new();
    let cwd = match &row.remote {
        Some(remote) => format!("remote://{remote}/{}", row.cwd.replace('\\', "/")),
        None => row.cwd.clone(),
    };
    workspace.insert("cwd".to_string(), serde_json::Value::String(cwd));
    if let Some(worktree) = &row.worktree {
        workspace.insert(
            "worktree".to_string(),
            serde_json::Value::String(worktree.clone()),
        );
    }
    let mut config = serde_json::Map::new();
    config.insert(
        "model_config".to_string(),
        serde_json::Value::Object(model_config),
    );
    config.insert(
        "workspace".to_string(),
        serde_json::Value::Object(workspace),
    );
    config.insert(
        "dream".to_string(),
        serde_json::Value::Bool(row.cache_keepalive),
    );
    config.insert(
        "harness_control".to_string(),
        serde_json::Value::Bool(tuning.harness_control),
    );
    crate::extensions::spread(row.extensions.as_deref(), &mut config);
    serde_json::Value::Object(config)
}

/// A stored row as a client is told about it, whatever told it.
///
/// # Invariant
///
/// Every field is what the session *would do now*: its live handle when it has one,
/// else its row. One function, because the greeting and the list must not disagree.
/// `cwd` is where the shell says it is, because that is where a tool reads.
pub fn session_info(d: &Dispatch, row: &crate::store::SessionRow) -> protocol::SessionInfo {
    let live = d.sessions.peek(&row.name);
    let tuning = stated_tuning(live.as_ref().map(|s| s.tuning()), row);
    // Its own shell's directory, which is what a tool reads: the row is all
    // there is before a shell exists.
    let reported = live.map(|s| s.cwd()).unwrap_or_default();
    let cwd = if reported.as_os_str().is_empty() {
        row.cwd.clone()
    } else {
        reported.to_string_lossy().into_owned()
    };
    let entry = tuning
        .model
        .as_deref()
        .and_then(|model| d.providers.place(model));
    // The roster's spelling, else the name the session itself gave. Never the
    // server's own: no session runs on that.
    let model = entry
        .as_ref()
        .map(|e| e.model.clone())
        .or_else(|| tuning.model.clone());
    let thinking_effort = tuning.thinking_effort.clone();
    protocol::SessionInfo {
        id: row.id,
        name: row.name.clone(),
        status: row.status,
        created_at: row.created_at,
        updated_at: row.updated_at,
        ended_at: row.ended_at,
        messages: row.messages,
        // Read from the transcript, not from a count on the row: a derived number
        // would be a second answer to the same question.
        transcript: d.store.last_index(row.id).unwrap_or(0),
        cwd,
        usage: row.usage,
        config: session_config(row, &tuning),
        model,
        thinking_effort,
        remote: row.remote.clone(),
        worktree: row
            .worktree
            .clone()
            .zip(row.worktree_merged)
            .map(|(name, merged)| protocol::Worktree {
                name,
                merged,
                changed: row.worktree_changed.unwrap_or(true),
            }),
        context_limit: tuning
            .context_limit
            .or(Some(d.agent.config.now().agent.context_limit_percent)),
        dream: row.cache_keepalive,
        cache_tier: row.cache_tier.clone(),
        mode: Some(row.mode.as_str().to_string()),
        live_compact: Some(protocol::LiveCompactState {
            enabled: row.live_compact_enabled,
            interval_tokens: row.live_compact_interval_tokens,
            mode: row.live_compact_mode.map(|mode| mode.as_str().to_string()),
        }),
        state: d.store.session_state(&row.name).unwrap_or_default(),
        goal: row.goal.map(|state| state.as_str().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespace_containment_uses_components() {
        assert!(under("work/run/model/topic", "work/run/model/topic"));
        assert!(under("work/run/model/topic/child", "work/run/model/topic"));
        assert!(!under("work/run/model/topic-other", "work/run/model/topic"));
        assert!(!under("work/other", "work/run/model/topic"));
    }

    fn prompt_row() -> crate::store::Prompt {
        crate::store::Prompt {
            instructions: "the standing prose".to_string(),
            plan: Some("the expanded plan".to_string()),
            agents_md: Some("the directory rules".to_string()),
            tail: Some("the start card".to_string()),
            parameters: None,
            rooted: vec!["@file(a.md)".to_string()],
            plan_explicit: vec!["@file(a.md)".to_string()],
            plan_cached: Vec::new(),
            cwd: ".".to_string(),
            remote: None,
            model: Some("m".to_string()),
        }
    }

    /// # Invariant
    ///
    /// The handoff empties the session down to its one in-flight call, so the note its shim
    /// delivers next finds no head row. The marker follows that fact, not the origin: on
    /// the wire the shim is an `Origin::Client`, and gating on `Origin::Tool` made every
    /// note an `inject`.
    #[test]
    fn a_message_to_a_session_with_no_prompt_row_is_its_first_prompt() {
        let store = Store::open(std::path::Path::new(":memory:")).expect("a throwaway store");
        let id = store
            .create_session_on("kv-mask", "m", ".", None, None)
            .expect("a session");
        // A cut, not-yet-resumed session carries the kept tool call but no head.
        assert!(
            first_prompt_for(&store, id),
            "the note that restarts an emptied session is its first prompt, whoever sent it"
        );
        // The next request rebuilds the five-row head; later messages are not re-marked.
        store.append_prompt(id, &prompt_row()).expect("the head");
        assert!(
            !first_prompt_for(&store, id),
            "a session that has its head no longer takes a first prompt"
        );
    }
}
