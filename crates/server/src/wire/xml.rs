//! The XML result codec: a tool answer as an XML envelope, string values verbatim in CDATA.

use serde_json::Value;

use super::ResultCodec;

/// The XML wire: an envelope of elements, every string verbatim inside CDATA.
pub struct Xml;

impl ResultCodec for Xml {
    fn text(&self, output: &Value) -> String {
        match output {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }

    /// Renders the answer as an XML envelope; a blank answer projects nothing.
    ///
    /// # Invariant
    ///
    /// Every string, top-level or nested in an object or array, is verbatim inside
    /// CDATA, with any literal closing sequence split so it cannot end the section
    /// early; the rendering is deterministic, so replaying one answer yields the same
    /// bytes and the prefix cache holds.
    fn wire_text(&self, answer: &Value, _main_path: &str) -> Option<String> {
        let body = match answer {
            Value::Null => return None,
            Value::String(text) if text.trim().is_empty() => return None,
            Value::Object(map) if map.is_empty() => return None,
            Value::Object(map) => map.iter().map(|(key, val)| element(key, val)).collect(),
            other => value_body(other),
        };
        Some(format!("<tool_result>{body}</tool_result>"))
    }
}

/// One field as an element: its name around the value's own body.
fn element(key: &str, value: &Value) -> String {
    format!("<{key}>{}</{key}>", value_body(value))
}

/// A value's body: strings and structured values verbatim in CDATA, scalars bare.
///
/// # Invariant
///
/// An object recurses into one element per key and an array into one `<item>` per
/// element, so no nesting is ever JSON-escaped -- every string reaches the wire as its
/// own bytes.
fn value_body(value: &Value) -> String {
    match value {
        Value::String(text) => cdata(text),
        Value::Null => String::new(),
        Value::Number(_) | Value::Bool(_) => value.to_string(),
        Value::Object(map) => map.iter().map(|(key, val)| element(key, val)).collect(),
        Value::Array(items) => items.iter().map(|item| element("item", item)).collect(),
    }
}

/// A verbatim CDATA section; a literal closing sequence is split so it cannot end early.
fn cdata(text: &str) -> String {
    format!("<![CDATA[{}]]>", text.replace("]]>", "]]]]><![CDATA[>"))
}
