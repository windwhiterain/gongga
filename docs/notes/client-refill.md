# client/window_refill.rs

The client owns the journal and reads it through `WindowFacts`; the TUI reports
pane heights and gestures through `UiIntent`. No refill queries a terminal.

`declare` validates cache generations and bounds against the greeting. Invalid
journals are deleted without removing the pane's visibility or height.

`answer_transcripts` visits visible panes only. A fresh view restores the cached
portion of its current tail once. An older disconnected cache is retained on disk,
not walked forward through every intervening page. Missing rows are requested by
range, with one request in flight per session.

`answer_older` uses the oldest row in the renderer's request, independently of the
journal's floor. It reads a cached page ending at that row first, otherwise requests
the page immediately above it. The journal itself is never narrowed. Prepending
preserves bottom-relative scroll, so receiving history does not manufacture another
scroll gesture.

Rows and unfinished snapshot parts carry their request id and wait for the
command result. Live rendering events wait separately while the global stream
cursor advances on receipt. `as_of` joins the snapshot to the live stream, even
when a covered event arrives after the result. Transcript metadata is applied in
stream order rather than replayed from that rendering buffer.

`answer_completion` sends only missing directory listings and notifies the UI
when their version changes.

## Two pages, one fill (2026-11-15)

A renderer cache is bounded at both ends, so it is owed pages in both directions:
`UiIntent::Older` carries `(window, oldest row)` and `UiIntent::Newer` carries
`(window, newest row)`. `answer_newer` mirrors `answer_older`, and
`Client::ask_newer` anchors the page at `newest + 1`, capped at the server's own end
-- nothing is asked for a window that never
received a page (`loaded`), because what an empty window is owed is the *tail*. `Fill`'s
two booleans became one `FillKind` (`Whole`, `Tail`, `Older`, `Newer`): the pages never
rewind and never restamp the end they are not anchored on.

## Held is the rows drawn, never a range inferred (2026-11-23)

`Held` is written only where a row is handed to the copy (`hand_over`), by number. A
fill records the rows it actually returned, not the range it asked for; a watermark
advances `drawn`/`server` but does not fill `held` across a gap. The transcript is not
always dense: a handoff cuts the head and the server re-stamps it on the next request,
so a recovery fill can return seqs 6,7 while 1..=5 do not exist yet. Claiming the
requested range made the window believe it held the head, floor reached 1, and
`answer_older` never went back -- the head (tools, plan) never drew again.

A write below the end is announced as a range-write `Transcript { first, seq }` (see
`docs/notes/protocol-message.md`). `announce_transcript` sets `Sync.owed_range` to the
interval the copy does not hold; `ask_owed_range`, fired by `answer_transcripts` before
the ordinary tail ask, fetches it as one Older page. One interval event and one range
fetch per re-stamp; the head content travels once.

## The restore declares the newest restored row, not the stamp (2026-11-24)

`answer_transcripts`'s disk restore used to `declare_drawn` with the journal *stamp*.
The stamp can outrun the cached events: `sink.transcript` advances it as the live
watermark without journaling agent rows, so a journal commonly holds rows only up to
some seq below its stamp. Declaring the stamp made the copy believe it was current
(`drawn == server`), so the tail after the cached rows was never fetched -- a window
restored old rows and the newest messages vanished. The restore now declares the newest
seq it actually drew (`held.last()`), leaving the rows above it to the ordinary tail ask.
This path runs on a restart or a click since a joining window keeps its stamp
(`client-window-journal.md`, 2026-11-24).
