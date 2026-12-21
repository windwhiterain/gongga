//! Subscriptions a skill declares: templates the server arms for a session that opts in.
//!
//! # Invariant
//!
//! The server reads a package's `subscriptions` declaration generically and spells no
//! skill's field or behavior: it arms a durable watch when the enabling config field is
//! set, disarms it when cleared, and fires it through the ordinary matcher. A declared
//! watch is a subscription like any other. See `docs/notes/server-subscriptions.md`.

use serde_json::{Map, Value};

use crate::commands::Dispatch;
use crate::subscriptions::Action;

/// One subscription a skill declares, as its `schema.json` states it.
struct Template {
    /// The skill that owns the function a match runs.
    skill: String,
    /// The declaration's own name, unique within that skill.
    name: String,
    /// The event kind to watch, e.g. `turn_end`.
    event: String,
    /// The function of the owning skill a match runs.
    function: String,
    /// The arguments template, expanded against the matched event when it fires.
    args: Value,
    /// Extra event-field conditions, all of which must hold.
    when: Option<Map<String, Value>>,
    /// The dotted path of the boolean session-config field that enables this watch.
    enabled_by: String,
}

/// Reads every package skill's `subscriptions` declaration, in the order the roots read.
///
/// # Invariant
///
/// The harness and machine layers only, the same roots the declared config fields come
/// from: a project layer is one checkout, not where a session's standing watches come
/// from. A declaration missing `event`, `function` or `enabled_by` is ignored with a
/// warning rather than armed half-formed.
fn templates() -> Vec<Template> {
    let mut out = Vec::new();
    for skill in crate::tools::skill::roots(None).all() {
        if !::skill::is_package(skill.dir()) {
            continue;
        }
        let Ok(document) = ::skill::schema_of(skill.dir()) else {
            continue;
        };
        let Some(declared) = document.get("subscriptions").and_then(Value::as_object) else {
            continue;
        };
        for (name, spec) in declared {
            let event = spec.get("event").and_then(Value::as_str);
            let function = spec.get("function").and_then(Value::as_str);
            let enabled_by = spec.get("enabled_by").and_then(Value::as_str);
            let (Some(event), Some(function), Some(enabled_by)) = (event, function, enabled_by)
            else {
                tracing::warn!(
                    skill = %skill.name, subscription = %name,
                    "a declared subscription needs event, function and enabled_by; ignored"
                );
                continue;
            };
            out.push(Template {
                skill: skill.name.clone(),
                name: name.clone(),
                event: event.to_string(),
                function: function.to_string(),
                args: spec.get("args").cloned().unwrap_or(Value::Null),
                when: spec.get("when").and_then(Value::as_object).cloned(),
                enabled_by: enabled_by.to_string(),
            });
        }
    }
    out
}

/// The name a declared template arms under, kept apart from a session's own watches.
fn declared_name(skill: &str, name: &str) -> String {
    format!("declared/{skill}/{name}")
}

/// Resolves a dotted path into a config object; a missing segment is `None`.
fn resolve<'a>(config: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = config;
    for segment in path.split('.') {
        current = current.get(segment)?;
    }
    Some(current)
}

/// Arms the watches this session's config enables, disarms the ones it no longer does.
///
/// # Invariant
///
/// Called at config write and at boot, so a watch follows the opt-in and a changed
/// template re-arms. Only names under `declared/` are touched: a session's own
/// subscriptions are its own, and reconciling never disarms one. The enabling field is
/// read as a boolean the skill declared; the server follows the path and spells no field.
pub async fn reconcile(d: &Dispatch, session: &str) {
    let Ok(Some(row)) = d.store.get_session(session) else {
        return;
    };
    let live = d.sessions.peek(session);
    let tuning = crate::commands::stated_tuning(live.as_ref().map(|s| s.tuning()), &row);
    let config = crate::commands::session_config(&row, &tuning);
    for template in templates() {
        let name = declared_name(&template.skill, &template.name);
        let enabled = matches!(
            resolve(&config, &template.enabled_by),
            Some(Value::Bool(true))
        );
        if !enabled {
            let _ = d.subscriptions.disarm_name(session, &name).await;
            continue;
        }
        // Anchored to this session alone: unanchored would also fire for a child.
        let pattern = format!(
            "^{}:{}$",
            regex::escape(&template.event),
            regex::escape(session)
        );
        let args = if template.args.is_null() {
            protocol::Args::new()
        } else {
            match protocol::Args::from_json(template.args.clone()) {
                Ok(args) => args,
                Err(why) => {
                    tracing::warn!(
                        skill = %template.skill, subscription = %name, error = %why,
                        "a declared subscription's args are not readable; not armed"
                    );
                    continue;
                }
            }
        };
        let cmd = protocol::Cmd {
            name: template.function.clone(),
            args,
            skill: Some(template.skill.clone()),
        };
        let action = Action {
            cmds: vec![cmd],
            when: template.when.clone(),
        };
        if let Err(why) = d
            .subscriptions
            .arm(session, &name, &pattern, true, Some(action))
            .await
        {
            tracing::warn!(
                session, subscription = %name, error = %why,
                "could not arm a declared subscription"
            );
        }
    }
}
