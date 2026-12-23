//! The ink a semantic kind and a document span are drawn with.
//!
//! # Invariant
//!
//! The wire says what a run *is* ([`LineKind`], [`SpanClass`]); this module owns how
//! it looks on the theme. Kinds keep the TUI's mark and hue family (`render.rs`).

use client::LineKind;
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

/// The kind's body ink: user and answer read bright; other bodies quiet like TUI.
pub fn kind_ink(kind: LineKind, k: &Kit) -> Ink {
    match kind {
        LineKind::System => Ink::plain(k.c.text_muted),
        LineKind::Inject => Ink::plain(k.c.info.fg),
        LineKind::Command => Ink::plain(oklch(0.78, 0.13, 330.0)),
        LineKind::User => Ink::plain(k.c.text_base),
        LineKind::Assistant => Ink::plain(k.c.text_base),
        LineKind::Reasoning => Ink {
            italic: true,
            ..Ink::plain(k.c.text_muted)
        },
        LineKind::ToolCall => Ink::plain(k.c.warning.fg),
        LineKind::ToolOutput => Ink {
            mono: true,
            ..Ink::plain(k.c.text_muted)
        },
        LineKind::ToolError => Ink {
            mono: true,
            ..Ink::plain(k.c.danger.fg)
        },
        LineKind::Result => Ink::plain(k.c.success.fg),
        LineKind::Warning => Ink::plain(k.c.warning.fg),
        LineKind::Error => Ink {
            bold: true,
            ..Ink::plain(k.c.danger.fg)
        },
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
/// `Span` and `Link` address UTF-8 bytes, so offsets are taken from `text.len()`.
pub fn document(rows: &[Vec<DocumentSpan>], k: &Kit) -> DocumentInk {
    let mut text = String::new();
    let mut spans = Vec::new();
    let mut strikes = Vec::new();
    let mut links = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        if row_index > 0 {
            text.push('\n');
        }
        for span in row {
            let start = text.len();
            text.push_str(&span.text);
            let end = text.len();
            if start == end {
                continue;
            }
            match span.class {
                SpanClass::Text => {}
                SpanClass::Heading => {
                    spans.push(Span::new(start, end).bold().size(16.5).color(k.c.text_base));
                }
                SpanClass::Strong => {
                    spans.push(Span::new(start, end).bold().color(k.c.text_base));
                }
                SpanClass::Emphasis => {
                    spans.push(Span::new(start, end).italic());
                }
                SpanClass::Strike => strikes.push((start, end, Some(k.c.text_muted))),
                SpanClass::Code => {
                    spans.push(
                        Span::new(start, end)
                            .mono()
                            .color(k.c.warning.fg)
                            .bg(k.c.layer_02, 3.0),
                    );
                }
                SpanClass::CodeBlock => {
                    spans.push(Span::new(start, end).mono().color(k.c.text_base));
                }
                SpanClass::Marker => {
                    spans.push(Span::new(start, end).color(k.c.text_faint));
                }
                SpanClass::Link => {
                    spans.push(
                        Span::new(start, end)
                            .color(k.c.info.fg)
                            .underline(k.c.info.fg),
                    );
                    if let Some(url) = link_url(&span.text) {
                        links.push(rune::Link::new(start..end, url.clone()).href(url));
                    }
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

fn link_url(text: &str) -> Option<String> {
    let inner = text.trim();
    let inner = inner.strip_prefix('(').unwrap_or(inner);
    let inner = inner.strip_suffix(')').unwrap_or(inner);
    if inner.starts_with("https://") || inner.starts_with("http://") || inner.starts_with("mailto:")
    {
        Some(inner.to_string())
    } else {
        None
    }
}
