//! SPEC's `SessionConfig`, the shape `new_session` and `set_session` take: flattened
//! into the flat settings.

use protocol::Args;
use serde::Deserialize;

/// SPEC `Model := {provider, model}`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelRef {
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
}

/// One model, as the two spellings the roster publishes it in.
///
/// # Invariant
///
/// SPEC's `Model := {provider, model}` and the flat `provider/model` name a
/// session's row and a sticky entry already hold are the same value; both are read
/// here so a client can hand over whichever it keeps. See `docs/notes/server-session-config.md`.
///
/// Read by hand, not as an untagged enum: that shape answers "data did not match any
/// variant", hiding which key is wrong.
#[derive(Debug)]
pub enum ModelValue {
    Spelled(String),
    Ref(ModelRef),
}

impl<'de> Deserialize<'de> for ModelValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        match &value {
            serde_json::Value::String(text) => Ok(ModelValue::Spelled(text.clone())),
            serde_json::Value::Object(_) => serde_json::from_value(value.clone())
                .map(ModelValue::Ref)
                .map_err(serde::de::Error::custom),
            other => Err(serde::de::Error::custom(format!(
                "model takes a `provider/model` name or {{provider, model}}, got {other}"
            ))),
        }
    }
}

/// SPEC `LiveCompact := {enabled, interval_tokens, mode}`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveCompact {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub interval_tokens: Option<u64>,
    #[serde(default)]
    pub mode: Option<crate::live_compact::CompactMode>,
}

/// SPEC `ModelConfig`. Fields are optional: a delta keeps what it omits.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelConfig {
    #[serde(default)]
    pub model: Option<ModelValue>,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub ctx_limit: Option<serde_json::Value>,
    #[serde(default)]
    pub cache_tier: Option<String>,
    #[serde(default)]
    pub live_compact: Option<LiveCompact>,
    #[serde(default)]
    pub prefix_cache_plan: Option<bool>,
}

/// SPEC `Workspace := {cwd, worktree}`.
///
/// # Invariant
///
/// One path says both where a session works and which machine it works on: a
/// `remote://<name>/<path>` `cwd` is that peer, a bare one is the machine it already
/// records. There is no second field to disagree with the first.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Workspace {
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub worktree: Option<String>,
}

/// SPEC's built-in `SessionConfig` keys, with the fields skills declare split out before.
///
/// # Invariant
///
/// Every object here refuses a key it does not have, at every level: a key that landed
/// one level too deep would otherwise change nothing and say nothing. A declared field
/// never reaches this type, which is why it is not a key of the struct. See
/// `docs/notes/server-session-config.md`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionConfig {
    #[serde(default)]
    pub model_config: Option<ModelConfig>,
    #[serde(default)]
    pub workspace: Option<Workspace>,
    #[serde(default)]
    pub dream: Option<bool>,
    /// SPEC's `mode`: what tools the session may run, read by name so a bad word gets
    /// the mode parser's sentence.
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub harness_control: Option<bool>,
}

/// Flatten a nested `SessionConfig` into the flat settings the handler reads.
///
/// # Invariant
///
/// Only a named field is written: a delta keeps every setting it does not name,
/// at every level, because an absent key never reaches the handler. A model is
/// spelled `<provider>/<model>` for the roster; `none` passes through for the
/// field that takes it (`cache_tier`). A key neither built in nor declared by a
/// skill is refused with the sentence that names every key the object takes.
pub fn flatten(
    raw: &serde_json::Value,
    args: &mut Args,
) -> Result<crate::extensions::Patch, String> {
    let Some(entries) = raw.as_object() else {
        return Err(format!(
            "--config is not a SessionConfig object: expected an object, got {}",
            crate::tools::json_type(raw)
        ));
    };
    let registry = crate::extensions::Registry::load();
    let mut builtin = serde_json::Map::new();
    let mut unknown: Vec<&String> = Vec::new();
    for (field, value) in entries {
        if crate::extensions::BUILTIN.contains(&field.as_str()) {
            builtin.insert(field.clone(), value.clone());
        } else if registry.get(field).is_none() {
            unknown.push(field);
        }
    }
    if let Some(first) = unknown.first() {
        let mut accepted: Vec<String> = crate::extensions::BUILTIN
            .iter()
            .map(|name| format!("`{name}`"))
            .collect();
        for (field, _) in registry.iter() {
            accepted.push(format!("`{field}`"));
        }
        return Err(format!(
            "--config is not a SessionConfig object: unknown field `{first}`, expected one of {}",
            accepted.join(", ")
        ));
    }
    let config: SessionConfig = serde_json::from_value(serde_json::Value::Object(builtin))
        .map_err(|e| format!("--config is not a SessionConfig object: {e}"))?;
    if let Some(model_config) = config.model_config {
        if let Some(model) = model_config.model {
            let spelled = match model {
                ModelValue::Spelled(text) => text,
                ModelValue::Ref(model) => match (model.provider, model.model) {
                    (Some(provider), Some(name)) => format!("{provider}/{name}"),
                    (None, Some(name)) => name,
                    (Some(provider), None) => {
                        return Err(format!(
                            "--config model names provider {provider:?} but no model"
                        ));
                    }
                    (None, None) => {
                        return Err("--config model is empty: name a model".to_string());
                    }
                },
            };
            args.insert("model".to_string(), spelled);
        }
        if let Some(thinking) = model_config.thinking {
            args.insert("thinking".to_string(), thinking);
        }
        if let Some(ctx_limit) = model_config.ctx_limit {
            let percent = match ctx_limit {
                serde_json::Value::String(text) => text,
                serde_json::Value::Number(number) => number.to_string(),
                other => {
                    return Err(format!(
                        "--config ctx_limit takes a percentage like \"70%\", got {other}"
                    ));
                }
            };
            args.insert("ctx_limit".to_string(), percent);
        }
        if let Some(cache_tier) = model_config.cache_tier {
            args.insert("cache_tier".to_string(), cache_tier);
        }
        if let Some(plan) = model_config.prefix_cache_plan {
            args.insert(
                "prefix_cache_plan".to_string(),
                if plan { "true" } else { "false" }.to_string(),
            );
        }
        if let Some(live_compact) = model_config.live_compact {
            if let Some(enabled) = live_compact.enabled {
                args.insert(
                    "live_compact_enabled".to_string(),
                    if enabled { "true" } else { "false" }.to_string(),
                );
            }
            if let Some(tokens) = live_compact.interval_tokens {
                args.insert(
                    "live_compact_interval_tokens".to_string(),
                    tokens.to_string(),
                );
            }
            if let Some(mode) = live_compact.mode {
                args.insert("live_compact_mode".to_string(), mode.as_str().to_string());
            }
        }
    }
    if let Some(workspace) = config.workspace {
        if let Some(cwd) = workspace.cwd {
            args.insert("cwd".to_string(), cwd);
        }
        if let Some(worktree) = workspace.worktree {
            args.insert("worktree".to_string(), worktree);
        }
    }
    if let Some(dream) = config.dream {
        args.insert(
            "dream".to_string(),
            if dream { "true" } else { "false" }.to_string(),
        );
    }
    if let Some(mode) = config.mode {
        let parsed =
            crate::explore::Mode::parse(&mode).map_err(|why| format!("--config.mode: {why}"))?;
        args.insert("mode".to_string(), parsed.as_str().to_string());
    }
    if let Some(allowed) = config.harness_control {
        args.insert(
            "harness_control".to_string(),
            if allowed { "true" } else { "false" }.to_string(),
        );
    }
    // Declared fields: validated by their owner's schema; null clears what is held.
    let mut patch = crate::extensions::Patch::default();
    for (field, value) in entries {
        let Some(declared) = registry.get(field) else {
            continue;
        };
        if value.is_null() {
            patch.push(field.clone(), None);
            continue;
        }
        if let Err(why) = declared.check(field, value) {
            return Err(format!("--config.{why}"));
        }
        patch.push(field.clone(), Some(value.clone()));
    }
    Ok(patch)
}

/// One property of the `SessionConfig` document, as this file states it.
#[derive(Default)]
struct Field<'a> {
    description: &'a str,
    /// SPEC's type: from it a client writes `true` and quotes a string.
    spelling: &'a str,
    hint: Option<&'a str>,
    source: Option<protocol::CompletionSource>,
    accepts: Option<protocol::Accepts>,
    kind: Option<&'a str>,
    default: Option<&'a str>,
    model_ref: bool,
}

impl Field<'_> {
    /// What a leaf's type states, when the field states nothing of its own.
    ///
    /// # Invariant
    ///
    /// Completion, hint, kind and the closed set come from `spelling` through the one
    /// `argtype` table, so a field's type and what it offers cannot drift apart. A
    /// field's kind is its named sticky type only: a leaf's is none.
    fn build(&self) -> serde_json::Value {
        let (completions, derived_hint) = protocol::argtype::completed(self.spelling);
        let source = self.source.clone().unwrap_or(completions);
        let accepts = self.accepts.clone().or_else(|| {
            protocol::argtype::literal_values(self.spelling).map(protocol::Accepts::Same)
        });
        protocol::argschema::property(&protocol::argschema::Row {
            type_of: Some(self.spelling),
            description: self.description,
            object: None,
            accepts: accepts.as_ref(),
            source: &source,
            kind: self
                .kind
                .or_else(|| protocol::argtype::named_sticky(self.spelling)),
            hint: self.hint.or(derived_hint.as_deref()),
            default: self.default,
            model_ref: self.model_ref,
            update: false,
            schema_of: None,
            schemas: None,
        })
    }
}

/// One nested object of the document.
fn object(
    description: &str,
    spelling: &str,
    default: Option<&str>,
    fields: Vec<(&str, serde_json::Value)>,
) -> serde_json::Value {
    let mut properties = serde_json::Map::new();
    for (name, value) in fields {
        properties.insert(name.to_string(), value);
    }
    protocol::argschema::property(&protocol::argschema::Row {
        type_of: Some(spelling),
        description,
        object: Some(protocol::argschema::object(properties)),
        accepts: None,
        source: &protocol::CompletionSource::None,
        kind: protocol::argtype::named_sticky(spelling),
        hint: None,
        default,
        model_ref: false,
        update: false,
        schema_of: None,
        schemas: None,
    })
}

/// The `config` argument of `set_session` and `new_session`: what only this server knows.
///
/// # Invariant
///
/// The argument's name, order, type and sentence are the declaration's; this adds the
/// fields installed skills declare, and the schema carrying this machine's remotes.
/// `update` is SPEC's `SessionConfig{..}` (`set_session`), which is never filled.
pub fn declare_config(row: &mut protocol::CommandSpec, remotes: &[String], update: bool) {
    let declared = crate::extensions::Registry::load().named();
    let mut sentence = String::new();
    if !declared.is_empty() {
        let listed: Vec<String> = declared
            .iter()
            .map(|(field, skill)| format!("`{field}` (declared by the `{skill}` skill)"))
            .collect();
        sentence.push_str(&format!(
            "A skill also declares fields here: {}; each is validated against the schema its skill declares, and `null` clears it.",
            listed.join(", ")
        ));
    }
    if let Some(argument) = row
        .args
        .iter_mut()
        .find(|argument| argument.name == "config")
    {
        if !sentence.is_empty() && !argument.description.contains(&sentence) {
            if !argument.description.is_empty() {
                argument.description.push(' ');
            }
            argument.description.push_str(&sentence);
        }
        argument.schema = Some(schema(remotes));
        argument.update = update;
    }
}

/// The `SessionConfig` shape a client completes inside `--config`.
///
/// # Invariant
///
/// Field names, the values each leaf offers, the sticky types it carries, and the
/// default each one has. A sticky entry precedes a default; the default remains the
/// fallback when no entry names the field. A field a skill declares is published as
/// the skill's own schema, its `$ref`s hoisted into this document's `$defs`. See
/// `docs/notes/server-session-config.md`.
pub fn schema(remotes: &[String]) -> serde_json::Value {
    use protocol::CompletionSource;
    use serde_json::Value;

    // The machines this server reaches, offered where a path may name one.
    let _ = remotes;
    // SPEC: `model: Model` -- no default, so an entry may fill it.
    // SPEC: `Model := {provider, model} # sticky`.
    let model = Field {
        description: "The model this session runs on.",
        spelling: "Model",
        hint: Some("provider/model"),
        model_ref: true,
        ..Default::default()
    };
    // SPEC: `Thinking = provider_default()`, re-defaulted when the model changes.
    let thinking = Field {
        description: "How hard the model thinks.",
        spelling: "Thinking",
        hint: Some("level"),
        accepts: crate::providers::level_accepts(),
        default: Some("provider_default()"),
        ..Default::default()
    };
    // SPEC: `ctx_limit = 70%`.
    let ctx_limit = Field {
        description: "The context level for a Context notice.",
        spelling: "str",
        hint: Some("n%"),
        source: Some(CompletionSource::Static(
            [
                "0", "10%", "20%", "30%", "40%", "50%", "60%", "70%", "80%", "90%",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
        )),
        default: Some("70%"),
        ..Default::default()
    };
    // SPEC: `cache_tier = provider_default()`.
    let cache_tier = Field {
        description: "The cache tier every request sends.",
        spelling: "str",
        hint: Some("name"),
        accepts: crate::providers::tier_accepts(),
        default: Some("provider_default()"),
        ..Default::default()
    };
    // SPEC: `cwd: path = "."`; its `remote://<name>/<path>` spelling moves the session.
    let cwd = Field {
        description: "The session's directory. A `remote://<name>/<absolute path>` puts the \
                      session on that machine; a bare or `remote://local/<path>` one is this one.",
        spelling: "path",
        default: Some("."),
        ..Default::default()
    };
    // SPEC: `worktree: optional[str] = none`.
    let worktree = Field {
        description: "A branch and worktree made with this session, in the repository its cwd sits in.",
        spelling: "optional[str]",
        hint: Some("name"),
        default: Some("none"),
        ..Default::default()
    };
    // SPEC: `dream: bool = false`.
    let dream = Field {
        description: "Whether the session periodically considers dreaming when its cached context is near expiry.",
        spelling: "bool",
        default: Some("false"),
        ..Default::default()
    };
    // SPEC: `mode: "all" | "read" | "chat" = default()`.
    let mode = Field {
        description: "What tools this session may run. `all` runs them as this server; \
                      `read` starts programs write-restricted; `chat` refuses every tool call.",
        spelling: "\"all\" | \"read\" | \"chat\"",
        default: Some("default()"),
        ..Default::default()
    };
    let harness_control = Field {
        description: "Whether the session may control harness resources outside its own namespace. False confines session, channel, goal, and schedule operations to this session path and its descendants.",
        spelling: "bool",
        default: Some("true"),
        ..Default::default()
    };
    let prefix_cache_plan = Field {
        description: "Whether the head carries the one-shot meta plan; false keeps a small-context session's head minimal.",
        spelling: "bool",
        default: Some("true"),
        ..Default::default()
    };
    // SPEC: each `LiveCompact` field is `= default()`; a default is the type's choice, so sticky never fills it.
    let live_compact_enabled = Field {
        description: "Whether the server asks this session to fold its own context.",
        spelling: "bool",
        default: Some("default()"),
        ..Default::default()
    };
    let live_compact_interval = Field {
        description: "Input-token growth between this session's checkpoints.",
        spelling: "int",
        hint: Some("tokens"),
        default: Some("default()"),
        ..Default::default()
    };
    let live_compact_mode = Field {
        description: "Whether checkpoints cut the transcript projection or declare a memory-mask view.",
        spelling: "\"cut\" | \"mask\"",
        default: Some("default()"),
        ..Default::default()
    };
    let mut fields: Vec<(&str, Value)> = Vec::new();
    // SPEC: `ModelConfig := {model, thinking, ctx_limit, cache_tier, live_compact, prefix_cache_plan} # sticky`.
    let model_leaf = model.build();
    let live_compact = object(
        "Whether the server asks this session for checkpoint summaries.",
        "LiveCompact",
        Some("default()"),
        vec![
            ("enabled", live_compact_enabled.build()),
            ("interval_tokens", live_compact_interval.build()),
            ("mode", live_compact_mode.build()),
        ],
    );
    let model_config = object(
        "The model, how it is asked, and what its checkpoints do.",
        "ModelConfig",
        Some("gongga_free_default()"),
        vec![
            ("model", model_leaf.clone()),
            ("thinking", thinking.build()),
            ("ctx_limit", ctx_limit.build()),
            ("cache_tier", cache_tier.build()),
            ("live_compact", live_compact.clone()),
            ("prefix_cache_plan", prefix_cache_plan.build()),
        ],
    );
    fields.push(("model_config", model_config.clone()));
    let workspace = object(
        "Where the session works.",
        "Workspace",
        Some("default()"),
        vec![("cwd", cwd.build()), ("worktree", worktree.build())],
    );
    fields.push(("workspace", workspace.clone()));
    fields.push(("dream", dream.build()));
    fields.push(("mode", mode.build()));
    fields.push(("harness_control", harness_control.build()));
    // The fields skills declare, as each owner's schema.json states them.
    let registry = crate::extensions::Registry::load();
    for (field, declared) in registry.iter() {
        fields.push((field, declared.schema.clone()));
    }
    let mut document = object(
        "The session's settings as SPEC spells them.",
        "SessionConfig",
        None,
        fields,
    );
    let mut defs = registry.defs();
    if !defs.is_empty() {
        // The annotated built-ins are the definitions a declared `$ref` names.
        defs.insert("ModelConfig".to_string(), model_config);
        defs.insert("Model".to_string(), model_leaf);
        defs.insert("Workspace".to_string(), workspace);
        defs.insert("LiveCompact".to_string(), live_compact);
        if let serde_json::Value::Object(doc) = &mut document {
            let properties = doc.get("properties").cloned().unwrap_or_default();
            defs.insert(
                "SessionConfig".to_string(),
                serde_json::json!({
                    "type": "object",
                    "properties": properties,
                    "additionalProperties": false,
                }),
            );
            doc.insert("$defs".to_string(), serde_json::Value::Object(defs));
        }
    }
    document
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_control_is_a_builtin_boolean_defaulting_true() {
        let schema = schema(&[]);
        let field = &schema["properties"]["harness_control"];
        assert_eq!(field["type"], "boolean");
        assert_eq!(field["default"], "true");
    }

    #[test]
    fn flatten_harness_control_false() {
        let mut args = protocol::Args::new();
        flatten(&serde_json::json!({"harness_control": false}), &mut args).unwrap();
        assert_eq!(args.word("harness_control"), Some("false"));
    }
}
