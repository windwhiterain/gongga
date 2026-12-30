# History outline

SPEC's `### History Outline`: each shown session's window draws an outline beside its
events; a node is a turn's final answer, a click jumps to it, and the reader's key
marks are listed in a section of their own.

## Nodes are the event log's, not a table

A turn's end already writes one `turn_end` record (`agent.rs::run_turn`), and the
record already carries the whole answer. The outline adds two keys to that payload:
`turn` (the turn's number, read from `turn_epoch` while the gate is still held) and
`answer_index` (the transcript row of the turn's last assistant text row,
`store::answer_row_of_turn`). A turn that ended without an answer states no
`answer_index` and is no node.

`store::outline_nodes` reads the session's `turn_end` records by the event log's own
kind seek (`events_by_session_kind_id`) and extracts `(turn, index, label)`; the label
is the answer's first non-empty line. No new table, no migration: the log is the
source, and a record written before protocol 11 states no row, so it is no node --
nothing invents a row for it.

## The client asks once per connection, appends on turn end

The client's journal is partial (only ranges it fetched), so the outline cannot be
computed from it. On a watch change the runtime sends one quiet `ls_outline` per shown
session (`Client::outline_requests`); the answer fills `Window::outline` and publishes
`Sink::outline`. A live `turn_end` record appends its node once (dedup by index). A
greeting clears the nodes and the fetched flag: the next watch asks again. `refresh`
republishes the nodes of shown windows, so a front-end attaching again draws them
without another round trip.

Nodes are runtime state, like the interval: the server's log is the source, and the
client copy keeps no second copy of it.

## Key marks are server state

`outline_marks` holds one row per marked transcript row of a session (`session_id`,
`[index]`, both keyed; a session's delete cascades). The index is append-only, so a
mark names the same answer across restarts, checkpoints and reconnects, and the marks
are shared by every client of the server. `set_outline_mark` (server command) states
one mark and publishes `Event::OutlineMark { session, index, marked }`; a client
applies it to the node it holds and one that draws no such window ignores it.
`ls_outline` answers each node's `marked`.

`Operation::MarkNode` (the mark column's click) sends `set_outline_mark` like any
other server command. `State::toggle_outline` folds the width to 0 and remembers what
it took away, so an unfold restores the operator's width; the memory is runtime only.

The mark is server state and is archived with the session; it is not copied by
`clone_session` and not carried by `handoff`.

## A jump is a Replace fill plus a placement

`Operation::JumpToNode` / `jump_to` set `Window::jump`. `Client::update` asks a page
starting at the row (`[index, index + room - 1]`, clamped to the watermark) as a
`FillKind::Replace`; when the fill lands and the interval holds the row, `Sink::jump`
tells the front-end to place it. A fill that lands without the row spends the ask, so
an absent row cannot ask forever. The TUI places the block's first virtual row at the
pane's top (`Log::jump_offset`, `Pane::jump_to`) and stops following; the scroll is the
operator's afterwards, and the go-to-bottom button works as usual.

## The pane

`render::slot_of` gives the outline the right `outline_width` columns of the body (the
events keep the rest; a width that leaves the events nothing is a fold). The column has
no title. `render::outline_areas` splits it into two regions: a scrolling node list in
turn order, and below it a fixed key section (a rule, then the marked nodes newest
first) that appears only when a node is marked. A node appears in both sections when it
is key; both rows name the same index. The mark column (two columns) toggles; the label
jumps.

The node list obeys the scroll rules every view obeys (`OutlineScroll`): it follows the
newest node, its bound is the height the last frame drew, the wheel over the outline
scrolls the outline and never the events, and while it is scrolled away from the newest
node it draws the same go-to-bottom hint as the other views (`draw_bottom`,
`BottomTarget::Outline`). Clicking the hint pins the list to its newest node. The key
section is below the scroll area, so a mark stays in place and stays clickable whatever
the scroll is. Ctrl+O sends `Operation::ToggleOutline`.

## Wire

- `PROTOCOL_VERSION` 11 declares the contract (see `docs/notes/protocol-message.md`).
- Ship protocol 53: the gongga skill publishes `ls_outline`; a protocol-52 build
  dispatches no such command. `crates/server/ship.toml` moves with it.
- `RenderMessage::{Outline, Jump}` carry the nodes and the placement to the front-end;
  `Render` carries `outline_width`. The desktop ignores the outline frames.
