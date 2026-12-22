# Subagent config fallback

Date: 2026-12-22

## Request

When `subagent_config.roles` is absent, do not refuse an explicit role: use
`subagent_config.config`. If `config` is absent too, select `advisor` from the
model pool's `sota` tier and `worker` / `explorer` from `flash`. With no role,
copy the caller session when no configured `config` exists.

An existing `roles` object that omits the requested role remains an error, so a
misspelled or undeclared role cannot silently select another config.

## Scope

- `ship/skills/subagent/__init__.py`: fallback selection and contract prose.
- `ship/skills/subagent/SKILL.md`: user-facing behavior.
- `ship/skills/subagent/config/SKILL.md`: configured-subagent guidance.
- `ship/skills/subagent/schema.json`: generated function argument description.

No protocol change: the schema shape and server commands are unchanged; only
selection between already-supported inputs changes.

## Verification

- Stubbed server-call matrix: 12 scenarios, `exit=0`. It covered absent config,
  absent roles, absent config plus absent roles, an empty but present roles object,
  role override precedence, and both refusal paths.
- `mbx build`: `exit=0`; `mbx[cache]: 4 hits, 15 misses, 7 bypassed`.
- `mbx fmt --check`: `exit=0`.
- `comments-check --config comments-check.toml`: `exit=0`, no violations.
- `test-layout-check --config test-layout.toml`: `exit=0`, 13 packages, no violations.
- `bash scripts/skill_contract.sh`: `exit=0`, 14 skills.
- `bash scripts/handoff_selftest.sh`: `exit=0`, no failures.
- `bash scripts/ship.sh -m 'subagent: fall back when roles are absent'`: `exit=0`,
  published content commit `cc47086b9a69fb75ba16282a248a0cbf0eec0953`; protocol 36 on
  both sides.

- Root checkpoint records the published submodule pointer `cc47086`.
- `bash scripts/submodule_clean_check.sh`: `exit=0`.
- `bash scripts/git_check.sh`: `exit=0`, `PASS`.
- `bash scripts/ship.sh --check`: `exit=0`, protocol 36 on both sides, published.
