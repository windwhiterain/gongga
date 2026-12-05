# One wheel path for history and streaming

Status: fixed and verified with the real TUI in a pseudo-console.

## Report

The streaming reservation had its own wheel branch. It swallowed every wheel
event over the reservation, even when the streaming block was already at its
newest row or its body fit. The history pane therefore could not receive the rest
of the same scroll gesture.

## Fix

`Screen::scroll_at` no longer special-cases the streaming reservation. Both history
and streaming now use the same order: ask the box under the pointer to scroll, then
ask the pane when there is no box or the box cannot move. Margins and rules still
belong to the pane.

## Evidence

The mock client drove the real `gongga-tui.exe` with forty history rows and a
twenty-line streaming block. The sequence was: scroll history up, open the streaming
block, scroll it up one notch, then scroll down ten notches over its last row.

- Before: the streaming block reached its newest row, but history stayed at
  `filler 20` and never returned to `filler 40`.
- After: the same sequence ended with `filler 40` visible while the streaming block
  remained at its newest row.
- Existing gates passed: `scroll_symmetric`, `blocks_survive_scroll`, and
  `widget_survives_scroll`.

Raw observations are under `.dev/verify/` and `.dev/mock/` in this worktree.
