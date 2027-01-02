# Evolve reads one build id

Date: 2026-12-22
Branch: `feature/evolve-version-metadata`

## Decision

A full `cargo build` already leaves a coherent target set. Evolve copies those four
binaries and reads `gongga-client --version` once for the manifest build id. The
previous four-way version comparison was redundant for a full build.

Client/UI handover still validates the staged client/TUI versions at the existing
handoff boundary.

## Verification

- `bash -n .agents/skills/evolve/evolve.sh`: exit 0.
- One `--version` read remains in stage; no cross-binary comparison loop remains.
- `bash scripts/skill_contract.sh`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
