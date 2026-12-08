//! SPEC's `set_schedule`: commands that run at an instant, again every `days`.
//!
//! See `docs/notes/server-schedule.md`.
//!
//! # Invariant
//!
//! A job is a row and a wall-clock wait, never a countdown kept in memory: the row
//! states the next `fire_at` in epoch milliseconds, so a restart re-arms what is left
//! of the wait, and a job a stop interrupted is owed the fire it was waiting for.
//!
//! A fire has an interval, `[fire_at, fire_at + window]`, and waking inside it is what
//! earns the fire: the wait re-reads the row after every sleep, so a machine that was
//! asleep at the instant either wakes inside the interval -- and the fire runs, late --
//! or wakes outside it, and that fire is dropped.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::agent::Agent;
use crate::store::now_millis;
use crate::subscriptions::Action;

/// One whole day in milliseconds: what a job's `days` multiplies.
pub const DAY_MS: i64 = 86_400_000;

/// The word a fire's record row carries.
pub const EVENT: &str = "schedule";

/// One job: what runs, where, and when.
///
/// # Invariant
///
/// `id` is the job's own name, a path, and the table's primary key: `set_schedule` on an
/// id states that job again rather than adding a second. `session` is who owns it -- where
/// a fire runs -- and is a different fact. `fire_at` is an instant, not a delay, so a
/// restart waits whatever is left of it. `window_ms` is how long past that instant the
/// fire may still run; `None` is no bound at all, which is what a row written before
/// there was a window carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRow {
    pub id: String,
    /// The session the commands run in, which is the session that stated the job.
    pub session: String,
    /// Which statement of the job this row is: every `set_schedule` bumps it, and a wait
    /// fires only for its own.
    pub generation: i64,
    /// When the next fire is due, in milliseconds since the epoch.
    pub fire_at: i64,
    /// How far past `fire_at` this fire may still run, in milliseconds; `None` is a fire
    /// that is owed however late it is woken.
    pub window_ms: Option<i64>,
    /// The period in whole days; `0` is a job that fires once and is done.
    pub days: i64,
    /// The commands, as `{"cmds":[{"name":…,"args":{…}}, …]}`.
    pub cmds: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl ScheduleRow {
    /// The names of the commands this job runs, in the order it runs them.
    pub fn names(&self) -> Vec<String> {
        Action::from_stored(Some(&self.cmds))
            .map(|action| action.cmds.iter().map(|cmd| cmd.name.clone()).collect())
            .unwrap_or_default()
    }

    /// The row a `set_schedule` and a `ls_schedule` answer publish.
    ///
    /// # Invariant
    ///
    /// Two spellings of one instant: `fire_at` for a machine, `at` for a person. The id is
    /// a string, because a path is; `session` sits beside it and answers a different
    /// question -- who a fire runs in, not what the job is called. `window` is published
    /// beside the instant it opens, because a reader asking "is this still owed" needs both.
    pub fn to_json(&self) -> serde_json::Value {
        json!({
            "id": self.id,
            "session": self.session,
            "fire_at": self.fire_at,
            "at": crate::clock::at(self.fire_at.max(0) as u64 / 1000),
            "window": self.window_ms,
            "days": self.days,
            "cmds": self.names(),
        })
    }
}

/// Whether this fire's interval has already closed: waking now earns it only while
/// `now` is inside `[fire_at, fire_at + window]`.
///
/// # Invariant
///
/// A row with no window is never closed: it was stated by a caller that did not bound how
/// late a fire may run, so the instant it names is owed however late the machine wakes.
fn is_closed(fire_at: i64, window_ms: Option<i64>, now: i64) -> bool {
    match window_ms {
        Some(window) => now.saturating_sub(fire_at) > window,
        None => false,
    }
}

/// The first instant from `from` on whose own interval is still open at `now`.
///
/// # Invariant
///
/// Periods are counted from the instant the row states, never from the moment of waking, so
/// a machine that slept through several periods keeps the anchor it was stated with. A
/// caller passes a `from` at least one period past `fire_at`, and a job with `days > 0` has
/// a period of at least one day, so the walk forward ends.
fn next_open(row: &ScheduleRow, from: i64, now: i64) -> i64 {
    let period = row.days.saturating_mul(DAY_MS);
    let mut next = from;
    while is_closed(next, row.window_ms, now) {
        next = next.saturating_add(period);
    }
    next
}

///
/// # Invariant
///
/// The database is the registry: there is no in-memory list to keep in step with the
/// rows, because every wake re-reads its own row. A `del_schedule` is a row that is gone
/// by the time the wait ends, so no second copy of the state can disagree with it. The
/// agent is held because it is the one door that writes a record row.
pub struct Schedules {
    agent: Arc<Agent>,
}

impl Schedules {
    pub fn new(agent: Arc<Agent>) -> Arc<Self> {
        Arc::new(Self { agent })
    }

    /// States a job: writes the row and arms the wait it names.
    ///
    /// # Invariant
    ///
    /// The row is written before the wait starts: a job is durable first and fired
    /// second, so a stop between the two loses no job and arms none that never existed.
    /// Writing bumps the row's generation, which is what tells a wait already sleeping for
    /// this id that the job was stated again and its fire is another task's.
    pub fn set(
        self: &Arc<Self>,
        session: &str,
        id: &str,
        fire_at: i64,
        window_ms: Option<i64>,
        days: i64,
        action: &Action,
    ) -> Result<ScheduleRow, String> {
        let row = self
            .agent
            .store
            .set_schedule(session, id, fire_at, window_ms, days, action)
            .map_err(|e| format!("could not record the schedule: {e}"))?;
        self.arm(&row.id);
        Ok(row)
    }

    /// Arms every job a previous run left, and answers how many there were.
    ///
    /// # Invariant
    ///
    /// Called once a start, after the command layer exists: a job already overdue fires
    /// at once, and the commands it runs are the layer's, so arming before the layer
    /// would refuse the only fire the job was owed.
    pub fn arm_all(self: &Arc<Self>) -> usize {
        let rows = match self.agent.store.schedules() {
            Ok(rows) => rows,
            Err(e) => {
                tracing::warn!(error = %e, "could not read the schedules to arm");
                return 0;
            }
        };
        for row in &rows {
            self.arm(&row.id);
        }
        rows.len()
    }

    /// Starts one job's wait, in a task of its own.
    fn arm(self: &Arc<Self>, id: &str) {
        let this = Arc::clone(self);
        let id = id.to_string();
        tokio::spawn(async move { this.run(id).await });
    }

    /// Waits, fires, and waits again for as long as the row says the same thing.
    ///
    /// # Invariant
    ///
    /// No catching up. A job fires once however long its wait ran over, and the next
    /// fire is a period after the one the row named: a home that was down for a month
    /// owes one fire, not thirty -- and owes it only while that fire's interval is still
    /// open, so a wake outside it drops the fire and moves the row to the first period
    /// whose own interval is open. A wait belongs to the statement it was armed for: a
    /// `set_schedule` during the wait moves the row's generation, and this task ends
    /// there rather than firing a job another task now owns.
    async fn run(self: Arc<Self>, id: String) {
        loop {
            let Some(mut row) = self.row(&id) else { return };
            let armed = row.generation;
            // The row states a wall-clock instant, so the wait follows the wall clock: sleep
            // for the remainder, then look again. A sleep that spanned a suspend comes back
            // with wall time it did not ask for -- less if the monotonic clock paused, more
            // if the machine woke long after -- and re-reading turns either into the fire the
            // row names. The fire is late only when the machine was asleep *at* that instant,
            // never because this sleeper drifted.
            loop {
                let now = now_millis();
                if row.fire_at <= now {
                    break;
                }
                tokio::time::sleep(Duration::from_millis((row.fire_at - now) as u64)).await;
                match self.row(&id) {
                    Some(fresh) if fresh.generation == armed => row = fresh,
                    // Dropped, or stated again while this wait ran: whoever wrote it owns
                    // the next fire, and this task owes nothing.
                    _ => return,
                }
            }
            // Read again: a `del_schedule` leaves nothing to fire, and a `set_schedule`
            // leaves this wait owing nothing.
            let Some(row) = self.row(&id) else { return };
            if row.generation != armed {
                return;
            }
            let late = now_millis().saturating_sub(row.fire_at);
            if is_closed(row.fire_at, row.window_ms, now_millis()) {
                if !self.drop_fire(&row).await {
                    return;
                }
                continue;
            }
            if late > 1_000 {
                tracing::warn!(
                    schedule = %id,
                    late_ms = late,
                    "firing a schedule late: the machine was asleep or the server was down at that \
                     instant, and this fire's interval was still open. The next fire keeps the \
                     row's instant, not this moment."
                );
            }
            if !self.fire(&row).await {
                return;
            }
            if row.days == 0 {
                if let Err(e) = self.agent.store.retire_schedule(&id, armed) {
                    tracing::warn!(schedule = %id, error = %e, "could not retire a one-shot schedule");
                }
                return;
            }
            let period = row.days.saturating_mul(DAY_MS);
            // The instant the row states, never the moment this fire happened: a fire that
            // ran late must not move the schedule it belongs to. Walk forward by whole
            // periods, so an outage owes one fire now and the next one still lands on the
            // old anchor, and a period whose own interval has closed is skipped rather than
            // fired the moment the walk reaches it.
            let next = next_open(&row, row.fire_at.saturating_add(period), now_millis());
            match self.agent.store.set_schedule_fire_at(&id, armed, next) {
                Ok(true) => {}
                // The row was stated again or dropped while this fire ran: whoever wrote
                // it owns the next fire, and this task is done.
                Ok(false) => return,
                Err(e) => {
                    tracing::warn!(schedule = %id, error = %e, "could not arm the next fire");
                    return;
                }
            }
        }
    }

    /// Drops one fire whose interval closed before the machine woke, and answers whether
    /// the job can still fire.
    ///
    /// # Invariant
    ///
    /// Nothing runs, and no row is left claiming a fire that did not happen: a one-shot
    /// goes, and a repeating job moves to the first period whose own interval is still open.
    /// The move names the generation it was armed for, so a job stated again while the
    /// machine slept is the new statement's to fire and this task ends.
    async fn drop_fire(&self, row: &ScheduleRow) -> bool {
        tracing::warn!(
            schedule = %row.id,
            late_ms = now_millis().saturating_sub(row.fire_at),
            window_ms = ?row.window_ms,
            "dropping a schedule fire: the machine woke outside its interval, so nothing ran"
        );
        if row.days == 0 {
            if let Err(e) = self.agent.store.retire_schedule(&row.id, row.generation) {
                tracing::warn!(schedule = %row.id, error = %e, "could not retire a one-shot schedule");
            }
            return false;
        }
        let period = row.days.saturating_mul(DAY_MS);
        let next = next_open(row, row.fire_at.saturating_add(period), now_millis());
        match self
            .agent
            .store
            .set_schedule_fire_at(&row.id, row.generation, next)
        {
            Ok(true) => true,
            // The row was stated again or dropped while the machine slept: whoever wrote
            // it owns the next fire, and this task is done.
            Ok(false) => false,
            Err(e) => {
                tracing::warn!(schedule = %row.id, error = %e, "could not arm the next fire");
                false
            }
        }
    }

    /// Runs one fire's commands, and answers whether the job can still fire.
    ///
    /// # Invariant
    ///
    /// The commands run in the session that stated the job, in order, stopping at the
    /// first refusal -- the rule SPEC gives `subscribe`, through the same door. A job
    /// whose session is gone has nobody to run in, so it goes and the log says why.
    async fn fire(&self, row: &ScheduleRow) -> bool {
        let session = match self.agent.store.get_session(&row.session) {
            Ok(Some(session)) => session,
            Ok(None) => {
                tracing::warn!(
                    schedule = %row.id, session = %row.session,
                    "dropping a schedule whose session is gone"
                );
                let _ = self.agent.store.delete_schedule(&row.id);
                return false;
            }
            Err(e) => {
                // A row that cannot be read now is not a job to drop: it stays, and the
                // next start arms it again.
                tracing::warn!(schedule = %row.id, error = %e, "could not read a schedule's session");
                return false;
            }
        };
        let Some(action) = Action::from_stored(Some(&row.cmds)) else {
            tracing::warn!(
                schedule = %row.id, cmds = %row.cmds,
                "dropping a schedule whose commands cannot be read"
            );
            let _ = self.agent.store.delete_schedule(&row.id);
            return false;
        };
        // What a command's string arguments may name: the fire has no event, so the two
        // fields every event has stand for it.
        let referent = json!({"name": EVENT, "session": row.session});
        let names: Vec<&str> = action.cmds.iter().map(|cmd| cmd.name.as_str()).collect();
        let (ok, output, ran) = action.run_in(&row.session, &referent).await;
        self.agent.log_event(
            Some(session.id),
            EVENT,
            &json!({
                "schedule": row.id,
                "session": row.session,
                "cmds": names,
                "ran": ran,
                "ok": ok,
                "output": output,
            }),
        );
        true
    }

    /// One job's row, when it is still there.
    fn row(&self, id: &str) -> Option<ScheduleRow> {
        match self.agent.store.schedule(id) {
            Ok(row) => row,
            Err(e) => {
                tracing::warn!(schedule = %id, error = %e, "could not read a schedule");
                None
            }
        }
    }
}
