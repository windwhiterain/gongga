//! What a queued message asks of the session that holds it.
//!
//! See `docs/notes/server-commands.md`.

use crate::store::{PendingTask, Store};

/// Whether a message asks for another turn when no running turn reads it.
///
/// # Invariant
///
/// Only a stated `continue: false` is context alone; a row that says nothing
/// continues, because a message is a message until its caller says otherwise.
pub fn continues(payload: &serde_json::Value) -> bool {
    payload
        .get("continue")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true)
}

/// A row the session reads at its next turn, and never a reason to start one.
///
/// # Invariant
///
/// Two rows are the server talking about news no turn is owed for: `explore` is advice
/// about the turn already running, and SPEC's `cancel` queues what it leaves behind -- a
/// channel that ended while nothing waited on it. An idle session woken by either would
/// be the turn nobody asked for.
pub fn reads_at_its_own_turn(payload: &serde_json::Value) -> bool {
    payload.get("queued").and_then(serde_json::Value::as_bool) == Some(true)
        || payload.get("notice").and_then(serde_json::Value::as_str) == Some("explore")
}

/// Whether an `inject` row owes a turn of its own.
pub fn inject_owes_turn(payload: &serde_json::Value) -> bool {
    !reads_at_its_own_turn(payload) && continues(payload)
}

/// Whether any of `tasks` owes a turn of its own.
///
/// # Invariant
///
/// A `turn` row is a turn already owed; an `inject` row owes one when it asks for
/// a turn and is not read at its own turn alone.
pub fn owes_a_turn(tasks: &[PendingTask]) -> bool {
    tasks.iter().any(|task| {
        task.kind == "turn" || (task.kind == "inject" && inject_owes_turn(&task.payload))
    })
}

/// Whether an inbox holds context that must be written even though it owes no turn.
pub fn has_context_only_inject(tasks: &[PendingTask]) -> bool {
    tasks
        .iter()
        .any(|task| task.kind == "inject" && !continues(&task.payload))
}

/// Whether `session`'s inbox already holds a message a waiting call ends on.
///
/// # Invariant
///
/// Any `inject` row counts: a call that begins waiting with one queued does not
/// sit out its clock, and the next step boundary delivers it. An unreadable inbox
/// is not a message, so the call waits as it would have.
pub fn waiting_message(store: &Store, session: &str) -> bool {
    match store.pending_injects_of(session) {
        Ok(rows) => !rows.is_empty(),
        Err(e) => {
            tracing::warn!(session = %session, error = %e, "could not read the inbox before a wait");
            false
        }
    }
}

/// Whether the inbox of `session` holds a message that owes a turn of its own.
///
/// # Invariant
///
/// Reads the rows the gate would see, so a caller that holds it reads the same
/// answer `claim_recovery` finds under the gate.
pub fn inbox_owes_a_turn(store: &Store, session: &str) -> bool {
    store
        .pending_injects_of(session)
        .map(|rows| rows.iter().any(|row| inject_owes_turn(&row.payload)))
        .unwrap_or(false)
}
