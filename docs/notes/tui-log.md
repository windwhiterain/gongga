# tui/log.rs — a contiguous run of render objects

`Log` stores blocks by stable identity and one ordered `Ledger` per window. A
window's ledger is the front-end's view of the client's index interval: the same
objects, in the same order, with no row numbers attached.

## One integer position per block

A block's `top` is assigned once, when it enters the history. A frame draws
`top - offset`. Nothing else writes `top`: not a page landing, not a block sealing,
not a width change, and not a relayout.

* `attach` places a new finished block at the end of its window.
* `insert_page` places a finished page above the first block or at the end; every
  old block keeps its position.
* `replace` drops the whole window and builds a new run from zero.
* `drop_ends` removes whole objects from the front or back. Every object that
  stays keeps its position, so the row under the reader does not move.

A run assembled before the first frame has no pane width yet. Its blocks are
wrapped and given their one positions by that first layout; a page inserted at
the placeholder width is not allowed to keep positions computed from unwrapped
one-row bodies.

Open streaming blocks stay outside history. Provider deltas for several tool
calls may interleave, so each stream key owns one writer block and the fixed
reservation only points at the block currently being shown. Switching that pointer
never seals another open block; a call's structured completion seals and attaches
its own block once. At that same completion the client opens the call's result with
a running label, and the result owns the spinner and elapsed clock; the call row
never carries them. A folded running result draws only that label. Opening the
reservation expands the active block as well, so an opened result keeps its label
above the streamed output instead of concatenating the two.
The reservation's height is its own expanded or folded state,
not a cap that reflows history. An opened summary is an overlay over that
reservation: a new stream stays underneath it until the overlay closes. Collapsing
the reservation clears the overlay and reveals the stream again.

## Blocks and drawing

`Entry` caches wrapped row starts and the last row's display width, so an append
resumes the wrap and a frame slices only visible rows. Markdown bodies are derived
from their source and refitted at the window's width. Folding kinds keep their
whole body; the summary is a display derivative made at the measured width.

A call and its result are separate objects, paired by call id. An opened call shows
its structured fields; an opened result keeps the verdict above its output. The
box has rules above and below and no side columns. Its edge margin and rules
belong to the pane's wheel; a body with hidden rows belongs to the box.

## Viewport geometry

`Log::visible` maps the history viewport's signed positions to the first and last
object ordinals it shows. `Panes` reports those ordinals and `follows` to the
client. The log never reports a transcript row and never asks for a page.

The old journal, row stamps, `held`, `mark`, `rewind` and row-range trim paths are
gone. The client's interval is the only statement of which rows a window has.

See `client-lib.md`, `client-render-wire.md` and `tui-panes.md`.
