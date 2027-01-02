# Merge the Gongga skill and Python runtime

Status: complete.

## Goal

Make `ship/skills/gongga` both the public agent-facing control skill and the
shared Python runtime package. Remove `ship/skills/harness-python` without a
compatibility fallback.

## Decisions

- Keep `gongga.py` command-agnostic; moving it does not publish `Client` or
  `Reply` as skill functions.
- `gongga/__init__.py` continues to publish only `ask`.
- `ship.toml`'s existing `python` field points at `skills/gongga`; no new
  manifest shape is introduced.
- Bump content and source protocol together, then restore the merged layout.
  The protocol-42 live home stays on the rolled-back content until a controlled
  protocol-43 upgrade.

## Work

- [x] Create `feature/merge-gongga-runtime` with clean `main` submodules.
- [x] Move the tracked harness-python runtime files into `skills/gongga`.
- [x] Update ship, PTC, server, script, test, and documentation paths.
- [x] Run schema, contract, syntax, build, and real-process verification.
- [x] Publish content as `608b8d3` on `ship/main` at protocol 43.
- [x] Commit the source change with hooks enabled.
- [x] Merge to main and remove the feature branch/worktree.

## Verification

Passed:

- `cargo build` (exit 0, protocol-43 build).
- Schema `--check`, `skill_contract` (14 skills), Python `py_compile`, shell
  `bash -n`, and `git diff --check` (all exit 0).
- `scripts/ship.sh --check` (exit 0; content and build both protocol 43).
- `scripts/ship_selftest.sh` (exit 0).
- `scripts/gongga_selftest.sh` (exit 0; asserts `gongga` is the only runtime
  directory, then runs `ask` and subscription delivery on a real server).
- `scripts/skill_call_selftest.sh` (exit 0; package imports resolve to
  `skills/gongga`).
- `scripts/cmd_selftest.sh` (exit 0).
- `python scripts/ptc_selftest.py` (exit 0; `import gongga` works inside PTC and
  `gongga.connect()` reaches the server).

The first PTC run found that the `gongga` skill directory shadowed `gongga.py`.
The published follow-up makes `gongga/__init__.py` delegate client attributes
through `__getattr__`; `gongga_skill.functions` still sees only `ask`. The earlier
protocol-42 attempt is rolled back; this restored merge is published only at
protocol 43.
