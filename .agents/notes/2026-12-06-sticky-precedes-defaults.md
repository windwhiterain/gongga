# Sticky values precede defaults; Workspace is sticky

## Decision

- A sticky entry fills an omitted slot before the type's default, including a
  defaulted member of a sticky object.
- `Workspace` is a sticky type, alongside `Session`, `Model`, `ModelConfig` and
  `SessionConfig`.
- `thinking` and `cache_tier` are not independent sticky types. They travel only
  as members of a sticky `ModelConfig` or `SessionConfig`, together with the model
  they belong to.
- An explicit line value still wins. A struct update is absorbed but never filled.

## Implementation

- `window_state::Sticky` no longer skips defaulted fields while filling or pruning.
- `commands::sticky_kinds` accepts every published field kind, including a
  defaulted `workspace`.
- `session_config::schema` publishes `workspace` as kind `workspace` and marks the
  `workspace` and `model_config` defaults stated by SPEC.
- Filled structured leaves keep the existing model-specific `accepts` protection:
  a refused sticky leaf is removed only when the line did not state it.

## Verification

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 1, with the same 132
  violations across 32 files on the unchanged main baseline; no new violation.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `scripts/handoff_selftest.sh`: exit 2 only because this worktree has no `ship`
  submodule. Running the main checkout's `test_handoff.py` against this worktree's
  `schema_tables.sql`: exit 0, `FAILURES: none`.
- `GONGGA_SHIP_URL=C:/resource/gongga/ship bash
  scripts/sticky_default_selftest.sh`: exit 0, `PASS`. It observed real client
  submissions and sqlite rows for sticky `live_compact`, independent `workspace`,
  and an explicit `workspace.cwd` winning over sticky.
