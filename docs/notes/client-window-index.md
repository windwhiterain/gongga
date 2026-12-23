# client/window_index.rs — one window's ordered ledger

`Ledger` is the front-end log's per-window order and view state. It holds stable
block identities in drawing order, the active streaming `OpenView`, the opened
`OpenView` shown in the reservation, the row every open stream keeps while another
is shown, the reservation's expanded state and the width the blocks were last
laid out at.

An `OpenView` belongs to the window, not to the block. Opening or scrolling a
block changes no content and lays out no rows. `inner` is the first body row the
reservation shows; `usize::MAX` follows the newest row.

The ledger answers **which** objects a window holds, never **where**. Each block's
integer `top` is assigned once when it enters the history. A frame draws
`top - offset`; inserting a page, sealing a block or changing a width never
rewrites another block's position.

Every transcript index owns exactly one block, and block order strictly follows
transcript index order. There is no row index or transcript number in this
structure. The client's interval and page anchor supply the meaning of the run's
order; the ledger supplies only the front-end's contiguous objects. Screen position
is `top - offset`: page insertion moves the suffix `top`, and the pane compensates
`offset` so the row under the reader does not move.

See `tui-log.md`.
