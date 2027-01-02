# Session wait status

## Plan

- Add `SessionStatus::Wait`, spelled `wait` in storage and on the wire.
- Publish and persist `wait` around the unified tool-call wait, then restore
  `running`; terminal outcomes remain `idle` or `error`.
- Keep client turn-end detection terminal-only so intermediate `wait` events do
  not announce a completed turn.
- Draw `…` for a waiting session in the TUI list and aggregate group marks in
  attention order: error, stopped, running, wait, idle.
- Raise `PROTOCOL_VERSION` because older clients cannot decode the new status.

## Verification

- `cargo build`: exit 0; 174 cache hits, 41 misses.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- Real server probe: exit 0, `PASS · 59s · e61c2d3b`; SQLite observed
  `wait → running → idle` during one tool-call turn.
- Real TUI probe: exit 0; the rendered frame contains `… [main]`.
- Machine-readable evidence: `.dev/verify/e61c2d3b-session-wait.json`.
