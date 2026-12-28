//! Capping what a tool answers with, and spilling the whole of it to a file.
//!
//! See `docs/notes/server-tools-bash.md`.

use std::path::Path;

use serde_json::Value;

/// Where the whole of a capped output is written, and how its path is spelled.
///
/// # Invariant
///
/// The cap runs in the harness and nowhere else, and the file lands on this machine
/// whatever machine the program ran on: a reader standing on a peer is given
/// `remote://local/<absolute>`, because a bare path would stand in that peer's own
/// directory. See `docs/notes/server-remote.md`.
pub struct Place<'a> {
    pub dir: &'a Path,
    /// `true` when the reader stands on a peer, so the path must name this machine.
    pub peer: bool,
}

/// Caps a call's answer: over `max` characters the answer is the notice alone.
///
/// # Invariant
///
/// Characters, not bytes: a cap is a length somebody stated, and the notice says what
/// it took away in the same unit. Counting bytes makes a call's number mean something
/// else in every language but English.
///
/// # Invariant
///
/// What is spilled is the WHOLE output, and the file holds the output itself rather
/// than the tool's JSON envelope: the model reads what the program printed, and the
/// newlines it printed are the newlines in the file. See `docs/notes/server-tools-mod.md`.
pub fn cap_output(
    prompts: &crate::prompts::Prompts,
    text: &str,
    max: usize,
    place: Option<&Place>,
    label: &str,
) -> String {
    let total = text.chars().count();
    if max == 0 || total <= max {
        return text.to_string();
    }
    let spilled = place.and_then(|place| spill(place, label, text));
    let total = total.to_string();
    let cap = max.to_string();
    match &spilled {
        Some(path) => prompts.render(
            "output_cap",
            &[
                ("total", total.as_str()),
                ("cap", cap.as_str()),
                ("path", path.as_str()),
            ],
        ),
        None => prompts.render(
            "output_omitted",
            &[("total", total.as_str()), ("cap", cap.as_str())],
        ),
    }
}

/// Caps a tool's answer: a SPEC `Result` has its `output` capped, a command's answer
/// measured whole.
///
/// # Invariant
///
/// One reader of both envelopes. SPEC's `Result` is a channel tool's: `output` is the
/// payload and the rest are facts about the channel. A command's answer is
/// `{ok, result}`: `ok` is the verdict and `result` is the command's own return
/// value, measured whole. Over the cap the answer is its `ok` and the notice alone.
pub fn cap_answer(
    prompts: &crate::prompts::Prompts,
    answer: &Value,
    max: usize,
    place: &Place,
    label: &str,
) -> Value {
    if max == 0 {
        return answer.clone();
    }
    let Value::Object(envelope) = answer else {
        return capped_value(prompts, answer, max, place, label);
    };
    if envelope.contains_key("id") {
        let Some(output) = envelope.get("output") else {
            return answer.clone();
        };
        let (payload, card) = payload_of(output);
        if payload.chars().count() <= max {
            return answer.clone();
        }
        let notice = cap_output(prompts, &payload, max, Some(place), label);
        let mut capped = envelope.clone();
        capped.insert("output".to_string(), replaced(card, notice));
        return Value::Object(capped);
    }
    if let Some(ok) = envelope.get("ok") {
        let result = envelope.get("result").cloned().unwrap_or(Value::Null);
        let payload = crate::tools::answer_text(&result);
        if payload.chars().count() <= max {
            return answer.clone();
        }
        let notice = cap_output(prompts, &payload, max, Some(place), label);
        let mut capped = serde_json::Map::new();
        capped.insert("ok".to_string(), ok.clone());
        capped.insert("result".to_string(), Value::String(notice));
        return Value::Object(capped);
    }
    capped_value(prompts, answer, max, place, label)
}

/// A tool answer with no envelope is its own payload: a string, or a document whose
/// `text` is one.
fn capped_value(
    prompts: &crate::prompts::Prompts,
    answer: &Value,
    max: usize,
    place: &Place,
    label: &str,
) -> Value {
    let (payload, card) = payload_of(answer);
    if payload.chars().count() <= max {
        return answer.clone();
    }
    let notice = cap_output(prompts, &payload, max, Some(place), label);
    replaced(card, notice)
}

/// The notice in place of a payload, a page keeping its card.
fn replaced(card: Option<serde_json::Map<String, Value>>, notice: String) -> Value {
    match card {
        Some(mut card) => {
            card.insert("text".to_string(), Value::String(notice));
            Value::Object(card)
        }
        None => Value::String(notice),
    }
}

/// What a `Result`'s output carries, and the card around a page's text.
fn payload_of(output: &Value) -> (String, Option<serde_json::Map<String, Value>>) {
    match output {
        Value::String(text) => match page_of(text) {
            Some((page, card)) => (page, Some(card)),
            None => (text.clone(), None),
        },
        Value::Object(card) => match card.get("text").and_then(Value::as_str) {
            Some(page) => (page.to_string(), Some(card.clone())),
            None => (output.to_string(), None),
        },
        other => (other.to_string(), None),
    }
}

/// A page document's text and the facts beside it, when the string is one.
fn page_of(text: &str) -> Option<(String, serde_json::Map<String, Value>)> {
    if !text.starts_with('{') {
        return None;
    }
    let Value::Object(card) = serde_json::from_str::<Value>(text).ok()? else {
        return None;
    };
    let page = card.get("text")?.as_str()?.to_string();
    card.get("path")?;
    Some((page, card))
}

/// Writes the whole output under the place's directory, returning the path as a reader
/// of that machine spells it.
fn spill(place: &Place, label: &str, text: &str) -> Option<String> {
    if std::fs::create_dir_all(place.dir).is_err() {
        return None;
    }
    let safe = slug(label);
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = place.dir.join(format!("{safe}-{stamp}.out"));
    if std::fs::write(&path, text).is_err() {
        return None;
    }
    Some(spelled(&path, place.peer))
}

/// The path a reader can open: forward slashes, and this machine named when the reader
/// stands on a peer.
fn spelled(path: &Path, peer: bool) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if peer {
        format!("remote://local/{text}")
    } else {
        text
    }
}

/// Turns a label into one path component, keeping Unicode alphanumerics.
///
/// See `docs/notes/server-tools-bash.md`.
fn slug(label: &str) -> String {
    const MAX_CHARS: usize = 48;
    let mut out = String::new();
    let mut chars = 0;
    let mut last_was_dash = false;
    for c in label.chars() {
        // Unicode-aware on purpose: it keeps CJK and accents and still drops `/`, `:` and spaces.
        let kept = if c.is_alphanumeric() || c == '_' {
            c
        } else {
            '-'
        };
        if kept == '-' {
            // Collapse runs, and never start a name with one.
            if last_was_dash || out.is_empty() {
                continue;
            }
            last_was_dash = true;
        } else {
            last_was_dash = false;
        }
        if chars >= MAX_CHARS {
            break;
        }
        chars += 1;
        out.push(kept);
    }
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        "output".to_string()
    } else {
        out
    }
}
