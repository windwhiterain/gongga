//! One catalog row per function a package skill publishes.
//!
//! See `docs/notes/server-content-commands.md`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use protocol::{ArgSpec, CommandSpec, CommandTarget};
use serde_json::{Map, Value};

/// The keyword a generated schema states SPEC's own type of a property with.
///
/// # Invariant
///
/// `type` beside it is JSON Schema's and stays standard; this one is the SPEC type
/// (`Session`, `path`, `list[Cmd]`, `"cut" | "mask"`), which is what a sticky kind, a
/// completion and a hint are derived from.
const SPEC_TYPE: &str = "x-type";

/// The keyword an `Annotated` parameter's value placeholder is published as.
const HINT: &str = "x-hint";

/// A schema file as it last stood: its length and modification time.
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
}

/// One package skill's published functions, as its schema file last stood.
struct Package {
    skill: String,
    directory: PathBuf,
    stamp: Stamp,
    functions: Map<String, Value>,
    /// The named types the package's shapes mention, as its `$defs` member states them.
    defs: Value,
}

/// Every package skill that publishes a schema, re-read only when a file moved.
static PACKAGES: OnceLock<Mutex<Vec<Arc<Package>>>> = OnceLock::new();

/// How many times the schema files have been read again since this process started.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A count that moves whenever a package's schema file was read again.
///
/// # Invariant
///
/// A reader caching what the declaration says keys on this and rebuilds when it
/// moves, so a content update reaches the catalog without a restart.
pub fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

fn stamp_of(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        length: meta.len(),
        modified: meta.modified().ok(),
    })
}

/// Every package skill's functions, from the schema files as they stand now.
///
/// # Invariant
///
/// `update_skills` and `update_ship` reach the next catalog: a file's stamp is read on
/// every call, and a moved one is parsed again. A stamp is the file's length and
/// modification time, never a timer.
fn packages() -> Vec<Arc<Package>> {
    let cell = PACKAGES.get_or_init(|| Mutex::new(Vec::new()));
    let mut kept = cell.lock().unwrap_or_else(|held| held.into_inner());
    let mut fresh: Vec<Arc<Package>> = Vec::new();
    for skill in crate::tools::skill::roots(None).all() {
        let directory = skill.dir().to_path_buf();
        if !::skill::is_package(&directory) {
            continue;
        }
        let Some(stamp) = stamp_of(&directory.join("schema.json")) else {
            tracing::warn!(
                skill = %skill.name,
                "this skill publishes no schema, so it offers no command rows"
            );
            continue;
        };
        if let Some(cached) = kept
            .iter()
            .find(|package| package.directory == directory && package.stamp == stamp)
        {
            fresh.push(cached.clone());
            continue;
        }
        match ::skill::schema_of(&directory) {
            Ok(document) => {
                let functions = document
                    .get("functions")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                let defs = document.get("$defs").cloned().unwrap_or_default();
                fresh.push(Arc::new(Package {
                    skill: skill.name.clone(),
                    directory,
                    stamp,
                    functions,
                    defs,
                }));
            }
            Err(why) => tracing::warn!(
                skill = %skill.name,
                "this skill publishes no schema, so it offers no command rows: {why}"
            ),
        }
    }
    let changed = fresh.len() != kept.len()
        || fresh
            .iter()
            .zip(kept.iter())
            .any(|(new, old)| !Arc::ptr_eq(new, old));
    if changed {
        GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    *kept = fresh.clone();
    fresh
}

/// The shape one declared function answers with, and the named types it mentions.
///
/// # Invariant
///
/// The function's own `returns` and its package's `$defs`, from the schema file its row
/// was built from: no table of result keys this crate keeps. The reader resolves a
/// `$ref` against those defs, so a nested named type is one more hop. A function that
/// declares no shape answers `None`.
pub fn returns(name: &str) -> Option<(Value, Value)> {
    for package in packages() {
        if let Some(schema) = package.functions.get(name) {
            return schema
                .get("returns")
                .map(|shape| (shape.clone(), package.defs.clone()));
        }
    }
    None
}

/// The rows the server runs itself, each named by the package skill that declares it.
///
/// # Invariant
///
/// A native name is only a name: the description, the arguments and their order are
/// the declaring function's signature, read from the generated schema. A name no
/// package declares publishes no arguments, which is a refusal named on the wire.
pub fn native_rows(names: &[&str]) -> Vec<CommandSpec> {
    let packages = packages();
    names
        .iter()
        .map(|name| {
            let declared = packages
                .iter()
                .find_map(|package| package.functions.get(*name).map(|schema| (package, schema)));
            match declared {
                Some((package, schema)) => CommandSpec {
                    skill: None,
                    unescape: None,
                    target: CommandTarget::Server,
                    name: (*name).to_string(),
                    description: description_of(schema, name, &package.skill),
                    args: arguments(schema),
                },
                None => {
                    tracing::warn!(
                        command = name,
                        "no package skill declares this native command, so it is \
                         published with no arguments"
                    );
                    CommandSpec {
                        skill: None,
                        unescape: None,
                        target: CommandTarget::Server,
                        name: (*name).to_string(),
                        description: String::new(),
                        args: Vec::new(),
                    }
                }
            }
        })
        .collect()
}

/// Every function every package skill publishes, under the function's own name.
///
/// # Invariant
///
/// The row carries its skill (`CommandSpec.skill`), so the wire states which skill
/// answered. A name the catalog already declares stays that row -- it is built from
/// its own declaration -- and a duplicate function is left out.
pub fn rows(known: &[CommandSpec]) -> Vec<CommandSpec> {
    let mut out: Vec<CommandSpec> = Vec::new();
    for package in packages() {
        for (function, schema) in &package.functions {
            if known.iter().any(|spec| spec.name == *function)
                || out.iter().any(|spec| spec.name == *function)
            {
                continue;
            }
            out.push(CommandSpec {
                skill: Some(package.skill.clone()),
                unescape: schema
                    .get("unescape")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| Some(crate::tools::SKILL_UNESCAPE.to_string())),
                target: CommandTarget::Server,
                name: function.clone(),
                description: description_of(schema, function, &package.skill),
                args: arguments(schema),
            });
        }
    }
    out
}

/// The sentence a function's docstring states, else what its skill and name say.
fn description_of(schema: &Value, function: &str, skill: &str) -> String {
    schema
        .get("description")
        .and_then(Value::as_str)
        .filter(|said| !said.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("Run `{function}` of the `{skill}` skill."))
}

/// One function's arguments, as the schema beside its package states them.
///
/// # Invariant
///
/// The order is the signature's: `properties` is written in parameter order, and it
/// is the order a bare word binds and a popup offers. A requirement is the schema's
/// `required` list, and every derived field comes from the SPEC type alone.
fn arguments(schema: &Value) -> Vec<ArgSpec> {
    let required: Vec<&str> = protocol::argschema::required(schema);
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Vec::new();
    };
    properties
        .iter()
        .map(|(name, property)| {
            let type_of = type_of(property);
            let (completions, derived_hint) = protocol::argtype::completed(&type_of);
            let value_hint = property
                .get(HINT)
                .and_then(Value::as_str)
                .map(str::to_string)
                .or(derived_hint);
            ArgSpec {
                accepts: protocol::argtype::literal_values(&type_of).map(protocol::Accepts::Same),
                kind: protocol::argtype::sticky(&type_of).map(str::to_string),
                value_hint,
                completions,
                name: name.clone(),
                description: property
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                required: required.contains(&name.as_str()),
                schema: structured(property),
                sticky_to: None,
                update: false,
                type_of,
            }
        })
        .collect()
}

/// The session a skill call runs as, with the same sticky rule as a native command.
pub(crate) fn session_arg() -> ArgSpec {
    let type_of = "Session".to_string();
    let (completions, value_hint) = protocol::argtype::completed(&type_of);
    ArgSpec {
        kind: protocol::argtype::sticky(&type_of).map(str::to_string),
        value_hint,
        completions,
        type_of,
        name: "session".into(),
        description: "Session to run as. Omitted is the caller's own session.".into(),
        required: false,
        accepts: None,
        sticky_to: None,
        schema: None,
        update: false,
    }
}

/// The SPEC type a schema property states: its own spelling, else the JSON one.
///
/// # Invariant
///
/// A property that states no type constrains nothing -- a union, or an annotation
/// that names no type at all -- and is `any`, which coerces nothing. Guessing a
/// string there is what turned a stated list into its JSON text.
fn type_of(property: &Value) -> String {
    if let Some(spec) = property.get(SPEC_TYPE).and_then(Value::as_str) {
        return spec.to_string();
    }
    let Some(stated) = property.get("type").and_then(Value::as_str) else {
        return "any".to_string();
    };
    if stated == "array"
        && let Some(item) = property
            .get("items")
            .and_then(|items| items.get("type"))
            .and_then(Value::as_str)
    {
        return format!("list[{item}]");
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
