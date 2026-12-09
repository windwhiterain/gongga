//! What a sticky entry states for a value: the fill's walk and the completion's
//! reading.
//!
//! See `docs/notes/tui-state.md`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::leaf::Leaf;
use protocol::argschema;

/// The sticky entries in force, keyed by kind.
pub type Entries = BTreeMap<String, String>;

/// One value of a structured type: the entry its kind names, under what the line
/// stated.
///
/// # Invariant
///
/// The line wins, then the narrower entry (`model` over `model_config` over
/// `config`, and `workspace` over `config`). A sticky value precedes the field's
/// default at every depth. An object no entry contributed to is left out instead
/// of sent empty.
pub fn value_of(
    entries: &Entries,
    schema: &Value,
    kind: Option<&str>,
    stated: Option<&Value>,
) -> Option<Value> {
    let mut object = kind
        .and_then(|kind| object_of(entries, kind, schema))
        .unwrap_or_default();
    let stated_object = stated.and_then(Value::as_object);
    for (name, property) in argschema::properties(schema).into_iter().flatten() {
        let stated_field = stated_object.and_then(|object| object.get(name));
        if argschema::is_struct(property) {
            if let Some(filled) =
                value_of(entries, property, argschema::kind(property), stated_field)
            {
                object.insert(name.clone(), filled);
            }
            continue;
        }
        if let Some(stated_field) = stated_field {
            object.insert(name.clone(), stated_field.clone());
            continue;
        }
        if let Some(value) = argschema::kind(property).and_then(|kind| entries.get(kind)) {
            object.insert(name.clone(), leaf_value(property, value));
        }
    }
    (!object.is_empty()).then_some(Value::Object(object))
}

/// One entry as an object of this shape; anything else is not one.
fn object_of(entries: &Entries, kind: &str, schema: &Value) -> Option<Map<String, Value>> {
    let text = entries.get(kind)?;
    let Value::Object(object) = serde_json::from_str(text).ok()? else {
        return None;
    };
    Some(prune(schema, object))
}

/// One slot on the way down to a value: a root argument, or a field of one.
pub struct Slot<'a> {
    /// The slot's own schema.
    pub property: &'a Value,
    /// The sticky kind the schema states here, when it states one.
    pub kind: Option<&'a str>,
    /// The fields from this slot's value down to the one being completed.
    pub below: &'a [String],
}

impl Slot<'_> {
    /// What one entry of this slot's kind states at the value being completed.
    ///
    /// # Invariant
    ///
    /// A leaf reads its kind's entry whole. A structured slot states the field
    /// `below` names inside it, and an entry that does not carry that field states
    /// nothing. It is pruned the way the fill reads it, so a candidate and a filled
    /// value are one value.
    pub fn stated(&self, text: &str) -> Option<Value> {
        if self.below.is_empty() && !argschema::is_struct(self.property) {
            return Some(leaf_value(self.property, text));
        }
        let Value::Object(object) = serde_json::from_str(text).ok()? else {
            return None;
        };
        let mut value = Value::Object(prune(self.property, object));
        for name in self.below {
            value = value.as_object()?.get(name)?.clone();
        }
        Some(value)
    }
}

/// What an object may keep: every field the schema knows, at every depth.
///
/// # Invariant
///
/// A sticky value precedes a default, so a stated default is kept. A member the
/// schema does not know is dropped: an entry may not invent a field. See
/// `docs/notes/tui-state.md`.
pub fn prune(schema: &Value, object: Map<String, Value>) -> Map<String, Value> {
    let mut kept = Map::new();
    for (name, property) in argschema::properties(schema).into_iter().flatten() {
        let Some(value) = object.get(name) else {
            continue;
        };
        if argschema::is_struct(property) {
            if let Value::Object(map) = value {
                let pruned = prune(property, map.clone());
                if !pruned.is_empty() {
                    kept.insert(name.clone(), Value::Object(pruned));
                }
            }
        } else {
            kept.insert(name.clone(), value.clone());
        }
    }
    kept
}

/// One stored entry as the value a structured leaf takes.
///
/// # Invariant
///
/// The stated type decides what the text is on the wire, through the reading the
/// completion writes with (`Leaf`): a switch is a boolean, a string keeps the word.
/// A model is the object SPEC spells, or its flat `provider/model` word.
/// See `docs/notes/tui-state.md`.
pub fn leaf_value(property: &Value, text: &str) -> Value {
    if argschema::model_ref(property) {
        return serde_json::from_str(text).unwrap_or(Value::String(text.to_string()));
    }
    Leaf::from_schema(property).value(text)
}
