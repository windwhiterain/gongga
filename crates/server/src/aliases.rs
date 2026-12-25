//! A model's habitual argument names: one alias per (model, tool, parameter).
//!
//! See `docs/notes/model-aliases.md`.
//!
//! # Invariant
//!
//! An alias is a fact about one model's spelling, kept on this home: it is read
//! at the tool-call layer (`tools::alias::apply`) and stamped into a new session's
//! schema, and nowhere else. A command door never reads it, and a stored call row
//! keeps the model's own words -- the alias is a reading, never a rewrite.

use protocol::Args;
use serde_json::{Value, json};

use crate::commands::{Dispatch, Origin, Outcome};

/// One registered alias: the name `alias` is read as `parameter` when `model`
/// calls `tool`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    pub model: String,
    pub tool: String,
    pub parameter: String,
    pub alias: String,
}

impl Alias {
    pub fn to_json(&self) -> Value {
        json!({
            "model": self.model,
            "tool": self.tool,
            "parameter": self.parameter,
            "alias": self.alias,
        })
    }
}

/// One required word, trimmed; an empty spelling is a refusal, not a row.
fn word(name: &str, args: &Args) -> Result<String, Outcome> {
    let raw = args.word(name).unwrap_or_default().trim();
    if raw.is_empty() {
        return Err(Outcome::err(format!("{name} must not be empty")));
    }
    Ok(raw.to_string())
}

/// Registers one model's alias, overwriting any it already had for the parameter.
///
/// # Invariant
///
/// Registration is judged against the schema a model is offered: the tool's own
/// arguments plus the shared ones every call carries. The parameter must be one
/// that schema names and the alias must not be -- a name the tool already takes
/// could never be named again. The alias must differ from the parameter; one
/// alias name, one parameter per (model, tool).
fn register(d: &Dispatch, model: &str, tool: &str, parameter: &str, alias: &str) -> Outcome {
    let Some(row) = d.agent.tools().get(tool) else {
        return Outcome::err(format!("no tool named `{tool}`"));
    };
    let schema = crate::tools::general_parameters(row.as_ref());
    let declared: Vec<&str> = schema["properties"]
        .as_object()
        .map(|properties| properties.keys().map(String::as_str).collect())
        .unwrap_or_default();
    if !declared.contains(&parameter) {
        return Outcome::err(format!("`{tool}` has no parameter `{parameter}`"));
    }
    if alias == parameter {
        return Outcome::err(format!("`{alias}` is already `{tool}`'s own parameter"));
    }
    if declared.contains(&alias) {
        return Outcome::err(format!(
            "`{alias}` is a parameter `{tool}` already declares: it cannot alias `{parameter}`"
        ));
    }
    let held = match d.store.model_aliases(model) {
        Ok(held) => held,
        Err(e) => return Outcome::err(format!("could not read the model's aliases: {e}")),
    };
    if let Some(owner) = held
        .iter()
        .find(|a| a.tool == tool && a.alias == alias && a.parameter != parameter)
    {
        return Outcome::err(format!(
            "`{alias}` already aliases `{}`'s `{}` for {model}",
            owner.tool, owner.parameter
        ));
    }
    match d.store.set_model_alias(model, tool, parameter, alias) {
        Ok(()) => Outcome::ok(format!(
            "{model}: `{tool}`'s `{parameter}` is now also read as `{alias}`"
        )),
        Err(e) => Outcome::err(format!("could not register the alias: {e}")),
    }
}

/// Registers one alias, overwriting any this model already had for the parameter.
///
/// # Invariant
///
/// `model` is the caller's spelling, `provider/model`; the stored row and every
/// alias lookup use it verbatim, so a model registers for itself only by name.
pub async fn set_alias(d: &Dispatch, args: &Args) -> Outcome {
    let (model, tool, parameter, alias) = match (
        word("model", args),
        word("tool", args),
        word("parameter", args),
        word("alias", args),
    ) {
        (Ok(model), Ok(tool), Ok(parameter), Ok(alias)) => (model, tool, parameter, alias),
        (Err(refusal), _, _, _)
        | (_, Err(refusal), _, _)
        | (_, _, Err(refusal), _)
        | (_, _, _, Err(refusal)) => return refusal,
    };
    register(d, &model, &tool, &parameter, &alias)
}

/// Registers one alias for the model a session runs on.
///
/// # Invariant
///
/// The model is read from the session row (`session: Session = caller()`), never
/// spelled by the caller, so an alias call names the same `provider/model` the
/// session's model row carries; a session with no model is refused rather than
/// given an alias under the empty name.
pub async fn set_session_alias(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let session = match crate::commands::caller_session("set_session_alias", args, origin.session())
    {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let Some(model) = d.sessions.recorded_model(&session) else {
        return Outcome::err(format!(
            "session `{session}` states no model, so there is no model to hold the alias: \
             set one with `set_session` first"
        ));
    };
    let (tool, parameter, alias) = match (
        word("tool", args),
        word("parameter", args),
        word("alias", args),
    ) {
        (Ok(tool), Ok(parameter), Ok(alias)) => (tool, parameter, alias),
        (Err(refusal), _, _) | (_, Err(refusal), _) | (_, _, Err(refusal)) => return refusal,
    };
    register(d, &model, &tool, &parameter, &alias)
}

/// Lists the aliases one model holds, or every alias this home holds.
pub async fn ls_alias(d: &Dispatch, args: &Args) -> Outcome {
    let model = args.word("model").unwrap_or_default().trim();
    let rows = if model.is_empty() {
        d.store.all_model_aliases()
    } else {
        d.store.model_aliases(model)
    };
    let rows = match rows {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(format!("could not read the aliases: {e}")),
    };
    if rows.is_empty() {
        return Outcome::ok(if model.is_empty() {
            "no model aliases are registered".to_string()
        } else {
            format!("{model} has no argument aliases")
        });
    }
    let listed: Vec<Value> = rows.iter().map(Alias::to_json).collect();
    Outcome::ok_with(format!("{} alias(es)", listed.len()), Value::Array(listed))
}

/// Drops one registration; a key that held nothing is said, not an error.
pub async fn del_alias(d: &Dispatch, args: &Args) -> Outcome {
    let (model, tool, parameter) = match (
        word("model", args),
        word("tool", args),
        word("parameter", args),
    ) {
        (Ok(model), Ok(tool), Ok(parameter)) => (model, tool, parameter),
        (Err(refusal), _, _) | (_, Err(refusal), _) | (_, _, Err(refusal)) => return refusal,
    };
    match d.store.del_model_alias(&model, &tool, &parameter) {
        Ok(true) => Outcome::ok(format!(
            "{model}: `{tool}`'s `{parameter}` has no alias anymore"
        )),
        Ok(false) => Outcome::ok(format!("{model} had no alias for `{tool}`'s `{parameter}`")),
        Err(e) => Outcome::err(format!("could not drop the alias: {e}")),
    }
}
