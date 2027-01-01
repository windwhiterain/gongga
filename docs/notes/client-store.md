# client/store.rs — the client's copy of server state

The client opens one SQLite copy per endpoint under its own home. It executes the
server's `schema_tables.sql` and `schema_triggers.sql`, so a session row and a
message row have the server's keys and columns.

The copy stores:

* `sessions`, from the greeting and session deltas: a name's server id and
  creation time, plus the published session facts;
* `messages`, keyed by `(session_id, [index])`: each row's stored event (non-tail
  rows are immutable and skipped when already present; the tail row updates).

Rows are queued in memory and committed once per runtime loop step in a single
transaction (`Store::upsert_rows`), so a page or a streaming burst costs one commit
rather than two autocommit transactions per row. Because the server triggers permit
deleting only the current maximum index, session removal deletes indices in
descending order inside one transaction. Session rows in a greeting are likewise
written in one transaction, and a stale same-name row with another server id is
removed first so `session_by_name` never maps to an old id.

`messages` is an event record, not a render-object cache. A streamed item arrives
in chunks, so its last event is not its whole body. Refills therefore read whole
rows from the server's replay rather than reconstructing an object from this
table. The copy is never trimmed to a pane's viewport.

There is no `sync` table. A window's interval, viewport, request in flight and
snapshot join are runtime facts in `Client::windows`; they die with the process,
and a new front-end starts with an empty run. The shared schema drops a `sync`
table left by older builds.

## The shape, and the stamp

`<client home>/protocol` holds the number of the last greeting that wrote the copies
under that home: the server's `Hello::ship`, which is the content protocol
`crates/server/ship.toml` declares. Every greeting compares that number with its own;
a number that differs -- including a home that never stated one -- means the copies
are of a shape nothing here can read as rows of this one, so all of them are deleted
and written again: `state.db` and its WAL files, under every endpoint. `client.toml`
and `roster/` are the window's own records, not another server's state, and outlive
the copies.

There is no migration and no second copy: a copy is refilled from the server anyway,
so what is deleted costs one greeting's worth of rows. The number moves when the
schema moves -- `schema_tables.sql` and `schema_triggers.sql` are compiled into both
programs, and a change there raises the ship protocol (see `server-ship.md`). A copy
that cannot be cleared is one sentence in the status line, beside another build's,
and the attempt is made again at the next greeting.

See `client-lib.md`.
