//! One linear pass turning text runs into styled spans and link intervals.

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use client::render_wire::{DocumentSpan, LinkTarget, SpanClass};

use super::{LinkRange, link_style, text_width};

struct Piece {
    text: String,
    target: Option<LinkTarget>,
}

/// Builds a document row's ratatui line and the matching link intervals.
///
/// # Invariant
///
/// The spans returned and the intervals returned measure the same characters in
/// the same order, so a glyph highlighted as a link is exactly what a click hits.
pub(crate) fn document_row(row: &[DocumentSpan]) -> (Line<'static>, Vec<LinkRange>) {
    let mut spans = Vec::new();
    let mut ranges = Vec::new();
    let mut column = 0usize;
    for span in row {
        let base = crate::log::document_span(span).style;
        let pieces = if let Some(target) = &span.target {
            vec![Piece {
                text: span.text.clone(),
                target: Some(target.clone()),
            }]
        } else if scannable_class(span.class) {
            scan_text(&span.text, span.class == SpanClass::Code)
        } else {
            vec![Piece {
                text: span.text.clone(),
                target: None,
            }]
        };
        for piece in pieces {
            if piece.text.is_empty() {
                continue;
            }
            let width = text_width(&piece.text);
            let style = match &piece.target {
                Some(target) => {
                    let start = column;
                    column += width;
                    ranges.push(LinkRange {
                        start,
                        end: column,
                        target: target.clone(),
                    });
                    link_style(base)
                }
                None => {
                    column += width;
                    base
                }
            };
            push_span(&mut spans, piece.text, style);
        }
    }
    (Line::from(spans), ranges)
}

/// Finds URLs and path tokens in one plain, unlabelled row.
pub(crate) fn plain_ranges(text: &str) -> Vec<LinkRange> {
    let pieces = scan_text(text, false);
    let mut ranges = Vec::new();
    let mut column = 0usize;
    for piece in pieces {
        let width = text_width(&piece.text);
        if let Some(target) = piece.target {
            ranges.push(LinkRange {
                start: column,
                end: column + width,
                target,
            });
        }
        column += width;
    }
    ranges
}

fn scannable_class(class: SpanClass) -> bool {
    matches!(
        class,
        SpanClass::Text
            | SpanClass::Heading
            | SpanClass::Strong
            | SpanClass::Emphasis
            | SpanClass::Strike
            | SpanClass::Code
    )
}

fn push_span(spans: &mut Vec<Span<'static>>, text: String, style: Style) {
    if let Some(last) = spans.last_mut()
        && last.style == style
    {
        last.content.to_mut().push_str(&text);
        return;
    }
    spans.push(Span::styled(text, style));
}

fn push_piece(pieces: &mut Vec<Piece>, text: &str, target: Option<LinkTarget>) {
    if text.is_empty() {
        return;
    }
    if target.is_none()
        && let Some(last) = pieces.last_mut()
        && last.target.is_none()
    {
        last.text.push_str(text);
        return;
    }
    pieces.push(Piece {
        text: text.to_string(),
        target,
    });
}

/// Scans one run in linear time over its characters and token boundaries.
fn scan_text(text: &str, whole_code_path: bool) -> Vec<Piece> {
    let trimmed = text.trim();
    if whole_code_path && is_path_candidate(trimmed) {
        return vec![Piece {
            text: text.to_string(),
            target: Some(LinkTarget::Path {
                path: trimmed.to_string(),
            }),
        }];
    }
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(is_token_separator).unwrap_or(rest.len());
        let (token, after) = rest.split_at(end);
        scan_token(token, &mut pieces);
        let ws_end: usize = after
            .chars()
            .take_while(|c| is_token_separator(*c))
            .map(char::len_utf8)
            .sum();
        push_piece(&mut pieces, &after[..ws_end], None);
        rest = &after[ws_end..];
    }
    pieces
}

fn is_token_separator(c: char) -> bool {
    c.is_whitespace() || c == '·'
}

fn scan_token(token: &str, pieces: &mut Vec<Piece>) {
    let trimmed = trim_edges(token);
    let start = trimmed.as_ptr() as usize - token.as_ptr() as usize;
    let end = start + trimmed.len();
    push_piece(pieces, &token[..start], None);
    let value_part = key_value_split(trimmed);
    if let Some((prefix, value)) = value_part {
        push_piece(pieces, prefix, None);
        push_value(value, pieces);
    } else {
        push_value(trimmed, pieces);
    }
    push_piece(pieces, &token[end..], None);
}

fn key_value_split(token: &str) -> Option<(&str, &str)> {
    let (key, value) = token.split_once('=')?;
    let key = key
        .strip_prefix("--")
        .or_else(|| key.strip_prefix('-'))
        .unwrap_or(key);
    if key.is_empty()
        || !key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let eq = token.find('=')?;
    Some((&token[..=eq], value))
}

fn push_value(value: &str, pieces: &mut Vec<Piece>) {
    let target = if is_url(value) {
        Some(LinkTarget::Url {
            url: value.to_string(),
        })
    } else if is_path_candidate(value) {
        Some(LinkTarget::Path {
            path: value.to_string(),
        })
    } else {
        None
    };
    push_piece(pieces, value, target);
}

fn is_url(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://")) && text.len() > 8
}

fn trim_edges(mut text: &str) -> &str {
    loop {
        let before = text.len();
        text = text.trim_start_matches(['\'', '"', '`', '<', '(', '[', '{']);
        text = text.trim_end_matches(['\'', '"', '`', '<', ',', ';', '.', '!', '?', '}']);
        text = trim_trailing_closers(text);
        if text.len() == before {
            return text;
        }
    }
}

fn trim_trailing_closers(mut text: &str) -> &str {
    loop {
        let Some(last) = text.chars().next_back() else {
            return text;
        };
        let (open, close) = match last {
            ')' => ('(', ')'),
            ']' => ('[', ']'),
            _ => return text,
        };
        let opens = text.matches(open).count();
        let closes = text.matches(close).count();
        if closes <= opens {
            return text;
        }
        text = &text[..text.len() - 1];
    }
}

/// Whether a token names a path by spelling alone, without touching the disk.
///
/// # Invariant
///
/// Bare filenames need a dotted extension beginning with a letter so version
/// numbers (`1.2`) and plain words are never paths.
pub(crate) fn is_path_candidate(text: &str) -> bool {
    if text.is_empty() || text.contains('\0') {
        return false;
    }
    if let Some(rest) = text.strip_prefix("remote://") {
        let Some((_, tail)) = rest.split_once('/') else {
            return false;
        };
        return is_absolute_path(tail);
    }
    if text.contains("://") {
        return false;
    }
    if is_absolute_path(text) || text.starts_with("./") || text.starts_with("../") {
        return true;
    }
    if text.starts_with(".\\") || text.starts_with("..\\") {
        return true;
    }
    if text.contains('/') || text.contains('\\') {
        return text
            .chars()
            .any(|c| !c.is_whitespace() && c != '/' && c != '\\');
    }
    let Some((stem, extension)) = text.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && extension.starts_with(|c: char| c.is_ascii_alphabetic())
        && extension.chars().all(|c| c.is_ascii_alphanumeric())
}

pub(crate) fn is_absolute_path(text: &str) -> bool {
    if text.starts_with('/') {
        return text.chars().any(|c| c != '/');
    }
    if text.starts_with("\\\\") {
        let tail = &text[2..];
        return tail
            .split(['\\', '/'])
            .filter(|part| !part.is_empty())
            .count()
            >= 2;
    }
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// Splits a trailing `:line[:col]` locator without mistaking `C:` for one.
pub(crate) fn split_position(text: &str) -> (&str, Option<u32>) {
    let Some(last_colon) = text.rfind(':') else {
        return (text, None);
    };
    if last_colon <= 1 || !text[last_colon + 1..].bytes().all(|b| b.is_ascii_digit()) {
        return (text, None);
    }
    let Ok(line) = text[last_colon + 1..].parse::<u32>() else {
        return (text, None);
    };
    let before = &text[..last_colon];
    if let Some(prev_colon) = before.rfind(':')
        && prev_colon > 1
        && !before[prev_colon + 1..].is_empty()
        && before[prev_colon + 1..].bytes().all(|b| b.is_ascii_digit())
        && let Ok(_col) = before[prev_colon + 1..].parse::<u32>()
    {
        return (&before[..prev_colon], Some(line));
    }
    (before, Some(line))
}
