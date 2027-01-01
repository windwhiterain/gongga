//! SPEC's `active_quota` rows: what the providers asked recently still allow.
//!
//! See `docs/notes/server-quota.md`.

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use protocol::Quota;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::bus::EventBus;

/// How long one provider's own reader may take before the row says it timed out.
///
/// # Invariant
///
/// A hang guard, not a budget: the script is bounded so a dead endpoint cannot
/// keep a child process alive for the life of the server. The reader's own
/// `--timeout` is shorter (`reader_budget`), so a slow endpoint reports its
/// reason before this guard kills it.
const READER_TIMEOUT: Duration = Duration::from_secs(10);

/// A reader's own `--timeout`: nine tenths of `READER_TIMEOUT`.
///
/// # Invariant
///
/// Derived from `READER_TIMEOUT`, never set beside it, so the two cannot drift.
/// It has to expire inside the guard, or a slow endpoint is filed as this
/// server's silence instead of the reader's reason; the share kept back covers
/// the launch (~0.12 s) and printing that reason. `contract.py` spends its own
/// headroom inside this budget, so a wider share is a wider wait per attempt.
fn reader_budget() -> Duration {
    READER_TIMEOUT * 9 / 10
}

/// How long past a stated reset instant a request waits before it is sent again.
///
/// # Invariant
///
/// The provider's clock and this one are not the same clock, so a window that
/// resets exactly when its stamp says is asked again a moment later rather than
/// a moment before.
const RESET_SLACK: Duration = Duration::from_secs(5);

/// Every provider's newest reading, the order they were asked in, and what each
/// endpoint last said.
struct Last {
    /// Every provider's newest reading, by roster id.
    ///
    /// # Invariant
    ///
    /// Kept per provider because SPEC's block is several providers at once, and
    /// because a choice between providers -- which flash model a monitor turn runs
    /// on -- is a comparison that one reading says nothing about. In memory only: a
    /// reading is a measurement of a moment, not a fact about a home.
    by_provider: std::collections::HashMap<String, Quota>,
    /// The ordinal of the last request sent to each provider, by roster id, and
    /// the number the next request takes.
    ///
    /// # Invariant
    ///
    /// One sequence for every provider: "asked most recently" is a comparison
    /// between providers, so their numbers have to come from the same count. In
    /// memory only, for the same reason a reading is.
    requested: std::collections::HashMap<String, u64>,
    next_request: u64,
    /// Every endpoint's last answer, by `<provider>/<query id>`.
    ///
    /// # Invariant
    ///
    /// Keyed by the endpoint, never by the provider: the interval is a statement
    /// about one endpoint, and a provider with three readers would otherwise have
    /// whichever answered first decide for the other two.
    answered: std::collections::HashMap<String, Answered>,
    /// The providers with a read in flight: a step end inside a slow read starts
    /// no second child for that provider.
    in_flight: std::collections::HashSet<String>,
    /// Invariant: one wake per distinct reason, never one per step.
    /// See `docs/notes/server-monitor.md`.
    announced: std::collections::HashMap<String, String>,
}

/// One endpoint's last answer, and when it was given.
struct Answered {
    at: Instant,
    answer: Answer,
}

/// What asking one endpoint gave.
#[derive(Clone)]
enum Answer {
    /// A reading, already filed under SPEC's labels.
    Reading(Quota),
    /// What went wrong, in the reader's own words; `run` prefixes the query's id.
    Failed(String),
}

fn state() -> &'static Mutex<Last> {
    static LAST: OnceLock<Mutex<Last>> = OnceLock::new();
    LAST.get_or_init(|| {
        Mutex::new(Last {
            by_provider: std::collections::HashMap::new(),
            requested: std::collections::HashMap::new(),
            next_request: 0,
            answered: std::collections::HashMap::new(),
            in_flight: std::collections::HashSet::new(),
            announced: std::collections::HashMap::new(),
        })
    })
}

/// Every provider read in this run, the one asked most recently first: what a
/// window that has just attached is told.
///
/// # Invariant
///
/// Ordered by the request, never by the arrival: a slow endpoint's answer does not
/// make its provider the one that was asked last. The greeting replays these one
/// event at a time, so a window attaching between two steps holds the same block a
/// long-lived one does.
pub fn readings() -> Vec<Quota> {
    let Ok(state) = state().lock() else {
        return Vec::new();
    };
    let mut readings: Vec<Quota> = state.by_provider.values().cloned().collect();
    // Newest request first; the roster id breaks ties, so two rows stamped
    // alike never swap places between frames.
    readings.sort_by(|a, b| {
        b.request
            .cmp(&a.request)
            .then_with(|| a.provider.cmp(&b.provider))
    });
    readings
}

/// Records that a request has just gone to `provider`.
///
/// # Invariant
///
/// Called where the request is made, never where its answer is filed: SPEC orders
/// the rows by the last request, and a step that took a minute is still a step that
/// has been waiting since it started.
pub fn note_request(provider: &str) {
    if let Ok(mut state) = state().lock() {
        state.next_request = state.next_request.saturating_add(1);
        let ordinal = state.next_request;
        state.requested.insert(provider.to_string(), ordinal);
    }
}

/// The ordinal of the last request sent to `provider`; 0 for one never asked.
fn requested(provider: &str) -> u64 {
    state()
        .lock()
        .ok()
        .and_then(|state| state.requested.get(provider).copied())
        .unwrap_or(0)
}

/// The event a provider's unreadable allowance is logged as, for the monitor.
pub const EVENT: &str = "quota";

/// Reads `provider`'s allowance and publishes it, at a step's end: one row of
/// SPEC's block.
///
/// # Invariant
///
/// Never on the turn's path: the read is a network call through a child process,
/// so it is spawned and the step goes on. An endpoint that answered less than
/// `interval` ago is not asked again -- the kept answer is published -- so a turn
/// of many steps costs one request per endpoint, not one per step. See
/// `docs/notes/server-quota.md`.
pub fn publish(
    bus: EventBus,
    store: crate::store::Store,
    provider: Option<String>,
    interval: Duration,
    shutdown: CancellationToken,
) {
    let Some(provider) = provider else {
        return;
    };
    {
        let Ok(mut guard) = state().lock() else {
            return;
        };
        if !guard.in_flight.insert(provider.clone()) {
            return;
        }
    }
    tokio::spawn(async move {
        // A read the stop abandons is no answer: nothing is reported, announced or kept.
        let mut reading = tokio::select! {
            biased;
            _ = shutdown.cancelled() => None,
            reading = read(&provider, interval, &shutdown) => reading,
        };
        // Read again: a read that finished before the stop is no answer once it is.
        if shutdown.is_cancelled() {
            reading = None;
        }
        // This row's place in SPEC's order: when the provider was last asked, not
        // when it answered.
        if let Some(reading) = reading.as_mut() {
            reading.request = requested(&provider);
        }
        // A note with no numbers: see `docs/notes/server-monitor.md`.
        if let Some(failed) = &reading
            && let Some(note) = &failed.note
            && failed.month_percent.is_none()
            && failed.week_percent.is_none()
            && failed.five_hour_percent.is_none()
            && failed.credit.is_none()
            && failed.money.is_none()
        {
            let fresh = match state().lock() {
                Ok(mut state) => {
                    let fresh = state.announced.get(&provider) != Some(note);
                    if fresh {
                        state.announced.insert(provider.clone(), note.clone());
                    }
                    fresh
                }
                Err(_) => false,
            };
            if fresh {
                let _ = store.append_event_row(
                    None,
                    EVENT,
                    &serde_json::json!({"provider": provider, "note": note}),
                );
            }
        }
        if let Ok(mut state) = state().lock() {
            state.in_flight.remove(&provider);
            if let Some(reading) = &reading {
                state
                    .by_provider
                    .insert(reading.provider.clone(), reading.clone());
            }
        }
        if let Some(reading) = reading {
            bus.publish(protocol::Event::Quota(reading));
        }
    });
}

/// One provider's allowance, or `None` when it publishes no reader at all.
pub async fn read(provider: &str, interval: Duration, stop: &CancellationToken) -> Option<Quota> {
    read_in(
        &crate::providers::roster(),
        provider,
        interpreter(),
        interval,
        stop,
    )
    .await
}

/// The same, against a roster the caller hands in: what a test drives.
pub async fn read_in(
    catalog: &crate::providers::Catalog,
    provider: &str,
    program: Option<PathBuf>,
    interval: Duration,
    stop: &CancellationToken,
) -> Option<Quota> {
    let access = catalog.quota_of(provider)?;
    run(&access, program, interval, stop).await
}

/// The uv runner, found once.
fn interpreter() -> Option<PathBuf> {
    static PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();
    PROGRAM.get_or_init(crate::config::detect_uv).clone()
}

/// Tries each query in the roster's order and returns the first that reads.
///
/// # Invariant
///
/// File order is the preference order: the first answer is the one shown; every
/// failed query is reported, in roster order, only when every one failed. A
/// query answered within `interval` is not asked again. `stop` is read after
/// each await: the runtime tears down only after it, so the teardown's
/// "task was cancelled" arrives with the stop already set, and is no answer.
pub async fn run(
    access: &crate::providers::QuotaAccess,
    program: Option<PathBuf>,
    interval: Duration,
    stop: &CancellationToken,
) -> Option<Quota> {
    let readable: Vec<&crate::providers::QuotaQuery> = access
        .queries
        .iter()
        .filter(|q| q.script.is_some())
        .collect();
    if readable.is_empty() {
        return None;
    }
    let Some(program) = program.as_ref() else {
        return Some(Quota {
            provider: access.provider.clone(),
            note: Some("no Python to run the quota script with".to_string()),
            ..Quota::default()
        });
    };
    let mut failures: Vec<String> = Vec::new();
    for query in readable {
        let script = query.script.as_ref()?;
        let endpoint = format!("{}/{}", access.provider, query.id);
        if stop.is_cancelled() {
            return None;
        }
        let answer = match kept(&endpoint, interval) {
            Some(answer) => answer,
            None => {
                let answer = ask_endpoint(
                    &access.provider,
                    program,
                    script,
                    query,
                    access.key.as_deref(),
                )
                .await;
                // The stop takes the reader's child: read it again after the await.
                if stop.is_cancelled() {
                    return None;
                }
                remember(&endpoint, &answer);
                answer
            }
        };
        match answer {
            Answer::Reading(reading) => return Some(reading),
            Answer::Failed(e) => failures.push(format!("{}: {e}", query.id)),
        }
    }
    if stop.is_cancelled() {
        return None;
    }
    Some(Quota {
        provider: access.provider.clone(),
        note: Some(failures.join("; ")),
        ..Quota::default()
    })
}

/// Asks one endpoint and files what came back as one of the two things it can be.
async fn ask_endpoint(
    provider: &str,
    program: &PathBuf,
    script: &PathBuf,
    query: &crate::providers::QuotaQuery,
    key: Option<&str>,
) -> Answer {
    match ask(program, script, query, key).await {
        Ok(text) => match parse(&text) {
            Ok(reading) => Answer::Reading(reading.of(provider, &query.unit)),
            Err(e) => Answer::Failed(e),
        },
        Err(e) => Answer::Failed(e),
    }
}

/// What this endpoint last said, when that is younger than `interval`.
///
/// # Invariant
///
/// A failure is kept exactly like a reading, and for the same reason: an endpoint
/// that just answered 429 or timed out must not be asked again at the next step's
/// end, which is what a rate limit is for.
fn kept(endpoint: &str, interval: Duration) -> Option<Answer> {
    let state = state().lock().ok()?;
    let answered = state.answered.get(endpoint)?;
    // Saturating rather than `elapsed`: a monotonic clock that stepped back is not
    // a reason to panic on the turn's path.
    (Instant::now().saturating_duration_since(answered.at) < interval)
        .then(|| answered.answer.clone())
}

/// Files one endpoint's answer, stamped with the moment it arrived.
fn remember(endpoint: &str, answer: &Answer) {
    if let Ok(mut state) = state().lock() {
        state.answered.insert(
            endpoint.to_string(),
            Answered {
                at: Instant::now(),
                answer: answer.clone(),
            },
        );
    }
}

/// Runs one reader and returns the line it printed.
async fn ask(
    program: &PathBuf,
    script: &PathBuf,
    query: &crate::providers::QuotaQuery,
    key: Option<&str>,
) -> Result<String, String> {
    let mut command = tokio::process::Command::new(program);
    command
        .args(crate::config::uv_python_args())
        .arg(script)
        .arg("--timeout")
        .arg(reader_budget().as_secs_f64().to_string())
        .kill_on_drop(true);
    // The key goes in the environment, which is where the script looks: argv is
    // readable by every process on the machine.
    if let (Some(name), Some(key)) = (&query.script_env, key) {
        command.env(name, key);
    }
    command.stdin(std::process::Stdio::null());
    let child = command.output();
    let out = match tokio::time::timeout(READER_TIMEOUT, child).await {
        Ok(Ok(out)) => out,
        Ok(Err(e)) => return Err(format!("cannot run the reader: {e}")),
        Err(_) => return Err("the reader did not answer in time".to_string()),
    };
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if said.is_empty() {
            format!("the reader exited {}", out.status)
        } else {
            said
        });
    }
    Ok(stdout)
}

/// One reading as the roster's scripts print it.
///
/// # Invariant
///
/// Kept as the script's own numbers and names: which window is "month" and which
/// is "5h" is the mapping's business, never the reading's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    pub remaining: Option<f64>,
    pub windows: Vec<Window>,
    pub detail: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    pub name: String,
    pub remaining: f64,
    /// The window's size, when the provider states one; unscored otherwise.
    pub capacity: Option<f64>,
    /// The window's reset in the reader's ISO 8601 spelling. Month, week, and 5h windows reset at different times.
    pub resets_at: Option<String>,
}

/// Reads the JSON a reader printed.
///
/// # Invariant
///
/// The line a reader ends with is the reading, so anything it said before it --
/// a warning, a progress note -- is not the answer. The whole text is tried first,
/// because a reading pretty-printed over several lines is still one reading.
pub fn parse(text: &str) -> Result<Reading, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("the reader printed nothing".to_string());
    }
    let line = trimmed.lines().next_back().unwrap_or(trimmed);
    let value: Value = serde_json::from_str(trimmed)
        .or_else(|_| serde_json::from_str(line))
        .map_err(|e| format!("the reading is not JSON: {e}"))?;
    let number = |v: Option<&Value>| v.and_then(Value::as_f64).filter(|n| n.is_finite());
    let windows = value
        .get("windows")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|w| {
                    Some(Window {
                        name: w.get("name")?.as_str()?.to_string(),
                        remaining: number(w.get("remaining"))?,
                        capacity: number(w.get("capacity")),
                        resets_at: w
                            .get("resets_at")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Reading {
        remaining: number(value.get("remaining")),
        windows,
        detail: value
            .get("detail")
            .and_then(Value::as_str)
            .map(str::to_string),
        error: value
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// Which of SPEC's three windows a provider's own name means.
///
/// # Invariant
///
/// An unknown name is not guessed at: a provider inventing a fourth period leaves
/// that number out rather than filing it under a window it is not.
pub fn window_of(name: &str) -> Option<WindowName> {
    let name = name.to_ascii_lowercase();
    if name.contains("month") {
        return Some(WindowName::Month);
    }
    if name.contains("week") || name.contains("7d") || name.contains("seven") {
        return Some(WindowName::Week);
    }
    if name.contains("5h")
        || name.contains("five")
        || name.contains("hour")
        || name.contains("current")
        || name.contains("rolling")
        || name.contains("session")
    {
        return Some(WindowName::FiveHour);
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowName {
    Month,
    Week,
    FiveHour,
}

impl Reading {
    /// The reading as SPEC's row spells it, with `unit` saying what the numbers are.
    pub fn of(&self, provider: &str, unit: &str) -> Quota {
        let mut quota = Quota {
            provider: provider.to_string(),
            currency: currency_of(unit).unwrap_or("¥").to_string(),
            note: self.error.clone(),
            ..Quota::default()
        };
        for window in &self.windows {
            let resets_at = match window_of(&window.name) {
                Some(WindowName::Month) => Some(&mut quota.month_resets_at),
                Some(WindowName::Week) => Some(&mut quota.week_resets_at),
                Some(WindowName::FiveHour) => Some(&mut quota.five_hour_resets_at),
                None => None,
            };
            if let (Some(slot), Some(when)) = (resets_at, &window.resets_at) {
                *slot = Some(when.clone());
            }
            let share = match window.capacity {
                // A stated ceiling is a share of it; SPEC's `n%`.
                Some(capacity) if capacity > 0.0 => {
                    Some((window.remaining / capacity * 100.0).clamp(0.0, 100.0))
                }
                // Stated without one: a count of what is left, which is `credit n`.
                _ => {
                    quota.credit.get_or_insert(window.remaining);
                    continue;
                }
            };
            match window_of(&window.name) {
                Some(WindowName::Month) => quota.month_percent = share,
                Some(WindowName::Week) => quota.week_percent = share,
                Some(WindowName::FiveHour) => quota.five_hour_percent = share,
                None => {}
            }
        }
        // A wallet has no windows, so its number is the balance: a plan's shares
        // already say which window is tight.
        if self.windows.is_empty() && currency_of(unit).is_some() {
            quota.money = self.remaining;
        }
        quota
    }
}

/// The symbol of a `<currency>-left` unit, which is what makes a reading money.
fn currency_of(unit: &str) -> Option<&'static str> {
    match unit.split('-').next()? {
        "cny" | "rmb" => Some("¥"),
        "usd" => Some("$"),
        _ => None,
    }
}

/// When a request refused for a spent allowance may be sent again, from the
/// provider's own reading.
///
/// # Invariant
///
/// Only a spent window counts: a window with room left states when that room is
/// replaced, not when the refusal ends. Every spent window has to come back, so
/// the latest of their instants is the one to wait for.
///
/// See `docs/notes/server-quota.md`.
pub fn spent_reset(quota: &Quota) -> Option<Duration> {
    let windows = [
        (quota.month_percent, quota.month_resets_at.as_deref()),
        (quota.week_percent, quota.week_resets_at.as_deref()),
        (
            quota.five_hour_percent,
            quota.five_hour_resets_at.as_deref(),
        ),
    ];
    let mut latest: Option<Duration> = None;
    for (percent, stamp) in windows {
        if !percent.is_some_and(|left| left <= 0.0) {
            continue;
        }
        let Some(ahead) = stamp.and_then(reset_after) else {
            continue;
        };
        latest = Some(latest.map_or(ahead, |kept| kept.max(ahead)));
    }
    latest
}

/// Whether the reading says there is allowance to spend right now.
///
/// # Invariant
///
/// A wallet with money in it, a credit count above zero, or any window with a
/// share left: one of them being spendable is enough, because a provider refuses
/// only on the one it counts the request against. See `docs/notes/server-quota.md`.
pub fn has_balance(quota: &Quota) -> bool {
    let spendable = |left: Option<f64>| left.is_some_and(|left| left > 0.0);
    spendable(quota.month_percent)
        || spendable(quota.week_percent)
        || spendable(quota.five_hour_percent)
        || spendable(quota.credit)
        || spendable(quota.money)
}

/// How long until the instant `stamp` names, when that instant is still ahead.
///
/// # Invariant
///
/// A stamp this cannot read, and one naming a moment that has passed, are both
/// `None`: the answer decides how long a request waits, so a guess is a request
/// that waits for the wrong thing. A passed instant is not a zero wait either --
/// a reader repeating the instant of a reset that already happened would
/// otherwise turn the wait into a loop that never sleeps.
fn reset_after(stamp: &str) -> Option<Duration> {
    let at = epoch_seconds(stamp)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let ahead = at.checked_sub(i64::try_from(now).ok()?)?;
    if ahead <= 0 {
        return None;
    }
    Duration::from_secs(u64::try_from(ahead).ok()?).checked_add(RESET_SLACK)
}

/// The epoch second an ISO 8601 stamp names: `2026-12-11T07:34:00.000Z`,
/// `2026-12-11 15:34:00+08:00`.
///
/// # Invariant
///
/// An offset is required. A stamp that names a wall clock and no zone names no
/// instant, and reading it as UTC would be this server inventing one.
fn epoch_seconds(stamp: &str) -> Option<i64> {
    let text = stamp.trim();
    let bytes = text.as_bytes();
    let field = |start: usize, end: usize| -> Option<i64> {
        let digits = text.get(start..end)?;
        if !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse().ok()
    };
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let (year, month, day) = (field(0, 4)?, field(5, 7)?, field(8, 10)?);
    let (hour, minute, second) = (field(11, 13)?, field(14, 16)?, field(17, 19)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    // Fractional seconds say nothing about when a window comes back.
    let mut rest = text.get(19..)?;
    if let Some(fraction) = rest.strip_prefix('.') {
        rest = fraction.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let offset = offset_seconds(rest)?;
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second - offset)
}

/// The seconds an offset spelled `Z`, `+08:00` or `+0800` adds to UTC.
fn offset_seconds(rest: &str) -> Option<i64> {
    if rest.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    let sign = match rest.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let body = rest.get(1..)?;
    let (hours, minutes) = match body.len() {
        5 if body.as_bytes().get(2) == Some(&b':') => (body.get(..2)?, body.get(3..)?),
        4 => (body.get(..2)?, body.get(2..)?),
        _ => return None,
    };
    let digits = |text: &str| -> Option<i64> {
        text.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| text.parse().ok())
            .flatten()
    };
    let (hours, minutes) = (digits(hours)?, digits(minutes)?);
    if hours > 23 || minutes > 59 {
        return None;
    }
    Some(sign * (hours * 3_600 + minutes * 60))
}

/// The day count from 1970-01-01: Howard Hinnant's `days_from_civil`, the inverse
/// of `clock::civil`.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}
