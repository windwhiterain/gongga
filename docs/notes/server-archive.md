# server/archive.rs — moving inactive sessions out of the live database

A session that has been inactive for `[session] archive_after_secs` (default three
days; `0` archives nothing) is moved out of `gongga.db` into `archive.db` beside it.
The archive database is never migrated: its shape is one fixed table, independent of
the live schema.

## What counts as inactive

Activity is the latest of three instants on the session row:

- `created_at` — a session that never finished a turn is measured from its birth;
- `ended_at` — when its last turn ended, the same key the list orders by;
- `active_at` — written whenever a client states a `Watch` naming the session
  (`net.rs`), so watching counts as activity and a session just looked at is not
  moved. `updated_at` is *not* part of it: `set_session_tuning` rewrites it.

A session is not even a candidate while anything holds it
(`store::session_held`, one SQL statement):

- a marked path covers it (the operator pinned the path: see below);
- its status is `running` or `wait`;
- a `canceled` flag or `waiting_until` is set (an owed turn);
- it has a goal, a draft, a dream (`dream_of` points at it), a schedule, a
  subscription, a channel, a detached job or a pending task.

One more check lives in memory: a session any open connection watches right now
(`net::Watching`) is in use and is skipped. The watch instant above is what keeps a
session that was hidden a moment ago from archiving at once; the `Watching` set is
what keeps one that is on screen from archiving at all.

## The sweep

`archive::sweep` runs at startup (the task's first tick fires at once) and thereafter
sleeps `min(60s, max(1s, earliest due instant - now))`, so a three-day threshold checks
once a minute and a one-second threshold in a test checks once a second. The pause is a
check cadence, not a budget: nothing is deleted, only moved.

Each due session is moved under its own claim (`SessionHandle::claim`), with the row
re-read after the gate is taken: a turn that started while the sweep queued is a fresh
row with a later `ended_at` and is skipped. The move then mirrors `finish_delete`'s
in-memory cleanup — forget the session's subscriptions, discard its skill environment
(PTC scratch), drop the live handle marked deleted — but it does not touch the
worktree, the blobs or the pictures: they stay where they are, and the archive keeps
what its rows name.

`publish_sessions` then sees the row gone and publishes `Event::SessionGone`, so the
session disappears from every client like a deletion.

## The archive database

`<home>/archive.db`, one fixed table that no migration touches:

```sql
CREATE TABLE archived_rows (
    id INTEGER PRIMARY KEY,
    session TEXT NOT NULL,
    table_name TEXT NOT NULL,
    row TEXT NOT NULL,
    archived_at INTEGER NOT NULL
);
```

`Store::archive_session` copies every row of the session across `ARCHIVED_TABLES`
(each row the JSON object of its columns, column names from `stmt.column_names()`),
commits the copy, and only then deletes the live rows in one transaction. Rows already
archived for the session are replaced inside the copy's transaction, so a retry after
a crash writes one archive. A value that is a SQL blob refuses the move rather than
being transformed: the archive stores columns as JSON values.

The schema-independent shape is the reason it is not migrated: the live schema moves
through the Python chain (`docs/notes/server-migrate.md`), and an archive written by
one build is still readable by the next.

## The pin: `mark_path`

`path_marks` is server state: one row per marked path, shared by every client. A mark
names a path in the session namespace and never a session's own column, so marking
`work` holds `work/api` and every other session under it, and a path no session is
named after yet is a row like any other. `mark_path` writes it and publishes
`Event::MarkPath { path, marked }`; the whole set travels in a greeting, and every
pin a client draws is derived from it (`protocol::marked_by`) -- `ls_session` states
that derived `marked` too.

A session a marked path covers is drawn in the session list's fixed bottom section
(`docs/notes/client-tree.md`, `docs/notes/tui-render.md`) and the sweep skips it
whatever its age; unpinning the path puts the sessions under it back under the clock.
The sweep reads the set once per pass and again under each session's claim, and a set
it cannot read spares every session rather than archiving a pinned one.
