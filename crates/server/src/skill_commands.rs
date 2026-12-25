//! One catalog row per function a package skill publishes.
//!
//! See `docs/notes/server-content-commands.md`.

use protocol::{ArgSpec, CommandSpec, CommandTarget};
use serde_json::Value;

/// Every function every package skill publishes, under the function's own name.
///
/// # Invariant
///
/// The row carries its skill (`CommandSpec.skill`), so the wire states which skill
/// answered. A name the catalog already declares stays that row, and its arguments
/// are typed from this signature -- one declaration, read by caller and server. A
/// duplicate function is left out.
pub fn rows(known: &mut [CommandSpec]) -> Vec<CommandSpec> {
    let mut out: Vec<CommandSpec> = Vec::new();
    for skill in crate::tools::skill::roots(None).all() {
        if !::skill::is_package(skill.dir()) {
            continue;
        }
        let document = match ::skill::schema_of(skill.dir()) {
            Ok(document) => document,
            Err(why) => {
                tracing::warn!(
                    skill = %skill.name,
                    "this skill publishes no schema, so it offers no command rows: {why}"
                );
                continue;
            }
        };
        let Some(functions) = document.get("functions").and_then(Value::as_object) else {
            continue;
        };
        for (function, schema) in functions {
            if let Some(row) = known.iter_mut().find(|spec| spec.name == *function) {
                declare(row, schema);
                continue;
            }
            if out.iter().any(|spec| spec.name == *function) {
                continue;
            }
            out.push(CommandSpec {
                skill: Some(skill.name.clone()),
                unescape: schema
                    .get("unescape")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| Some(crate::tools::SKILL_UNESCAPE.to_string())),
                target: CommandTarget::Server,
                name: function.clone(),
                description: format!("Run `{function}` of the `{}` skill.", skill.name),
                args: arguments(schema),
            });
        }
    }
    out
}

/// One function's arguments, as the schema beside its package states them.
fn arguments(schema: &Value) -> Vec<ArgSpec> {
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    properties
        .iter()
        .map(|(name, property)| {
            let (completion, hint) = crate::tools::spec::worded(name);
            ArgSpec {
                type_of: type_of(property),
                name: name.clone(),
                description: property
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                required: required.contains(&name.as_str()),
                positional: false,
                value_hint: hint.map(str::to_string),
                completions: completion.source(),
                kind: None,
                accepts: None,
                sticky_to: None,
                schema: structured(property),
                update: false,
            }
        })
        .collect()
}

/// The session a skill call runs as, with the same sticky rule as a native command.
pub(crate) fn session_arg() -> ArgSpec {
    let (completion, hint) = crate::tools::spec::worded("session");
    ArgSpec {
        type_of: "session".into(),
        name: "session".into(),
        description: "Session to run as. Omitted is the caller's own session.".into(),
        required: false,
        positional: false,
        value_hint: hint.map(str::to_string),
        completions: completion.source(),
        kind: Some("session".into()),
        accepts: None,
        sticky_to: None,
        schema: None,
        update: false,
    }
}

/// Fills one declared row's argument types from the signature that names it.
///
/// # Invariant
///
/// The signature types the row and does not restate it: an argument it does not
/// name keeps its type, and a schema the row states stays -- `SessionConfig`'s
/// fields, kinds and model source are what a completion offers and a sticky kind
/// keys on, which the signature's bare `object` would erase. `continue` is a
/// Python keyword the package calls `continue_turn`.
fn declare(row: &mut CommandSpec, schema: &Value) {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return;
    };
    for argument in &mut row.args {
        let Some(property) = properties.get(&argument.name) else {
            continue;
        };
        argument.type_of = type_of(property);
        if argument.schema.is_none() {
            argument.schema = structured(property);
        }
    }
}

/// The SPEC type a schema property is: the one table reads both spellings.
///
/// # Invariant
///
/// A property that states no `type` constrains nothing -- a union, or an annotation
/// that names no type at all -- and is `any`, which coerces nothing. Guessing a
/// string there is what turned a stated list into its JSON text.
fn type_of(property: &Value) -> String {
    let Some(stated) = property.get("type").and_then(Value::as_str) else {
        return "any".to_string();
    };
    if stated == "array" {
        if let Some(item) = property
            .get("items")
            .and_then(|items| items.get("type"))
            .and_then(Value::as_str)
        {
            return format!("list[{item}]");
        }
    }
    stated.to_string()
}

/// A structured value's own shape, so completion inside it reads the same document.
fn structured(property: &Value) -> Option<Value> {
    match property.get("type").and_then(Value::as_str) {
        Some("object") | Some("array") => Some(property.clone()),
        _ => None,
    }
}
