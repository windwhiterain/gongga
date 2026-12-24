//! Clickable links and paths in pane rows: spans, hit ranges, and targets.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use client::link::LinkCheck;

use crate::LineKind;

pub(crate) use client::link::{LinkRange, LinkTarget, ResolvedLink, lookup, resolve};

/// Builds document lines and their unlabelled link intervals together.
pub(crate) fn document_lines(
    rows: &[Vec<client::render_wire::DocumentSpan>],
    check: &LinkCheck<'_>,
) -> (Vec<Line<'static>>, Vec<Vec<LinkRange>>) {
    let mut lines = Vec::with_capacity(rows.len());
    let mut links = Vec::with_capacity(rows.len());
    for row in rows {
        let (line, ranges) = document_row(row, check);
        lines.push(line);
        links.push(ranges);
    }
    (lines, links)
}

fn document_row(
    row: &[client::render_wire::DocumentSpan],
    check: &LinkCheck<'_>,
) -> (Line<'static>, Vec<LinkRange>) {
    let mut spans = Vec::new();
    let mut ranges = Vec::new();
    let mut column = 0usize;
    for span in row {
        for piece in client::link::span_pieces(span, check) {
            let class =
                if span.class == client::render_wire::SpanClass::Link && piece.target.is_none() {
                    client::render_wire::SpanClass::Text
                } else {
                    span.class
                };
            let base = crate::log::document_span_style(class);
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
pub(crate) fn plain_ranges(text: &str, check: &LinkCheck<'_>) -> Vec<LinkRange> {
    let mut ranges = Vec::new();
    let mut column = 0usize;
    for piece in client::link::text_pieces(text, check) {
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

fn push_span(spans: &mut Vec<Span<'static>>, text: String, style: Style) {
    if let Some(last) = spans.last_mut()
        && last.style == style
    {
        last.content.to_mut().push_str(&text);
        return;
    }
    spans.push(Span::styled(text, style));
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
