//! The model-facing wire codec: renders the text a model reads from structured tool
//! state. See the XML design note.

use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

mod call;
mod xml;
pub use call::NativeJson;
pub use xml::Xml;

/// How a wire's raw tool-call arguments become a form a later request can carry back.
///
/// # Invariant
///
/// One codec owns the repair of its own wire's arguments, so the JSON and XML wires
/// clean their calls by their own rules and never by another's.
pub trait CallCodec {
    /// The arguments as text a later request can carry back; always parseable.
    fn repair(&self, raw: &str) -> String;
}

/// How a tool answer becomes model-facing text.
///
/// # Invariant
///
/// One codec owns both primitives, the plain text and the wire rendering, so every
/// wire renders one answer the same way at each seam.
pub trait ResultCodec {
    /// The answer as text: a string as it is, a document as its JSON.
    fn text(&self, output: &Value) -> String;

    /// The answer as model-facing wire text; a blank answer projects nothing.
    fn wire_text(&self, answer: &Value, main_path: &str) -> Option<String>;
}

/// The JSON wire: an envelope with one verbatim field appended below it.
pub struct JsonUnescape;

impl ResultCodec for JsonUnescape {
    fn text(&self, output: &Value) -> String {
        match output {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }

    /// Projects one string below its JSON; a missing, non-string or blank path changes
    /// nothing.
    ///
    /// # Invariant
    ///
    /// The projection states a value the answer already carries, never one it invents: a
    /// string with nothing in it keeps its own spelling, because a placeholder with no text
    /// below it reads as the tool having said those very words.
    ///
    /// # Invariant
    ///
    /// The line between the envelope and the text names the pointer it projects and says
    /// what the rest of the answer is, so a reader that knows nothing of this projection
    /// still knows which field the text belongs to.
    fn wire_text(&self, result: &Value, path: &str) -> Option<String> {
        let text = result.pointer(path)?.as_str()?;
        if text.trim().is_empty() {
            return None;
        }
        let mut projected = result.clone();
        *projected.pointer_mut(path)? = Value::String("<unescape>".into());
        Some(format!(
            "{}\n<unescape {path}: the text below, to the end, is that field's value>\n{text}",
            projected.to_string()
        ))
    }
}

/// The result wire this process renders with.
#[derive(Debug, Clone, Copy)]
pub enum Codec {
    Json,
    Xml,
}

impl ResultCodec for Codec {
    fn text(&self, output: &Value) -> String {
        match self {
            Codec::Json => JsonUnescape.text(output),
            Codec::Xml => Xml.text(output),
        }
    }

    fn wire_text(&self, answer: &Value, main_path: &str) -> Option<String> {
        match self {
            Codec::Json => JsonUnescape.wire_text(answer, main_path),
            Codec::Xml => Xml.wire_text(answer, main_path),
        }
    }
}

static JSON_CODEC: Codec = Codec::Json;
static XML_CODEC: Codec = Codec::Xml;
static XML_WIRE: AtomicBool = AtomicBool::new(false);

/// Installs the result wire a config names; `xml` selects XML, anything else JSON.
///
/// # Invariant
///
/// An atomic choice, so a config refresh re-installs it without a lock and a projection
/// reads a whole codec, never a half-written one.
pub fn install(choice: &str) {
    XML_WIRE.store(choice.trim() == "xml", Ordering::Relaxed);
}

/// The result codec this process renders with; JSON until a config installs XML.
pub fn codec() -> &'static Codec {
    if XML_WIRE.load(Ordering::Relaxed) {
        &XML_CODEC
    } else {
        &JSON_CODEC
    }
}
