# A newly opened session window shows no history until a wheel turn

Date: 2026-12-26
Branch: `main` (no worktree open; the last one was removed)

## Report

The operator opens a session window and its history stays blank until a wheel
turn; then it fills. They report this has come back more than once.

## What is already done (this session, all merged on `main`)

- `914d75ee` every drawing frame carries its own transcript row (`index` on
  `Line`/`Stream`/`Document`/`ToolCall`, the `Row` stamp frame deleted);
  `Log` orders the run by row only, no key lookup, no reordering; `insert_page`
  places the client's deduplicated page at `before`; the TUI's `Panes` restores
  the reader's row from an anchor; gate cases `…_above_scrolled_view_keeps_rows`
  compare the frame before the insert with the final one.
- `d16b6c1c` a page or block above the visible suffix moves only the hidden
  prefix (this is the fix for "scroll up makes the bottom rows vanish").
- `284bf324` the position contract in `Entry.position`'s docstring.
- `7c6135bc` (merge `b63e169f`) a position is written once; `place_run` is the
  only writer after entry; the pane restores the reader anchor.
- `8143e107` (merge `a530fbaf`) only a transcript row enters the run: a block
  with `index <= 0` has no slot; the client stamps the command window's two
  rows (1 and 2); gate case `rowless_stream_never_enters_history` covers the
  tool-call-arguments ghost that used to stick at the bottom of history.

## This report: where I got to

- Repro attempts did NOT reproduce it: a live `tui_live.py --scenario
  two-sessions` on current `main` filled the second window by itself; a mock
  with `Replace` for two windows drew both panes. So the fault is on the path
  that turns a new pane's first report into a fill, not in the drawing.
- Code path read so far:
  - `Panes::views` and `Panes::rooms` (`crates/tui/src/panes.rs:706`, `:858`)
    report only panes with `last_height > 0`; `last_height` is written by
    `Pane::settle` from `crates/tui/src/render.rs:1218` (after a frame draws).
  - `Tui::next_event` (`crates/tui/src/lib.rs:1738`) sends `UiIntent::Viewport`
    when `same_view(&self.viewed, &viewed, &self.rooms)` is false; `same_view`
    compares lengths and `first/room`, `last/room` buckets.
  - Client: `UiIntent::Viewport` → `Client::note_view`
    (`crates/client/src/lib.rs:3215`); the fill is requested by
    `Client::update` (`crates/client/src/lib.rs:3108`), whose only caller is
    `crates/client/src/window_refill.rs:87`.

## Next action

Read `crates/client/src/window_refill.rs` around line 87 and whatever decides
to call it after `note_view` (`crates/client/src/runtime.rs`), then: does a new
window's first `Viewport` (first=0, last=0, follows=true) reach `update` with a
room, and does `update` request the `Replace` fill for a `held` that is empty?
A scroll changes `follows`/`first` and re-sends the report, which is why the
symptom looks like "needs a wheel turn".

## Blockers (state, not code)

- The live window (`gongga-tui` pid 66008, started 17:31) still runs `b63e169f`.
  `mbx build` in `main` fails with `failed to remove file
  target/debug/gongga-tui.exe — 拒绝访问` because that process holds the file and
  its hard link was broken by an earlier `mv`/`cp`; the operator has to Ctrl+Q
  once before a rebuild, and after that the file is mbx-managed again.
- `crates/server/ship.toml` reads protocol 45 while the `ship/` content repo is
  at 44 (its gitlink pin is older still, 43): any fresh worktree's server fails
  `ship validate failed`, which is why the live runs needed a home whose ship
  copy was edited to say 45. The `ship` pointer and the content need publishing
  together.
- `evolve` cannot run while the build cannot replace that binary; the owner
  check also refused pid 49184 earlier because its image file had been deleted
  (fixed by the operator restarting the window).

## References

@file(docs/notes/tui-log.md) @file(docs/notes/tui-panes.md)
@file(.agents/notes/2026-12-23-offset-invariant.md)
@file(.agents/notes/2026-12-25-frame-carries-its-row.md)
@file(scripts/tui_gate.py)
