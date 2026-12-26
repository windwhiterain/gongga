//! Capping what a tool answers with, and spilling the whole of it to a file.
//!
//! See `docs/notes/server-tools-bash.md`.

use std::path::Path;

use serde_json::{Value, json};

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

/// Caps a call's answer: over `max` the notice alone replaces it, except a page, cut to
/// whole lines (`cut_page`).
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

/// Caps a tool's answer: a SPEC `Result` has its `output` capped, the rest kept.
///
/// # Invariant
///
/// One reader of the `Result` shape, so the answer a call returns and the notice a
/// channel owes its session are capped by the same rule. `output` is the payload -- a
/// string, or a document, whose `text` is the payload; `id`, `time`, `waited`,
/// `matched` and `exit` are facts about the channel and are not what the model reads.
///
/// # Invariant
///
/// A page answer (`read`'s `{text, first, returned, total_lines, whole}`) is not
/// replaced by the notice: over the cap it is cut to the whole lines that fit and stays
/// a page, `whole` false and `next` the offset that continues it. A page whose first
/// line alone is over the cap has no line boundary to cut at and takes the notice. See
/// `docs/notes/server-tools-mod.md`.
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
    let (envelope, output, field) = match result_split(answer) {
        Some((envelope, output, field)) => (Some(envelope), output, field),
        None => (None, answer.clone(), "output"),
    };
    let (payload, card) = payload_of(&output);
    if payload.chars().count() <= max {
        return answer.clone();
    }
    let replaced = match card {
        Some(card) => match cut_page(&card, max) {
            Some(page) => page,
            None => {
                let notice = cap_output(prompts, &payload, max, Some(place), label);
                let mut card = card;
                card.insert("text".to_string(), Value::String(notice));
                Value::Object(card)
            }
        },
        None => Value::String(cap_output(prompts, &payload, max, Some(place), label)),
    };
    match envelope {
        Some(mut envelope) => {
            envelope.insert(field.to_string(), replaced);
            Value::Object(envelope)
        }
        None => replaced,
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

/// A page cut to the cap: the whole lines that fit, and `next`, the continuing offset.
///
/// # Invariant
///
/// A page card states `first`, `returned`, `total_lines` and `whole` beside `text`, and
/// its text is exactly the lines returned. A card without them, or with no whole line
/// that fits, takes the notice: a line is never split, so `first + returned` is always
/// the next line. See `docs/notes/server-tools-mod.md`.
fn cut_page(card: &serde_json::Map<String, Value>, max: usize) -> Option<Value> {
    let text = card.get("text")?.as_str()?;
    let first = card.get("first")?.as_u64()?;
    let returned = usize::try_from(card.get("returned")?.as_u64()?).ok()?;
    card.get("total_lines")?.as_u64()?;
    card.get("whole")?.as_bool()?;
    let lines = python_lines(text);
    if lines.len() != returned {
        return None;
    }
    let mut kept = 0usize;
    let mut used = 0usize;
    for line in &lines {
        let length = line.chars().count();
        if used + length > max {
            break;
        }
        used += length;
        kept += 1;
    }
    if kept == 0 || kept >= lines.len() {
        return None;
    }
    let mut page = card.clone();
    page.insert("text".to_string(), Value::String(lines[..kept].concat()));
    page.insert("returned".to_string(), json!(kept));
    page.insert("whole".to_string(), Value::Bool(false));
    page.insert("next".to_string(), json!(first + kept as u64));
    Some(Value::Object(page))
}

/// A page's lines by the file skill's `_lines` split (Python `splitlines`, endings kept).
fn python_lines(text: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    let mut chars = text.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        let boundary = match c {
            '\n' | '\u{000b}' | '\u{000c}' | '\u{001c}' | '\u{001d}' | '\u{001e}' | '\u{0085}'
            | '\u{2028}' | '\u{2029}' => true,
            '\r' => {
                if matches!(chars.peek(), Some((_, '\n'))) {
                    chars.next();
                }
                true
            }
            _ => false,
        };
        if boundary {
            let end = chars.peek().map_or(text.len(), |&(index, _)| index);
            lines.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// An answer split into the envelope the cap keeps and the field it replaces.
///
/// # Invariant
///
/// SPEC's `Result` is a channel tool's answer and carries `output`; a command's own
/// answer carries `message`. A capped command keeps its `ok` and its `data`.
fn result_split(answer: &Value) -> Option<(serde_json::Map<String, Value>, Value, &'static str)> {
    let Value::Object(envelope) = answer else {
        return None;
    };
    if envelope.get("id").is_some() {
        let output = envelope.get("output")?.clone();
        return Some((envelope.clone(), output, "output"));
    }
    envelope.get("ok")?;
    let output = envelope.get("message")?.clone();
    Some((envelope.clone(), output, "message"))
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
