# Tool result replay body

Date: 2026-12-22
Branch: `fix/tool-result-replay` (merged as `a165b572`)
Feature worktree: `.worktrees/tool-result-replay` (removed after merge)
Live evolution worktree: `.worktrees/evolve-tool-result`

## Problem

A tool result could show its verdict while its opened body was empty. The live
stream converted `ToolResult.output` with `tools::answer_text`, but
`MessageRow::parse` accepted only a string output. Structured outputs therefore
became an empty `row.text` on replay and refill. This affected `read` results and
`exec` results whose output is the `{output, time, waited, matched, exit, ...}`
envelope.

## Root fix

- Make `tools::answer_text` the canonical conversion for both live and replayed
  tool output: strings stay themselves, structured values keep their JSON
  spelling, and null is empty.
- Use that conversion in `MessageRow::parse` and `stored_tool_result`.
- Document the shared live/replay contract in `docs/notes/server-agent.md`.
- Update `scripts/tool_selftest.sh` to the current session config and roster
  schema, and add real-turn assertions that structured `exec` and `read` results
  replay with their bodies intact.

## Verification

- `cargo check -p gongga-server`: exit 0.
- `cargo build -p gongga-server`: exit 0.
- `cargo build -p gongga-relay`: exit 0.
- `bash scripts/tool_selftest.sh -v`: `PASS · 61s · a165b572`; both structured
  exec and read replay assertions passed.
- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/ship.sh --check`: exit 0, protocol 34 on both sides.
- `uv run --no-project python scripts/tui_gate.py tool_`: 3 cases, 0 failures.

## Deployment

- Evolve stamp `20261222-165502` staged and swapped build `a165b572c3ff`.
- The live server is pid `35176` (watchdog `60340`); the user's TUI pid `22952`
  was not replaced.
- The running server executable is the staged copy under
  `.worktrees/evolve-tool-result/.dev/evolve-20261222-165502/`, so that worktree
  must stay while this server runs.
- Live replay after the swap: `missing_toolresult` index 66 again carries the
  structured exec body, and index 612 carries a 3661-character `read` body with
  `view=text` and `has_text=true`.

## Status

- [x] Root cause fixed at the stored-row replay boundary.
- [x] Real server-to-client replay verified for structured exec and read output.
- [x] Existing real-window tool expansion cases pass.
- [x] Repository build and static gates pass.
