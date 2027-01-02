# Gongga skill

Status: complete.

## Goal

Make the agent-facing Gongga control interface complete and rename the public
`self-control` skill to `gongga`. The shared Python runtime remains internal in
`ship/skills/harness-python`.

## Decisions

- Keep `gongga.py` as a command-agnostic Python client; do not publish its
  stateful `Client` or `Reply` objects as skill functions.
- `gongga` is the one public manual for native server commands, `gongga_cli`,
  `gongga-cli`, Python client use, session context, and mode boundaries.
- Rename the existing skill rather than add a compatibility alias. The user
  explicitly approved the public namespace change and the matching SPEC edit.

## Work

- [x] Create `feature/gongga-skill` in the source and content worktrees.
- [x] Rename `ship/skills/self-control` to `ship/skills/gongga`.
- [x] Complete the Gongga skill documentation.
- [x] Update active source, config, SPEC, documentation, and selftest references.
- [x] Publish content as `e3b54c3` on `ship/main`; `main` and `origin/main` agree.
- [x] Run affected verification and record real exit codes.
- [x] Squash the source work into one commit on main and remove the feature branches.

## Verification

Passed:

- `cargo fmt --check` and `cargo build` (exit 0; existing workspace warnings remain).
- `comments-check --config comments-check.toml` (exit 0 after shortening an
  overlong existing invariant comment).
- `test-layout-check --config test-layout.toml` (exit 0).
- `bash scripts/skill_contract.sh` (exit 0, 15 skills).
- schema `--check`, Python `py_compile`, shell `bash -n`, and `git diff --check`
  (all exit 0).
- `bash scripts/gongga_selftest.sh` (exit 0 on final main; real server, `ask`,
  subscription delivery, and process contract).
- `bash scripts/skill_call_selftest.sh` (exit 0).
- `bash scripts/handoff_selftest.sh` (exit 0).
- `bash scripts/cmd_selftest.sh -v` (exit 0).
- `bash scripts/meta_selftest.sh -v` (exit 0; real prompt index names `gongga`).
- `bash scripts/prompt_selftest.sh` (exit 0).
- `bash scripts/remote_selftest.sh` (exit 0, skipped: no reachable peer).
- `bash scripts/migrate_chain_check.sh` (exit 0).

Known red:

- `bash scripts/session_skill_selftest.sh` passes 21 scenarios; its pre-existing
  migration assertion still expects version 21 and fails because the current
  schema is newer (`the version did not move`).
- `scripts/ship.sh --check` reports protocol 41 in published `ship/main` versus
  protocol 40 in this source checkout. The publish rebased onto concurrent
  upstream commit `3a3b7d9`, which bumped content to 41; this branch did not
  change either protocol. Content `main` and `origin/main` both equal `e3b54c3`.
- The other real-process selftests listed above passed before that concurrent
  protocol bump. A protocol-40 checkout cannot install `ship/main` 41 directly;
  `gongga_selftest.sh` therefore pins only its temporary fixture to the build's
  protocol and remains green on final main.
