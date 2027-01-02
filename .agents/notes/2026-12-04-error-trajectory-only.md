# Error rows stay in the trajectory (2026-12-04)

## Objective

A failed turn's `error` row is readable audit data for the operator and later
trajectory readers. It must not become context for the model's next request.

## Root cause

`wire_item(Kind::Error, ...)` encoded the failure as a wrapped user message, so
new error rows had non-NULL `content`. `SENDABLE_ROW` only excluded NULL content,
which also let error rows written by older builds enter later requests.

## Changes

- `wire_item` returns `None` for `Kind::Error`; new error rows keep their reason
  in `display` and leave `content` NULL.
- `SENDABLE_ROW` excludes `kind = 'error'` as well, so legacy error rows remain
  readable in the trajectory without entering request context.
- The transcript walk and memory-mask tape end continue to share that predicate.
- Agent, store, and schema documentation now states the trajectory-only contract.

## Verification

Evidence: `.dev/verify/84116cae-error-trajectory-only.json`.

- `cargo build`: exit 0; server SHA-256
  `6ef00675adccb18da59894597ee7b4bb3f9010f6a76f8483583a864dc00aef3e`.
- `cargo fmt --check`: exit 0.
- `test-layout-check`: exit 0, 0 violations.
- `skill_contract.sh`: exit 0, 12 skills.
- `comments-check`: exit 1 with 124 violations on both exact base `84116cae`
  and this branch; stable-identity comparison reports 0 added.
- Real server probe: exit 0, 14.001 s. A failed turn wrote an error row with
  `content IS NULL`; a manually inserted legacy error row kept non-NULL content.
  The next successful request body contained neither error's text.
- No Rust tests were added.

## Operational state

- The probe used an isolated home under this worktree and cleaned up its server,
  fake endpoint, and temporary home.
- The reproducible probe is `.dev/verify/error-context-selftest.py`.
