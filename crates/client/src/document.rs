//! SPEC's `output: colored markdown`, turned into rows once, here.
//!
//! # Invariant
//!
//! What a front-end draws is finished: a row already fits its width and each run says how
//! it looks, so no front-end parses markdown. Two front-ends drawing one answer draw the
//! same rows, and nothing here drops text -- a code row too long for the width is broken,
//! never cut.

use unicode_width::UnicodeWidthChar;

use crate::render_wire::{CodeBlock, DocumentSpan, LinkTarget, SpanClass};

/// The columns one nesting level adds in front of a list item.
const STEP: usize = 2;

/// A markdown body and the fenced code a front-end can copy from it.
///
/// # Invariant
///
/// `code_blocks` follows source order, so its opening rows are sorted.
pub struct ParsedDocument {
    pub rows: Vec<Vec<DocumentSpan>>,
    pub code_blocks: Vec<CodeBlock>,
}

/// `text` as the rows a body is drawn in, at most `width` columns wide.
pub fn rows(text: &str, width: usize) -> Vec<Vec<DocumentSpan>> {
    parse(text, width).rows
}

/// Parses display rows and keeps each code block's unwrapped source beside them.
pub fn parse(text: &str, width: usize) -> ParsedDocument {
    let width = width.max(1);
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out: Vec<Vec<DocumentSpan>> = Vec::new();
    let mut code_blocks = Vec::new();
    let mut code = false;
    let mut code_row = None;
    let mut code_lines: Vec<&str> = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let line = lines[at].trim_end();
        let depth = (line.len() - line.trim_start().len()) / STEP;
        let head = line.trim_start();
        at += 1;
        // The fence is part of what was written: a block whose boundary is not drawn is a
        // blue paragraph.
        if head.starts_with("```") {
            if let Some(row) = code_row.take() {
                code_blocks.push(CodeBlock {
                    row,
                    text: std::mem::take(&mut code_lines).join("\n"),
                });
            } else {
                code_row = Some(out.len());
            }
            code = !code;
            out.push(vec![DocumentSpan::of(head.to_string(), SpanClass::Marker)]);
            continue;
        }
        if code {
            code_lines.push(lines[at - 1]);
            // Code keeps its own rows, a rule leading each: an edge whatever the pane, and
            // no words to break between.
            for piece in hard_wrap(line, width) {
                let mut row: Vec<DocumentSpan> = Vec::new();
                if !piece.is_empty() {
                    row.push(DocumentSpan::of(piece, SpanClass::CodeBlock));
                }
                out.push(row);
            }
            continue;
        }
        // A horizontal rule is a line, not three hyphens: the row is the line.
        if is_rule(head) {
            out.push(vec![DocumentSpan::of("─".repeat(width), SpanClass::Marker)]);
            continue;
        }
        if head.is_empty() {
            // A blank source row is a blank row: a paragraph break has to stay one.
            out.push(Vec::new());
            continue;
        }
        // A pipe row over an alignment row is a table: columns as wide as the widest cell,
        // narrowed on that one at a time.
        if head.starts_with('|') {
            let aligns = lines.get(at).and_then(|next| alignment_row(next.trim()));
            if let Some(aligns) = aligns {
                if aligns.len() != cells(head).len() {
                    out.extend(wrap(&block(head, depth), width));
                    continue;
                }
                let mut body: Vec<Vec<String>> = Vec::new();
                while at < lines.len() {
                    let next = lines[at].trim();
                    if !next.starts_with('|') {
                        break;
                    }
                    body.push(cells(next));
                    at += 1;
                }
                out.extend(table(&cells(head), &aligns, &body, width));
                continue;
            }
        }
        out.extend(wrap(&block(head, depth), width));
    }
    if let Some(row) = code_row {
        code_blocks.push(CodeBlock {
            row,
            text: code_lines.join("\n"),
        });
    }
    ParsedDocument {
        rows: out,
        code_blocks,
    }
}

/// The cells of one `| a | b |` row, trimmed.
fn cells(row: &str) -> Vec<String> {
    let inner = row.strip_prefix('|').unwrap_or(row);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

/// The alignments an `|:--|--:|` row states, or nothing when the row is not one.
fn alignment_row(row: &str) -> Option<Vec<Align>> {
    if !row.starts_with('|') {
        return None;
    }
    let mut aligns = Vec::new();
    for cell in cells(row) {
        let left = cell.starts_with(':');
        let right = cell.ends_with(':');
        let dashes = cell.trim_matches(':');
        if dashes.is_empty() || !dashes.chars().all(|c| c == '-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, false) => Align::Left,
            (false, true) => Align::Right,
            (true, true) => Align::Center,
            (false, false) => Align::None,
        });
    }
    Some(aligns)
}

/// Which way one column's cells lean.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    None,
    Left,
    Right,
    Center,
}

/// The narrowest a column is ever drawn.
const MIN_COLUMN: usize = 3;

/// `header`, its alignment row and `body` as rows that fit `width` columns.
///
/// # Invariant
///
/// A cell that does not fit its column is wrapped onto the row below, never cut:
/// text a reader cannot see is worse than a tall row. The rule row carries no
/// colons -- a colon is a column of its own, and one would shift every cell under
/// it by a character.
fn table(
    header: &[String],
    aligns: &[Align],
    body: &[Vec<String>],
    width: usize,
) -> Vec<Vec<DocumentSpan>> {
    let columns = header.len().max(1);
    let mut widths: Vec<usize> = (0..columns)
        .map(|column| {
            let mut widest = text_width(header.get(column).map(String::as_str).unwrap_or(""));
            for row in body {
                widest = widest.max(text_width(
                    row.get(column).map(String::as_str).unwrap_or(""),
                ));
            }
            widest.max(MIN_COLUMN)
        })
        .collect();
    // One pipe and one space at each side of every cell, plus the row's own edges.
    let used = |widths: &[usize]| widths.iter().sum::<usize>() + 3 * columns + 1;
    while used(&widths) > width {
        let Some((widest, _)) = widths
            .iter()
            .enumerate()
            .filter(|(_, column)| **column > MIN_COLUMN)
            .max_by_key(|(_, column)| **column)
        else {
            break;
        };
        widths[widest] -= 1;
    }
    let mut out: Vec<Vec<DocumentSpan>> = Vec::new();
    out.extend(compose(header, &widths, aligns, SpanClass::Heading));
    for (at, row) in body.iter().enumerate() {
        out.extend(compose(row, &widths, aligns, SpanClass::Text));
        // A rule between the rows: without it two wrapped cells read as four rows.
        if at + 1 != body.len() {
            out.push(vec![DocumentSpan::of(rule(&widths), SpanClass::Marker)]);
        }
    }
    out
}

/// One table row as the physical rows it takes.
///
/// # Invariant
///
/// A cell holds markdown like any other words: it is parsed by [`inline`] and wrapped
/// by [`wrap`], so `**bold**` and a backticked name inside a table look the way they
/// look outside one. A heading row promotes what it holds, so a header cell is a
/// heading rather than a bold word in the body's own ink.
fn compose(
    row: &[String],
    widths: &[usize],
    aligns: &[Align],
    class: SpanClass,
) -> Vec<Vec<DocumentSpan>> {
    let cells: Vec<Vec<Vec<DocumentSpan>>> = widths
        .iter()
        .enumerate()
        .map(|(column, width)| {
            let text = row.get(column).map(String::as_str).unwrap_or("");
            let mut spans = inline(text);
            if class == SpanClass::Heading {
                for span in &mut spans {
                    if span.class == SpanClass::Text {
                        span.class = SpanClass::Heading;
                    }
                }
            }
            wrap(&spans, *width)
        })
        .collect();
    let height = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
    let mut rows: Vec<Vec<DocumentSpan>> = Vec::new();
    for line in 0..height {
        let mut spans: Vec<DocumentSpan> = vec![DocumentSpan::of("|", SpanClass::Marker)];
        for (column, width) in widths.iter().enumerate() {
            let empty: Vec<DocumentSpan> = Vec::new();
            let cell = cells[column].get(line).unwrap_or(&empty);
            let used: usize = cell.iter().map(|span| text_width(&span.text)).sum();
            let spare = width.saturating_sub(used);
            let (before, after) = match aligns.get(column).copied().unwrap_or(Align::None) {
                Align::Right => (spare, 0),
                Align::Center => (spare / 2, spare - spare / 2),
                Align::None | Align::Left => (0, spare),
            };
            spans.push(DocumentSpan::of(" ".repeat(before + 1), class));
            spans.extend(cell.iter().cloned());
            spans.push(DocumentSpan::of(
                format!("{}{}", " ".repeat(after), " |"),
                SpanClass::Marker,
            ));
        }
        rows.push(spans);
    }
    rows
}

/// The row under the header: one dash run per column, nothing else.
fn rule(widths: &[usize]) -> String {
    let mut text = String::from("|");
    for width in widths {
        text.push_str(&"-".repeat(width + 2));
        text.push('|');
    }
    text
}

/// How many columns `text` takes when drawn.
fn text_width(text: &str) -> usize {
    text.chars().map(|c| c.width().unwrap_or(1)).sum()
}

/// Whether a line is a horizontal rule: three or more of one mark and nothing else.
fn is_rule(line: &str) -> bool {
    let mut marks = line.chars();
    let Some(first) = marks.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let count = 1 + marks.clone().count();
    count >= 3 && marks.all(|c| c == first || c == ' ')
}

/// What every row of a code block opens with: the rule that makes one block.
fn hard_wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut pieces = vec![String::new()];
    let mut used = 0;
    for character in text.chars() {
        let wide = character.width().unwrap_or(1);
        if used + wide > width {
            pieces.push(String::new());
            used = 0;
        }
        used += wide;
        if let Some(last) = pieces.last_mut() {
            last.push(character);
        }
    }
    pieces
}

/// One row of prose: its block structure as a marker run, then its words.
///
/// # Invariant
///
/// `>` is a quote's mark and never its words: every row of a quote opens with one
/// rule per level, so a bare `>` is the quote's blank row -- a bar and no words, never
/// a `>` printed inside the block it interrupts -- and the optional space after each
/// mark is not part of the words.
fn block(head: &str, depth: usize) -> Vec<DocumentSpan> {
    // A no-break space: the wrapper collapses runs of spaces, and a collapsed indent
    // is a list that lost its shape.
    let step = " ".repeat(STEP * depth);
    let mut spans: Vec<DocumentSpan> = Vec::new();
    let mut text = head;
    let mut level = 0;
    while text.starts_with('#') {
        level += 1;
        text = &text[1..];
    }
    if level != 0 {
        // A heading is one run, strong: its own size is the front-end's to choose.
        let body = inline(text.trim_start());
        spans.extend(body.into_iter().map(|span| span.heading()));
        return spans;
    }
    if let Some(rest) = text.strip_prefix("- ").or_else(|| text.strip_prefix("* ")) {
        spans.push(DocumentSpan::of(format!("{}• ", step), SpanClass::Marker));
        spans.extend(inline(rest));
        return spans;
    }
    // A light vertical rule: the left-eighth block is missing from some faces, and a
    // fallback glyph eats a column per row.
    if text.starts_with('>') {
        let mut quoted = text;
        let mut levels = 0;
        while let Some(rest) = quoted.strip_prefix('>') {
            levels += 1;
            quoted = rest.strip_prefix(' ').unwrap_or(rest);
        }
        spans.push(DocumentSpan::of(
            format!("{step}{}", "│ ".repeat(levels)),
            SpanClass::Marker,
        ));
        spans.extend(inline(quoted));
        return spans;
    }
    if let Some((digits, rest)) = ordered(text) {
        spans.push(DocumentSpan::of(
            format!("{}{digits}. ", step),
            SpanClass::Marker,
        ));
        spans.extend(inline(rest));
        return spans;
    }
    inline(text)
}

/// The digits of a `1. ` marker and the words after it.
fn ordered(text: &str) -> Option<(&str, &str)> {
    let digits = text.find(|c: char| !c.is_ascii_digit())?;
    if digits == 0 || !text[digits..].starts_with(". ") {
        return None;
    }
    Some((&text[..digits], &text[digits + 2..]))
}

/// Inline markers: `code`, **strong**, *emphasis*, ~~strike~~, [words](url).
fn inline(text: &str) -> Vec<DocumentSpan> {
    let mut spans: Vec<DocumentSpan> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some((inner, after)) = paired(rest, "**", "**") {
            flush(&mut plain, &mut spans);
            spans.push(DocumentSpan::of(inner, SpanClass::Strong));
            rest = after;
            continue;
        }
        if let Some((inner, after)) = paired(rest, "~~", "~~") {
            flush(&mut plain, &mut spans);
            spans.push(DocumentSpan::of(inner, SpanClass::Strike));
            rest = after;
            continue;
        }
        if let Some((inner, after)) = paired(rest, "`", "`") {
            flush(&mut plain, &mut spans);
            spans.push(DocumentSpan::of(inner, SpanClass::Code));
            rest = after;
            continue;
        }
        if let Some((inner, after)) = paired(rest, "*", "*") {
            flush(&mut plain, &mut spans);
            spans.push(DocumentSpan::of(inner, SpanClass::Emphasis));
            rest = after;
            continue;
        }
        if let Some((written, target, after)) = reference(rest) {
            flush(&mut plain, &mut spans);
            spans.push(DocumentSpan::of(written, SpanClass::Text).with_target(target));
            rest = after;
            continue;
        }
        if let Some((words, url, after)) = link(rest) {
            flush(&mut plain, &mut spans);
            let target = markdown_target(url);
            spans.push(DocumentSpan::of(words, SpanClass::Text).with_target(target.clone()));
            // The address is what the reader needs, and the terminal prints it too.
            spans.push(DocumentSpan::of(format!(" ({url})"), SpanClass::Link).with_target(target));
            rest = after;
            continue;
        }
        let mut chars = rest.chars();
        if let Some(first) = chars.next() {
            plain.push(first);
            rest = chars.as_str();
        }
    }
    flush(&mut plain, &mut spans);
    spans
}

/// The text between an opening and a closing marker, and what follows it.
///
/// # Invariant
///
/// A marker with no closing pair is text: an asterisk nobody finished is printed as
/// one, never swallowed.
fn paired<'a>(text: &'a str, open: &str, close: &str) -> Option<(&'a str, &'a str)> {
    let body = text.strip_prefix(open)?;
    let end = body.find(close)?;
    if end == 0 {
        return None;
    }
    Some((&body[..end], &body[end + close.len()..]))
}

/// An `@file(...)` or `@multimodal(...)` a body writes: the words it covers, the file
/// it names, and what follows it.
///
/// # Invariant
///
/// Read by `protocol`'s reader, the one the server resolves from, so a window links the
/// value the server read. The drawn words are the reference as written; its value is a
/// target in SPEC's path spelling -- relative to the session's directory, or
/// `remote://<machine>/<absolute>`. `@skill(...)` and `@session(...)` name no file, so
/// they stay prose. See `docs/notes/tui-links.md`.
fn reference(text: &str) -> Option<(String, LinkTarget, &str)> {
    if !text.starts_with('@') {
        return None;
    }
    let found = crate::protocol::written(text, 0)?;
    if !matches!(
        found.kind,
        crate::protocol::Reference::File | crate::protocol::Reference::Multimodal
    ) {
        return None;
    }
    Some((
        text[..found.end].to_string(),
        LinkTarget::Path {
            path: found.value.to_string(),
        },
        &text[found.end..],
    ))
}

fn link(text: &str) -> Option<(&str, &str, &str)> {
    let body = text.strip_prefix('[')?;
    let close = body.find("](")?;
    let url_end = body[close + 2..].find(')')?;
    Some((
        &body[..close],
        &body[close + 2..close + 2 + url_end],
        &body[close + 2 + url_end + 1..],
    ))
}

fn markdown_target(destination: &str) -> LinkTarget {
    let destination = destination.trim();
    let lower = destination.to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
    {
        LinkTarget::Url {
            url: destination.to_string(),
        }
    } else {
        LinkTarget::Path {
            path: destination.to_string(),
        }
    }
}

fn flush(plain: &mut String, spans: &mut Vec<DocumentSpan>) {
    if plain.is_empty() {
        return;
    }
    spans.push(DocumentSpan::of(std::mem::take(plain), SpanClass::Text));
}

/// `spans` fitted into rows of `width` columns.
///
/// # Invariant
///
/// A break falls where a space is when one is in reach, so a narrow pane still shows
/// whole words; a run keeps its class and its target on both sides of a break, and no
/// character is lost -- a word longer than the row is broken rather than cut.
fn wrap(spans: &[DocumentSpan], width: usize) -> Vec<Vec<DocumentSpan>> {
    let mut rows: Vec<Vec<DocumentSpan>> = Vec::new();
    let mut row: Vec<DocumentSpan> = Vec::new();
    let mut used = 0usize;
    let mut pending_space = false;
    for span in spans {
        for character in span.text.chars() {
            if character == ' ' {
                pending_space = true;
                continue;
            }
            let wide = character.width().unwrap_or(1);
            let space = usize::from(pending_space);
            if used != 0 && used + space + wide > width {
                flush_row(&mut row, &mut rows);
                used = 0;
            // A leading space on a block's first row is its indent, and that is structure:
            // a nested list flattens without it.
            } else if pending_space && (used != 0 || rows.is_empty()) {
                push(&mut row, " ", span);
                used += 1;
            }
            pending_space = false;
            let mut buffer = [0u8; 4];
            push(&mut row, character.encode_utf8(&mut buffer), span);
            used += wide;
            if used > width {
                // Wider than the row itself: it ends here, and the next run starts one.
                flush_row(&mut row, &mut rows);
                used = 0;
            }
        }
    }
    flush_row(&mut row, &mut rows);
    rows
}

/// Appends `text` to `row` as part of `span`: one run, its class and its target.
///
/// # Invariant
///
/// A span's target travels with every piece a wrap cuts from it; two pieces merge
/// only when both class and target agree, or a link would point where its neighbour did.
fn push(row: &mut Vec<DocumentSpan>, text: &str, span: &DocumentSpan) {
    if let Some(last) = row.last_mut() {
        if last.class == span.class && last.target == span.target {
            last.text.push_str(text);
            return;
        }
    }
    row.push(DocumentSpan {
        text: text.to_string(),
        class: span.class,
        target: span.target.clone(),
    });
}

fn flush_row(row: &mut Vec<DocumentSpan>, rows: &mut Vec<Vec<DocumentSpan>>) {
    if row.is_empty() {
        return;
    }
    rows.push(std::mem::take(row));
}
