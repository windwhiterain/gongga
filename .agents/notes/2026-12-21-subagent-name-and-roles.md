# subagent: the name segment is `name`, and a session's config carries a `roles` table

2026-12-21. `new_subagent(config, role)`'s `role` was only the second half of the
child's session name (`<parent>/<role>`, `/2` when taken). The word was wanted for what
it says. Decision (user): the segment is `name`; a session's subagent config gains an
optional `roles` table; `set_subagent_config` may state a config per role, overriding
the kept one; the prompt injected into the session names the roles the table holds.

Changed again the same day: `set_subagent_config` and its injected notice are gone —
the config is the session's `SessionConfig.subagent_config` field (set with
`set_session --config`), and the prompt is the sub-skill `subagent/config`. See
`2026-12-21-session-config-skill-fields.md`; what follows is what stood before that.

## What moved

- `new_subagent(config, name="worker")` — `name` is one path segment, the child is
  `<parent>/<name>`, and the name answered is the one that was taken, not the one asked.
- `set_subagent_config(session, config, roles=None)` — the value kept at the state key
  `subagent_config` is `SessionConfig`'s keys flat plus `roles`, one role name to a
  `SessionConfig`. A role's entry overrides the kept config at the **top-level** keys it
  states; `model_config` stated by a role is that role's whole `model_config` (its
  unstated sub-fields re-default, as SPEC says they do on a model change). A role name
  is one non-empty word without surrounding space; a role's entry may not state `roles`.
- `new_configured_subagent(name="worker", role=None)` — `role` picks one entry of the
  table and merges it over the kept config. A role the table does not hold is refused
  with the roles it does hold: a misspelled role quietly falling back to the default
  config would hand the child a model nobody chose.
- The notice the session is sent names every role in the table. It is sent when the
  session was never told, and again when the names in the table changed — the notice is
  the only place the parent hears of them. A set that changes neither (a new default
  config only) replaces silently, as before.
- `roles` is this skill's word and never the server's: `new_session` refuses a config
  carrying a field it does not know, so `_saved_config` strips the table and it never
  travels inside a config.

## Fixed on the way

`ship/python/gongga_types.py` still spelled `SessionConfig`'s third field `keep_alive`
after the build renamed it `dream` (`d3c168ae`, content protocol 24), so `self_config()`
answered a config `new_session` refused with
`unknown field keep_alive, expected one of model_config, workspace, dream`. Renamed in
the content; the key is read from the published row's `dream`.

## Checks

- Content commit `cb5a7ff` (`skills/subagent`, `python/gongga_types.py`, regenerated
  `skills/subagent/schema.json`), pushed to the content main.
- `scripts/subagent_selftest.sh`: the rename, a new section N on the roles table (notice
  names the role, role's model wins, the kept config keeps the key the role did not
  state, an unknown role is refused and nothing is created), and the parts that were
  stale against this build: `set_session` takes `--config`, roster models need a `price`,
  the head is five rows (`instructions`, `tools`, `agents_md`, `index`, `info`) rather
  than one `system` row, the copy of the skill replaces the home's instead of nesting
  inside it, and the published-function list is the package's declaration order.
- `bash scripts/subagent_selftest.sh` → `PASS · subagent-skill · 709071aa` (32 s).
- Evidence: `.dev/verify/709071aa-subagent-name-roles.json`.
