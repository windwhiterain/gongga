# SessionConfig fields declared by a skill

2026-12-21. Decision (user): `subagent_config` is not the skill's private state but a
field of the session's own `SessionConfig`; and that field must exist **because a skill
declares it**, not because the server names it. Deep validation, `$ref` supported.

So the server never spells `subagent_config`. It reads each package skill's
`schema.json` (the document `ship/python/schemas.py` already generates and the server
already reads for command rows), collects the fields skills declare as part of
`SessionConfig`, validates values against the declaring skill's schema, stores them in
one JSON column, and publishes them inside the session's `config`.

## The schema document

A skill's `schema.json` gains two top-level members:

```json
{
  "functions": { "...": {} },
  "session_config": {
    "properties": { "subagent_config": { "$ref": "#/$defs/SubagentConfig" } },
    "additionalProperties": false
  },
  "$defs": {
    "SubagentConfig": {
      "type": "object",
      "properties": {
        "config": { "$ref": "#/$defs/SessionConfig" },
        "roles": { "type": "object", "additionalProperties": { "$ref": "#/$defs/SessionConfig" } }
      },
      "additionalProperties": false
    },
    "SessionConfig": {
      "type": "object",
      "properties": {
        "model_config": { "$ref": "#/$defs/ModelConfig" },
        "workspace": { "$ref": "#/$defs/Workspace" },
        "dream": { "type": "boolean" },
        "subagent_config": { "$ref": "#/$defs/SubagentConfig" }
      },
      "additionalProperties": false
    }
  }
}
```

- `session_config` is the declaration: the fields this skill adds to `SessionConfig`.
  Absent for a skill that declares none.
- `$defs` is the document's own definitions; `$ref` is always `#/$defs/<Name>`.
- The `SessionConfig` def a skill emits carries the three built-ins **plus that skill's
  own declared fields** — which is what makes `SubagentConfig.config` recursive and
  finite: validation walks a value, not a type.
- What the validator reads: `type` (one string or a list), `properties`, `required`,
  `additionalProperties` (bool or schema), `items`, `enum`, `anyOf`, `$ref`, `$defs`.
  Nothing else, and an unsupported keyword is a refusal naming it rather than a silent
  pass.

## Server

1. **Registry** (`crates/server/src/extensions.rs`, new): every package skill under
   `crate::tools::skill::roots(None).all()` (harness + machine layers; a project layer is
   per checkout and is not where a session setting comes from) whose `schema.json` states
   `session_config`. Field name → (skill name, schema, the document's `$defs`). The first
   skill to declare a name owns it; a second is ignored with a warning, and a name that
   is one of the built-ins is ignored with a warning.
2. **Validation**: `session_config::flatten` splits built-in keys (`model_config`,
   `workspace`, `dream`, typed as today) from declared ones (deep-validated against the
   declaring skill's schema). A key that is neither is refused with the sentence that
   names all of them. `null` for a declared field clears it.
3. **Storage**: one column `sessions.extensions TEXT` (JSON object, field → value; NULL
   when none), so a skill adding a field needs no migration. Sticky per field: a
   `set_session` naming it replaces that key, one that does not keep it, `null` drops it.
   `new_session` starts from the config it was given.
4. **Publish**: `session_config(row, &tuning)` spreads `extensions` into `config`.
5. **Catalog**: `session_config::schema(remotes)` appends the declared properties (the
   skill's own schema, `$defs` hoisted); `config_arg`'s description names the declared
   fields beside the built-ins, built when the catalog is built.
6. **DB / migration**: `schema_tables.sql` column, `store.rs` (`SessionRow`,
   `SESSION_SELECT`, insert, setter), `migrate.rs` `VERSION` 19 → 20, and the content
   step `ship/migrate/19-to-20.py`: `ALTER TABLE sessions ADD COLUMN extensions TEXT`,
   then move every `state` row `namespace='skill/subagent'`, `key='subagent_config'`
   into its session's `extensions` as
   `{"subagent_config": {"config": <the old document minus roles>, "roles": <its roles>}}`
   and delete those state rows.
7. **Protocol** 28 → 29: a protocol-28 build refuses `subagent_config` in a
   `SessionConfig` (`deny_unknown_fields`), so it must keep the last content that speaks
   28. Both `crates/server/ship.toml` and `ship/ship.toml` say 29.

## Content

- `ship/python/gongga_skill.py`: turn a Python annotation into a JSON schema for a
  TypedDict (properties, `required` from `__required_keys__`, `additionalProperties:
  false`, `$ref` to `#/$defs/<Class>`, defs emitted once, recursion by `$ref`), plus
  `dict[K, V]`, `list[T]`, `Optional[X]`, `Literal[...]`, `Enum`.
- `ship/python/schemas.py`: read a package's `SESSION_CONFIG = {"<field>": <TypedDict>}`
  and emit `session_config` + `$defs`; the `SessionConfig` def = the three built-ins plus
  that package's declared fields.
- `ship/skills/subagent`: `SubagentConfig` TypedDict, `SESSION_CONFIG`, and the skill's
  functions rewritten to `set_session` / `self_config()` instead of the state table
  (`_namespace`, `_state`, `CONFIG_KEY` go).
- `ship/migrate/19-to-20.py`, `ship/ship.toml` protocol 29, `SKILL.md`.
- SPEC.md: describe that a skill declares fields for `SessionConfig`, and
  `SubagentConfig`'s shape.
- `scripts/subagent_selftest.sh`: section N reads the session row's config instead of
  the state table; plus a check that a field no skill declares is refused.

## Split

- server: everything under `crates/server` + `crates/server/ship.toml`.
- content + SPEC: `ship/` and `SPEC.md`.

## Status (done)

- server: `a8e53ff1` (merged to main as `f72291aa`), worktree and branch deleted.
  `extensions.rs` (registry, `Patch`, `patched`, `spread`), `json_schema.rs` (deep
  validation of the closed keyword subset, `$ref` in `#/$defs`), `session_config.rs`
  (`flatten` returns the declared patch, `schema` appends the declared fields and
  hoists `$defs`), `commands.rs` (`config_arg` names them, `set_session` patches
  `extensions`, `session_config` spreads it), `store.rs`, `schema_tables.sql`,
  `migrate.rs` `VERSION` 20, `crates/server/ship.toml` protocol 29.
- content: `7461950` on the content main (published at protocol 29).
  `gongga_skill.py` (`value_schema`, `object_schema`, `session_config_schema`:
  TypedDict -> `$defs`/`$ref`, recursion by ref), `schemas.py` emits `session_config`
  and `$defs`, `gongga_types.py` passes published skill keys through
  `config_of_session`, `skills/subagent` declares `SubagentConfig` and
  `SESSION_CONFIG` and calls `set_session`/`self_config` instead of the state table,
  `migrate/19-to-20.py`, `ship/ship.toml` protocol 29.
- SPEC: `b6f73898` -- `SessionConfig` carries skill-declared fields; `SubagentConfig`
  stated.
- tests: `bash scripts/subagent_selftest.sh` -> `PASS · subagent-skill · f72291aa`
  (49.5 s): the declared field lands in `sessions.extensions`, a key the declared
  `SubagentConfig` does not have is refused, a field no installed skill declares is
  refused, the notice names the role, a role's model wins, unknown role refused.
  `19-to-20.py` run twice on a synthetic version-19 database (one session row moved,
  the instance-scoped row left, second run a no-op), exit 0 both times.
- gates: `cargo build` 0, `cargo fmt --check` 0, `comments-check` 0, `test-layout-check` 0,
  `scripts/skill_contract.sh` 0, `scripts/ship.sh --check` 0.
- client `$ref` (`6ddf1cda`): `argschema::deref` follows `#/$defs/<name>` (a chain, a
  name already followed ends it), `argschema::of` puts an argument's `$defs` on the
  document's own root (a `$ref` points into the document that holds it), and the client
  completion (`schema_at`, `keys`, `lineage`, `refused_struct`, the value branch)
  dereferences. `scripts/sticky_complete_selftest.sh` gained two scenes: `config` offers
  `subagent_config` beside the built-ins, and inside `{"subagent_config":{` it offers
  `config` and `roles`. `cargo build` 101 only at relinking the locked `gongga-tui.exe`;
  `cargo build -p gongga-protocol -p gongga-client` 0, `cargo check -p gongga-tui
  --all-targets` 0, the selftest `PASS · 13s · build 04a6dbcb`.
- live home: `evolve.sh stage / launch / swap` (stamp 20261221-143437), server.lock
  56332 on 9700, home content `0c0b46b` on `7461950`. Probed: `set_session --config
  {"nope":1}` now refuses naming `model_config`, `workspace`, `dream`, `subagent_config`.
  An interactive channel (`hold`) was opened for `launch` and deleted after; `evolve.sh
  status` shows no successors.
- later the same day (user): `set_subagent_config` is gone and its injected notice with
  it. The config is the field, an operator sets it with `set_session --config`, and the
  prompt is the sub-skill **`subagent/config`** (`ship/skills/subagent-config/SKILL.md`,
  frontmatter `name: subagent/config`; discovery is one directory deep, so the dir name
  is not the name). `new_configured_subagent` stays; a session that states no
  `subagent_config` is refused naming `set_session --config`. Content `33aae93`, main
  `d82de03e` (selftest). `bash scripts/subagent_selftest.sh` -> `PASS · subagent-skill ·
  fc0d78a9`: N now sets the field with `set_session`, the deep-validation and
  unknown-field refusals still hold, `ls_skill subagent` lists `subagent/config`, and
  the package publishes three functions (no `set_subagent_config`). No protocol bump: a
  protocol-29 build reads this content (a removed function and a prose skill need
  nothing of the build).
