# Click-session sticky configuration

Status: implemented and verified on `feature/click-session-sticky`.

## Change

- `SessionInfo` now carries the server-resolved SPEC `SessionConfig`.
- Selecting or showing a session copies `session`, `config`, and every nested
  sticky kind declared by the published `new_session` schema (`model`,
  `model_config`, `workspace`) in one client-state save.
- The recursive reader handles both object-valued and leaf-valued sticky kinds.

## Evidence

Real TUI pointer click on the `peer` row, then `/new_session {"id":"copy2"}`:

- `client.toml` sticky kinds: `config`, `model`, `model_config`, `session`,
  `workspace`.
- SQLite `peer` and `copy2` rows both recorded model `fake/stream-model`, thinking
  `low`, context limit `55`, prefix plan off, live compact enabled at `1234`
  tokens in `cut` mode, dream off, and the same cwd.
- Verification used `.dev/verify-click-sticky-home4` and client homes 7–10; all
  spawned processes were cleaned up.

## Gates

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `cargo test -p gongga-client`: 5 passed, exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/handoff_selftest.sh`: 7 passed, exit 0.
