//! SPEC's monitor: the sessions the harness hands a report to.
//!
//! See `docs/notes/server-monitor.md`.
//!
//! # Invariant
//!
//! A monitor is an ordinary session. No name is reserved, and no failure switches
//! it: what it runs on is what its own row says. The one exception is creation —
//! the model there comes from `model_pool`, drawn once for the tier the kind states
//! — and after that nothing re-draws it. A monitor that fails is a session in
//! `error`, drawn like any other.

use std::path::Path;
use std::sync::Arc;

use protocol::LogLevel;
use serde_json::json;

use crate::commands::Dispatch;
use crate::store::{Failure, Retry};

/// One kind of monitor: the session a report of it is given, and the skill that
/// session's standing knowledge comes from.
///
/// # Invariant
///
/// One shape for every kind, so how a report reaches a session is one
/// implementation and not one per kind. Kinds differ only in what they watch and
/// what a report says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind {
    /// The session a report of this kind is given.
    pub session: &'static str,
    /// The skill the report references: its words ride the prompt's prefix.
    pub skill: &'static str,
    /// The tier `model_pool` draws this monitor's model from, once, at creation.
    /// See `docs/notes/server-monitor.md`.
    pub model_tier: &'static str,
}

/// A session stopped because a provider refused, or stopped answering, its request.
///
/// # Invariant
///
/// This is the only error kind: SPEC's monitor watches the machine's providers, so
/// a session that broke for any other reason is not handed to it. What it is told
/// to reach is the `providers` skill -- the roster, the keys, the quota scripts and
/// how to prove which of them is wrong.
pub const PROVIDERS: Kind = Kind {
    session: "@monitor/providers",
    skill: "providers",
    model_tier: "flash",
};

/// This device ran out of room.
pub const DISK: Kind = Kind {
    session: "@monitor/disk",
    skill: "clean-disk",
    model_tier: "flash",
};

/// How many rows of the failing transcript a report opens with.
const CONTEXT_ROWS: i64 = 20;

/// The event the disk kind has already handed over.
const DISK_EVENT_CURSOR: &str = "disk.event";

/// The quota event already handed over.
const QUOTA_EVENT_CURSOR: &str = "quota.event";

/// What a report is about, in one line: the monitor reads the same skill either way.
const SESSION_WHAT: &str = "A gongga session stopped because a provider would not serve it";
const RETRY_WHAT: &str = "A gongga session is retrying because a provider would not serve it";
const RETRY_NOTE: &str = "The session is still running. Do not interrupt it, cancel the server, or change its model; diagnose the provider transport and fix only its cause.";
const QUOTA_WHAT: &str = "This machine could not read a provider's allowance";

/// Hands every unwatched trigger to the monitor of its kind.
///
/// # Invariant
///
/// The store is the truth, not the bus: a turn that ended while this process was not
/// running is in `sessions.status`, and its event in the log. Called at start-up and
/// on the tick that wakes inboxes, so neither order loses a report.
pub async fn sweep(d: &Arc<Dispatch>, home: &Path) {
    if d.shutting_down.load(std::sync::atomic::Ordering::SeqCst) || d.shutdown.is_cancelled() {
        return;
    }
    sweep_errors(d, home).await;
    sweep_retries(d, home).await;
    sweep_quota(d, home).await;
    sweep_disk(d, home).await;
}

/// Every session in `error` that a report is still owed to.
async fn sweep_errors(d: &Arc<Dispatch>, home: &Path) {
    let Ok(failures) = d.store.failures() else {
        return;
    };
    for failure in failures {
        // Reported already: the handed-over row is the whole record of that.
        if failure.last_index <= failure.monitor_index {
            continue;
        }
        // Never told about its own failure: the turn it just failed *was* a
        // report, so another would be the same one forever.
        if failure.name == PROVIDERS.session {
            continue;
        }
        report_failure(d, home, &failure).await;
    }
}

/// One failure: give it to `PROVIDERS`'s session.
async fn report_failure(d: &Arc<Dispatch>, home: &Path, failure: &Failure) {
    report_session(
        d,
        failure,
        "handed a failure to the monitor",
        |mine| report(d, home, failure, mine),
        || {
            let _ = d.store.mark_monitored(failure.id, failure.last_index);
        },
    )
    .await;
}

/// One retry: give it to `PROVIDERS`'s session without ending the session's turn.
async fn report_retry(d: &Arc<Dispatch>, home: &Path, retry: &Retry) {
    let key = retry_key(retry.failure.id);
    report_session(
        d,
        &retry.failure,
        "handed a retrying request to the monitor",
        |mine| retry_report(d, home, &retry.failure, mine),
        || {
            let _ = d.store.set_monitor_value(&key, retry.event_id);
        },
    )
    .await;
}

async fn report_session<F, R>(
    d: &Arc<Dispatch>,
    failure: &Failure,
    action: &str,
    write: F,
    mut record: R,
) where
    F: FnOnce(&str) -> anyhow::Result<String>,
    R: FnMut(),
{
    let handed = hand_over(d, PROVIDERS, write).await;
    match handed {
        Handed::Accepted => {
            tracing::info!(session = %failure.name, "{action}");
            // After, not before: a crash between the two repeats a report, which is
            // recoverable, where the other order loses one.
            record();
        }
        Handed::Failed(why) => {
            // Waiting changes nothing here, so it is said once and recorded as
            // delivered rather than again on every tick.
            d.bus.publish(protocol::Event::Log {
                index: None,
                level: LogLevel::Error,
                message: why,
                session: None,
            });
            record();
        }
        Handed::Refused(why) => {
            tracing::warn!(session = %failure.name, why, "the monitor did not take the report");
        }
    }
}

/// Every running session whose latest provider attempt is still failing.
async fn sweep_retries(d: &Arc<Dispatch>, home: &Path) {
    let Ok(retries) = d.store.retrying() else {
        return;
    };
    for retry in retries {
        if retry.failure.name == PROVIDERS.session {
            continue;
        }
        if retry_reported(d, &retry) {
            continue;
        }
        report_retry(d, home, &retry).await;
    }
}

fn retry_key(session_id: i64) -> String {
    format!("provider_retry.{session_id}")
}

/// Whether this request episode already woke the monitor.
///
/// # Invariant
///
/// The stored event id names the report's episode. Comparing its `turn` and `step`
/// means every retry in one request is one report, while a later request in the same
/// session is still news. A missing event is reported again rather than hidden.
fn retry_reported(d: &Dispatch, retry: &Retry) -> bool {
    let Ok(reported) = d.store.monitor_value(&retry_key(retry.failure.id)) else {
        return false;
    };
    if reported == 0 {
        return false;
    }
    let Ok(Some(event)) = d.store.event(reported) else {
        return false;
    };
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(&event.payload) else {
        return false;
    };
    payload.get("turn").and_then(serde_json::Value::as_i64) == Some(retry.turn)
        && payload.get("step").and_then(serde_json::Value::as_i64) == Some(retry.step)
}

/// Every allowance this machine could not read and no monitor has been told about.
///
/// # Invariant
///
/// One wake per event row, and the row is the whole memory: the cursor is what this
/// server has handed over, so a restart reads the event log rather than asking the
/// provider again. The event is written once per distinct reason (`quota::publish`),
/// so a provider that keeps failing is one wake and not one per step.
async fn sweep_quota(d: &Arc<Dispatch>, home: &Path) {
    let cursor = d.store.monitor_value(QUOTA_EVENT_CURSOR).unwrap_or(0);
    let Ok(rows) = d
        .store
        .events_after(cursor, Some(crate::quota::EVENT), None, 8)
    else {
        return;
    };
    for row in rows {
        give_quota(d, home, &row).await;
    }
}

/// Hands one unreadable allowance to the monitor, and records what came of it.
async fn give_quota(d: &Arc<Dispatch>, home: &Path, row: &crate::store::EventRow) {
    let payload = row.payload.clone();
    match hand_over(d, PROVIDERS, move |mine| {
        Ok(quota_report(home, &payload, mine))
    })
    .await
    {
        Handed::Accepted => {
            tracing::info!(
                event = row.id,
                "handed an unreadable allowance to the monitor"
            );
            let _ = d.store.set_monitor_value(QUOTA_EVENT_CURSOR, row.id);
        }
        Handed::Failed(why) => {
            d.bus.publish(protocol::Event::Log {
                index: None,
                level: LogLevel::Error,
                message: why,
                session: None,
            });
            let _ = d.store.set_monitor_value(QUOTA_EVENT_CURSOR, row.id);
        }
        Handed::Refused(why) => {
            tracing::warn!(
                event = row.id,
                why,
                "the monitor did not take the quota report"
            );
        }
    }
}

/// The report for one `crate::quota::EVENT`; the prompt carries the rules.
fn quota_report(home: &Path, payload: &str, mine: &str) -> String {
    let facts: serde_json::Value = serde_json::from_str(payload).unwrap_or(serde_json::Value::Null);
    let text = |key: &str| {
        facts
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let provider = text("provider");
    crate::prompts::shared().render(
        crate::prompts::MONITOR_PROVIDERS,
        &[
            ("what", QUOTA_WHAT),
            ("session", &format!("quota:{provider}")),
            ("model", &provider),
            (
                "rows",
                "(no transcript: nothing ran, the allowance could not be read)",
            ),
            ("build", &protocol::version_line()),
            ("home", &home.display().to_string()),
            ("pid", &std::process::id().to_string()),
            (
                "cwd",
                &std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            ("mine", mine),
            (
                "noted",
                &format!("\nWhat the reader said:\n\n{}\n", text("note")),
            ),
        ],
    )
}

/// Every disk event no monitor has been told about yet.
///
/// # Invariant
///
/// One wake per event row, and the row is the whole memory: the room was read once
/// for it, and a restart reads the event log rather than the disk.
async fn sweep_disk(d: &Arc<Dispatch>, home: &Path) {
    let cursor = d.store.monitor_value(DISK_EVENT_CURSOR).unwrap_or(0);
    let Ok(rows) = d
        .store
        .events_after(cursor, Some(crate::disk::EVENT), None, 8)
    else {
        return;
    };
    for row in rows {
        give_disk(d, home, &row).await;
    }
}

/// Hands one disk event to the monitor, and records what came of it.
async fn give_disk(d: &Arc<Dispatch>, home: &Path, row: &crate::store::EventRow) {
    let payload = row.payload.clone();
    match hand_over(d, DISK, move |_| Ok(disk_report(home, &payload))).await {
        Handed::Accepted => {
            tracing::info!(event = row.id, "handed the disk's last room to the monitor");
            let _ = d.store.set_monitor_value(DISK_EVENT_CURSOR, row.id);
        }
        Handed::Failed(why) => {
            d.bus.publish(protocol::Event::Log {
                index: None,
                level: LogLevel::Error,
                message: why,
                session: None,
            });
            let _ = d.store.set_monitor_value(DISK_EVENT_CURSOR, row.id);
        }
        Handed::Refused(why) => {
            tracing::warn!(
                event = row.id,
                why,
                "the monitor did not take the disk report"
            );
        }
    }
}

/// What one handover did.
enum Handed {
    /// The session took it; the caller records that.
    Accepted,
    /// It never will: no session could be made, or no report written.
    Failed(String),
    /// Not now: the session would not take it. The next sweep asks again.
    Refused(String),
}

/// Gives `kind`'s session the report `write` produces, making the session first
/// when it has none.
///
/// # Invariant
///
/// One path for every kind, and it is `commands::deliver`: the queue gate,
/// `@skill(...)` expansion, the tools and the window's rendering are reused rather
/// than re-implemented. `write` is handed the model the session runs on, so a
/// report can say what its own turn runs on after a person configured it.
async fn hand_over<F>(d: &Dispatch, kind: Kind, write: F) -> Handed
where
    F: FnOnce(&str) -> anyhow::Result<String>,
{
    let mine = match ensure(d, kind).await {
        Ok(model) => model,
        Err(why) => return Handed::Failed(why),
    };
    let report = match write(&mine) {
        Ok(text) => crate::prompts::harness_wrap(text),
        Err(e) => return Handed::Failed(format!("cannot write the report: {e}")),
    };
    match crate::commands::deliver(d, kind.session, report, false, true).await {
        outcome if outcome.ok => Handed::Accepted,
        outcome => Handed::Refused(outcome.message),
    }
}

/// The model `kind`'s session runs on, creating the session when it has none.
///
/// # Invariant
///
/// No creation path of its own: `commands::create_session` is `set_session` with a
/// name and the monitor's `dream` default, so a monitor otherwise comes into being
/// the way a session a person named does. The model is drawn once, right after
/// creation, and an existing one is never written to here.
async fn ensure(d: &Dispatch, kind: Kind) -> Result<String, String> {
    let found = d
        .store
        .get_session(kind.session)
        .map_err(|e| e.to_string())?;
    if let Some(row) = found {
        return Ok(row.model);
    }
    crate::commands::create_session(d, kind.session, None).await?;
    if let Err(why) = draw_model(d, kind).await {
        // No fallback: the half-made session goes and the refusal is handed back.
        let _ = d.store.delete_session(kind.session);
        return Err(why);
    }
    d.store
        .get_session(kind.session)
        .map_err(|e| e.to_string())?
        .map(|row| row.model)
        .ok_or_else(|| format!("{} was created and cannot be read back", kind.session))
}

/// The skill that draws a model, and the function of it that answers with one.
const MODEL_POOL: &str = "model_pool";
const MODEL_FUNCTION: &str = "pick";

/// Moves the session `kind` just created onto the model `model_pool` draws for it.
///
/// # Invariant
///
/// No fallback. An answer that cannot be read, or a name `set_session` refuses, is the
/// answer: the caller removes the session rather than keeping whatever creation left.
/// A monitor on a model nobody chose reports on a machine nobody configured, and it
/// does it silently, which is the one failure this monitor exists to prevent.
async fn draw_model(d: &Dispatch, kind: Kind) -> Result<(), String> {
    let model = drawn(d, kind).await?;
    crate::commands::retune_session(d, kind.session, &model).await
}

/// Asks `model_pool` for `<provider>/<model id>`, or says why it named none.
///
/// # Invariant
///
/// One door, the same one `run_skill` uses: the package's contract, its call on
/// stdin, its `GONGGA_SKILL_LIB`. Re-reading `preference.toml` here instead would be
/// a second opinion that goes stale the first time the skill's weights change.
async fn drawn(d: &Dispatch, kind: Kind) -> Result<String, String> {
    let handle = d.sessions.get(kind.session).map_err(|e| e.to_string())?;
    let roots = crate::tools::skill::installed_in(&handle.space(), &handle.cwd()).await;
    let found = roots
        .iter()
        .find(|skill| skill.name == MODEL_POOL)
        .ok_or_else(|| format!("no skill is {MODEL_POOL:?} on this machine"))?;
    let skill = ::skill::Skill {
        name: found.name.clone(),
        description: found.description.clone(),
        path: std::path::PathBuf::from(
            crate::space::machine_of(&found.path)
                .map(|(_, plain)| plain)
                .unwrap_or(&found.path),
        ),
        bucket: match found.bucket.as_str() {
            "project" => ::skill::Bucket::Project,
            "harness" => ::skill::Bucket::Harness,
            _ => ::skill::Bucket::General,
        },
    };
    let table = d.agent.tools();
    let skills = table
        .skills()
        .ok_or_else(|| "this build was given no skill programs".to_string())?;
    let ctx = crate::tool_cmd::context(
        &d.agent,
        &d.sessions,
        &d.store,
        kind.session,
        MODEL_FUNCTION,
    )?;
    let outcome = skills
        .run(
            &skill,
            MODEL_FUNCTION,
            &json!({ "tier": kind.model_tier }),
            &ctx,
        )
        .await;
    let said = crate::tools::answer_text(&outcome.output);
    if !outcome.ok {
        return Err(said.trim().to_string());
    }
    // Two answer shapes, one document: the bare name, or the explanation object.
    drawn_name(&said).ok_or_else(|| {
        format!(
            "{MODEL_POOL} {MODEL_FUNCTION} printed no model: {}",
            said.trim()
        )
    })
}

/// The model name inside whatever `model_pool pick` answered with.
///
/// # Invariant
///
/// The name is taken out of the answer, never cut out of it: a line lifted out of a
/// JSON document is not a model name, and passing one to `set_session` reads as a
/// provider nobody has. Both shapes are read here so a change of shape in the skill
/// cannot silently leave the monitor on the fallback model.
fn drawn_name(output: &str) -> Option<String> {
    for line in output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(model) = value.get("model").and_then(serde_json::Value::as_str) {
                if model.contains('/') {
                    return Some(model.to_string());
                }
            }
            if let (Some(provider), Some(id)) = (
                value.get("provider").and_then(serde_json::Value::as_str),
                value.get("id").and_then(serde_json::Value::as_str),
            ) {
                return Some(format!("{provider}/{id}"));
            }
            continue;
        }
        if bare_name(line) {
            return Some(line.to_string());
        }
    }
    None
}

/// `<provider>/<model id>` and nothing else: no braces, quotes or spaces.
///
/// # Invariant
///
/// A JSON document is never a name. A line that carries one fails this test, so an
/// answer this build cannot read is reported as no answer instead of being handed to
/// `set_session` as a provider nobody has.
fn bare_name(line: &str) -> bool {
    let mut parts = line.split('/');
    let (Some(provider), Some(model), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let named = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    named(provider) && named(model)
}

/// What the error report says: enough to start work without reading anything first.
fn report(d: &Dispatch, home: &Path, failure: &Failure, mine: &str) -> anyhow::Result<String> {
    report_as(d, home, failure, mine, SESSION_WHAT)
}

/// What the retry report says: the same map, with the session's live state explicit.
fn retry_report(
    d: &Dispatch,
    home: &Path,
    failure: &Failure,
    mine: &str,
) -> anyhow::Result<String> {
    let mut text = report_as(d, home, failure, mine, RETRY_WHAT)?;
    text.push_str("\n\n");
    text.push_str(RETRY_NOTE);
    Ok(text)
}

fn report_as(
    d: &Dispatch,
    home: &Path,
    failure: &Failure,
    mine: &str,
    what: &str,
) -> anyhow::Result<String> {
    let written = last_notice(d, failure.id)?;
    // Only this failure varies; the map and the rules are the template's.
    let noted = if written.is_empty() {
        String::new()
    } else {
        format!("\nThe last thing the server recorded for it:\n\n{written}\n")
    };
    Ok(crate::prompts::shared().render(
        crate::prompts::MONITOR_PROVIDERS,
        &[
            ("what", what),
            ("session", &failure.name),
            ("model", &failure.model),
            (
                "rows",
                &format!(
                    "{}..{} ({} rows in the transcript)",
                    (failure.last_index - CONTEXT_ROWS).max(0),
                    failure.last_index,
                    failure.last_index
                ),
            ),
            ("build", &protocol::version_line()),
            ("home", &home.display().to_string()),
            ("pid", &std::process::id().to_string()),
            (
                "cwd",
                &std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            ("mine", mine),
            ("noted", &noted),
        ],
    ))
}

/// What the disk report says: the room left, and the volumes as they stood.
fn disk_report(home: &Path, payload: &str) -> String {
    let facts: serde_json::Value = serde_json::from_str(payload).unwrap_or(serde_json::Value::Null);
    let number = |key: &str| -> Option<u64> { facts.get(key).and_then(|v| v.as_u64()) };
    let text = |key: &str| -> String {
        facts
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let volumes = facts
        .get("volumes")
        .and_then(|v| v.as_array())
        .map(|list| {
            list.iter()
                .map(|volume| {
                    format!(
                        "  - {}: {}",
                        volume.get("label").and_then(|v| v.as_str()).unwrap_or("?"),
                        volume
                            .get("free")
                            .and_then(|v| v.as_u64())
                            .map(crate::disk::human)
                            .unwrap_or_else(|| "not reported".to_string()),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_else(|| "  (nothing was measured)".to_string());
    let machine = text("machine");
    let elsewhere = machine != crate::disk::LOCAL;
    // A peer's disk is cleaned through `remote`: the cleaner is a file here.
    let prefix = protocol::Reference::Skill.prefix();
    let skills = if elsewhere {
        format!("{prefix}{})\n{prefix}remote)", DISK.skill)
    } else {
        format!("{prefix}{})", DISK.skill)
    };
    let session = text("session");
    let read_back = if session.is_empty() {
        String::new()
    } else {
        format!(
            "\nRead it back with:\n\n    gongga-cli '{{\"name\":\"get_trajectory\",\"args\":{{\"session\":\"{session}\",\"range\":\"-40:-1\"}}}}'\n"
        )
    };
    let reach = if elsewhere {
        format!(
            "\nThe disk that is low is {machine}'s, and this turn's shells are this \
             machine's: reach it with the `remote` skill (`remote run {machine} <command>`, \
             `remote put`/`remote get` for files) before cleaning anything there.\n"
        )
    } else {
        String::new()
    };
    crate::prompts::shared().render(
        crate::prompts::MONITOR_DISK,
        &[
            ("skills", &skills),
            ("machine", &machine),
            ("home", &home.display().to_string()),
            ("volumes", &volumes),
            (
                "threshold",
                &number("threshold")
                    .map(crate::disk::human)
                    .unwrap_or_else(|| "unknown".to_string()),
            ),
            ("tool", &text("tool")),
            ("session", &session),
            (
                "ok",
                &if facts
                    .get("tool_ok")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true)
                {
                    "which succeeded".to_string()
                } else {
                    "which failed".to_string()
                },
            ),
            ("cwd", &text("cwd")),
            ("build", &protocol::version_line()),
            ("pid", &std::process::id().to_string()),
            (
                "server_cwd",
                &std::env::current_dir()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
            ("read_back", &read_back),
            ("reach", &reach),
        ],
    )
}

/// The last thing the server recorded for a session, which is the reason.
fn last_notice(d: &Dispatch, id: i64) -> anyhow::Result<String> {
    let last = d.store.last_message_index(id)?;
    let tail = d
        .store
        .messages_between(id, (last - CONTEXT_ROWS).max(0), last)?;
    Ok(tail
        .messages
        .iter()
        .rev()
        .find(|row| row.kind == "notice" && !row.text.trim().is_empty())
        .map(|row| row.text.trim().to_string())
        .unwrap_or_default())
}
