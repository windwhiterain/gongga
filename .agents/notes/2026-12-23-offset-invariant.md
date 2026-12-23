# Offset invariant

Date: 2026-12-23
Branch: `fix/offset-invariant`
Status: runtime fix implemented; verification pending.

## Contract

`Pane::offset` is the absolute history coordinate of the pane's first drawn row.
A drawn row is `top - offset`.

`offset` has two ordinary writers and no more:

1. the operator's scroll gesture;
2. going to or keeping the newest row.

A history interval change is not a scroll. `Older`, `Newer`, `Drop`, live appends,
block growth, and bound changes must not write `offset`. They preserve the reader
by changing block placement around the unchanged viewport, never by moving the
viewport itself.

Width reflow and whole-run replacement may reconstruct `offset` from an anchor
captured from the last drawn frame. That is coordinate restoration after the old
block identities or widths are gone, not an ordinary history mutation.

## Page insertion

When a page inserts at or above the first visible object, the visible suffix keeps
its `top`; the hidden prefix moves up to make room. When a page inserts below the
first visible object, the visible prefix keeps its `top`; the hidden suffix moves
down to make room. In both cases `offset` is unchanged and the first visible row
keeps its screen row.

`Pane::settle` no longer clamps a scrolled offset when ordinary bounds change. The
next scroll gesture performs that clamp, so a changed bound cannot move the reader.

## Rejected behavior

`fb61c552` introduced `pane.offset += added as i64` in `Panes::insert_page`, and
`0733a3a4` retained it. That made page insertion a third offset writer and caused
the live scroll jump. The fix removes that write and places the page by moving
hidden blocks instead.
