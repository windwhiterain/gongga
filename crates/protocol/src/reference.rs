//! The `@` references a message may carry. See `docs/notes/protocol-reference.md`.

/// What a reference names, and the one spelling that names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reference {
    /// A picture, audio or video file, attached rather than described.
    Multimodal,
    /// A skill, replaced by its metadata.
    Skill,
    /// A file, left exactly as written.
    File,
    /// A session, left exactly as written.
    Session,
}

impl Reference {
    /// The four spellings, in the order a reader meets them.
    ///
    /// # Invariant
    ///
    /// The server parses these and the client completes them, so one list is what
    /// keeps a completed reference parseable.
    pub const ALL: [Reference; 4] = [
        Reference::Multimodal,
        Reference::Skill,
        Reference::File,
        Reference::Session,
    ];

    /// What one reference is called, between its `@` and its `(`.
    pub fn name(self) -> &'static str {
        match self {
            Reference::Multimodal => "multimodal",
            Reference::Skill => "skill",
            Reference::File => "file",
            Reference::Session => "session",
        }
    }

    /// The spelling that opens one: `@file(`, the value and its own `)` to follow.
    ///
    /// # Invariant
    ///
    /// The opening parenthesis is part of the spelling rather than punctuation after
    /// it: `@file` with no `(` names nothing, so a sentence that says `@file` is a
    /// sentence and not a reference to a file called nothing.
    pub fn prefix(self) -> &'static str {
        match self {
            Reference::Multimodal => "@multimodal(",
            Reference::Skill => "@skill(",
            Reference::File => "@file(",
            Reference::Session => "@session(",
        }
    }

    /// The kind `word` opens, when it opens one.
    pub fn of_prefix(word: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| word.starts_with(kind.prefix()))
    }
}

/// The prefix that names a machine inside a reference's own group.
///
/// # Invariant
///
/// One group and one value: `@file(remote://p/notes.md)` is a peer's file, and
/// `@file(notes.md)` is the session's. The server parses this and the client completes
/// it, so one spelling is what keeps a machine a caller picked parseable. See
/// `docs/notes/protocol-reference.md`.
pub fn meta_prefix() -> &'static str {
    "remote://"
}

/// The name that stands for the machine a reference is read on, when it must be said.
///
/// # Invariant
///
/// A bare value is the session's machine, so a caller holding a file of *this* machine's
/// has to say so: `@multimodal(remote://local/C:\x.png)` is the clipboard's own picture.
/// One name for it, shared by the parser that reads it and the window that writes it.
pub fn local_machine() -> &'static str {
    "local"
}

/// One reference as written: its kind, target value, `fps` and byte span.
///
/// # Invariant
///
/// `@kind(value)` is delimited by its parentheses, never by spaces or prose around
/// it; `written` is the one reader for both the server's resolver and the client's
/// link drawing. `value` is the trimmed, unquoted target alone: a `@multimodal`'s
/// `fps` member never rides in `value`.
#[derive(Debug, Clone, PartialEq)]
pub struct Written<'a> {
    /// Byte offset of the opening `@`.
    pub start: usize,
    /// Byte offset just past the closing `)`.
    pub end: usize,
    pub kind: Reference,
    /// The path or value the reference names, trimmed and unquoted.
    pub value: &'a str,
    /// Video sampling fps of a `@multimodal`; `None` on other kinds or when omitted.
    pub fps: Option<f64>,
}

/// The reference written at `start`, when one opens there: `start` is its `@`.
pub fn written(text: &str, start: usize) -> Option<Written<'_>> {
    let kind = Reference::of_prefix(text.get(start..)?)?;
    let (inner, end) = group(text, start + kind.prefix().len())?;
    let (value, fps) = match kind {
        Reference::Multimodal => multimodal_args(inner)?,
        _ => (unquote(inner.trim()), None),
    };
    if value.is_empty() {
        return None;
    }
    Some(Written {
        start,
        end,
        kind,
        value,
        fps,
    })
}

/// A `@multimodal` group's inner text as `(path, fps)`.
///
/// # Invariant
///
/// The first member is the path, bare or quoted; `fps` is the only keyword after
/// it and appears at most once (`fps = <float>`). A bare path with a comma in it
/// must be quoted. A lone trailing comma is forgiven (the key completion's comma
/// rule), a double comma, an unknown key or a non-positive/non-finite `fps` is not:
/// the whole group is refused rather than half-read.
pub fn multimodal_args(inner: &str) -> Option<(&str, Option<f64>)> {
    let parts = top_level_members(inner);
    let path = unquote(parts.first()?.trim());
    if path.is_empty() {
        return None;
    }
    let mut fps = None;
    for (at, part) in parts.iter().enumerate().skip(1) {
        let member = part.trim();
        if member.is_empty() {
            if at + 1 == parts.len() {
                continue;
            }
            return None;
        }
        let (key, value) = member.split_once('=')?;
        if key.trim() != "fps" || fps.is_some() {
            return None;
        }
        let parsed: f64 = value.trim().parse().ok()?;
        if !parsed.is_finite() || parsed <= 0.0 {
            return None;
        }
        fps = Some(parsed);
    }
    Some((path, fps))
}

/// `inner` split at top-level commas, outside quotes and nested parentheses.
fn top_level_members(inner: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    for (at, c) in inner.char_indices() {
        if let Some(opened) = quote {
            if c == opened {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(&inner[start..at]);
                start = at + 1;
            }
            _ => {}
        }
    }
    out.push(&inner[start..]);
    out
}

/// Every reference `text` carries, oldest first.
///
/// # Invariant
///
/// A `@` that opens nothing does not hold the walk: the next reference may open inside
/// the same word, so the cursor steps past one byte and goes on looking.
pub fn written_all(text: &str) -> Vec<Written<'_>> {
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(index) = text[cursor..].find('@') {
        let start = cursor + index;
        cursor = start + 1;
        let Some(found) = written(text, start) else {
            continue;
        };
        cursor = found.end;
        out.push(found);
    }
    out
}

/// A value split at its machine prefix: `remote://p/x` is peer `p` and `x`.
///
/// # Invariant
///
/// Read only when the prefix is complete -- a name and a `/` after it. A value that
/// merely starts with those letters is a path that starts with those letters.
pub fn split_machine(value: &str) -> (Option<&str>, &str) {
    let Some(rest) = value.strip_prefix(meta_prefix()) else {
        return (None, value);
    };
    let Some((name, path)) = rest.split_once('/') else {
        return (None, value);
    };
    let name = name.trim();
    if name.is_empty() {
        return (None, value);
    }
    (Some(name), path)
}

/// The value of the group whose `(` is the byte before `open`, and the byte just past
/// its `)`.
///
/// # Invariant
///
/// A group is read, not searched for: `(` opens one and `)` closes it, nested ones
/// count, and a quoted run carries its own -- so a name holding either character is
/// written as it is. A group with no closing `)` is not a reference at all: the operator
/// is still typing, and prose is not a hole.
pub fn group(text: &str, open: usize) -> Option<(&str, usize)> {
    // The `(` is behind `open`, so this group is already one deep.
    let mut depth = 1usize;
    let mut quote: Option<char> = None;
    for (at, c) in text[open..].char_indices() {
        if let Some(opened) = quote {
            if c == opened {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&text[open..open + at], open + at + c.len_utf8()));
                }
            }
            _ => {}
        }
    }
    None
}

/// A value written in quotes, without them: the way to name something that itself starts
/// or ends with a space.
pub fn unquote(value: &str) -> &str {
    for quote in ['"', '\'', '`'] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}
