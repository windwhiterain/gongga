//! The agent loop: one user message in, a stream of events out.
//! See `docs/notes/server-agent.md`.

use std::any::Any;
use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use futures_util::FutureExt;
use protocol::{
    Event, LogLevel, ResponseEvent, ResponsePart, SessionInfo, SessionStatus, ToolAnswerEvent,
    ToolStream, TurnOutcome,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::bus::EventBus;
use crate::llm::{LlmClient, LlmEvent};
use crate::providers::{self};
use crate::session::SessionHandle;
use crate::store::{Boundary, Delivered, Kind, Store};
use crate::tools::{ToolContext, ToolRegistry};

/// A turn that failed because the provider refused the request or stopped answering.
///
/// # Invariant
///
/// The origin of a failure rides the error, not its wording: the monitor that
/// runs on a provider failure is the `providers` one, and the monitor that runs on
/// anything else is none of its business. Reading the reason out of a message would
/// make a wording change a routing change.
#[derive(Debug)]
pub struct ProviderFailure(pub String);

/// How many of one turn's requests the provider's inspection may refuse before it stops.
const MODERATION_PER_TURN: u32 = 3;

/// Reasoning-only half-steps in a row one turn resumes before accepting silence: a repair
/// bound, not a work budget.
const RESUME_ROUNDS: u32 = 3;

/// Identical tool calls in a row before the harness asks the model to stop repeating.
const REPEATED_CALL_ROUNDS: u32 = 3;

impl std::fmt::Display for ProviderFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ProviderFailure {}

pub struct Agent {
    pub store: Store,
    /// The sessions and their one explicitly refreshed remotes snapshot.
    pub sessions: crate::session::SessionManager,
    /// The machine's roster, which `--model` names resolve against: the snapshot
    /// an explicit `update_providers` installs.
    pub providers: providers::Handle,
    /// Clients for sessions that named their own model, by `provider/model_name`.
    ///
    /// # Invariant
    ///
    /// Keyed by the roster read and the config read that produced each one: a cached
    /// client carries the base URL, the key, the timeouts and the model it was built
    /// from, so one kept across a reload sends the new model to the old endpoint, and
    /// one kept across an edit sends the timeout the file no longer states.
    pub clients: std::sync::Mutex<std::collections::HashMap<String, (u64, u64, Arc<LlmClient>)>>,
    /// The tool table installed by the explicit config refresh door.
    pub(crate) tools: std::sync::RwLock<Arc<ToolRegistry>>,
    pub(crate) build_tools: Box<dyn Fn(&crate::config::Config) -> Arc<ToolRegistry> + Send + Sync>,
    /// The channels `exec` speaks to, and what a context is built with.
    pub channels: Arc<crate::tools::channel::Channels>,
    pub bus: EventBus,
    /// The session rows this server last published, so a change is sent as the
    /// one row that changed.
    ///
    /// # Invariant
    ///
    /// Status writes and complete session snapshots use this same lock. A
    /// snapshot taken before a status change may not be published after it, or
    /// an older `idle` row would overwrite a newer `running` status in a client.
    pub published: Arc<std::sync::Mutex<Vec<SessionInfo>>>,
    /// The home this call belongs to: what a worker needs to be started.
    pub home: PathBuf,
    /// The home's config as the explicit refresh door last installed it, not what
    /// the process started with.
    pub config: Arc<crate::config::Current>,
    /// Where capped tool output is spilled; without it the tail is lost.
    pub output_dir: PathBuf,
    /// The live raw SSE switch shared by every model client for this home.
    pub raw_sse: Arc<AtomicBool>,
    /// The server's stop token: a quota read the stop abandons is not a failure.
    pub shutdown: tokio_util::sync::CancellationToken,
}

impl Agent {
    /// The installed tool table, without reading the filesystem.
    pub fn tools(&self) -> Arc<ToolRegistry> {
        self.tools.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Builds and installs the table for one explicit config read.
    ///
    /// # Invariant
    ///
    /// The table and the config snapshot are refreshed by the same door, so a call
    /// never looks up a row in a table built from another read.
    pub fn refresh_tools(&self, config: &crate::config::Config) -> Arc<ToolRegistry> {
        let fresh = (self.build_tools)(config);
        let mut tools = self.tools.write().unwrap_or_else(|e| e.into_inner());
        *tools = fresh.clone();
        fresh
    }

    /// Writes one row to the log and announces it, in that order.
    ///
    /// # Invariant
    ///
    /// The log is the source of truth and the bus its notification: the row is on
    /// disk before anybody is told, and every row the agent writes goes through
    /// here, so a subscriber can always read what it was told about.
    ///
    /// A failed write is a warning, not a panic: the turn is what matters, and a
    /// log that refuses a row must not take the conversation with it.
    pub fn log_event(&self, session: Option<i64>, kind: &str, payload: &serde_json::Value) {
        let row = match self.store.append_event_row(session, kind, payload) {
            Ok(row) => row,
            Err(e) => {
                tracing::warn!(kind, error = %e, "could not write an event row");
                return;
            }
        };
        self.bus.publish(Event::Record {
            id: row.id,
            index: row.index,
            session: row
                .session_id
                .and_then(|id| self.store.name_of_session(id).ok().flatten()),
            kind: row.kind,
            payload: payload.clone(),
            at: row.created_at,
        });
    }

    /// Runs one already-claimed turn whose user messages and obligations are durable.
    ///
    /// # Invariant
    ///
    /// The gate stays held until the ending is written: an interrupt ends a call wait,
    /// and the notice about that call wakes the session at once. A gate free when
    /// `turn_inner` returned let that wake start the next turn inside the window, so
    /// its row was saved before the text the cancel preserved. See
    /// `docs/notes/server-agent.md`.
    pub async fn run_turn(
        &self,
        session: &SessionHandle,
        tasks: Vec<i64>,
        epoch: u64,
        gate: tokio::sync::OwnedMutexGuard<()>,
    ) -> (TurnOutcome, bool) {
        let started = std::time::Instant::now();
        // Dropped last, after the ending exists: nothing may start the next turn first.
        let _gate = gate;
        let outcome = AssertUnwindSafe(self.turn_inner(session, epoch))
            .catch_unwind()
            .await;
        let (outcome, steps, origin) = match outcome {
            Ok(triple) => triple,
            Err(payload) => {
                let message = panic_message(&payload);
                tracing::error!(session = %session.name(), "turn panicked: {message}");
                self.write_error(
                    session.id(),
                    session.name(),
                    &format!("{}: turn panicked: {message}", session.name()),
                );
                (TurnOutcome::Failed, 0, Some("harness"))
            }
        };
        // Captured before anything else: a next turn may already be resetting the flags.
        let interrupted = session.interrupted();
        // No part outlives its turn: what is left is text whose row was never written.
        session.open_clear();
        // `turn_end` carries a successful turn's whole answer; other outcomes carry none.
        let mut row = serde_json::json!({
            "outcome": outcome,
            "steps": steps,
            // Why it failed, for the monitor that reads this row back: a
            // provider's refusal is the `providers` monitor's business.
            "origin": origin,
            "elapsed_ms": started.elapsed().as_millis() as u64,
            // The mode the turn ran under, so a subscriber can act only on `all`.
            "mode": session.mode().as_str(),
        });
        // Only a successful turn ends: a stop is interrupted and a failure is failed.
        // See server-agent.md.
        let kind = match outcome {
            TurnOutcome::Cancelled => "turn_interrupted",
            TurnOutcome::Failed => "turn_failed",
            TurnOutcome::Done => {
                row["answer"] =
                    serde_json::json!(self.store.last_answer(session.id()).unwrap_or(None));
                // The outline's node: this turn's answer row; the gate holds the
                // turn number. A turn without an answer states no node.
                let turn = session.turn_epoch();
                row["turn"] = serde_json::json!(turn);
                if let Ok(Some((index, _))) =
                    self.store.answer_row_of_turn(session.id(), turn as i64)
                {
                    row["answer_index"] = serde_json::json!(index);
                }
                "turn_end"
            }
        };
        self.log_event(Some(session.id()), kind, &row);
        let (status, detail) = match outcome {
            TurnOutcome::Done => (SessionStatus::Idle, None),
            // SPEC's split: cancel cancels and a restart continues; interrupt ends it.
            TurnOutcome::Cancelled if interrupted => {
                (SessionStatus::Idle, Some("interrupted".to_string()))
            }
            TurnOutcome::Cancelled => (SessionStatus::Idle, Some("cancelled".to_string())),
            TurnOutcome::Failed => (SessionStatus::Error, Some("see log".to_string())),
        };
        let preserve = session.take_resumable();
        let mut published = self.published.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) =
            self.store
                .finish_turn(session.id(), session.name(), &tasks, status, preserve)
        {
            tracing::error!(session = %session.name(), error = %e, "could not finish the durable turn");
        }
        if !session.is_deleted() {
            if let Some(row) = published.iter_mut().find(|row| row.name == session.name()) {
                row.status = status;
            }
            // Whether the epilogue starts another turn at once; the status a
            // client decides on carries that answer.
            let continues = outcome == TurnOutcome::Done
                && session.dream_of().is_none()
                && (self.goal_running(session)
                    || crate::inbox::inbox_owes_a_turn(&self.store, session.name()));
            self.bus.publish(Event::Status {
                session: session.name().to_string(),
                status,
                detail,
                outcome: Some(outcome),
                continues,
            });
        }
        (outcome, interrupted)
    }

    /// Whether this session's stored goal still asks for the next turn.
    fn goal_running(&self, session: &SessionHandle) -> bool {
        matches!(
            self.store.goal_of(session.id()),
            Ok(Some(goal)) if goal.state == crate::goal::State::Running
        )
    }

    /// Persists and publishes one nonterminal session status.
    fn publish_status(&self, id: i64, name: &str, status: SessionStatus) {
        let mut published = self.published.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(error) = self.store.set_status(id, status) {
            tracing::warn!(session = %name, error = %error, "could not store session status");
        }
        if let Some(row) = published.iter_mut().find(|row| row.name == name) {
            row.status = status;
        }
        self.bus.publish(Event::Status {
            session: name.to_string(),
            status,
            detail: None,
            outcome: None,
            continues: false,
        });
    }

    async fn turn_inner(
        &self,
        session: &SessionHandle,
        epoch: u64,
    ) -> (TurnOutcome, u32, Option<&'static str>) {
        let name = session.name().to_string();
        let id = session.id();
        if session.cancel_epoch() != epoch {
            // Cancelled while queued: running looks like the interrupt did nothing.
            tracing::info!(session = %name, "turn dropped: cancelled while queued");
            return (TurnOutcome::Cancelled, 0, None);
        }
        if session.is_deleted() {
            tracing::info!(session = %name, "turn dropped: session was deleted before starting");
            return (TurnOutcome::Cancelled, 0, None);
        }
        let (turn, cancel) = session.new_turn();
        let started = std::time::Instant::now();

        self.publish_status(id, &name, SessionStatus::Running);

        // No step ceiling: it ends on a stop, a cancel or a failure, and every break sets it.
        let mut step: u32 = 0;
        // The step whose refusal was already answered with a row.
        let mut repaired: Option<u32> = None;
        // Reasoning-only half-steps since the last tool call. The bound stops endless reasoning; work resets it.
        let mut resumed: u32 = 0;
        // Read once, so a turn sends one tier on every step; a set_session that
        // lands mid-turn is meant for the next one.
        let stated_tier = session.tuning().cache_tier;
        let mut repeated_calls = RepeatedToolCalls::default();

        // Inspection refusals this turn has absorbed; see `docs/notes/server-llm.md`.
        let moderation = std::sync::atomic::AtomicU32::new(0);
        let outcome = loop {
            // A `cancel` ends the turn here, where it can be stored whole.
            if cancel.is_cancelled() {
                break (TurnOutcome::Cancelled, step, None);
            }
            // Step boundary: a user line between a call and its result is rejected, so inject here.
            let delivered = self.deliver_inbox(id, &name, Boundary::Step);
            if delivered.end_turn {
                break (TurnOutcome::Done, step, None);
            }
            // Read here every step: a `set_session` landing mid-turn is meant for the
            // next request.
            let (llm, effort, budget, window, model) = match self.settings(&name, session) {
                Ok(settings) => settings,
                Err(e) => {
                    // A model that is not in the roster or has no key is the roster's
                    // business, which is the same monitor as a refusal.
                    self.error(id, &name, "resolving the session's provider", e);
                    break (TurnOutcome::Failed, step, Some("provider"));
                }
            };
            if step == 0 {
                tracing::info!(
                    session = %name,
                    model = %llm.model(),
                    effort = effort.as_deref().unwrap_or("-"),
                    budget,
                    "turn start"
                );
            }
            // Ask before the request is built, so this is the step that hears it.
            self.maybe_notify_context(session, id, &name, budget, window);
            self.maybe_request_live_compact(session, id, &name);
            let cwd = session.cwd();
            tracing::info!(
                session = %name,
                step,
                model = %llm.model(),
                effort = effort.as_deref().unwrap_or("-"),
                "step start"
            );
            let attempt = Attempt {
                number: step,
                llm: &llm,
                effort: effort.as_deref(),
                cwd: &cwd,
                tier: stated_tier.as_deref(),
                moderation: &moderation,
                model: &model,
            };
            let step_id = match self.store.begin_step(id, turn, step) {
                Ok(step_id) => step_id,
                Err(e) => {
                    self.error(id, &name, "opening a step", e);
                    break (TurnOutcome::Failed, step, Some("harness"));
                }
            };
            match self
                .step(
                    session,
                    id,
                    &name,
                    turn,
                    &cancel,
                    &attempt,
                    &mut repeated_calls,
                )
                .await
            {
                Ok(StepResult::Finished) => {
                    if let Err(e) = self.store.repair_step(step_id) {
                        self.error(id, &name, "completing a step", e);
                        break (TurnOutcome::Failed, step, Some("harness"));
                    }
                    self.count_accepted_request(session, &llm);
                    // A message that asks for a turn of its own is left for that turn;
                    // a terminal inject ends this one here.
                    let delivered = self.deliver_inbox(id, &name, Boundary::TurnEnd);
                    if delivered.end_turn || delivered.owed {
                        break (TurnOutcome::Done, step, None);
                    }
                    if delivered.count > 0 {
                        step = step.wrapping_add(1);
                        continue;
                    }
                    break (TurnOutcome::Done, step, None);
                }
                Ok(StepResult::RanTools) => {
                    if let Err(e) = self.store.repair_step(step_id) {
                        self.error(id, &name, "completing a step", e);
                        break (TurnOutcome::Failed, step, Some("harness"));
                    }
                    self.count_accepted_request(session, &llm);
                    // The bound counts silence, not work: this step ended the silence, so the
                    // next half-step is the first of a new run.
                    resumed = 0;
                }
                Ok(StepResult::Resumed) => {
                    if let Err(e) = self.store.repair_step(step_id) {
                        self.error(id, &name, "completing a step", e);
                        break (TurnOutcome::Failed, step, Some("harness"));
                    }
                    self.count_accepted_request(session, &llm);
                    resumed += 1;
                    if resumed >= RESUME_ROUNDS {
                        break (TurnOutcome::Done, step, None);
                    }
                    // The next step fills the resume boundary and asks the model to act on its thought.
                    step = step.wrapping_add(1);
                    continue;
                }
                Ok(StepResult::Stopped) => {
                    let _ = self.store.repair_step(step_id);
                    break (TurnOutcome::Cancelled, step, None);
                }
                Ok(StepResult::ModelChanged) => {
                    if let Err(e) = self.store.repair_step(step_id) {
                        self.error(id, &name, "completing a superseded step", e);
                        break (TurnOutcome::Failed, step, Some("harness"));
                    }
                    // The same step, not the next: the ladder resets by construction.
                    continue;
                }
                Err(e) => {
                    if let Err(repair) = self.store.repair_step(step_id) {
                        self.error(id, &name, "repairing an interrupted step", repair);
                        break (TurnOutcome::Failed, step, Some("harness"));
                    }
                    // A refusal a row can answer is answered once, then asked again.
                    if repaired != Some(step) && crate::llm::thinking_refusal(&format!("{e:#}")) {
                        repaired = Some(step);
                        self.append_thinking_mark(id, &name);
                        continue;
                    }
                    // SPEC "Memory Mask": a stated capacity refusal is answered with a
                    // smaller view, not with the same request again.
                    if crate::llm::capacity_refusal(&format!("{e:#}"))
                        && self.answer_capacity_refusal(session, &llm)
                    {
                        step = step.wrapping_add(1);
                        continue;
                    }
                    let origin = if e.downcast_ref::<ProviderFailure>().is_some() {
                        "provider"
                    } else {
                        "harness"
                    };
                    self.error(id, &name, "model request", e);
                    break (TurnOutcome::Failed, step, Some(origin));
                }
            }
            // Wrapping, not saturating: the counter is only a log label.
            step = step.wrapping_add(1);
        };

        // Interrupt: fold the inbox into context while the gate is held, so nudge finds nothing to wake.
        if matches!(outcome.0, TurnOutcome::Cancelled) && session.interrupted() {
            let _ = self.deliver_inbox(id, &name, Boundary::Step);
        }
        tracing::info!(session = %name, outcome = ?outcome.0, elapsed = ?started.elapsed(), "turn end");
        outcome
    }

    /// Where the next request sends: the model in force, as `session` states it now.
    fn settings(
        &self,
        name: &str,
        session: &SessionHandle,
    ) -> anyhow::Result<(
        Arc<LlmClient>,
        Option<String>,
        u64,
        Option<u64>,
        crate::session::ModelWatch,
    )> {
        let (tuning, model) = session.model_in_force();
        let (llm, budget, window) = self.route(name, &tuning)?;
        Ok((llm, tuning.thinking_effort, budget, window, model))
    }

    /// Where this turn sends, and how many input tokens it may carry before it is worth a notice.
    ///
    /// # Invariant
    ///
    /// Cached by roster entry, so the notice a message's references get and the
    /// turn that reads them are one client.
    pub(crate) fn route(
        &self,
        name: &str,
        tuning: &crate::session::Tuning,
    ) -> anyhow::Result<(Arc<LlmClient>, u64, Option<u64>)> {
        let (llm, context) = match &tuning.model {
            // The config's `[model]` is the server's own, never a session's.
            None => anyhow::bail!("{name} states no model: set_session <session> <model>"),
            Some(model) => {
                let choice = self
                    .providers
                    .resolve(model)
                    .or_else(|e| self.providers.resolve_by_name(model).ok_or(e))
                    .map_err(|e| anyhow::anyhow!("--model {model}: {e}"))?;
                let client = self.client_for(&choice.entry, choice.api_key)?;
                let mode = tuning
                    .live_compact_mode
                    .or(choice.entry.defaults.live_compact_mode)
                    .unwrap_or(self.config.now().agent.live_compact_mode);
                let context = if mode.uses_mask() {
                    choice.entry.unmasked_context.or(choice.entry.context)
                } else {
                    choice.entry.context
                };
                (client, context)
            }
        };
        let budget = self.budget(name, context, tuning.context_limit);
        Ok((llm, budget, context))
    }

    /// The visible-token ceiling the provider promises, before any adaptation.
    pub(crate) fn unmasked_ceiling(
        &self,
        llm: &LlmClient,
        tuning: &crate::session::Tuning,
    ) -> Option<u64> {
        let context = llm.unmasked_context()?;
        let percent = tuning
            .context_limit
            .unwrap_or(self.config.now().agent.context_limit_percent);
        Some(crate::providers::tokens_for_percent(context, percent))
    }

    /// The visible-token limit used for automatic memory displacement.
    ///
    /// # Invariant
    ///
    /// SPEC "Memory Mask": a capacity refusal halves this and a success streak raises
    /// it, so the stored value is clamped to the ceiling and can only ask for less than
    /// the provider promised.
    pub(crate) fn memory_token_limit(
        &self,
        session_id: i64,
        llm: &LlmClient,
        tuning: &crate::session::Tuning,
    ) -> Option<u64> {
        let ceiling = self.unmasked_ceiling(llm, tuning)?;
        // Visible rows get the ceiling minus the answer reservation. Masking to the ceiling exceeds the request's budget.
        let reserve = u64::from(llm.output_reserve(Some(ceiling)));
        match self.store.unmasked_ctx_limit(session_id, ceiling) {
            Ok(limit) => Some(limit.min(ceiling).saturating_sub(reserve).max(1)),
            Err(e) => {
                tracing::warn!(session = session_id, error = %e, "could not read the visible limit");
                Some(ceiling.saturating_sub(reserve).max(1))
            }
        }
    }

    /// Counts one request the provider accepted; see `Store::record_unmasked_success`.
    fn count_accepted_request(&self, session: &SessionHandle, llm: &LlmClient) {
        let tuning = session.tuning();
        let Some(ceiling) = self.unmasked_ceiling(llm, &tuning) else {
            return;
        };
        match self.store.record_unmasked_success(session.id(), ceiling) {
            Ok(Some(limit)) => self.log_event(
                Some(session.id()),
                "memory_limit",
                &json!({ "cause": "success", "unmasked_ctx_limit": limit }),
            ),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(session = session.id(), error = %e, "could not raise the visible limit")
            }
        }
    }

    /// One explicit capacity refusal: ask for half, evict to it, and say whether it moved.
    ///
    /// # Invariant
    ///
    /// Only a limit that really fell lets the turn go round again; a refusal with the
    /// view already at the ordinary tail is a failure, not another halving.
    fn answer_capacity_refusal(&self, session: &SessionHandle, llm: &LlmClient) -> bool {
        let tuning = session.tuning();
        let Some(ceiling) = self.unmasked_ceiling(llm, &tuning) else {
            return false;
        };
        match self.store.record_capacity_refusal(session.id(), ceiling) {
            Ok(enforced) if enforced.lowered => {
                tracing::info!(
                    session = %session.name(),
                    limit = enforced.limit,
                    masked = enforced.auto_masked.len(),
                    "capacity refusal lowered the visible limit"
                );
                self.log_event(
                    Some(session.id()),
                    "memory_limit",
                    &json!({
                        "cause": crate::memory::REFUSAL_CAUSE,
                        "auto_masked": enforced.auto_masked,
                        "view_generation": enforced.view_generation,
                        "unmasked_ctx_limit": enforced.limit,
                    }),
                );
                true
            }
            Ok(_) => {
                tracing::warn!(
                    session = %session.name(),
                    "the visible limit is already at the ordinary tail"
                );
                false
            }
            Err(e) => {
                tracing::warn!(session = %session.name(), error = %e, "could not lower the visible limit");
                false
            }
        }
    }

    /// The notice threshold in input tokens; zero means off without exception.
    fn budget(&self, name: &str, context: Option<u64>, percent: Option<u8>) -> u64 {
        let config = self.config.now();
        // A percentage has no size without a window; warn rather than guess.
        if config.agent.compress_above_tokens != 0 && context.is_none() && percent.is_some() {
            tracing::warn!(
                session = %name,
                "no context window is known for this model; using the configured token budget"
            );
        }
        notice_budget(
            config.agent.compress_above_tokens,
            config.agent.context_limit_percent,
            context,
            percent,
        )
    }

    /// The client for one roster entry, built once and shared.
    fn client_for(
        &self,
        entry: &providers::Entry,
        api_key: String,
    ) -> anyhow::Result<Arc<LlmClient>> {
        let model = entry.model.clone();
        let generation = self.providers.generation();
        let config = self.config.now();
        let read = config.read;
        let cached = self
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&model)
            .cloned();
        if let Some((pinned, pinned_read, client)) = cached
            && pinned == generation
            && pinned_read == read
        {
            return Ok(client);
        }
        // Built outside the lock: a duplicate client is cheaper than serialising turns.
        let mut cfg = config.model.for_entry(entry, api_key);
        // Every client measures its own provider, into this home's store.
        cfg.measure = Some(self.store.clone());
        cfg.price = Some(entry.price);
        let client = Arc::new(
            LlmClient::new(&cfg)?
                .with_unmasked_context(entry.unmasked_context)
                .with_raw_sse(
                    Some(crate::llm::raw_sse_dir(&self.home)),
                    self.raw_sse.clone(),
                ),
        );
        self.clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(model, (generation, read, client.clone()));
        Ok(client)
    }

    /// Moves the session's inbox into the transcript.
    ///
    /// # Invariant
    ///
    /// `end_turn` ends the turn: a terminal inject was written, or its durable
    /// marker was consumed after a restart. No model request may follow. `owed`
    /// ends it too, at the turn's own end: a message that asks for a turn of its
    /// own is left pending for that turn, never made a step of the one ending.
    pub(crate) fn deliver_inbox(&self, id: i64, name: &str, boundary: Boundary) -> Delivered {
        let agent = &self.config.now().agent;
        let live_compact = agent.live_compact_enabled;
        let compact_mode = agent.live_compact_mode;
        match self
            .store
            .deliver_pending(id, name, live_compact, compact_mode, boundary)
        {
            // `waited_ms` is the "no answer yet" number: a message written mid-step
            // lands only here.
            Ok(delivered) => {
                if delivered.count > 0 {
                    self.announce_operator_rows(name, delivered.rows.clone());
                    tracing::info!(
                        session = %name,
                        delivered = delivered.count,
                        waited = ?std::time::Duration::from_millis(delivered.waited_ms.max(0) as u64),
                        "delivered queued messages at a step boundary"
                    );
                    self.bus.publish(Event::Log {
                        index: None,
                        level: LogLevel::Info,
                        message: format!("{name}: delivered {} queued message(s)", delivered.count),
                        session: None,
                    });
                }
                delivered
            }
            Err(e) => {
                tracing::warn!(session = %name, error = %e, "could not deliver queued messages");
                Default::default()
            }
        }
    }

    /// Asks the model to stop after a run of identical tool calls.
    ///
    /// # Invariant
    ///
    /// The notice is context-only: the running turn reads it at the next step boundary,
    /// but an idle session never wakes for advice about a turn that has already ended.
    fn notice_repeated_tool_call(&self, id: i64, name: &str, tool: &str) {
        if let Err(e) = self.store.add_pending_task(
            name,
            "inject",
            &json!({
                "session": name,
                "message": repeated_tool_call_notice(tool),
                "by": crate::store::BY_HARNESS,
                "continue": false,
                "notice": "repeated_tool_call",
            }),
        ) {
            self.error(id, name, "queueing the repeated tool call notice", e);
            return;
        }
        self.log_event(
            Some(id),
            "repeated_tool_call",
            &json!({"tool": tool, "consecutive": REPEATED_CALL_ROUNDS}),
        );
        self.bus.publish(Event::Log {
            index: None,
            level: LogLevel::Info,
            message: format!(
                "{name}: repeated the same tool call {REPEATED_CALL_ROUNDS} times; asked it to stop"
            ),
            session: None,
        });
    }

    /// Tells the session its context reached the threshold.
    ///
    /// # Invariant
    ///
    /// The loop never folds the transcript itself: only the agent knows which work
    /// and failures matter. A mentor's measurement is terminal context, written
    /// without another request: an archive never starts work merely because it grew.
    /// See the `handoff` skill and `docs/notes/server-agent.md`.
    fn maybe_notify_context(
        &self,
        session: &SessionHandle,
        id: i64,
        name: &str,
        budget: u64,
        window: Option<u64>,
    ) {
        if budget == 0 {
            return;
        }
        // The size the provider last measured for this session; never an estimate.
        let Ok((tokens, generation)) = self.store.context_measurement(id) else {
            return;
        };
        if tokens < budget {
            return;
        }
        // Once per crossing: nagging every step teaches nothing, and a context
        // that was cut back is a new crossing.
        if !session.note_context_asked(tokens, budget, window) {
            return;
        }
        // SPEC's Mentor: an archive hears its size and is asked for nothing.
        let mentor = session.mentor_of().is_some();
        let message = if mentor {
            context_measure(crate::prompts::shared(), name, tokens, budget, window)
        } else {
            context_notice(crate::prompts::shared(), name, tokens, budget, window)
        };
        if let Err(e) = self.store.add_pending_task(
            name,
            "inject",
            &json!({
                "session": name,
                "message": message,
                "by": crate::store::BY_HARNESS,
                "continue": !mentor,
                "context_notice": {"tokens": tokens, "limit": budget, "generation": generation},
            }),
        ) {
            self.error(id, name, "queueing the context notice", e);
            return;
        }
        self.log_event(
            Some(id),
            "context_notice",
            &json!({"tokens": tokens, "limit": budget}),
        );
        self.bus.publish(Event::Log {
            index: None,
            level: LogLevel::Info,
            message: if mentor {
                format!("{name}: context at {tokens} of {budget} tokens; told the archive its size")
            } else {
                format!("{name}: context at {tokens} of {budget} tokens; asked the agent to fold")
            },
            session: None,
        });
    }

    /// Asks for a checkpoint once the context has grown a whole interval since the
    /// last one.
    ///
    /// # Invariant
    ///
    /// The interval is the base backed off by every ask that went unanswered, so an
    /// agent that ignores one is asked again a wider stretch later rather than at
    /// every step. The switch, the base and the backoff are all read now: a session
    /// that states none follows the home's config as it is, not as this process
    /// started. See `docs/notes/server-live-compact.md`.
    fn maybe_request_live_compact(&self, session: &SessionHandle, id: i64, name: &str) {
        let tuning = session.tuning();
        let config = self.config.now();
        let defaults = model_defaults(&self.providers, tuning.model.as_deref());
        if !tuning
            .live_compact_enabled
            .or(defaults.live_compact_enabled)
            .unwrap_or(config.agent.live_compact_enabled)
        {
            return;
        }
        let base = tuning
            .live_compact_interval_tokens
            .or(defaults.live_compact_interval_tokens)
            .unwrap_or(config.agent.live_compact_interval_tokens);
        let Ok(measurement) = self.store.live_compact_measurement(id) else {
            return;
        };
        let Some(baseline) = measurement.baseline_tokens else {
            return;
        };
        let interval = measurement.interval.unwrap_or(base);
        if measurement.tokens.saturating_sub(baseline) < interval {
            return;
        }
        let mode = tuning
            .live_compact_mode
            .or(defaults.live_compact_mode)
            .unwrap_or(config.agent.live_compact_mode);
        let next = interval.saturating_mul(2);
        let message = match mode {
            crate::live_compact::CompactMode::Cut => live_compact_notice(),
            crate::live_compact::CompactMode::Mask => memory_mask_notice(),
        };
        match self.store.request_live_compact(
            id,
            name,
            measurement.generation,
            &message,
            next,
            mode,
        ) {
            Ok(true) => {
                self.log_event(
                    Some(id),
                    "live_compact_notice",
                    &json!({
                        "tokens": measurement.tokens,
                        "baseline": baseline,
                        "interval": interval,
                        "next_interval": next,
                        "generation": measurement.generation,
                        "mode": mode.as_str(),
                    }),
                );
            }
            Ok(false) => {}
            Err(e) => self.error(id, name, "queueing the live compact request", e),
        }
    }

    /// The prose this session sends: stamped once, and the same bytes for ever.
    ///
    /// # Invariant
    ///
    /// The head is part of the cached prefix: written once, then read from the store.
    /// What the references say is read every step, but a change is a row appended, never
    /// a head that moves. See `docs/notes/server-agent.md`.
    async fn prompt_in_force(
        &self,
        session: &SessionHandle,
        id: i64,
        model: &str,
        cwd: &std::path::Path,
        machines: &crate::meta::Machines<'_>,
    ) -> anyhow::Result<crate::store::Prompt> {
        // All three "where"s come from the session: its name, a stated placement, the
        // peer.
        let name = session.name();
        let placed = session.placed();
        let placed = placed.as_deref();
        let remote = session.remote_name();
        let remote = remote.as_deref();
        // Where it stands now, which is what the card and the plan are about.
        let here = match placed {
            Some(path) => crate::session::stated(path),
            None => crate::session::stated(cwd),
        };
        // The first row is the head: storage order is send order, and `prompt` reports a
        // head it cannot read, never `None`.
        if let Some(kept) = self.store.prompt(id)? {
            return Ok(kept);
        }
        let prompts = crate::prompts::shared();
        // The prose carries no value at all: the card below states the name,
        // the first minute and the directory.
        let instructions = prompts.system();
        let home = std::path::PathBuf::from(&here);
        let tail = Some(prompts.render(
            // One shape per fact a card states: a template has no conditional.
            match (remote, here.is_empty()) {
                (Some(_), false) => crate::prompts::TAIL_REMOTE,
                (Some(_), true) => crate::prompts::TAIL_REMOTE_UNSTATED,
                (None, _) => crate::prompts::TAIL,
            },
            &[
                ("session", name),
                ("now", &crate::clock::now()),
                ("cwd", &here),
                ("remote", remote.unwrap_or_default()),
                ("model", model),
            ],
        ));
        // This row states no section: the tool row carries it, and a request sends it there.
        let parameters = None;
        // The references' plan, stamped once; an opted-out session gets no plan row.
        let tuning = session.tuning();
        let plan_on = tuning
            .prefix_cache_plan
            .or(model_defaults(&self.providers, tuning.model.as_deref()).prefix_cache_plan)
            .unwrap_or(self.config.now().agent.prefix_cache_plan);
        let (plan, rooted, plan_explicit, plan_cached, agents_md) = if plan_on {
            match self
                .plan_of(id, name, model, &here, &home, machines, remote)
                .await
            {
                Some(parts) => (Some(parts.0), parts.1, parts.2, parts.3, parts.4),
                None => (None, Vec::new(), Vec::new(), Vec::new(), None),
            }
        } else {
            (None, Vec::new(), Vec::new(), Vec::new(), None)
        };
        let prompt = crate::store::Prompt {
            instructions,
            plan,
            agents_md,
            tail,
            parameters,
            rooted,
            plan_explicit,
            plan_cached,
            cwd: here,
            remote: remote.map(str::to_string),
            model: Some(model.to_string()),
        };
        // The store refuses a second head: reading the head in force is how a race answers
        // instead of losing a request.
        match self.store.append_prompt(id, &prompt) {
            Ok(_) => Ok(prompt),
            Err(_) => self
                .store
                .prompt(id)?
                .ok_or_else(|| anyhow::anyhow!("session {id} lost the head it was about to write")),
        }
    }

    /// The stored tool set this session sends, written once and only read after.
    ///
    /// # Invariant
    ///
    /// The head is written once and only read afterwards.
    ///
    /// # Invariant
    ///
    /// A schema is context, and context has two operations: append and cut. A
    /// schema is neither, so it is written when the session first asks and never
    /// again -- Store::write_head_once refuses a second write, so no caller can
    /// express one. Settings are not context: set_session may change the model,
    /// the peer or the mode freely and none of them re-renders these bytes.
    fn tool_set_in_force(
        &self,
        session: &SessionHandle,
        id: i64,
        model: &str,
        llm: &crate::llm::LlmClient,
    ) -> anyhow::Result<crate::store::ToolSet> {
        if let Some(kept) = self.store.tool_set(id)? {
            return Ok(kept);
        }
        // This model's aliases annotate the head being stamped; a head in force is never re-rendered.
        let aliases = self.store.model_aliases(&self.providers.model_id(model))?;
        let tool_set = crate::store::ToolSet {
            tools: llm.wire_tools(&self.tools().stamp(&aliases)),
            parameters: self.shared_arguments(),
            model: Some(model.to_string()),
            remote: session.remote_name(),
            event: "first".to_string(),
        };
        self.store.write_head_once(id, &tool_set)?;
        Ok(tool_set)
    }

    /// The section about the arguments every call shares, where it is sent.
    ///
    /// # Invariant
    ///
    /// One required template, read once per head: it belongs to the tool row rather
    /// than to the prompt, because its words are about a call's arguments.
    fn shared_arguments(&self) -> Option<String> {
        Some(crate::prompts::shared().render(crate::prompts::PARAMETERS, &[]))
    }

    /// How much a planned entry may change before it is re-sent, or nothing when
    /// no patch may be appended.
    ///
    /// # Invariant
    ///
    /// The configured tolerance for appending a patch under its required prose.
    fn plan_tolerance(&self) -> Option<f64> {
        let tolerance = self.config.now().agent.plan_change_tolerance;
        (tolerance > 0.0).then_some(tolerance)
    }

    /// How many tokens `text` is worth on the roster model named `model`.
    fn tokens_on(&self, model: &str, text: &str) -> usize {
        let ratio = self.store.token_ratio(model);
        (text.len() as f64 * ratio).round().max(1.0) as usize
    }

    /// The tier every request of this session sends.
    ///
    /// # Invariant
    ///
    /// A session that named its own tier keeps it; otherwise the server's
    /// configured tier wins, and only then does the roster's shortest tier
    /// answer. Only a tier the roster declares may be sent, so an ignored
    /// wire field is never priced.
    fn cache_tier(&self, llm: &LlmClient, stated: Option<&str>) -> Option<String> {
        self.cache_tier_for(llm.model(), stated, llm.cache_tier())
    }

    pub(crate) fn cache_tier_for(
        &self,
        model: &str,
        stated: Option<&str>,
        configured: Option<&str>,
    ) -> Option<String> {
        // Stated `none`: neither the server's tier nor the roster's shortest answers.
        if stated == Some(protocol::NONE_VALUE) {
            return None;
        }
        let entry = self.providers.place(model);
        let tiers = entry.as_ref().map(|entry| &entry.cache_ttl_tiers);
        if let Some(tier) = stated.filter(|t| tiers.is_some_and(|m| m.contains_key(*t))) {
            return Some(tier.to_string());
        }
        if let Some(tier) = configured.filter(|t| tiers.is_some_and(|m| m.contains_key(*t))) {
            return Some(tier.to_string());
        }
        let picked = tiers?.iter().min_by_key(|(_, secs)| **secs)?;
        Some(picked.0.clone())
    }

    /// How far into the tier's window the interrupt and the next heartbeat fire.
    ///
    /// # Invariant
    ///
    /// The margin is a share of the stated window, not an invented grace period:
    /// firing at the last instant would let lazy eviction win the race. A session
    /// that named its own tier times against that tier's own window.
    pub(crate) fn cache_fire_after_ms(&self, model: &str, tier: Option<&str>) -> u64 {
        let pct = 100_u64.saturating_sub(self.config.now().model.cache_margin_pct as u64);
        self.cache_window_ms(model, tier).saturating_mul(pct) / 100
    }

    /// The tier's whole window: the upper edge of the heartbeat's band.
    ///
    /// # Invariant
    ///
    /// The same roster lookup that places the fire point also places the
    /// expiry; one model, one tier, one window for both edges of the band.
    pub(crate) fn cache_window_ms(&self, model: &str, tier: Option<&str>) -> u64 {
        let entry = self.providers.place(model);
        let config = self.config.now();
        tier.and_then(|name| entry.as_ref().and_then(|e| e.cache_ttl_tiers.get(name)))
            .map(|secs| secs.saturating_mul(1_000))
            .or(cache_ttl_ms(&config))
            .or_else(|| {
                entry
                    .as_ref()
                    .and_then(|e| e.cache_ttl_secs)
                    .map(|secs| secs.saturating_mul(1_000))
            })
            .unwrap_or(0)
    }

    /// What a plan for `model` is priced at.
    ///
    /// # Invariant
    ///
    /// The roster answers for everything it states: the price and the lifetime are
    /// the model's provider's, never another model's. This machine's own lifetime
    /// applies only when its config states one, and a provider that states neither
    /// leaves it at zero, which the plan reads as "never expires". `None` is a model
    /// the roster cannot place, so cannot price; the plan stands down for it.
    pub(crate) fn rates(&self, model: &str) -> Option<crate::prefix_cache::Rates> {
        let entry = self.providers.place(model)?;
        let stated = entry.cache_ttl_secs.map(|secs| secs.saturating_mul(1_000));
        // A measured rate wins; the configured one answers until there is a row.
        let observed = self
            .store
            .cache_hit_posterior(model)
            .ok()
            .flatten()
            .map(|rate| rate.clamp(0.0, 1.0));
        let config = self.config.now();
        Some(crate::prefix_cache::Rates {
            price: entry.price,
            invalid: observed.unwrap_or(config.agent.cache_invalid_rate),
            ttl_ms: cache_ttl_ms(&config).or(stated).unwrap_or(0),
        })
    }

    /// The index this request carries: what every reference says now, cheapest first.
    ///
    /// # Invariant
    ///
    /// The order is `prefix_cache`'s, a permutation of what it was given: no entry is
    /// invented for a reference that could not be read, and the spellings returned are the
    /// ones the plan carries, so a message naming one again keys the same entry. The rules
    /// travel outside it (`meta::rules`). Everything is read in `home`. See
    /// `docs/notes/server-agent.md`.
    async fn plan_of(
        &self,
        id: i64,
        name: &str,
        model: &str,
        owner: &str,
        home: &std::path::Path,
        machines: &crate::meta::Machines<'_>,
        remote: Option<&str>,
    ) -> Option<(
        String,
        Vec<String>,
        Vec<String>,
        Vec<String>,
        Option<String>,
    )> {
        // The queue as well as the transcript: an early message left its `@file(...)`
        // mentions for this row to plan.
        let mut texts = self.store.user_texts(id).ok()?;
        texts.extend(self.store.queued_texts(name).unwrap_or_default());
        let borrowed: Vec<&str> = texts.iter().map(String::as_str).collect();
        let rules = crate::meta::rules(machines, home).await;
        let roots = crate::meta::roots(
            machines,
            home,
            &borrowed,
            self.config.now().tools.max_output_chars,
        )
        .await;
        if rules.is_none() && roots.is_empty() {
            return None;
        }
        // What a message asked for outright: the rules count, since nothing dragged them
        // in for the cache.
        let mut explicit: Vec<String> = roots.iter().map(|root| root.spelling.clone()).collect();
        if rules.is_some() {
            explicit.push(crate::meta::rules_spelling());
        }
        let wanted: Vec<crate::prefix_cache::Wanted> = roots
            .iter()
            .map(|root| crate::prefix_cache::Wanted {
                key: root.spelling.as_str(),
                text: root.content.as_str(),
                tokens: self.tokens_on(&model, &root.content),
            })
            .collect();
        // A model the roster cannot price has nothing a plan can save, so its own order stands.
        let planned = match self.rates(model) {
            Some(rates) => crate::prefix_cache::plan(
                &self.store,
                owner,
                "prompt plan",
                &wanted,
                rates,
                self.plan_tolerance(),
            ),
            None => crate::prefix_cache::unplanned(&wanted),
        };
        // Ancestors nobody named ride in so the cached prefix stays whole; the two lists
        // partition `rooted`, kept as a record.
        let rooted: Vec<String> = planned.entries.iter().map(|(key, _)| key.clone()).collect();
        let cached: Vec<String> = rooted
            .iter()
            .filter(|key| !explicit.contains(key))
            .cloned()
            .collect();
        let body = planned
            .entries
            .iter()
            .map(|(spelling, text)| {
                format!(
                    "{spelling} ({})
{text}",
                    crate::meta::machine_note(spelling, &machines.in_space(None), remote)
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        // The rules first, out of the plan's reach: nothing moves or hides them. Kept by
        // reference as a record.
        let body = match &rules {
            Some(text) => {
                let spelling = crate::meta::rules_spelling();
                let rules = format!(
                    "{spelling} ({})\n{text}",
                    crate::meta::machine_note(&spelling, &machines.session, remote)
                );
                if body.is_empty() {
                    rules
                } else {
                    format!("{rules}\n\n{body}")
                }
            }
            None => body,
        };
        let prompts = crate::prompts::shared();
        let mut plan = prompts.render("reference_index", &[("entries", &body)]);
        if !planned.revisions.is_empty() {
            let changes = planned
                .revisions
                .iter()
                .map(|(spelling, patch)| format!("{spelling}\n{patch}"))
                .collect::<Vec<_>>()
                .join("\n\n");
            plan.push_str("\n\n");
            plan.push_str(&prompts.render(crate::prompts::REVISION, &[("revisions", &changes)]));
        }
        Some((plan, rooted, explicit, cached, rules))
    }

    /// Records the whole step around the narrower request and tool measurements.
    async fn step(
        &self,
        session: &SessionHandle,
        id: i64,
        name: &str,
        turn: u64,
        cancel: &tokio_util::sync::CancellationToken,
        attempt: &Attempt<'_>,
        repeated_calls: &mut RepeatedToolCalls,
    ) -> anyhow::Result<StepResult> {
        let started_at = crate::store::now_millis();
        let started = std::time::Instant::now();
        let mut phases = StepPhases::default();
        let result = self
            .step_inner(
                session,
                id,
                name,
                turn,
                cancel,
                attempt,
                &mut phases,
                repeated_calls,
            )
            .await;
        if matches!(&result, Ok(StepResult::RanTools))
            && let Some(tool) = repeated_calls.take_notice()
        {
            self.notice_repeated_tool_call(id, name, &tool);
        }
        let outcome = match &result {
            Ok(StepResult::Finished) => "finished",
            Ok(StepResult::RanTools) => "ran_tools",
            Ok(StepResult::Resumed) => "resumed",
            Ok(StepResult::Stopped) => "stopped",
            Ok(StepResult::ModelChanged) => "model_changed",
            Err(_) => "failed",
        };
        let llm_ms = phases
            .llm_started
            .map(|started| started.elapsed().as_millis() as u64);
        self.log_event(
            Some(id),
            "step_timing",
            &json!({
                "step": attempt.number,
                "turn": turn,
                "started_at": started_at,
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "prompt_ms": phases.prompt_ms,
                "source_ms": phases.source_ms,
                "llm_ms": llm_ms,
                "outcome": outcome,
            }),
        );
        result
    }

    /// One model request. Runs each tool call the moment it arrives.
    async fn step_inner(
        &self,
        session: &SessionHandle,
        id: i64,
        name: &str,
        turn: u64,
        cancel: &tokio_util::sync::CancellationToken,
        attempt: &Attempt<'_>,
        phases: &mut StepPhases,
        repeated_calls: &mut RepeatedToolCalls,
    ) -> anyhow::Result<StepResult> {
        let Attempt {
            number: step,
            llm,
            effort,
            cwd,
            tier,
            moderation,
            model,
        } = *attempt;
        let tuning = session.tuning();
        let current = self.config.now();
        let compact_mode = tuning
            .live_compact_mode
            .or(model_defaults(&self.providers, tuning.model.as_deref()).live_compact_mode)
            .unwrap_or(current.agent.live_compact_mode);
        if compact_mode.uses_mask() && !llm.supports_memory_mask() {
            anyhow::bail!(
                "memory mask mode requires endpoint api {:?}; use cut mode with this provider",
                crate::llm::MEMORY_MASK_API
            );
        }
        if compact_mode.uses_mask() {
            let token_limit = self.memory_token_limit(id, llm, &tuning);
            let enforced = self.store.enforce_limit(id, token_limit, "request")?;
            if !enforced.auto_masked.is_empty() {
                self.log_event(
                    Some(id),
                    "memory_limit",
                    &json!({
                        "cause": "request",
                        "auto_masked": enforced.auto_masked,
                        "view_generation": enforced.view_generation,
                    }),
                );
            }
        }
        let generation = self.store.context_generation(id)?;
        // Announce a re-stamped head so a loaded window can fetch its lower indexes.
        let head_missing = self.store.prompt(id)?.is_none() || self.store.tool_set(id)?.is_none();
        let phase_started = std::time::Instant::now();
        // Read beside the stored prompt; a request assembles no part of its head.
        let tools = self.tool_set_in_force(session, id, llm.model(), llm)?;
        let space = session.space();
        let machines = crate::meta::Machines::of(&space, &self.sessions, session.name());
        let prompt = self
            .prompt_in_force(session, id, llm.model(), cwd, &machines)
            .await?;
        phases.prompt_ms = phase_started.elapsed().as_millis() as u64;
        if head_missing {
            self.bus.publish(Event::Transcript {
                session: name.to_string(),
                index: crate::store::HEAD_SLOTS,
                first: Some(1),
            });
        }
        // A request cannot answer the model's own half step; fill the boundary first.
        self.fill_resume_mark(id, &name);
        let phase_started = std::time::Instant::now();
        let source = self.store.request_source(id, compact_mode)?;
        phases.source_ms = phase_started.elapsed().as_millis() as u64;
        // Where this step's rows began: the model-change truncate's bound.
        let window = source.upto_index;
        // One number for "how long the model took": the whole stream, retries included.
        let requested = std::time::Instant::now();
        // ttft and tps are the stream's own: a clock read here would count a tool as
        // generation.
        phases.llm_started = Some(requested);
        // One tier for the whole turn, settled before its first request.
        let tier = self.cache_tier(llm, tier);
        let mut rx = llm.stream(
            &prompt.instructions,
            prompt.plan.as_deref(),
            tools.parameters.as_deref(),
            prompt.tail.as_deref(),
            &source,
            &tools.tools,
            effort,
            tier.as_deref(),
            // The answer's room: what the visible limit left. Cut mode has no visible ceiling to subtract from.
            if compact_mode.uses_mask() {
                llm.output_reserve(self.unmasked_ceiling(llm, &tuning))
            } else {
                llm.output_reserve(None)
            },
            cancel.clone(),
            model.clone(),
        );

        // Which call each streamed item is, so its chunks are addressed by call id.
        let mut calls: std::collections::HashMap<String, String> = Default::default();
        // The parts already handed out as blocks: a refusal mid-item must not take the
        // next answer's text.
        let mut began: std::collections::HashSet<(String, ResponsePart)> = Default::default();
        // Chunks that no completion event will store. See `docs/notes/server-agent.md`.
        // Two buffers: one per field.
        let mut streamed: std::collections::HashMap<String, (ResponsePart, String, String)> =
            Default::default();
        // When each draft was last written, so a fast stream is not one write per chunk.
        let mut drafted: std::collections::HashMap<String, std::time::Instant> = Default::default();
        // The row each item's stream was given. See `ResponseEvent::index`.
        let mut reserved: std::collections::HashMap<String, i64> = Default::default();
        let mut ran_tools = false;
        // Whether this step said anything to the reader, not only to itself.
        let mut produced_text = false;
        // An uncontinued call ends the turn, but only after every call has run.
        let mut ends_turn = false;
        let mut failure: Option<String> = None;
        let mut saw_completion = false;
        let mut incomplete = false;
        // A provider-side tool ran inside this step: its usage sums the passes.
        let mut provider_tool = false;
        let mut citation_serial = 0usize;

        while let Some(event) = rx.recv().await {
            match event {
                // A call's chunks name the id its result carries, so the block it
                // streams into is the one the structured event fills.
                LlmEvent::PartStart {
                    part: ResponsePart::ToolCall,
                    item_id,
                    call_id,
                } => {
                    if let Some(call_id) = call_id {
                        calls.insert(item_id, call_id);
                    }
                }
                LlmEvent::PartStart { .. } => {}
                LlmEvent::Delta {
                    part,
                    item_id,
                    text,
                    field,
                } => {
                    let call_id = calls.get(&item_id).cloned();
                    began.insert((item_id.clone(), part));
                    let whole = streamed
                        .entry(item_id.clone())
                        .or_insert_with(|| (part, String::new(), String::new()));
                    match field {
                        Some(crate::llm::Field::SummaryText) => whole.2.push_str(&text),
                        Some(_) => whole.1.push_str(&text),
                        None => {}
                    }
                    // What a killed process leaves is this draft; its first write
                    // reserves the row these chunks are drawn as.
                    let due = drafted
                        .get(&item_id)
                        .is_none_or(|at| at.elapsed() >= DRAFT_FLUSH);
                    let mut index = reserved.get(&item_id).copied().unwrap_or(0);
                    if text_worth_keeping(part) && (due || index == 0) {
                        drafted.insert(item_id.clone(), std::time::Instant::now());
                        if let Ok(at) = self.store.save_draft(
                            id,
                            &item_id,
                            u64::from(step),
                            turn,
                            part_name(part),
                            &whole.1,
                            &whole.2,
                        ) {
                            index = at;
                            reserved.insert(item_id.clone(), at);
                        }
                    }
                    // The text and the chunk that carries it are one step: a
                    // snapshot read afterwards sees both, never one of them.
                    self.bus.step(|_| {
                        session.open_push(&item_id, turn, part, call_id.clone(), index, &text);
                        (
                            (),
                            Some(Event::Response(ResponseEvent {
                                session: name.to_string(),
                                turn,
                                step: u64::from(step),
                                part,
                                text: text.clone(),
                                done: false,
                                item_id: item_id.clone(),
                                index: index,
                                call_id,
                            })),
                        )
                    });
                }
                LlmEvent::PartDone { part, item_id } => {
                    let call_id = calls.get(&item_id).cloned();
                    began.insert((item_id.clone(), part));
                    self.bus.publish(Event::Response(ResponseEvent {
                        session: name.to_string(),
                        turn,
                        step: u64::from(step),
                        part,
                        text: String::new(),
                        done: true,
                        item_id: item_id.clone(),
                        index: reserved.get(&item_id).copied().unwrap_or(0),
                        call_id,
                    }));
                }
                LlmEvent::Reasoning {
                    item_id,
                    item,
                    summary,
                } => {
                    // The item, not a summary of it; see `docs/notes/server-agent.md`.
                    let payload = json!({"item": item, "summary": summary, "item_id": item_id,
                                         "turn": turn, "step": step});
                    streamed.remove(&item_id);
                    // Keep the reservation until the step ends: the following
                    // `PartDone` must name the same row as the streamed deltas.
                    let at = reserved.get(&item_id).copied();
                    self.settle_item(session, &item_id, turn, u64::from(step));
                    self.announce_row(name, self.write_row_at(id, at, Kind::Reasoning, &payload));
                }
                // The provider executed this one; keeping the item verbatim is
                // what lets the next request carry the same transcript.
                LlmEvent::BuiltinCall {
                    item_id,
                    item,
                    replayable,
                } => {
                    provider_tool = true;
                    streamed.remove(&item_id);
                    self.settle_item(session, &item_id, turn, u64::from(step));
                    self.announce_row(
                        name,
                        self.store.append_message(
                            id,
                            Kind::BuiltinCall,
                            &json!({"item": item, "replayable": replayable,
                                    "turn": turn, "step": step}),
                        ),
                    );
                }
                LlmEvent::Citation { title, url, .. } => {
                    // One line per source: a search without its sources is unverifiable.
                    let text = format!("cited {title:?} — {url}");
                    citation_serial += 1;
                    self.bus.publish(Event::Response(ResponseEvent {
                        session: name.to_string(),
                        turn,
                        step: u64::from(step),
                        part: ResponsePart::Activity,
                        text: text.clone(),
                        done: true,
                        item_id: format!("citation:{turn}:{step}:{citation_serial}"),
                        index: 0,
                        call_id: None,
                    }));
                    // Operator-only: the model keeps its text, not the annotation.
                    self.announce_row(
                        name,
                        self.store
                            .append_message(id, Kind::Notice, &json!({"text": text})),
                    );
                }
                LlmEvent::Output { item_id, text } => {
                    streamed.remove(&item_id);
                    // The terminal frame keeps this row key even after the row
                    // announcement has advanced the client's interval.
                    let at = reserved.get(&item_id).copied();
                    self.settle_item(session, &item_id, turn, u64::from(step));
                    if !text.trim().is_empty() {
                        produced_text = true;
                        self.announce_row(
                            name,
                            self.write_row_at(
                                id,
                                at,
                                Kind::Text,
                                &json!({"role":"assistant","text":text,
                                        "turn": turn, "step": step}),
                            ),
                        );
                    }
                }
                // Run it here, not after the stream: the call in flight is then
                // always the last row.
                LlmEvent::ToolCall {
                    item_id,
                    call_id,
                    name: tool,
                    arguments,
                } => {
                    repeated_calls.observe(&tool, &arguments);
                    // Its own text is the arguments, which this event stores.
                    streamed.remove(&item_id);
                    self.settle_item(session, &item_id, turn, u64::from(step));
                    // One start for the row, the event and the timing.
                    let started_at = crate::store::now_millis();
                    // Write the row first: windows file by its index, so the event cannot name a missing row. See `ToolCallEvent::index`.
                    let call_row = self.store.append_message(
                        id,
                        Kind::ToolCall,
                        &json!({"call_id": call_id, "name": tool, "arguments": arguments,
                                "turn": turn, "step": step, "started_at": started_at}),
                    );
                    let call_index = call_row.as_ref().ok().copied();
                    self.bus.publish(Event::ToolCall(protocol::ToolCallEvent {
                        session: name.to_string(),
                        call_id: call_id.clone(),
                        index: call_index.unwrap_or(0),
                        head: call_head(
                            &tool,
                            &arguments,
                            self.tools().get(&tool).map(|one| one.spec()).as_ref(),
                        ),
                        started_at,
                    }));
                    self.announce_row(name, call_row);
                    if let Some(index) = call_index {
                        self.attach_call_reasoning(session, id, index, &tool, &arguments, llm);
                    }
                    let _ = self
                        .store
                        .start_tool_call(id, &call_id, &tool, &arguments, started_at);
                    match self
                        .run_one_call(
                            session,
                            id,
                            name,
                            turn,
                            step,
                            cancel,
                            llm,
                            tier.as_deref(),
                            call_id,
                            tool,
                            arguments,
                            started_at,
                        )
                        .await
                    {
                        CallEnd::Stopped => return Ok(StepResult::Stopped),
                        CallEnd::EndsTurn => ends_turn = true,
                        CallEnd::Ran => {}
                    }
                    ran_tools = true;
                }
                LlmEvent::Attempt { probe } => {
                    let mut payload = probe.to_json();
                    payload["step"] = json!(step);
                    payload["turn"] = json!(turn);
                    self.log_event(Some(id), "llm_attempt", &payload);
                }
                LlmEvent::Completed {
                    usage,
                    window: stream,
                    sent_bytes,
                    incomplete: response_incomplete,
                } => {
                    saw_completion = true;
                    incomplete = response_incomplete;
                    // The plan it carried is warm again -- and only that one. The
                    // owner is the directory the prompt row states.
                    crate::prefix_cache::confirm(
                        &self.store,
                        &prompt.cwd,
                        "prompt plan",
                        &prompt.rooted,
                    );
                    // Outside the guard: a provider with no counts still took the time.
                    let ttft_ms = stream.first_delta_ms;
                    let tps = stream.tps(usage.as_ref().and_then(|u| u.output_tokens));
                    let stream_ms = stream
                        .first_delta_ms
                        .map(|first| stream.end_ms.saturating_sub(first));
                    if let Some(u) = &usage {
                        let cached = u.cached_tokens();
                        // Read before this answer is stored: the last input is
                        // the largest prefix this one could hit.
                        let expected = self.store.measured_tape_tokens(id).ok();
                        let gap_ms =
                            self.store.last_usage_at(id).ok().flatten().map(|at| {
                                crate::store::now_millis().saturating_sub(at).max(0) as u64
                            });
                        // The share the title draws: what of *this* request was served
                        // from cache. `expected` is the prefix it could have hit.
                        let hit_ratio = match (cached, u.input_tokens) {
                            (Some(hit), Some(size)) if size > 0 => Some(hit as f64 / size as f64),
                            _ => None,
                        };
                        let cache_write = u
                            .input_tokens_details
                            .as_ref()
                            .and_then(|d| d.cache_write_tokens);
                        tracing::info!(
                            session = %name,
                            input = u.input_tokens.unwrap_or(0),
                            cached = cached.unwrap_or(0),
                            output = u.output_tokens.unwrap_or(0),
                            total = u.total_tokens.unwrap_or(0),
                            "provider usage"
                        );
                        // The row outlives the log line: "did the replay hold the
                        // cache?" is asked after the turn, per step.
                        self.log_event(
                            Some(id),
                            "usage",
                            &json!({
                                "model": llm.model(),
                                "step": step,
                                "latency_ms": requested.elapsed().as_millis() as u64,
                                "stream_ms": stream_ms,
                                "input": u.input_tokens,
                                "unmasked_input": u.gongga_unmasked_input_tokens,
                                "cached": cached,
                                "uncached": u.uncached_tokens(),
                                "expected": expected,
                                "hit_ratio": hit_ratio,
                                "gap_ms": gap_ms,
                                "cache_tier": tier.as_deref(),
                                "cache_write": cache_write,
                                "output": u.output_tokens,
                                "total": u.total_tokens,
                                "ttft_ms": ttft_ms,
                                "tps": tps,
                            }),
                        );
                    }
                    // The provider's own counts, never computed: a request that
                    // reported none keeps the last one it did.
                    if compact_mode.uses_mask()
                        && let Some(measurement) = usage.as_ref()
                    {
                        if measurement.gongga_unmasked_input_tokens.is_none() {
                            anyhow::bail!(
                                "memory-mask provider omitted gongga_unmasked_input_tokens"
                            );
                        }
                        let blocks = source
                            .memory
                            .as_ref()
                            .map(|view| view.blocks.clone())
                            .unwrap_or_default();
                        self.store.note_memory_tokens(
                            id,
                            &blocks,
                            &measurement.gongga_memory_tokens,
                            measurement.gongga_unmasked_input_tokens.unwrap_or(0),
                        )?;
                    }
                    // Tape and visible lengths are separate. SPEC states both and takes cache ratios from the tape, not the masked view.
                    let tape = usage.as_ref().and_then(|u| u.input_tokens);
                    let reported = match compact_mode.uses_mask() {
                        true => usage.as_ref().and_then(|u| u.gongga_unmasked_input_tokens),
                        false => tape,
                    };
                    let kept = self.store.context_tokens(id).ok().unwrap_or(0);
                    let kept_tape = self.store.measured_tape_tokens(id).ok().unwrap_or(kept);
                    // An unheld measurement is billed, never stored. Bounds use the whole tape. See `docs/notes/server-llm.md`.
                    let suspect = tape.is_some_and(|tokens| {
                        provider_tool || (sent_bytes > 0 && tokens.saturating_mul(2) > sent_bytes)
                    });
                    if suspect {
                        self.log_event(
                            Some(id),
                            "usage_suspect",
                            &json!({
                                "reported": reported,
                                "tape": tape,
                                "sent_bytes": sent_bytes,
                                "provider_tool": provider_tool,
                                "kept": kept,
                            }),
                        );
                    }
                    let context = match (suspect, reported) {
                        (false, Some(tokens)) => tokens,
                        _ => kept,
                    };
                    // A share of one request's context says nothing about the next
                    // one's, so an unreported count is not carried over.
                    let cached = usage.as_ref().and_then(|u| u.cached_tokens());
                    let measured = protocol::Usage {
                        context_tokens: context,
                        tape_tokens: if suspect { Some(kept_tape) } else { tape },
                        cached_tokens: cached,
                        tps,
                        ttft_ms,
                    };
                    let _ = self
                        .store
                        .set_usage_for_generation(id, generation, measured);
                    // SPEC: live-compact growth counts the tape, which a mask never shrinks.
                    if !suspect && let Some(tape) = tape {
                        if let Err(e) = self.store.set_live_compact_baseline(id, generation, tape) {
                            tracing::warn!(session = %name, error = %e, "could not set live compact baseline");
                        }
                    }
                    // SPEC: the row updates at every step's end. Off the turn's
                    // path, because reading an allowance is a network call.
                    crate::quota::publish(
                        self.bus.clone(),
                        self.store.clone(),
                        attempt.llm.provider().map(str::to_string),
                        self.config.now().quota_interval,
                        self.shutdown.clone(),
                    );
                    // A delta, not a whole list: republishing that every step
                    // would cost every view its scroll.
                    self.bus.publish(Event::Usage(protocol::UsageEvent {
                        session: name.to_string(),
                        usage: measured,
                    }));
                }
                // Fatal by the time it reaches here: `llm::stream` retries
                // what another attempt could fix and reports the rest.
                LlmEvent::Failed { message, .. } => {
                    failure = Some(message);
                    break;
                }
                // A retry is the only news a stalled request gives; tell the operator, not the model.
                LlmEvent::Retrying {
                    attempt,
                    max,
                    delay,
                    reason,
                    settled,
                } => {
                    // Absorb a misfire; the fourth in one turn is a provider that keeps refusing.
                    if crate::llm::moderation_refusal(&reason) {
                        let seen = moderation.fetch_add(1, Ordering::Relaxed) + 1;
                        if seen > MODERATION_PER_TURN {
                            return Err(anyhow::Error::new(ProviderFailure(format!(
                                "the provider's content inspection refused {seen} of this turn's \
                                 requests; the turn stopped so the monitor sees a provider that \
                                 keeps refusing"
                            ))));
                        }
                    }
                    self.bus.publish(Event::Log {
                        index: None,
                        level: LogLevel::Warn,
                        message: retry_warning(attempt, max, delay, &reason),
                        session: Some(name.to_string()),
                    });
                    // Close what the attempt left open, drop its unfinished drafts, fill the boundary.
                    // See `docs/notes/server-agent.md`.
                    self.close_streamed_parts(&name, turn, step, &began, &calls, &reserved);
                    for item_id in streamed.keys() {
                        if let Err(e) = self.store.drop_draft(id, item_id, turn, u64::from(step)) {
                            tracing::warn!(
                                session = %name,
                                step,
                                error = %e,
                                "a streamed fragment outlived its attempt"
                            );
                        }
                    }
                    streamed.clear();
                    drafted.clear();
                    calls.clear();
                    reserved.clear();
                    began.clear();
                    self.fill_resume_mark(id, &name);
                    let _ = settled.send(());
                }
                // A spent allowance parks the request on the account's own clock.
                LlmEvent::Waiting { after, reason } => {
                    self.bus.publish(Event::Log {
                        index: None,
                        level: LogLevel::Warn,
                        message: wait_notice(&reason, after),
                        session: Some(name.to_string()),
                    });
                }
                // SPEC: nothing a cancel interrupts is lost. The chunks were
                // already handed to the reader, so the store gets them too.
                LlmEvent::Cancelled => {
                    self.keep_streamed(
                        session,
                        id,
                        &name,
                        turn,
                        step,
                        &mut streamed,
                        &calls,
                        &mut reserved,
                    );
                    return Ok(StepResult::Stopped);
                }
                // A request the session is about to send again: none of it is kept.
                LlmEvent::ModelChanged => {
                    for (item_id, part) in began {
                        let call_id = calls.get(&item_id).cloned();
                        self.bus.publish(Event::Response(ResponseEvent {
                            session: name.to_string(),
                            turn,
                            step: u64::from(step),
                            part,
                            text: String::new(),
                            done: true,
                            item_id: item_id.clone(),
                            index: reserved.get(&item_id).copied().unwrap_or(0),
                            call_id,
                        }));
                    }
                    // A draft is a row no completion event ever settled, so it is not
                    // what `truncate_after` reaches.
                    for item_id in streamed.keys() {
                        if let Err(e) = self.store.drop_draft(id, item_id, turn, u64::from(step)) {
                            tracing::warn!(session = %name, step, error = %e, "a draft outlived its model");
                        }
                    }
                    let discarded = match self.store.truncate_after(id, window) {
                        Ok(count) => count,
                        Err(e) => {
                            tracing::warn!(session = %name, step, error = %e, "a superseded attempt's rows stayed");
                            0
                        }
                    };
                    let now = session
                        .tuning()
                        .model
                        .unwrap_or_else(|| "the server's own".to_string());
                    tracing::info!(
                        session = %name,
                        step,
                        left = %llm.model(),
                        now = %now,
                        discarded,
                        "the model changed while the request retried; it is sent again now"
                    );
                    self.bus.publish(Event::Log {
                        index: None,
                        level: LogLevel::Info,
                        message: model_changed_notice(&name, &llm.model(), &now, discarded),
                        session: Some(name.to_string()),
                    });
                    return Ok(StepResult::ModelChanged);
                }
            }
        }

        // Nothing follows a failure: `llm.stream` retried what another attempt could fix.
        if let Some(message) = failure {
            self.close_streamed_parts(&name, turn, step, &began, &calls, &reserved);
            // What the attempts completed stays; what streamed and never finished is dropped.
            // See `docs/notes/server-agent.md`.
            for item_id in streamed.keys() {
                if let Err(e) = self.store.drop_draft(id, item_id, turn, u64::from(step)) {
                    tracing::warn!(
                        session = %name,
                        step,
                        error = %e,
                        "a streamed fragment outlived its attempt"
                    );
                }
            }
            self.bus.publish(Event::Log {
                index: None,
                level: LogLevel::Warn,
                message: failed_warning(&name, &message),
                session: None,
            });
            return Err(anyhow::Error::new(ProviderFailure(message)));
        }
        if !saw_completion {
            // The provider opened a stream and never closed it: the request, not the
            // harness, ended this step.
            return Err(anyhow::Error::new(ProviderFailure(
                "model stream ended without completing".to_string(),
            )));
        }
        if cancel.is_cancelled() {
            self.keep_streamed(
                session,
                id,
                &name,
                turn,
                step,
                &mut streamed,
                &calls,
                &mut reserved,
            );
            return Ok(StepResult::Stopped);
        }
        if !ran_tools {
            // A partial answer is a half-step: the output budget ended
            // before the model finished or called a tool.
            if !produced_text || incomplete {
                return Ok(StepResult::Resumed);
            }
            return Ok(StepResult::Finished);
        }
        if ends_turn {
            // `live_compact(continue = false)`: context written, no request after it.
            return Ok(StepResult::Finished);
        }
        tracing::debug!(session = %name, step, "step ran its calls as they arrived");
        Ok(StepResult::RanTools)
    }

    /// Turns `@multimodal(...)` references in a tool's output into attachments, and
    /// says why one became none.
    ///
    /// # Invariant
    ///
    /// A reference that names no readable media stays text -- a command printing one
    /// never fails the turn -- and is said back to the model, because a path written
    /// wrong is the one failure its author can fix. It is read where the call ran,
    /// unless `remote://` names another machine, and a prefixed spelling is checked
    /// by the same `space::stated` a tool's path is.
    async fn attach_references(
        &self,
        ctx: &ToolContext,
        printed: &crate::tools::Printed,
        output: &str,
    ) -> (Vec<crate::multimodal::MediaRef>, Vec<String>) {
        let mut out = Vec::new();
        let mut notes = Vec::new();
        // Read where printed, unless `remote://` names another. docs/notes/server-meta.md
        let printed_space = printed_space(ctx, printed);
        let named: Vec<crate::meta::Mention> = crate::meta::mentions(output)
            .into_iter()
            .filter(|m| m.kind == protocol::Reference::Multimodal)
            .collect();
        for mention in named {
            let given = mention.value.as_str();
            if !crate::meta::names_a_path(given) {
                continue;
            }
            let spelled = crate::meta::spelled(mention.remote.as_deref(), given);
            // Canonical spelling (with `fps` when stated), so the note answers what
            // the model printed rather than a fragment of it.
            let shown = crate::meta::spelling(&mention);
            let stated = match crate::space::stated(&spelled) {
                Ok(stated) => stated,
                Err(why) => {
                    notes.push(format!("{shown} was not attached: {why}"));
                    continue;
                }
            };
            let (space, dir) = match &stated {
                crate::space::Stated::Unstated(_) => (printed_space.clone(), printed.dir.clone()),
                crate::space::Stated::Here(_) => (crate::space::Space::local(), ctx.session_dir()),
                crate::space::Stated::There(name, _) => match ctx.sessions.space_for(Some(name)) {
                    Ok(space) => (space, ctx.session_dir()),
                    Err(why) => {
                        notes.push(format!("{shown} was not attached: {why}"));
                        continue;
                    }
                },
            };
            let path = space.spell(&dir, stated.tail());
            let bytes = match space.read_bytes(&path).await {
                Some(bytes) => bytes,
                None => {
                    let machine = match space.name() {
                        Some(name) => format!("remote {name}"),
                        None => "this machine".to_string(),
                    };
                    notes.push(format!(
                        "{shown} was not attached: nothing readable at {path} on {machine}"
                    ));
                    continue;
                }
            };
            let Some(media_type) = crate::multimodal::media_type(&bytes) else {
                notes.push(format!(
                    "{shown} was not attached: the bytes at {path} are not a supported \
                     image, video or audio file"
                ));
                continue;
            };
            let Some(mut media) = crate::multimodal::MediaRef::new(path, media_type) else {
                continue;
            };
            if mention.fps.is_some() && media.modality != crate::multimodal::Modality::Video {
                notes.push(format!(
                    "{shown} was not attached: fps applies only to video"
                ));
                continue;
            }
            media.fps = mention.fps;
            if !ctx.capabilities.accepts(media.modality) {
                self.bus.publish(Event::Log {
                    index: None,
                    level: LogLevel::Warn,
                    message: format!(
                        "{}: {shown} was referenced but not attached -- {}",
                        ctx.session, ctx.capabilities.refusal
                    ),
                    session: None,
                });
                notes.push(format!(
                    "{shown} was not attached: {}",
                    ctx.capabilities.refusal
                ));
                continue;
            }
            // Stored too: nothing is uploaded here, the provider's file is resolved per
            // request.
            media.copy = crate::multimodal::pictures::remember(
                &self.store,
                &media.path,
                &media.media_type,
                &bytes,
            )
            .ok();
            out.push(media);
        }
        (out, notes)
    }

    /// The thought that produced a call is glued to it, so both mask together.
    ///
    /// # Invariant
    ///
    /// The handle is the act, not the words: the same tool with the same arguments
    /// is the same call, and repeating it is what brings the attached reasoning
    /// back. A block is born from the act itself, never from the agent remembering
    /// to say so: see `SPEC.md` "Memory Mask" and the model it is drawn from, where
    /// a mask is declared on the newest tokens.
    fn attach_call_reasoning(
        &self,
        session: &SessionHandle,
        id: i64,
        call_index: i64,
        tool: &str,
        arguments: &str,
        llm: &LlmClient,
    ) {
        let tuning = session.tuning();
        let mode = tuning
            .live_compact_mode
            .unwrap_or(self.config.now().agent.live_compact_mode);
        if !mode.uses_mask() {
            return;
        }
        let limit = self.memory_token_limit(id, llm, &tuning);
        let key = crate::prefix_cache::digest(&format!("{tool}\u{0}{arguments}"));
        if let Err(e) = self.store.register_call_memory(id, call_index, key, limit) {
            tracing::warn!(session = id, error = %e, "could not attach the reasoning to its call");
        }
    }

    /// Runs the one call the model just asked for, and says what the step does next.
    async fn run_one_call(
        &self,
        session: &SessionHandle,
        id: i64,
        name: &str,
        turn: u64,
        step: u32,
        cancel: &tokio_util::sync::CancellationToken,
        llm: &LlmClient,
        tier: Option<&str>,
        call_id: String,
        tool: String,
        arguments_given: String,
        started_at: i64,
    ) -> CallEnd {
        let started = std::time::Instant::now();
        if cancel.is_cancelled() {
            // Its row exists and a provider wants it answered; a row the body would
            // otherwise invent is written once instead.
            self.answer_interrupted(id, name, &call_id, &tool, turn, step);
            return CallEnd::Stopped;
        }
        self.publish_status(id, name, SessionStatus::Wait);
        let schema = self.tools().get(&tool).map(|t| t.spec().schema());
        let arguments: serde_json::Value =
            crate::wire::call_codec().parse(&arguments_given, schema.as_ref());
        // Read this model's argument aliases; the stored call keeps its own words.
        // See `docs/notes/model-aliases.md`.
        let mut arguments = arguments;
        let mut alias_refusal = None;
        if self.tools().get(&tool).is_some() {
            match self
                .store
                .model_aliases(&self.providers.model_id(llm.model()))
            {
                Ok(aliases) => {
                    if let Err(why) = crate::tools::alias::apply(&aliases, &tool, &mut arguments) {
                        alias_refusal = Some(why);
                    }
                }
                Err(e) => {
                    alias_refusal = Some(format!(
                        "`{tool}` did not run: the model's argument aliases could not be read: {e}"
                    ));
                }
            }
        }

        // Forward streamed tool output onto the bus, tagging each chunk with
        // the tool name the context does not know.
        let (tx, mut rx) = mpsc::channel::<ToolAnswerEvent>(256);
        let bus = self.bus.clone();
        let tool_label = tool.clone();
        // Whether the window heard anything from the tool itself.
        let sent = Arc::new(AtomicUsize::new(0));
        let forwarded = Arc::clone(&sent);
        let forwarder = tokio::spawn(async move {
            while let Some(mut e) = rx.recv().await {
                e.tool = tool_label.clone();
                forwarded.fetch_add(1, Ordering::Relaxed);
                bus.publish(Event::ToolAnswer(e));
            }
        });

        let machine = session.owner();
        let wait_limit_ms = self.cache_window_ms(llm.model(), tier);
        let ctx = ToolContext {
            session: name.to_string(),
            call_id: call_id.clone(),
            tool: tool.clone(),
            channels: self.channels.clone(),
            home: self.home.clone(),
            sessions: self.sessions.clone(),
            python_timeout: self.config.now().python.timeout,
            key: self.config.now().key.clone(),
            output_dir: self.output_dir.clone(),
            workspace: session.workspace(),
            space: session.space(),
            machine,
            remote: session.remote_name(),
            events: Some(tx),
            output_cap: 0,
            cancel: cancel.clone(),
            store: self.store.clone(),
            cwd: session.cwd(),
            env: session.env(),
            capabilities: llm.capabilities(crate::prompts::shared()),
            wait_limit: (wait_limit_ms > 0)
                .then(|| std::time::Duration::from_millis(wait_limit_ms)),
            inbox: session.inbox_signal(),
            stop: session.stop_signal(),
            closing: session.closing_signal(),
            // The threshold the config states now, not the one this process started with.
            disk_low: self.config.now().disk_low,
            mode: session.mode(),
            explore: session.explore(),
        };
        let run_started = std::time::Instant::now();
        tracing::info!(session = %name, tool = %tool, "tool start");
        let printed = self.tools().printed_of(&tool, &arguments, &ctx);
        // Held for the whole run: the table a call started in is the one it finishes in.
        let table = self.tools();
        let outcome = if let Some(why) = alias_refusal {
            crate::tools::ToolOutcome::err(why)
        } else if table.get(&tool).is_none() && llm.handed_back(&tool) {
            // The provider owns this unrun tool. Refuse; never assemble a successful result. See `docs/notes/server-tools.md`.
            crate::tools::ToolOutcome::err(format!(
                "provider builtin `{tool}` was handed back to this server, not run: the provider declared it and did not execute it"
            ))
        } else {
            table.call(&tool, arguments, &ctx).await
        };
        let run_ms = run_started.elapsed().as_millis() as u64;
        let attach_started = std::time::Instant::now();
        let said = crate::tools::answer_text(&outcome.output);
        let (scanned, notes) = self.attach_references(&ctx, &printed, &said).await;
        let attach_ms = attach_started.elapsed().as_millis() as u64;
        // The call layer capped this answer: nothing is done to it again, since a second
        // cap is a second answer.
        let capped = outcome.output.clone();
        // A reference that became no attachment is said in the same answer: a path
        // written wrong is not a silence.
        let wire_output = match notes.is_empty() {
            true => outcome.wire_output.clone(),
            false => {
                let base = outcome.wire_output.clone().unwrap_or_else(|| said.clone());
                Some(format!(
                    "{base}\n{}",
                    crate::prompts::harness_wrap(notes.join("\n"))
                ))
            }
        };
        // A final projected or capped answer replaces any streamed chunks.
        let mut tail =
            if sent.load(Ordering::Relaxed) == 0 || wire_output.is_some() || outcome.capped {
                wire_output.as_deref().unwrap_or(&said).to_string()
            } else {
                String::new()
            };
        // What the tool said: the duration rides the head, not the text. `server-agent.md`.
        let mut output = capped;
        drop(ctx);
        // A shell on an endpoint starts in a directory only that endpoint knows.
        session.adopt_reported_cwd();
        let _ = forwarder.await;
        let mut status = if outcome.ok { "ok" } else { "error" };
        // A printed `@multimodal(...)` becomes a saved attachment, uploaded only
        // when the selected provider face uses a file id.
        let attachments: Vec<_> = scanned
            .iter()
            .map(crate::multimodal::MediaRef::to_json)
            .collect();
        let mut content = json!({"call_id": call_id, "output": output, "attachments": attachments,
                    "turn": turn, "step": step, "ok": outcome.ok, "elapsed_ms": run_ms});
        // The marks the answer's own text draws, stored with it so a replay reads them back.
        if !outcome.links.is_empty() {
            content["links"] = serde_json::to_value(&outcome.links).unwrap_or_default();
        }
        if let Some(projected) = &wire_output {
            content[crate::store::WIRE_OUTPUT] = Value::String(projected.clone());
        }
        // A command may end the turn or store its own result row; a stored row is
        // read back, never appended twice.
        let ends_turn = outcome.end_turn;
        // A refused answer is not shown: the call it would open is gone.
        let mut result_index = outcome.result_index;
        match outcome.result_index {
            Some(index) => match self.store.stored_tool_result(id, index) {
                Ok((stored, stored_ok)) => {
                    output = serde_json::Value::String(stored.clone());
                    status = if stored_ok { "ok" } else { "error" };
                    tail = stored;
                }
                Err(e) => {
                    tracing::warn!(session = %name, index, error = %e, "a command's stored result row could not be read");
                }
            },
            None => {
                let appended = self.store.append_message(id, Kind::ToolResult, &content);
                match appended {
                    Ok(index) => {
                        result_index = Some(index);
                        self.announce_row(name, Ok(index));
                    }
                    Err(e) => {
                        tracing::info!(
                            session = %name,
                            call_id = %call_id,
                            error = %e,
                            "the call is gone, so its answer is not a row"
                        );
                    }
                }
            }
        }
        let tool_ok = status == "ok";
        tracing::info!(
            session = %name,
            tool = %tool,
            ok = tool_ok,
            elapsed = ?started.elapsed(),
            "tool end"
        );
        // The one chunk that ends the call, and the only one that knows how it went.
        if let Some(index) = result_index {
            self.bus.publish(Event::ToolAnswer(ToolAnswerEvent {
                session: name.to_string(),
                call_id: call_id.clone(),
                index,
                tool: tool.clone(),
                stream: ToolStream::Stdout,
                text: tail,
                done: true,
                head: Some(result_head(tool_ok, run_ms)),
                links: outcome.links.clone(),
            }));
        }
        let _ =
            self.store
                .finish_tool_call(id, &call_id, &crate::tools::answer_text(&output), status);
        self.log_event(
            Some(id),
            "tool_result",
            &json!({"tool": tool, "call_id": call_id, "status": status}),
        );
        self.log_event(
            Some(id),
            "tool_timing",
            &json!({
                "turn": turn,
                "step": step,
                "tool": tool,
                "call_id": call_id,
                "started_at": started_at,
                "elapsed_ms": started.elapsed().as_millis() as u64,
                "run_ms": run_ms,
                "attach_ms": attach_ms,
                "arguments_chars": arguments_given.chars().count(),
                "output_chars": crate::tools::answer_text(&output).chars().count(),
                "status": status,
            }),
        );
        self.publish_status(id, name, SessionStatus::Running);
        if ends_turn {
            CallEnd::EndsTurn
        } else {
            CallEnd::Ran
        }
    }

    /// Answers a call that will never run, so no stored call is left unanswered.
    ///
    /// # Invariant
    ///
    /// Every `tool_call` row is followed by exactly one `tool_result` row for its
    /// id. A request used to invent the missing one while writing the body, which
    /// meant the same transcript could go out as two different byte sequences; the
    /// missing answer is a row now, written once -- and the window is told, because a
    /// block left open is a block the reader cannot tell from a running tool.
    fn answer_interrupted(
        &self,
        id: i64,
        name: &str,
        call_id: &str,
        tool: &str,
        turn: u64,
        step: u32,
    ) {
        let said = crate::store::interrupted_call();
        let written = self.store.append_message(
            id,
            Kind::ToolResult,
            &json!({
                "call_id": call_id,
                "output": said,
                "attachments": [],
                "turn": turn,
                "step": step,
                "ok": false,
                "elapsed_ms": 0,
                "by": crate::store::BY_HARNESS,
            }),
        );
        let result_index = written.as_ref().ok().copied();
        self.announce_row(name, written);
        let _ = self.store.finish_tool_call(id, call_id, &said, "cancelled");
        if let Some(index) = result_index {
            self.bus.publish(Event::ToolAnswer(ToolAnswerEvent {
                session: name.to_string(),
                call_id: call_id.to_string(),
                index,
                tool: tool.to_string(),
                stream: ToolStream::Stdout,
                text: String::new(),
                done: true,
                head: Some(result_head(false, 0)),
                links: Vec::new(),
            }));
        }
    }

    /// Closes every part this step has handed out as a block.
    ///
    /// # Invariant
    ///
    /// One closing frame for every part the reader was given a start for, carrying the
    /// row its chunks were drawn at: a part whose stream stopped with no `done` is one
    /// the reader cannot tell from a running one. Called when an attempt ends without
    /// finishing what it streamed, and again when a retry drops that attempt's
    /// fragments. See `docs/notes/server-agent.md`.
    fn close_streamed_parts(
        &self,
        name: &str,
        turn: u64,
        step: u32,
        began: &std::collections::HashSet<(String, ResponsePart)>,
        calls: &std::collections::HashMap<String, String>,
        reserved: &std::collections::HashMap<String, i64>,
    ) {
        for (item_id, part) in began {
            self.bus.publish(Event::Response(ResponseEvent {
                session: name.to_string(),
                turn,
                step: u64::from(step),
                part: *part,
                text: String::new(),
                done: true,
                item_id: item_id.clone(),
                index: reserved.get(item_id).copied().unwrap_or(0),
                call_id: calls.get(item_id).cloned(),
            }));
        }
    }

    /// Forgets the drafts of items whose finished rows were just written.
    ///
    /// # Invariant
    ///
    /// Called wherever a real row is appended, so a draft never outlives the row it
    /// became: a leftover draft would be a second copy of the same answer, appended at
    /// the next start under a `canceled` flag that is no longer true.
    fn settle_item(&self, session: &SessionHandle, item_id: &str, turn: u64, step: u64) {
        let _ = self.store.drop_draft(session.id(), item_id, turn, step);
        // The row says it now, so the part stops being one a refill sends.
        session.open_done(item_id);
    }

    /// Writes a finished item's row where its stream reserved it, or at the end when
    /// it reserved nothing.
    ///
    /// # Invariant
    ///
    /// The row carries the number the chunks carried, so a front-end that drew the
    /// item as it streamed settles that block instead of opening a second one for the
    /// same words. A number something else has written in the meantime is reported and
    /// the row appended: a second copy of the answer is worse than its number.
    fn write_row_at(
        &self,
        id: i64,
        at: Option<i64>,
        kind: Kind,
        payload: &serde_json::Value,
    ) -> anyhow::Result<i64> {
        if let Some(index) = at.filter(|index| *index > 0) {
            match self.store.append_message_at(id, index, kind, payload) {
                Ok(()) => return Ok(index),
                Err(e) => tracing::warn!(
                    session = id, index, error = %e,
                    "a row's reserved number was taken; appending it"
                ),
            }
        }
        self.store.append_message(id, kind, payload)
    }

    /// Publishes the operator's own lines, then where the transcript now ends.
    ///
    /// # Invariant
    ///
    /// The lines come before the announcement: a window reads that as "this row is
    /// drawn", so a row announced first is one it never fetches. `Input` is the
    /// shape `commands::row_event` replays, so live and refilled agree.
    /// See `docs/notes/server-agent.md`.
    pub(crate) fn announce_operator_rows(&self, session: &str, rows: crate::store::OperatorRows) {
        for line in &rows.lines {
            if let Some(render) = &line.render {
                self.bus.publish(Event::ToolAnswer(ToolAnswerEvent {
                    session: session.to_string(),
                    call_id: render.call_id.clone(),
                    index: 0,
                    tool: render.tool.clone(),
                    stream: render.stream,
                    text: render.text.clone(),
                    done: true,
                    head: Some(render.head.clone()),
                    links: Vec::new(),
                }));
                continue;
            }
            // The harness's own words are its own block: the operator's echo is
            // drawn as theirs, and this as the harness talking.
            let part = match line.injected {
                true => ResponsePart::Inject,
                false => ResponsePart::Input,
            };
            self.bus.publish(Event::Response(ResponseEvent {
                session: session.to_string(),
                turn: protocol::REPLAY_TURN,
                step: 0,
                part,
                text: line.text.clone(),
                done: true,
                item_id: String::new(),
                index: 0,
                call_id: None,
            }));
        }
        self.announce_row(session, Ok(rows.index));
    }

    /// Publishes a row the harness wrote for itself, then where the transcript ends.
    ///
    /// # Invariant
    ///
    /// The words come before the stamp, as the operator's own line does: a window reads
    /// the stamp as "this row is drawn", and a stamp naming a row no event carried
    /// leaves the run one short, so every row after it fails to join. See
    /// `docs/notes/server-agent.md`.
    fn announce_injected(&self, session: &str, text: String, index: i64) {
        self.announce_operator_rows(
            session,
            crate::store::OperatorRows {
                lines: vec![crate::store::OperatorLine {
                    text,
                    injected: true,
                    render: None,
                }],
                index,
            },
        );
    }

    /// Publishes a written row: where the transcript ends, or its range when it
    /// landed below the end.
    ///
    /// # Invariant
    ///
    /// Nothing is announced for a row that was not written: a position naming no
    /// row is one a client cannot check. A row settling a stream's reservation
    /// can land below the end -- a row was appended after the number was
    /// reserved -- and a backward watermark reads as a truncation: that write is
    /// a range write, the end unmoved. See `docs/notes/protocol-message.md`.
    pub(crate) fn announce_row(&self, session: &str, written: anyhow::Result<i64>) {
        match written {
            Ok(index) => {
                let below_end = self
                    .sessions
                    .get(session)
                    .ok()
                    .and_then(|handle| self.store.last_index(handle.id()).ok())
                    .is_some_and(|end| index < end);
                self.bus.publish(Event::Transcript {
                    session: session.to_string(),
                    index,
                    first: below_end.then_some(index),
                });
            }
            Err(e) => {
                tracing::warn!(session = %session, error = %e, "a row was not written");
            }
        }
    }

    /// Stores what a cancelled item had already said, and closes its block.
    ///
    /// # Invariant
    ///
    /// Only rows no completion event wrote, so a stored item is never restated; and
    /// what is stored is what a request may send. See `docs/notes/server-agent.md`.
    fn keep_streamed(
        &self,
        session: &SessionHandle,
        id: i64,
        name: &str,
        turn: u64,
        step: u32,
        streamed: &mut std::collections::HashMap<String, (ResponsePart, String, String)>,
        calls: &std::collections::HashMap<String, String>,
        reserved: &mut std::collections::HashMap<String, i64>,
    ) {
        for (item_id, (part, text, summary)) in streamed.drain() {
            let at = reserved.remove(&item_id);
            let stored = if !text.trim().is_empty() || !summary.trim().is_empty() {
                match part {
                    ResponsePart::Output => Some((
                        Kind::Text,
                        json!({"role": "assistant", "text": text, "interrupted": true,
                               "turn": turn, "step": step}),
                    )),
                    ResponsePart::Reasoning => {
                        crate::store::reasoning_item(&item_id, &text, &summary).map(|item| {
                            let shown = if text.trim().is_empty() {
                                summary
                            } else {
                                text
                            };
                            (
                                Kind::Reasoning,
                                json!({"item": item, "summary": shown,
                                       "item_id": item_id, "interrupted": true,
                                       "turn": turn, "step": step}),
                            )
                        })
                    }
                    // A call's text is its arguments; an activity is progress;
                    // the operator's words are not the model's to store.
                    ResponsePart::ToolCall
                    | ResponsePart::Activity
                    | ResponsePart::Input
                    | ResponsePart::Inject => None,
                }
            } else {
                None
            };
            let written = stored.map(|(kind, payload)| self.write_row_at(id, at, kind, &payload));
            // The row's own number: a taken reservation lands elsewhere. See `docs/notes/server-agent.md`.
            let index = written
                .as_ref()
                .and_then(|written| written.as_ref().ok().copied())
                .unwrap_or(0);
            self.bus.publish(Event::Response(ResponseEvent {
                session: name.to_string(),
                turn,
                step: 0,
                part,
                text: String::new(),
                done: true,
                item_id: item_id.clone(),
                index,
                call_id: calls.get(&item_id).cloned(),
            }));
            if let Some(written) = written {
                self.announce_row(name, written);
            }
            self.settle_item(session, &item_id, turn, u64::from(step));
        }
    }

    /// Fills the boundary of a request that would otherwise end on the model's own words.
    ///
    /// # Invariant
    ///
    /// The row is `Store::fill_resume_mark`'s: one at most per request, because what it
    /// appends is a user turn. It is drawn as the harness's own line before its
    /// transcript stamp. See `docs/notes/server-agent.md`.
    fn fill_resume_mark(&self, id: i64, session: &str) {
        match self.store.fill_resume_mark(id) {
            Ok(Some((index, text))) => {
                self.announce_injected(session, text, index);
                tracing::info!(
                    session = %session,
                    "filled a resume boundary: the request would have ended on the model's own words"
                );
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(session = %session, error = %e, "cannot fill the resume boundary")
            }
        }
    }

    /// Appends the row that answers a refusal to continue a step written without thinking.
    ///
    /// # Invariant
    ///
    /// Called only after the provider refused, so a session the provider accepts never
    /// carries one; see `docs/notes/server-agent.md`.
    fn append_thinking_mark(&self, id: i64, session: &str) {
        let text = crate::prompts::shared().render(crate::prompts::THINKING_MARK, &[]);
        match self
            .store
            .append_message(id, Kind::ThinkingMark, &json!({"text": text.clone()}))
        {
            Ok(index) => {
                self.announce_injected(session, text, index);
                tracing::info!(
                    session = %session,
                    "appended a turn boundary: the provider refused the transcript without one"
                )
            }
            Err(e) => {
                tracing::warn!(session = %session, error = %e, "cannot append the thinking marker")
            }
        }
    }

    /// Reports a failure, and leaves the reason where both of its readers look.
    ///
    /// # Invariant
    ///
    /// One row, of kind `error`: the sentence belongs to the trajectory and the line
    /// a window draws red, never to the next request's context. A notice would not
    /// draw the failure, and a line no event drew is a row no window ever shows.
    fn error(&self, id: i64, session: &str, what: &str, e: anyhow::Error) {
        tracing::error!(session = %session, "failed to {what}: {e}");
        self.write_error(id, session, &format!("{session}: failed to {what}: {e}"));
    }

    /// Writes the failure and then draws it, in that order.
    ///
    /// # Invariant
    ///
    /// A window reads the stamp as "I have drawn that row", so the event that draws it
    /// goes first. A row that could not be written leaves the log's own line and no
    /// claim about a window. See `docs/notes/server-agent.md`.
    fn write_error(&self, id: i64, session: &str, said: &str) {
        match self
            .store
            .append_message(id, Kind::Error, &json!({"text": said}))
        {
            Ok(index) => {
                self.bus.publish(Event::Log {
                    index: Some(index),
                    level: LogLevel::Error,
                    message: said.to_string(),
                    session: Some(session.to_string()),
                });
                self.bus.publish(Event::Transcript {
                    session: session.to_string(),
                    index,
                    first: None,
                });
            }
            Err(e) => tracing::warn!(session = %session, error = %e, "the failure was not written"),
        }
    }
}

#[derive(Default)]
struct StepPhases {
    prompt_ms: u64,
    source_ms: u64,
    llm_started: Option<std::time::Instant>,
}

/// The current run of identical tool calls in one turn.
#[derive(Default)]
struct RepeatedToolCalls {
    last: Option<(u64, String)>,
    count: u32,
    notice: Option<String>,
}

impl RepeatedToolCalls {
    /// Uses the same identity as call memory: the tool and its exact arguments.
    fn observe(&mut self, tool: &str, arguments: &str) {
        let key = crate::prefix_cache::digest(&format!("{tool}\u{0}{arguments}"));
        match &self.last {
            Some((last_key, last_tool)) if *last_key == key && last_tool == tool => {
                self.count = self.count.saturating_add(1);
            }
            _ => {
                self.last = Some((key, tool.to_string()));
                self.count = 1;
            }
        }
        if self.count == REPEATED_CALL_ROUNDS {
            self.count = 0;
            self.notice = Some(tool.to_string());
        }
    }

    /// One notice per step, even when several repeated runs arrive in one response.
    fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}

enum StepResult {
    /// The model answered without asking for tools.
    Finished,
    /// The model only thought: no call and no answer, so the turn asks it to continue.
    Resumed,
    /// The model asked for tools, and this step ran each one as it arrived.
    RanTools,
    /// Cancellation or an aborted stream.
    Stopped,
    /// The model changed under a retrying request: none of it is kept.
    ModelChanged,
}

/// What one call leaves the step to do.
enum CallEnd {
    /// Nothing special: the step goes on to its next call, or to its next request.
    Ran,
    /// The turn is over once every call of this step has been answered.
    EndsTurn,
    /// Cancellation: the step stops at once.
    Stopped,
}

/// One model request: which round of the turn it is, and how to make it.
#[derive(Clone, Copy)]
struct Attempt<'a> {
    number: u32,
    llm: &'a LlmClient,
    /// The provider's inspection refusals this turn has already absorbed.
    moderation: &'a std::sync::atomic::AtomicU32,
    /// The session's static tier, so every step sends the same one.
    tier: Option<&'a str>,
    /// How hard the model should think, when the session asked for a level.
    effort: Option<&'a str>,
    /// Where the session's shell stands, which the row records so a move is seen.
    cwd: &'a std::path::Path,
    /// The model this request is built on, and the count that ends it when the
    /// session sends on another one.
    model: &'a crate::session::ModelWatch,
}

/// What a panicking task carries, as text.
pub(crate) fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// The line for a request that is about to be tried again.
///
/// # Invariant
///
/// `max == 0` is "no ceiling", not "zero allowed": printing `1/0` read like the
/// opposite of what it meant. The session is not in the words: the event carries it,
/// and the line is drawn in that session's own window.
fn retry_warning(attempt: u32, max: u32, delay: std::time::Duration, reason: &str) -> String {
    let of = if max == 0 {
        "until cancelled".to_string()
    } else {
        format!("of {max}")
    };
    format!("model request failed ({reason}); retry {attempt} {of} in {delay:?}")
}

/// The operator-facing line for a request parked on a spent allowance.
///
/// # Invariant
///
/// Names the wait's length: a turn that stalls for hours is otherwise
/// indistinguishable from one the harness has hung on. See
/// `docs/notes/server-quota.md`.
fn wait_notice(reason: &str, after: std::time::Duration) -> String {
    format!("model request parked ({reason}); nothing is sent for another {after:?}")
}

/// The operator-facing line for a request the session's own model change ended.
///
/// # Invariant
///
/// Says both models and that the retry delay starts over: a request that went to a
/// provider the operator replaced is one a reader would otherwise see retrying the
/// model it just left, at a delay that kept its rung. See
/// `docs/notes/server-agent.md`.
fn model_changed_notice(session: &str, left: &str, now: &str, discarded: usize) -> String {
    let mut line = format!(
        "{session}: the session moved from {left} to {now} while the request retried; it is \
         sent again now, and the retry delay starts over"
    );
    if discarded > 0 {
        line.push_str(&format!(
            "; {discarded} row(s) the old model's attempt wrote were dropped"
        ));
    }
    line
}

/// The operator-facing line for a request no further attempt can fix.
///
/// # Invariant
///
/// Never empty and never silent about what the attempt already said: a failed
/// attempt that streamed part of an answer leaves text the reader has seen and
/// the transcript does not keep, and the line has to say so or the gap is
/// unexplained. See `docs/notes/server-agent.md`.
/// One line for the operator when a request is not retried again.
///
/// # Invariant
///
/// The rows the attempts completed stay in the transcript, so the line says the
/// provider's own reason and nothing about discarded text. See `docs/notes/server-agent.md`.
fn failed_warning(session: &str, reason: &str) -> String {
    format!("{session}: model request failed and will not be retried ({reason})")
}

/// The message that asks a model to stop repeating the same tool call.
fn repeated_tool_call_notice(tool: &str) -> String {
    crate::prompts::harness_wrap(format!(
        "You have made the same tool call (`{tool}`) {REPEATED_CALL_ROUNDS} times in a row \
         with identical arguments. Do not repeat it again. Use the results already in \
         the transcript to answer the user, or choose a different action that makes \
         progress. If you are blocked, explain what blocks you."
    ))
}

/// The message that hands the folding decision to the agent, from the templates.
///
/// # Invariant
///
/// It names the numbers it is talking about and the two tools that act on them:
/// a notice that says only "you are near the limit" leaves the reader to guess
/// what is possible. See the `handoff` skill.
fn context_notice(
    prompts: &crate::prompts::Prompts,
    session: &str,
    tokens: u64,
    budget: u64,
    window: Option<u64>,
) -> String {
    let total = window.unwrap_or(budget);
    crate::prompts::harness_wrap(prompts.render(
        "context_notice",
        &[
            ("session", session),
            ("tokens", &tokens.to_string()),
            ("budget", &budget.to_string()),
            ("window", &total.to_string()),
        ],
    ))
}

/// What an archive is told: the measurement, and nothing it could act on.
///
/// # Invariant
///
/// The same two numbers the agent's notice carries -- where the context is and how
/// much there is altogether -- and no instruction beside them: there is no tool an
/// archive could run to make itself smaller. `budget` stands in for a window the
/// roster does not state, exactly as it does for the agent's notice.
fn context_measure(
    prompts: &crate::prompts::Prompts,
    session: &str,
    tokens: u64,
    budget: u64,
    window: Option<u64>,
) -> String {
    let total = window.unwrap_or(budget);
    crate::prompts::harness_wrap(prompts.render(
        crate::prompts::CONTEXT_MEASURE,
        &[
            ("session", session),
            ("tokens", &tokens.to_string()),
            ("window", &total.to_string()),
        ],
    ))
}

/// What the server asks for when the interval elapses.
///
/// # Invariant
///
/// It asks for what a later turn cannot recover and nothing else: the round the
/// server keeps verbatim is not restated, a file is cited rather than pasted, and
/// the answer stays short -- every word here is paid again on every later request,
/// because a summary is never a cache hit. See `docs/notes/server-live-compact.md`.
fn live_compact_notice() -> String {
    crate::prompts::harness_wrap(
        crate::prompts::shared().render(crate::prompts::LIVE_COMPACT_NOTICE, &[]),
    )
}

/// The path space the machine a call ran on spells paths in.
///
/// # Invariant
///
/// `None` is this machine and never a name; the session's own peer is its held space;
/// another peer is reached through the session manager. One it cannot name falls back
/// to the session's own, because a call that ran on a machine this server cannot reach
/// printed nothing it could read there either.
fn printed_space(ctx: &ToolContext, printed: &crate::tools::Printed) -> crate::space::Space {
    match printed.remote.as_deref() {
        None => crate::space::Space::local(),
        Some(name) if Some(name) == ctx.remote.as_deref() => ctx.space(),
        Some(name) => ctx
            .sessions
            .space_for(Some(name))
            .unwrap_or_else(|_| ctx.space()),
    }
}

/// The roster's defaults for the model a session runs on.
///
/// # Invariant
///
/// Read at every use, never cached into the session: a model change re-derives
/// the default, and a session that states the value still wins over it.
fn model_defaults(
    catalog: &crate::providers::Handle,
    model: Option<&str>,
) -> crate::providers::ModelDefaults {
    model
        .and_then(|name| catalog.place(name))
        .map(|entry| entry.defaults)
        .unwrap_or_default()
}

/// The mask-mode ask shares the interval but commits a view, never a transcript cut.
fn memory_mask_notice() -> String {
    crate::prompts::harness_wrap(
        crate::prompts::shared().render(crate::prompts::MEMORY_MASK_NOTICE, &[]),
    )
}

/// The notice threshold in input tokens, or 0 for "off".
///
/// # Invariant
///
/// `fallback` is what a session that names no percentage gets, and it comes from the
/// config: the sentinel is not spelled here, so a home that changed it changes this.
fn notice_budget(configured: u64, fallback: u8, context: Option<u64>, percent: Option<u8>) -> u64 {
    if configured == 0 {
        return 0;
    }
    let Some(window) = context.filter(|w| *w > 0) else {
        return configured;
    };
    providers::tokens_for_percent(window, percent.unwrap_or(fallback))
}

/// This machine's own cached-prefix lifetime, in millis; `None` leaves the provider's.
fn cache_ttl_ms(config: &crate::config::Config) -> Option<u64> {
    (config.agent.cache_ttl_secs > 0).then(|| config.agent.cache_ttl_secs.saturating_mul(1_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zero_config_turns_the_notice_off_whatever_the_window_is() {
        assert_eq!(notice_budget(0, 70, Some(1_000_000), Some(50)), 0);
        assert_eq!(notice_budget(0, 70, Some(1_000_000), None), 0);
        assert_eq!(notice_budget(0, 70, None, None), 0);
    }

    /// A known window decides the threshold, so a bigger model needs no retuning.
    #[test]
    fn a_known_window_beats_the_configured_number() {
        assert_eq!(notice_budget(40_000, 70, Some(1_000_000), None), 700_000);
        assert_eq!(notice_budget(40_000, 70, Some(200_000), Some(50)), 100_000);
        // No window in the roster: the configured number is all there is.
        assert_eq!(notice_budget(40_000, 70, None, Some(50)), 40_000);
        assert_eq!(notice_budget(40_000, 70, None, None), 40_000);
    }

    /// The share a session names nothing for is the config's, not a constant here.
    #[test]
    fn the_fallback_share_is_whatever_the_config_says() {
        assert_eq!(notice_budget(40_000, 70, Some(1_000_000), None), 700_000);
        assert_eq!(notice_budget(40_000, 50, Some(1_000_000), None), 500_000);
        // A session that named a percentage keeps it whatever the fallback is.
        assert_eq!(
            notice_budget(40_000, 50, Some(1_000_000), Some(30)),
            300_000
        );
    }

    /// Every value the template can name has to arrive: the words are the
    /// config's, the numbers are this function's.
    #[test]
    fn the_context_notice_says_what_to_do() {
        let notice = context_notice(&notice_prompts(), "main", 700_000, 700_000, Some(1_000_000));
        assert!(
            notice.contains("700000 input tokens of 1000000 total"),
            "{notice}"
        );
        assert!(notice.contains("for `main`"), "{notice}");
        assert!(notice.contains("transcript handoff"), "{notice}");
        assert!(notice.contains("Hand off soon"), "{notice}");
        assert!(
            notice.starts_with("<harness>") && notice.ends_with("</harness>"),
            "{notice}"
        );
        assert!(
            !notice.contains("{{"),
            "a placeholder nobody filled: {notice}"
        );
    }

    /// One directory, two spellings a shell may report: one string in the prompt.
    ///
    /// # Invariant
    ///
    /// The tail is cached prose, so a re-spelling must not rewrite it.
    #[test]
    fn a_directory_is_stated_one_way() {
        let dir = std::env::temp_dir().join(format!("gongga-stated-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a directory to spell");
        let forward = dir.display().to_string().replace('\\', "/");
        let slashed = std::path::PathBuf::from(&forward);
        assert_eq!(
            crate::session::stated(&dir),
            crate::session::stated(&slashed),
            "{forward} and {} name one directory",
            dir.display()
        );
        assert!(
            !crate::session::stated(&dir).starts_with(r"\\?\"),
            "the canonical prefix is not prose"
        );
        let _ = std::fs::remove_dir(&dir);
    }

    /// The prompt row's own facts are stamped once, so a later read cannot move them.
    ///
    /// # Invariant
    ///
    /// What a request has sent never changes: the row is appended, and the start card
    /// is carried from the store rather than re-rendered from the clock.
    #[test]
    fn the_start_card_is_stamped_and_then_read_back() {
        let store =
            crate::store::Store::open(std::path::Path::new(":memory:")).expect("a throwaway store");
        let id = store
            .create_session_on("s", "m", ".", None, None)
            .expect("a session");
        let first = crate::store::Prompt {
            instructions: "prose".to_string(),
            plan: None,
            agents_md: None,
            tail: Some("Session `s`, 2026-11-01 14:00 UTC".to_string()),
            parameters: Some("every call may carry `description`".to_string()),
            rooted: Vec::new(),
            plan_explicit: Vec::new(),
            plan_cached: Vec::new(),
            cwd: ".".to_string(),
            remote: None,
            model: Some("m".to_string()),
        };
        store.append_prompt(id, &first).expect("one row");
        // The head is five rows: instructions/1, tools/2, agents.md/3, plan/4, info/5.
        let read = store.prompt(id).expect("a readable row").expect("one row");
        assert_eq!(read, first, "the five rows rebuild the same prompt");
        // The first transcript row follows the five head slots.
        let index = store
            .append_message(
                id,
                crate::store::Kind::Text,
                &serde_json::json!({"role":"user","text":"hello"}),
            )
            .expect("a message");
        assert_eq!(index, 6, "ordinary messages start after the five head rows");
    }

    #[test]
    fn a_five_row_head_rebuilds_every_wire_field() {
        let store =
            crate::store::Store::open(std::path::Path::new(":memory:")).expect("a throwaway store");
        let id = store
            .create_session_on("s", "m", ".", None, None)
            .expect("a session");
        let prompt = crate::store::Prompt {
            instructions: "the system prose".to_string(),
            plan: Some("the expanded plan".to_string()),
            agents_md: Some("the standing rules".to_string()),
            tail: Some("the card".to_string()),
            parameters: Some("the shared args".to_string()),
            rooted: vec!["@file(a.md)".to_string()],
            plan_explicit: vec!["@file(a.md)".to_string()],
            plan_cached: vec!["@skill(b)".to_string()],
            cwd: "/here".to_string(),
            remote: Some("peer".to_string()),
            model: Some("m".to_string()),
        };
        store.append_prompt(id, &prompt).expect("five rows");
        let read = store.prompt(id).expect("readable").expect("one prompt");
        // Every field the wire head is built from survives the round trip.
        assert_eq!(read, prompt);
    }

    #[test]
    fn the_five_head_rows_each_render_as_one_line() {
        let store =
            crate::store::Store::open(std::path::Path::new(":memory:")).expect("a throwaway store");
        let id = store
            .create_session_on("s", "m", ".", None, None)
            .expect("a session");
        let prompt = crate::store::Prompt {
            instructions: "the standing prose".to_string(),
            plan: Some("the expanded plan".to_string()),
            agents_md: Some("the standing rules".to_string()),
            tail: Some("the card".to_string()),
            parameters: Some("shared args".to_string()),
            rooted: vec![],
            plan_explicit: vec!["@file(a.md)".to_string()],
            plan_cached: vec!["@skill(old)".to_string()],
            cwd: "/home/session".to_string(),
            remote: None,
            model: Some("m".to_string()),
        };
        store.append_prompt(id, &prompt).expect("five rows");
        store
            .write_head_once(
                id,
                &crate::store::ToolSet {
                    tools: serde_json::json!([{"type":"function","name":"read_file"}]),
                    parameters: None,
                    model: None,
                    remote: None,
                    event: String::new(),
                },
            )
            .expect("the tool row");
        let window = store.messages_between(id, 1, 5).expect("the head window");
        let texts: Vec<&str> = window.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts.len(), 5, "five stored head rows render as five lines");
        // The plan names its references and why, and never carries their bodies.
        assert!(texts[0].starts_with("instructions: the standing prose"));
        assert!(texts[1].starts_with("tools: 1 tool(s) [read_file]"));
        assert!(texts[2].starts_with("agents.md: the standing rules"));
        assert!(texts[3].starts_with("plan: 2 reference(s)"));
        assert!(texts[3].contains("\n  required: @file(a.md)"));
        assert!(texts[3].contains("\n  cached: @skill(old)"));
        assert!(
            !texts[3].contains("the expanded plan"),
            "a body the provider caches is not a line the reader wants"
        );
        assert!(texts[4].starts_with("info: cwd=/home/session"));
    }

    #[test]
    fn a_tools_row_shows_the_names_and_the_whole_schema() {
        let display = serde_json::json!({
            "tools": [
                {"type": "function", "name": "read_file"},
                {"type": "deepseek_web_search"}
            ]
        })
        .to_string();
        let row = crate::store::MessageRow::parse(2, "tools", &display);
        // The names are the fold; the schema is the body an opened block draws.
        assert_eq!(
            row.text.lines().next(),
            Some("tools: 2 tool(s) [read_file, deepseek_web_search]")
        );
        let body = &row.text[row.text.find('\n').expect("a body below the names")..];
        let schema: serde_json::Value = serde_json::from_str(body).expect("the schema as written");
        assert_eq!(
            schema,
            serde_json::json!([
                {"type": "function", "name": "read_file"},
                {"type": "deepseek_web_search"}
            ])
        );
    }

    fn notice_prompts() -> crate::prompts::Prompts {
        crate::prompts::Prompts::of(&[(
            "context_notice",
            "Context notice for `{{session}}`: {{tokens}} input tokens of {{window}} total (handoff threshold {{budget}}). Hand off soon; first put the handoff materials in order. Run `<handoff>/transcript handoff --note <text>` for `{{session}}`.",
        )])
    }

    /// The warning names the cause: "failed or came back empty" is what made
    /// "why did the first attempt fail" unanswerable.
    #[test]
    fn a_retry_warning_names_why() {
        let said = retry_warning(2, 0, std::time::Duration::from_secs(2), "HTTP 500: boom");
        assert!(said.contains("HTTP 500: boom"), "{said}");
        assert!(said.contains("retry 2 until cancelled"), "{said}");
        assert!(said.contains("2s"), "{said}");
        // An explicit ceiling still reads as a ceiling, not as a fraction of 0.
        let said = retry_warning(1, 3, std::time::Duration::from_secs(1), "empty");
        assert!(said.contains("retry 1 of 3"), "{said}");
    }

    /// The notice names the two numbers it can know: the measured size and the budget.
    #[test]
    fn the_notice_names_the_size_and_the_budget() {
        let notice = context_notice(&notice_prompts(), "main", 10, 20, Some(100));
        assert!(notice.contains("10 input tokens of 100 total"), "{notice}");
        assert!(notice.contains("handoff threshold 20"), "{notice}");
        assert!(!notice.contains("{{"), "{notice}");
    }
    /// The row a call is drawn with keeps its shared arguments: a title is read, not taken.
    ///
    /// # Invariant
    ///
    /// Reading the title must not eat the other shared names -- a row that silently lost `max_output`
    /// would show a call that never stated it.
    #[test]
    fn the_row_keeps_the_shared_arguments_it_drew_a_title_from() {
        let value = serde_json::json!(
            {"description": "check the state", "max_output": 8000, "path": "a-file"}
        );
        let head = call_head("read", &value.to_string(), None);
        assert_eq!(head.description, "check the state");
        let keys: Vec<&str> = head.fields.iter().map(|f| f.label.as_str()).collect();
        assert!(keys.contains(&"max_output"), "{keys:?}");
        assert!(keys.contains(&"path"), "{keys:?}");
    }
}
/// What a call is, and the words it is read with: the tool and its arguments.
///
/// # Invariant
///
/// Kind and text only -- never a glyph or a colour. This crate knows what a tool
/// is; how that looks belongs to the front-end, so restyling is a change to one
/// crate and nothing on the wire moves. See `docs/notes/protocol-message.md`.
pub(crate) fn call_head(
    tool: &str,
    arguments: &str,
    spec: Option<&crate::tools::spec::ToolSpec>,
) -> protocol::Head {
    let value: serde_json::Value = serde_json::from_str(arguments).unwrap_or_default();
    // The title comes from the list the call layer reads, never a second literal: the row
    // still carries `max_output`.
    let title = crate::tools::laws::Given::take(&mut value.clone()).description;
    protocol::Head::call(
        tool,
        title.as_deref().unwrap_or_default(),
        call_fields(tool, &value, spec),
    )
}

/// A call's arguments, each marked with whether SPEC's `abstract` shows it.
///
/// # Invariant
///
/// `summary` is this crate's to say: it owns the tools, so `exec` folds by `{bin, wait}`
/// and `command` is the detail's. Every argument is sent once.
///
/// A field's marks are its argument type's, which only the tool's row knows: a call
/// replayed without that row marks nothing.
fn call_fields(
    tool: &str,
    value: &serde_json::Value,
    spec: Option<&crate::tools::spec::ToolSpec>,
) -> Vec<protocol::Field> {
    let summary = summary_keys(tool);
    // SPEC's `toolcall{tool_name, ...}`: the name rides on the head.
    let mut fields = Vec::new();
    // The detail first, so opening the item leads with what was run.
    if let Some(command) = value.get("command") {
        fields.push(protocol::Field {
            label: String::new(),
            value: command_text(command),
            summary: false,
            marks: Vec::new(),
        });
    }
    let mut routed = false;
    if tool == "gongga_cli" {
        if let Some(rows) = command_fields(value.get("cmd")) {
            fields.extend(rows);
            routed = true;
        }
    }
    if value.as_object().is_none() {
        return fields;
    }
    // SPEC's order first, so the row reads the same whatever the model wrote;
    // then anything else, in the order it came.
    let mut ordered: Vec<String> = summary
        .iter()
        .map(|name| tool_key(name).to_string())
        .filter(|key| value.get(key).is_some())
        .collect();
    if let Some(map) = value.as_object() {
        for key in map.keys() {
            if !owns_row(key)
                && !(tool == "gongga_cli" && routed && key == "cmd")
                && !ordered.contains(key)
            {
                ordered.push(key.clone());
            }
        }
    }
    for key in ordered {
        let label = spec_name(&key).to_string();
        let printed = match &value[&key] {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let argument = spec.and_then(|row| row.parameters.iter().find(|one| one.name == key));
        fields.push(protocol::Field {
            marks: path_marks(argument, &value[&key], &printed),
            value: printed,
            summary: summary.contains(&label.as_str()),
            label,
        });
    }
    fields
}

/// One field's marks: the bytes of its value that name a file, read off its argument type.
///
/// # Invariant
///
/// By the argument's type alone, never by how the value reads: a `path` argument marks
/// its whole value, a `list[path]` marks each element's own JSON token, and an argument
/// of any other type marks nothing -- `bin` is a program or a path, and its type is what
/// says which. See `docs/notes/protocol-message.md`.
fn path_marks(
    argument: Option<&crate::tools::spec::Argument>,
    given: &serde_json::Value,
    printed: &str,
) -> Vec<protocol::PathMark> {
    let Some(argument) = argument else {
        return Vec::new();
    };
    if protocol::argtype::is_path(&argument.kind) {
        return match given {
            serde_json::Value::String(path) if !path.is_empty() => vec![protocol::PathMark {
                start: 0,
                end: printed.len(),
                path: path.clone(),
            }],
            _ => Vec::new(),
        };
    }
    if protocol::argtype::is_path_list(&argument.kind) {
        let paths: Vec<String> = given
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        return protocol::json_path_marks(printed, &paths);
    }
    Vec::new()
}

/// The routed command's summary fields and its argument detail.
///
/// # Invariant
///
/// `gongga_cli` names the door, while `cmd.name` and `cmd.skill` say what it opens.
/// Those two values belong in the folded row; the envelope does not, and opening
/// shows its arguments once rather than repeating the whole `cmd` object.
fn command_fields(cmd: Option<&serde_json::Value>) -> Option<Vec<protocol::Field>> {
    let cmd = cmd?;
    let parsed;
    let cmd = match cmd {
        serde_json::Value::Object(_) => cmd,
        serde_json::Value::String(text) => {
            parsed = serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
            &parsed
        }
        _ => return None,
    };
    let mut fields = Vec::new();
    let routed = cmd.get("name").and_then(serde_json::Value::as_str);
    if let Some(name) = routed {
        fields.push(protocol::Field {
            label: "name".to_string(),
            value: name.to_string(),
            summary: true,
            marks: Vec::new(),
        });
    }
    if let Some(skill) = cmd.get("skill").and_then(serde_json::Value::as_str) {
        fields.push(protocol::Field {
            label: "skill".to_string(),
            value: skill.to_string(),
            summary: true,
            marks: Vec::new(),
        });
    }
    if let Some(args) = cmd.get("args") {
        let printed = match args {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        fields.push(protocol::Field {
            marks: routed
                .map(|name| routed_marks(name, &printed))
                .unwrap_or_default(),
            label: "args".to_string(),
            value: printed,
            summary: false,
        });
    }
    Some(fields)
}

/// The marks of a routed command's own arguments, from the row the package declares.
///
/// # Invariant
///
/// By the command's declared argument types, read from the same generated schema its
/// row was built from (`crates/server/src/skill_commands.rs`): a `path` argument marks
/// the value it names, and a command nobody declares marks nothing.
fn routed_marks(command: &str, printed: &str) -> Vec<protocol::PathMark> {
    let Some(row) = crate::commands::command_row(command) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(printed) else {
        return Vec::new();
    };
    let paths = protocol::typed_paths(&value, &|key| {
        row.args
            .iter()
            .find(|arg| arg.name == key)
            .map(|arg| arg.type_of.clone())
    });
    protocol::json_path_marks(printed, &paths)
}

/// A `command` argument as one line of text, whichever shape it came in.
///
/// # Invariant
///
/// A list of words is shown as the list it is, because a word holding a space
/// and two words are the same text once they are joined: the reader has to be
/// able to tell them apart.
fn command_text(command: &serde_json::Value) -> String {
    match command {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(words) => serde_json::to_string(words).unwrap_or_default(),
        other => other.to_string(),
    }
}

/// The arguments SPEC's `toolcall` summarises this tool by, in its order.
fn summary_keys(tool: &str) -> &'static [&'static str] {
    match tool {
        // SPEC's `exec(bin #abstraction, wait #abstraction)`: the program it
        // names, and how long it stays to hear it.
        "exec" => &["bin", "wait"],
        _ => &[],
    }
}

/// Whether an argument already has a row of its own, so it is not listed again.
///
/// # Invariant
///
/// `command` is the detail's first row, and `description` is the head's title; an
/// argument written twice is a row that says the same thing twice, and the second
/// copy would be the one the model's words were escaped into.
fn owns_row(key: &str) -> bool {
    matches!(key, "command" | "description")
}

/// The name the tool's own schema uses, where SPEC spells it otherwise.
fn tool_key(name: &str) -> &str {
    match name {
        "time_out" => "timeout_ms",
        other => other,
    }
}

/// The name SPEC gives an argument, where the tool's own schema spells it otherwise.
fn spec_name(key: &str) -> &str {
    match key {
        "timeout_ms" => "time_out",
        other => other,
    }
}

/// What a finished call says: whether it worked, and how long it took.
///
/// # Invariant
///
/// The duration is spelled here because only this crate measured it; the mark
/// and the colour that go beside it are the front-end's.
pub(crate) fn result_head(ok: bool, run_ms: u64) -> protocol::Head {
    let kind = if ok {
        protocol::HeadKind::Ok
    } else {
        protocol::HeadKind::Failed
    };
    protocol::Head::new(kind, protocol::spent(run_ms))
}

/// How often a streaming item's draft is written: one write per item per interval.
const DRAFT_FLUSH: std::time::Duration = std::time::Duration::from_millis(250);

/// Whether a part's text is worth keeping before the item finishes: a call's text is
/// its arguments.
fn text_worth_keeping(part: ResponsePart) -> bool {
    matches!(part, ResponsePart::Output | ResponsePart::Reasoning)
}

/// The name a draft stores a part under, so step repair can read it back.
fn part_name(part: ResponsePart) -> &'static str {
    match part {
        ResponsePart::Output => "output",
        ResponsePart::Reasoning => "reasoning",
        ResponsePart::ToolCall => "tool_call",
        ResponsePart::Activity => "activity",
        // Never streamed: a replayed message is a row, and a row is not drafted.
        ResponsePart::Input => "input",
        ResponsePart::Inject => "inject",
    }
}
