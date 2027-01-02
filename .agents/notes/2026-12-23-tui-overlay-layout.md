# TUI overlays must not displace window layout

## Symptom

Expanding a completion popup, a session header, or the streaming reservation changed
how much room other windows and events had on screen.

## Root cause

- `slot_of` measured an expanded header into extra header rows, shrinking `slot.body`
  and feeding a new `history_height` into `Pane::settle` (new scroll bounds and
  viewport ordinals).
- `Log::streaming_height` returned `block_size` when expanded, and both
  `Log::streaming_rows` and `Log::split` used it for the base split. Opening an item
  or expanding the stream took rows away from history. Command chrome also used
  `streaming_rows_natural` with `block_size`, shrinking the shared body area.
- Mouse hit-testing did not know about overlays drawn on top, so clicks and wheels on
  a completion popup or on covered rows reached the windows underneath.

## Fix

- Base layout is always measured folded: one header row (plus seam), base tail rows
  independent of `streaming_expanded`, and command chrome on the base tail height.
- Expansion renders in dedicated overlay rectangles (`Slot::header_overlay`,
  `Slot::stream_overlay`, `command_stream_overlay`, `completion_rect`) drawn with
  `Clear` after the base widgets. `completion_rect` is clamped above the input so it
  never covers the prompt or help row.
- Hit-testing (`session_at_row`, `pane_at_row`, `cell_at`, `scroll_at`) resolves the
  topmost overlay first and treats completion popups as modal to the pointer. Stream
  overlay hit/scroll helpers receive explicit content heights and never touch hidden
  history rows.

## Verification

- `cargo build -p gongga-tui`, `cargo test -p gongga-tui` (10 passed), `cargo build -p gongga-mock-client`.
- `uv run --no-project python scripts/tui_gate.py`: 17/17 real ConPTY cases PASS.
- Temporary real-ConPTY probe (two shown sessions, long wrapping header, item opened in
  stream overlay, completion popup): only rows inside each overlay changed; base history
  rows, other session rows, prompt row, and help row stayed at exact positions; wheel/click
  inside overlay or popup never scrolled or activated hidden windows; collapsing overlays
  restored the exact base history positions. Evidence in `.dev/verify/`.
