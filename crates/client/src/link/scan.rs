//! Lexical link target scanning over document spans and plain text runs.
//!
//! See `docs/notes/tui-links.md`.

use super::{LinkCache, LinkCheck};
use crate::render_wire::{DocumentSpan, LinkTarget, SpanClass};

/// One run of text with an optional link target, before any UI styling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkPiece {
    pub text: String,
    pub target: Option<LinkTarget>,
}

/// Splits one document span into styled runs and scanned link targets.
///
/// # Invariant
///
/// Pieces concatenate to `span.text`; a target is present only when `check` allows it.
pub fn span_pieces(span: &DocumentSpan, check: &LinkCheck<'_>) -> Vec<LinkPiece> {
    span_pieces_cached(span, check, &mut LinkCache::default())
}

/// [`span_pieces`] sharing one pass's existence verdicts with its caller.
pub fn span_pieces_cached(
    span: &DocumentSpan,
    check: &LinkCheck<'_>,
    cache: &mut LinkCache,
) -> Vec<LinkPiece> {
    let pieces = if let Some(target) = &span.target {
        vec![LinkPiece {
            text: span.text.clone(),
            target: check.allows_cached(target, cache).then(|| target.clone()),
        }]
    } else if scannable_class(span.class) {
        scan_text(&span.text, span.class == SpanClass::Code, check, cache)
    } else {
        vec![LinkPiece {
            text: span.text.clone(),
            target: None,
        }]
    };
    pieces
        .into_iter()
        .filter(|piece| !piece.text.is_empty())
        .collect()
}

/// Scans one plain text run for URL and path link targets.
///
/// # Invariant
///
/// Pieces concatenate to `text`; local paths are kept only when they exist now.
pub fn text_pieces(text: &str, check: &LinkCheck<'_>) -> Vec<LinkPiece> {
    text_pieces_cached(text, check, &mut LinkCache::default())
}

/// [`text_pieces`] sharing one pass's existence verdicts with its caller.
pub fn text_pieces_cached(
    text: &str,
    check: &LinkCheck<'_>,
    cache: &mut LinkCache,
) -> Vec<LinkPiece> {
    scan_text(text, false, check, cache)
}

/// One link's byte interval in the scanned text, before any layout.
///
/// # Invariant
///
/// Intervals are sorted by `start`, pairwise disjoint, and half-open `[start, end)`
/// byte offsets into the text they were scanned from: layout projects them onto
/// rows and columns, and never recognizes again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentLink {
    pub start: usize,
    pub end: usize,
    pub target: LinkTarget,
}

/// Recognizes the links of one whole text, once, as byte intervals.
///
/// # Invariant
///
/// Scanning the whole text keeps a token intact across any wrap boundary: a path
/// the window breaks over three rows is still one link. Pieces concatenate to
/// `text`, so the byte cursor is the pieces' own lengths.
pub fn content_links(text: &str, check: &LinkCheck<'_>) -> Vec<ContentLink> {
    let mut links = Vec::new();
    let mut at = 0usize;
    for piece in scan_text(text, false, check, &mut LinkCache::default()) {
        if let Some(target) = piece.target {
            links.push(ContentLink {
                start: at,
                end: at + piece.text.len(),
                target,
            });
        }
        at += piece.text.len();
    }
    links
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

fn push_piece(pieces: &mut Vec<LinkPiece>, text: &str, target: Option<LinkTarget>) {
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
    pieces.push(LinkPiece {
        text: text.to_string(),
        target,
    });
}

/// Scans one run in linear time over its characters and token boundaries.
fn scan_text(
    text: &str,
    whole_code_path: bool,
    check: &LinkCheck<'_>,
    cache: &mut LinkCache,
) -> Vec<LinkPiece> {
    let trimmed = text.trim();
    if whole_code_path && is_path_candidate(trimmed) {
        return vec![LinkPiece {
            text: text.to_string(),
            target: path_target(trimmed.to_string(), check, cache),
        }];
    }
    let mut pieces = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(is_token_separator).unwrap_or(rest.len());
        let (token, after) = rest.split_at(end);
        scan_token(token, &mut pieces, check, cache);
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

fn scan_token(
    token: &str,
    pieces: &mut Vec<LinkPiece>,
    check: &LinkCheck<'_>,
    cache: &mut LinkCache,
) {
    let trimmed = trim_edges(token);
    let start = trimmed.as_ptr() as usize - token.as_ptr() as usize;
    let end = start + trimmed.len();
    push_piece(pieces, &token[..start], None);
    let value_part = key_value_split(trimmed);
    if let Some((prefix, value)) = value_part {
        push_piece(pieces, prefix, None);
        push_value(value, pieces, check, cache);
    } else {
        push_value(trimmed, pieces, check, cache);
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

fn push_value(
    value: &str,
    pieces: &mut Vec<LinkPiece>,
    check: &LinkCheck<'_>,
    cache: &mut LinkCache,
) {
    let target = if is_url(value) {
        let target = LinkTarget::Url {
            url: value.to_string(),
        };
        check.allows_cached(&target, cache).then_some(target)
    } else if is_path_candidate(value) {
        path_target(value.to_string(), check, cache)
    } else {
        None
    };
    push_piece(pieces, value, target);
}

fn path_target(path: String, check: &LinkCheck<'_>, cache: &mut LinkCache) -> Option<LinkTarget> {
    let target = LinkTarget::Path { path };
    check.allows_cached(&target, cache).then_some(target)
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

/// Whether a token names a path by spelling alone, before the existence check.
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
