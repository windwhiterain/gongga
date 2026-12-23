# server-migrate

A home carries the Python migrator version, and a build carries the version it
expects. The gap is what this module closes, before the database is opened -- and
before the shipped content is installed, which is the order that keeps a home's data
from depending on a network: see `docs/notes/server-lib.md`.

## one_version

`<home>/version` is the only home migration version. The build carries the version
it expects, and the Python migrator chain brings an older home forward before the
database is opened. There is no SQLite `PRAGMA user_version` gate and no Rust
historical repair pass.

`Store::open` creates the current schema only when the database has no tables. An
existing database is already the shape its home version promises, so opening it
performs no schema repair. Version 10's `9-to-10.py` owns the catch-up work that the
removed Rust pass performed, including the `steps` table and its completion markers.

The every-start repair is neither migration: it visits only `steps.completed = 0`.
A completed step has already passed every repair invariant, so startup does not scan
completed transcript rows.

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

## migration_uses_the_validated_content

A normal start does not wait for the background `ship::update` before bringing the
database forward. `ship::validate` has already made the current checkout readable; if
validation failed, startup awaited the recovery update and validated again before it
reached migration. A migrator must therefore exist in that validated checkout, its
history, or the local source checkout. A step that exists only in a remote update is a
refusal, not a reason to block the window on a network.

The failure this prevents is the old one: a v6 home on a v7 build, content five commits
behind, with `6-to-7.py` only in the fetched commit. The server used to wait for that
fetch before every migration; now the content needed to serve the build is validated
first, and the background update never holds the port.

If the validated content's migrator itself fails, startup awaits a content update and
runs the failed step again. The version file has not advanced, and every migrator is
idempotent, so this is a recovery path rather than a second migration. It lets a home
whose protocol already matches pick up a fixed migrator without a manual reset or a
network wait on every ordinary start.

`--dry-run` uses the same recovery on a disposable home snapshot. `evolve` therefore
proves the migrator chain before it cancels the only server that can serve the home.

## session_affinity_is_a_stored_key

Version 12 adds `sessions.session_key`. The 11-to-12 step gives each existing session
its previous wire value, `gongga-<row id>`, so an upgrade does not cool its route. New
sessions receive an opaque key when their row is inserted, and `clone_session` copies
it. The step is idempotent: a missing column is added, and only an empty key is
backfilled.

## a_column_with_no_reader_is_dropped_by_the_home_migrator

`sessions.monitor_attempts` went when the model search it counted went. Version 10's
`9-to-10.py` drops it with the other historical schema repairs. The home version is
written only after that script exits zero, so a failed or interrupted step retries the
same idempotent work.


## an_ordered_rewrite_is_a_versioned_step

The 5-to-6 step moves each session's head into reserved slots: the prompt to
index 1, the tool schema to index 2, the rows they displaced following in order.
That is a rewrite of rows already sent, so it remains a Python migrator. It drops
`context_no_update` for the duration; `9-to-10.py` recreates the transcript triggers
after the earlier steps have finished. Only the head region moves: monitor marks and
compact checkpoints name indexes far past it, so they keep pointing at the same rows.

## an_assistant_message_text_is_input_text

Version 18 rewrites the assistant rows written before this build, whose stored wire
item spelled its text part `output_text`. That is the part a response's output
carries; a bare `{role, content}` input message admits only input parts, and a
strict endpoint refuses the whole request. `17-to-18.py` rewrites the part type to
`input_text` in the `text` and `inject` rows whose wire item is an assistant
message, and leaves every other row untouched.

## an_interpreter_is_asked_not_looked_for

A migrator runs through `uv run --project <home>/ship/skills/harness-python python`, the same shipped
package environment as a skill. `GONGGA_PYTHON` can name an explicit runner instead;
then the migrator uses that program with no added argv. Normal startup therefore
resolves `uv` on `PATH` and does not probe `python3` or `python`.
