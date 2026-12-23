//! The native window's root element tree.

use rune::{Cx, El, col, el, row, text};
use rune_kit::Kit;

use crate::chrome;
use crate::session_list::sidebar;
use crate::state::State;
use crate::transcript::shown_panes;

pub fn root(state: &State, cx: &mut Cx<State>) -> El {
    let dark = state.theme_dark.unwrap_or_else(|| cx.system_dark());
    let k = theme_kit(dark);
    state.report_measurements(cx);

    let mut top = col()
        .w_full()
        .fill(k.c.bg_base)
        .child(chrome::top_bar(state, dark, k))
        .child(el().w_full().h(1.0).fill(k.c.border_muted));
    if state.model.ended.is_some() {
        top = top.child(chrome::ended_banner(state, k));
    }

    let mut body = row()
        .w_full()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .min_h(0.0)
        .child(sidebar(state, k));
    if state.sidebar_open {
        body = body.child(el().w(1.0).h_full().fill(k.c.border_muted));
    }
    body = body.child(shown_panes(state, k));

    let mut bottom = col().w_full().fill(k.c.bg_base);
    if !state.model.quota.is_empty() {
        bottom = bottom.child(chrome::quota_strip(state, k));
    }
    if !state.model.command.is_empty() && !state.model.entries(&state.model.command).is_empty() {
        bottom = bottom.child(chrome::command_strip(state, k));
    }
    bottom = bottom
        .child(chrome::composer_area(state, k))
        .child(chrome::hotkeys_strip(state, k));

    col()
        .w_full()
        .h_full()
        .fill(k.c.page)
        .child(top)
        .child(body)
        .child(bottom)
        .child(
            row().child(
                text("0000000000")
                    .key("measure-mono")
                    .font(k.ty.mono.lh(crate::transcript::LINE_PX))
                    .opacity(0.0),
            ),
        )
        .child(
            el().key("overlay-host")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .overlay_target("completion"),
        )
}

fn theme_kit(dark: bool) -> &'static Kit {
    rune_theme_opencode::kit(dark)
}
