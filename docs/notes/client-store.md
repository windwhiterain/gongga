# client/store.rs — the client's copy of server state

The client opens one SQLite copy per endpoint under its own home. It executes the
server's `schema_tables.sql` and `schema_triggers.sql`, so a session row and a
message row have the server's keys and columns.

The copy stores:

* `sessions`, from the greeting and session deltas: a name's server id and
  creation time, plus the published session facts;
* `messages`, keyed by `(session_id, [index])`: the last event observed for each row.

`messages` is an event record, not a render-object cache. A streamed item arrives
in chunks, so its last event is not its whole body. Refills therefore read whole
rows from the server's replay rather than reconstructing an object from this
table. The copy is never trimmed to a pane's viewport.

There is no `sync` table. A window's interval, viewport, request in flight and
snapshot join are runtime facts in `Client::windows`; they die with the process,
and a new front-end starts with an empty run. The shared schema drops a `sync`
table left by older builds.

See `client-lib.md`.
