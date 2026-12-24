//! Window chrome: top status bar, quota strip, command strip, composer, hot keys.

use rune::{El, ScrollSpec, Side, Tx, auto_grow, col, el, row, text, text_input};
use rune_kit::Kit;

use crate::ink::{mark_color, status_accent};
use crate::state::{State, completion_physical, quit, submit};
use crate::transcript::entry_view;

/// SPEC's hot-keys, kept in the same words and order as the TUI reminder.
pub const HELP: &[&str] = &[
    "Shift+Enter newline",
    "PageUp/PageDown scroll",
    "Ctrl+↓ to bottom",
    "Shift+↑/↓ cmd line",
    "Shift+Delete delete session",
    "Ctrl+V paste",
    "Ctrl+C copy selection",
    "Click select",
    "Ctrl+Click toggle",
    "Shift/Alt+Click range",
    "Ctrl+Q exit",
];

pub fn top_bar(state: &State, dark: bool, k: &Kit) -> El {
    let label = state.model.server_label.clone();
    let status = &state.model.status;
    let accent = status_accent(state.model.status_kind, k);
    let server_part = match &label {
        Some(label) => format!("gongga · {label}"),
        None if state.model.server_ours => "gongga · own server".to_string(),
        None => "gongga".to_string(),
    };
    row()
        .w_full()
        .center_y()
        .gap(10.0)
        .padding(10.0)
        .fill(k.c.bg_base)
        .child(
            el().key("sidebar-toggle")
                .role("button")
                .label("Toggle session list")
                .padding(6.0)
                .radius(k.radius.sm)
                .fill(k.c.layer_01)
                .child(text("☰").font(k.ty.ui_medium).color(k.c.text_base))
                .on_press(|state: &mut State, _: &mut Tx| {
                    state.sidebar_open = !state.sidebar_open;
                }),
        )
        .child(text("Gongga").font(k.ty.body_medium).color(k.c.text_base))
        .child(
            text(server_part)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .truncate(),
        )
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(6.0)
                .child(text("●").font(k.ty.small).color(accent))
                .child(
                    text(status.clone())
                        .font(k.ty.ui_compact)
                        .color(k.c.text_muted)
                        .truncate()
                        .grow(1.0),
                ),
        )
        .child(
            el().key("theme-toggle")
                .role("button")
                .label("Toggle dark or light theme")
                .padding(6.0)
                .radius(k.radius.sm)
                .fill(k.c.layer_01)
                .child(
                    text(if dark { "Light" } else { "Dark" })
                        .font(k.ty.small)
                        .color(k.c.text_muted),
                )
                .on_press(move |state: &mut State, _: &mut Tx| {
                    state.theme_dark = Some(!dark);
                }),
        )
        .child(
            el().key("quit")
                .role("button")
                .label("Quit")
                .padding(6.0)
                .radius(k.radius.sm)
                .fill(k.c.layer_01)
                .child(text("Quit").font(k.ty.small_medium).color(k.c.text_base))
                .on_press(quit),
        )
}

pub fn ended_banner(state: &State, k: &Kit) -> El {
    let reason = state.model.ended.clone().unwrap_or_default();
    row()
        .w_full()
        .center_y()
        .gap(12.0)
        .padding(10.0)
        .fill(k.c.danger.bg)
        .child(
            text(format!(
                "Client disconnected: {reason} — transcript stays viewable and copyable"
            ))
            .font(k.ty.small)
            .color(k.c.danger.fg)
            .wrap()
            .w_full()
            .grow(1.0)
            .selectable(true),
        )
        .child(
            el().key("dismiss-ended")
                .role("button")
                .label("Dismiss banner")
                .padding(6.0)
                .radius(k.radius.sm)
                .fill(k.c.bg_base)
                .child(text("Dismiss").font(k.ty.small).color(k.c.text_base))
                .on_press(|state: &mut State, _: &mut Tx| state.model.ended = None),
        )
}

/// SPEC's `active_quota` block: horizontal wrapped provider rows in their own kind ink.
pub fn quota_strip(state: &State, k: &Kit) -> El {
    let mut items = row().w_full().flex_wrap().gap(8.0).padding(8.0).center_y();
    items = items.child(text("QUOTA").font(k.ty.small_medium).color(k.c.text_muted));
    for (index, quota) in state.model.quota.iter().enumerate() {
        items = items.child(
            row()
                .key(format!("quota-{index}"))
                .center_y()
                .px(8.0)
                .py(4.0)
                .radius(k.radius.sm)
                .fill(k.c.layer_01)
                .child(
                    text(quota.text.clone())
                        .font(k.ty.small)
                        .color(mark_color(quota.kind, k))
                        .nowrap()
                        .selectable(true),
                ),
        );
    }
    col()
        .w_full()
        .fill(k.c.bg_base)
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(items)
}

/// SPEC's `last cmd and its cmd_result` strip, below the session split and above input.
pub fn command_strip(state: &State, k: &'static Kit) -> El {
    let window = state.model.command.clone();
    let count = state.model.entries(&window).len();
    let open = state.command_open;

    let mut header = row()
        .w_full()
        .center_y()
        .gap(8.0)
        .px(12.0)
        .py(5.0)
        .role("button")
        .label("Toggle command window")
        .on_press(|state: &mut State, _: &mut Tx| {
            state.command_open = !state.command_open;
        });
    header = header.child(
        text(if open {
            format!("▾ command ({count})")
        } else {
            format!("▸ command ({count})")
        })
        .font(k.ty.small_medium)
        .color(k.c.text_muted)
        .grow(1.0),
    );

    let mut outer = col().w_full().fill(k.c.bg_base).child(header);
    if open {
        let mut rows = col().w_full().gap(2.0).padding(8.0);
        for entry in state.model.entries(&window) {
            rows = rows.child(entry_view(state, &window, entry, k));
        }
        outer = outer
            .child(el().w_full().h(1.0).fill(k.c.border_muted))
            .child(
                col()
                    .key(format!("body-{window}"))
                    .w_full()
                    .max_h(140.0)
                    .shrink()
                    .scroll(ScrollSpec { stick_bottom: true })
                    .child(rows),
            );
    }
    col()
        .w_full()
        .fill(k.c.bg_base)
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(outer)
}

pub fn composer_area(state: &State, k: &'static Kit) -> El {
    let sticky_text = match &state.model.sticky {
        Some(name) => format!("→ sticky: {name}"),
        None => "→ no sticky session (pure text needs a sticky session or a /command)".to_string(),
    };
    let sticky_color = if state.model.sticky.is_some() {
        k.c.text_accent
    } else {
        k.c.text_muted
    };

    let field = text_input(&state.draft, k.ty.ui.lh(20.0))
        .key("composer")
        .label("Message")
        .placeholder("Message the agent, or / for a command", k.c.text_muted)
        .color(k.c.text_base)
        .w_full()
        .padding(10.0)
        .radius(k.radius.md)
        .fill(k.c.layer_01)
        .on_edit(|state: &mut State| &mut state.draft)
        .on_physical_input(completion_physical)
        .on_submit(submit);
    let field = auto_grow(field, 1, 8);

    let can_send = !state.draft.text.trim().is_empty() && state.client.is_some();
    let send = el()
        .key("send")
        .role("button")
        .label("Send message")
        .disabled(!can_send)
        .padding(10.0)
        .radius(k.radius.md)
        .fill(if can_send {
            k.c.bg_contrast
        } else {
            k.c.layer_02
        })
        .child(text("Send").font(k.ty.ui_medium).color(if can_send {
            k.c.text_contrast
        } else {
            k.c.text_faint
        }))
        .on_press(submit);

    let box_ = col()
        .key("composer-card")
        .w_full()
        .gap(6.0)
        .padding(10.0)
        .fill(k.c.bg_base)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    text(sticky_text)
                        .font(k.ty.small)
                        .color(sticky_color)
                        .truncate()
                        .grow(1.0),
                )
                .child(
                    text("Enter send · Shift+Enter newline · Tab complete")
                        .font(k.ty.small)
                        .color(k.c.text_faint),
                ),
        )
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(field.grow(1.0))
                .child(send),
        );

    match state.completion.popup() {
        Some(_) => box_.portal("completion", completion_popup(state, k)),
        None => box_,
    }
}

fn completion_popup(state: &State, k: &Kit) -> El {
    let Some(completion) = state.completion.popup() else {
        return el();
    };
    let total = completion.items.len();
    let subject = completion.subject.as_deref().unwrap_or("completions");
    let mut list = col().w_full().gap(2.0);
    for (index, item) in completion.items.iter().enumerate() {
        let selected = index == completion.selected;
        list = list.child(
            row()
                .key(format!("completion-item-{index}"))
                .role("option")
                .label(item.label.clone())
                .w_full()
                .h(30.0)
                .center_y()
                .gap(12.0)
                .px(8.0)
                .radius(k.radius.sm)
                .fill(if selected { k.c.layer_03 } else { k.c.bg_base })
                .child(
                    text(item.label.clone())
                        .font(k.ty.ui_compact)
                        .color(if selected {
                            k.c.text_base
                        } else {
                            k.c.text_muted
                        })
                        .w(220.0)
                        .shrink_by(0.0)
                        .truncate(),
                )
                .child(
                    text(item.detail.clone())
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .truncate()
                        .grow(1.0),
                )
                .on_press(move |state: &mut State, _: &mut Tx| {
                    state.apply_completion(Some(index));
                }),
        );
    }
    let list = col()
        .key("completion-scroll")
        .w_full()
        .max_h(318.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list);

    col()
        .key("completion")
        .anchored("composer", Side::Top, rune::Align::Start, 6.0)
        .w(640.0)
        .padding(8.0)
        .radius(k.radius.md)
        .fill(k.c.bg_base)
        .border(1.0, k.c.border_strong)
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .px(8.0)
                .pb(6.0)
                .child(
                    text(subject.to_string())
                        .font(k.ty.small_medium)
                        .color(k.c.text_accent)
                        .grow(1.0),
                )
                .child(
                    text(format!("{}/{}", completion.selected + 1, total))
                        .font(k.ty.small)
                        .color(k.c.text_faint),
                ),
        )
        .child(list)
}

/// The hot-keys reminder on the window's last rows, one binding never split.
pub fn hotkeys_strip(_state: &State, k: &Kit) -> El {
    let mut row_ = row()
        .w_full()
        .flex_wrap()
        .gap(12.0)
        .px(12.0)
        .py(4.0)
        .fill(k.c.bg_base);
    for (index, entry) in HELP.iter().enumerate() {
        row_ = row_.child(
            row()
                .key(format!("help-{index}"))
                .center_y()
                .gap(4.0)
                .child(
                    text((*entry).to_string())
                        .font(k.ty.small)
                        .color(k.c.text_faint)
                        .nowrap(),
                ),
        );
    }
    col()
        .w_full()
        .fill(k.c.bg_base)
        .child(el().w_full().h(1.0).fill(k.c.border_muted))
        .child(row_)
}
