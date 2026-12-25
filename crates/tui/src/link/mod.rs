//! Clickable links and paths in pane rows: spans, hit ranges, and targets.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use client::link::LinkCheck;

use crate::LineKind;

pub(crate) use client::link::{LinkRange, LinkTarget, ResolvedLink, lookup, resolve};

/// Builds document lines and their unlabelled link intervals together.
///
/// # Invariant
///
/// One recognition pass per document: the rows share one existence cache, so a
/// path repeated over a page probes once. Called when fitted rows arrive or a
/// place changes, never per frame or per width.
pub(crate) fn document_lines(
    rows: &[Vec<client::render_wire::DocumentSpan>],
    check: &LinkCheck<'_>,
) -> (Vec<Line<'static>>, Vec<Vec<LinkRange>>) {
    let mut lines = Vec::with_capacity(rows.len());
    let mut links = Vec::with_capacity(rows.len());
    let mut cache = client::link::LinkCache::default();
    for row in rows {
        let (line, ranges) = document_row(row, check, &mut cache);
        lines.push(line);
        links.push(ranges);
    }
    (lines, links)
}

/// Styles fitted document rows without recognizing links: the arrival pass.
///
/// # Invariant
///
/// No scanning and no filesystem: a fetched page is styled for placement immediately,
/// and link ink arrives only when a frame draws the block (`ensure_links` re-runs
/// `document_lines`). A `Link` span draws as plain `Text` until then, as verdict A
/// draws a rejected target.
pub(crate) fn document_lines_plain(
    rows: &[Vec<client::render_wire::DocumentSpan>],
) -> (Vec<Line<'static>>, Vec<Vec<LinkRange>>) {
    let mut lines = Vec::with_capacity(rows.len());
    let mut links = Vec::with_capacity(rows.len());
    for row in rows {
        let mut spans = Vec::new();
        for span in row {
            let class = if span.class == client::render_wire::SpanClass::Link {
                client::render_wire::SpanClass::Text
            } else {
                span.class
            };
            let style = crate::log::document_span_style(class);
            push_span(&mut spans, span.text.clone(), style);
        }
        lines.push(Line::from(spans));
        links.push(Vec::new());
    }
    (lines, links)
}

fn document_row(
    row: &[client::render_wire::DocumentSpan],
    check: &LinkCheck<'_>,
    cache: &mut client::link::LinkCache,
) -> (Line<'static>, Vec<LinkRange>) {
    let mut spans = Vec::new();
    let mut ranges = Vec::new();
    let mut column = 0usize;
    for span in row {
        for piece in client::link::span_pieces_cached(span, check, cache) {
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

/// Projects content byte intervals onto wrapped rows as display-column intervals.
///
/// # Invariant
///
/// Pure arithmetic over the wrap's row starts: no recognition and no filesystem.
/// A row is the text up to the next start without its trailing newline, exactly
/// as the log draws it. Each row's intervals stay sorted and disjoint because the
/// content's are and the rows partition the text.
pub(crate) fn project_ranges(
    text: &str,
    starts: &[usize],
    content: &[client::link::ContentLink],
) -> Vec<Vec<LinkRange>> {
    project_ranges_from(text, starts, content, 0)
}

/// [`project_ranges`] for the rows from `from_row` on: an append projects only
/// the rows it rebuilt.
pub(crate) fn project_ranges_from(
    text: &str,
    starts: &[usize],
    content: &[client::link::ContentLink],
    from_row: usize,
) -> Vec<Vec<LinkRange>> {
    let mut rows = Vec::with_capacity(starts.len().saturating_sub(from_row));
    let mut first = 0usize;
    for (r, &rs) in starts.iter().enumerate() {
        if r < from_row {
            while first < content.len() && content[first].end <= rs {
                first += 1;
            }
            continue;
        }
        let re = starts.get(r + 1).copied().unwrap_or(text.len());
        let row = text.get(rs..re).unwrap_or("");
        let row = row.strip_suffix('\n').unwrap_or(row);
        let row_end = rs + row.len();
        while first < content.len() && content[first].end <= rs {
            first += 1;
        }
        let mut cuts: Vec<usize> = Vec::new();
        let mut k = first;
        while k < content.len() && content[k].start < row_end {
            let link = &content[k];
            let s = link.start.max(rs) - rs;
            let e = link.end.min(row_end) - rs;
            if s < e {
                cuts.push(s);
                cuts.push(e);
            }
            k += 1;
        }
        let mut ranges = Vec::new();
        if cuts.is_empty() {
            rows.push(ranges);
            continue;
        }
        cuts.sort_unstable();
        cuts.dedup();
        let mut cols = Vec::with_capacity(cuts.len());
        let mut col = 0usize;
        let mut ci = 0usize;
        for (i, ch) in row.char_indices() {
            while ci < cuts.len() && cuts[ci] == i {
                cols.push(col);
                ci += 1;
            }
            col += unicode_width::UnicodeWidthChar::width(ch)
                .unwrap_or(0)
                .max(1);
        }
        while ci < cuts.len() {
            cols.push(col);
            ci += 1;
        }
        let col_of = |rel: usize| cols[cuts.partition_point(|&c| c < rel)];
        k = first;
        while k < content.len() && content[k].start < row_end {
            let link = &content[k];
            let s = link.start.max(rs) - rs;
            let e = link.end.min(row_end) - rs;
            if s < e {
                ranges.push(LinkRange {
                    start: col_of(s),
                    end: col_of(e),
                    target: link.target.clone(),
                });
            }
            k += 1;
        }
        rows.push(ranges);
    }
    rows
}

/// Finds URLs and path tokens in one plain, unlabelled row.
pub(crate) fn plain_ranges(text: &str, check: &LinkCheck<'_>) -> Vec<LinkRange> {
    plain_ranges_cached(text, check, &mut client::link::LinkCache::default())
}

/// [`plain_ranges`] sharing one pass's existence verdicts with its caller.
pub(crate) fn plain_ranges_cached(
    text: &str,
    check: &LinkCheck<'_>,
    cache: &mut client::link::LinkCache,
) -> Vec<LinkRange> {
    let mut ranges = Vec::new();
    let mut column = 0usize;
    for piece in client::link::text_pieces_cached(text, check, cache) {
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
