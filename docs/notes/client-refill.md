# client/window_refill.rs — one interval update per rendered window

`update_windows` runs after each client-loop step for every session the client
renders (`Client::shown`, the same set the connection watches). A session nobody
shows costs no request, and no front-end list or viewport report stands between
showing a session and asking for its first page: the trigger is the client's own
statement of what it renders.

For each window it calls `Client::update` with the pane's last reported height
and the client's `keep_rows`, once a frame has measured that pane. The client
returns either no work or one `get_trajectory --replay true` command for the
missing part of the interval. The front-end is not asked whether a row is missing
and does not anchor a request in a row number. A side the transcript cannot join
-- the row beside the run is one an empty answer named absent -- is refused, and
the next missing side is asked instead: an Earlier page nothing can extend never
holds the window's newer rows back.

An empty run is sized by the pane's height alone: it has no ordinal for a viewport
to report, so the first page waits for a height and for nothing else. Every other
target is measured in the run's ordinals (the viewport the front-end reported), so
those updates read that report.

A request in flight belongs to its window. Row events published meanwhile wait in
`Window::pending` or `Fill::buffered`; non-row news passes through. When the answer
lands, `Client::settle_fill` takes exactly the rows adjacent to the interval and
hands the front-end one `Replace` or `Insert` change. Every page row carries its
transcript index; the client orders and deduplicates the page and supplies the
canonical `before` index. The front-end only inserts.

A `Transcript` range write records `Window::owed` when its rows are not held. The
next update fetches that range before the ordinary viewport target: an empty run
uses `Replace`, and a non-empty run uses `Insert` with the adjacent interval edge
as its anchor. The requested span includes any gap, preserving one contiguous interval.
The owed range clears only after a successful fill actually holds it. Sparse
answers keep only the contiguous edge that can join the current interval; their
other returned rows stay in the client copy and suppress duplicate stream events,
but do not make `held` claim missing indexes.

There is no local-mirror read. The server's replay is the whole row, while the
client database stores the last event seen for a streamed row and cannot recreate
its body. The next update therefore asks only for rows outside `held`, never for a
row the run already contains.

See `client-lib.md` for the interval and snapshot rules.
