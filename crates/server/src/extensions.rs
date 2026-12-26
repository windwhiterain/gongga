//! The fields a skill declares on a session's `SessionConfig`.
//!
//! See `docs/notes/server-session-config.md`.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

/// The `SessionConfig` keys the server itself gives a session; a skill's declaration is ignored.
pub const BUILTIN: [&str; 5] = [
    "model_config",
    "workspace",
    "dream",
    "mode",
    "harness_control",
];

/// One field a skill declared: the owner of its name, its schema, and the document's `$defs`.
#[derive(Debug, Clone)]
pub struct Declared {
    /// The skill that declared the field, which is who owns its name.
    pub skill: String,
    /// What the field's value must be, as the package's `schema.json` states it.
    pub schema: Value,
    /// The declaring document's `$defs`, which the schema's `$ref`s resolve in.
    pub defs: Map<String, Value>,
}

impl Declared {
    /// Deep-validates one value against the schema the owning skill declared.
    pub fn check(&self, field: &str, value: &Value) -> Result<(), String> {
        crate::json_schema::validate(value, &self.schema, &self.defs, field)
    }
}

/// Every declared field, in the order the skills were read.
#[derive(Debug, Default)]
pub struct Registry {
    fields: Vec<(String, Declared)>,
}

impl Registry {
    /// Reads every package skill's `schema.json` for the fields it adds to `SessionConfig`.
    ///
    /// # Invariant
    ///
    /// The harness and machine layers only, in the order `skill::Roots::all` reads them: a
    /// project layer is one checkout and is not where a session setting comes from. The
    /// first skill to declare a name owns it; a second is ignored with a warning, and a
    /// key the server itself gives is no skill's to add.
    pub fn load() -> Self {
        let mut fields: Vec<(String, Declared)> = Vec::new();
        for skill in crate::tools::skill::roots(None).all() {
            if !::skill::is_package(skill.dir()) {
                continue;
            }
            // A package whose publisher generated no schema declares nothing.
            let Ok(document) = ::skill::schema_of(skill.dir()) else {
                continue;
            };
            let Some(declared) = document.get("session_config").and_then(Value::as_object) else {
                continue;
            };
            let Some(properties) = declared.get("properties").and_then(Value::as_object) else {
                continue;
            };
            let defs = document
                .get("$defs")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default();
            for (field, schema) in properties {
                if BUILTIN.contains(&field.as_str()) {
                    tracing::warn!(
                        skill = %skill.name,
                        field = %field,
                        "a skill declares a session config field the server owns; ignored"
                    );
                    continue;
                }
                if let Some((_, owner)) = fields.iter().find(|(name, _)| name == field) {
                    tracing::warn!(
                        skill = %skill.name,
                        field = %field,
                        owner = %owner.skill,
                        "another skill declares this session config field; ignored"
                    );
                    continue;
                }
                fields.push((
                    field.clone(),
                    Declared {
                        skill: skill.name.clone(),
                        schema: schema.clone(),
                        defs: defs.clone(),
                    },
                ));
            }
        }
        Self { fields }
    }

    /// The declaration of `field`, when an installed skill declares it.
    pub fn get(&self, field: &str) -> Option<&Declared> {
        self.fields
            .iter()
            .find(|(name, _)| name == field)
            .map(|(_, declared)| declared)
    }

    /// Every declared field with its declaration, in the order the skills were read.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Declared)> {
        self.fields
            .iter()
            .map(|(name, declared)| (name.as_str(), declared))
    }

    /// Every declared field as `(name, owning skill)`.
    pub fn named(&self) -> Vec<(String, String)> {
        self.fields
            .iter()
            .map(|(name, declared)| (name.clone(), declared.skill.clone()))
            .collect()
    }

    /// The `$defs` the declared schemas refer to, hoisted into the catalog's one document.
    ///
    /// # Invariant
    ///
    /// The first document to define a name keeps it: each skill's `SessionConfig` def
    /// repeats the built-ins, and a document validates against its own copy whatever a
    /// later skill wrote under the same name.
    pub fn defs(&self) -> Map<String, Value> {
        let mut out = Map::new();
        let mut owners: BTreeSet<&str> = BTreeSet::new();
        for (_, declared) in &self.fields {
            if !owners.insert(declared.skill.as_str()) {
                continue;
            }
            for (name, schema) in &declared.defs {
                out.entry(name.clone()).or_insert_with(|| schema.clone());
            }
        }
        out
    }
}

/// What one `--config` says about the declared fields: a value to store, or `None` to drop.
#[derive(Debug, Default)]
pub struct Patch {
    fields: Vec<(String, Option<Value>)>,
}

impl Patch {
    /// Whether the config named no declared field at all.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// Adds one stated field: a value replaces its key, `None` clears it.
    pub fn push(&mut self, field: String, value: Option<Value>) {
        self.fields.push((field, value));
    }
}

/// Applies a patch to the stored extensions: a value replaces its key, `None` drops it.
///
/// # Invariant
///
/// The column is one JSON object or `None` when it holds no field, so an emptied patch
/// stores NULL. A stored document that is not an object is refused, never dropped: the
/// row is the only record of what the session was told.
pub fn patched(stored: Option<&str>, patch: &Patch) -> Result<Option<String>, String> {
    let mut object: Map<String, Value> = match stored {
        None => Map::new(),
        Some(text) => parse_object(text)?,
    };
    for (field, value) in &patch.fields {
        match value {
            Some(value) => {
                object.insert(field.clone(), value.clone());
            }
            None => {
                object.remove(field);
            }
        }
    }
    if object.is_empty() {
        return Ok(None);
    }
    Ok(Some(Value::Object(object).to_string()))
}

/// Spreads the stored extensions into one session's published `config`.
///
/// # Invariant
///
/// An absent column publishes nothing, and text that is not a JSON object is reported
/// and publishes nothing: a config a skill did not write is worse than one it cannot read.
pub fn spread(stored: Option<&str>, into: &mut Map<String, Value>) {
    let Some(text) = stored else {
        return;
    };
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(object)) => {
            for (field, value) in object {
                into.insert(field, value);
            }
        }
        _ => {
            tracing::warn!(
                "a session's stored extensions are not a JSON object; nothing is published"
            );
        }
    }
}

/// The stored column's text as the object it was written from.
fn parse_object(text: &str) -> Result<Map<String, Value>, String> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(other) => Err(format!(
            "the session's stored extensions are not a JSON object: {}",
            crate::tools::json_type(&other)
        )),
        Err(e) => Err(format!("the session's stored extensions are not JSON: {e}")),
    }
}
