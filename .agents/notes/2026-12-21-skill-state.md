# Skill state in the server's database (session `skill-in-db`)

2026-12-21. A skill needs runtime state of its own -- per session, and kept across
turns and restarts. The skill directory cannot hold it: `ship/` is a git checkout
rebased from the content repository, `~/.agents/skills` is the machine's shared
community clone, and a project layer is version controlled. The state belongs to the
harness instance, so it lives in that instance's `gongga.db`.

## Decided (user, 2026-12-21)

- One generic envelope table, **not** a table per skill: skills change by content
  push and never rebuild the server, so the server's schema cannot grow with them.
  A skill's schema is the shape of its JSON document (or its own sqlite file, later).
- Three namespaces in the key: instance (the home -- one server per home, so no id
  is invented), skill (`skill/<name>`), scope (a session, or `''` for the instance).
- `value` is an opaque JSON document; `rev` is a compare-and-swap counter.
- Commands: `get_state`, `set_state`, `del_state`, `ls_state`. The harness exports
  `GONGGA_SKILL` to a skill package's process, so a skill says its own namespace from
  the environment instead of hard-coding it.
- Session-scoped rows are dropped with the session, like `schedules` and `goals`.

## First user: the subagent skill

- `set_subagent_config(session, config)` stores `config` at the target session's key
  `subagent_config`, and on the first set sends that session a prompt that tells it
  how to call `new_configured_subagent`.
- `new_configured_subagent(role)` reads the caller's `subagent_config` and calls
  `new_subagent(config, role)`; the parent agent passes no config at all.
- So a user who fixed a subagent config injects less prose into the parent session.

## Changes

- `ship/`: `migrate/18-to-19.py`, `skill/ship.toml` protocol 28, `skills/subagent`,
  `skills/self-control` docs, regenerated `schema.json`.
- main: `schema_tables.sql` (`state`), `migrate.rs` VERSION 19, `store.rs` methods and
  session-delete cleanup, `commands.rs` catalog + dispatch, `state.rs` handlers,
  `tools/skill.rs` `GONGGA_SKILL`, `docs/notes/server-state.md`, protocol 28.

## Status

- [ ] content commit (migration, protocol, subagent, self-control docs)
- [ ] main changes
- [ ] gates: mbx build, mbx fmt --check, comments-check, test-layout-check,
      skill_contract.sh, handoff_selftest.sh, ship.sh --check
