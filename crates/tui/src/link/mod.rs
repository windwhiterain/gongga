//! Clickable links and paths in pane rows: spans, hit ranges, and targets.

mod resolve;
mod scan;

use std::path::PathBuf;

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::LineKind;

pub(crate) use resolve::{ResolvedLink, resolve};
pub(crate) use scan::{document_row, plain_ranges};

/// Builds document lines and their unlabelled link intervals together.
pub(crate) fn document_lines(
    rows: &[Vec<client::render_wire::DocumentSpan>],
) -> (Vec<Line<'static>>, Vec<Vec<LinkRange>>) {
    let mut lines = Vec::with_capacity(rows.len());
    let mut links = Vec::with_capacity(rows.len());
    for row in rows {
        let (line, ranges) = document_row(row);
        lines.push(line);
        links.push(ranges);
    }
    (lines, links)
}

pub(crate) use client::render_wire::LinkTarget;

/// One link's display-column interval on an unlabelled row.
///
/// # Invariant
///
/// Intervals in one row are sorted by `start` and pairwise disjoint; each is a
/// half-open `[start, end)` range measured in terminal columns, never bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkRange {
    pub start: usize,
    pub end: usize,
    pub target: LinkTarget,
}

/// Where one window's relative paths stand: its session's `cwd` and machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LinkPlace {
    pub cwd: String,
    pub remote: Option<String>,
}

/// Looks up a display column in unshifted intervals drawn after `shift` columns.
///
/// # Invariant
///
/// Binary search over the same sorted ranges the frame highlights: draw and hit
/// never compute different columns.
pub(crate) fn lookup(ranges: &[LinkRange], shift: usize, column: usize) -> Option<LinkTarget> {
    if column < shift {
        return None;
    }
    let local = column - shift;
    let at = ranges.partition_point(|range| range.end <= local);
    let range = ranges.get(at)?;
    (local >= range.start && local < range.end).then(|| range.target.clone())
}

/// Styles an unlabelled plain row's link intervals, shifting them by `shift`.
pub(crate) fn highlight_text(
    kind: LineKind,
    text: &str,
    ranges: &[LinkRange],
    shift: usize,
) -> Vec<Span<'static>> {
    let mark = kind.mark();
    let (mark_text, body_text, body_start) = if !mark.is_empty() && text.starts_with(mark.as_str())
    {
        let rest = &text[mark.len()..];
        (mark.to_string(), rest.to_string(), mark.width())
    } else {
        (String::new(), text.to_string(), 0)
    };
    let body_style = crate::render::content_for(kind);
    let mut spans = Vec::new();
    if !mark_text.is_empty() {
        spans.push(Span::styled(mark_text, crate::render::style_for(kind)));
    }
    let mut prev_end_byte = 0usize;
    let mut cursor = (0usize, 0usize);
    for range in ranges {
        let start = (range.start + shift).saturating_sub(body_start);
        let end = (range.end + shift).saturating_sub(body_start);
        if start >= end {
            continue;
        }
        advance_cursor(&body_text, &mut cursor, start);
        let start_byte = cursor.0;
        advance_cursor(&body_text, &mut cursor, end);
        let end_byte = cursor.0;
        if prev_end_byte < start_byte {
            spans.push(Span::styled(
                body_text[prev_end_byte..start_byte].to_string(),
                body_style,
            ));
        }
        if start_byte < end_byte {
            spans.push(Span::styled(
                body_text[start_byte..end_byte].to_string(),
                link_style(body_style),
            ));
        }
        prev_end_byte = end_byte;
    }
    if prev_end_byte < body_text.len() {
        spans.push(Span::styled(
            body_text[prev_end_byte..].to_string(),
            body_style,
        ));
    }
    spans
}

fn advance_cursor(text: &str, cursor: &mut (usize, usize), target_column: usize) {
    while cursor.0 < text.len() && cursor.1 < target_column {
        let Some(ch) = text[cursor.0..].chars().next() else {
            break;
        };
        let width = unicode_width::UnicodeWidthChar::width(ch)
            .unwrap_or(0)
            .max(1);
        cursor.0 += ch.len_utf8();
        cursor.1 += width;
    }
}

pub(crate) fn link_style(base: Style) -> Style {
    base.patch(
        Style::default()
            .fg(Color::Indexed(117))
            .add_modifier(Modifier::UNDERLINED),
    )
}

pub(crate) fn text_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// The cache path for one R3 snapshot, never outside the local project `.dev`.
pub(crate) fn snapshot_path(run_root: &std::path::Path, request: u64, file_name: &str) -> PathBuf {
    run_root.join(format!("{request}-{file_name}"))
}
