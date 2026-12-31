//! The fields a skill declares on a session's `SessionConfig`.
//!
//! See `docs/notes/server-session-config.md`.

use std::path::PathBuf;

use serde_json::{Map, Value};

/// The `SessionConfig` keys the server itself gives a session; a skill's declaration is ignored.
pub const BUILTIN: [&str; 5] = [
    "model_config",
    "workspace",
    "dream",
    "mode",
    "harness_control",
];

/// One field a skill declared: the owner, its package directory and Python type name.
///
/// # Invariant
///
/// The server holds no schema for a declared field's value: Python checks the value
/// against the package's own `SESSION_CONFIG` type annotation.
#[derive(Debug, Clone)]
pub struct Declared {
    /// The skill that declared the field, which is who owns its name.
    pub skill: String,
    /// The package whose `__init__.py` declares `SESSION_CONFIG`.
    pub directory: PathBuf,
    /// The Python annotation's display name, for the published config description.
    pub label: String,
}

/// Every field skills declare on `SessionConfig`, in the order the skills were read.
#[derive(Debug, Default)]
pub struct Registry {
    fields: Vec<(String, Declared)>,
}

impl Registry {
    /// Reads every package skill's `schema.json` for the fields it adds to `SessionConfig`.
    ///
    /// # Invariant
    ///
    /// Harness and machine layers only, in `skill::roots` order; a project layer is one
    /// checkout, not where a session setting comes from. `session_config` in
    /// `schema.json` maps field name to type name, never a JSON Schema. First skill to
    /// declare a name owns it; later ones and `BUILTIN` keys warn and are ignored.
    pub fn load() -> Self {
        let mut fields: Vec<(String, Declared)> = Vec::new();
        for skill in crate::tools::skill::roots(None).all() {
            if !::skill::is_package(skill.dir()) {
                continue;
            }
            let Ok(document) = ::skill::schema_of(skill.dir()) else {
                continue;
            };
            let Some(declared) = document.get("session_config").and_then(Value::as_object) else {
                continue;
            };
            for (field, label) in declared {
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
                        directory: skill.dir().to_path_buf(),
                        label: label.as_str().unwrap_or("value").to_string(),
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

    /// The values this patch writes; a `None` clears a field and is never sent to Python.
    pub fn values(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.fields
            .iter()
            .filter_map(|(field, value)| value.as_ref().map(|v| (field.as_str(), v)))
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

/// Checks a patch's non-null declared values by asking Python against `SESSION_CONFIG`.
///
/// # Invariant
///
/// Python's own `typing` annotations in each owning package are the one type system:
/// fields owned by one package are checked together in one Python process, and a
/// non-zero exit refuses the whole patch with the checker's own sentence, never
/// partially storing a value. `null` clears bypass Python because they write nothing.
pub async fn check(
    skills: Option<&crate::tools::skill::Skills>,
    home: &std::path::Path,
    patch: &Patch,
) -> Result<(), String> {
    let stated: Vec<(&str, &Value)> = patch.values().collect();
    if stated.is_empty() {
        return Ok(());
    }
    let skills = skills.ok_or_else(|| {
        "a skill-declared session config field needs this build's skill programs, which were not given".to_string()
    })?;
    let registry = Registry::load();
    let mut groups: Vec<(PathBuf, Map<String, Value>)> = Vec::new();
    for (field, value) in stated {
        let declared = registry
            .get(field)
            .ok_or_else(|| format!("`{field}` is no longer declared by an installed skill"))?;
        match groups
            .iter_mut()
            .find(|(dir, _)| dir == &declared.directory)
        {
            Some((_, table)) => {
                table.insert(field.to_string(), value.clone());
            }
            None => {
                let mut table = Map::new();
                table.insert(field.to_string(), value.clone());
                groups.push((declared.directory.clone(), table));
            }
        }
    }
    for (directory, table) in groups {
        let package = ::skill::package_of(
            skills.python.as_deref(),
            &skills.args_for(&directory),
            skills.lib.as_deref(),
        )?;
        let request = format!(
            "{}\n",
            serde_json::json!({
                "skill": directory.display().to_string(),
                "session_config": table,
            })
        );
        let mut env: Vec<(String, String)> = Vec::new();
        if let Some(lib) = skills.lib.as_deref() {
            env.push((
                "GONGGA_SKILL_LIB".to_string(),
                lib.to_string_lossy().into_owned(),
            ));
        }
        let mut leading = package.args.clone();
        leading.push(package.contract.display().to_string());
        let outcome = crate::tools::words::run(
            &package.python,
            &leading,
            Some(&request),
            home,
            &env,
            skills.timeout,
        )
        .await?;
        if outcome.code != 0 {
            let trimmed = outcome.stderr.trim();
            let why = trimmed.strip_prefix("gongga_skill: ").unwrap_or(trimmed);
            if why.is_empty() {
                return Err(format!(
                    "--config check for {} failed with exit {}",
                    directory.display(),
                    outcome.code
                ));
            }
            return Err(format!("--config.{why}"));
        }
    }
    Ok(())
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
