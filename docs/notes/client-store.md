# client/store.rs -- the client's copy of the server's state

## Why this file exists

`Client` had a map of per-session structs and wrote them back to a database at
the end of a step. That is two copies of one fact, and the copies disagreed:

- a window that scrolled and then quit before the step ended left the row
  behind, so the restart read a position the window had already left;
- a row written by anything else -- a greeting, a fill, a front-end's report --
  was overwritten by the map the next time the map was saved.

There is one copy now: the row.

## One schema, two databases

`crates/server/src/schema_tables.sql` and `schema_triggers.sql` are
`include_str!`ed by both the server and the client. A row here is the same row
there, under the same primary key, which is what makes a delta applied twice an
application of it once: `INSERT OR REPLACE` on that key is the whole write path,
and a replay cannot make the file longer.

A database whose schema is not this build's is refused, never migrated. Two
schemas that differ have no "same row" to share.

Foreign keys are off on the copy, and stated: the wire states a session's id and
name long before it states the columns a `sessions` row needs.

## One writer

`Store::upsert_row` is reached from the sink the server's events arrive at.
Nothing this process invents -- a command echo, a notice, a rendered block -- is
a row: those are the window's, and a window is not a state.

## The `sync` table is the ledger

What a reconciliation needs is nine numbers and a flag, and they are a row:

| column | what it is |
| --- | --- |
| `created` | the session's `created_at`; a name handed out again is a different transcript |
| `server` | the last row the server says it has written |
| `drawn`, `drawn_known` | the row the front-end says its journal ends at |
| `actual_lo`, `actual_hi` | the interval of rows the copy holds, one run, no hole |
| `expected_lo`, `expected_hi` | the interval the view wants to hold |
| `blocked` | a refill was refused, so a drawing window cannot spin |

`Client::sync(name)` reads one session's row; every write is read-change-write at
the point that changes it, so a number another path wrote in between is written
back with it rather than laid over by a stale value. `Client` holds the copy's
handle, and `repoint` points it at one endpoint's file: another address is
another state, never a second meaning for the same number.

## What is not a column

The other half of a reconciliation dies with the link, and lives in memory
(`InFlight`): the refill in flight, the events it deferred because they were
numbered on that link's stream, whether a page was ever read for the window, and
the stream position that page is a picture of. A greeting drops it and a restart
reads none of it.

## Restart

There is nothing to restore. A greeting states the server's side; the copy holds
the window's side because that is where the ledger lives. `created` is the check
that keeps the two honest: a session whose `created_at` moved is a different
session under a reused name, and what the old window drew belongs to the old one.

## History

**2026-12-03, the ledger became the row**: `b04b7973` added the table, `8cc637eb`
the row's reader and writer, and the map was deleted once every write could read,
change and write the row it was about.
