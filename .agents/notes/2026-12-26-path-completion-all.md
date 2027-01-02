# Every path offers the complete path before its children

Session: `path completion`

## Requested behavior

The user asked why only session paths were fixed: every path completion kind should
offer a complete path itself before its children.

## Implementation

- `paths` (local filesystem) and `Catalog::fill_paths` (remote listings) emit each
  directory twice: its complete path first, then the same path with a trailing `/`.
  A file stays one complete candidate.
- `session_paths` already does the same for sessions; `@file` / `@multimodal`
  references and `CompletionSource::Paths` share the changed functions.
- `docs/notes/client-catalog.md` and `docs/notes/client-complete.md` state the rule.

## Verification

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- Real server and `gongga-client` pipe with `tree/api` (child `deep`) and
  `tree/api2.txt`: `@file(tree/a` offered `tree/api)` before `tree/api/`;
  `/set_session...{"cwd":"tree/a` offered `"tree/api"` before `"tree/api/"`.
- Remote `fill_paths` was not separately observed through the pipe: that front-end
  does not drain `take_wanted_paths` (`window_refill` does); it uses the same mapping.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0.
- `bash scripts/server_dry_run_selftest.sh`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/migrate_chain_check.sh`: exit 0.
- `bash scripts/python_check.sh`: exit 1 in this worktree — no initialized
  `gongga-agents` submodule; no Python changed.
- `handoff_selftest.sh`, `ship.sh --check`: not applicable (no schema, handoff or
  `ship/` content change).
