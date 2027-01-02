# Injection tool result projection

Date: 2026-12-22
Branch: `fix/injection-tool-result-projection`
Session worktree: `.worktrees/projection-ui`

## Problem

Ordinary `tool_result` rows now replay the provider projection, but a finished
channel is delivered as a late `exec` result inside an `inject` row. The notifier in
`server/src/lib.rs` stringified the raw `Result` envelope, so both the live injection
and replayed injection showed escaped JSON instead of the `<unescape>` projection.

## Root fix

- Apply the existing `/output` projection when a channel end notice is queued.
- When flattening a stored injection for readers, recognize the channel-result
  envelope and apply the same projection, so existing rows render correctly without
  rewriting the canonical transcript.
- Document the late-result contract. No new Rust tests.

## Evidence before the change

Live `projection_ui` injection rows such as index 1433 contain
`{"id":"projection-process-clean","output":"...","time":...}` as one JSON string.
The corresponding ordinary tool result at index 1407 has wire output
`{"id":"projection-process-clean","output":"<unescape>",...}\n...`.

## Verification

- `cargo fmt` and `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/tool_selftest.sh`: `PASS · 36s · 0673c99d`.

## Status

- [x] Implementation
- [x] Verification
- [ ] Live channel-notice check, commit and merge
