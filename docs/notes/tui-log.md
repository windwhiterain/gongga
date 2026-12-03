# tui/log.rs

## log.rs

The scrollback, and the arithmetic that turns a scroll offset into rows.

**A-4 note (2026-11-10)**: `log.rs` is now draw-only. The journal / `Seal` /
replay / evict chain, `Entry`'s `id` / `slot` / `cold` / `pending`, and the
`Cache` instance are gone; the paragraphs below that describe them are kept as
the history of the design, not as a description of the current file. The
client owns the disk records, and the database is the state (see `client-frame.md`).

Why this is a structure rather than a `Vec<Line>`: a conversation grows without
bound, and everything the renderer does happens once per frame -- which, while a
response streams, is many times a second. Wrapping the whole log on every frame
is what made a long conversation unusable: the cost of one keystroke grew with
the number of messages already on screen, because each frame re-wrapped every
line of the history and allocated a string per *character* of it (the old `wrap`
went through `char::to_string` to measure a char). Five thousand lines meant
millions of allocations per frame.

So nothing on the path a frame takes may walk the log. Three caches make that
true:

* A line caches the byte offset at which each of its wrapped rows starts
  (`Entry::starts`). Drawing a row is then a slice, not a re-wrap, so a frame
  costs what is *visible* and nothing else.
* Appending to a line -- what streaming does, over and over -- resumes that state
  machine from the last row instead of restarting it, so a delta costs what the
  delta is worth, not what the line is worth. Without this, a long streamed
  answer would be re-wrapped from the top on every token: quadratic in the
  answer's own length.
* A Fenwick tree over the per-line row counts answers "which line holds row N" in
  O(log lines) instead of walking. Scrolling to the top of a long log therefore
  costs the same as scrolling one notch at the bottom.

The one operation that has to touch every block is a width change, because every
cached offset was measured for the old width. That happens when the window changes
shape and nowhere else -- and it is per window, because a block belongs to one window
and is laid out at the width of the pane that draws it.

One width for the whole log was the shape this had, and it broke the claim above
without breaking any test: a frame asks two widths, the command area's (the whole
window) and a session pane's (a share of it), so every frame laid the entire log out
twice -- and an answer's layout is a markdown parse, so the cost of one keystroke grew
with how much the session had ever said. Measured on 120x40 with 80 answers and 500
result lines: 46ms per frame, against 75µs with the width owned by the window.
`docs/notes/tui-frame_cost.md` is the check that keeps it.

## Entry

One *block* of the log, plus what it takes to draw a row of it without wrapping
the whole block again. A block is the unit the window allocates in: a streaming
response or tool output is one block, and it keeps growing in place until it is
sealed.

## The mark, the fold, and Entry::sealed

SPEC's `events` is a list of *items*, one block each, and the item that is not the
answer folds: `summary{symbol, reasoning|toolcall|tool_result|harness_injection}` is
that item's summary until it is clicked. `output`, `user message`, `cmd/cmd_result`
and `error` are their own shapes and never fold.

So a sealed block of a folding kind is a `summary`. While it streams it shows the
rows it is writing -- SPEC's "streaming: currently stream, block_size" -- and sealing
is what folds it. That is why `seal` recomputes the row count around the flip: the
fold changes how many rows the block contributes, and a block that folded without
telling the indexes would move everything behind it.

## The summary a fold draws

`Entry::fold` holds those rows, made once in `reflow` at the width the block is drawn
at; a frame reads them and measures nothing. How many rows it holds is SPEC's own
annotation, read literally:

| SPEC | rows |
| --- | --- |
| `reasoning{beginning (line), ending (line)} (vertical)` | the two ends, or one when one line is both |
| `harness_injection{beginning (line)}` | the one line it began with |
| `toolcall{tool_name·[*summary_args]·description}` | as many as the summary wraps into |
| `tool_result{ok, time}` | as many as the summary wraps into |

`(line)` is one row and is cut with `…` when it is wider than the window -- a line is
what SPEC asked for, so a second row would be a different shape. The two shapes with
no `(line)` are blocks, and a block wraps: cutting them was the defect this table
fixes, because a call's summary is its args and its description, and a description
that ended in `…` was a row the reader could not finish. `block_size` is what caps a
fold, and `visible` already does that for every block.

The wrap a folded block breaks on is the character that no longer fits, never a space:
`hanging_indent` counts columns and keeps the row's indent, so what a collapsed entry
shows depends on its text and the window's width and on nothing else. A word boundary
is not a place a fold may end a row -- the same rule the folded header follows with a
cut, and the reason neither of them reads the text the way prose is read.

The text is not the label. While folded, `layout` cuts the label to the one row it
rides on, so a call folds from `Head::summary` itself rather than from that cut
label; otherwise the cut would be wrapping a row that had already lost its end.
Expansion clears the label: SPEC shows all information in the body and no summary.

`expanded` is the operator's answer to the fold, and it is the only state a fold has.
`toggle` flips it for one key -- and `toggle_at` for the block a press found -- shifting
the index by the difference, which is the same arithmetic a seal does. A click finds its block through `block_at`, which reads
the rows the frame drew -- so a press on a summary line is a press on the item.

The mark in front of an item (`LineKind::symbol`) is the front-end's, not the wire's:
the server says what a row *is* (`HeadKind`), and this side says what that looks like.
It is drawn with the block's label on the top visible row and measured by `reflow` as
part of it, so a marked row wraps as far as it is actually drawn.

## A part that ends with an empty chunk

`done` with no text and no label is how a streamed part closes, and sealing is what
folds an item into SPEC's `abstract`. It used to be swallowed by the blank-chunk rule --
which exists for a *shell's* exit sentinel, a different thing -- so a call that
streamed stayed open and never folded.

## A reasoning item's two rows

SPEC's `reasoning{beginning (line), ending (line)}` are lines of the text
(`Entry::ends`), and the rows of the fold are those lines cut to the window -- never
`row(0)` and the last of `starts`. The ending row wears `…` where the text between the
two ends was.

Reading the wrap was the wrong turn, and it showed twice. A line longer than the
window wrapped into columns, so the "ending" was whichever column the width happened
to break on: half a sentence, with the `…` in front of it claiming that text had been
left out somewhere other than where it had. And a summary that is one paragraph -- no
newline in it at all -- drew the same sentence twice, once as its first column and
once as its last.

So the text is read instead, both ends skipping lines with nothing in them: a blank
line, or the empty row a trailing newline leaves, is not one of the two ends of what
the model wrote. One line of prose is one row, because the second row would repeat it;
`ends` answering the same line twice is exactly that case.

A line wider than the window is cut with `…`, which says the row was cut rather than
that the line ended there -- and only a `(line)` is cut: a shape SPEC gives no
`(line)` wraps instead, so a cut never stands where a block was asked for.

## Log::relabel

A label that arrives after its block opened, because the outcome of a call is only
known when it ends: `ok · 1.2s ` in front of the output the block already holds.

The label is not text -- that is the whole point of `Entry::tag` -- so setting it is a
reflow, not a prefix: the title is clipped independently of the body and never eats
into the block's own text. The row count can change, so the sum is corrected around it
(`contributions` before and after) or every block behind it would be off by the
difference.

A key nobody opened is nothing, and a label already in place is left alone: the caller
says this once per stream, but a repeated write would rebuild the wrap for nothing.

## Entry::tag

The label the block opened with, kept *out* of `text`. Two reasons, and both are
about cutting: a cap hides a block's head rows, and a renderer clips a row at the
window's edge -- either one would take the label with the text if the label were
part of the text. So `text` is what the model or the shell said, and the label is
put back at draw time (see `Entry::view_row`).

It used to be glued onto the first chunk (`format!("{tag}{text}")`), which is how
a block whose label had scrolled off the top ended up unnamed on screen.

## Entry::window — one name, one allocation

The window a block belongs to is an `Arc<str>` shared with that window's ledger,
which is keyed by it. A session's name is then held once however many blocks it
writes, instead of once per block: at a hundred thousand blocks the copies were
megabytes of the same thirteen characters.

`Log::attach` does the sharing by taking the ledger's own copy when the name is
already known, so an entry made from a `&str` -- a line arriving -- is the only place
one is ever allocated, and it is dropped again at once.

## Entry::slot, Entry::cold — a body that is not here

A block whose rows are far from every pane keeps its place in the index and loses its
text: `cold` holds the rows it had, `slot` holds where the journal can hand it back.
`rows()` answers from `cold` first and `reflow` refuses a body that is not here, so the
rest of the file either holds a body or has not been asked. `docs/notes/tui-cache.md`
is the whole of it.

## Entry::starts

Byte offset of the first character of each wrapped row. The length of this list
*is* the row count, which is what the row index sums over.

## Entry::col

Display columns used by the last row: where an append resumes. Appending can only
ever extend the last row or open new ones, so this one number plus the last start
is the whole wrap state.

## Entry::sealed

No more text can arrive. `Log::push` seals on creation; `Log::stream` seals on
`done`. Sealing is what allows the blank tail to be trimmed; it does not change
how the window allocates rows, because it does not allocate by block at all.

## Entry::new

Width 0 means "not measured yet" -- the first draw reflows everything at the
width it actually has.

## Entry::source

The markdown document an answer block was written as. Rows are *derived* from it at
the width the block has, which is why a table's columns and a code block's ink are
right: only the block knows both the document and the width.

It is also what `Log::rewrite` and `trim_tail` edit -- an answer's `text` is the
laid-out rows, so trimming the text and reflowing would have nothing to reflow from.

## Entry::styled

The rows of that document: `Vec<Line>`, already styled and already fitted to the
block's width. Non-empty exactly when `source` is, so `rows()` answers from one or the
other and no block is a special case at draw time.

This replaced `Entry::ink`, a parallel list of "what kind of row is this" that the
renderer used to pick a colour from the *text* of the row. That could not be right
twice over: the colour was applied after the wrap, so a run the window split lost its
ink on the second row, and a row whose kind was not in the list -- a heading's words,
a link's -- had no way to say what it was. A row that carries its own runs needs
neither list nor guess.

## Entry::reflow

A line always has at least one row, even when it is empty: that is what makes an
empty line a blank row rather than nothing at all.

Width 0 is "not measured yet" and returns after one row: laying a table out at one
column would produce a grid that is thrown away on the next frame anyway, and the
first draw reflows at the width it actually has.

An answer is not wrapped by `Wrap` at all: `markdown::rows` answers with the rows, at
this width, runs and all -- so a break inside a run is that renderer's business, and
`docs/notes/tui-fold.md` is where it is decided.

The label is the one thing put on a styled block after the fact: it is chrome on every
block, and the first row carries it, clipped to the block's own title budget as every
other block's label is.

A label never reserves columns on a body or continuation row. Its title budget
it wraps where it would have wrapped with the label glued in front. The label is
not in the text; the room it takes is in the wrap.

## Entry::row

No index a row cannot have: `starts` is the row list, so `row(i)` used to be
`starts[i]` on the argument that the caller asked for a row the index had counted. The
window can ask for one it has not -- a block's rows are recomputed for a new width while
the frame in flight was measured at the old one, and `clear` and `forget` drop entries
under a view that is still being read. Both answers are `get`: a start that is not there
is an empty row, and a byte range the text no longer reaches is no slice at all. A blank
row on screen is a cosmetic bug; a panic in a frame is a dead window.

The row runs from its own start to the next row's start, which is one byte past
the newline that forced the break -- so trimming a trailing newline is exactly
the difference between the two offsets. That is also why a trailing newline
yields a final empty row: it starts at the end of the text and has nothing after
it.

## Entry::view_row

The label goes on the block's own first row, or -- when a cap hid that row -- on the
first row the cap left. A window that cuts a paragraph in the middle is not the cap's
doing, and printing the label there put `[peer]` in front of a row that was never the
start of anything. Either way the label has to be *somewhere* the frame shows, or a
capped block stops saying what it is.

The title is horizontal: symbol, label, then the body's first visible row. The
label is clipped to its own title budget rather than being included in body
wrapping, so it cannot consume the body's first characters. A continuation never
inherits the symbol or label as a hanging indent: every body row starts at the
same content column. This is especially important for live tool output, where a
long call summary used to push each newly streamed row far to the right.

## Wrap

## Wrap::feed

Feeds `text` through the machine, recording the start of every row it opens in
`starts`. `base` is where `text` begins inside the line, so the offsets land in
line coordinates either way -- a reflow passes 0, an append passes the current
length.

A control character has no width but still advances the row by one, or a row of
invisible bytes would never break.

## RowIndex

As of 2026-11-08 the type lives in `crates/client/src/window_index.rs`. These
sections stay for its invariants; `client-window-index.md` says why it moved.
See `client-render-wire.md` for the pipe it does not cross.

Prefix sums over the per-line row counts.

A plain `Vec` of running totals would work for appends and break on streams: a
streamed delta changes a line in the *middle* of the log whenever a tool output
and a response interleave, and every total after it would be wrong. A tree pays
O(log lines) for both the update and the lookup instead.

`tree` is a 1-based Fenwick tree.

## RowIndex::push

The new node has to carry its whole range, not just its own count: a Fenwick node
covers `[i - lowbit(i) + 1, i]`, and the lines it covers were added before it
existed. Filling that in from the prefix sums is what keeps "which line holds row
N" honest after an append.

## RowIndex::line_at

The line holding 0-based row `row`: the first line whose running total ends past
it. Returns the line count when `row` is past the end, so the caller bounds it.

The largest power of two that fits is the classic binary lifting start.

## Viewport

What one frame needs: the rows that fit, borrowed from the log, and how far the
log can be scrolled.

`max_scroll` is the rows hidden above the window when it is pinned to the newest
line. The key handler clamps against it, and only the renderer can work it out.

## Ledger::width

The width that window's cached row offsets were measured at; 0 until a frame has
drawn it, because until then nobody knows how wide the pane is.

It began as one `Log::width`, and that one number was wrong twice: a block is drawn
in one pane, so the width a block is laid out at is that pane's, and a log-wide width
meant every frame laid every block out again as it alternated between the command
area's width and a session pane's. See `Log::lay_out`.

## Log::stream

What a streaming response and a streaming tool output call for every chunk. The
key is the block's identity: the first chunk opens a block and every later chunk
appends to that same block, which is why two blocks streaming at once both keep
growing instead of interleaving into one another's rows.

`done` seals the block and forgets the key, so a later chunk under the same key
opens a new block rather than appending to the closed one. A whitespace-only
chunk never opens a block (see below); an empty one with `done` set only clears
the key.

## Log::append

Appends to an entry by position, which `Log::stream` does once it has resolved a
key. A missing line is ignored rather than panicked on: losing a chunk is a
better failure than taking the window down.

An answer appends to its *document* and re-lays-out, because markdown is not
append-safe and a table needs the whole table before it has a width. The cost is one
layout per delta for the block that streams; it is the same cost `Answer::feed` paid
in the front end before the document moved here.

At width 0 -- a window no pane has drawn yet, which is what a hidden session is while
it streams -- the text is taken and nothing is wrapped. The old width-per-log model
made this rare, because any pane's frame measured every block; a width per window makes
it ordinary, and wrapping at the placeholder width would open one row per character.
The rows are the placeholder row until `Log::lay_out` runs, which is exactly what a
block that is not drawn is worth.

## Ledger

As of 2026-11-08 the type lives in `crates/client/src/window_index.rs`, next
to `RowIndex`. These sections stay for its invariants. The `pub` fields are
transitional: `Log` still reads them from the terminal crate. See
`client-window-index.md`.

One `Log` holds blocks by stable identity; a `Ledger` is one window's own ordered
`Vec<BlockId>` plus a row index over it. "Which block holds row N" is answered per
window in O(log blocks), and inserting or removing a block changes only that window's
vector. No global offset or global renumbering exists.

A ledger also owns the *width* its blocks were laid out at, which is the whole reason
it is the unit rather than the log: a block is drawn in one pane, and the pane's width
is the width that block is laid out at. Loading that into the log made the width a
fact about the log, so two panes of two widths re-laid out all of it twice per frame.
A ledger's order is the order the pane draws, which is not always the order blocks
arrived: an Older page splices its stable identities in front of the ones already
there, and a Newer page is inserted at its transcript position, before any newer
live block that arrived while the request was in flight. Only that window's row index
is rebuilt.

The merged view a ledger used to be -- every block in arrival order, drawn when the
events area was undivided -- is gone with it: no frame ever drew it (`render` only
ever reads a session's window and the command line), so it cost a second row sum on
every mutation and bought nothing. A block is now counted once.

## Log::headlines (gone)

One row per block, for a view drawn as "one line per event" -- the `line` render mode
SPEC no longer has. `Log::headline` went with the mode: a session is either a window
with its wrapped rows or a name in the list, so nothing asks for a block flattened to
one row.

## Log::set_hidden (gone)

`show_session`/`hide_session` were a log-side set of hidden windows, which subtracted a
window's blocks from the merged view. With the merged view gone there is nothing left
for it to subtract from: a session that is not shown has no pane, and a pane is the
only thing that reads a window. The command layer announces the shown set
(`Layout::shown`), `Panes::layout` builds a pane per name in it, and a name that leaves
the set stops being drawn -- its blocks stay in `entries`, so showing it again is a
pane and not a re-send.

## Log::forget

The only thing here that takes rows away, and it takes them one window at a time: that
name is being handed to a new session. The blocks go, the window's ledger goes, and any
stream still open in it goes too -- a half-written token must not append to the next
session's block because it happens to carry the same key.

Blocks are removed by stable identity, so open streams and other windows keep
their own targets without renumbering. Nothing else removes a block: a cap trims rows
from a view, and a hidden window keeps every row it had.

## Log::set_box_edge

`set_render --box_edge <columns>`: how many of a box's own columns at each side scroll
the window instead of the box. The operator's idea, and a reaction to the wheel: once an
opened item no longer hands the wheel to the pane at the end of its travel, a pointer
over a box that covers the window has no way to scroll the window at all.

It is a *region*, never a layout. The first version of this narrowed the box and drew
blanks in the columns it had taken -- the operator's reaction was immediate and correct:
"I asked you to make the edge scroll the outer window, not to render nothing there". A
box is drawn at the window's full width, its rules to both ends, and `box_edge` only
says which of those columns `log::hit` answers `None` for. So `box_margin` is used by
`hit` alone, and setting the number lays nothing out: no reflow, no re-index, no
`Ledger` field to keep stale.

Its starting value is `protocol::DEFAULT_BOX_EDGE` (2), because `0` had a trap in it: the
log is drawn one column short of its pane, so at `0` the only column of the window
outside a box is that spare column on the right, and the wheel appeared to reach the
window on one side only. `0` remains a setting for a box drawn with nothing reserved.

## Log::set_block_size

`set_event_ui --block_size <lines>`: how many rows one block may fill. A display
preference, so it lives with the front-end and not with the events -- the same
stream arrives either way, only the number of rows it occupies changes.

The rows past the cap are not in the row index at all. That is what makes the
block *auto-scroll* in the SPEC's sense: it stops pushing the blocks below it up,
and it stops pushing the blocks above it off the screen. It also means those rows
cannot be scrolled back to in this window, which is the deliberate half of the
deal: the transcript is the database's job (`get_messages`), the screen is a live
view.

`0` caps nothing, and it is the only way to say so. The setting it replaces had a
mode list, and the list was two words for "fold" and "do not fold".

Changing it rebuilds the index and re-wraps nothing: a cap counts rows, and a
block's rows are measured by width alone. The old `set_detail` had to clear every
open key because the mode changed which rows a chunk joined; a number of rows does
not, so an open block stays open across the change.

## Log::room — the exemption

Only SPEC's folding kinds are capped: reasoning, tool calls and tool results.
The assistant's answer, commands, command results, ordinary messages and errors
keep every row. In particular a session-related `cmd_result` is not tool output,
so `block_size` must not cut it off.

The folding kinds describe progress, which is worth keeping short while it
streams. Their complete text is still retained for an opened item.

## The byte budget that went with the fold

Keeping only the head of a folded block was a limit (`FOLD_KEEP = 4096`) written
into the code, and this repository forbids limits an operator cannot lift. It
existed because the head-fixed row could only ever show the front of the text.
A capped block keeps its whole text like any other block and simply counts fewer
of its rows, so there is nothing to discard and no budget to set.

## Log::describe — the fields are the body

`describe` replaces a call's provisional body with its structured name and fields, and
what it does *not* keep is what the block streamed before it. A described call is drawn
either folded -- its summary, a block -- or opened -- its fields, indented under their
names -- so the arguments spelled as one string were a second copy of the same bytes
that nothing ever drew.

That measurement is why it is gone: a call holding a 96 KiB command kept 402 KiB
(`text`, the field's value, and the label composed from it) and needs 100 KiB, which is
the arguments once. The label was the third copy, so it is now derived at `reflow` and
cut to the width it will be drawn at, exactly like `sections`: a row of a summary is a
display derivative, not a fact worth holding whole.

What is still kept beside the fields is the name and the `summary` fields, because the
fold is made from them and it is drawn on every frame; making it per frame would trade
the memory back for an allocation on each draw.

## Entry::tag — derived for a described call

`Entry::tag` is the label the block opened with, and for a call it is the head's
summary cut to the width the block is drawn at. `Log::relabel` still writes a label
outright for every other block, because a result's verdict arrives on the wire and no
field of the block implies it. A call's label is never relabelled after `describe`, so
the two writers do not meet.

## Paired call and result streams

A call and its result are two entries, not one body with two sections. The call's
`c:<call_id>` entry updates structured arguments and folds when its head is
complete. The result's `t:<call_id>` entry opens on the first output chunk,
appends visible rows while the tool runs and folds only on the final verdict.
Their shared id pairs them without sharing expansion, wrapping or lifecycle.
An opened call shows all information: its name, description, every field and a
running clock, each value starting at the window's left edge. The folded summary is
not drawn again, and the box's top rule has no summary label. An opened result keeps
its verdict and elapsed time as the first body row, followed by the raw output. Folded
result titles are the verdict alone -- elapsed time immediately after the status symbol
-- because the call's summary is the row above.

## Entry::boxed — one expanded shape

Every opened folding item has a box, not only an item taller than its cap. The cap
limits body rows; the rules above and below always surround that body. The box has
no sides: a column of `│` on each edge cost every row of the body two columns, which
on a narrow pane is a word the reader never gets, and the pair of rules already says
where the box begins and ends. So a body row is as wide as the window and starts at
the window's own left edge, and a box costs two rows and no columns. Row offsets and
scroll bounds are computed at that same width, so the rows the log hands back are
exactly the rows the frame draws, and click hit-testing follows the box.

Two things a box does reserve. Its top rule keeps one column of air and ends in at
least one dash, so it cannot read as a folded row; an expanded call puts no summary
there. On each side, `Log::set_box_edge`'s margin is the window's rather than the
box's and is what a wheel there scrolls. A box is therefore laid out at the window's
width less twice that margin, and `Log::inner_width` is the one place that subtraction
is made -- `reflow` receives a width and never works one out.

## Entry::section_text — the arguments, at the left edge

An opened call shows `name`, `description`, `time` and every field, one row per
`name` and value, `name: value`; each value's own lines follow it as they were written. Nothing is indented: the row is the
window's, and an indent is a column the value itself could have used. The older shape
put a multi-line value under a `name:` line of its own, two columns in and four
columns for every line of the value; on a long `command` that was seven columns of
every row, and it was the reason a wrapped command line looked indented into nothing.

Soft wrapping keeps a row's own leading spaces -- a hung continuation is the field's
indentation, not the box's -- so a value written with its own indentation still reads
as the script it is.

## Log::fold — an item is read from its beginning

`Entry::inner` is the box's *first visible row*, counted from the block's own
beginning. Ordinary history opens at `0`. An active streaming block uses
`usize::MAX` to mean follow-newest: every append clamps that sentinel to the new
last visible row. A wheel press replaces it with the concrete row the operator
chose, so later appends keep that reading position instead of pulling it away.

It used to be rows scrolled *up* from the bottom, with the open state at the end of
the travel, `rows - min(rows, cap)`. Two things followed from that and both were
wrong: an item opened before its window had ever been laid out computed its travel
from a placeholder row and opened pinned with no scroll at all, and a block restored
from a seal had nobody to set the number, so it reopened showing the *tail* of its
text -- the exact opposite of what the fold promises. Measured both ways after the
change (`.dev` throwaway, since deleted): a box left expanded and read back from the
journal now starts at its first row.

An item that is still streaming after it was opened keeps the number it has: a fixed
first row means the head keeps following the text, so new rows arrive at the bottom of
the box instead of pushing what is being read out of sight.

`toggle` (a key) and `toggle_at` (the block a press landed on) are one `fold`: two
ways to name a block, one thing done to it.

## Log::scroll_block — the wheel stays where it landed

An opened item's box scrolls its own rows, and the pointer's wheel is the box's
wherever it lands on them.

It used to hand the event to the pane underneath once the box reached the end of its
travel, so that no cell of a pane was a place the wheel did nothing. That is gone: a
scroll gesture that moves whichever box the pointer happens to be over at one moment
and the whole pane at the next is a gesture whose result the operator cannot predict,
and opening an item is what *makes* the pane long enough to scroll, so the handover
fired exactly when it was least expected. `scroll_at` therefore has no fall-through:
the cell decides, once.

What an operator reaches the pane with is the geometry instead: the rules of the box
and, on both sides, the margin the box leaves the window (`Log::set_box_edge`). Both
are the pane's, so a pane is scrollable under a box without the wheel changing hands
mid-gesture. With a margin of `0` the rules are what is left, which is why a narrow
margin is the useful setting rather than a decorative one.

One exception, added 2026-11-10, and it is not a handover mid-gesture: a box whose
body already fits under its cap has no rows to move, ever. `Log::box_at` does not
offer the wheel such a box at all, so the gesture reaches the pane under it. Before
that, opening a short event block covered rows that could not move and would not let
the pane move either -- which reads as the wheel dying the moment a block is opened.

`block_size` still decides whether there is anything inside to move: `0` caps
nothing, so the box shows every row it has and a notch over it moves nothing at all.
A number caps the body, so the box holds rows it is not showing, and those are what
it scrolls first. A notch into the past lowers `Entry::inner`, because that number is
the first visible row; the answer to "did the box move" is whether it changed, and it
is no longer the question anyone asks.

Which cell the pointer is on comes from the same walk that answers a press
(`Log::block_at`): `Log::hit` gives the block, the row's index inside it, and nothing at
all for a cell outside the box's own columns. `box_at` -- the one thing `scroll_at`
asks -- answers only inside a box's body: its rules and its margin are the pane's, and a
row of any other block has no scroll of its own, so it is the pane's too.

That last half is the shape the first version of this got wrong: `box_at` answered
`Some` for every block, and with the fall-through gone the wheel over a plain row
reached a block that could not move and stopped there. The window was scrollable only
where no block answered -- the box's rules -- which reads exactly like "the wheel works
at the top and the bottom of a block and nowhere else".

An earlier rule compared the cap against a constant, and in the direction its own
comment denied: a cap above that constant, or no cap at all, took the wheel and kept
it even at its end. With SPEC's starting `block_size` of 8 the pane could not be
scrolled while the pointer was over any opened item, and a cap of 6 or less behaved
the other way, so changing the number flipped the whole gesture. That rule is gone,
and no constant replaces it.

## Log::stream — one label, one block

A chunk wearing a label the open block does not carry seals that block and opens a
new one. Two events cannot share a row: glued together they read as a word nobody
typed.

The older rule was the reverse -- a shared block rewrote its one row in place, and
it stayed open across `done` because it belonged to a session rather than to a
part. Both halves are gone: the grouping that made a block belong to a session was
a workaround for having one window for every session, and windows now do that
properly (see `docs/notes/tui-panes.md`).

## Log::split — active streams are not history

`Ledger.streaming` holds the one active block identity outside the sealed
`blocks` vector and its row index. Starting a new stream seals the previous block
and closes its stream key. A finished line or page is history from the moment it
is inserted. This keeps a late Newer page from landing behind the live block and
keeps streaming growth out of history's scroll arithmetic.

A terminal document may name a fresh key but carry no rows. That empty end
marker seals the active block instead of creating an empty second block; the
streamed answer therefore cannot remain stranded in the tail after its turn.

A finished answer moves from the streaming region into history once, when its
terminal document arrives. It is never in both places: the region then holds
only the empty fixed reservation until the next stream.

The streaming region owns a persistent fold flag. Collapsed it reserves one row;
expanded it reserves `block_size` rows (or the whole pane when `block_size = 0`).
The reservation exists whether or not a block is active, and clicking anywhere
in it toggles the region. Content growth and block arrival/completion never
change its height. When history remains above it, a separator row is reserved.
`history_height` is the remainder, and only that height is used for the history
viewport, its scroll bound, trimming and anchoring.

A frame, copy and pointer hit all read the same split. A cell below
`history_height` addresses the tail, except the separator's first row. The
back-to-bottom hint is likewise confined to history, so it cannot paint over an
active answer. The active block can be folded and scrolled like an opened box even
when its kind is an ordinary assistant answer.

## Log::window

A ledger may name a block that is gone: the block list of a view and the block table are
separate, and a frame can read the first after the second changed (`clear`, `forget`, a
window hidden). The walk is therefore
`while let Some(entry) = blocks.get(pos).and_then(|at| entries.get(at))`, which ends
where the ledger does; a stale name draws nothing instead of panicking.

The rows for one frame: everything visible, nothing more.

`scroll` counts rows up from the newest line, already what the key handler meant;
it is clamped here because lines can be added or the window can grow between the
key and the frame.

The walk starts at the entry holding the window's bottom row (`RowIndex::
line_at`, O(log lines)) and goes upwards, so a scrolled window does not touch the
history below it and a frame still costs what one screen holds.

## Log::window — the window is the tail of the log

No block is reserved space and none is cut out: the window is the last `height`
rows of the *shown* rows, full stop. A block grows and its older rows leave the
index -- either above the window, or past its cap and gone from this view -- so the
walk starts at the block holding the first visible row (`RowIndex::line_at`, O(log
blocks)) and a frame still costs what one screen holds.

A capped block contributes `min(rows, cap)` and the window's rows of it are its
last ones: the head is skipped, not trimmed. That skip is per-block, so the window
is not a tail of text but a tail of *blocks* -- which is what makes two sessions
streaming at once readable side by side.

## Log::stream — a blank chunk opens nothing

The shell writes one empty line before every exit sentinel, on both streams. The
drain loop reads it as a content line, so every single command used to hand the
front-end a chunk whose text is just `\n`. A chunk like that must not open a
block, or every command leaves a blank row -- and on stderr that row is drawn in
the error colour, so a busy session fills the screen with red blanks.

A whitespace-only chunk is therefore dropped when it would *open* a block. Inside
a block it is still appended, because a blank line between two paragraphs is real
output.

## Log::document

A block is one key, decided when it is opened: a body that arrives as rows fills the
block its own text opened, and takes it over -- the rows replace that text. Two blocks
under one key is how a window came to draw the raw text beside a document that never
landed, in the block's plain ink instead of the answer's.

## Log::rewrite and a document

`rewrite` replaces what a block holds. For an answer that is the document, compared
against `Entry::source` rather than against the laid-out text -- otherwise every
identical rewrite would re-lay-out a document that did not change.

## Log::stream — a sealed block has no blank tail

`done` trims the blank tail off the block's text before sealing it. Without that,
the sentinel's newline leaves one gap after every command. Trimming the text
rather than the rows keeps it correct at a width nobody measured yet: `reflow`
derives the rows from the trimmed text afterwards.

## Log::lay_out

Lays one window's blocks out at `width` and re-derives that window's row sums. The
only place a width costs a layout, and it returns at once when the width is the one the
window already has -- so a frame, which asks the same widths every time, pays nothing.

A row-index rebuild walks only stable identities, never block text. `clear` and
`forget` rebuild the affected window; `set_block_size` rebuilds each window because
it changes every window's shown row counts. `set_cap` and width changes rebuild one
window (`reindex_window`) and lay nothing out unless the width changed.

## appending_equals_rewrapping_from_the_top

The invariant the streaming path depends on: appending chunk by chunk must land on
exactly the rows a single reflow of the whole line would.

This is the bug that would otherwise come back as text jumping around mid-answer,
and it is invisible in a screenshot because it only shows up on lines that wrap.

## embedded_newlines_force_breaks

A trailing newline is an empty row, not a dropped one: that is how a blank line
between two paragraphs survives the round trip.

## headline (gone)

The newest block of one view, as one row: that is what a `line` session showed. Not
`window`'s rows -- those are wrapped rows of a block, so a sentence's continuation and
a trailing blank row would both be what the session "was on". The block's tag was left
out, because the row that drew it already started with the session's name.

Gone with the `line` mode and with the flattening it needed (`one_line`).

## Log::trim — renderer cache, not transcript storage (2026-12-01)

The client's journal owns the complete transcript. `Panes::trim` owns only the rows the
renderer needs: the default `keep_rows = 800` leaves a cache margin on each side, and
zero keeps only the viewport. `Log::trim_newest` drops whole blocks below the viewport first, then
`Log::trim` drops whole blocks above it. The newest block is never dropped.

Eviction never changes the client's journal, floor or stamp. A row that leaves renderer
memory is asked for again through the journal first, then the server when the journal does
not reach back. This is why scrolling through an arbitrarily long transcript does not make
the TUI retain it.

A block's `from` is stamped once when it is created. Reindex after eviction never
restamps an old block with the window's current row, because that would move the
renderer's oldest boundary forward and ask for rows it already holds. `Log::held`
reads the first block's `from` and the last block's `seq`, so both Older and Newer
requests are anchored at the renderer's actual cache edges rather than the server's
newer sink position.

## A window states the rows it holds, and is bounded at both ends (2026-11-15)

A block now carries its place: `Entry::from` is the row it began at and `Entry::seq` the
newest row drawn into it, both stamped from `Log::mark`, which is `RenderMessage::Row`.
`Log::trim` (oldest end) and `Log::trim_newest` (newest end) share
`Log::drop_blocks`; the newest end drops a block
whole or not at all, so a block the pane is drawing always stays however far past the
margin it reaches. `Log::append_page` inserts a page of what comes after at its seq
position through the same `insert_page` `Log::prepend` uses, so a late page cannot land
after a newer streaming block.

Measured on the live harness with `keep_rows = 20` and eight short turns: the first rule
(a fixed margin below the pane) yanked the view back to the bottom on one PageUp and took
a 120-row block the pane was drawing with it; with the block rule the frames move to
turns 3-5 and back to 6-7 with no repeated and no skipped turn, and one `get_messages`
answers a push past the newest row.

## Entry::live — a running call's clock is beside the label, not in it (2026-11-19)

A call that is still running shows how long it has been running, on the one row it
is read on. The duration lives in `Entry::live`, and `Entry::call_label` composes
what that row says: the call's summary, then the duration. `Log::progress` sets it
and reflows the block.

Rejected: rewriting `tag` with the duration appended. `layout` derives a described
call's label from `call.summary()` at every reflow, so the next resize would drop the
clock -- and a width change mid-call is exactly when nobody is watching for it.
`live` is not text either: it is empty for everything that is not a running call, so
`summary_text` appending it changes nothing for a call that has finished.

`Log::progress` reflows rather than only repainting, and shifts the window sum like
`relabel` does, because a duration is columns: `1.2s` to `10.0s` can wrap a summary
that sat on one row onto two, and every block below must move with it. Called only
with the running calls -- a handful -- and only when the spelled duration changed.

## One integer per block, assigned once (2026-12-03)

The operator's rule, and it is a rule about the whole window, not an implementation
choice:

1. **A block has one integer position.** It is assigned when the block enters the log
   -- `Log::attach` for a block that joins the end, `Log::insert_page` for the blocks
   of a page -- and **no other code writes it**. `remeasure_all` used to re-lay the
   column out from the oldest block on every height change, which moved every row a
   reader was on the moment an older page landed or an answer grew a line.
2. **A frame draws `position - offset`.** Scrolling changes `offset` and nothing else.
   There is no origin, no re-anchoring and no second coordinate.
3. **The DB row index is the only numbering.** A block, the event that draws it and
   the page that rebuilds it all name a row by its index in the session's table
   (`row:<index>`, `c:<call_id>`). The position a published event carries is the
   stream's own counter -- what a client missed -- and is never a row.
4. **`offset` has two writers and no more.** The operator's own scroll gesture, and
   going to / keeping the bottom. A bound changing under the view -- a page landing
   above it, a row landing below it, a block growing, a window re-measured -- writes
   `offset` never: those change the numbers around the row the operator is reading and
   leave that row where it is. `Pane::bound` used to clamp a scrolled window into the
   new interval, which is how a refill pulled a reader back to the bottom.

Two consequences, each of which was a bug:

* The window reports where it draws **once per band, never once per pixel**
  (`same_band`, `tui/src/lib.rs`): the rows it holds are compared exactly, its scroll
  in whole pages. A scroll inside the band it is already in says nothing, because a
  message per wheel notch is a client write per wheel notch.
* **The window never waits for the pipe.** Writing an intent to the client's stdin was
  the one await in the loop; a client reading slowly stopped the keyboard, the clock
  and the drawing with it. A writer task owns the pipe and the loop only queues
  (`tui/src/pipe.rs`).
