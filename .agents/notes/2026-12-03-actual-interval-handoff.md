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
- `mbx build -j 1`: exit 0;
- `mbx test -j 1 -p gongga-client --lib`: 5 passed;
- `mbx fmt --check`: exit 0;
- test-layout: 0 violations;
- comments: baseline 125, current 107, new 0;
- skill contract: passed.

Data: `C:/resource/gongga/.dev/verify/f3def2242f-actual-interval.json`.

## Current unresolved problem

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

## Next action

1. Reproduce against the restarted main build with `scripts/tui_live.py`, but keep
   test homes inside a worktree. The main `ship/` currently speaks protocol 19
   while the build reads 20, so a fresh main home may refuse to start; use a
   protocol-20 test home or the isolated worktree's prepared content, never point
   a test at the user's live `C:/Users/17124/.gongga`.
2. Capture whether wheel/PageUp reaches `Tui::handle_mouse` / `Screen::scroll_by`,
   whether a sticky session exists, and whether `UiIntent::Viewport` is emitted.
3. Compare the actual main TUI/client pair with the isolated pair. If main's
   artifacts are mixed, rebuild main with `mbx build -j 1` after the other task's
   Cargo lock is free; do not hand-copy binaries.
4. Re-run the four user-visible criteria: up-scroll, no duplicates, reach newest,
   Ctrl+Down reaches newest.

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
