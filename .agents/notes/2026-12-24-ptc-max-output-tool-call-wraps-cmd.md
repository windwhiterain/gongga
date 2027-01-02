# tool call wraps cmd: the universal tool arguments live outside the command door

Date: 2026-12-24
Session: `ptc-output`
Branch: `fix/ptc-max-output`
Worktree: `.worktrees/ptc-output`

## Symptom

A session reported that `ptc`'s `max_output` did not take effect. Reproduced on the
live server before the change:

- `ptc(code=print("x"*500), max_output=50)` capped at 50 (a number under the home
  default works).
- `ptc(code=print("y"*12000), max_output=20000)` answered a notice saying
  `output: 12082 characters, over this call's cap of 8000`, with the spill file
  `ptc-output-exec-cmd-<call_id>.out` (tool `exec`, call id `cmd-…`).
- The same happens for a model tool call `gongga_cli(cmd={name:"exec",…},
  max_output=20000)` over a 12000-character answer.

## Cause

`ToolRegistry::run` was the runner for both doors — the model's tool call
(`agent.rs`) and the command door (`tool_cmd::run`, reached by `/cmd`, the operator
line, a skill's `gongga.connect().call(...)`, and `gongga_cli`'s route). f1f8006c
moved the universal tool arguments (`description`, `max_output`) and the cap into
that shared function, so a command call carried none of them and `Given::cap` fell
back to `[tools] max_output_chars` (8000). The inner command answered a cap notice
before the outer tool call could apply its `max_output`; the smaller number won.

Capping is a tool call's, not a command's: SPEC's `Cmd` has no `description` or
`max_output`; the command door is the wrapped layer, not the wrapper.

## Fix

- `ToolRegistry::call` is the tool call wrapper: it takes `laws::Given` off the
  arguments, computes the one cap (call's `max_output`, else the home default),
  sets `output_cap`, runs the named row or command, then caps and re-projects the
  answer. `agent.rs` calls `call`.
- `ToolRegistry::run` is the command door's runner: the row's own arguments and
  work, no universal argument read and no cap. `tool_cmd::run` calls `run`.
- `tool_cmd::catalog` lists only the row's own arguments; `commands.rs::skill_command`
  no longer strips universal names; `argument_error_for` no longer exempts them.
- Docs updated: `server-tools-mod.md`, `server-tool-cmd.md`, `server-commands.md`,
  `server-config.md`, `server-tools-skill.md`, `server-tools-python.md`.

## Verified

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: no violations.
- `test-layout-check --config test-layout.toml`: 0 violations.
- `cargo test -p gongga-server --lib tools::`: 10 passed, 0 failed.
- `bash scripts/max_output_selftest.sh`: `PASS - one cap, every call`.
- `bash scripts/ptc_selftest.py` (via uv-python): `PASS · 36.14s · build 5ed6eb84`.
- Manual disposable-home checks on the rebuilt binary (removed after the run):
  - command door `/cmd exec` with 12000 chars answered all 12000, no notice;
  - `gongga_cli` tool call `max_output=20000` over 12000 chars kept 12000, no notice;
  - `ptc` tool call `max_output=20000` over a 12000-char cell kept 12000, no notice;
  - `ptc` tool call `max_output=50` over 500 chars capped (notice), as before.
- `scripts/server_dry_run_selftest.sh`: `PASS · server-dry-run · 5ed6eb84`.
- `scripts/python_check.sh`: `PASS · python-check · 4 project(s) · 5ed6eb84`.
- `scripts/submodule_clean_check.sh`, `scripts/git_check.sh`,
  `scripts/skill_contract.sh`, `scripts/migrate_chain_check.sh`: exit 0.

## Note on an unrelated stale selftest

`scripts/async_skill_selftest.sh` writes a scratch `ship.toml` with `python =
"python"` and its `dial_ready` imports from `$home/ship/skills/gongga`, which does
not exist in that scratch content (protocol 43 puts it at `python/`), so each
`dial_ready` fails and the loop runs 300 slow rounds. That is stale in the script,
not caused by this change; not touched here (no tests without permission).
