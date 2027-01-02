# Session status publication order

## Problem

A subagent notice starts an idle parent and publishes `Status(Running)`, but the
client can remain `idle` while the parent reasons. `publish_sessions` reads a
complete database snapshot before taking the `published` mutex. An older `Idle`
snapshot can therefore be published after a newer `Status(Running)`, and the
client applies the stale `Session` row over the status event. The next tool's
`Wait` and completion `Running` events make the status appear to catch up.

## Plan

- Keep the published session picture on `Agent`, beside the status writer.
- Serialize status database writes, cached picture updates, status events, and
  complete session snapshot publication with the same mutex.
- Route terminal `finish_turn` status publication through that order too.
- Document the invariant in `docs/notes/server-commands.md`.

## Verification

- `cargo build`: exit 0; `gongga-server` compiled with only pre-existing warnings.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 13 packages.
- `bash scripts/skill_contract.sh`: exit 0.
- Real server probe: exit 0 with 241 sessions and four concurrent snapshot
  publishers. Observed `running → wait → running → idle`, 13 parent events, no
  stale `Session(Idle)` after `Running`, and no churn errors.
- Machine-readable evidence: `.dev/verify/session-status-order-fixed.json`.
