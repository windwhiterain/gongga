//! The JSON Schema subset a skill's `schema.json` is read as.
//!
//! See `docs/notes/server-session-config.md`.

use std::collections::HashSet;

use serde_json::{Map, Value};

/// The keywords this reader validates; a schema stating another is refused by name.
const KEYWORDS: [&str; 9] = [
    "type",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "enum",
    "anyOf",
    "$ref",
    "$defs",
];

/// The type names a schema may state, in JSON Schema's own spelling.
const TYPES: [&str; 7] = [
    "object", "array", "string", "number", "integer", "boolean", "null",
];

/// Validates one value against a schema, resolving `$ref` in the document's `$defs`.
///
/// # Invariant
///
/// Only [`KEYWORDS`] are read, and the whole schema is checked before a value walks
/// it: an unsupported keyword or an unresolvable `$ref` is refused by name, never
/// passed over. Every message starts with `at`, the path into the value, so a caller
/// sees which field said no.
pub fn validate(
    value: &Value,
    schema: &Value,
    defs: &Map<String, Value>,
    at: &str,
) -> Result<(), String> {
    check_node(schema, defs, "", &mut HashSet::new()).map_err(|why| format!("{at}: {why}"))?;
    let mut active = Vec::new();
    walk(value, schema, defs, at, &mut active)
}

/// Converts every value whose schema requires only a string into that string's JSON text.
///
/// # Invariant
///
/// Coercion follows the declared shape, including `$ref`, object properties, array items and
/// string-only `anyOf` branches. A union that accepts another non-null kind keeps that kind,
/// and an admitted `null` stays `null`; every other non-string becomes one compact JSON word.
pub(crate) fn coerce_strings(value: &mut Value, schema: &Value) {
    let defs = schema
        .get("$defs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    coerce(value, schema, &defs, &mut Vec::new());
}

/// The schema a caller sees: every coercible string-only shape is published as `any`.
pub(crate) fn offered_schema(schema: &Value) -> Value {
    let mut offered = schema.clone();
    offer(&mut offered);
    offered
}

/// Whether a schema's top-level shape requires only a string.
pub(crate) fn requires_string(schema: &Value) -> bool {
    let defs = schema
        .get("$defs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    schema_requires_string(schema, &defs, &mut Vec::new())
}

fn offer(schema: &mut Value) {
    if type_names(schema).is_some_and(|types| string_only(&types)) {
        if let Some(table) = schema.as_object_mut() {
            table.remove("type");
        }
        return;
    }
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for child in properties.values_mut() {
            offer(child);
        }
    }
    if let Some(additional) = schema.get_mut("additionalProperties")
        && additional.is_object()
    {
        offer(additional);
    }
    if let Some(items) = schema.get_mut("items") {
        offer(items);
    }
    if let Some(branches) = schema.get_mut("anyOf").and_then(Value::as_array_mut) {
        for branch in branches {
            offer(branch);
        }
    }
    if let Some(defs) = schema.get_mut("$defs").and_then(Value::as_object_mut) {
        for definition in defs.values_mut() {
            offer(definition);
        }
    }
}

/// One value as one string: strings stay verbatim, every other JSON value uses its JSON text.
pub(crate) fn string_word(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn coerce(value: &mut Value, schema: &Value, defs: &Map<String, Value>, active: &mut Vec<String>) {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str)
        && let Some(name) = reference.strip_prefix("#/$defs/")
        && !active.iter().any(|seen| seen == name)
        && let Some(target) = defs.get(name)
    {
        active.push(name.to_string());
        coerce(value, target, defs, active);
        active.pop();
    }

    if let Some(types) = type_names(schema)
        && string_only(&types)
    {
        if !(value.is_null() && types.iter().any(|kind| *kind == "null")) {
            *value = Value::String(string_word(value));
        }
        return;
    }

    match value {
        Value::Object(entries) => {
            let properties = schema.get("properties").and_then(Value::as_object);
            let additional = schema
                .get("additionalProperties")
                .filter(|value| value.is_object());
            for (name, child) in entries {
                if let Some(child_schema) = properties
                    .and_then(|properties| properties.get(name))
                    .or(additional)
                {
                    coerce(child, child_schema, defs, active);
                }
            }
        }
        Value::Array(elements) => {
            if let Some(items) = schema.get("items") {
                for element in elements {
                    coerce(element, items, defs, active);
                }
            }
        }
        _ => {}
    }

    if let Some(branches) = schema.get("anyOf").and_then(Value::as_array) {
        let mut matched = false;
        for branch in branches {
            if shape_matches(value, branch, defs, &mut Vec::new()) {
                coerce(value, branch, defs, active);
                matched = true;
                break;
            }
        }
        if !matched {
            for branch in branches {
                if schema_requires_string(branch, defs, &mut Vec::new()) {
                    coerce(value, branch, defs, active);
                    break;
                }
            }
        }
    }
}

fn schema_requires_string(
    schema: &Value,
    defs: &Map<String, Value>,
    active: &mut Vec<String>,
) -> bool {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str)
        && let Some(name) = reference.strip_prefix("#/$defs/")
        && !active.iter().any(|seen| seen == name)
        && let Some(target) = defs.get(name)
    {
        active.push(name.to_string());
        let required = schema_requires_string(target, defs, active);
        active.pop();
        return required;
    }
    type_names(schema).is_some_and(|types| string_only(&types))
}

fn shape_matches(
    value: &Value,
    schema: &Value,
    defs: &Map<String, Value>,
    active: &mut Vec<String>,
) -> bool {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str)
        && let Some(name) = reference.strip_prefix("#/$defs/")
        && !active.iter().any(|seen| seen == name)
        && let Some(target) = defs.get(name)
    {
        active.push(name.to_string());
        let matched = shape_matches(value, target, defs, active);
        active.pop();
        return matched;
    }
    if let Some(types) = type_names(schema) {
        return types.iter().any(|kind| matches_type(value, kind));
    }
    match value {
        Value::Object(_) => schema.get("properties").is_some(),
        Value::Array(_) => schema.get("items").is_some(),
        _ => false,
    }
}

fn type_names(schema: &Value) -> Option<Vec<&str>> {
    match schema.get("type")? {
        Value::String(one) => Some(vec![one.as_str()]),
        Value::Array(ones) => Some(ones.iter().filter_map(Value::as_str).collect()),
        _ => Some(Vec::new()),
    }
}

fn string_only(types: &[&str]) -> bool {
    types.contains(&"string") && types.iter().all(|kind| matches!(*kind, "string" | "null"))
}

/// How one schema node is named in a refusal about the schema itself.
fn label(at: &str) -> String {
    if at.is_empty() {
        "the schema".to_string()
    } else {
        format!("the schema at `{at}`")
    }
}

/// One child's position, for [`label`].
fn below(at: &str, child: &str) -> String {
    if at.is_empty() {
        child.to_string()
    } else {
        format!("{at}.{child}")
    }
}

/// Checks a schema and everything it reaches, so no value meets an unread keyword.
///
/// # Invariant
///
/// `seen` holds the `$defs` names already walked: a definition that reaches itself is
/// read once, which is what makes a recursive type (`SubagentConfig` carrying a
/// `SessionConfig` carrying `SubagentConfig`) one node rather than a loop.
fn check_node(
    schema: &Value,
    defs: &Map<String, Value>,
    at: &str,
    seen: &mut HashSet<String>,
) -> Result<(), String> {
    let Some(node) = schema.as_object() else {
        return Err(format!("{} is not an object of keywords", label(at)));
    };
    for key in node.keys() {
        if !KEYWORDS.contains(&key.as_str()) {
            return Err(format!(
                "{} uses keyword `{key}`, which is not read: only {} are",
                label(at),
                KEYWORDS.join(", ")
            ));
        }
    }
    if let Some(stated) = node.get("type") {
        let names: Vec<&Value> = match stated {
            Value::String(_) => vec![stated],
            Value::Array(items) => items.iter().collect(),
            _ => {
                return Err(format!(
                    "{}: `type` takes one type name or a list of them",
                    label(at)
                ));
            }
        };
        for name in names {
            let Some(text) = name.as_str() else {
                return Err(format!(
                    "{}: `type` takes type names, not {name}",
                    label(at)
                ));
            };
            if !TYPES.contains(&text) {
                return Err(format!(
                    "{}: `type` names {text:?}, which is not one of {}",
                    label(at),
                    TYPES.join(", ")
                ));
            }
        }
    }
    if let Some(required) = node.get("required") {
        let Some(names) = required.as_array() else {
            return Err(format!(
                "{}: `required` takes a list of field names",
                label(at)
            ));
        };
        for name in names {
            if name.as_str().is_none() {
                return Err(format!(
                    "{}: `required` takes field names, not {name}",
                    label(at)
                ));
            }
        }
    }
    if let Some(properties) = node.get("properties") {
        let Some(properties) = properties.as_object() else {
            return Err(format!(
                "{}: `properties` takes an object of field schemas",
                label(at)
            ));
        };
        for (field, child) in properties {
            check_node(
                child,
                defs,
                &below(at, &format!("properties.{field}")),
                seen,
            )?;
        }
    }
    if let Some(extra) = node.get("additionalProperties") {
        match extra {
            Value::Bool(_) => {}
            Value::Object(_) => {
                check_node(extra, defs, &below(at, "additionalProperties"), seen)?;
            }
            _ => {
                return Err(format!(
                    "{}: `additionalProperties` takes true, false or a schema",
                    label(at)
                ));
            }
        }
    }
    if let Some(items) = node.get("items") {
        match items {
            Value::Object(_) => check_node(items, defs, &below(at, "items"), seen)?,
            _ => {
                return Err(format!(
                    "{}: `items` takes one schema for the elements",
                    label(at)
                ));
            }
        }
    }
    if let Some(allowed) = node.get("enum")
        && !allowed.is_array()
    {
        return Err(format!(
            "{}: `enum` takes the list of values it allows",
            label(at)
        ));
    }
    if let Some(branches) = node.get("anyOf") {
        let Some(branches) = branches.as_array() else {
            return Err(format!("{}: `anyOf` takes a list of schemas", label(at)));
        };
        for (index, branch) in branches.iter().enumerate() {
            check_node(branch, defs, &below(at, &format!("anyOf[{index}]")), seen)?;
        }
    }
    if let Some(reference) = node.get("$ref") {
        let Some(reference) = reference.as_str() else {
            return Err(format!(
                "{}: `$ref` takes a spelling like `#/$defs/Name`",
                label(at)
            ));
        };
        let Some(name) = reference.strip_prefix("#/$defs/") else {
            return Err(format!(
                "{}: `$ref` {reference:?} is not `#/$defs/<Name>`, the one spelling read here",
                label(at)
            ));
        };
        if name.is_empty() || name.contains('/') {
            return Err(format!(
                "{}: `$ref` {reference:?} is not `#/$defs/<Name>`, the one spelling read here",
                label(at)
            ));
        }
        let Some(target) = defs.get(name) else {
            return Err(format!(
                "{}: `$ref` {reference:?} names no definition in the document's `$defs`",
                label(at)
            ));
        };
        if seen.insert(name.to_string()) {
            check_node(target, defs, &format!("#/$defs/{name}"), seen)?;
        }
    }
    if let Some(defs_node) = node.get("$defs") {
        let Some(defs_node) = defs_node.as_object() else {
            return Err(format!(
                "{}: `$defs` takes an object of named schemas",
                label(at)
            ));
        };
        for (name, child) in defs_node {
            check_node(child, defs, &format!("#/$defs/{name}"), seen)?;
        }
    }
    Ok(())
}

/// Validates a value that [`check_node`] has already passed.
///
/// # Invariant
///
/// `active` names the `$ref`s being resolved at this one value, so a definition that
/// reaches itself without descending into the value is a refusal and not a hang. A
/// property, an element or an untrailed field descends into a smaller value, which is
/// where `active` starts empty again and where recursion terminates.
fn walk(
    value: &Value,
    schema: &Value,
    defs: &Map<String, Value>,
    at: &str,
    active: &mut Vec<String>,
) -> Result<(), String> {
    let Some(node) = schema.as_object() else {
        return Err(format!("{at}: the schema here is not an object"));
    };
    if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix("#/$defs/").unwrap_or_default();
        if active.iter().any(|seen| seen == name) {
            return Err(format!(
                "{at}: `{reference}` refers to itself without consuming a value"
            ));
        }
        let Some(target) = defs.get(name) else {
            return Err(format!(
                "{at}: `{reference}` names no definition in the document's `$defs`"
            ));
        };
        active.push(name.to_string());
        let outcome = walk(value, target, defs, at, active);
        active.pop();
        outcome?;
    }
    if let Some(stated) = node.get("type")
        && !stated_type_allows(stated, value)
    {
        return Err(format!(
            "{at}: expected {}, got {}",
            expected(stated),
            crate::tools::json_type(value)
        ));
    }
    if let Some(allowed) = node.get("enum").and_then(Value::as_array)
        && !allowed.iter().any(|one| one == value)
    {
        let listed: Vec<String> = allowed.iter().map(Value::to_string).collect();
        return Err(format!(
            "{at}: expected one of {}, got {value}",
            listed.join(", ")
        ));
    }
    if let Value::Object(entries) = value {
        let properties = node.get("properties").and_then(Value::as_object);
        for (field, child) in entries {
            let child_at = format!("{at}.{field}");
            match properties.and_then(|properties| properties.get(field)) {
                Some(child_schema) => {
                    walk(child, child_schema, defs, &child_at, &mut Vec::new())?;
                }
                None => match node.get("additionalProperties") {
                    None | Some(Value::Bool(true)) => {}
                    Some(Value::Bool(false)) => {
                        let mut names: Vec<&str> = properties
                            .map(|properties| properties.keys().map(String::as_str).collect())
                            .unwrap_or_default();
                        names.sort_unstable();
                        let takes = if names.is_empty() {
                            "no field at all".to_string()
                        } else {
                            format!(
                                "one of {}",
                                names
                                    .iter()
                                    .map(|name| format!("`{name}`"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            )
                        };
                        return Err(format!(
                            "{child_at}: unknown field `{field}`: this object takes {takes}"
                        ));
                    }
                    Some(child_schema) => {
                        walk(child, child_schema, defs, &child_at, &mut Vec::new())?;
                    }
                },
            }
        }
        if let Some(required) = node.get("required").and_then(Value::as_array) {
            for name in required.iter().filter_map(Value::as_str) {
                if !entries.contains_key(name) {
                    return Err(format!("{at}: missing required field `{name}`"));
                }
            }
        }
    }
    if let (Value::Array(elements), Some(items)) = (value, node.get("items")) {
        for (index, element) in elements.iter().enumerate() {
            walk(
                element,
                items,
                defs,
                &format!("{at}[{index}]"),
                &mut Vec::new(),
            )?;
        }
    }
    if let Some(branches) = node.get("anyOf").and_then(Value::as_array) {
        let mut failures = Vec::new();
        let mut satisfied = false;
        for branch in branches {
            match walk(value, branch, defs, at, active) {
                Ok(()) => {
                    satisfied = true;
                    break;
                }
                Err(why) => failures.push(why),
            }
        }
        if !satisfied {
            let prefix = format!("{at}: ");
            let said: Vec<&str> = failures
                .iter()
                .map(|failure| failure.strip_prefix(&prefix).unwrap_or(failure))
                .collect();
            return Err(format!(
                "{at}: matches none of the {} shapes anyOf allows: {}",
                branches.len(),
                said.join("; ")
            ));
        }
    }
    Ok(())
}

/// Whether a stated `type` allows this value, in JSON Schema's own reading.
fn stated_type_allows(stated: &Value, value: &Value) -> bool {
    let kinds: Vec<&str> = match stated {
        Value::String(one) => vec![one.as_str()],
        Value::Array(ones) => ones.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    kinds.iter().any(|kind| matches_type(value, kind))
}

/// Whether one JSON type name matches a value.
///
/// # Invariant
///
/// `integer` is a number with no fraction, which is JSON Schema's reading: `1.0` is one
/// and `1.5` is not.
fn matches_type(value: &Value, kind: &str) -> bool {
    match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => {
            value.is_i64()
                || value.is_u64()
                || value
                    .as_f64()
                    .is_some_and(|number| number.is_finite() && number.fract() == 0.0)
        }
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => false,
    }
}

/// How a stated `type` reads in a refusal: `a boolean`, `a string or null`.
fn expected(stated: &Value) -> String {
    let kinds: Vec<&str> = match stated {
        Value::String(one) => vec![one.as_str()],
        Value::Array(ones) => ones.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let parts: Vec<String> = kinds
        .iter()
        .map(|kind| match *kind {
            "null" => "null".to_string(),
            "object" | "array" | "integer" => format!("an {kind}"),
            other => format!("a {other}"),
        })
        .collect();
    match parts.len() {
        0 => "nothing".to_string(),
        1 => parts[0].clone(),
        count => format!("{} or {}", parts[..count - 1].join(", "), parts[count - 1]),
    }
}
