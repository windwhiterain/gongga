# A session path that is also a parent offers both

Session: `path completion`

## Requested behavior

When a session path has child sessions, completion skipped the complete session and
offered only the child prefix. The complete session comes first, and every session
completion path gets the same behavior.

## Implementation

- `session_paths` keeps one slot per next component with separate `exact` and
  `children` flags instead of replacing an exact session when a deeper name arrives.
- A component that is both emits the complete session first, then the same path with
  its trailing `/`.
- Both `@session(...)` references and `CompletionSource::Sessions` (the `--session`
  / `Session` / `SessionPath` / `Channel` JSON values and sticky values) share this
  function, so all of them change together.
- `docs/notes/client-catalog.md` states the ordering.

## Verification

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0, no violations.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0.
- `bash scripts/server_dry_run_selftest.sh`: exit 0 (`PASS · server-dry-run · 95d9e3de`).
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/migrate_chain_check.sh`: exit 0.
- `bash scripts/python_check.sh`: exit 1, `no community pyproject.toml under
  .../gongga-agents` — the fresh worktree has no initialized submodules; no Python
  changed.
- Real server and `gongga-client` pipe observation with sessions `work/api`,
  `work/api/deep`, `work/web`: `@session(work/a` and `@session(work/api` both offered
  `work/api)` before `work/api/`; `/send_message{"session":"work/a` offered
  `"work/api"` before `"work/api/"`. Exit 0.
- `handoff_selftest.sh`, `ship.sh --check`: not applicable (no schema, handoff or
  `ship/` content change).
