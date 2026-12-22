# uv-only Python execution

Date: 2026-12-22

## Decision

The source repository and both content repositories must not discover or launch
`python` / `python3` from `PATH`. Python entry points run through `uv`; a skill that
owns a `pyproject.toml` keeps its `uv run --project <skill>` environment. Explicit
operator overrides such as `GONGGA_PYTHON` remain operator choices, not defaults.

Nested Python processes use the same rule: the shared harness contract, the LSP
daemon, daily sign-in, model-pool quota readers, and repository test drivers all
build `uv run ... python` argv instead of using `sys.executable`.

## Changes

- Added `scripts/uv-python.sh` and `scripts/python_process.py` as the shared shell
  and Python entry points for repository drivers.
- Routed shell self-tests, probes, build helpers, Python shebangs, and usage examples
  in the source, `ship`, and `gongga-agents` repositories through `uv`.
- Removed Rust PATH-based Python detection. Provider model scripts, quota readers,
  migrators, setup skills, and relay `python` / `python3` channels start `uv`.
- Moved nested skill, LSP, scheduler, quota, and test subprocesses to uv argv.
- Published `ship` as `8fee279` and `gongga-agents` as `d1310ff`.
- Updated the source submodule pointers and rebased the source changes onto the
  protocol-32 restricted-token implementation at `013ce7cb`.
- Repaired stale self-tests: current `set_session` config shape, required model
  prices, current harness import paths, local content checkout, CLI readiness, and
  exact-home process cleanup.
- Updated provider parser assertions for the reset instants the readers now emit.
- Replaced obsolete user-facing `cargo` commands with `mbx` and fixed the formatting
  drift carried by the latest main.

## Verification

- `mbx build`: exit 0; `mbx[cache]: 4 hits, 1 misses, 1 incremental, 6 bypassed`.
- `mbx fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 14 skills.
- `bash scripts/handoff_selftest.sh`: exit 0, `FAILURES: none`.
- `bash scripts/ship.sh --check`: exit 0, protocol 32 agrees and is published.
- `bash scripts/models_script_selftest.sh`: exit 0, all 9 checks pass.
- `bash scripts/cmd_selftest.sh`: exit 0, all 23 checks pass, including a real relay
  Python channel answering `42`.
- `bash scripts/quota_wait_selftest.sh`: exit 0, `PASS · quota-wait · 50s · 013ce7cb`.
- `bash scripts/relay_read_only_selftest.sh`: exit 0, relay all/read plus 13 token checks.
- `mbx test -p gongga-relay`: exit 0 (crate has no tests).
- `mbx test -p gongga-server providers::tests`: exit 0, 7 passed.
- Ship migrator tests: 8 + 3 + 3 passed.
- Community provider probe: 10/10 passed.
- Community price check: all 82 servings priced.
- Scheduler and LSP command probes: both build uv-based argv.
- Minimal-PATH probe: with only `uv.exe` and Windows system directories on `PATH`,
  `command -v python` and `command -v python3` were empty while the uv wrapper ran.

No Rust tests were added or modified.
