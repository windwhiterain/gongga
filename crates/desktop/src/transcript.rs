//! Session panes and transcript objects: fold summaries, full bodies, live streams.

use std::ops::Range;

use client::LineKind;
use client::protocol::{self, Operation};
use client::render_wire::{CodeBlock, DocumentSpan, SpanClass, UiIntent};
use rune::{El, GrowthSpec, Key, KeyEvent, ScrollSpec, Span, Tx, col, el, memo, row, text};
use rune_kit::Kit;
use rune_kit::code_editor::CodeView;

use crate::ink::{
    document, fence_end, fence_language, is_code_row, is_hrule, is_table_row, kind_ink, mark_color,
    plain_links, row_text,
};
use crate::model::{Entry, wall_millis};
use crate::state::{State, scroll_key};

pub(crate) const LINE_PX: f32 = 21.0;

pub fn shown_panes(state: &State, k: &'static Kit) -> El {
    if state.model.shown.is_empty() {
        return col()
            .w_full()
            .grow(1.0)
            .shrink()
            .min_h(0.0)
            .fill(k.c.bg_deep)
            .child(empty_state(state, k));
    }
    let mut panes = row()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(0.0)
        .gap(8.0);
    for window in &state.model.shown {
        panes = panes.child(pane(state, window, k));
    }
    col()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .fill(k.c.bg_deep)
        .child(panes.padding(8.0))
}

fn empty_state(state: &State, k: &Kit) -> El {
    let first = state.model.sessions.first().map(|row| row.name.clone());
    let mut box_ = col()
        .w_full()
        .grow(1.0)
        .center_y()
        .gap(12.0)
        .padding(32.0)
        .child(
            text("No session window is open")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .align(rune::Align::Center)
                .w_full(),
        )
        .child(
            text("Click a session on the left, or type / for commands and Ctrl+V to paste text or an image.")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
        );
    if let Some(first) = first {
        box_ = box_.child(
            el().key("open-first-session")
                .role("button")
                .label("Show first session")
                .padding(10.0)
                .radius(k.radius.md)
                .fill(k.c.bg_contrast)
                .child(
                    text("Show first session")
                        .font(k.ty.ui_medium)
                        .color(k.c.text_contrast),
                )
                .on_press(move |state: &mut State, _: &mut Tx| {
                    state.select_session(first.clone(), client::protocol::SelectGesture::Plain);
                }),
        );
    }
    box_
}

fn pane(state: &State, window: &str, k: &'static Kit) -> El {
    let entries_count = state.model.entries(window).len();
    let is_sticky = state.model.sticky.as_deref() == Some(window);
    let listed = state.model.sessions.iter().find(|row| row.name == window);
    let title = listed.map(|row| row.title.clone()).unwrap_or_default();
    let status_word = listed
        .map(|row| row.status.clone())
        .unwrap_or_else(|| "idle".to_string());
    let expanded_header = state.expanded_headers.contains(window);

    let mut card = col()
        .key(format!("pane-{window}"))
        .w_full()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .fill(k.c.bg_base)
        .radius(k.radius.md);
    card = card.border(1.0, k.c.border_muted);

    let header_window = window.to_string();
    let sticky_window = window.to_string();
    let menu_window = window.to_string();
    let menu_anchor = format!("pane-menu-btn-{menu_window}");
    let visible_window = window.to_string();
    let follow_window = window.to_string();
    let virtual_window = window.to_string();
    let build_window = window.to_string();

    let header_left = col().grow(1.0).min_w(0.0).gap(3.0).child(
        row().w_full().center_y().gap(8.0).child(
            text(if expanded_header {
                format!("▾ {window}")
            } else {
                format!("▸ {window}")
            })
            .font(k.ty.ui_medium)
            .color(if is_sticky {
                k.c.text_accent
            } else {
                k.c.text_base
            })
            .truncate()
            .grow(1.0),
        ),
    );
    let header_left = if title.is_empty() {
        header_left.child(
            text(status_word.clone())
                .font(k.ty.small)
                .color(status_color(&status_word, k)),
        )
    } else if expanded_header {
        header_left.child(
            text(title)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
        )
    } else {
        header_left.child(
            text(title)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .truncate(),
        )
    };

    let header = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .padding(10.0)
        .child(
            text(status_glyph(&status_word))
                .font(k.ty.small)
                .color(status_color(&status_word, k)),
        )
        .child(
            header_left
                .key(format!("sticky-header-{window}"))
                .role("button")
                .label(format!("Sticky {window}"))
                .on_press(move |state: &mut State, _: &mut Tx| {
                    state.toggle_header_expanded(&header_window);
                    state.send(UiIntent::Operate {
                        operation: Operation::StickySession {
                            session: sticky_window.clone(),
                        },
                    });
                }),
        )
        .child(
            el().key(menu_anchor.clone())
                .role("button")
                .label("Session actions")
                .padding(6.0)
                .radius(k.radius.sm)
                .fill(k.c.layer_01)
                .child(text("⋯").font(k.ty.small).color(k.c.text_muted))
                .on_press(move |state: &mut State, tx: &mut Tx| {
                    state.session_menu(menu_window.clone(), menu_anchor.as_str(), tx);
                }),
        );

    let scroll_body: El = if entries_count == 0 {
        col().w_full().padding(18.0).child(
            text("No events in this window yet")
                .font(k.ty.small)
                .color(k.c.text_muted),
        )
    } else {
        col()
            .key(format!("rows-{window}"))
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                entries_count,
                48.0,
                move |state: &State, index| {
                    state
                        .model
                        .entries(&virtual_window)
                        .get(index)
                        .map(|entry| entry.key.clone())
                        .unwrap_or_default()
                        .into()
                },
                move |state: &State, index| match state.model.entries(&build_window).get(index) {
                    Some(entry) => {
                        // Invariant: version hashes theme kit and every State input entry_view reads besides entry.
                        let entry = entry.clone();
                        let default_open = !entry.folded();
                        let version = (
                            k.dark,
                            entry.revision,
                            state.is_open(&entry.key, default_open),
                            state.model.block_size,
                            state.model.box_edge,
                            state.line_metrics.borrow().1.to_bits(),
                            entry_clock_label(state, &entry),
                        );
                        memo(&entry.key, version, || {
                            entry_view(state, &build_window, &entry, k)
                        })
                    }
                    None => el(),
                },
            )
            .on_visible_rows(move |state: &mut State, range: Range<usize>| {
                let last = range.end.saturating_sub(1);
                state.report_visible(&visible_window, range.start, last)
            })
    };

    let viewport = col()
        .key(scroll_key(window))
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .on_at_bottom(move |state: &mut State, at_bottom: bool| {
            state.set_follow(&follow_window, at_bottom);
        })
        .child(scroll_body);

    let body = col()
        .key(format!("body-{window}"))
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .child(viewport);
    let body = if !state.follows_window(window) {
        body.child(bottom_button(window, k))
    } else {
        body
    };

    card.child(header)
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(body)
}

fn bottom_button(window: &str, k: &Kit) -> El {
    let window = window.to_string();
    let key = format!("bottom-btn-{window}");
    row()
        .key(key)
        .w_full()
        .center_y()
        .gap(6.0)
        .px(10.0)
        .py(5.0)
        .fill(k.c.layer_02)
        .role("button")
        .label("Go to bottom")
        .child(
            text("↓ Go to bottom · Ctrl+↓")
                .font(k.ty.small_medium)
                .color(k.c.text_accent)
                .grow(1.0),
        )
        .on_press(move |state: &mut State, tx: &mut Tx| {
            state.bottom_window(&window, tx);
        })
}

/// One render object: a fold summary row with optional body, or a full event block.
pub fn entry_view(state: &State, window: &str, entry: &Entry, k: &'static Kit) -> El {
    let place = state
        .model
        .sessions
        .iter()
        .find(|row| row.name == window)
        .map(|row| client::link::LinkPlace {
            cwd: row.cwd.clone(),
            remote: row.remote.clone(),
        });
    let link_check =
        client::link::LinkCheck::new(place.as_ref(), state.server_local, &state.local_cwd);
    if entry.foldable() {
        return foldable_view(state, window, entry, &link_check, k);
    }
    if entry.kind == LineKind::Assistant {
        return assistant_view(entry, window, &link_check, k);
    }
    let key = entry.key.clone();
    let copy_text = entry.copy_text();
    // Invariant: non-call rows draw `tag` before `text` (TUI `Entry::view_row`).
    let body = if entry.head.is_some() {
        entry.text.clone()
    } else {
        format!("{}{}", entry.tag, entry.text)
    };
    marked_text(entry.kind, &body, window, &link_check, k)
        .on_secondary_press(
            move |state: &mut State, press: rune::PointerPress, tx: &mut Tx| {
                state.entry_menu(key.clone(), false, false, copy_text.clone(), press, tx);
            },
        )
        .px(12.0)
        .py(3.0)
}

fn with_links(mut element: El, window: &str, links: Vec<rune::Link>) -> El {
    for link in links {
        element = element.link(link);
    }
    let link_window = window.to_string();
    element.on_link(move |state: &mut State, id: &str, tx: &mut Tx| {
        crate::state::open_link(state, &link_window, id, tx);
    })
}

fn marked_text(
    kind: LineKind,
    body_text: &str,
    window: &str,
    check: &client::link::LinkCheck<'_>,
    k: &Kit,
) -> El {
    let ink = kind_ink(kind, k);
    let mark = kind.mark();
    let body = body_text.strip_prefix(mark.as_str()).unwrap_or(body_text);
    let full = format!("{mark}{body}");
    let (link_spans, links) = plain_links(&full, check, k);
    let mut spans = Vec::new();
    if !mark.is_empty() {
        spans.push(Span::new(0, mark.len()).color(mark_color(kind, k)));
    }
    spans.extend(link_spans);
    with_links(
        text(full)
            .font(ink.style(k))
            .color(ink.color)
            .spans(spans)
            .w_full()
            .selectable(true),
        window,
        links,
    )
}

fn assistant_view(entry: &Entry, window: &str, check: &client::link::LinkCheck<'_>, k: &Kit) -> El {
    let body = if entry.rows.is_empty() {
        let mut value = entry.text.clone();
        if !entry.done {
            value.push('▌');
        }
        let (spans, links) = plain_links(&entry.text, check, k);
        with_links(
            text(value)
                .font(k.ty.ui.lh(LINE_PX))
                .color(k.c.text_base)
                .spans(spans)
                .w_full()
                .selectable(true),
            window,
            links,
        )
    } else {
        let mut rows = entry.rows.clone();
        if !entry.done
            && let Some(last) = rows.last_mut()
        {
            last.push(DocumentSpan::of("▌", SpanClass::Text));
        }
        document_rows(&rows, entry.code_blocks.as_slice(), window, check, k)
    };
    col()
        .w_full()
        .items_stretch()
        .px(12.0)
        .py(4.0)
        .gap(2.0)
        .child(body)
        .child(row().w_full().child(el().grow(1.0)).child(ghost_copy(
            &format!("copy-{}", entry.key),
            "Copy answer",
            entry.copy_text(),
            k,
        )))
}

fn foldable_view(
    state: &State,
    window: &str,
    entry: &Entry,
    check: &client::link::LinkCheck<'_>,
    k: &'static Kit,
) -> El {
    let default_open = !entry.folded();
    let open = state.is_open(&entry.key, default_open);
    let clock_label = entry_clock_label(state, entry);
    let key_for_toggle = entry.key.clone();
    let menu_key = entry.key.clone();
    let a11y_label = entry.key.clone();
    let copy_text = entry.copy_text();

    let mut summary_lines = col().grow(1.0).shrink().min_w(0.0).gap(1.0);
    if entry.kind == LineKind::ToolOutput || entry.kind == LineKind::ToolError {
        let tag = entry.tag.trim_end().to_string();
        let shown = clock_label.clone().unwrap_or_else(|| {
            if tag.is_empty() {
                "done".to_string()
            } else {
                tag
            }
        });
        let (spans, links) = plain_links(&shown, check, k);
        summary_lines = summary_lines.child(with_links(
            text(shown)
                .font(k.ty.small)
                .color(if clock_label.is_some() {
                    k.c.success.fg
                } else {
                    k.c.text_muted
                })
                .spans(spans)
                .truncate()
                .w_full(),
            window,
            links,
        ));
    } else if let Some(head) = &entry.head {
        summary_lines = summary_lines.child(call_summary_text(head, window, check, k));
    } else {
        for line in entry.summary_rows() {
            let (spans, links) = plain_links(&line, check, k);
            summary_lines = summary_lines.child(with_links(
                text(line)
                    .font(kind_ink(entry.kind, k).style(k))
                    .color(k.c.text_muted)
                    .spans(spans)
                    .truncate()
                    .w_full(),
                window,
                links,
            ));
        }
    }

    let chevron = if open { "▾" } else { "▸" };
    let plain_call_head = entry
        .head
        .as_ref()
        .is_some_and(|head| head.kind == client::protocol::HeadKind::Call);
    let mark = if plain_call_head {
        String::new()
    } else {
        entry.kind.symbol().to_string()
    };
    let mark_color = mark_color(entry.kind, k);

    let toggle_key = format!("fold-row-{}", entry.key);
    let key_for_key = entry.key.clone();
    let toggle_area = row()
        .key(toggle_key)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(6.0)
        .padding(4.0)
        .radius(k.radius.sm)
        .role("button")
        .label(format!("Toggle {a11y_label}"))
        .focusable(true)
        .child(
            text(chevron)
                .font(k.ty.small)
                .color(k.c.text_faint)
                .w(14.0)
                .shrink_by(0.0),
        );
    let toggle_area = if mark.is_empty() {
        toggle_area
    } else {
        toggle_area.child(
            text(mark)
                .font(k.ty.small)
                .color(mark_color)
                .w(16.0)
                .shrink_by(0.0)
                .truncate(),
        )
    };
    let toggle_area = toggle_area
        .child(summary_lines)
        .child(if let Some(label) = &clock_label {
            text(label.clone())
                .font(k.ty.small)
                .color(k.c.success.fg)
                .w(86.0)
                .shrink_by(0.0)
                .align(rune::Align::End)
        } else {
            el().w(0.0)
        })
        .on_press(move |state: &mut State, _: &mut Tx| {
            state.toggle_entry(&key_for_toggle, default_open);
        })
        .on_key(move |state: &mut State, event: &KeyEvent, _: &mut Tx| {
            if event.key == Key::Enter {
                state.toggle_entry(&key_for_key, default_open);
                true
            } else {
                false
            }
        });

    let card = col()
        .w_full()
        .px(8.0)
        .py(1.0)
        .child(toggle_area.on_secondary_press(
            move |state: &mut State, press: rune::PointerPress, tx: &mut Tx| {
                state.entry_menu(
                    menu_key.clone(),
                    default_open,
                    true,
                    copy_text.clone(),
                    press,
                    tx,
                );
            },
        ));
    if open && entry.has_body() {
        card.child(expanded_body(state, window, entry, check, !entry.done, k))
    } else {
        card
    }
}

fn expanded_body(
    state: &State,
    window: &str,
    entry: &Entry,
    check: &client::link::LinkCheck<'_>,
    live: bool,
    k: &Kit,
) -> El {
    let (_, advance) = *state.line_metrics.borrow();
    let box_px = state.model.box_edge as f32 * advance;
    let inner: El = if let Some(head) = &entry.head {
        call_fields_view(head, window, check, k)
    } else if !entry.rows.is_empty() {
        document_rows_view(entry, window, check, k)
    } else {
        let ink = kind_ink(entry.kind, k);
        let (spans, links) = plain_links(&entry.text, check, k);
        with_links(
            text(entry.text.clone())
                .font(ink.style(k))
                .color(ink.color)
                .spans(spans)
                .w_full()
                .selectable(true),
            window,
            links,
        )
    };
    let capped = bounded_body(inner, state.model.block_size, live);
    col()
        .w_full()
        .pl(24.0 + box_px)
        .pr(box_px)
        .py(4.0)
        .child(capped)
}

fn bounded_body(inner: El, block_size: usize, live: bool) -> El {
    if block_size == 0 {
        return inner;
    }
    let max_h = (block_size as f32 * LINE_PX).max(LINE_PX * 2.0);
    col()
        .w_full()
        .max_h(max_h)
        .shrink()
        .scroll(ScrollSpec { stick_bottom: live })
        .child(inner)
}

fn call_fields_view(
    head: &protocol::Head,
    window: &str,
    check: &client::link::LinkCheck<'_>,
    k: &Kit,
) -> El {
    let mut fields = col()
        .w_full()
        .gap(8.0)
        .padding(10.0)
        .fill(k.c.layer_01)
        .radius(k.radius.md);
    for field in &head.fields {
        let label = if field.label.is_empty() {
            "value"
        } else {
            &field.label
        };
        let (spans, links) = plain_links(&field.value, check, k);
        fields = fields.child(
            col()
                .w_full()
                .gap(3.0)
                .child(
                    text(label)
                        .font(k.ty.small_medium)
                        .color(k.c.text_accent)
                        .selectable(true),
                )
                .child(with_links(
                    text(field.value.clone())
                        .font(k.ty.mono)
                        .color(k.c.text_base)
                        .spans(spans)
                        .wrap()
                        .w_full()
                        .selectable(true),
                    window,
                    links,
                )),
        );
    }
    fields
}

fn call_summary_text(
    head: &protocol::Head,
    window: &str,
    check: &client::link::LinkCheck<'_>,
    k: &Kit,
) -> El {
    let mut line = String::new();
    let mut spans: Vec<Span> = Vec::new();
    if !head.name.is_empty() {
        let start = line.len();
        line.push_str(&head.name);
        let end = line.len();
        spans.push(Span::new(start, end).bold().color(k.c.text_base));
    }
    for field in head.fields.iter().filter(|field| field.summary) {
        if field.value.is_empty() {
            continue;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        let start = line.len();
        line.push_str(&field.value);
        let end = line.len();
        spans.push(Span::new(start, end).mono().color(k.c.text_muted));
    }
    if !head.description.is_empty() {
        if !line.is_empty() {
            line.push(' ');
        }
        let start = line.len();
        line.push_str(&head.description);
        let end = line.len();
        spans.push(Span::new(start, end).color(k.c.text_muted));
    }
    let (link_spans, links) = plain_links(&line, check, k);
    spans.extend(link_spans);
    with_links(
        text(line)
            .font(k.ty.ui_compact)
            .spans(spans)
            .w_full()
            .truncate(),
        window,
        links,
    )
}

fn document_rows_view(
    entry: &Entry,
    window: &str,
    check: &client::link::LinkCheck<'_>,
    k: &Kit,
) -> El {
    document_rows(
        entry.rows.as_slice(),
        entry.code_blocks.as_slice(),
        window,
        check,
        k,
    )
}

fn document_rows(
    rows: &[Vec<DocumentSpan>],
    blocks: &[CodeBlock],
    window: &str,
    check: &client::link::LinkCheck<'_>,
    k: &Kit,
) -> El {
    let mut body = col().w_full().items_stretch().gap(3.0);
    let mut index = 0;
    while index < rows.len() {
        if let Some(block) = blocks.iter().find(|block| block.row == index) {
            let lang = rows.get(index).and_then(|row| fence_language(row));
            let end = fence_end(rows, index);
            body = body.child(code_card(block, lang, k));
            index = if end < rows.len() { end + 1 } else { end };
            continue;
        }
        if let Some(row_spans) = rows.get(index) {
            if is_hrule(row_spans) {
                body = body.child(
                    col()
                        .w_full()
                        .py(4.0)
                        .child(el().w_full().h(1.0).fill(k.c.border_base)),
                );
                index += 1;
                continue;
            }
            if is_table_row(row_spans) {
                body = body.child(
                    text(row_text(row_spans))
                        .font(k.ty.mono.lh(LINE_PX))
                        .color(k.c.text_base)
                        .w_full()
                        .selectable(true),
                );
                index += 1;
                continue;
            }
        }
        let start = index;
        let mut end = index;
        while end < rows.len() {
            if blocks.iter().any(|block| block.row == end) {
                break;
            }
            let Some(row_spans) = rows.get(end) else {
                break;
            };
            if is_table_row(row_spans) || is_hrule(row_spans) || is_code_row(row_spans) {
                break;
            }
            end += 1;
        }
        if end == start {
            if let Some(one) = rows.get(start..start + 1) {
                body = body.child(prose_text(one, window, check, k));
            }
            index = start + 1;
        } else if let Some(group) = rows.get(start..end) {
            body = body.child(prose_text(group, window, check, k));
            index = end;
        }
    }
    body
}

fn prose_text(
    rows: &[Vec<DocumentSpan>],
    window: &str,
    check: &client::link::LinkCheck<'_>,
    k: &Kit,
) -> El {
    let ink = document(rows, check, k);
    with_links(
        text(ink.text)
            .font(k.ty.ui.lh(LINE_PX))
            .color(k.c.text_base)
            .spans(ink.spans)
            .strikes(ink.strikes)
            .w_full()
            .selectable(true),
        window,
        ink.links,
    )
}

fn code_card(block: &CodeBlock, lang: Option<String>, k: &Kit) -> El {
    let label = lang.clone().unwrap_or_else(|| "code".to_string());
    let view = CodeView::shared(block.text.clone())
        .language_opt(lang)
        .line_numbers(false)
        .wrap(false)
        .padding(10.0, 8.0)
        .build(k)
        .w_full();
    col()
        .w_full()
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .border(1.0, k.c.border_muted)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .px(10.0)
                .py(4.0)
                .child(text(label).font(k.ty.small).color(k.c.text_muted).grow(1.0))
                .child(ghost_copy(
                    &format!("copy-code-{}", block.row),
                    "Copy code",
                    block.text.clone(),
                    k,
                )),
        )
        .child(view)
}

fn ghost_copy(key: &str, label: &str, copy_text: String, k: &Kit) -> El {
    el().key(key.to_string())
        .role("button")
        .label(label.to_string())
        .px(4.0)
        .py(2.0)
        .radius(k.radius.sm)
        .child(
            text(label.to_string())
                .font(k.ty.small)
                .color(k.c.text_faint),
        )
        .on_press(move |_: &mut State, tx: &mut Tx| {
            tx.copy(copy_text.clone());
        })
}

fn entry_clock_label(state: &State, entry: &Entry) -> Option<String> {
    let now = wall_millis();
    let clock = if let Some(clock) = state.model.clock_for(&entry.key) {
        Some(clock)
    } else if let Some(call_id) = entry.key.strip_prefix(client::CALL_KEY) {
        state
            .model
            .clock_for(&format!("{}{call_id}", client::RESULT_KEY))
    } else {
        None
    }?;
    let millis = (now - clock.started_ms).max(0) as u64;
    Some(format!(
        "{} {}",
        state.model.spinner_glyph(),
        protocol::spent(millis)
    ))
}

fn status_glyph(status: &str) -> &'static str {
    match status {
        "running" => "●",
        "wait" => "…",
        "error" => "✕",
        _ => "○",
    }
}

fn status_color(status: &str, k: &Kit) -> rune::Color {
    match status {
        "running" => k.c.success.fg,
        "wait" => k.c.warning.fg,
        "error" => k.c.danger.fg,
        _ => k.c.text_muted,
    }
}
