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

Moved again on 2026-12-21: `subagent_config` is now a `SessionConfig` field the skill
declares (`sessions.extensions`), not a state row -- see
`2026-12-21-session-config-skill-fields.md`. The table stays, generic, with no user in
the shipped content.

- `set_subagent_config(session, config, roles)` stores `config` at the target session's
  key `subagent_config` and sends that session a prompt that tells it how to call
  `new_configured_subagent` (the roles table and the `name` parameter came later:
  2026-12-21-subagent-name-and-roles.md; the command itself was removed later still,
  the prompt is now the sub-skill `subagent/config`, and an operator sets the field with
  `set_session --config`).
- `new_configured_subagent(name, role)` reads the caller's `subagent_config` and calls
  `new_subagent(config, name)`; the parent agent passes no config at all.
- So a user who fixed a subagent config injects less prose into the parent session.

## Changes

- `ship/`: `migrate/18-to-19.py`, `skill/ship.toml` protocol 28, `skills/subagent`,
  `skills/self-control` docs, regenerated `schema.json`.
- main: `schema_tables.sql` (`state`), `migrate.rs` VERSION 19, `store.rs` methods and
  session-delete cleanup, `commands.rs` catalog + dispatch, `state.rs` handlers,
  `tools/skill.rs` `GONGGA_SKILL`, `docs/notes/server-state.md`, protocol 28.

## Status (done, e5ae5125)

- [x] content commit `0348ca7`: migration, protocol 28, subagent, self-control docs
- [x] main changes: schema, store, commands, state.rs, GONGGA_SKILL
- [x] gates: fmt, comments-check, test-layout-check, skill_contract, handoff_selftest,
      ship.sh --check all exit 0; `cargo build` exit 101 only at relinking the running
      tui (`target/debug/gongga-tui.exe` locked by the live TUI); the changed crates
      build and `cargo check -p gongga-tui --all-targets` is 0
- [x] real-process run: `.dev/verify/skill-state-selftest.sh` PASS (26s, 21 checks),
      data in `.dev/verify/e5ae5125-skill-state.json`
- the running server is still the old build: the new commands and the subagent skill
  need an `evolve`/restart, and the home's ship checkout fetches the content itself
