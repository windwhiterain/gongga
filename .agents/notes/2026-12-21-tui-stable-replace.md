# Stable TUI replacement position

Status: implementation and focused verification complete; ready to merge.

## Objective

Fix old-session scroll jumps without relying on client-home data. The client home
stores transcript rows and configuration, not scroll position. `Older`/`Newer`
and resize already anchor the view, but `RenderMessage::Replace` dropped every
`BlockId` and left the pane's old numeric offset against a new run.

A second bug was found in the preceding hidden-session render filter: the client
still believed the TUI held hidden rows, so showing a session did not request a
full replay. The server replay, not the SQLite copy, is the rendering source for
a refill.

## Changes in this branch

- `Client::set_shown` removes a window's held interval on the hidden-to-shown
  transition, forcing `get_trajectory --replay` to refill it.
- `Log::top_of` exposes an object ordinal's row coordinate.
- `Panes::replace` captures a scrolled pane's visible object ordinal and screen
  row, replaces the run, then restores that row against the new run. Following
  panes still follow the newest row.
- `Panes` keeps hidden pane runtime state in `Panes::hidden`, so hide/show does
  not discard the reader's offset before the replacement anchor is applied.
- `hidden_render_selftest.py` now requires a non-empty `replace` frame after
  showing a hidden session, not merely any live frame.
- `tui_gate.py` has a real-window `replace_does_not_move_view` case: it scrolls an
  old run, replaces the whole run, and compares the screen rows of the same
  visible objects.
- Documentation updated in `client-lib.md`, `tui-log.md`, and `tui-panes.md`.

## Verification so far

- `cargo build -p gongga-tui`: exit 0 before the final Python-only selftest edit.
- `cargo build`: exit 0.
- `python -m py_compile scripts/hidden_render_selftest.py`: exit 0 after fixing
  a missing closing brace in the new replacement-row assertion.
- `python scripts/hidden_render_selftest.py`: exit 0,
  `hidden-before=0`, `hidden-after=5`, `replace-rows=9`.
- `python scripts/tui_gate.py`: exit 0, 11 cases and 0 failures. The new case
  reports 21 replaced objects holding their screen row.
- `python scripts/tui_live.py --scenario input-priority`: exit 0, 200 frames.
- `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `bash scripts/skill_contract.sh`, `bash scripts/ship.sh --check`, and
  `git diff --check`: each exit 0.
- The live user TUI is still the main checkout's `5df43117859f` build; it has not
  been restarted and does not contain this branch's fix.
- A read-only check of the live client home found a separate `state.db`, an
  empty `state` table, and no persisted scroll/offset/viewport rows. Scroll
  position is TUI runtime state, not stale client-home data.

## Current files and processes

- Worktree: `.worktrees/tui-stable-replace`
- Branch: `fix/tui-stable-replace`
- Base when created: `93b1f71c`
- Main already contains `5df43117 Merge fix/tui-hidden-render`.
- Live TUI/client/server processes belong to the user's real home; do not kill
  them. They were started around 22:03 and are not this worktree's test processes.

## Next action

1. Commit the verified result and merge `fix/tui-stable-replace` to `main`.
2. Record `.dev/verify/<sha>-tui-stable-replace.json`.
3. Remove the worktree and branch after the merge.
4. The user must start a TUI from the merged main build before the live old
   session can exercise this fix; do not kill the current user processes.

## References

- @file(.worktrees/tui-stable-replace/crates/client/src/lib.rs)
- @file(.worktrees/tui-stable-replace/crates/tui/src/panes.rs)
- @file(.worktrees/tui-stable-replace/crates/tui/src/log.rs)
- @file(.worktrees/tui-stable-replace/scripts/hidden_render_selftest.py)
- @file(.worktrees/tui-stable-replace/docs/notes/client-lib.md)
- @file(.worktrees/tui-stable-replace/docs/notes/tui-panes.md)
- @file(.worktrees/tui-stable-replace/docs/notes/tui-log.md)
