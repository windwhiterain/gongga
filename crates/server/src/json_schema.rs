//! String coercion and offered shapes for tool argument JSON Schemas.
//!
//! # Invariant
//!
//! Session-config extension values are checked by Python instead.

use serde_json::{Map, Value};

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
