//! The ink a semantic kind and a document span are drawn with.
//!
//! # Invariant
//!
//! The wire says what a run *is* ([`LineKind`], [`SpanClass`]); this module owns how
//! it looks on the theme. Kinds keep the TUI's mark and hue family (`render.rs`).

use client::LineKind;
use client::link::LinkCheck;
use client::render_wire::{DocumentSpan, SpanClass};
use rune::{Color, Span, TextStyle, oklch};
use rune_kit::Kit;

pub struct Ink {
    pub color: Color,
    pub italic: bool,
    pub mono: bool,
    pub bold: bool,
}

impl Ink {
    fn plain(color: Color) -> Self {
        Self {
            color,
            italic: false,
            mono: false,
            bold: false,
        }
    }

    pub fn style(&self, k: &Kit) -> TextStyle {
        let mut style = k.ty.ui.lh(21.0);
        if self.mono {
            style = k.ty.mono;
        }
        if self.italic {
            style = style.italic();
        }
        if self.bold {
            style = TextStyle {
                weight: 600.0,
                ..style
            };
        }
        style
    }
}

/// The kind's body ink, mirroring TUI `content_for`.
///
/// # Invariant
///
/// Only user and answer bodies read bright; every other body is quiet gray so
/// the coloured mark (and span styling) is what carries kind colour.
pub fn kind_ink(kind: LineKind, k: &Kit) -> Ink {
    match kind {
        LineKind::User | LineKind::Assistant => Ink::plain(k.c.text_base),
        LineKind::Reasoning => Ink {
            italic: true,
            ..Ink::plain(k.c.text_muted)
        },
        LineKind::ToolOutput | LineKind::ToolError => Ink {
            mono: true,
            ..Ink::plain(k.c.text_muted)
        },
        _ => Ink::plain(k.c.text_muted),
    }
}

/// The mark's own colour: TUI's coloured symbol over the quieter body content.
pub fn mark_color(kind: LineKind, k: &Kit) -> Color {
    match kind {
        LineKind::User => oklch(0.78, 0.15, 335.0),
        LineKind::Assistant => k.c.text_base,
        LineKind::Reasoning => k.c.text_muted,
        LineKind::ToolCall => k.c.warning.fg,
        LineKind::ToolOutput => k.c.success.fg,
        LineKind::ToolError => k.c.danger.fg,
        LineKind::Command => oklch(0.78, 0.13, 330.0),
        LineKind::Result => k.c.success.fg,
        LineKind::Warning => k.c.warning.fg,
        LineKind::Error => k.c.danger.fg,
        LineKind::Inject => k.c.info.fg,
        LineKind::System => k.c.text_muted,
    }
}

/// The header bar's accent colour, matching the TUI's `status_kind` mapping.
pub fn status_accent(kind: LineKind, k: &Kit) -> Color {
    match kind {
        LineKind::Error => k.c.danger.fg,
        LineKind::Warning => k.c.warning.fg,
        LineKind::Command | LineKind::Result => k.c.success.fg,
        _ => k.c.info.fg,
    }
}

pub fn is_code_row(row: &[DocumentSpan]) -> bool {
    row.iter().any(|span| span.class == SpanClass::CodeBlock)
}

pub fn row_text(row: &[DocumentSpan]) -> String {
    row.iter().map(|span| span.text.as_str()).collect()
}

/// A table line starts with a pipe; mono keeps its padded columns aligned.
pub fn is_table_row(row: &[DocumentSpan]) -> bool {
    row_text(row).trim_start().starts_with('|')
}

pub fn is_hrule(row: &[DocumentSpan]) -> bool {
    let text = row_text(row);
    let trimmed = text.trim();
    trimmed.chars().count() >= 8
        && trimmed
            .chars()
            .all(|ch| ch == '─' || ch == '—' || ch == '-')
        && row.iter().all(|span| span.class == SpanClass::Marker)
}

/// The language tag after a fence's opening backticks, if the fence has one.
pub fn fence_language(row: &[DocumentSpan]) -> Option<String> {
    let text = row_text(row);
    let trimmed = text.trim().trim_start_matches('`').trim();
    let lang = trimmed.split_whitespace().next().unwrap_or("");
    (!lang.is_empty() && !lang.starts_with('`')).then(|| lang.to_string())
}

/// Finds the closing fence row after an opening fence at `open_row`.
pub fn fence_end(rows: &[Vec<DocumentSpan>], open_row: usize) -> usize {
    let mut at = open_row.saturating_add(1);
    while at < rows.len() {
        if let Some(row) = rows.get(at)
            && row.iter().all(|span| span.class == SpanClass::Marker)
        {
            let text = row_text(row);
            if text.trim_start().starts_with("```") {
                return at;
            }
        }
        at += 1;
    }
    rows.len()
}

pub struct DocumentInk {
    pub text: String,
    pub spans: Vec<Span>,
    pub strikes: Vec<(usize, usize, Option<Color>)>,
    pub links: Vec<rune::Link>,
}

/// Builds Rune styled byte ranges over document rows.
///
/// # Invariant
///
/// `Span` and `Link` address UTF-8 bytes from `text.len()`. `Link.id` is serialized
/// `LinkTarget`, never display text; `href` holds the clean URL or raw path.
pub fn document(rows: &[Vec<DocumentSpan>], check: &LinkCheck<'_>, k: &Kit) -> DocumentInk {
    let mut text = String::new();
    let mut spans = Vec::new();
    let mut strikes = Vec::new();
    let mut links = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        if row_index > 0 {
            text.push('\n');
        }
        for span in row {
            for piece in client::link::span_pieces(span, check) {
                let start = text.len();
                text.push_str(&piece.text);
                let end = text.len();
                if start == end {
                    continue;
                }
                if span.class == SpanClass::Strike {
                    strikes.push((start, end, Some(k.c.text_muted)));
                }
                let class = if span.class == SpanClass::Link && piece.target.is_none() {
                    SpanClass::Text
                } else {
                    span.class
                };
                let styled = class_span(Span::new(start, end), class, k);
                if let Some(target) = &piece.target {
                    let linked = styled.color(k.c.info.fg).underline(k.c.info.fg);
                    spans.push(linked);
                    if let Some(link) = rune_link(start..end, target, &piece.text) {
                        links.push(link);
                    }
                } else if span.class != SpanClass::Strike {
                    spans.push(styled);
                }
            }
        }
    }
    DocumentInk {
        text,
        spans,
        strikes,
        links,
    }
}

/// Builds link spans and pressable ranges for bare URLs and paths in plain text.
pub fn plain_links(text: &str, check: &LinkCheck<'_>, k: &Kit) -> (Vec<Span>, Vec<rune::Link>) {
    let mut spans = Vec::new();
    let mut links = Vec::new();
    let mut offset = 0usize;
    for piece in client::link::text_pieces(text, check) {
        let start = offset;
        offset += piece.text.len();
        if let Some(target) = &piece.target {
            spans.push(
                Span::new(start, offset)
                    .color(k.c.info.fg)
                    .underline(k.c.info.fg),
            );
            if let Some(link) = rune_link(start..offset, target, &piece.text) {
                links.push(link);
            }
        }
    }
    (spans, links)
}

fn rune_link(
    range: std::ops::Range<usize>,
    target: &client::render_wire::LinkTarget,
    label: &str,
) -> Option<rune::Link> {
    let id = serde_json::to_string(target).ok()?;
    let href = match target {
        client::render_wire::LinkTarget::Url { url } => url.as_str(),
        client::render_wire::LinkTarget::Path { path } => path.as_str(),
    };
    Some(
        rune::Link::new(range, id)
            .href(href)
            .label(label.to_string()),
    )
}

fn class_span(span: Span, class: SpanClass, k: &Kit) -> Span {
    match class {
        SpanClass::Text => span,
        SpanClass::Heading => span.bold().size(16.5).color(k.c.text_base),
        SpanClass::Strong => span.bold().color(k.c.text_base),
        SpanClass::Emphasis => span.italic(),
        SpanClass::Strike => span,
        SpanClass::Code => span.mono().color(k.c.text_base).bg(k.c.layer_02, 3.0),
        SpanClass::CodeBlock => span.mono().color(k.c.text_base),
        SpanClass::Marker => span.color(k.c.text_faint),
        SpanClass::Link => span.color(k.c.info.fg).underline(k.c.info.fg),
    }
}
