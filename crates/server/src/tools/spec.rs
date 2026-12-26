//! What a home's config declares: a tool's row, and what a channel's name is.
//!
//! See `docs/notes/server-tools-spec.md`.
//!
//! # Invariant
//!
//! Everything said about a tool is here: its name, its arguments, their sentences,
//! and every flag the call layer obeys. The code holds the command that runs.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::session::Machine;

/// The type an argument is written as when the row does not say: a word.
fn string_type() -> String {
    "str".to_string()
}

fn yes() -> bool {
    true
}

/// One argument of one tool, in the order the row lists it.
///
/// # Invariant
///
/// An order, not a table: the position an argument takes on an operator's line is
/// the row's, so the two surfaces spell one call the same way.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Argument {
    /// The name both the model and the operator spell.
    pub name: String,
    /// SPEC's type in SPEC's spelling: `time`, `list[str]`, `optional[...]`, or a `|`.
    /// `protocol::argtype` maps it to JSON.
    #[serde(rename = "type", default = "string_type")]
    pub kind: String,
    /// What an `array` argument's elements are. Only arrays have one.
    #[serde(default)]
    pub items: Option<String>,
    /// Whether a call that omits it is refused.
    #[serde(default)]
    pub required: bool,
    /// Where it sits on an operator's line, counting from one. Omitted is a switch
    /// an operator spells by name.
    #[serde(default)]
    pub positional: Option<usize>,
    /// What an operator is shown as the value's shape: `name`, `path`, and so on.
    #[serde(default)]
    pub hint: Option<String>,
    /// What a front-end completes this value against, as the row states it.
    ///
    /// # Invariant
    ///
    /// `None` is "the row states none": [`Argument::completion`] then answers what
    /// the argument's type says, which is one table for tools, commands and skills.
    #[serde(default)]
    pub completion: protocol::CompletionSource,
    /// Example values, when the schema publisher supplies them.
    #[serde(default)]
    pub examples: Vec<String>,
    /// What the model reads about this argument.
    #[serde(default)]
    pub sentence: Option<String>,
}

impl Argument {
    /// What a front-end completes this value against: the row's answer, else its type's.
    pub fn completion(&self) -> protocol::CompletionSource {
        match &self.completion {
            protocol::CompletionSource::None => protocol::argtype::completed(&self.kind).0,
            stated => stated.clone(),
        }
    }

    /// The placeholder an operator sees: the row's, else the one its type names.
    pub fn hint(&self) -> Option<String> {
        self.hint
            .clone()
            .or_else(|| protocol::argtype::completed(&self.kind).1)
    }
}

/// Which machine a tool's paths belong to, as the row spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    #[default]
    Local,
    Remote,
}

impl Side {
    pub fn machine(self) -> Machine {
        match self {
            Side::Local => Machine::Local,
            Side::Remote => Machine::Remote,
        }
    }
}

/// What a name is, as `[channel.<name>]` declares it.
///
/// # Invariant
///
/// The one place a name is known: how it starts and how a reply is framed. Every name
/// is a program -- the command layer is reached by a tool call, not by a channel. A name
/// absent here is raw.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelSpec {
    /// Other program names that use this row's spawning and framing.
    #[serde(default)]
    pub alias: Vec<String>,
    /// The words the program is started with, when a call gives no `args` of its own.
    #[serde(default)]
    pub spawn: Vec<String>,
    /// How an `input` is spelled: `{{input}}` stands where the input goes, and
    /// `{{sentinel}}` where this frame's marker goes.
    #[serde(default)]
    pub write: Option<String>,
    /// What ends a reply, when the call states no `until`.
    #[serde(default)]
    pub until: Option<String>,
    /// Whether the marker's own tail carries the status, which is then dropped from
    /// the window.
    #[serde(default)]
    pub exit_from_marker: bool,
}

/// One tool, exactly as one row under `[tools]` declares it.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolSpec {
    /// The command this row hands its arguments to, by name.
    pub cmd: String,
    /// Which machine its paths belong to, and which twin it is.
    #[serde(default)]
    pub machine: Side,
    /// What the tool is, in the one sentence the model reads.
    #[serde(default)]
    pub summary: Option<String>,
    /// Its arguments, in the order an operator spells them.
    #[serde(default)]
    pub parameters: Vec<Argument>,
    /// Whether calling this tool is itself a change to the workspace, which is what
    /// a session that only looks refuses.
    #[serde(default)]
    pub writes: bool,
    /// Whether the model is offered this tool; the command layer reaches all of them.
    #[serde(default = "yes")]
    pub offered: bool,
    /// Arguments the row supplies itself, so a tool can be a filled-in face of a command.
    #[serde(default)]
    pub preset: serde_json::Map<String, Value>,
    /// The row's own list is the whole surface: no `input`, `id`, `wait` or
    /// `until`. See `docs/notes/server-tools-spec.md`.
    #[serde(default)]
    pub stateless: bool,
}

impl ToolSpec {
    /// The row as the declared function it forwards to re-states it.
    ///
    /// # Invariant
    ///
    /// The function states the command's words: its docstring's first paragraph is the
    /// tool's description, its signature names the arguments and says which are required,
    /// its `Args:` entries are their sentences. The row adds only what a signature cannot
    /// carry -- a hint, a place on an operator's line. A kind or sentence it states is
    /// ignored: the function is the one statement of both.
    pub fn from_declared(self, declared: &crate::tools::DeclaredFunction) -> Self {
        let parameters = declared
            .arguments
            .iter()
            .map(|given| {
                let said = self.parameters.iter().find(|row| row.name == given.name);
                if let Some(said) = said.filter(|said| !given.kind.is_empty() && said.kind != given.kind)
                {
                    tracing::debug!(
                        argument = %given.name,
                        said = %said.kind,
                        function = %given.kind,
                        "this argument is typed by the function it forwards to: the row's kind is ignored"
                    );
                }
                if let Some(said) = said.filter(|said| said.sentence.is_some()) {
                    tracing::debug!(
                        argument = %given.name,
                        row = %said.sentence.as_deref().unwrap_or_default(),
                        "this argument's sentence is the function's docstring: the row's is ignored"
                    );
                }
                Argument {
                    name: given.name.clone(),
                    // Empty is the function naming no type, which is an untyped argument.
                    kind: given.kind.clone(),
                    items: given.items.clone(),
                    required: given.required,
                    positional: said.and_then(|said| said.positional),
                    hint: said
                        .and_then(|said| said.hint.clone())
                        .or_else(|| given.hint.clone()),
                    completion: said
                        .map(|said| said.completion.clone())
                        .unwrap_or_default(),
                    sentence: given.sentence.clone(),
                    examples: said
                        .map(|said| said.examples.clone())
                        .unwrap_or_default(),
                }
            })
            .collect();
        for row in &self.parameters {
            if !declared
                .arguments
                .iter()
                .any(|given| given.name == row.name)
            {
                tracing::debug!(
                    argument = %row.name,
                    "this argument is not one the function takes: the row's is dropped"
                );
            }
        }
        if self.stateless {
            let only: Vec<Argument> = self.parameters.clone();
            return Self {
                parameters: only,
                ..self
            };
        }
        Self {
            summary: declared.summary.clone(),
            parameters,
            ..self
        }
    }

    /// The canonical schema: what the row declares, used for coercion and validation.
    pub fn schema(&self) -> Value {
        let mut properties = serde_json::Map::new();
        let mut required: Vec<String> = Vec::new();
        for argument in &self.parameters {
            // A pinned argument is the row's, so it is never the model's to state.
            if self.preset.contains_key(&argument.name) {
                continue;
            }
            let kind = argument.kind.as_str();
            let name = &argument.name;
            // SPEC's spelling, mapped once. A kind nothing named is a property with no type.
            let mut property = match protocol::argtype::schema_types(kind) {
                _ if kind.trim().is_empty() => json!({}),
                Ok(types) if types.is_empty() => json!({}),
                Ok(types) if types.len() == 1 => json!({ "type": types[0] }),
                Ok(types) => json!({ "type": types }),
                Err(why) => panic!("the row for {name:?} says {why}"),
            };
            if let Some(items) = protocol::argtype::item_type(kind).or(argument.items.as_deref()) {
                property["items"] = json!({ "type": items });
            }
            if let Some(sentence) = &argument.sentence {
                property["description"] = Value::String(sentence.clone());
            }
            if !argument.examples.is_empty() {
                property["examples"] = json!(argument.examples);
            }
            properties.insert(argument.name.clone(), property);
            if argument.required {
                required.push(argument.name.clone());
            }
        }
        let mut schema = json!({
            "type": "object",
            "properties": Value::Object(properties),
            "additionalProperties": false,
        });
        if !required.is_empty() {
            schema["required"] = json!(required);
        }
        schema
    }

    /// The model-facing schema: coercible string-only arguments are offered as `any`.
    pub fn offered_schema(&self) -> Value {
        crate::json_schema::offered_schema(&self.schema())
    }

    /// The call's arguments with the row's own supplied, before the command reads them.
    ///
    /// # Invariant
    ///
    /// A pinned name is the row's: whatever the call sent for it is replaced. `{{name}}`
    /// standing as a whole value takes that argument's value and the name comes off; no
    /// string is spliced, so no quoting is invented. See `docs/notes/server-tools-spec.md`.
    pub fn filled(&self, mut args: Value) -> Result<Value, String> {
        if self.preset.is_empty() {
            return Ok(args);
        }
        let Some(table) = args.as_object_mut() else {
            return Ok(args);
        };
        let mut taken: Vec<String> = Vec::new();
        let mut pinned = serde_json::Map::new();
        for (name, value) in &self.preset {
            let mut value = value.clone();
            if let Err(missing) = substitute(&mut value, table, &mut taken) {
                return Err(format!(
                    "`{name}` is built from `{missing}`, which this call did not state"
                ));
            }
            pinned.insert(name.clone(), value);
        }
        for name in taken {
            table.remove(&name);
        }
        for (name, value) in pinned {
            table.insert(name, value);
        }
        Ok(args)
    }
}

/// Replaces every whole-value `{{name}}` with the argument it names, recording the name.
fn substitute(
    value: &mut Value,
    given: &serde_json::Map<String, Value>,
    taken: &mut Vec<String>,
) -> Result<(), String> {
    match value {
        Value::String(text) => {
            let Some(named) = text
                .strip_prefix("{{")
                .and_then(|rest| rest.strip_suffix("}}"))
                .map(str::to_string)
            else {
                return Ok(());
            };
            let name = named.trim();
            let Some(said) = given.get(name) else {
                return Err(name.to_string());
            };
            *value = said.clone();
            if !taken.iter().any(|held| held == name) {
                taken.push(name.to_string());
            }
        }
        Value::Array(items) => {
            for item in items {
                substitute(item, given, taken)?;
            }
        }
        Value::Object(table) => {
            for item in table.values_mut() {
                substitute(item, given, taken)?;
            }
        }
        _ => {}
    }
    Ok(())
}
