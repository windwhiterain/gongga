# `crates/server/src/state.rs` and the `state` table

## module doc

A skill needs runtime state of its own -- per session, kept across turns and
restarts -- and a skill directory cannot hold it: the `harness` layer is a git
checkout rebased from the content repository, the `general` layer is the machine's
shared community clone, and a project layer is version controlled. The state belongs
to the harness instance, so it lives in that instance's `gongga.db`.

The instance is the home. `server.lock` already makes one server per home, so two
instances -- two homes, two machines, two test homes -- are two database files and
never see each other's rows. No instance identifier is invented or stored.

## The envelope, not the schema

The table is an envelope and nothing of a skill's schema:

    state(namespace TEXT, session TEXT, key TEXT, value TEXT, rev INTEGER, updated_at INTEGER)
    PRIMARY KEY (namespace, session, key)

`value` is an opaque JSON document, parsed nowhere in the server. A skill's schema
is the shape of that document (and its own `v` field when it needs to migrate one),
because a skill changes by a content push and never rebuilds the server: a table
per skill would be a `schema_tables.sql` column and a migrator for every skill that
ever grew a field. A skill that needs real relations, indexes or many rows keeps its
own sqlite file inside the home instead -- that is the next step, not this one.

`namespace` is the owner's space. A skill's is `skill/<name>`, and the runner exports
the name to the package as `GONGGA_SKILL` (`tools/skill.rs`), so a package says its
own namespace from the environment instead of hard-coding it. `session` is the
session a row belongs to, or `''` for the instance; `key` is `/`-separated segments
(`subagent_config`, `tabs/1`), read with the same `under` a channel path is, so `ls`
and `del` take a path. `rev` starts at 1 and every write bumps it.

## Four commands

`set_state`, `get_state`, `ls_state`, `del_state` (`crates/server/src/commands.rs`).
The scope is a session (the caller's when omitted, which must exist -- a row keyed by
a name no session holds would attach to whatever is created with that name) or the
instance (`instance: true`, which refuses a named session with it). `set_state`'s
`rev` is a compare-and-swap: `Some(rev)` writes only while the stored row is at that
rev, and `0` is a key that must not exist yet; a miss is refused rather than an
overwrite. `get_state` answers the row as one JSON object in `data` and refuses an
absent key with the sentence that says whose rows were read.

The commands are a skill's own bookkeeping and stay out of `writes_harness_state`:
a skill writing its state every turn is not an audit line the reader wants in the
trajectory, and the skill call that asked for it is already there.

## Lifecycle

A session's rows are dropped with the session: `Store::delete_session` deletes
`state WHERE session = ?` in the same transaction as `schedules` and `goals`.
Instance rows (`session = ''`) stay. A restart keeps both.

## Why not a file

`<home>/state/skills/<skill>/<session>/...` would let a skill use plain `open()`,
but it is a second state store beside the one SPEC names ("everything in database
(sqlite) under a home directory"), two writers (the server and a skill process),
lock files and atomic replaces instead of one mutex and one transaction, and nothing
the agent can query with SQL. The `[exec] user` ACLs are a third problem a file
layout adds and sqlite does not.
