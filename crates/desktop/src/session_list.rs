//! The session tree sidebar: groups, marks, visible-only range selection, menus.

use std::rc::Rc;

use client::protocol::{Operation, SelectGesture};
use client::render_wire::UiIntent;
use client::tree::Mark;
use rune::{Color, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::state::State;

struct RowData {
    name: String,
    label: String,
    depth: usize,
    session: bool,
    group: bool,
    mark: Mark,
    collapsed: bool,
}

pub fn sidebar(state: &State, k: &'static Kit) -> El {
    if !state.sidebar_open {
        return col()
            .key("sessions-rail")
            .w(40.0)
            .h_full()
            .fill(k.c.bg_base)
            .padding(6.0)
            .child(
                el().key("sidebar-expand")
                    .role("button")
                    .label("Open session list")
                    .w_full()
                    .padding(6.0)
                    .radius(k.radius.sm)
                    .child(
                        text("»")
                            .font(k.ty.body)
                            .color(k.c.text_muted)
                            .w_full()
                            .align(rune::Align::Center),
                    )
                    .on_press(|state: &mut State, _: &mut Tx| state.sidebar_open = true),
            );
    }
    let marks: std::collections::BTreeSet<String> = state.model.marks.iter().cloned().collect();
    let rows: Vec<RowData> = client::tree::rows(
        &state.model.sessions,
        &marks,
        &state.folded_groups,
        &state.model.unseen,
    )
    .tree
    .into_iter()
    .map(|row| RowData {
        name: row.name,
        label: row.label,
        depth: row.depth,
        session: row.session,
        group: row.group,
        mark: row.mark,
        collapsed: row.collapsed,
    })
    .collect();
    let items = Rc::new(rows);
    let key_items = Rc::clone(&items);
    let count = items.len();

    let list = col()
        .key("session-list-scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .key("session-tree")
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    30.0,
                    move |_: &State, index| {
                        key_items
                            .get(index)
                            .map(|row| row.name.clone())
                            .unwrap_or_default()
                            .into()
                    },
                    move |state: &State, index| match items.get(index) {
                        Some(row) => session_row(state, row, k),
                        None => el(),
                    },
                ),
        );

    col()
        .key("sessions")
        .w(252.0)
        .h_full()
        .min_h(0.0)
        .shrink()
        .fill(k.c.bg_base)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .px(12.0)
                .py(10.0)
                .child(
                    text("SESSIONS")
                        .font(k.ty.small_medium)
                        .color(k.c.text_muted)
                        .grow(1.0),
                )
                .child(
                    text(format!("{count}"))
                        .font(k.ty.small)
                        .color(k.c.text_faint),
                )
                .child(
                    el().key("sidebar-collapse")
                        .role("button")
                        .label("Collapse session list")
                        .px(6.0)
                        .py(3.0)
                        .radius(k.radius.sm)
                        .child(
                            text("«")
                                .font(k.ty.small)
                                .color(k.c.text_muted)
                                .w_full()
                                .align(rune::Align::Center),
                        )
                        .on_press(|state: &mut State, _: &mut Tx| state.sidebar_open = false),
                ),
        )
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(list)
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .px(12.0)
                .py(8.0)
                .child(
                    text(format!(
                        "{} shown · {} sessions",
                        state.model.shown.len(),
                        state.model.sessions.len()
                    ))
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .truncate(),
                )
                .child(if state.model.unseen.is_empty() {
                    el()
                } else {
                    text(format!("{} unseen", state.model.unseen.len()))
                        .font(k.ty.small)
                        .color(k.c.warning.fg)
                }),
        )
}

fn session_row(state: &State, row_data: &RowData, k: &'static Kit) -> El {
    let name = row_data.name.clone();
    let is_shown = row_data.session && state.model.shown.contains(&name);
    let is_sticky = state.model.sticky.as_deref() == Some(name.as_str());
    let (glyph, mark_color) = status_mark(row_data.mark, k);

    let mut name_cell = el()
        .key(format!("session-{name}"))
        .role("button")
        .label(if row_data.session {
            name.clone()
        } else {
            format!("group {name}")
        })
        .focusable(true)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .center_y()
        .child(
            text(row_data.label.clone())
                .font(if row_data.group {
                    k.ty.small_medium
                } else if is_shown || is_sticky {
                    k.ty.ui_medium
                } else {
                    k.ty.ui
                })
                .color(if is_shown || is_sticky {
                    k.c.text_base
                } else {
                    k.c.text_muted
                })
                .truncate()
                .grow(1.0),
        );
    if row_data.session {
        let select_name = name.clone();
        let key_name = name.clone();
        name_cell = name_cell
            .on_press(move |state: &mut State, tx: &mut Tx| {
                let mods = tx.mods();
                let gesture = if mods.ctrl || mods.cmd {
                    SelectGesture::Toggle
                } else if mods.shift || mods.alt {
                    SelectGesture::Range
                } else {
                    SelectGesture::Plain
                };
                if gesture == SelectGesture::Plain {
                    state.follows.insert(select_name.clone(), true);
                }
                state.select_session(select_name.clone(), gesture);
            })
            .on_key(
                move |state: &mut State, event: &KeyEvent, _: &mut Tx| match event.key {
                    Key::Enter => {
                        state.select_session(key_name.clone(), SelectGesture::Plain);
                        true
                    }
                    Key::Delete => {
                        state.send(UiIntent::Operate {
                            operation: Operation::DeleteSession {
                                session: key_name.clone(),
                            },
                        });
                        true
                    }
                    _ => false,
                },
            );
    } else {
        let group_name = name.clone();
        name_cell = name_cell.on_press(move |state: &mut State, _: &mut Tx| {
            state.toggle_group(&group_name);
        });
    }

    let menu_name = name.clone();
    let name_cell = name_cell.on_secondary_press(
        move |state: &mut State, press: rune::PointerPress, tx: &mut Tx| {
            state.session_menu(menu_name.clone(), press, tx);
        },
    );

    // Invariant: every row stride is 30px (26px pill in a 30px slot) matching virtual_rows.
    let mut line = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(26.0)
        .center_y()
        .gap(4.0)
        .px(6.0)
        .radius(k.radius.sm)
        .focus_selected(is_sticky);
    if is_sticky {
        line = line.fill(k.c.pressed);
    }
    line = line.child(el().w(row_data.depth as f32 * 14.0).shrink_by(0.0));
    if row_data.group {
        let group_name = name.clone();
        let fold_label = if row_data.collapsed {
            "Unfold group"
        } else {
            "Fold group"
        };
        let chevron = if row_data.collapsed { "▸" } else { "▾" };
        line = line.child(
            el().key(format!("fold-{name}"))
                .role("button")
                .label(fold_label)
                .w(16.0)
                .h(24.0)
                .shrink_by(0.0)
                .center_y()
                .child(
                    text(chevron)
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .w(16.0)
                        .align(rune::Align::Center),
                )
                .on_press(move |state: &mut State, _: &mut Tx| {
                    state.toggle_group(&group_name);
                }),
        );
    } else {
        line = line.child(
            text(glyph)
                .font(k.ty.small)
                .color(mark_color)
                .w(16.0)
                .shrink_by(0.0)
                .align(rune::Align::Center),
        );
    }
    line = line.child(name_cell);
    if row_data.group && row_data.session {
        line = line.child(
            text(glyph)
                .font(k.ty.small)
                .color(mark_color)
                .w(16.0)
                .shrink_by(0.0)
                .align(rune::Align::Center),
        );
    }
    row().w_full().h(30.0).px(6.0).center_y().child(line)
}

/// # Invariant
///
/// Shape carries what happened (`●` work, `…` wait, `○` idle/stopped, `✕` error);
/// colour asks for attention only where the row wants the reader.
fn status_mark(mark: Mark, k: &Kit) -> (&'static str, Color) {
    match mark {
        Mark::Running => ("●", k.c.success.fg),
        Mark::Wait => ("…", k.c.warning.fg),
        Mark::Stopped => ("○", k.c.text_muted),
        Mark::Error => ("✕", k.c.danger.fg),
        Mark::Idle => ("○", k.c.text_faint),
    }
}
