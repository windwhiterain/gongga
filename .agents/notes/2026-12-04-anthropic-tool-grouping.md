# Anthropic tool-call grouping

## Root cause

`Transcript` correctly reorders one step to `call, call, call, result, result, result`.
`RequestBody` grouped adjacent calls for Chat Completions only. The Anthropic face
converted each call into its own assistant message, so MiniMax saw a later assistant
message before the earlier call's result and refused the request.

## Change

`RequestBody` now owns one adjacent-call buffer for both converted faces. Anthropic
call rows append `tool_use` blocks to one assistant message; the first non-call flushes
that message before the existing newest-message cache hold processes the incoming row.
Stored rows and the Responses face are unchanged.

## Verification

- `cargo check`: exit 0.
- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `cargo test -p gongga-server --lib llm::tests`: exit 0, 5 passed.
- Real server plus fake Anthropic endpoint: exit 0. The endpoint accepted two requests;
  the second had one assistant message with `call_group_1` and `call_group_2`, followed
  immediately by both tool results. SQLite retained `tool_call, tool_result, tool_call,
  tool_result` in step `(1, 0)`.
- `comments-check --config comments-check.toml`: exit 1, 134 existing violations. The
  changed `body.rs` has the same three violations as `HEAD` at the same measured
  lengths; this change adds none.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/ship.sh --check`: exit 1 because this worktree's `ship/` submodule is not
  initialized; no content files were changed.
