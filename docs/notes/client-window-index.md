# client/window_index.rs — one window's ordered ledger

`Ledger` is the front-end log's per-window order. It holds stable block identities
in drawing order, the one active streaming block, the opened block shown in the
reservation, the reservation's expanded state and the width the blocks were last
laid out at.

The ledger answers **which** objects a window holds, never **where**. Each block's
integer `top` is assigned once when it enters the history. A frame draws
`top - offset`; inserting a page, sealing a block or changing a width never
rewrites another block's position.

There is no row index or transcript number in this structure. The client's
interval supplies the meaning of the run's order; the ledger supplies only the
front-end's contiguous objects.

See `tui-log.md`.
