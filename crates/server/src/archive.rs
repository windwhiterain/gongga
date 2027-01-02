//! Moving inactive sessions out of the live database into `archive.db` beside it.
//!
//! See `docs/notes/server-archive.md`.
//!
//! # Invariant
//!
//! A session is archived only when nothing holds it: no marked path covers it, it
//! is not running, not watched, and no goal, draft, dream, schedule, subscription,
//! channel or pending task names it. The archive database is a fixed table no
//! migration touches.

use std::time::Duration;

use protocol::SessionStatus;

use crate::commands::{Dispatch, publish_sessions};
use crate::store::{SessionRow, now_millis};

/// The longest the sweep sleeps between checks, whatever the threshold is.
///
/// # Invariant
///
/// A check cadence, never a budget on what is kept: a swept session is moved, not
/// dropped, and the threshold alone decides which ones. See `docs/notes/server-archive.md`.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// The shortest the sweep sleeps: a threshold shorter than this is checked at this pace.
pub const MIN_CHECK: Duration = Duration::from_secs(1);

/// What one sweep did, and how long until the next.
pub struct Swept {
    /// The sessions moved into the archive database.
    pub archived: usize,
    /// How long until the next sweep: the earliest due instant, within the bounds.
    pub pause: Duration,
}

/// Moves every session that has been inactive long enough into the archive, and
/// answers how long until the next check.
///
/// # Invariant
///
/// One sweep never stops at a failure: a session that cannot be moved is logged and
/// left where it is, and the sweep goes on. `archive_after_secs = 0` archives
/// nothing. See `docs/notes/server-archive.md`.
pub async fn sweep(d: &Dispatch) -> Swept {
    let idle = Swept {
        archived: 0,
        pause: CHECK_INTERVAL,
    };
    let after_secs = d.agent.config.now().session.archive_after_secs;
    if after_secs == 0 {
        return idle;
    }
    let after_ms = i64::try_from(after_secs)
        .unwrap_or(i64::MAX)
        .saturating_mul(1000);
    let Ok(rows) = d.sessions.list() else {
        return idle;
    };
    // No marks, no sweep: archiving a pinned session cannot be taken back.
    let Ok(marks) = d.store.path_marks() else {
        return idle;
    };
    let now = now_millis();
    let mut archived = 0;
    let mut next: Option<i64> = None;
    for row in &rows {
        let Some(due) = due_instant(row, after_ms, d, &marks) else {
            continue;
        };
        if due <= now {
            if archive_one(d, row).await {
                archived += 1;
            }
        } else {
            next = Some(next.map_or(due, |held| held.min(due)));
        }
    }
    // A short threshold is checked at its own pace: an eligible session is seen
    // within one threshold.
    let cadence = Duration::from_millis(after_ms.max(0) as u64).clamp(MIN_CHECK, CHECK_INTERVAL);
    let pause = match next {
        Some(due) => Duration::from_millis((due - now).max(0) as u64).clamp(MIN_CHECK, cadence),
        None => cadence,
    };
    Swept { archived, pause }
}

/// The instant a session is due to archive, or `None` when it is no candidate.
///
/// # Invariant
///
/// Activity is the latest of the session's creation, its last turn's end and the
/// last watch a client stated; the clock reads all three so a session shown
/// recently is not moved. A session a marked path covers, one running or waiting
/// and one a connection watches are no candidates at all, and neither is one that
/// still holds work.
fn due_instant(
    row: &SessionRow,
    after_ms: i64,
    d: &Dispatch,
    marks: &std::collections::BTreeSet<String>,
) -> Option<i64> {
    if protocol::marked_by(&row.name, marks)
        || matches!(row.status, SessionStatus::Running | SessionStatus::Wait)
    {
        return None;
    }
    if d.watching.watching(&row.name) {
        return None;
    }
    if d.store.session_held(row.id, &row.name).unwrap_or(true) {
        return None;
    }
    let last = [
        row.created_at,
        row.ended_at.unwrap_or(i64::MIN),
        row.active_at.unwrap_or(i64::MIN),
    ]
    .into_iter()
    .max()
    .unwrap_or(row.created_at);
    Some(last.saturating_add(after_ms))
}

/// Moves one session into the archive, unless what it holds changed while we looked.
///
/// # Invariant
///
/// The claim is taken first and the row re-read under it: a turn that started while
/// the gate was queued is a session that is no longer inactive. The marks are read
/// again under the gate too, so a path marked while the sweep queued still spares
/// the session; a set that cannot be read spares it as well. The archive copy
/// commits before the live rows go, in `Store::archive_session`.
async fn archive_one(d: &Dispatch, row: &SessionRow) -> bool {
    let name = row.name.as_str();
    let handle = d.sessions.peek(name);
    let _gate = match &handle {
        Some(handle) => Some(handle.claim().await),
        None => None,
    };
    let Ok(Some(fresh)) = d.store.get_session(name) else {
        return false;
    };
    let Ok(marks) = d.store.path_marks() else {
        return false;
    };
    if protocol::marked_by(name, &marks)
        || matches!(fresh.status, SessionStatus::Running | SessionStatus::Wait)
        || d.watching.watching(name)
        || d.store.session_held(fresh.id, name).unwrap_or(true)
    {
        return false;
    }
    match d.sessions.archive(name) {
        Ok(true) => {
            let forgotten = d.subscriptions.forget_session(name).await;
            // The session's skill set, PTC scratch included, is runtime: it goes.
            let leftover = crate::tools::skill_env::discard(
                &d.agent.home,
                name,
                d.agent.config.now().python.timeout,
            )
            .await;
            publish_sessions(d);
            d.agent.log_event(
                None,
                "session_archive",
                &serde_json::json!({"session": name, "subscriptions": forgotten}),
            );
            tracing::info!(session = %name, forgotten, leftover = %leftover.join("; "), "session archived");
            true
        }
        Ok(false) => false,
        Err(e) => {
            tracing::warn!(session = %name, error = %e, "could not archive session");
            false
        }
    }
}
