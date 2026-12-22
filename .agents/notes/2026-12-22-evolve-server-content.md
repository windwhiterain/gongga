# Evolve leaves content refresh to the server

Date: 2026-12-22
Branch: `feature/evolve-server-content`

## Decision

`evolve` builds and hands over binaries only. The separate ship fetch, protocol
check, and home content synchronization were removed because the successor server
already performs that work during startup.

## Verification

- `bash -n .agents/skills/evolve/evolve.sh`: exit 0.
- No `ship.sh`, ship fetch, home ship sync, or `== ship ==` remains in the script.
- `bash scripts/skill_contract.sh`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
