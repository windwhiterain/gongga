//! The terminal's frame loop: the frames the client process sends.
//! See `docs/notes/tui-run.md`.

use client::LineKind;
use client::render_wire::{RenderMessage, UiIntent};

use crate::Tui;

/// Applies one frame, answering with an intent when the frame asks for one.
///
/// # Invariant
///
/// A drawing frame names its own transcript row, so it draws exactly once at that
/// index and nothing has to be paired with a stamp frame later. Control frames are
/// not drawings: they land on view state.
pub(crate) fn apply_frame(tui: &mut Tui, frame: RenderMessage) -> Option<UiIntent> {
    match frame {
        // Only an empty prompt takes a draft: the operator's next line is not replaced.
        RenderMessage::Draft { text } => {
            if tui.input_is_empty() {
                tui.restore_input(&text);
            }
            None
        }
        RenderMessage::Server { label, .. } => {
            tui.reset_client_geometry();
            tui.set_server_text(label);
            None
        }
        RenderMessage::Repoint { .. } => {
            tui.drop_windows();
            None
        }
        RenderMessage::Replace { window, rows } => {
            tui.replace_rows(&window, &rows);
            tui.reset_viewport();
            None
        }
        RenderMessage::Trim { window, lo, hi } => {
            tui.trim_rows(&window, lo, hi);
            tui.reset_viewport();
            None
        }
        // The words changed: ask again for the line the operator is on.
        RenderMessage::Vocabulary { .. } => Some(complete_intent(tui)),
        RenderMessage::Evolve { .. } => None,
        RenderMessage::EvolveReady { .. } => None,
        // The terminal types a command line: it draws no new-session form.
        RenderMessage::Choices { .. } => None,
        RenderMessage::Completion {
            line,
            cursor,
            start,
            end,
            subject,
            items,
        } => tui.set_completion(client::Completion {
            line,
            cursor,
            start,
            end,
            subject,
            items,
            selected: 0,
        }),
        RenderMessage::StickySession { name } => {
            tui.set_sticky_session(name.as_deref());
            None
        }
        RenderMessage::PathChunk {
            request,
            data,
            offset,
            eof,
            error,
        } => tui.receive_path_chunk(request, &data, offset, eof, error.as_deref()),
        RenderMessage::Insert {
            window,
            rows,
            before,
        } => {
            tui.insert_rows(&window, &rows, before);
            tui.reset_viewport();
            None
        }
        drawing => {
            draw(tui, drawing);
            None
        }
    }
}

/// The client's vocabulary is not this window's; it asks for its own line.
fn complete_intent(tui: &Tui) -> UiIntent {
    let (line, cursor) = tui.input_line();
    UiIntent::Complete { line, cursor }
}

/// Applies one drawing frame to the window.
///
/// # Invariant
///
/// A frame carries the transcript row it is written as, so the window places it at
/// that index: nothing is drawn twice and no stamp frame precedes it. See
/// `docs/notes/tui-render-wire.md`.
fn draw(tui: &mut Tui, frame: RenderMessage) {
    match frame {
        RenderMessage::Line {
            window,
            kind,
            text,
            index,
        } => tui.push(&window, kind, &text, index),
        RenderMessage::Stream {
            window,
            key,
            kind,
            prefix,
            text,
            done,
            index,
            links,
        } => tui.stream(&window, &key, kind, &prefix, &text, done, index, &links),
        RenderMessage::Status { text } => {
            // The server's own facts: a note this window made is over.
            tui.set_status_kind(LineKind::System);
            tui.set_status(&text);
        }
        RenderMessage::Note { kind, text } => tui.say(kind, &text),
        RenderMessage::Layout { layout } => tui.set_layout(&layout),
        RenderMessage::Render {
            block_size,
            box_edge,
            outline_width,
        } => tui.set_render(block_size, box_edge, outline_width),
        RenderMessage::Outline { window, nodes } => tui.set_outline(&window, &nodes),
        RenderMessage::Jump { window, index } => tui.jump_to(&window, index),
        RenderMessage::Rewrite { window, key, text } => tui.rewrite(&window, &key, &text),
        RenderMessage::ToolCall {
            window,
            key,
            head,
            streamed: _,
            started_at,
            index,
        } => tui.describe(&window, &key, &head, started_at, index),
        RenderMessage::Relabel {
            window,
            key,
            tag,
            kind,
        } => tui.relabel(&window, &key, &tag, kind),
        RenderMessage::Forget { window } => tui.forget(&window),
        RenderMessage::Clear { window } => tui.clear(&window),
        RenderMessage::Stopped { session, failed } => tui.stopped(&session, failed),
        // SPEC's `output` as finished rows: the client parsed and wrapped it once.
        RenderMessage::Document {
            window,
            key,
            kind,
            tag,
            rows,
            code_blocks,
            done,
            index,
        } => tui.document(&window, &key, kind, &tag, &rows, &code_blocks, done, index),
        // The control frames were answered by `apply_frame`.
        RenderMessage::Draft { .. }
        | RenderMessage::Server { .. }
        | RenderMessage::Repoint { .. }
        | RenderMessage::Vocabulary { .. }
        | RenderMessage::Completion { .. }
        | RenderMessage::Insert { .. }
        | RenderMessage::Trim { .. }
        | RenderMessage::Replace { .. }
        | RenderMessage::PathChunk { .. }
        | RenderMessage::StickySession { .. }
        | RenderMessage::Evolve { .. }
        | RenderMessage::EvolveReady { .. }
        | RenderMessage::Choices { .. } => {}
    }
}
