# tui/log.rs — a contiguous run of render objects

`Log` stores blocks by stable identity and one ordered `Ledger` per window. A
window's ledger is the front-end's view of the client's index interval: the same
objects, in the same order, with no row numbers attached.

## Stable screen position

A drawn row is `top - offset`. An interval change preserves that row without
writing `offset`: visible blocks keep their `top`, and hidden blocks move to make
room for the inserted page. The pane's viewport is not a hidden scroll operation.
See `.agents/notes/2026-12-23-offset-invariant.md`.

## One integer position per block

A block's position (`Entry.position`) is written once, when the block enters the
run, and a frame draws `position - offset`. Ordinary appends, seals, labels and
`trim` write no position, so a growing block cannot move the row an operator is
reading.

* The run is the trajectory's rows in ascending transcript order: every block in
  it carries its row number. A block with no row yet is not a row of the
  trajectory and has no slot; a row the run already holds answers `None`, so the
  later block is dropped. `attach` places a sealed block once at that slot, read
  from the row order alone -- no key is looked up. This is the ordering invariant
  `visible_history` uses when it counts client ordinals.
* `insert_page` applies the client's ordered, deduplicated page at the row
  `before` names, whole.
* An insertion writes only the new blocks' positions: above the head it ends where
  the head begins, below the tail it begins where the tail ends.
* `place_run` is the only writer of a position after entry. It re-lays the run from
  the oldest block's own position, and is called on a width change (every row count
  changed) and on a block or page landing between two blocks (no room between them).
  The pane restores the reader's row from its anchor -- the block at the top of its
  viewport and that block's screen row -- after either. No interval change writes
  `offset`.
* `replace` drops the whole window and builds a new run from zero. `Panes::replace`
  carries a scrolled pane's reading row across by transcript index: the block with
  that index keeps its screen row, otherwise the first block after it holds the top
  of the pane (the last block when the run holds none after it). A following pane
  still follows the newest row; `index_of` and `index_position` are the two lookups
  this crossing reads, and the restored offset is clamped into the new run.
* `trim` removes indexed objects outside the client's closed interval. Index-zero
  live objects stay, and every object that stays keeps its position.

A run assembled before the first frame has no pane width yet. Its blocks are
wrapped and given their one positions by that first layout; a page inserted at
the placeholder width is not allowed to keep positions computed from unwrapped
one-row bodies. A fitted document block is the same: at width 0 it holds one
placeholder row, and the first layout styles its rows before anything places the
blocks after it. Link recognition at draw time styles those same rows again and
never adds one, so a block that was measured cannot grow under its successors.

On a later width change every history block is re-wrapped and the run is placed
again from its existing first position; a restated document (`Log::document` with
the row the run already holds) replaces that block's rows and re-places the run
again, so the blocks after it follow its new height. Each drawn frame records the
block at the middle of its history viewport -- the block whose rows cover the
middle row, whatever its kind -- and the screen row of that block's middle row.
The next width change uses that last drawn anchor, so an asynchronous document
refit cannot silently change which message the operator was reading. The pane's
new offset restores that middle row to the same absolute screen row, including any
change in the history viewport's own origin. A following pane keeps following the
newest row instead. If preserving that row needs padding outside the run, the
history viewport draws the padding on the exposed side; the next scroll gesture
returns the pane to its normal bounds.

Open streaming blocks stay outside history. Provider deltas for several tool
calls may interleave, so each stream key owns one writer block and the fixed
reservation only points at the block currently being shown. Switching that pointer
never seals another open block. Every completion seals its own key: a call's
structured completion seals the call, a final tool verdict seals the result, and
an assistant terminal frame seals only the assistant document. A completed key is
terminal to late deltas and duplicate done frames, with one exception: the client
may re-state a completed history document as a done whole-body frame after a width
change. That refit replaces its styled rows and re-places the window's blocks.
At that same
structured completion the client opens the call's result with
a spinner and elapsed clock on the result row; the call row never carries them.
The base reservation's height is always the folded one content row plus its
separator; `streaming_expanded` never enters `split` or `chrome`, so expansion
cannot reflow history or resize command chrome. Expanded content is drawn as an
overlay (`streaming_overlay_height` + `streaming_overlay_frame`) over its pane's
base rectangle. An opened summary lives in that overlay: a new stream stays
underneath it until the overlay closes. Collapsing the overlay clears `viewed`
and reveals the stream again. The shown
`OpenView` keeps its own `inner` row across later deltas; only a newly opened block
starts in follow-newest mode. A wheel scroll stores a concrete row in the ledger,
so streaming no longer pulls the operator back to the bottom on the next token.
`Ctrl+Down` and the reservation's own bottom hint restore follow-newest mode.

History and the base streaming tail are independent widgets with disjoint base
rectangles (`Split::tail_height` and `Split::separator` describe that base frame).
While expanded, the overlay's own rectangle is hit-tested first and its cells
pass explicit content heights to `streaming_*_at` and `scroll_streaming`, so a
wheel or click inside the overlay never touches the history hidden underneath. Session and command panes use the same split. A command pane keeps
its `cmd | result` history rows above the reservation, so opening a command never
hides the pair it belongs to. A wheel over streaming changes only the shown `OpenView`'s
`inner` row, including on its separator, margins and rules, and reaching either
scroll bound never passes that gesture to history. History keeps its pane offset.

## Blocks and drawing

`Entry.text` is the only canonical body for every kind. A structured call
materializes its name, description and fields into that text when its head arrives;
a tool result keeps its output there; markdown keeps its source there. `tag` is
label metadata and is never copied into the body. `starts`, `col`, `styled` and
`fold` are derived caches, rebuilt when content, a call head or width changes. A
plain append resumes the wrap and a frame slices only visible rows. Expansion and
scrolling are ledger views: they never mutate an entry or reflow its body.

A markdown document keeps each fenced code block's unwrapped source beside its
rendered rows. The opening fence draws a right-aligned `[copy]` action; the same
row and column geometry used for item hit-testing finds it in history and in the
streaming reservation. A click copies the whole source and never toggles the
block.

A provider tool call and its result are separate objects, paired by call id. A
stored command row instead uses its transcript index in the render key, and its
command call opens no result placeholder. An opened call reads its structured body
without repeating the folded summary. An opened result renders its verdict label
once above the canonical output. A provider result that has not received a verdict
is discarded if its stream is sealed, so raw tool output can never become a history
row on its own. When the last stream seals and no history
item is open, the empty streaming reservation collapses so it cannot hide the
finished block or the history below it.
The box has rules above and below and no side columns. Its edge margin and rules
belong to the pane's wheel; a body with hidden rows belongs to the box. When the
box cannot move, the same wheel event belongs to the pane, whether the box is in
the history or in the streaming reservation.

## Viewport geometry

`Log::visible` maps the history viewport's signed positions to the first and last
physical object ordinals it shows. `Log::visible_history` is the client-facing
mapping: every object in the run is a trajectory row, so the run's ordinals are
the client's interval ordinals and `last` is one-past the run's last row when the
viewport follows the tail. `Panes::views` reports this filtered range and `follows`.
Replacement anchors keep the physical ordinal for `top_of`, and page insertion
keeps using the physical first-visible ordinal. The log never reports a transcript
row and never asks for a page. The streaming widget has its own viewport and is
not part of this interval.

Every transcript index owns exactly one render object, and object order strictly
follows transcript index order. `Row` stamps live objects; page rows carry their
own index. The old journal, row stamps, `held`, `mark`,
`rewind` and row-range trim paths are gone. The client's interval is the only
statement of which rows a window has.

See `client-lib.md`, `client-render-wire.md` and `tui-panes.md`.
