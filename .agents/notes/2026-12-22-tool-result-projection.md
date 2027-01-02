# Tool result projection in the UI

Date: 2026-12-22
Branch: `feature/tool-result-projection`
Session worktree: `.worktrees/projection-ui`

## Problem

The expanded UI body of a tool result came from `messages.display`, which keeps the
original tool answer. The agent receives `messages.content`, the provider item built
at write time; for `read` and `exec` that item contains the `<unescape>` projection
with the original text appended below its JSON envelope. Live answers and trajectory
replay therefore showed different text from the agent's context.

## Root fix

- Keep `display` as the original answer and make the stored wire item's `output` the
  canonical text for a replayed tool result.
- Use the same provider projection for a live tool answer's final body.
- Track streamed results in the client and replace their chunks with the final
  projected body through `Sink::replace_stream`, rather than appending a second copy.
- Update the existing tool selftest's replay assertion and the documentation that
  previously promised unchanged front-end rendering. No new Rust tests.

## Evidence before the change

A read-only query of the live `projection_ui` session showed `read` rows whose wire
output contained `"text":"<unescape>"` while `display.output.text` contained the actual
file text. `exec` rows likewise had wire `"output":"<unescape>"` while display kept the
original output string.

## Verification

- `cargo fmt` and `cargo build`: exit 0.
- `bash scripts/tool_selftest.sh`: `PASS · 35s · 0e009ede`; the real `read` replay
  event contained `"text":"<unescape>"` followed by the actual `Cargo.toml` lines.
- `cargo build -p gongga-mock-client`: exit 0.
- `uv run --no-project python scripts/tui_gate.py tool_`: 3 cases, 0 failures.
- `uv run --no-project python scripts/tui_gate.py replace_does_not_move_view`: 1 case,
  0 failures.
- `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `scripts/submodule_clean_check.sh`, `scripts/git_check.sh`, and
  `scripts/skill_contract.sh`: exit 0.

## Status

- [x] Implementation
- [x] Verification
- [ ] Commit and merge
