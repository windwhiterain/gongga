# tui/panes.rs — views over one log

A line names its window, and every view reads that window's own blocks. The layout
says what a frame shows, never what the client holds.

`Pane` is runtime state: its kind, absolute scroll offset, whether it follows the
newest object, its scroll bound, the top of its interval, and the last measured
height, row count and width.

## Offset and bounds have explicit writers

The operator's scroll gesture writes `offset`, and going to or keeping the bottom
writes it. Page insertion also writes it when the inserted suffix is visible: the
suffix `top` and `offset` move by the same page height, so `top - offset` stays
fixed.

Every history mutation refreshes `first` and `max_scroll` immediately, before the
next wheel or page key. A bound changing under the view does not move the reader:
a page landing above, a row landing below or a block growing only changes the
numbers around the row being read. A width change is the exception: after reflow,
a scrolled pane adopts the
offset that keeps its middle visible user block on the same screen row. Every
frame records that anchor from the viewport it actually drew; resize uses the last
drawn anchor rather than coordinates already mutated by an asynchronous document
refit. The offset also compensates for a width-dependent change in the history
viewport's screen origin. That offset may lie outside the run's normal scroll
bounds; the viewport pads the exposed side so the anchor does not move. The anchor
survives the client's asynchronous document refits and is reapplied after each one.
The next scroll gesture clamps back into the run and clears it.

`scroll_by` clamps within the pane's signed interval. Its lower bound is `first`,
not zero, because an older page can place objects at negative positions. Every
layout stores the ledger's signed `first` together with `max_scroll`, offset,
follow state and measured width; copying only some of them mixes two coordinate
systems.

## Viewport reports

For each drawn session pane, `views` reports `(window, first, last, follows)`:
the first and last object ordinals in the viewport and whether its bottom is the
run's end. A pane that has not been drawn reports nothing. The report changes by a
page or when `follows` turns, never per wheel notch.

The pane does not know a transcript index, does not hold an `actual` range and
does not request `Older` or `Newer`. The client maps the ordinals onto its interval
and sends one whole-object delta.

The list is drawn from the announced roster as a tree. Folding and expanded headers
are view state only. Hiding a session removes its pane from the split but keeps its
blocks and its runtime pane in `Panes::hidden`. Showing it restores that pane, and a
whole-run `Replace` keeps the old visible object's screen row by ordinal.

See `tui-log.md` and `client-lib.md`.
