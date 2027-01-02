# Evolve stages with build only

Date: 2026-12-22
Branch: `feature/evolve-build-only`

## Decision

`evolve` delivers binaries, so staging runs `cargo build` only. The separate
`cargo check --workspace --all-targets` was redundant for that delivery and made a
server-only handover pay for unrelated workspace targets.

## Verification

- `bash -n .agents/skills/evolve/evolve.sh`: exit 0.
- No `cargo check`, `all-targets`, or `== check ==` remains in the skill.
- `bash scripts/skill_contract.sh`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
