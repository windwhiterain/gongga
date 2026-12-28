# tui/panes.rs — views over one log

A line names its window, and every view reads that window's own blocks. The layout
says what a frame shows, never what the client holds.

`Pane` is runtime state: its kind, absolute scroll offset, whether it follows the
newest object, its scroll bound, the top of its interval, and the last measured
height, row count and width.

## Offset and bounds have explicit writers

The operator's scroll gesture writes `offset`, and going to or keeping the bottom
writes it. A history interval change is not a scroll: `Insert`, `Trim`,
live appends, block growth, and bound changes must not write `offset`. They keep
the reader by placing blocks around the unchanged viewport. A page above the
visible suffix moves the hidden prefix; a page below the visible prefix moves the
hidden suffix. Visible blocks keep their `top`, and `top - offset` stays fixed.

A width reflow may reconstruct `offset` from an anchor captured from the last drawn
frame. That restores a coordinate after block identities or widths change; it is
not an ordinary history mutation. Every frame records the anchor from the viewport
it actually drew, and resize uses that last drawn anchor rather than coordinates
already mutated by an asynchronous document refit. A whole-run `Replace` is the
other case: every `BlockId` is gone, but a scrolled pane's reading row is kept by
its transcript index -- the block with that index keeps its screen row, otherwise
the first block after it holds the top of the pane, and when the run holds none
after it the last block does. The restored offset is clamped into the new run, so
the viewport never opens on padding and never lands on the newest row by itself; a
following pane still follows the newest row. The offset also restores a
width-dependent change in the history viewport's
screen origin. That restored offset may lie outside the run's normal scroll
bounds; the viewport pads the exposed side so the anchor does not move. The next
scroll gesture clamps back into the run and clears the anchor.

The implementation removes the `fb61c552` compensation write: page insertion
moves hidden blocks and leaves `offset` untouched. `Pane::settle` likewise leaves
a scrolled offset unchanged when ordinary bounds change. A geometry change with
no resize anchor clamps once to the new bounds; with an anchor, the restored
offset may remain outside the run and the viewport pads the exposed side. The next
scroll gesture clamps normally. See `.agents/notes/2026-12-23-offset-invariant.md`.

`scroll_by` clamps within the pane's signed interval. Its lower bound is `first`,
not zero, because an older page can place objects at negative positions. Every
layout stores the ledger's signed `first` together with `max_scroll`, offset,
follow state and measured width; copying only some of them mixes two coordinate
systems.

## Viewport reports

For each drawn session pane, `views` reports `(window, first, last, follows)`:
the first and last transcript-row ordinals in the viewport and whether its bottom
is the run's end. When the viewport follows the tail, `last` is the one-past
ordinal that the client clamps to the interval's newest row. A pane that has not been drawn reports nothing. The report changes
by a page or when `follows` turns, never per wheel notch.

The pane does not know a transcript index, does not hold an `actual` range and
does not request `Insert` or `Trim`. The client maps the ordinals onto its interval
and sends one canonical interval operation.

The list is drawn from the announced roster as a tree. Folding and expanded headers
are view state only, and header or streaming expansion is drawn in overlay rects
that never change `slot.body` or the base history/streaming split. Hiding a session removes its pane from the split but keeps its
blocks and its runtime pane in `Panes::hidden`. Showing it restores that pane with
its scroll state, and the client's whole-run `Replace` then keeps a scrolled pane on
its reading row as above; a following pane follows the newest row.

Nothing but the operator's own gestures moves a pane to its newest row: `Ctrl+Down`
and the go-to-bottom button call `Panes::pin`, and no submitted line, selected
session, header click or replaced run writes it.

See `tui-log.md` and `client-lib.md`.
