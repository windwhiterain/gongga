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

## This session: the chain, and three holes in it

Live runs (all in `.dev/blank-open-*`, disposable home copied from `.dev/live-home`,
plus `dangling-row`'s 733 rows copied in as `long`) filled the window in every
shape tried: click a session row from an empty layout, `/set_render_session`,
a session shown at startup from `client.toml`, A→B→A re-show, a 733-row session,
a session streaming while its window opens, a wheel through the history. So the
plain click path works; the holes are in the *caches* the first fill hangs on.

### A. The TUI invents a pane the client does not render

`Tui::set_layout` (`crates/tui/src/lib.rs:1331`) appends `sticky_session` to
`shown` when the client's `layout.shown` lacks it and `layout.listed` has it.
The client does not render that session: `Frame::drawn` and
`PipeFrontend::shows()` both come from the last Layout's `shown`
(`crates/client/src/main.rs:343`), so the client never calls `update` for that
window, never watches it, and `PipeFrontend::send` drops every frame addressed to
it. The pane is blank until the session is actually shown.

Observed: `/set_sticky --type session --value peer` leaves `sticky=peer`,
`show[peer]=false`; the next Layout the client sends (any session-title change)
makes the TUI draw a `[peer]` pane. The client's `shown` never has it.

### B. The TUI's geometry caches outlive the client's windows

`Client::repoint` clears `self.windows` (`crates/client/src/lib.rs:1627`) and
`PipeFrontend::send(Repoint)` calls `Tui::drop_windows`, but neither clears
`Tui.viewed` / `Tui.rooms` / `Tui.columns`. `063e88fd` cleared them only on a
`Server` frame (client reconnect). After a repoint the new client has no view for
any pane, the TUI's `same_view` says the report is unchanged, no `Viewport` is
sent, `Client::update` returns on `window.view?`, and the window stays blank until
a wheel changes the viewport and forces a report. Exactly the reported symptom.

### C. A wheel on the streaming overlay's top row panics the window

`Screen::cell_at` (`crates/tui/src/lib.rs:597`) builds
`(local > 0 && local <= tail_height).then_some(local - 1)`: `then_some` evaluates
its argument eagerly, so `local == 0` (the overlay's first row) subtracts with
overflow. The operator's `~/.gongga-client/tui-panic.log` has it as the last
entry (`crates\tui\src\lib.rs:597:73: attempt to subtract with overflow`,
written 10:30 today, from `Tui::handle_mouse` → `Screen::scroll_at`). A wheel over
an opened stream box kills the window.

### Why it keeps coming back

A newly opened window's first page hangs on three caches that are each older than
the client's window state: `Window::view` (`update` returns on `window.view?`),
the TUI's `viewed`/`rooms`/`columns` dedupe, and the pipe's `drawn`/`shows`. Each
report so far patched one of them (`4994dfd9` kept a view across the greeting,
`063e88fd` cleared the TUI cache on a `Server` frame, the watch change made
`set_shown` drop a newly shown window). The first fill is still driven by "did a
report change?", not by "does a shown window have an empty run?".

### Plan

1. `Tui::set_layout` no longer adds `sticky_session` to `shown`; the client's
   `layout.shown` is the only statement of which panes exist.
2. Clear the TUI geometry caches on `Repoint` as well (`reset_client_geometry`).
3. `then_some(local - 1)` → `then(|| local - 1)`.
4. (needs the operator's word: changes the documented invariant "nothing is asked
   for before a viewport report") let `Client::update` fill a window whose run is
   empty without waiting for `window.view`: the empty-run target
   `[server - room + 1, server]` does not read the view at all.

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
