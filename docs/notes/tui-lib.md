# tui/lib.rs — the terminal front-end loop

`Tui` owns the terminal, input, renderer and per-window runtime state. The client
process owns the server connection, transcript copy and index intervals.

After each loop step the front-end may emit one intent: completion, pane height,
pane width, viewport, a submitted line, an operation or quit. `Viewport` is the
only report about what a pane reads. It carries object ordinals inside the run,
never transcript row numbers.

`next_event` paints before waiting and takes each intent once. There is no
per-frame `Insert` request and no latch for a page: the client compares the reported
viewport with its interval and asks for the one change it needs. Viewport dedupe
compares window identity exactly as well as page-banded ordinals. A `Server` frame,
and a `Repoint` frame that drops the windows the client no longer holds, clear the
cached room, column, and viewport reports: those facts described the state before,
so the next loop reports them to the client without waiting for a scroll.

## Interval deltas from the pipe

`Replace`, `Insert` and `Trim` are control frames, not sequences of live events.
They hand over finished objects or a closed interval in canonical transcript
coordinates. `Insert` places the client-ordered page before `before`; `Trim`
removes rows outside `[lo, hi]`.
Every old object keeps its integer position.

Live `Line`, `Stream`, `ToolCall`, `Relabel` and `Document` frames draw or grow one
object. A structured `ToolCall` ends argument streaming and opens its result with
a spinner and elapsed clock on the result row. A finished tool result in a page
is also a verdict: it stops that result's clock just as a live terminal stream or
relabel does. A session's turn stop ends every remaining clock for that session,
so a missing tool verdict cannot leave an idle window animating.

## Input and view state

A plain left click on a link glyph inside a pane opens that link and never toggles
the row under it (`docs/notes/tui-links.md`); clicks elsewhere in a pane keep their
fold or selection behavior. The sticky session is the target of PageUp/PageDown
and Ctrl+Down. A click selects
a session; Ctrl+Click toggles one; Shift/Alt+Click selects a visible range. The
session list and shown set belong to the front-end. Folding, header expansion and
unseen marks are view state and never delete blocks.

Ctrl+Down pins the sticky pane to its newest object. The next viewport report tells
the client to extend the interval to the server's end, so "bottom" means the newest
message rather than merely the newest object already held. Nothing else pins a
pane: submitting a line, selecting a session, clicking a header and re-showing a
window all leave every pane where its reader left it (see `tui-panes.md`).

## Completion and path candidates

`Screen::completion` is `client::CompletionSession` (the same state machine the
desktop uses; see `docs/notes/client-complete.md`). In pipe mode `next_event`
calls `line_changed` and emits `UiIntent::Complete` once per changed line or
caret; the drawn popup stays up until the answer replaces it (`refresh_completion`
in pipe mode no longer closes it). Tab calls `tab_pipe`, and `set_completion`
returns the follow-up `UiIntent::Complete` for `run::apply_frame` when an answer
spends a pending Tab. Every `CompletionUpdate` with `changed` (and any accepted
`edit`) sets `dirty` so `draw` paints the new popup immediately rather than
waiting for an unrelated frame. Only `is_open` popups accept keys or selection
moves. In-process mode uses `refresh_local` and `tab_local` on the shared
completer.

A path candidate is compared with the text it replaces inside
`Completion::accept`, ignoring surrounding quotes and a trailing comma. An equal
target moves the caret after the quote; a different target keeps the caret inside
the closing quote. The comparison happens when the candidate is applied, so an
already closed JSON string follows the same rule as one still being typed.

See `tui-panes.md`, `tui-log.md` and `client-render-wire.md`.
