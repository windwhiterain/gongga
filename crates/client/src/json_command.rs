//! The `/name{...}` command form: one JSON object carries every argument.
//!
//! See `docs/notes/client-complete.md`.
//!
//! # Invariant
//!
//! One grammar, read two ways: the submission parses the object strictly, while
//! the completion splits the same text tolerantly, so a half-typed line is a
//! place to offer candidates and never an error. The name and the object are
//! split here once, and both readers use that split, so the popup replaces exactly
//! the text the parser will bind.

use protocol::{Args, CommandSpec};
use serde_json::{Map, Value};

/// Splits the text after `/` into the command name and the argument text.
///
/// # Invariant
///
/// The name runs to the first `{` or whitespace; the tail is what follows with
/// leading whitespace removed. Tolerant by contract: an unfinished line still
/// splits, because the completion reads it on every keystroke.
pub fn split(rest: &str) -> (String, String) {
    let end = rest
        .find(|c: char| c == '{' || c.is_whitespace())
        .unwrap_or(rest.len());
    let name = rest[..end].to_string();
    let tail = rest[end..].trim_start().to_string();
    (name, tail)
}

/// The skill and function a command path names.
///
/// # Invariant
///
/// The path is the skill namespace, not a filesystem path: `skills/<skill>/<function>`
/// maps to SPEC's `Cmd.skill` and `Cmd.name`. Splitting at the last slash lets a
/// skill's own declared name contain slashes without making the function ambiguous.
pub fn skill_command(name: &str) -> Option<(&str, &str)> {
    let (skill, function) = name.strip_prefix("skills/")?.rsplit_once('/')?;
    (!skill.is_empty() && !function.is_empty()).then_some((skill, function))
}

/// Whether a published row is the command this spelling names.
///
/// # Invariant
///
/// A bare name keeps its old exact meaning. A skill path must match both fields of
/// the row, so two skills publishing the same function remain distinct commands.
pub fn matches(spec: &CommandSpec, name: &str) -> bool {
    match skill_command(name) {
        Some((skill, function)) => spec.skill.as_deref() == Some(skill) && spec.name == function,
        None => spec.name == name,
    }
}

/// The skill path spelling of a published row, when it has a skill.
pub fn skill_spelling(spec: &CommandSpec) -> Option<String> {
    spec.skill
        .as_deref()
        .map(|skill| format!("skills/{skill}/{}", spec.name))
}

/// Whether the argument text opens the one JSON object this form spells.
pub fn is_json(tail: &str) -> bool {
    tail.starts_with('{')
}

/// A command line's tokens, every JSON value read whole.
///
/// # Invariant
///
/// A JSON object or array outside shell quotes is measured by the JSON parser to
/// its end and kept as one token, so the spaces inside it stay inside it; quoted
/// text is left as the shell reads it. The parser, not a brace count, decides
/// where a JSON value ends. See `docs/notes/client-window-input.md`.
pub fn split_tokens(command: &str) -> Result<Vec<String>, String> {
    let mut protected = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut iter = command.char_indices();
    while let Some((at, c)) = iter.next() {
        if let Some(q) = quote {
            protected.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' && q == '"' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                protected.push(c);
            }
            '{' | '[' => {
                let rest = &command[at..];
                let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
                match stream.next() {
                    Some(Ok(_)) => {
                        let end = at + stream.byte_offset();
                        protected.push_str(&shell_words::quote(&command[at..end]));
                        for (j, ch) in iter.by_ref() {
                            if j + ch.len_utf8() >= end {
                                break;
                            }
                        }
                    }
                    _ => protected.push(c),
                }
            }
            _ => protected.push(c),
        }
    }
    shell_words::split(&protected).map_err(|e| format!("unparsable input: {e}"))
}

/// Parses the argument text as the one object it must be.
///
/// # Invariant
///
/// Forgiving in one thing only: the trailing comma a person's typing leaves
/// before a closer, which the wire does not carry but a keyboard does. Anything
/// else is refused with the parser's own reason, and a text that parses as it
/// stands is never rewritten. See `docs/notes/client-complete.md`.
pub fn parse_object(tail: &str) -> Result<Map<String, Value>, String> {
    let value: Value = crate::json_text::parse_lenient(tail)
        .ok_or_else(|| format!("the arguments must be one JSON object: {}", reason(tail)))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err("the arguments must be a JSON object: {...}".to_string()),
    }
}

/// Why `text` is not JSON, as the parser says it.
fn reason(text: &str) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(_) => "it is not one object".to_string(),
        Err(e) => e.to_string(),
    }
}

/// One JSON value as the wire carries it: a string is itself, anything else its
/// compact JSON text.
///
/// # Invariant
///
/// The same reading the server's `parse_cmd` gives a call's arguments, so a value
/// completed here is the value the server binds there.
pub fn word(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The object's fields as wire arguments.
pub fn args_of(map: &Map<String, Value>) -> Args {
    map.iter()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// Renders a command back into the one-object form, for the echoed line.
pub fn render(name: &str, map: &Map<String, Value>) -> String {
    format!("/{name}{}", Value::Object(map.clone()))
}
