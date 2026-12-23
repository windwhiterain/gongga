# client/window_refill.rs — one interval update per drawn window

`update_windows` runs after each client-loop step for every window the front-end
drew. A session nobody reads costs no request.

For each window it calls `Client::update` with the pane's last reported height and
the client's `keep_rows`. The client returns either no work or one
`get_trajectory --replay true` command for the missing part of the interval. The
front-end is not asked whether a row is missing and does not anchor a request in
a row number.

A request in flight belongs to its window. Row events published meanwhile wait in
`Window::pending` or `Fill::buffered`; non-row news passes through. When the answer
lands, `Client::settle_fill` takes exactly the rows adjacent to the interval and
hands the front-end one `Replace`, `Older` or `Newer` change. Every page row
carries its transcript index; the front-end merges by index and never duplicates an
index already in history. `Newer.at` is only a secondary ordinal anchor.

A `Transcript` range write records `Window::owed` when its rows are not held. The
next update fetches that range before the ordinary viewport target: an empty run
uses `Replace`, a range below the run uses `Older`, and a range above it uses
`Newer`. The requested span includes any gap, preserving one contiguous interval.
The owed range clears only after a successful fill actually holds it. Sparse
answers keep only the contiguous edge that can join the current interval; their
other returned rows stay in the client copy and suppress duplicate stream events,
but do not make `held` claim missing indexes.

There is no local-mirror read. The server's replay is the whole row, while the
client database stores the last event seen for a streamed row and cannot recreate
its body. The next update therefore asks only for rows outside `held`, never for a
row the run already contains.

See `client-lib.md` for the interval and snapshot rules.
