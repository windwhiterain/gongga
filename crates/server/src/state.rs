//! A skill's own state: one JSON document per (namespace, session, key).
//!
//! See `docs/notes/server-state.md`.
//!
//! # Invariant
//!
//! The server owns the envelope and nothing of a skill's schema: the value is an
//! opaque JSON document, so a skill changes what it keeps without a server release.
//! The instance is the home -- one server to one database -- and a skill's namespace
//! is `skill/<name>`, which the runner exports as `GONGGA_SKILL`.

use protocol::Args;
use serde_json::{Value, json};

use crate::commands::{Dispatch, Origin, Outcome};

/// One stored state row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub namespace: String,
    pub session: String,
    pub key: String,
    pub value: String,
    pub rev: i64,
    pub updated_at: i64,
}

impl Row {
    /// The row as one JSON object, the stored document parsed back into its value.
    ///
    /// # Invariant
    ///
    /// Every row was written from a JSON value, so the parse is the spell's own; a
    /// row whose text is not JSON is published as that text, never dropped.
    pub fn to_json(&self) -> Value {
        let value = serde_json::from_str::<Value>(&self.value)
            .unwrap_or_else(|_| Value::String(self.value.clone()));
        json!({
            "namespace": self.namespace,
            "session": self.session,
            "key": self.key,
            "value": value,
            "rev": self.rev,
            "updated_at": self.updated_at,
        })
    }
}

/// Whose rows a state call reads or writes: a session name, or `''` for the instance.
fn scope_of(
    d: &Dispatch,
    name: &str,
    args: &Args,
    caller: Option<&str>,
) -> Result<String, Outcome> {
    let instance = match crate::commands::flag_of(args, "instance") {
        Ok(flag) => flag.unwrap_or(false),
        Err(e) => return Err(Outcome::err(format!("--instance: {e}"))),
    };
    if instance {
        if args.word("session").is_some() {
            return Err(Outcome::err(format!(
                "{name} names two scopes: `instance` and `session` are one or the other"
            )));
        }
        return Ok(String::new());
    }
    let session = crate::commands::caller_session(name, args, caller)?;
    match d.store.get_session(&session) {
        Ok(Some(_)) => Ok(session),
        Ok(None) => Err(Outcome::err(format!("no session named {session}"))),
        Err(e) => Err(Outcome::err(format!("could not read {session}: {e}"))),
    }
}

/// One path-shaped name of a state row, read the way every path is (`a/b`).
fn path_arg(what: &str, args: &Args, name: &str) -> Result<String, Outcome> {
    let raw = crate::commands::path_of(args.word(name).unwrap_or_default());
    if let Some(why) = crate::commands::checked_path(what, &raw) {
        return Err(Outcome::err(why));
    }
    Ok(raw)
}

/// How an answer names the rows' scope: a session, or the instance.
fn scope_label(session: &str) -> String {
    if session.is_empty() {
        "the instance".to_string()
    } else {
        format!("session {session}")
    }
}

/// `set_state`: saves one JSON document, answering the rev it was written at.
///
/// # Invariant
///
/// `rev`, when stated, is a compare-and-swap: the write happens only while the stored
/// row is at that rev, and `0` is a key that must not exist yet. A miss is refused so
/// the caller reads again, never silently overwritten.
pub async fn set_state(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let namespace = match path_arg("namespace", args, "namespace") {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    let key = match path_arg("state key", args, "key") {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    let scope = match scope_of(d, "set_state", args, origin.session()) {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    let Some(value) = args.value("value") else {
        return Outcome::err("set_state keeps a value: name the document with `value`");
    };
    let expected = match crate::commands::count_of(args, "rev") {
        Ok(rev) => rev,
        Err(e) => return Outcome::err(format!("--rev: {e}")),
    };
    if expected.is_some_and(|rev| rev < 0) {
        return Outcome::err("--rev is a counter, and a negative one names no row");
    }
    match d
        .store
        .state_set(&namespace, &scope, &key, &value.to_string(), expected)
    {
        Ok(Some(rev)) => Outcome::ok_with(
            format!(
                "{namespace}: {key} saved at rev {rev} for {}",
                scope_label(&scope)
            ),
            json!({
                "namespace": namespace,
                "session": scope,
                "key": key,
                "rev": rev,
            }),
        ),
        Ok(None) => Outcome::err(format!(
            "{namespace}: {key} is not at rev {}: read it again before writing",
            expected.unwrap_or_default()
        )),
        Err(e) => Outcome::err(format!("could not save the state: {e}")),
    }
}

/// `get_state`: one stored document, or the sentence that names the absent row.
pub async fn get_state(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let namespace = match path_arg("namespace", args, "namespace") {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    let key = match path_arg("state key", args, "key") {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    let scope = match scope_of(d, "get_state", args, origin.session()) {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    match d.store.state_get(&namespace, &scope, &key) {
        Ok(Some(row)) => Outcome::ok_with(
            format!(
                "{namespace}: {key} at rev {} for {}",
                row.rev,
                scope_label(&scope)
            ),
            row.to_json(),
        ),
        Ok(None) => Outcome::err(format!(
            "{namespace} has no {key} for {}",
            scope_label(&scope)
        )),
        Err(e) => Outcome::err(format!("could not read the state: {e}")),
    }
}

/// `ls_state`: the keys of one namespace, in key order, under an optional path.
pub async fn ls_state(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let namespace = match path_arg("namespace", args, "namespace") {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    let prefix = crate::commands::path_of(args.word("prefix").unwrap_or_default());
    let scope = match scope_of(d, "ls_state", args, origin.session()) {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    let rows = match d.store.state_rows(&namespace, &scope) {
        Ok(rows) => rows,
        Err(e) => return Outcome::err(format!("could not read the state: {e}")),
    };
    let listed: Vec<Value> = rows
        .into_iter()
        .filter(|row| crate::commands::under(&row.key, &prefix))
        .map(|row| {
            json!({
                "key": row.key,
                "rev": row.rev,
                "updated_at": row.updated_at,
            })
        })
        .collect();
    if listed.is_empty() {
        return Outcome::ok(format!(
            "{namespace} has no state for {}",
            scope_label(&scope)
        ));
    }
    Outcome::ok(Value::Array(listed).to_string())
}

/// `del_state`: drops a key and what is under it, or the whole namespace with no key;
/// answers how many rows went.
pub async fn del_state(d: &Dispatch, args: &Args, origin: &Origin) -> Outcome {
    let namespace = match path_arg("namespace", args, "namespace") {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    let key = crate::commands::path_of(args.word("key").unwrap_or_default());
    if !key.is_empty() {
        if let Some(why) = crate::commands::checked_path("state key", &key) {
            return Outcome::err(why);
        }
    }
    let scope = match scope_of(d, "del_state", args, origin.session()) {
        Ok(value) => value,
        Err(refusal) => return refusal,
    };
    match d.store.state_delete(&namespace, &scope, &key) {
        Ok(deleted) => Outcome::ok(format!(
            "{namespace}: deleted {deleted} row(s) for {}",
            scope_label(&scope)
        )),
        Err(e) => Outcome::err(format!("could not delete the state: {e}")),
    }
}
