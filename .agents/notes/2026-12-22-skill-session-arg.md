# Skill calls take a session like every other command

## Problem

A user-started TUI has no `$GONGGA_SESSION`, so its skill calls reach
`skill_command` with `caller = None` and are refused before the function runs.
The live server recorded two `command=review session="-"` attempts. Native
commands already solve this with an optional sticky `session` argument and
`session_of(args, caller)`; skill calls bypass both paths.

## Plan

- Publish a shared optional `session` argument on every skill command row, with
  sticky kind `session` and session completion.
- Resolve a skill call with `session_of(args, caller)` and remove the shared
  argument before binding the Python function.
- Reserve `session` for the caller. Rename the target-session parameters of
  `self-control.ask` and `subagent.self_config` to `target`, then regenerate
  their schemas and update prose and self-tests.
- Bump the content protocol in both `ship/ship.toml` and
  `crates/server/ship.toml`, because an older server would strip the old
  `ask(session=...)` argument after installing the new content.
- Verify with the existing skill, self-control, subagent, reviewer, catalog,
  and protocol gates. Do not add Rust tests.

## Evidence

- `crates/server/src/commands.rs:2280-2292`: native `session_of` rule.
- `crates/server/src/skill_commands.rs:64-86`: skill arguments currently have
  `kind: None`.
- `crates/server/src/commands.rs:4147-4165`: skill caller comes only from
  `origin.session()`.
- `ship/skills/self-control/__init__.py:33` and
  `ship/skills/subagent/__init__.py:210`: the two public `session` parameters
  that mean a target rather than the caller.

## Status

- Worktree and branch created: `.worktrees/skill-session-arg`,
  `fix/skill-session-arg`.
- Server catalog and dispatch now use the native `session_of` rule for every
  skill-backed row, including declared commands.
- `self-control.ask` and `subagent.self_config` now name their target `target`.
- Schemas regenerated and checked; content protocol bumped to 33 in both trees.
- Content published as `57fab8c` on the ship `main` branch.
- Verification in progress.

## Verification

Code and content were verified at `153fd2ca`; the commit that records this note
changes no executable content.

- `cargo build`: exit 0; final cache report `0 hits, 1 misses, 4 not looked up,
  5 incremental, 6 bypassed`.
- `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `scripts/skill_contract.sh`, and `scripts/ship.sh --check`: exit 0.
- `skill_call_selftest.sh`: PASS, including a call with no `GONGGA_SESSION`
  whose explicit `session` selected the package's project layer.
- `selfcontrol_selftest.sh`: PASS; `ask` returned after arming delivery and the
  answer reached the caller through the subscription.
- `subagent_selftest.sh`: PASS.
- `reviewer_selftest.sh`: PASS, including manual review with no caller
  environment and `args.session = "manual"`.
- `cmd_selftest.sh`, `catalog_refresh_selftest.sh`,
  `client_input_selftest.sh`, and `handoff_selftest.sh`: PASS.
- Content published on ship `main` as `57fab8c`; protocol 33 on both sides.
