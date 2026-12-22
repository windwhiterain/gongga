# Preserve injection rendering

Date: 2026-12-22
Branch: `fix/injection-render-preservation`
Session worktree: `.worktrees/projection-ui`

## Problem

A late channel result is stored as a user-role `inject` row so the model receives the
message verbatim. The row currently keeps only text, so live and replay draw it as a
user/injection block even when the original message was a tool result. Projecting the
text alone does not preserve the original rendering path.

## Plan

- Keep the canonical injection message text unchanged.
- Store optional UI render metadata beside an injection row: the original tool name,
  stream, result text and verdict head.
- Carry that metadata through the pending-task path and publish it as `ToolAnswer` both
  live and on replay, while the provider still receives the user-role text.
- Infer the same metadata for older raw channel envelopes when reading them, without
  rewriting stored rows.
- Verify old and new injections with real trajectory events, then run build and gates.
  No new Rust tests.

## Status

- [ ] Implementation
- [ ] Verification
