# client/lib.rs — the client's command layer and window intervals

`Client` owns the server-state copy (`sessions` and `messages` in the client's
SQLite database), the command catalog, and one runtime [`Window`] per session.
The front-end owns panes, scrolling and drawing; it never owns transcript rows.

## Greeting protocol check in `dial`

Before `decode_server` runs on a greeting, `dial` reads `protocol` from the raw
JSON `{"t":"hello","v":{"protocol":N}}`. A server speaking a `PROTOCOL_VERSION`
different from this client's returns `DialFailure::Temporary` naming both
numbers (`wire protocol mismatch`), before field-shape changes inside
`ServerInfo` can turn the mismatch into a serde error. A `Temporary` failure
leaves the window loop polling (or, during a handoff, refusing to prove success)
rather than exiting with a fatal decode error.

## One interval per window

A window's run is the closed index interval `Window::held = [lo, hi]`. `lo == 0`
is empty. The client is its only writer, and the front-end's contiguous run of
render objects is the same interval in drawing order.

A row enters the run once:

* a replacement makes the run exactly the rows of one `get_trajectory` answer;
* a row joining `hi + 1` extends the end, and the interval moves only when that row
  is complete;
* an answer above `lo` extends the front;
* `Sink::trim` removes indexed objects outside the client's new closed
  interval when `keep_rows` requires a shorter run.

`Client::show_row` records every row in the copy, then draws it only if it is the
interval's next row. A row already inside the interval is a second copy and is
not drawn. This is the deduplication gate for complete rows: live events, command
answers and refills alike. A streaming chunk is not a row -- it extends the block
being written -- and is drawn whatever the interval holds. The server emits one
replay event for every stored row, including empty rows, so a refill answer is
contiguous. The client keeps its original edge and adjacency checks; viewport
ordinals remain transcript row numbers.

An empty answer marks the row the run would have grown through in
`Window::absent`: the last row asked when it is the run's `lo - 1` (an Above fill
or a replacement), the first row asked when it is the run's `hi + 1` (a Below
fill). That row is the whole question, because no page joins without it: an Above
answer joins only when it ends at `lo - 1`, a Below answer only when it starts at
`hi + 1`. So the same empty question is not sent again on every frame: reserved
head indexes can be absent for as long as the session has not started, and
polling cannot write them. A new transcript end and a moved viewport make no row
appear and spend nothing; only the stream naming the row -- a `Transcript` write
at that index, or a range write covering it -- drops the mark. A refused range
never holds another one back: `update` asks the next missing side (Above, then
Below), so an Above range the transcript cannot join never stands between a
window at its newest row and the Below page it needs.

The server's transcript watermark can move backwards when a failed step or a
checkpoint cuts rows. A whole-write `Transcript` announcement lowers the stored
end and forgets that session's window; a range write below the end leaves the
end alone and records an owed range. The next update fetches the missing side of
that range as one page, including any gap, so a head written after later rows
still joins the same contiguous run. A refill answer supplies the end only at its
own stream position, so an older answer cannot raise a watermark that a later
cut lowered.

## Live rows and their numbers

The stream and the transcript do not always carry a row's number together:

* an LLM item reserves its index before its first chunk and joins the interval on
  its final chunk. Its chunks pass no interval gate: the block being written is
  drawn whatever `held` holds, and the row number only keys it;
* the server writes the row at completion and announces it. Only an announcement
  naming that row -- its index equal to the reserved one -- closes a streamed row
  when the final chunk did not arrive first: a row appended after the reservation
  lands past it and says nothing about a part still being written below. A row
  written below the transcript's end is a range write (`Transcript` with `first`
  stated), never a smaller watermark. That closing only ever extends the run: a
  row the interval already holds is not cut back out by it;
* operator lines are published whole with index `0`, followed by the transcript's
  new end. `Window::pending` holds them until that announcement supplies their
  numbers;
* a tool's final verdict carries the index of its stored result row, so it joins
  the interval directly rather than waiting for the next announcement;
* an empty terminal response still reaches the front-end after its row joins the
  interval, so the streaming object can seal without drawing the row twice;
* a structured `ToolCall` ends argument streaming and immediately opens a running
  result placeholder under the call. Output chunks grow that result; its final
  verdict replaces the running label. When that verdict carries a provider projection,
  its non-empty final body replaces the streamed chunks rather than appending a second
  copy; `Sink::replace_stream` is that whole-body contract. That placeholder has no row,
  so a refill page drops it: a page holds finished objects, and a running clock left in
  history would both freeze there and retire the key its verdict arrives on.
  `Window::running` records each live call's head and server start time; after a
  replacement, the client re-states the call and reopens its placeholder, so the
  clock counts from the original start. When the page reaches the transcript end
  and the session is active, a call it leaves without a verdict is still waiting,
  so its head, start time and placeholder are rebuilt too; this covers a client
  that attached after the call began. A final verdict from either source closes
  the entry;
* command answers and open-part replays may carry another unnumbered copy. Those
  copies are not drawings: the stream or the next refill is the one source;
* a refill answer that reaches the end carries each part still being written as
  its whole text so far (`Client::open_part`). That text is set on the block --
  an empty rewrite clears a block the window holds and the stream then opens or
  takes it -- never appended, and the part's row joins `Window::snapshots` so the
  stream's own events up to the answer's position are not applied a second time.

`Window::snapshots` joins a refill to the stream. An answer is read at a stream
position and carries one or more contiguous returned ranges. A later datagram for
a row in one of those ranges was already in the answer; a transcript
announcement beyond them is still news. A snapshot leaves after the stream
passes its position.

## Updating a run

`Client::update` compares the viewport the front-end reported with the held
interval. A restored layout can report that viewport before the greeting creates
its `Window`; `note_view` keeps it from that moment, and the greeting fills the
same entry. It asks for one missing range at a time and sends exactly one interval
change:

* `Replace` starts an empty run;
* `Insert` places a client-ordered page before its canonical transcript index;
* `Trim` keeps only the client's new closed interval.

An empty run is asked for by the pane's height and nothing else: it has no ordinal
for a viewport to report, so the first page of a window that was just shown is not
held back by a report only a drawing can make. Every other target is measured in
the run's ordinals, so those updates do read the reported viewport.

The client orders and deduplicates every page. Front-ends apply the operation;
they never merge by index or count objects from an end.

A window that leaves the shown set is invalidated. The connection's watch follows
the shown set (`Client::shown`, stated by the runtime after every step and after
every greeting), so the server stops forwarding that session's bodies; the stream
door in `handle_delta` refuses any body for a session not shown, covering the moment
before a new watch lands — the cursor still steps, so the comparison stays whole.
Roster and watermark events keep syncing for every session. When the window returns,
`set_shown` empties it — interval, viewport and request — and the next update asks
for the whole run again; the entry stays, so that update does not wait for a report
only a drawing makes. A whole-run `Replace` carries a scrolled pane's reading row
across by transcript index and clamps the result into the new run; a following pane
still follows the newest row. The window opens where its reader was, not at its
newest row by itself.

The target contains the viewport and a margin of two pane heights at each end.
When the viewport reaches the run's first object, the target extends one pane
height further into the past: there is no older ordinal left to report, so waiting
for another viewport change would leave the next wheel clamped at the top.
`client.toml`'s `keep_rows` bounds its length; a viewport larger than that bound is
kept whole. The client never trims the database to the viewport.

Refills read whole rows from the server. The copy's `messages` rows are an event
record and are not a rendering source: a streamed row's last chunk is not its
whole body. There is no `sync` table and no second ledger beside the database.

## The copy, and the shape it is of

`Client::repoint` names the home and the endpoint a window keeps its copy under, and
`Client::adopt_shape` compares the copy's stamp with every greeting's `ship`. The work
is a copy's, so it is one call from the greeting before the list it holds is rebuilt:
see `client-store.md`. A copy that cannot be cleared, or a home that cannot be opened,
is one sentence on the status line beside another build's (`copy_note`), and no other
file is written in its place.

## Commands and non-row news

Every command echo and answer is drawn in the non-session command area. The
command is a structured summary while it runs, then its answer is appended below
it: SPEC's `last cmd | cmd_result` is a pair with each row's own mark, not a log.
Session and non-session commands share `Head::command`, so JSON arguments and
summary selection cannot drift; `send_message.message` is expanded detail only.
Prose that expands to a command still uses the command mark here; its session
message keeps the user mark. A new command clears the previous pair. A session
window holds its transcript only. Native commands that write harness state are
stored as `command` and `command_result` summary rows in the session they act on
and render both live and after refill. Each stored command row's render key contains
its transcript index, so a reused local command id cannot collapse two rows into one
render object. A stored command call opens no call-id-keyed result placeholder; its
result is the next transcript row. Provider tool calls keep their call-id pairing and
running placeholders. Read-only commands and workspace tool writes do not enter that
history. Status is in the session header; an unindexed log line is a note, while an
indexed session log is the transcript row it names.

See `client-refill.md`, `client-render-wire.md` and `client-store.md`.

## The form's session (`start_session`)

`Client::start_session` asks the server for a session with `new_session`, its `config`
carrying only the settings the form named (`model_config.model`,
`model_config.thinking`, `workspace.cwd`). A stated directory is written as the form
spelled it and is checked by `new_session`, not here; a form that named none writes no
`workspace` at all, so the session starts where the server runs.
The session is remembered by its command id until the answer arrives: an accepted one
puts the named skills' `@skill(<name>)` references into the session's first message as
context (`send_message` with `continue: false`), so no turn starts and the operator's
own line is the second message; a refusal is a `note` to the front-end, because a form
draws no command window. The context message is built only for a session this call
created -- a name already taken must not write context into the session that holds it.
A message the client owes the server this way is sent by the runtime once the frame
that queued it is applied, and dropped with the link: it is never given back as a
draft, which is what `unconfirmed` is for.
