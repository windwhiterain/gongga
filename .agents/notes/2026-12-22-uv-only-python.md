# uv-only Python execution

Date: 2026-12-22

## Decision

The main repository must not discover or launch `python` / `python3` from `PATH`.
Python entry points run through `uv`; a skill that owns a `pyproject.toml` keeps its
existing `uv run --project <skill>` environment. Explicit operator overrides such as
`GONGGA_PYTHON` remain operator choices, not defaults.

## Changes

- Added `scripts/uv-python.sh`, the shared `uv run --no-project python` entry point for
  repository shell scripts.
- Routed shell self-tests, probes, and build helpers through that entry point.
- Changed repository Python shebangs and usage examples to invoke `uv`.
- Removed Rust PATH-based Python detection. Provider model scripts, quota readers,
  migrators, setup skills, and relay `python` / `python3` channels now start `uv`.
- Updated the evolve skill command example and the repository agent instructions.

## Verification

- `mbx build`: exit 0; `mbx[cache]: 0 hits, 1 misses, 4 not looked up, 5 incremental, 6 bypassed`.
- `mbx fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 15 skills.
- `bash scripts/handoff_selftest.sh`: exit 0, `FAILURES: none`.
- `bash scripts/quota_wait_selftest.sh`: exit 0, `PASS · quota-wait · 51s · 3da0bb59`.
- `mbx test -p gongga-relay`: exit 0 (crate has no tests).
- `mbx test -p gongga-server providers::tests`: exit 0, 7 passed.
- `bash scripts/ship.sh --check`: exit 0, protocol 31 agrees and is published.
- Minimal-PATH probe: with only `uv.exe` and Windows system directories on `PATH`,
  `command -v python` and `command -v python3` were empty while
  `scripts/uv-python.sh -c 'print(123)'` printed `123`.

## Existing failures unrelated to this change

- `scripts/models_script_selftest.sh` fails because it still sends `cwd` directly to
  `set_session`; the current schema requires `config.workspace.cwd`. The provider script
  itself loaded successfully in the server log.
- `scripts/cmd_selftest.sh` fails at the same stale `set_session --cwd` call and then
  cascades through its later checks.

No Rust tests were added or modified.
