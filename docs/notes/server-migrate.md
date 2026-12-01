# server-migrate

A home carries the Python migrator version, and a build carries the version it
expects. The gap is what this module closes, before the database is opened -- and
before the shipped content is installed, which is the order that keeps a home's data
from depending on a network: see `docs/notes/server-lib.md`.

## two_versions

The Python migrator version in `<home>/version` is not the store schema revision.
Rust schema and historical row repairs use SQLite `PRAGMA user_version`, which travels
with the database. `Store::open` runs the schema batch and `store::migrate` only when
that revision is behind, and writes the new revision only after the pass succeeds. A
same-revision start does no schema repair. A newer database is refused.

The every-start repair of an open tool call or draft is neither migration: it stays in
`commands::answer_open_calls` and `commands::settle_drafts`, immediately before the
server serves.

## nothing_is_copied_first

There is no backup. A migrator rewrites in place, and a step that succeeds while
doing the wrong thing leaves a home at the version it claims with no second copy
of its data -- that is the cost of not carrying a copy nothing verifies and
nothing cleans up. What stands in its place is the requirement that a step is
safe to run twice and is tested against the shapes it will meet, and a script
that touches something it cannot redo is free to copy that thing itself: it
receives `--home`, and it knows what it is about to change.

## a_home_with_no_database_is_stamped

With no database there is nothing to bring forward: the home is being started for
the first time and the store creates the schema. Asking for a migrator there
would fail on every new home, so the version is written and the chain is skipped.

## a_migrator_is_fetched_by_path

The migrators are the one thing the install pass does not place, because a home
two versions behind asks for the step it is missing, not for whatever the current
content happens to ship. `migrate/<from>-to-<to>.py` is looked for in the resolved
commit first, then in the newest commit of the cache that carries the path, then
in that checkout's history. It is written into `<home>/migrate/` so the
next start runs the same bytes, and executed with `--home` and `--db`.

## a_home_behind_waits_for_the_fetch

A start resolves content without waiting for its fetch, so a column heal never
depends on a network -- unless the checkout holds nothing this build can read, which
makes the fetch (`wait_for_fetch` in `docs/notes/server-ship.md`); a protocol step is
the other instance of exactly that. A versioned step is the opposite case: it exists in
the fetched commit and nowhere in the pin, so a home at an older version would refuse
to start on every attempt, and the fetch it started dies with the process that
refused. `run` therefore waits for that one answer before `bring_forward`, and only
when the home is behind (`version < VERSION`). Every other start still reads what
the checkout it has holds.

The failure this prevents, seen live: a v6 home on a v7 build, content five commits
behind, `6-to-7.py` only in the fetched commit -- `Error: this home is at version 6
and needs migrate/6-to-7.py, which is neither in the shipped content (...) nor
anywhere else this server can reach`, once per start, with the fetch killed moments
later.

## a_column_with_no_reader_is_dropped_where_the_schema_heals

`sessions.monitor_attempts` went when the model search it counted went, and it is
not a Python migrator step. A Python version bump would make every home's *start*
depend on a migrator being fetchable, and the start resolves content without fetching
(`ship::resolve`) -- a home that had not yet seen the new content would refuse to start
over a column nothing reads. Dropping it is order-free and idempotent, so it belongs to
the store schema pass. That pass runs only when `PRAGMA user_version` changes, not on
every open.

## an_ordered_rewrite_is_a_versioned_step

The 5-to-6 step moves each session's head into reserved slots: the prompt to
seq 1, the tool schema to seq 2, the rows they displaced following in order.
That is a rewrite of rows already sent, not a column heal, so it remains a Python
migrator rather than part of `store::migrate`. It drops `context_no_update` for the
duration and leaves the server to recreate it with `CREATE TRIGGER IF NOT EXISTS`
when it opens; a migrator runs before that open. Only the head region moves: monitor
marks and compact checkpoints name seqs far past it, so they keep pointing at the same
rows.

## an_interpreter_is_asked_not_looked_for

`python3` on a Windows PATH can be an execution alias that exits 9009 because the
Store app behind it was never installed. A name that resolves is therefore not a
Python: `config::detect_python` tries `python` first on Windows, runs each candidate
with `-V`, and keeps the first answer for this process. The migrator uses that same
answer. The failure this prevents was a migration that never ran and a server that
would not start, with only an exit code to say so.
