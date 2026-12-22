# Evolve derives the build id without running binaries

Date: 2026-12-22
Branch: `feature/evolve-build-id`

## Decision

Stage no longer executes `gongga-client --version`. It derives the manifest build
id exactly as `crates/protocol/build.rs` does: `GONGGA_BUILD` when stated, otherwise
the 12-character git sha plus `-dirty` when the worktree is dirty, or `unknown`.

Client/UI handover still validates the staged client and TUI against this build id
at the existing handoff boundary.

## Verification

- `bash -n .agents/skills/evolve/evolve.sh`: exit 0.
- No staged binary `--version` read remains in stage.
- `bash scripts/skill_contract.sh`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
