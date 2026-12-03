# client/frame.rs — one frame's bookkeeping

A frame is not state. The state is the client's database and the runtime windows
in `Client`; a pane, its height and its scroll live exactly as long as the drawing.

`Frame` holds three per-frame facts:

| Field | Written by | Read by |
| --- | --- | --- |
| `drawn` | `begin_frame` clears, `mark_drawn` fills from `Layout` | `drawn()`: which windows the refill loop may update |
| `room` | `note_room` from `UiIntent::Room` | `room_of`: the pane height an interval margin is sized by |
| `settled` | `consume(CursorMessage::Settled)` | `take_settled()`: only an accepted command writes sticky values back |

The frame owns no rows, names, transcript positions or requests. A window's run is
the client's interval; the front-end reports its viewport geometry, not a second
ledger. A relayout preserves the pane's own coordinates in `tui/panes.rs`.

See `client-lib.md` and `tui-panes.md`.
