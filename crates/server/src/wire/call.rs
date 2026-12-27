//! The JSON call codec: repairs and parses a provider's tool-call arguments.

use serde_json::Value;

/// The call wire: the provider parses tool calls; arguments arrive as JSON text.
pub struct NativeJson;

impl NativeJson {
    /// The arguments a provider sent, as JSON a later request can carry back.
    ///
    /// # Invariant
    ///
    /// Always parses: a payload no rule fixes becomes `{}`. Providers do emit
    /// arguments that are not JSON -- bare values, a trailing comma, a tail cut off
    /// mid-key -- and one that cannot read its own output rejects the whole next
    /// request. Only the cheapest rule that parses wins.
    pub fn repair(&self, raw: &str) -> String {
        let raw = raw.trim();
        if raw.is_empty() {
            return "{}".to_string();
        }
        if serde_json::from_str::<Value>(raw).is_ok() {
            return raw.to_string();
        }
        let quoted = quote_bare_values(raw);
        let mut candidates = vec![
            drop_trailing_commas(raw),
            quoted.clone(),
            drop_trailing_commas(&quoted),
        ];
        candidates.extend(cut_incomplete_tail(&quoted));
        for candidate in candidates {
            if serde_json::from_str::<Value>(&candidate).is_ok() {
                return candidate;
            }
        }
        "{}".to_string()
    }

    /// The tool's parameters parsed from the JSON arguments; unreadable becomes `{}`.
    pub fn parse(&self, raw: &str, _schema: Option<&Value>) -> Value {
        serde_json::from_str(raw).unwrap_or_else(|_| serde_json::json!({}))
    }
}

/// The same text with commas before `}` or `]` removed, outside strings only.
fn drop_trailing_commas(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut in_str = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                    i += 2;
                    continue;
                }
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// The same text with a bare value after `:` wrapped in quotes, outside strings.
fn quote_bare_values(raw: &str) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len() + 16);
    let mut in_str = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(&next) = chars.get(i + 1) {
                    out.push(next);
                    i += 2;
                    continue;
                }
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
                i += 1;
            }
            ':' => {
                out.push(c);
                i += 1;
                while i < chars.len() && chars[i].is_whitespace() {
                    out.push(chars[i]);
                    i += 1;
                }
                if i < chars.len() && !starts_json_value(&chars[i..]) {
                    let start = i;
                    while i < chars.len() && !matches!(chars[i], ',' | '}' | ']' | '\n' | '\r') {
                        i += 1;
                    }
                    let token: String = chars[start..i].iter().collect();
                    out.push('"');
                    for ch in token.trim().chars() {
                        match ch {
                            '"' => out.push_str("\\\""),
                            '\\' => out.push_str("\\\\"),
                            _ => out.push(ch),
                        }
                    }
                    out.push('"');
                }
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Whether the text at `rest` already begins a JSON value, so no quote is added.
fn starts_json_value(rest: &[char]) -> bool {
    match rest.first() {
        Some('"' | '{' | '[' | '-' | '0'..='9') => true,
        Some(_) => ["true", "false", "null"].iter().any(|word| {
            let w: Vec<char> = word.chars().collect();
            rest.len() >= w.len() && rest[..w.len()] == w[..]
        }),
        None => true,
    }
}

/// The text cut back to its last complete pair and closed, when the tail is partial.
fn cut_incomplete_tail(raw: &str) -> Option<String> {
    if !raw.trim_start().starts_with('{') {
        return None;
    }
    let mut end = raw.len();
    while let Some(at) = raw[..end].rfind(',') {
        let candidate = format!("{}}}", raw[..at].trim_end());
        if serde_json::from_str::<Value>(&candidate).is_ok() {
            return Some(candidate);
        }
        end = at;
    }
    None
}
