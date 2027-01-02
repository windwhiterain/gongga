# Async results use the ordinary message branch

Date: 2026-12-22
Branch: `fix/unify-async-injection`

## Decision

Channel late results and detached completion notices call
`commands::deliver_injected`. That helper runs `send_message` through the installed
command layer, so expansion, first-prompt handling, queueing, context-only writes and
turn ownership all use `commands::deliver`.

## Invariant

Asynchronous producers never write `pending_tasks` directly. The channel notifier is
awaited by `notice_end`, so delivery finishes before the channel notice is acknowledged.
The command layer is installed before detached adoption can emit a restart notice.

## Evidence

- `cargo check -p gongga-server`: exit 0.
- `cargo test -p gongga-server commands::tests`: 1 passed.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/submodule_clean_check.sh`: exit 0.
- `bash scripts/git_check.sh`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `UV_OFFLINE=1 bash scripts/ship.sh --check`: exit 0, protocol 37 on both sides.
- Real waited-channel probe: one ordinary `text` row, zero pending injects, turn started.
- Real cancel/restart probe: one context row (ordinary first-prompt semantics), zero
  pending injects, no turn started.
- Probes live under `.dev/verify/` and use temporary homes only.
- `scripts/channel_notice_selftest.sh -v` was attempted but its pre-existing
  `set_session` call uses obsolete top-level arguments and fails before the changed
  path; the focused probes above exercise the new delivery branches directly.
