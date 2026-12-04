# The client's copy is of one protocol

## What the user decided

The client home carries the ship protocol the server states -- one number for the whole
home. Every greeting compares it with the stamped value; a difference deletes the copies
of server state and writes them again. Only the copies go: `client.toml` and `roster/`
are the window's own records.

The number is `[ship] protocol` in `crates/server/ship.toml`, not the wire's
`PROTOCOL_VERSION`: one says whether two programs can read each other, the other says
what is written down between them.

## What was there before

`Store::open` executed the shared DDL with `IF NOT EXISTS`, so an old file kept its old
tables and nothing compared them; there was no `PRAGMA user_version` and no version file
in the client home. Drift was silent: the live copy on this machine still had `seq` where
this build writes `index`, and had recorded nothing since 2026-12-03 09:38, because
`let _ =` swallowed every failed write.

## What it costs

A copy is a copy: a greeting republishes the session table and a refill republishes the
rows, so deleting one costs one greeting's worth of rows. Nothing is migrated and no
second copy is kept.

## The discipline this leans on

`schema_tables.sql` and `schema_triggers.sql` are compiled into both programs, so a
change to either raises the ship protocol, on both sides -- this repository's
`crates/server/ship.toml` and the content's own `ship/ship.toml`.

## Evidence

`scripts/client_copy_selftest.sh`: PASS, 29 s, `89f0e43b`. A real server and a real
`gongga-client`, over four staged homes: none, the same number, one behind, and copies
with no stamp.