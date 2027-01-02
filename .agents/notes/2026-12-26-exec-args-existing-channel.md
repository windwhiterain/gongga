# An existing channel refuses `args`

2026-12-26. Session `channel_hang`, branch `fix/exec-args-existing-channel` in worktree
`.worktrees/exec-args-existing-channel`.

## What the user asked

"已存在的channel传args要报错说已存在" — after finding that a bare `exec {"bin":"bash"}`
left a `bash/default` channel that silently swallowed every later `exec bin=bash args=[...]`
(each returned `exit:null` after the wait, with no word said).

## What changed

- `crates/server/src/tools/exec.rs`: a call whose `id` names a still-running channel and
  gives `args` is refused with `channel "<id>" already exists: ...`; the words start
  nothing on a channel that is already there. A channel whose program ended is still
  reaped and the name is free (unchanged).
- SPEC `exec` comment gains: `if id exists and args is given, report error: the channel
  already exists.`
- `scripts/channel_selftest.sh` scenario 1b asserts the refusal says "already exists".

## Verified

- `cargo build` 0; `cargo fmt --check` 0; `comments-check --config comments-check.toml` 0;
  `test-layout-check --config test-layout.toml` 0; `scripts/server_dry_run_selftest.sh` 0;
  `scripts/skill_contract.sh` 0; `scripts/submodule_clean_check.sh` 0; `scripts/git_check.sh`
  PASS; `scripts/python_check.sh` 0 (run from the main checkout: this worktree's
  submodules are not initialized).
- `scripts/channel_selftest.sh` -> `PASS · 76s · 7cdae2fd` (exit 0), including
  `ok   an existing channel refuses args and says it already exists`.
