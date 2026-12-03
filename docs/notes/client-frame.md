# The client's frame — `crates/client/src/frame.rs`

One frame's bookkeeping, and nothing else.

## Invariant: a frame is not state

The state is the copy: the client's database (`crates/client/src/store.rs`), the
server's own tables, under one handle held by `Client`. A window is a runtime thing —
a pane, a height, a scroll — so what is remembered about a window lives exactly as long
as the drawing does. Four fields, all of them per frame:

| Field | What it is | Written by | Read by |
| --- | --- | --- | --- |
| `drawn` | the windows this frame drew | `begin_frame` clears, `mark_drawn` fills from `Layout` | `drawn()`: which windows left, so a deleted one's drawing goes |
| `room` | each pane's height in rows | `note_room` from `UiIntent::Room` | `room_of`: a page of history is one pane tall |
| `wants` | the windows whose operator scrolled past their oldest row | `want` from `Panes::scroll_by` | `take_wants()`: turned into `UiIntent::Older` |
| `settled` | `(cmd_id, ok)` the server answered since the last frame | `consume(CursorMessage::Settled)` | `take_settled()`: only an accepted command writes its sticky values back |

Nothing here is a row, a name, or an id. A window's session is a lookup in the copy
(`sessions.name`), its position is the `sync` row, and its rows are `messages`.

## What this file used to be

`window_journal.rs` / `WindowJournal`, which held the copy itself: it opened its own
connection to `state.db`, wrote every row the wire carried, trimmed the copy and removed
a session's rows on delete, and kept two maps (`ids`, `created`) of "which server row is
this name". Those are three different things that all belonged somewhere else:

* the copy is the client's, so the client writes it, trims it and removes from it
  (`Client::store_row`, `Client::rewind_copy`, `Client::forget_copy`);
* a name's id and creation time are rows in `sessions`, written from the greeting
  (`Client::stamp_server`) and read by name (`Store::session_by_name`);
* the rest — the four fields above — is a frame.

The maps were the reason this file existed, and a map beside the rows is the second
truth that made a window show a tool call once and then lose it.
