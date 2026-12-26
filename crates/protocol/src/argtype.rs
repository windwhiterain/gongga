//! SPEC's argument types: the one table that says what a type is, in JSON.
//!
//! See `docs/notes/protocol-message.md`.

use serde_json::Value;

/// What a call said about one argument, read from the JSON object a call is.
pub fn given<'a>(args: &'a Value, key: &str) -> crate::Given<'a> {
    match args.get(key) {
        None => crate::Given::Nothing,
        Some(Value::Null) => crate::Given::Null,
        Some(value) => crate::Given::Value(value),
    }
}

/// The JSON Schema `type` a SPEC argument type is: `optional[path]` is a string that
/// may be `null`.
///
/// # Invariant
///
/// One table, three readers: the schema a model is offered, the check a call is held
/// to, and the value an operator's typed line becomes. `any` is the published shape
/// of a coercible string argument; a spelling this table does not know is an error,
/// never a silent `string`.
pub fn schema_types(spec: &str) -> Result<Vec<&'static str>, String> {
    let mut found: Vec<&'static str> = Vec::new();
    for part in union(spec) {
        let (part, optional) = optional_of(&part);
        for one in base(&part)? {
            push(&mut found, one);
        }
        if optional {
            push(&mut found, "null");
        }
    }
    Ok(found)
}

/// Whether a stated `null` is a value this type admits.
pub fn admits_null(spec: &str) -> Result<bool, String> {
    if spec.trim() == "any" {
        return Ok(true);
    }
    Ok(schema_types(spec)?.contains(&"null"))
}

/// What a `list[...]` holds, when it says: `list[str]` holds strings.
pub fn item_type(spec: &str) -> Option<&'static str> {
    let inner = item_spec(spec)?;
    schema_types(inner)
        .ok()
        .and_then(|types| types.first().copied())
}

/// The type a `list[...]` holds, spelled as its own type: `list[str]` holds `str`.
///
/// # Invariant
///
/// The inner text is a type in its own right -- a name, a union or a literal union --
/// and is read through the same table as any other spelling.
pub fn item_spec(spec: &str) -> Option<&str> {
    let text = spec.trim();
    text.strip_prefix("list[")
        .and_then(|r| r.strip_suffix(']'))
        .map(str::trim)
}

/// The values a literal-union type states, when every part of it is one.
///
/// # Invariant
///
/// SPEC spells a closed set as a union of its literals (`"cut" | "mask"`), and that
/// union is the whole declaration: a type that is not only literals states no set,
/// and no set is read off anything but the type.
pub fn literal_values(spec: &str) -> Option<Vec<String>> {
    if let Some(inner) = item_spec(spec) {
        return literal_values(inner);
    }
    let parts = union(spec);
    let mut values = Vec::new();
    for part in &parts {
        values.push(literal(part)?);
    }
    (!values.is_empty()).then_some(values)
}

/// One quoted literal a union states, unquoted; `None` for any other word.
fn literal(part: &str) -> Option<String> {
    let text = part.trim();
    if text.len() < 2 || !text.starts_with('"') || !text.ends_with('"') {
        return None;
    }
    serde_json::from_str::<String>(text).ok()
}

/// What a value of one SPEC type is completed from, and the placeholder an operator sees.
///
/// # Invariant
///
/// By SPEC's type, never by the argument's name: one type completes the same way in
/// a tool, a native command and a skill function. A type this table does not name
/// completes nothing and shows the argument's own name. A literal union's candidates
/// are its literals, which travel as the closed set and not as a completion list.
pub fn completed(spec: &str) -> (crate::CompletionSource, Option<String>) {
    if let Some(values) = literal_values(spec) {
        return (crate::CompletionSource::None, Some(values.join("|")));
    }
    let Some(name) = bare(spec) else {
        return (crate::CompletionSource::None, None);
    };
    let sourced =
        |source: crate::CompletionSource, hint: Option<&str>| (source, hint.map(str::to_string));
    match name.as_str() {
        "Session" | "SessionPath" => sourced(crate::CompletionSource::Sessions, Some("name")),
        "Channel" => sourced(crate::CompletionSource::Sessions, Some("path")),
        "path" => sourced(crate::CompletionSource::Paths, Some("path")),
        "Skill" => sourced(crate::CompletionSource::Skills, Some("name")),
        "Model" => sourced(crate::CompletionSource::Models, Some("name")),
        "Remote" => sourced(crate::CompletionSource::Remotes, Some("name")),
        "Subscription" => sourced(crate::CompletionSource::None, Some("name")),
        "Schedule" => sourced(crate::CompletionSource::None, Some("id")),
        "bool" | "boolean" => sourced(
            crate::CompletionSource::Static(vec!["true".to_string(), "false".to_string()]),
            Some("true|false"),
        ),
        _ => (crate::CompletionSource::None, None),
    }
}

/// The sticky entry one SPEC type is filled from, when it has one.
///
/// # Invariant
///
/// Sticky belongs to the type (SPEC: "use argument with certain type will set the
/// sticky value with corresponding type"), so the entry is named in lower snake case
/// after the type: `SessionPath` → `session_path`. Two types never share one, so a
/// command's fields cannot fill each other; `SessionConfig`'s is `config`, as it was.
pub fn sticky(spec: &str) -> Option<&'static str> {
    match bare(spec)?.as_str() {
        "Session" => Some("session"),
        "SessionPath" => Some("session_path"),
        "Subscription" => Some("subscription"),
        "Schedule" => Some("schedule"),
        "Channel" => Some("channel"),
        "Skill" => Some("skill"),
        "SessionConfig" => Some("config"),
        "Model" => Some("model"),
        "ModelConfig" => Some("model_config"),
        "Workspace" => Some("workspace"),
        "path" => Some("path"),
        "bool" | "boolean" => Some("bool"),
        "int" | "integer" | "time" => Some("int"),
        _ => None,
    }
}

/// The sticky entry a *named* SPEC type is filled from: a structured field's kind.
///
/// # Invariant
///
/// A named type only: a leaf inside `SessionConfig` (`cwd: path`, `dream: bool`) carries
/// none, or a leaf's entry would beat the wider type's entry for the whole object.
/// See `docs/notes/server-session-config.md`.
pub fn named_sticky(spec: &str) -> Option<&'static str> {
    let name = bare(spec)?;
    if !name.chars().next().is_some_and(char::is_uppercase) {
        return None;
    }
    sticky(&name)
}

/// Whether a SPEC type is one file's path: `path` or `optional[path]`, nothing else.
///
/// # Invariant
///
/// By the type, never by the argument's name: `Channel` and `SessionPath` name a
/// session's namespace and a session's name, never a file, so a value of those is not
/// a link even though SPEC aliases both to `path` the type. See `docs/notes/protocol-message.md`.
pub fn is_path(spec: &str) -> bool {
    bare(spec).is_some_and(|name| name == "path")
}

/// Whether a SPEC type holds a list of file paths: `list[path]`.
pub fn is_path_list(spec: &str) -> bool {
    item_spec(spec).is_some_and(is_path)
}

/// The one type a spelling names: `optional[X]` is `X`, and a union names no one type.
fn bare(spec: &str) -> Option<String> {
    let parts = union(spec);
    if parts.len() != 1 {
        return None;
    }
    Some(optional_of(&parts[0]).0)
}

/// One word of an operator's line as the value its own argument declares.
///
/// # Invariant
///
/// A line spells every argument as text, and the shape is the argument's, not the
/// line's: a word an integer argument cannot hold is an error here rather than a string
/// that reaches the command as the wrong type.
pub fn value_of(spec: &str, word: &str) -> Result<Value, String> {
    if spec.trim() == "any" {
        return Ok(Value::String(word.to_string()));
    }
    let types = schema_types(spec)?;
    let text = word.trim();
    if types.contains(&"object") && text.starts_with('{')
        || types.contains(&"array") && text.starts_with('[')
    {
        return serde_json::from_str::<Value>(text)
            .map_err(|e| format!("{word:?} is not the JSON its argument takes: {e}"));
    }
    if types.contains(&"boolean")
        && let Ok(flag) = text.parse::<bool>()
    {
        return Ok(Value::Bool(flag));
    }
    if (types.contains(&"integer") || types.contains(&"number"))
        && let Ok(number) = text.parse::<serde_json::Number>()
    {
        return Ok(Value::Number(number));
    }
    if !types.contains(&"string") {
        return Err(format!("{word:?} is not one of the types {spec} takes"));
    }
    Ok(Value::String(word.to_string()))
}

/// The parts of a `|` union, ignoring the ones nested inside brackets or quotes.
fn union(spec: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut depth = 0;
    let mut quoted = false;
    let mut escaped = false;
    let mut part = String::new();
    for c in spec.trim().chars() {
        if escaped {
            escaped = false;
            part.push(c);
            continue;
        }
        if quoted && c == '\\' {
            escaped = true;
            part.push(c);
            continue;
        }
        if c == '"' {
            quoted = !quoted;
            part.push(c);
            continue;
        }
        if !quoted {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                '|' if depth == 0 => {
                    parts.push(part.trim().to_string());
                    part.clear();
                    continue;
                }
                _ => {}
            }
        }
        part.push(c);
    }
    parts.push(part.trim().to_string());
    parts.retain(|part| !part.is_empty());
    parts
}

/// `optional[X]` as `X` and a flag, and anything else as itself.
fn optional_of(spec: &str) -> (String, bool) {
    let text = spec.trim();
    for prefix in ["optional[", "option["] {
        if let Some(inner) = text.strip_prefix(prefix).and_then(|r| r.strip_suffix(']')) {
            return (inner.trim().to_string(), true);
        }
    }
    (text.to_string(), false)
}

/// The JSON types one SPEC type name is.
///
/// # Invariant
///
/// SPEC's aliases say what a value *is*, not how it travels: a `path`, a `Channel`, a
/// `Session`, a `Skill`, a `Pattern` and a `Range` are all strings, and a `Cmd`, an
/// `Event` and a `SessionConfig` are objects.
fn base(spec: &str) -> Result<Vec<&'static str>, String> {
    let name = spec.trim();
    let types: Vec<&'static str> = match name {
        "str" | "string" | "path" | "name" => vec!["string"],
        "Channel" | "Session" | "SessionPath" | "Skill" | "Subscription" | "Schedule"
        | "Pattern" | "Range" => {
            vec!["string"]
        }
        // SPEC's own names for the values a `SessionConfig` holds.
        "Thinking" | "Remote" => vec!["string"],
        "int" | "integer" | "time" => vec!["integer"],
        "float" | "number" => vec!["number"],
        "bool" | "boolean" => vec!["boolean"],
        "any" => vec![],
        "dict" | "dict[str, any]" | "object" | "Cmd" | "Event" | "SessionConfig" => vec!["object"],
        "Model" | "ModelConfig" | "Workspace" | "LiveCompact" | "ClientSessionConfig" => {
            vec!["object"]
        }
        other if other.starts_with("list[") || other == "array" => vec!["array"],
        other if other.starts_with("dict[") => vec!["object"],
        // A literal union's part is one of its quoted values, which is a string.
        other if literal(other).is_some() => vec!["string"],
        other => {
            return Err(format!(
                "{other:?} is not a type SPEC names: write one of str, int, number, bool, \
                 path, any, list[...], dict[...], optional[...], or a `|` of them"
            ));
        }
    };
    Ok(types)
}

fn push(found: &mut Vec<&'static str>, one: &'static str) {
    if !found.contains(&one) {
        found.push(one);
    }
}
