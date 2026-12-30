//! A row in SQLite plus the named workspace that belong to it.
//! See `docs/notes/server-session.md`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::OwnedMutexGuard;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::remote::endpoint::Endpoint;
use crate::store::{SessionRow, Store};
use crate::tools::detached::DetachedRegistry;

/// The name of the shell every session starts with.
pub const DEFAULT_BASH: &str = "default";

/// Which machine a shell runs on.
///
/// # Invariant
///
/// The two are the whole of it: a session has this machine's workspace always, and
/// its remote's only while it names a remote. See `docs/notes/server-remote.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Machine {
    Local,
    Remote,
}

/// Where a session's work happens: its directory, and the machine that holds it.
///
/// # Invariant
///
/// One directory, one machine: the prompt's index, `@file(...)`, `@multimodal(...)`,
/// `@skill(...)` and a channel's default `cwd` all ask this, and nothing infers it
/// from how a path is spelled. The directory is the session's own -- a `cd` typed in
/// a channel belongs to that channel, and never moves the session.
pub struct Workspace {
    local: Endpoint,
    /// The peer that holds this session's directory, with the name it is known by.
    remote: Option<Peer>,
    /// The session's directory: a path on the machine that owns it.
    cwd: PathBuf,
}

/// One peer: its endpoint, and the name the machine's own file gave it.
struct Peer {
    name: String,
    endpoint: Endpoint,
}

impl Workspace {
    /// A workspace with no peer: what one call in its own process gets.
    pub fn empty(program: std::path::PathBuf) -> Self {
        Self {
            local: Endpoint::local(program),
            remote: None,
            cwd: PathBuf::new(),
        }
    }

    /// The name of the peer this session's directory is on, when it is one.
    pub fn remote_name(&self) -> Option<&str> {
        self.remote.as_ref().map(|peer| peer.name.as_str())
    }

    /// The endpoint of `machine`, when this session has that machine.
    pub fn endpoint(&self, machine: Machine) -> Option<Endpoint> {
        match machine {
            Machine::Local => Some(self.local.clone()),
            Machine::Remote => self.remote.as_ref().map(|peer| peer.endpoint.clone()),
        }
    }

    /// Where `machine` starts: the session's directory, empty on the other machine.
    pub fn dir(&self, machine: Machine) -> PathBuf {
        if machine == self.owner() {
            self.cwd.clone()
        } else {
            PathBuf::new()
        }
    }

    /// The machine this session's directory belongs to.
    pub fn owner(&self) -> Machine {
        if self.remote.is_some() {
            Machine::Remote
        } else {
            Machine::Local
        }
    }

    /// Where this session stands: its own directory, on the machine that owns it.
    pub fn cwd(&self) -> PathBuf {
        self.cwd.clone()
    }

    /// Whether this session's directory is on a peer at all.
    pub fn has_remote(&self) -> bool {
        self.remote.is_some()
    }

    /// Whether `machine`'s work is not this machine's.
    pub fn is_remote(&self, machine: Machine) -> bool {
        match machine {
            Machine::Local => false,
            Machine::Remote => self.remote.is_some(),
        }
    }

    /// The arrangement a session is born with, and the one a move installs.
    ///
    /// # Invariant
    ///
    /// `cwd` belongs to the machine the session names: a remote session's directory
    /// is a path on that remote, and a session with none starts where this machine
    /// starts by default.
    pub fn of(
        local: Endpoint,
        remote: Option<crate::remotes::RemoteConfig>,
        cwd: Option<PathBuf>,
    ) -> anyhow::Result<Self> {
        let remote = remote.map(|peer| Peer {
            name: peer.name,
            endpoint: peer.endpoint,
        });
        let cwd = match (&remote, cwd) {
            (Some(_), Some(path)) => path,
            (Some(_), None) => PathBuf::new(),
            (None, Some(path)) => path,
            (None, None) => std::env::current_dir()?,
        };
        Ok(Self { local, remote, cwd })
    }
}

/// What a `--remote` on the wire asked for.
///
/// # Invariant
///
/// `Keep` and `Machine(None)` are different instructions, and both are reachable
/// without a third spelling: omitting the flag keeps the machine, and `none` names
/// this one. A value that meant "nothing was said" must never be read as "come home".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteAsk {
    /// The flag was not given: stay where the row says.
    Keep,
    /// The flag was given: on this machine when it says `none`.
    Machine(Option<String>),
}

/// A `--remote` value as the machine it names: `none` is this machine.
///
/// # Invariant
///
/// No remote is named `none` -- `remotes::FileRemote::into_config` refuses it -- so the
/// one reading of a stated machine is here: a `set_session --remote`, a file tool's
/// `remote`, and a channel's. A stated `null` is the same instruction on a surface that
/// can carry it, and SPEC's type says which those are.
pub fn remote_request(stated: &str) -> Option<String> {
    let name = stated.trim();
    if name.is_empty() || name.eq_ignore_ascii_case("none") {
        None
    } else {
        Some(name.to_string())
    }
}

/// Where a session was asked to move to, as `set_session` named it.
///
/// # Invariant
///
/// A remote of `None` is the machine the session already records, resolved when the
/// request is made: a request that meant "keep the machine" must not become "stay
/// wherever this field drifted to" by the time it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRequest {
    pub remote: Option<String>,
    pub cwd: Option<String>,
}

/// Refuses a worktree for a session that is already there.
///
/// # Invariant
///
/// A worktree is made with the session that asked for it and never adopted by one, so
/// a caller that means to make another branch cannot land in somebody's session.
fn refuse_worktree_on_existing(name: &str, worktree: Option<&str>) -> anyhow::Result<()> {
    let Some(worktree) = worktree else {
        return Ok(());
    };
    anyhow::bail!(
        "a session named {name:?} already exists, and the worktree {worktree:?} is made with a \
         new session, never added to one; pick a name of your own"
    )
}

/// What asking for a move came to.
#[derive(Debug)]
pub enum MoveOutcome {
    /// It was made now, and this is what it cost.
    Applied(MoveReport),
    /// A turn held the session, so it waits for that turn to end.
    Queued(MoveRequest),
}

/// What ending a session's workspace came to, so a move can say it.
#[derive(Debug, Default)]
pub struct MoveReport {
    /// How many workspace were ended, retired ones included.
    pub ended: usize,
    /// The ones whose end could not be proved; silence is not stopped.
    pub unconfirmed: Vec<crate::remote::transport::CloseReport>,
}

/// What a session was told to use, as `set_session` left it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tuning {
    /// The model this session runs on, `provider/model_name`. `None` means "the
    /// server's own".
    pub model: Option<String>,
    /// The context level a notice is sent at, as a percentage of the window;
    /// `None` means the default share.
    pub context_limit: Option<u8>,
    /// How hard to think, in the roster's spelling; `None` is a model publishing no level.
    pub thinking_effort: Option<String>,
    /// The session's static tier; `None` picks the shortest declared tier.
    pub cache_tier: Option<String>,
    /// Whether this session periodically considers dreaming near cache expiry.
    pub dream: bool,
    /// Whether this session may control harness resources outside its own namespace.
    pub harness_control: bool,
    /// Whether the server asks for checkpoint summaries; `None` follows `[agent]`.
    pub live_compact_enabled: Option<bool>,
    /// Input-token growth between checkpoints; `None` follows `[agent]`.
    pub live_compact_interval_tokens: Option<u64>,
    /// Whether checkpoints cut the projection or declare a memory-mask view.
    pub live_compact_mode: Option<crate::live_compact::CompactMode>,
    /// Whether the head carries the one-shot meta plan; `None` follows `[agent]`.
    /// Read at stamping, never re-rendered.
    pub prefix_cache_plan: Option<bool>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            model: None,
            context_limit: None,
            thinking_effort: None,
            cache_tier: None,
            dream: false,
            harness_control: true,
            live_compact_enabled: None,
            live_compact_interval_tokens: None,
            live_compact_mode: None,
            prefix_cache_plan: None,
        }
    }
}

/// The tuning in force, and the count of how often its model changed.
///
/// # Invariant
///
/// One lock for both: a reader takes the pair together, so the epoch it stamps a
/// request with is the model that request's client was built from.
struct TuningInForce {
    tuning: Tuning,
    epoch: u64,
}

/// A retrying request's watch: the model-change count it was built under,
/// and the channel that count moves on.
///
/// # Invariant
///
/// A request is ended and re-sent when the count moves, never when the model merely
/// differs: only `set_tuning` raises it, and only for a model string that changed.
#[derive(Clone)]
pub struct ModelWatch {
    seen: u64,
    changes: watch::Receiver<u64>,
}

impl ModelWatch {
    /// Whether the model changed since this request was built.
    pub fn changed(&self) -> bool {
        *self.changes.borrow() != self.seen
    }

    /// Resolves when the count moves.
    ///
    /// # Invariant
    ///
    /// A channel whose sender is gone waits rather than returning at once: a retry
    /// loop selecting on this would otherwise spin.
    pub async fn wait(&mut self) {
        if self.changed() {
            return;
        }
        if self.changes.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// A live session. Cheap to clone; the heavy parts are shared.
#[derive(Clone)]
pub struct SessionHandle {
    inner: Arc<SessionInner>,
}

/// The mode a session runs under right now, and the watch it carries when it
/// reads.
#[derive(Debug)]
struct InForce {
    mode: crate::explore::Mode,
    watch: Option<Arc<crate::explore::Watch>>,
}

/// The one keepalive sleeper this session owns.
struct KeepaliveTimer {
    generation: u64,
    cancel: CancellationToken,
}

struct SessionInner {
    id: i64,
    name: String,
    /// The rows, for the directory an endpoint shell reports.
    store: Store,
    /// This machine's workspace, and the remote's when the session names one.
    workspace: Arc<Mutex<Workspace>>,
    /// What a program this session starts is given before its own rows. See `env`.
    script_env: Vec<(String, String)>,
    /// The persistent Python interpreters, named like workspace.
    cancel: Mutex<CancellationToken>,
    /// How many times the operator has cancelled; a queued turn compares it across the wait.
    cancels: AtomicU64,
    /// The current keepalive sleeper; starting a turn or deleting the session retires it.
    keepalive: Mutex<Option<KeepaliveTimer>>,
    /// Distinguishes a finishing sleeper from the one that replaced it.
    keepalive_generation: AtomicU64,
    /// Shared rather than embedded: every tool call waiting holds a copy of the count.
    inbox: Arc<AtomicU64>,
    /// The measured context a notice was last sent at; 0 is never.
    context_asked: AtomicU64,
    /// What every operation that reshapes this session queues behind, FIFO.
    gate: Arc<AsyncMutex<()>>,
    turns: AtomicU64,
    /// The tuning in force, and its model-change count, behind one lock.
    tuning: Mutex<TuningInForce>,
    /// The same count, published so a request in its retry wait ends there.
    ///
    /// # Invariant
    ///
    /// Carries exactly the number `TuningInForce::epoch` holds, written under that
    /// lock: a reader that took the tuning and the watch together can never see one
    /// from before a change and the other from after.
    model_change: watch::Sender<u64>,
    /// The mode in force, and the watch a reading session carries with it.
    ///
    /// # Invariant
    ///
    /// Behind a lock because `set_session --mode` may land while a turn runs. One
    /// value for both facts, because they are one fact: the watch exists exactly
    /// while the mode is `read`. Every tool call reads it again, so the mode a
    /// call runs under is the one in force when it was made.
    /// See `docs/notes/server-explore.md`.
    mode: Mutex<InForce>,
    /// The session this row is a dream of, fixed at birth; `None` is ordinary.
    dream_of: Option<i64>,
    /// The session this row is an archive of, fixed at birth; `None` is ordinary.
    mentor_of: Option<i64>,
    /// Set once the rows are gone, so a queued turn gives up instead of writing.
    deleted: AtomicBool,
    /// Set by a `cancel` that found the turn in `wait`: the next start resumes it.
    resumable: Arc<AtomicBool>,
    /// Set by `interrupt_session`: the turn ends where it stands, and no restart owes it.
    ///
    /// # Invariant
    ///
    /// Cleared when the next turn starts, so it says what ended the turn in flight and
    /// nothing about the one after it. A tool call reads it to say which stop cut it,
    /// and the session row reads it to say the same to a window.
    interrupted: Arc<AtomicBool>,
    /// Whether a call is inside `wait` right now: the one work a cancel keeps.
    waiting: Arc<AtomicBool>,
    /// When the wait ends, epoch ms; 0 is none. A restart continues what was left.
    until: Arc<AtomicI64>,
    /// Set before the workspace end, so a stop announced now is the command's, not the exit's.
    closing: Arc<AtomicBool>,
    /// The path space this session's paths live on, and the connection it keeps.
    ///
    /// # Invariant
    ///
    /// Read from the live workspace's machine, and held as one value: a move replaces
    /// it, and every reader of a reference shares the one connection inside it.
    /// See `docs/notes/server-space.md`.
    space: Mutex<crate::space::Space>,
    /// The directory this session was placed at, as `set_session` last said.
    ///
    /// # Invariant
    ///
    /// Not where its shell stands: a `cd` moves a shell and not a session, so this is
    /// what the prompt's index was read against when the head was stamped. A later
    /// move does not rewrite that head. A session on a remote it has not reached yet
    /// has none -- the first connection fills it. See `docs/notes/server-meta.md`.
    placed: Mutex<Option<PathBuf>>,
    /// The parts of an answer that are still being written.
    ///
    /// # Invariant
    ///
    /// What a refill sends besides the stored rows, and the only copy of the text
    /// after the last row: the drafts on disk lag by a quarter second, so a window
    /// that reconnected mid-answer would otherwise lose that tail. Every update lands
    /// inside [`crate::bus::EventBus::step`], so text and cursor are read together.
    open: Mutex<Vec<OpenPart>>,
    /// A move asked for while a turn held the session, waiting for that turn to end.
    ///
    /// # Invariant
    ///
    /// Only the holder of the gate may take it: applying a move ends workspace, and the
    /// turn that held the gate read the shell set at its start.
    pending_move: Mutex<Option<MoveRequest>>,
}

/// One part of an answer that has not been stored yet.
///
/// # Invariant
///
/// The text is the whole of what has been published for this part, and it is
/// only ever read inside the event bus's gate: a reader that took it outside
/// would have text whose chunks it was also about to be told, and the same
/// letters would land twice. See `docs/notes/server-session.md`.
#[derive(Debug, Clone)]
pub struct OpenPart {
    /// The provider's id for the item, so a row landing can retire its part.
    pub item: String,
    /// The row this item reserved, so a window that reconnects draws into it.
    pub index: i64,
    pub turn: u64,
    pub part: protocol::ResponsePart,
    pub call_id: Option<String>,
    pub text: String,
}

impl SessionHandle {
    /// Adds a chunk to the part being written, keeping the text so far.
    pub fn open_push(
        &self,
        item: &str,
        turn: u64,
        part: protocol::ResponsePart,
        call_id: Option<String>,
        index: i64,
        text: &str,
    ) {
        let mut open = self.inner.open.lock().unwrap_or_else(|e| e.into_inner());
        match open.iter_mut().find(|open| open.item == item) {
            Some(entry) => {
                entry.text.push_str(text);
                if index > 0 {
                    entry.index = index;
                }
            }
            None => open.push(OpenPart {
                item: item.to_string(),
                index,
                turn,
                part,
                call_id,
                text: text.to_string(),
            }),
        }
    }

    /// Forgets one part: its row is written, so the transcript says it now.
    pub fn open_done(&self, item: &str) {
        let mut open = self.inner.open.lock().unwrap_or_else(|e| e.into_inner());
        open.retain(|open| open.item != item);
    }

    /// Forgets every part still being written: the turn that wrote them ended.
    pub fn open_clear(&self) {
        self.inner
            .open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Every part still being written, as of this moment.
    pub fn open_parts(&self) -> Vec<OpenPart> {
        self.inner
            .open
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn id(&self) -> i64 {
        self.inner.id
    }

    pub fn name(&self) -> &str {
        &self.inner.name
    }

    pub fn workspace(&self) -> Arc<Mutex<Workspace>> {
        self.inner.workspace.clone()
    }

    /// What a program this session starts sees: never the server's own environment.
    pub fn env(&self) -> Vec<(String, String)> {
        let mut env = self.inner.script_env.clone();
        env.extend(session_vars(&self.inner.store, &self.inner.name));
        env
    }

    /// Marks the way out, so a call in flight can say what ended it.
    ///
    /// # Invariant
    ///
    /// A channel's program is a relay's, not this server's child, so nothing here
    /// ends one: `cancel` is what stops them. This flag is only what tells a running
    /// call that the stop was the server's own exit.
    pub fn closing(&self) {
        self.inner.closing.store(true, Ordering::SeqCst);
    }

    /// Puts this session's workspace on another endpoint, in another directory.
    ///
    /// # Invariant
    ///
    /// The caller holds the gate: a turn reads the workspace at its start and holds
    /// it for the turn, and the swap is one assignment under the lock every tool call
    /// reads it through. A move ends no channel -- a channel belongs to the machine
    /// it was started on, and the move only changes where the next one starts.
    pub async fn relocate(
        &self,
        local: Endpoint,
        remote: Option<crate::remotes::RemoteConfig>,
        cwd: Option<PathBuf>,
    ) -> anyhow::Result<()> {
        let fresh = Workspace::of(local, remote, cwd)?;
        {
            let mut workspace = self
                .inner
                .workspace
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *workspace = fresh;
        }
        tracing::info!(session = %self.inner.name, "session moved");
        Ok(())
    }

    /// What this session was told to use. Read at the start of every turn.
    pub fn tuning(&self) -> Tuning {
        self.inner
            .tuning
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tuning
            .clone()
    }

    /// The tuning in force, and the watch a request built from it carries.
    ///
    /// # Invariant
    ///
    /// One lock for both, so the epoch a request is stamped with is the model its
    /// client was built from: a change landing between the two reads would otherwise
    /// leave a request sent on the old model that no watch would ever end.
    pub fn model_in_force(&self) -> (Tuning, ModelWatch) {
        let in_force = self.inner.tuning.lock().unwrap_or_else(|e| e.into_inner());
        let watch = ModelWatch {
            seen: in_force.epoch,
            changes: self.inner.model_change.subscribe(),
        };
        (in_force.tuning.clone(), watch)
    }

    /// Replaces the tuning. The caller has already written it down; this is the
    /// copy turns read.
    ///
    /// # Invariant
    ///
    /// The count moves only when the model string differs, so a `set_session` that
    /// names the model already in force cuts no retry.
    pub fn set_tuning(&self, tuning: Tuning) {
        let mut in_force = self.inner.tuning.lock().unwrap_or_else(|e| e.into_inner());
        if in_force.tuning.model != tuning.model {
            in_force.epoch = in_force.epoch.wrapping_add(1);
            self.inner.model_change.send_replace(in_force.epoch);
        }
        in_force.tuning = tuning;
    }

    /// What this session's programs run as. Read at the start of every tool call.
    pub fn mode(&self) -> crate::explore::Mode {
        self.inner
            .mode
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mode
    }

    /// The session this one is a disposable dream of, if it is one. Fixed at
    /// birth. See `docs/notes/server-dream.md`.
    pub fn dream_of(&self) -> Option<i64> {
        self.inner.dream_of
    }

    /// The session this one is an archive of, if it is one. Fixed at birth.
    pub fn mentor_of(&self) -> Option<i64> {
        self.inner.mentor_of
    }

    /// The look a program call of this session takes when it ends, if it takes one.
    pub fn explore(&self) -> Option<Arc<crate::explore::Watch>> {
        self.inner
            .mode
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .watch
            .clone()
    }

    /// Replaces the mode. The caller has already written it down; this is the copy
    /// tool calls read.
    ///
    /// # Invariant
    ///
    /// The look survives a mode that stays a read, so a change of some other setting
    /// does not throw away what the next call is compared against.
    pub fn set_mode(&self, mode: crate::explore::Mode) {
        let mut held = self.inner.mode.lock().unwrap_or_else(|e| e.into_inner());
        held.watch = match mode {
            crate::explore::Mode::Read => {
                held.watch.take().or_else(|| crate::explore::watch_of(mode))
            }
            crate::explore::Mode::All | crate::explore::Mode::Chat => None,
        };
        held.mode = mode;
    }

    /// Records that a message landed which no running turn can read yet.
    ///
    /// See `docs/notes/server-session.md`.
    pub fn note_message(&self) {
        self.inner.inbox.fetch_add(1, Ordering::SeqCst);
    }

    /// Records that the loop told this session its context reached the threshold.
    ///
    /// # Invariant
    ///
    /// True only once per crossing: the agent is told when the threshold is
    /// crossed, not on every step that stays above it. The first notice is at the
    /// threshold; each later one waits for a granule of growth that shrinks as the
    /// context nears the model's real window, so the advice comes faster the less
    /// room is left. A handover empties the session and re-arms the notice.
    pub fn note_context_asked(&self, tokens: u64, budget: u64, window: Option<u64>) -> bool {
        let mut current = self.inner.context_asked.load(Ordering::SeqCst);
        loop {
            // A quarter of the room left to the window: sparse far off, dense near it.
            // No window: a quarter of the budget.
            let granule = match window {
                Some(w) => (w.saturating_sub(current) / 4).max(1),
                None => (budget / 4).max(1),
            };
            // Never told, or told at a size this has since fallen well below:
            // a handover empties the session and re-arms the notice.
            let fresh = current == 0 || tokens.saturating_add(granule) < current;
            // Or it has grown a granule past what was announced.
            let grown = tokens > current.saturating_add(granule);
            if !fresh && !grown {
                return false;
            }
            match self.inner.context_asked.compare_exchange(
                current,
                tokens,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    /// Takes the count, so a tool call can see whether one arrived while it waited.
    ///
    /// See `docs/notes/server-session.md`.
    pub fn inbox_signal(&self) -> InboxSignal {
        let epoch = self.inner.inbox.clone();
        let since = epoch.load(Ordering::SeqCst);
        InboxSignal { epoch, since }
    }

    /// Whether someone holds the gate right now; only good for deciding to log a wait.
    pub fn busy(&self) -> bool {
        self.inner.gate.clone().try_lock_owned().is_err()
    }

    /// How many turns this session has started.
    ///
    /// # Invariant
    ///
    /// A keepalive timer belongs to the turn whose end armed it: the next turn's start
    /// retires it, so a notice never fires against a cache a newer turn just warmed.
    /// See `docs/notes/server-dream.md`.
    pub fn turn_epoch(&self) -> u64 {
        self.inner.turns.load(Ordering::SeqCst)
    }

    /// Atomically claims the gate if it is free, before the caller spawns any work.
    pub fn try_claim(&self) -> Option<OwnedMutexGuard<()>> {
        self.inner.gate.clone().try_lock_owned().ok()
    }

    /// Waits until nothing else is reshaping this session, then holds the gate.
    ///
    /// # Invariant
    ///
    /// The guard is the point: dropping it lets the next one in, even if the
    /// holder panics.
    pub async fn claim(&self) -> OwnedMutexGuard<()> {
        self.inner.gate.clone().lock_owned().await
    }

    /// Cancels any in-flight turn and returns a fresh token for the next one.
    ///
    /// # Invariant
    ///
    /// The caller already holds `claim`; otherwise this stops the turn it is
    /// meant to wait behind.
    pub fn new_turn(&self) -> (u64, CancellationToken) {
        let mut guard = self.inner.cancel.lock().unwrap_or_else(|e| e.into_inner());
        guard.cancel();
        let token = CancellationToken::new();
        *guard = token.clone();
        // A new turn is not a waiting one: a shutdown that kept the last turn for
        // the next start has no claim on this one.
        self.inner.resumable.store(false, Ordering::SeqCst);
        self.inner.interrupted.store(false, Ordering::SeqCst);
        let turn = self.inner.turns.fetch_add(1, Ordering::Relaxed) + 1;
        self.retire_keepalive();
        (turn, token)
    }

    /// Installs the session's only keepalive sleeper if the expected turn is still current.
    ///
    /// # Invariant
    ///
    /// The deleted check and replacement share one lock with `mark_deleted`, so a timer
    /// cannot be installed after deletion has retired the slot. A turn that starts after
    /// this returns cancels the returned token in `new_turn`.
    pub fn start_keepalive(&self, expected_turn: u64) -> Option<(u64, CancellationToken)> {
        let mut current = self
            .inner
            .keepalive
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.is_deleted() || self.turn_epoch() != expected_turn {
            return None;
        }
        if let Some(previous) = current.take() {
            previous.cancel.cancel();
        }
        let generation = self
            .inner
            .keepalive_generation
            .fetch_add(1, Ordering::Relaxed)
            + 1;
        let cancel = CancellationToken::new();
        *current = Some(KeepaliveTimer {
            generation,
            cancel: cancel.clone(),
        });
        Some((generation, cancel))
    }

    /// Clears a finished sleeper only when it still owns the slot.
    pub fn finish_keepalive(&self, generation: u64) {
        let mut current = self
            .inner
            .keepalive
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if current
            .as_ref()
            .is_some_and(|timer| timer.generation == generation)
        {
            *current = None;
        }
    }

    /// Cancels the current keepalive without installing a replacement.
    fn retire_keepalive(&self) {
        if let Some(timer) = self
            .inner
            .keepalive
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            timer.cancel.cancel();
        }
    }

    /// Cancels the current turn without starting a new one; the turn is dropped.
    pub fn cancel(&self) {
        self.inner.cancels.fetch_add(1, Ordering::SeqCst);
        self.inner
            .cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel();
    }

    /// The flag a tool call reads to know its shell is being ended by an exit.
    pub fn closing_signal(&self) -> Arc<AtomicBool> {
        self.inner.closing.clone()
    }

    /// Whether a turn that is waiting its turn should bother starting.
    pub fn is_deleted(&self) -> bool {
        self.inner.deleted.load(Ordering::SeqCst)
    }

    /// Marks the session's rows gone, for `del_session` to call before it
    /// drops the handle.
    pub fn mark_deleted(&self) {
        self.inner.deleted.store(true, Ordering::SeqCst);
        self.retire_keepalive();
    }

    /// How many cancels have happened, so a queued turn can tell whether one
    /// happened while it was waiting.
    pub fn cancel_epoch(&self) -> u64 {
        self.inner.cancels.load(Ordering::SeqCst)
    }

    /// What a tool call reads to know a `cancel` ended the turn it is inside.
    pub fn stop_signal(&self) -> StopSignal {
        StopSignal {
            resumable: self.inner.resumable.clone(),
            interrupted: self.inner.interrupted.clone(),
            waiting: self.inner.waiting.clone(),
            until: self.inner.until.clone(),
        }
    }

    /// Keeps this turn's row for the next start: a `cancel` found it waiting.
    pub fn mark_resumable(&self) {
        self.inner.resumable.store(true, Ordering::SeqCst);
    }

    /// Says an `interrupt_session` ended this turn, not a `cancel`.
    pub fn mark_interrupted(&self) {
        self.inner.interrupted.store(true, Ordering::SeqCst);
    }

    /// Whether the turn in flight was ended by `interrupt_session`.
    pub fn interrupted(&self) -> bool {
        self.inner.interrupted.load(Ordering::SeqCst)
    }

    /// Remembers a move for whoever holds this session next.
    pub fn queue_move(&self, request: MoveRequest) {
        *self
            .inner
            .pending_move
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(request);
    }

    /// Takes the queued move, if there is one.
    pub fn take_move(&self) -> Option<MoveRequest> {
        self.inner
            .pending_move
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    /// Whether a move is waiting; read by a turn that ends, before it lets go.
    pub fn has_move(&self) -> bool {
        self.inner
            .pending_move
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }

    /// Whether a `cancel` asked this turn to survive the shutdown; clears it, for one turn.
    pub fn take_resumable(&self) -> bool {
        self.inner.resumable.swap(false, Ordering::SeqCst)
    }

    /// Where the session's own shell last said it is, without taking its lock.
    ///
    /// See `docs/notes/server-session.md`.
    pub fn cwd(&self) -> PathBuf {
        self.workspace()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cwd()
    }

    /// The path space this session's paths live on: the machine its directory is on.
    ///
    /// # Invariant
    ///
    /// The space is the session's own machine, never the caller's: a tool that touches
    /// a path touches it there, and asks nothing about which machine that is. It is one
    /// value held for the session's life, so the peer's connection is dialled once. See
    /// `docs/notes/server-space.md`.
    pub fn space(&self) -> crate::space::Space {
        self.inner
            .space
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Points the space at the machine the session now stands on.
    ///
    /// # Invariant
    ///
    /// One value decides the machine for reads and runs alike, so a move swaps it
    /// rather than leaving a stale peer's connection behind.
    pub fn set_space(&self, space: crate::space::Space) {
        *self.inner.space.lock().unwrap_or_else(|e| e.into_inner()) = space;
    }

    /// The directory this session was placed at, when one has been named.
    pub fn placed(&self) -> Option<PathBuf> {
        self.inner
            .placed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Records the directory a move put this session in.
    pub fn set_placed(&self, placed: Option<PathBuf>) {
        *self.inner.placed.lock().unwrap_or_else(|e| e.into_inner()) = placed;
    }

    /// Fills the placement once, when the endpoint's first shell reports it.
    ///
    /// # Invariant
    ///
    /// Never overwrites: a placement is a statement and a report is where a shell
    /// happens to stand, so only the absence of one is filled.
    pub fn place_if_unstated(&self, directory: &std::path::Path) {
        if directory.as_os_str().is_empty() {
            return;
        }
        let mut placed = self.inner.placed.lock().unwrap_or_else(|e| e.into_inner());
        if placed.is_none() {
            *placed = Some(directory.to_path_buf());
        }
    }

    /// The machine this session's directory belongs to.
    pub fn owner(&self) -> Machine {
        self.workspace()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .owner()
    }

    /// The peer this session's directory is on, when it is not this machine.
    ///
    /// # Invariant
    ///
    /// Read from the live workspace, not from the row: the row is what a restart hands
    /// back, and a move swaps the workspace under the lock every tool reads them through.
    pub fn remote_name(&self) -> Option<String> {
        self.workspace()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remote_name()
            .map(str::to_string)
    }

    /// Whether this session's workspace run somewhere other than this machine.
    pub fn on_remote(&self) -> bool {
        self.workspace()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .has_remote()
    }

    /// Keeps the row's directory equal to where an endpoint put this session's shell.
    ///
    /// # Invariant
    ///
    /// Only a session whose workspace are not this machine's writes it, and only once a
    /// shell has connected: the row is what the next start hands back to the endpoint.
    /// A local row stays the directory the session was made in. See
    /// `docs/notes/server-remote.md`.
    pub fn adopt_reported_cwd(&self) {
        // Only the remote's report is a fact about the row.
        let cwd = {
            let workspace = self
                .inner
                .workspace
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if workspace.owner() != Machine::Remote {
                return;
            }
            workspace.dir(Machine::Remote)
        };
        if cwd.as_os_str().is_empty() {
            return;
        }
        // The first report is where this session was put; a later `cd` is not.
        self.place_if_unstated(&cwd);
        if let Err(e) = self
            .inner
            .store
            .set_session_cwd(&self.inner.name, &cwd.to_string_lossy())
        {
            tracing::warn!(
                session = %self.inner.name,
                "could not record where the endpoint put this session: {e}"
            );
        }
    }
}

/// What a stated directory means for a shell on this machine.
///
/// # Invariant
///
/// Absolute, `~` expanded, and read from `base` when relative: the row is what a
/// later shell is started in, so a path stored as typed would move with it.
pub fn stated_directory(stated: &str, base: &Path) -> PathBuf {
    let trimmed = stated.trim();
    let expanded = match trimmed.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => match dirs::home_dir() {
            Some(home) => home.join(rest.trim_start_matches(['/', '\\'])),
            None => PathBuf::from(trimmed),
        },
        _ => PathBuf::from(trimmed),
    };
    let joined = base.join(expanded);
    std::path::absolute(&joined).unwrap_or(joined)
}

/// Where a stated `--cwd` lands, resolved on the destination's side.
///
/// # Invariant
///
/// A path landing on this machine is made absolute against `base`; a path
/// landing on a peer is passed through as written, because only that machine
/// can expand it.
pub fn placed_directory(stated: &str, remote: Option<&str>, base: &Path) -> PathBuf {
    match remote {
        None => stated_directory(stated, base),
        Some(_) => PathBuf::from(stated.trim()),
    }
}

/// Whether a message landed for this session since this signal was taken.
///
/// See `docs/notes/server-session.md`.
#[derive(Clone)]
pub struct InboxSignal {
    epoch: Arc<AtomicU64>,
    since: u64,
}

impl InboxSignal {
    /// True if a message arrived after this signal was taken.
    pub fn arrived(&self) -> bool {
        self.epoch.load(Ordering::SeqCst) != self.since
    }

    /// A signal nothing can raise.
    ///
    /// # Invariant
    ///
    /// A job that outlives the turn which asked for it is not owed to anybody's
    /// message: its own count, so a person speaking ends the turn and not the work.
    pub fn never() -> Self {
        Self {
            epoch: Arc::new(AtomicU64::new(0)),
            since: 0,
        }
    }
}

/// A `cancel` reaching a turn that is inside a tool call.
///
/// # Invariant
///
/// The one place a tool learns what the stop means for its turn: a `wait` marks
/// itself here, and a cancel that finds the mark keeps the turn for the next start.
/// Every other call is interrupted and owes nothing. See
/// `docs/notes/server-commands.md`.
#[derive(Clone)]
pub struct StopSignal {
    resumable: Arc<AtomicBool>,
    /// Set by `interrupt_session`: the turn ends here, and no restart continues it.
    interrupted: Arc<AtomicBool>,
    waiting: Arc<AtomicBool>,
    /// When this wait is due to end, epoch ms; 0 is no wait. The wall clock, not a timer.
    until: Arc<AtomicI64>,
}

impl StopSignal {
    /// A signal nothing asked to stop: what a program of its own runs under.
    ///
    /// # Invariant
    ///
    /// Nothing owes this call to a turn, so nothing can ask it to stop and nothing
    /// has to be replayed. See `docs/notes/server-tools-worker.md`.
    pub fn idle() -> Self {
        Self {
            resumable: Arc::new(AtomicBool::new(false)),
            interrupted: Arc::new(AtomicBool::new(false)),
            waiting: Arc::new(AtomicBool::new(false)),
            until: Arc::new(AtomicI64::new(0)),
        }
    }

    /// Says this call is waiting, with the deadline a `cancel` has to hand on.
    ///
    /// # Invariant
    ///
    /// The mark is cleared by the guard's drop, which an aborted call also runs: a
    /// wait that ended for any reason is not a wait a later cancel can find, and
    /// its deadline is not one a restart should resume.
    pub fn begin_wait(&self, wait: std::time::Duration) -> WaitGuard {
        let until =
            crate::store::now_millis() + i64::try_from(wait.as_millis()).unwrap_or(i64::MAX);
        self.until.store(until, Ordering::SeqCst);
        self.waiting.store(true, Ordering::SeqCst);
        WaitGuard {
            waiting: self.waiting.clone(),
            until: self.until.clone(),
        }
    }

    /// Whether a call is inside `wait` right now.
    pub fn is_waiting(&self) -> bool {
        self.waiting.load(Ordering::SeqCst)
    }

    /// The instant this session's wait ends, when it is inside one.
    ///
    /// # Invariant
    ///
    /// Read by a stop, written into `sessions.waiting_until`: SPEC keeps the wait
    /// rather than the turn, so what has to survive the process is when it was due
    /// to end, never how long it had been running.
    pub fn wait_until(&self) -> Option<i64> {
        match self.is_waiting() {
            true => Some(self.until.load(Ordering::SeqCst)),
            false => None,
        }
    }

    /// Whether a `cancel` decided this turn is the next start's to resume.
    pub fn resumable(&self) -> bool {
        self.resumable.load(Ordering::SeqCst)
    }

    /// Whether `interrupt_session` decided this turn, rather than a `cancel`.
    ///
    /// # Invariant
    ///
    /// SPEC gives the rerun to `cancel` and to it alone: an interrupted turn stops
    /// where it stands, so the sentence a cut call leaves says which of the two it was.
    pub fn interrupted(&self) -> bool {
        self.interrupted.load(Ordering::SeqCst)
    }
}

/// Clears the waiting mark however the call leaves, including an abort.
pub struct WaitGuard {
    waiting: Arc<AtomicBool>,
    until: Arc<AtomicI64>,
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        self.until.store(0, Ordering::SeqCst);
        self.waiting.store(false, Ordering::SeqCst);
    }
}

#[derive(Clone)]
pub struct SessionManager {
    store: Store,
    /// The config this manager reads at the point of use: a session started after
    /// an edit gets what the file says now.
    config: std::sync::Arc<crate::config::Current>,
    /// Detached jobs outlive shell, cancel and restart; `del_session` still deletes
    /// that session's bash.
    detached: DetachedRegistry,
    /// Variables for every session shell, so the model can reach this server via the CLI.
    shell_env: Vec<(String, String)>,
    /// The same facts with a native `PATH`, for programs that are not workspace.
    script_env: Vec<(String, String)>,
    /// The named peers a session may run on. See `docs/notes/server-remote.md`.
    remotes: std::sync::Arc<crate::remotes::Catalog>,
    live: Arc<Mutex<HashMap<String, SessionHandle>>>,
    /// One shell per remote, opened only to list a directory for completion.
    ///
    /// # Invariant
    ///
    /// Kept apart from every session's workspace and never locked while `live` is:
    /// a directory listing is answered while a turn is running, and a Tab must not
    /// queue behind one. See `docs/notes/server-remote.md`.
    /// One file-reading connection per remote, and nobody's shell.
    ///
    /// # Invariant
    ///
    /// Not a session's shell: a message is delivered while that session's command may
    /// be running, and waiting for its lock would make an instant inject wait for a
    /// build. Keyed by remote, so two sessions on one peer share one connection.
    /// One space per remote, so a completion listing and a reference read share a dial.
    spaces: Arc<Mutex<HashMap<String, crate::space::Space>>>,
}

/// What one session adds to either base environment: its name, its model, its machine.
///
/// # Invariant
///
/// Read from the rows every time, so a `set_session --model` is what the next child
/// sees: a shell, a Python and an entry asked the same question give one answer. A
/// session on a peer also says where it stands there (`GONGGA_REMOTE_CWD`), because a
/// skill runs here and joins a relative reference against that directory.
fn session_vars(store: &Store, name: &str) -> Vec<(String, String)> {
    let mut env = Vec::new();
    // A shell cannot learn its own session's name from the outside.
    env.push(("GONGGA_SESSION".to_string(), name.to_string()));
    // ... nor its model or machine: a child is placed from these,
    // not a flagless `set_session`; sticky fill would move it.
    if let Some(row) = store.get_session(name).ok().flatten() {
        if !row.model.trim().is_empty() {
            env.push(("GONGGA_MODEL".to_string(), row.model.clone()));
        }
        if let Some(remote) = row
            .remote
            .clone()
            .filter(|remote| !remote.trim().is_empty())
        {
            env.push(("GONGGA_REMOTE".to_string(), remote));
            if !row.cwd.trim().is_empty() {
                env.push(("GONGGA_REMOTE_CWD".to_string(), row.cwd.clone()));
            }
        }
    }
    env
}

impl SessionManager {
    pub fn new(
        store: Store,
        config: std::sync::Arc<crate::config::Current>,
        detached: DetachedRegistry,
        shell_env: Vec<(String, String)>,
        script_env: Vec<(String, String)>,
        remotes: std::sync::Arc<crate::remotes::Catalog>,
    ) -> Self {
        Self {
            store,
            config,
            detached,
            shell_env,
            script_env,
            remotes,
            live: Arc::new(Mutex::new(HashMap::new())),
            spaces: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// The entries of one directory, as a `--cwd` completion would offer them.
    ///
    /// # Invariant
    ///
    /// Answers bare names and whether each is a directory, with the directory really
    /// read: an empty `directory` is the machine's own starting directory, which the
    /// machine reports for `.`.
    pub async fn list_paths(
        &self,
        remote: Option<&str>,
        directory: &str,
    ) -> anyhow::Result<(String, Vec<(String, bool)>)> {
        let space = self.space_for(remote)?;
        let probe = if directory.trim().is_empty() {
            "."
        } else {
            directory.trim()
        };
        if let Err(why) = space.directory_exists(Path::new(probe)).await {
            anyhow::bail!("remote {remote:?} did not answer about {directory:?}: {why}");
        }
        // An empty path is that machine's own directory, as an empty `cwd` already is.
        let directory = match directory.trim() {
            "" => {
                let start = space
                    .stat(".")
                    .await
                    .ok_or_else(|| anyhow::anyhow!("no directory on {remote:?} to list"))?;
                start.path
            }
            given => given.to_string(),
        };
        let (read, listed) = space
            .list(&directory)
            .await
            .ok_or_else(|| anyhow::anyhow!("remote {remote:?} did not list {directory:?}"))?;
        let mut entries: Vec<(String, bool)> = listed
            .iter()
            .filter(|entry| entry.is_dir || entry.is_file)
            .map(|entry| (entry.name.clone(), entry.is_dir))
            .collect();
        entries.sort();
        Ok((read, entries))
    }

    /// One chunk of a regular file on the machine `remote` names.
    ///
    /// # Invariant
    ///
    /// A directory or other non-regular file is refused before any byte is read.
    pub async fn read_path(
        &self,
        remote: Option<&str>,
        path: &str,
        offset: u64,
    ) -> anyhow::Result<(Vec<u8>, u64, bool)> {
        let space = self.space_for(remote)?;
        let stat = space
            .stat(path)
            .await
            .ok_or_else(|| anyhow::anyhow!("no file at {path:?} on {remote:?}"))?;
        if !stat.is_file {
            anyhow::bail!("{path:?} is not a regular file");
        }
        space.read_chunk(path, offset).await
    }

    /// Refuses a directory the destination does not have.
    ///
    /// # Invariant
    ///
    /// Asked of a `--cwd` a caller states now, never of one a row records: a
    /// session whose directory has since been removed still starts where its row
    /// says, so the removal refuses that command rather than that session.
    pub async fn check_placement(
        &self,
        remote: Option<&str>,
        directory: &Path,
    ) -> anyhow::Result<()> {
        let endpoint = self.endpoint_for(remote)?;
        if !endpoint.is_remote() {
            if directory.is_dir() {
                return Ok(());
            }
            let fault = if directory.exists() {
                "is not a directory"
            } else {
                "does not exist"
            };
            anyhow::bail!("--cwd {} {fault} on this machine", directory.display());
        }
        let name = remote.unwrap_or_default();
        let space = self
            .space_for(Some(name))
            .map_err(|e| anyhow::anyhow!("remote {name:?} has no readable filesystem: {e}"))?;
        let path = directory.to_string_lossy();
        if let Some(file) = space.stat(&path).await {
            if file.is_dir {
                return Ok(());
            }
            let fault = if file.exists {
                "is not a directory"
            } else {
                "does not exist"
            };
            anyhow::bail!("--cwd {path} {fault} on remote {name:?}");
        }
        if let Err(why) = space.directory_exists(directory).await {
            anyhow::bail!("remote {name:?} did not answer about {path}: {why}");
        }
        anyhow::bail!("--cwd {path} does not exist on remote {name:?}")
    }

    /// The space a session on `remote` reads and runs in, its connection kept.
    ///
    /// # Invariant
    ///
    /// One space per remote, so one connection: a listing and a reference read for the
    /// same peer share the dial. A session standing on this machine keeps its own.
    /// See `docs/notes/server-space.md`.
    pub(crate) fn space_for(&self, remote: Option<&str>) -> anyhow::Result<crate::space::Space> {
        let endpoint = self.endpoint_for(remote)?;
        // Keyed by the operator's name, which is what a later call spells again.
        let name = remote
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("")
            .to_string();
        if let Some(space) = self
            .spaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&name)
        {
            return Ok(space.clone());
        }
        let space = crate::space::Space::of(endpoint, (!name.is_empty()).then_some(name.as_str()));
        self.spaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name, space.clone());
        Ok(space)
    }

    /// Re-reads the machine's remotes and drops spaces built from a changed endpoint.
    pub fn refresh_remotes(&self) -> anyhow::Result<crate::remotes::Refresh> {
        let refreshed = self.remotes.refresh()?;
        if refreshed.changed {
            self.spaces
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        Ok(refreshed)
    }

    /// The remote names a session may name, in the file's order.
    pub fn remote_names(&self) -> Vec<String> {
        self.remotes.names()
    }

    /// The detached jobs of every session.
    pub fn detached(&self) -> DetachedRegistry {
        self.detached.clone()
    }

    /// Marks every live session's way out, so a call in flight can say what ended it.
    pub fn closing(&self) {
        let handles: Vec<SessionHandle> = self.live().values().cloned().collect();
        for handle in handles {
            handle.closing();
        }
    }

    fn live(&self) -> MutexGuard<'_, HashMap<String, SessionHandle>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The model the row already carries; `None` is why `set_session` demands one.
    pub fn recorded_model(&self, name: &str) -> Option<String> {
        let row = self.store.get_session(name).ok().flatten()?;
        let model = row.model.trim();
        if model.is_empty() {
            return None;
        }
        Some(
            crate::providers::roster()
                .place(model)
                .map(|e| e.model)
                .unwrap_or_else(|| model.to_string()),
        )
    }

    /// Creates a session or returns the existing one, refusing a remote it does not have.
    ///
    /// # Invariant
    ///
    /// Never moves an existing session: a move ends workspace, and only
    /// [`SessionManager::relocate`] may do that, under the gate, so the two paths cannot
    /// disagree about what "the same session" means. See `docs/notes/server-remote.md`.
    ///
    /// A `worktree` is made with a session, never added to one.
    pub fn ensure_on(
        &self,
        name: &str,
        cwd: Option<&str>,
        model: Option<&str>,
        remote: Option<&str>,
        worktree: Option<&str>,
    ) -> anyhow::Result<SessionHandle> {
        // Resolved before anything is created: an unknown name must not make a session.
        let recorded = remote.and_then(remote_request);
        let endpoint = self.endpoint_for(recorded.as_deref())?;
        // Hold the live lock through the build: competing callers must not each
        // materialise and then overwrite one name.
        let mut live = self.live();
        if let Some(h) = live.get(name) {
            refuse_worktree_on_existing(name, worktree)?;
            self.check_same_remote(name, recorded.as_deref())?;
            return Ok(h.clone());
        }
        if let Some(row) = self.store.get_session(name)? {
            refuse_worktree_on_existing(name, worktree)?;
            self.check_same_remote(name, recorded.as_deref())?;
            let _ = endpoint;
            return self.materialise_locked(row, &mut live);
        }
        // A remote session with no directory starts where its endpoint is. A
        // stated one is read where its shell would read it.
        let cwd = match (cwd, endpoint.is_remote()) {
            (Some(stated), remote) => Some(placed_directory(
                stated,
                if remote { recorded.as_deref() } else { None },
                &std::env::current_dir()?,
            )),
            (None, true) => None,
            (None, false) => Some(std::env::current_dir()?),
        };
        let stored = cwd
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        let current = self.config.now();
        let source = model
            .map(str::to_owned)
            .unwrap_or_else(|| current.model.model());
        let source = source.as_str();
        let id =
            self.store
                .create_session_on(name, source, &stored, recorded.as_deref(), worktree)?;
        // Pin the model itself: reasoning blobs replay only where they were produced.
        let pinned = crate::providers::roster().place(source).map(|e| e.model);
        if let Some(pinned) = &pinned {
            let _ = self
                .store
                .set_session_tuning(id, Some(pinned), None, None, pinned);
        }
        self.materialise_locked(
            SessionRow {
                id,
                name: name.to_string(),
                status: protocol::SessionStatus::Idle,
                model: pinned.unwrap_or_else(|| source.to_string()),
                context_limit: None,
                thinking_effort: None,
                cwd: stored,
                created_at: 0,
                updated_at: 0,
                // Just created: no turn of it has ended yet.
                ended_at: None,
                messages: 0,
                // A session that just came into existence has measured nothing.
                usage: protocol::Usage::default(),
                remote: recorded.clone(),
                cache_tier: None,
                cache_keepalive: false,
                harness_control: true,
                // A session that stated nothing reads the home's `[agent]` setting,
                // which is what the NULL columns mean.
                live_compact_enabled: None,
                live_compact_interval_tokens: None,
                live_compact_mode: None,
                prefix_cache_plan: None,
                // Born in the home's `[session] mode`, or `all` when it states none;
                // `set_session` moves it in the same command.
                mode: self.config.now().session.mode,
                worktree: worktree.map(str::to_string),
                // A worktree is made at the main line's commit and touches nothing.
                worktree_merged: worktree.map(|_| true),
                worktree_changed: worktree.map(|_| false),
                // A session a person named is nobody's dream.
                dream_of: None,
                mentor_of: None,
                dreamed_checkpoint_id: None,
                // A session that just came into existence holds no goal.
                goal: None,
                // Its declared fields are written by the command that created it.
                extensions: None,
                // A session that just came into existence has imported nothing.
                skills: None,
                // A session that just came into existence is not pinned and unwatched.
                marked: false,
                active_at: None,
            },
            &mut live,
        )
    }

    /// The handle if the session is already in memory, without spawning anything.
    pub fn peek(&self, name: &str) -> Option<SessionHandle> {
        self.live().get(name).cloned()
    }

    /// Looks a session up, spawning its workspace on first use.
    pub fn get(&self, name: &str) -> anyhow::Result<SessionHandle> {
        let mut live = self.live();
        if let Some(h) = live.get(name) {
            return Ok(h.clone());
        }
        let row = self
            .store
            .get_session(name)?
            .ok_or_else(|| anyhow::anyhow!("no session named {name:?}"))?;
        self.materialise_locked(row, &mut live)
    }

    /// The endpoint a session's `remote` names; `None` is this machine.
    ///
    /// # Invariant
    ///
    /// An unknown name is refused here: a session that asked for a peer must never
    /// quietly get a local shell instead. See `docs/notes/server-remote.md`.
    /// The peer a name identifies, as the machine's own file spelled it.
    ///
    /// # Invariant
    ///
    /// The name travels with the endpoint: what the card says, what `target` is
    /// answered with and where the workspace run are one fact. A name for this machine
    /// (`none`, or nothing) is `None` -- never a peer called "none".
    pub fn peer(
        &self,
        remote: Option<&str>,
    ) -> anyhow::Result<Option<crate::remotes::RemoteConfig>> {
        let Some(name) = remote.map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(None);
        };
        let endpoint = self.endpoint_for(Some(name))?;
        Ok(endpoint.is_remote().then(|| crate::remotes::RemoteConfig {
            name: name.to_string(),
            endpoint,
        }))
    }

    pub fn endpoint_for(&self, remote: Option<&str>) -> anyhow::Result<Endpoint> {
        let Some(name) = remote.map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(self.local_endpoint()?);
        };
        if name.eq_ignore_ascii_case("none") {
            return Ok(self.local_endpoint()?);
        }
        if name == "local" {
            anyhow::bail!(
                "there is no remote called `local`: name `none`, or leave `--remote` out, \
                 for this machine"
            );
        }
        match self.remotes.find(name) {
            Some(remote) => Ok(remote.endpoint.clone()),
            None => {
                let known = self.remotes.names();
                anyhow::bail!(
                    "no remote named {name:?}; this server knows {}",
                    if known.is_empty() {
                        "no remotes at all".to_string()
                    } else {
                        known
                            .iter()
                            .map(|t| format!("{t:?}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    }
                )
            }
        }
    }

    fn local_endpoint(&self) -> anyhow::Result<Endpoint> {
        let program = crate::config::detect_git_bash()
            .ok_or_else(|| anyhow::anyhow!("no bash on this machine"))?;
        Ok(Endpoint::local(program))
    }

    /// Puts an existing session's workspace on `remote`, in `cwd`.
    ///
    /// # Invariant
    ///
    /// Never applied under a running turn, always remembered instead. The turn holds
    /// the gate, read the shell set at its start and keeps it, so a move landing
    /// under it would end workspace a tool call is using. Queueing rather than refusing
    /// is what makes the feature reachable at all: the one caller that wants to move
    /// a session is the agent working inside it, which is always mid-turn.
    pub async fn relocate(
        &self,
        session: &SessionHandle,
        ask: RemoteAsk,
        cwd: Option<&str>,
    ) -> anyhow::Result<MoveOutcome> {
        // An unstated remote is the one it records: a directory move must not move machines.
        let wanted_remote = match ask {
            RemoteAsk::Keep => self.recorded_remote(session.name()),
            RemoteAsk::Machine(remote) => remote,
        };
        // Resolved before anything is queued: an unknown name must not tear down workspace.
        self.endpoint_for(wanted_remote.as_deref())?;
        let request = MoveRequest {
            remote: wanted_remote,
            cwd: cwd.map(str::to_string),
        };
        let Some(_gate) = session.try_claim() else {
            session.queue_move(request.clone());
            tracing::info!(
                session = %session.name(),
                remote = ?request.remote,
                "move queued behind the running turn"
            );
            return Ok(MoveOutcome::Queued(request));
        };
        let report = self.apply_move(session, &request).await?;
        Ok(MoveOutcome::Applied(report))
    }

    /// Makes a queued move real, for whoever is holding the session.
    ///
    /// # Invariant
    ///
    /// The caller holds the gate. Returns the report when there was something to do,
    /// and `None` when nothing was waiting -- so the same call at the end of every
    /// turn costs a lock and nothing else.
    pub async fn apply_queued_move(
        &self,
        session: &SessionHandle,
    ) -> Option<anyhow::Result<MoveReport>> {
        let request = session.take_move()?;
        Some(self.apply_move(session, &request).await)
    }

    /// Ends the workspace and records the new placement. The caller holds the gate.
    async fn apply_move(
        &self,
        session: &SessionHandle,
        request: &MoveRequest,
    ) -> anyhow::Result<MoveReport> {
        let remote = self.peer(request.remote.as_deref())?;
        let single_cwd = remote.is_none();
        // The row is handed to a shell later, and a relative path there would
        // mean wherever that shell happens to stand.
        let wanted = match request.cwd.as_deref() {
            Some(stated) => Some(placed_directory(
                stated,
                if single_cwd {
                    None
                } else {
                    request.remote.as_deref()
                },
                &session.cwd(),
            )),
            None => None,
        };
        session
            .relocate(self.local_endpoint()?, remote, wanted.clone())
            .await?;
        // The space moves with the workspace.
        session.set_space(self.space_for(request.remote.as_deref())?);
        // A move states the placement; a shell's report does not.
        session.set_placed(wanted.clone());
        // The row is what the next start hands back to the endpoint, so it moves
        // with the workspace rather than after them.
        let placed = match (&wanted, session.cwd().to_string_lossy().to_string()) {
            (Some(path), _) => path.to_string_lossy().into_owned(),
            (None, reported) if !reported.is_empty() => reported,
            (None, _) => String::new(),
        };
        self.store
            .set_session_placement(session.name(), &placed, request.remote.as_deref())?;
        Ok(MoveReport::default())
    }

    /// Refuses a remote that differs from the one a session was created with.
    fn check_same_remote(&self, name: &str, asked: Option<&str>) -> anyhow::Result<()> {
        let Some(asked) = asked else {
            return Ok(());
        };
        let recorded = self
            .store
            .get_session(name)?
            .and_then(|row| row.remote)
            .unwrap_or_else(|| "this machine".to_string());
        if recorded != asked {
            anyhow::bail!(
                "session {name:?} runs on remote {recorded:?}, not {asked:?}; moving it \
                 ends the workspace on the machine it is leaving, so it is `set_session \
                 --remote` that does that, not creating the session."
            );
        }
        Ok(())
    }

    /// The path space a session on `remote` lives in; `None` is this machine.
    ///
    /// # Invariant
    ///
    /// An unknown name is refused here, before anything is made on the wrong machine:
    /// a worktree is built where the session's directory will be, never here by default.
    pub fn space_on(&self, remote: Option<&str>) -> anyhow::Result<crate::space::Space> {
        match remote {
            None => Ok(crate::space::Space::local()),
            Some(remote) => Ok(crate::space::Space::of(
                self.endpoint_for(Some(remote))?,
                Some(remote),
            )),
        }
    }

    /// The path space a session already recorded lives in, without waking its workspace.
    ///
    /// # Invariant
    ///
    /// A live handle is asked first: a move swaps the machine under it, and the row is
    /// only what a restart would hand back.
    pub fn space(&self, name: &str) -> anyhow::Result<crate::space::Space> {
        if let Some(live) = self.peek(name) {
            return Ok(live.space());
        }
        let remote = self.recorded_remote(name);
        self.space_on(remote.as_deref())
    }

    /// What a session's workspace run on, as its row records it.
    pub fn recorded_remote(&self, name: &str) -> Option<String> {
        self.store
            .get_session(name)
            .ok()
            .flatten()
            .and_then(|row| row.remote)
    }

    /// The skills this session imported, as its row stores them: the JSON array, or `None`.
    pub fn skill_imports(&self, name: &str) -> Option<String> {
        self.store
            .get_session(name)
            .ok()
            .flatten()
            .and_then(|row| row.skills)
    }

    fn materialise_locked(
        &self,
        row: SessionRow,
        live: &mut HashMap<String, SessionHandle>,
    ) -> anyhow::Result<SessionHandle> {
        if let Some(h) = live.get(&row.name) {
            return Ok(h.clone());
        }
        // The row's own spelling, kept for the placement below: `row.cwd` moves on.
        let row_cwd = row.cwd.clone();
        let remote = self.peer(row.remote.as_deref())?;
        let cwd = (!row.cwd.trim().is_empty()).then(|| PathBuf::from(&row.cwd));
        // The endpoint judges its own directory: this filesystem would answer wrongly.
        let cwd = match (&remote, cwd) {
            (None, Some(cwd)) if cwd.exists() => Some(cwd),
            (None, _) => Some(std::env::current_dir()?),
            (Some(_), cwd) => cwd,
        };
        let workspace = Workspace::of(self.local_endpoint()?, remote, cwd.clone())?;
        let space = self.space_for(row.remote.as_deref())?;
        tracing::debug!(session = %row.name, model = %row.model, cwd = ?cwd, "session workspace ready");
        let handle = SessionHandle {
            inner: Arc::new(SessionInner {
                id: row.id,
                name: row.name.clone(),
                store: self.store.clone(),
                workspace: Arc::new(Mutex::new(workspace)),
                script_env: self.script_env.clone(),
                cancel: Mutex::new(CancellationToken::new()),
                cancels: AtomicU64::new(0),
                keepalive: Mutex::new(None),
                keepalive_generation: AtomicU64::new(0),
                inbox: Arc::new(AtomicU64::new(0)),
                context_asked: AtomicU64::new(0),
                gate: Arc::new(AsyncMutex::new(())),
                turns: AtomicU64::new(0),
                model_change: watch::Sender::new(0),
                tuning: Mutex::new(TuningInForce {
                    epoch: 0,
                    tuning: Tuning {
                        // The row's own spelling first; a row that only knows the name
                        // still finds its provider through the roster.
                        model: Some(
                            crate::providers::roster()
                                .place(&row.model)
                                .map(|e| e.model)
                                .unwrap_or_else(|| row.model.clone()),
                        ),
                        context_limit: row.context_limit,
                        thinking_effort: row.thinking_effort,
                        cache_tier: row.cache_tier,
                        dream: row.cache_keepalive,
                        harness_control: row.harness_control,
                        live_compact_enabled: row.live_compact_enabled,
                        live_compact_interval_tokens: row.live_compact_interval_tokens,
                        live_compact_mode: row.live_compact_mode,
                        prefix_cache_plan: row.prefix_cache_plan,
                    },
                }),
                mode: Mutex::new(crate::session::InForce {
                    mode: row.mode,
                    watch: crate::explore::watch_of(row.mode),
                }),
                dream_of: row.dream_of,
                mentor_of: row.mentor_of,
                deleted: AtomicBool::new(false),
                resumable: Arc::new(AtomicBool::new(false)),
                interrupted: Arc::new(AtomicBool::new(false)),
                waiting: Arc::new(AtomicBool::new(false)),
                until: Arc::new(AtomicI64::new(0)),
                closing: Arc::new(AtomicBool::new(false)),
                space: Mutex::new(space),
                placed: Mutex::new((!row_cwd.trim().is_empty()).then(|| PathBuf::from(&row_cwd))),
                open: Mutex::new(Vec::new()),
                pending_move: Mutex::new(None),
            }),
        };
        // A session that read before the restart reads still: this is its baseline.
        crate::explore::prime(handle.explore(), handle.cwd());
        live.insert(row.name, handle.clone());
        Ok(handle)
    }

    pub fn delete(&self, name: &str) -> anyhow::Result<bool> {
        // Mark first: a turn already waiting behind this deletion must see it and stop.
        if let Some(handle) = self.live().get(name) {
            handle.mark_deleted();
        }
        self.live().remove(name);
        // Files go with it, if nothing else names them: ask the rows.
        let orphans = self.store.orphaned_blobs(name).unwrap_or_default();
        let dropped = self.store.delete_session(name)?;
        if dropped && !orphans.is_empty() {
            crate::blobs::drop_all(&orphans);
        }
        Ok(dropped)
    }

    /// Moves one session out of the live database and into `archive.db` beside it.
    ///
    /// # Invariant
    ///
    /// The live handle goes first, marked deleted, so a turn already waiting behind
    /// this stops instead of writing into a session no longer live. Its files stay:
    /// the archive keeps what its rows name, and a blob another session shares would
    /// be lost by a drop keyed on one name.
    pub fn archive(&self, name: &str) -> anyhow::Result<bool> {
        if let Some(handle) = self.live().get(name) {
            handle.mark_deleted();
        }
        self.live().remove(name);
        Ok(self.store.archive_session(name)?.is_some())
    }

    pub fn list(&self) -> anyhow::Result<Vec<SessionRow>> {
        self.store.list_sessions()
    }

    /// Every session with a live handle, i.e. one whose workspace exist in memory.
    pub fn live_sessions(&self) -> Vec<SessionHandle> {
        self.live().values().cloned().collect()
    }
}

/// One word for a POSIX shell: single-quoted, with an embedded quote escaped.
fn quote_word(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The one spelling of a session's directory, as the prompt and the layouts key it.
///
/// # Invariant
///
/// Two spellings of one directory render one string: a re-spelling would rewrite the
/// cached tail, and two sessions of that directory would plan from two layouts. See
/// `docs/notes/server-prefix-cache.md`.
pub fn stated(cwd: &std::path::Path) -> String {
    let resolved = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let text = resolved.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(rest) => rest.to_string(),
        None => text,
    }
}
