# Actual-interval refactor handoff (2026-12-03)

## Objective

Make the client's `actual` index interval the only statement of what a window
renders. The UI holds one contiguous run of render objects. The client changes the
interval and sends only whole-object deltas (`Replace`, `Older`, `Newer`, `Drop`);
the UI reports viewport object ordinals and pane geometry, never transcript row
numbers. `keep_rows` bounds the interval without cutting the viewport.

## Completed

Commit `0735115a20cf` (`client: make the window run one index interval`) is on
`main` and on `feature/actual-interval` in
`C:/resource/gongga/.worktrees/actual-interval`.

Implemented:

- `Window::held: Interval` is runtime client state; the `sync` table is removed.
- One row gate: rows already in the interval are never drawn again.
- Live row assembly for operator lines/tool verdicts published with index `0`.
- Snapshot joins for partial `get_trajectory` answers.
- `Replace/Older/Newer/Drop` pipe messages; `Viewport` intent with object ordinals.
- Removed `Landed/Older/Newer` intents, row stamps, `held`, `mark`, `rewind`, and
  the dead `window_cache.rs` / `tui-cache.md`.
- Fixed pane relayout mixing `first` with `max_scroll`, which panicked on scroll.
- Finished tool results arriving in pages now stop their call clocks.

## Verification that passed

In the isolated worktree, with real TUI processes:

- wheel up / PageUp: history stayed visible, no panic;
- Ctrl+Down: returned to the newest message;
- `keep_rows=20`: shrink preserved the viewport and bottom navigation;
- same-home restart: empty front-end run was replaced from the server tail;
- duplicate user-row frames: 0 in the final scenarios;
- `cargo build -j 1`: exit 0;
- `cargo test -j 1 -p gongga-client --lib`: 5 passed;
- `cargo fmt --check`: exit 0;
- test-layout: 0 violations;
- comments: baseline 125, current 107, new 0;
- skill contract: passed.

Data: `C:/resource/gongga/.dev/verify/f3def2242f-actual-interval.json`.

## Original failure (resolved by c9d043ed)

After the user restarted, they report scrolling still does not work at all and
that history messages will not scroll into view (`历史消息滚不出来`).

Observed after restart:

- the live TUI is `C:/resource/gongga/target/debug/gongga-tui.exe`, pid 42940;
- its client is pid 44760; server pids 10296/44128 use
  `C:/Users/17124/.gongga`;
- all three main binaries report version `0735115a20cf`;
- main binary hashes differ from the isolated verified binaries, expected from
  separate worktree builds but not yet proven harmless;
- main tree is clean at `0735115a`;
- the original parallel work is safely stored at `stash@{0}`:
  `parallel work before actual-interval merge 2026-12-03` (142 changes, not restored).

The passing L3 scripts explicitly clicked the session row before scrolling. The
user's restarted window has not been observed with key/mouse tracing. Do not
assume the bug is fixed in the user's actual window.

## Root cause and fix

`Log::replace` drops the window ledger, including its measured width. A refill
that arrives before the next frame therefore inserted blocks at width zero,
assigned one-row placeholder positions, and then rewrapped them at the real pane
width without placing them again. The resulting overlapping positions made the
history viewport believe there was no scroll range; a replacement could also
leave the pane empty.

`c9d043ed` defers positioning for an unmeasured run and assigns every block its
one position after the first real-width layout. Measured pages and live blocks
keep the existing insertion rule. The fix is merged into `main` as `a3ca01fe`.

The earlier wheel evidence was invalid: `scripts/tui_live.py` aimed its wheel at
the fixed streaming reservation, which intentionally swallows the gesture. The
final verification aimed inside history. Before the fix, PageUp reported
`offset == max_scroll == -18` and emitted no refill. After the fix it reported
`offset=20, max_scroll=20`, moved to `offset=2`, emitted a new viewport, and the
old marker appeared.

Final real-TUI run: `.dev/live/20261203-174412` in the isolated worktree.
Measured data: `.dev/verify/0735115a20cf-dirty-first-layout.json`.
History wheel and PageUp reached `OLDHISTORYMARKER`; Ctrl+Down and wheel-down
returned to the newest fourth-turn message; 0 post-content blank frames, 0
duplicate marker/newest frames, no panic. Build, 10 TUI tests, 5 client tests,
format, layout, and skill contract passed. The touched file added 0 comments
violations. `ship.sh --check` remained red only because the isolated content
checkout is protocol 19 while the build reads 20.

## Continuous paging follow-up

The first-layout fix exposed a second bug on large transcripts. `Pane::settle`
computed the ledger's signed `first` but never stored it, so after an `Older`
page placed blocks at negative positions the pane still clamped at zero. The
first wheel moved from offset 3 to 0 and every later wheel/PageUp was stuck.
`0a45f172` stores `first` in `settle` and extends the client's target by one pane
height when the viewport reaches the run's first object.

Verification used 655 real transcript rows copied read-only from the live `tui`
session into an isolated test session. Repeated wheel offsets continued through
`0 -> -3 -> -6`; PageUp continued through `-24 -> -42`; 51 `get_trajectory`
requests were observed during continuous wheel paging. A clean side-target build
then paged to the oldest `You are continuing` message and Ctrl+Down returned to
the newest. The capture has 0 post-content blank frames, 0 duplicate marker
frames, and no panic. Data: `.dev/verify/continuous-page-result.json`; run:
`.dev/live/20261203-183451`.

Build, 5 client tests, 10 TUI tests, format, layout, and skill contract passed.
The two touched Rust files added 0 comments violations. Temporary diagnostics
were removed; the concurrent `seq -> index` client edits remain unstaged.

## Deployment pending

The main TUI currently running from
`C:/resource/gongga/target/debug/gongga-tui.exe` predates `0a45f172`. After the
user closes that window, run `cargo build -j 1` in the main worktree and restart
the TUI. Do not hand-copy the side-target binary and do not kill the user's
window.

## References

- @file(AGENTS.md)
- @file(SPEC.md)
- @skill(whiting-dev)
- @file(docs/notes/client-lib.md)
- @file(docs/notes/client-render-wire.md)
- @file(docs/notes/tui-panes.md)
- @file(docs/notes/tui-log.md)
- @file(docs/notes/tui-lib.md)
- @file(crates/client/src/lib.rs)
- @file(crates/client/src/window_refill.rs)
- @file(crates/tui/src/lib.rs)
- @file(crates/tui/src/panes.rs)
- @file(crates/tui/src/log.rs)
- @file(scripts/tui_live.py)
