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

### Done (branch `fix/first-page-without-viewport`, commit `5ef0d2fe`)

The operator allowed the invariant change and said to close the class from the
code rather than reproduce it:

- `Client::update` sizes an empty run by the pane's height alone: `view?` is asked
  for only on a target measured in the run's ordinals, and the "run's top" extend
  reads the view through `if let Some(view)`.
- `window_refill::update_windows` is driven by `Client::shown` and the reported
  room (`WindowFacts::room_of` is `Option<usize>` now); the front-end's `drawn`
  list, `Frame::drawn`/`mark_drawn`/`begin_frame` and `WindowFacts::drawn` are
  gone. No report a front-end dedupes stands between showing a window and asking
  for its first page.
- `Client::set_shown` empties the window entry (`*window = Window::default()`)
  instead of removing it, so the first update after a showing finds the entry and
  does not wait for a report only a drawing makes.
- `Tui::set_layout` no longer adds `sticky_session` to `shown`; a sticky target the
  roster still lists is a target, not a pane.
- `Tui::drop_windows` (the `Repoint` frame) clears `viewed`/`rooms`/`columns`.
- `Screen::cell_at`: `then(|| local - 1)` and a saturating `tail_height`.
- The desktop made the same push in its model's Layout arm; it is gone too
  (branch `fix/desktop-sticky-pane`, commit `a9d7b034`). `scripts/desktop_selftest.sh`
  has 4 failures on main with and without that change (`running tool clock drawn`,
  `click summary unfolds all call fields and result body`, `light theme toggle
  changes window surface`, `scenario PNGs written and non-trivial`), so they are
  not this change's.

Evidence (worktree `.worktrees/first-page`, `.dev/verify/5ef0d2fe-first-page.json`):

- headless, no viewport intent at all: frames `[layout, status, render, server,
  layout, status, replace]`, 9 rows `1..9` — exit 0. (Under the old rule `update`
  returned on `window.view?` and no fill could be asked for.)
- real TUI, 100x30, main shown at startup, click peer (solo), click main (solo):
  exit 0, final grid holds main's pane with its history, 5 `get_trajectory`
  requests.
- real TUI, `/set_sticky session peer` then a layout frame: exit 0, one pane
  (`[main]`), no `[peer]` pane header in any frame.
- gates: `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`
  (13 packages, 0 violations), `submodule_clean_check`, `git_check`,
  `server_dry_run_selftest` (PASS · 5eb5b471), `skill_contract` (PASS 14),
  `python_check` (PASS 4 projects · 5eb5b471), `migrate_chain_check`,
  `cargo test -p gongga-client --lib` (5 passed), `cargo test -p gongga-tui --lib`
  (10 passed), `cargo check -p gongga-desktop`: exit 0.
- not run: `handoff_selftest` (no schema or handoff change), `ship.sh --check`
  (no content change).

## Later in the same session: the scroll complaints

### 4d83ad3a — one empty answer must not hold the viewport (stalled/joining)

After the first-page fix the operator still saw "wheel down is stuck; wheel up then
down reveals new rows". Three gates could refuse a Below fill for longer than their
reason, and `stalled` matched the symptom exactly (begin_fill clears it on ANY new
fill, and a wheel-up Above is a different range):

- `note_view` spends `Window::stalled` whenever the reported viewport changes;
- `announce_transcript` spends it when a row lands inside the marked range (any
  write, not only a range write);
- `show_row` clears `joining` when a row already whole in the run completes its write.

Checks: `cargo build`, client/tui unit tests, fmt, comments, layout, submodule, git,
skill, migrate, dry-run all exit 0. **未结案 then, resolved below**: "what made that
first Below answer empty" had no recorded answer at all -- the mentor session kept
no range and no 0-event answer; the observation was the operator's symptom, and the
root cause of "up then down" is `ca708bf6`. The lockout that remained is the
refused Above range below (section "fill-edge").

### ca708bf6 — a replaced window opens at its newest row (the real offset bug)

Reproduced live (733-row session, 100x30): show it, `wheel up 10`, hide it, show
another, show it again -> after the re-show the pane sits at the TOP of the page and
`wheel down 6` does not move it; `wheel up` then `wheel down` moves it. Root cause in
the TUI, not in fetching:

`Panes::replace` restored `offset` from the OLD run's (ordinal, screen_row) anchor.
`Replace` is only sent for a run the client no longer holds (set_shown reset, cut),
and `log.replace` leaves the new run's positions at 0 (width 0) until the next
layout, so `top_of(ordinal)` read 0 and `offset = -screen_row` -- outside the new run,
`follow = false`, and `settle` will not clamp it (geometry unchanged). The pane held
the top of the page and the clamp could not reach the bottom. An Above fill's
`insert_page` -> `restore_reader` rewrote a legal offset, which is why up-then-down
worked.

Fix: `Panes::replace` follows the newest row again (`follow = true`, anchors cleared,
`refresh_bounds`); `tui-panes.md`, `tui-log.md`, `client-lib.md` updated. Live: after
the re-show the pane shows the session's newest rows at once, no wheel. Gates:
build, fmt, comments, layout(13/0), submodule, git, skill, migrate, dry-run
(PASS . 8d66817c), `cargo test -p gongga-tui --lib` (10 passed), source gates on
merged main exit 0.

### open-bottom — a fitted document grew after the run was placed (the "not at bottom" open)

The operator's report after `fill-edge` and a rebuilt main window: opening a window on
their own (long) session or on `dangling-row/probe` did not land at the bottom, wheel
down did nothing, and up-then-down was needed. Reproduced in the real TUI on a copy of
the live home and pinned with a temporary dump: a fitted **document** page block is
built at width 0 (one placeholder row), the first layout's `rebuild` returned before
styling it, so the blocks after it were placed one row apart; the rows only appeared
when the frame first drew it (`ensure_links` → `document_lines`), and nothing re-placed
the run — `bounds`/`max_scroll` ended 72 rows above the drawn end, `from_bottom() == 0`
(no hint), so the wheel down clamped to the stale bound. Fix: `Entry::layout` styles a
fitted document the first time a real width is laid out, before placement. Details,
frames and the dump are in `@file(.agents/notes/2026-12-26-open-not-bottom.md)`.

Evolved live at 15:55 UTC, stamp `20261226-155513`, `parts [client, ui]`, from
`.worktrees/open-bottom` (branch `fix/open-bottom`, merged as `2037bdf2`); the window
now runs `.worktrees/open-bottom/.dev/evolve-20261226-155513/gongga-{tui,client}.exe`
(TUI 36256, client 61420). That worktree stays until the next evolve.

### fill-edge — a refused Above range never swallows a Below

Found while closing the chain from code (no live report needed). A window's run
starts at `held.lo = 6` for every session whose head slots 1..5 were never stamped
(42 of the 188 sessions in the operator's home; the first stored row is 6). The
pane sits at the run's top (`view.first == 0`), so `target_of` plus the
`view.first == 0 && held.lo > 1` extension puts `target.lo` at 1, and `update`

    if target.lo < held.lo { return self.begin_fill(..., Above, span(1, 5)) }

returned before the Below branch existed for it. `begin_fill` answered `None` when
that range was the one marked `stalled`, so `update` returned `None` outright: a
Below need (a row the stream stamped but did not deliver) was never asked while
the pane sat at the bottom. `note_view`'s stale-spend and the end-keyed mark only
made the same futile `1:5` ask repeat on every viewport move and on every transcript
end change.

Fix (`crates/client/src/lib.rs`): `Window::stalled` becomes `Window::absent`,
the set of edge rows an empty answer proved the transcript does not hold (the last
row asked for Above/Replace, the first for Below -- the only row a page can join
through). It is refused in `begin_fill`, dropped only by a `Transcript` write that
names the row (or a range covering it) or by a greeting/cut, and not by a viewport
move, an end change or another fill. `update` asks the next missing side when a
side is refused (owed range and ordinary target alike). `client-lib.md` and
`client-refill.md` updated.

Evidence: `.dev/fill-edge-check.sh` (real server + real `gongga-client`, headless
frames; a session whose first row is 6, a row written behind the server's back plus
a session-row republish so the stamp moves without a body). Old client (a4d11983):
viewport moves re-asked (`requests 2 -> 6`) and the missing row 13 never arrived
(`frames=["layout"]`, requests 7). New client: requests stay 2, row 13 fetched and
drawn alone. `scripts/head_refill_selftest.sh` PASS · 11s. Data:
`.dev/verify/71aa7347-fill-edge.json`.

### Delivery: the live window could not be handed the new client (and is now stuck)

Merged as `ab7a899a`; `evolve stage 20261226-143044` (parts client, build
`ab7a899a72cf`, root `.worktrees/evolve-window`) and `evolve swap` were run. The
swap asked the window and nothing happened. Two independent reasons, both in the
handover chain rather than in this change:

1. **Owner pid.** `evolve` names the pid the *server's* `--parent` carries (77904,
   the TUI the window was opened from) and `stage` refuses any other owner. After
   the 12:32 UI evolve the active window is its child TUI 76712 and the live
   client was started with `--parent 76712`; a client acts on an evolve record only
   when `record.owner == its --parent`. So the record was ignored. A direct
   `request_evolve(owner=76712)` went through, still ignored, this time by
   reason 2.
2. **Build identity.** The live client is `a4d11983`, whose `prepare` runs the
   staged pair's `--version` and requires its last word to equal the request's
   `build`. The staged pair is `ab7a899a`, which includes `4a0f2038` (remove the
   compile-time build identity): `--version` prints `gongga-client 0.2.0`. The
   main server's `request_evolve` payload no longer carries `build` at all, which
   the old client's `EvolveRequest` requires, so it cannot even deserialize one.

At 22:43:56 another session (`cap`) evolved the **server** to main `e0017f41`
(build `e0017f417d45`, protocol 10) with the old client (protocol 9) left in
place: the live client now reconnects in a loop (server.log: "the window this
server was started for speaks another protocol; not following it ... window=9
this=10") and `~/.gongga-client/.../state.db` stops at 22:47. The window has to be
reopened on a current `gongga-tui` (main's build, which carries `ab7a899a`);
no evolve can hand a post-`4a0f2038` client to a pre-`4a0f2038` one.

Staged but unused: `20261226-143044` (main `ab7a899a`, client) in
`.worktrees/evolve-window/.dev`. A second stage, `20261226-145249` (`3075f046` +
this fix, protocol 9) was built to match the protocol-9 server the window had
before the 22:43 server evolve, and went with `.worktrees/fill-edge` (removed, with
its branches) once that server was replaced. Disk was 97% used during all of this
(13.7G free; 19G after the worktree was removed); the live client logged
`磁盘空间不足 (os error 112)` at 22:16 while the evolve build ran, and the live
window is in a reconnect loop until it is reopened on a current `gongga-tui`.

### Evolve (12:32 UTC, stamp 20261226-123253)

Staged from `.worktrees/evolve-window` (branch `evolve/window`, main a4d11983) with
`parts [server, client, ui]`; build `a4d119834941`; swapped; the operator's window
now runs `.worktrees/evolve-window/.dev/evolve-20261226-123253/gongga-{server,tui,client}.exe`
(server 67880/78664, tui 76712, client 78588, old owner pid 77904).
**That worktree must stay** until the next evolve: the successor runs from it.
Measured: stage 6m12s (cargo build ~2.5 min cold target, 4 hits/15 misses, 575 MiB
stored on a 95% full disk; migrate_chain_check 0.26 s), swap 42 s (home snapshot
+ successor dry run + waiter proof). Next time reuse a warm worktree, and for a
window-only change `parts [client, ui]`.

## Blockers (state, not code)

- The old blockers here (window on b63e169f, target/debug locked, ship protocol 45
  vs content 44, evolve blocked) are gone: the window runs the evolved build and
  `crates/server/ship.toml` reads 50, matching the home's ship.
- New, from this round: main is ahead of origin; nothing was pushed.

## References

@file(docs/notes/tui-log.md) @file(docs/notes/tui-panes.md)
@file(docs/notes/client-lib.md) @file(docs/notes/client-refill.md)
@file(docs/notes/tui-render.md) @file(docs/notes/tui-lib.md)
@file(.agents/notes/2026-12-23-offset-invariant.md)
@file(.agents/notes/2026-12-25-frame-carries-its-row.md)
@file(.dev/verify/5ef0d2fe-first-page.json)
@file(scripts/tui_gate.py)
@skill(evolve) @skill(whiting-dev) @skill(handoff)
