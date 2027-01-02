# Injection provider projection

Date: 2026-12-23
Branch: `fix/injection-immediate-render`
Session worktree: `.worktrees/projection-ui`

## Problem

Injection rows keep their canonical text unchanged and carry UI render metadata.
The wire item still used the raw canonical text, so the model did not receive the
`<unescape>` projection that the UI drew.

A restart exposed a second loss: a late channel result that arrived while the session
was idle took `deliver`'s immediate `begin_turn` / `append_context` /
`write_first_prompt` branches. Those branches dropped `ToolResultRender`, so the row
became ordinary `text/user` and replay drew it as the operator's message.

## Root fix

- `render` is threaded through every immediate delivery branch and stored beside the
  unchanged canonical text.
- `wire_item` uses `render.text` for a rendered tool result, whether the row is `Text`
  or `Inject`.
- Provider-view construction rebuilds rendered rows from display metadata. Only a row
  already known to be harness-authored infers missing render metadata from a channel
  envelope; ordinary user prose is never reclassified by its contents.
- Authorship is explicit metadata (`display.by`) on new rows and survives inbox
  queuing. `Text`, `Inject`, `ThinkingMark`, and harness-generated tool results add the
  `<harness>` wrapper only in the provider projection. Canonical display text and the
  UI's tool-result body stay unwrapped.
- `display.text` stays byte-for-byte unchanged for existing rows.

## Verification

- `cargo fmt` and `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- Real-process diagnostic: operator context stays `input`; an idle late channel result
  stores `by=harness` plus `render`, sends `<harness>…<unescape>…</harness>` to the
  provider, replays as `tool_answer`, and keeps that shape after restart.
- Diagnostic script: `.dev/verify/immediate-render-selftest.sh` (temporary, not committed).

## Status

- [x] Implementation
- [x] Static verification
- [x] Real-process restart/replay verification
- [x] Final gates, commit and merge
