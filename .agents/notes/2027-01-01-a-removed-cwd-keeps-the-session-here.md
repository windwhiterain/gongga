# 2027-01-01 — a session whose directory was removed

## Symptom

A session's recorded `cwd` no longer exists on this machine. The operator can still
list it (`ls_session` answers the row's path), but the session cannot be viewed or
configured normally:

- once the server has materialised the session (any command, a restart, a turn), the
  session's own answer says it stands in the **server's** directory, not in the
  directory its row records;
- a `set_session` that writes the session's settings back — which is what the TUI
  does, echoing `workspace.cwd` — is refused with
  `--cwd <the session's own recorded directory> does not exist on this machine`.

## Root cause

`SessionManager::materialise_locked` (`crates/server/src/session.rs`) turned a local
row's directory into the server's `current_dir` whenever the recorded directory did
not exist (`(None, _) => Some(std::env::current_dir()?)`). That is the fallback
`docs/notes/server-session.md` forbids by name ("fall back to the server's directory
and say `ok`, so a command ran somewhere the operator never named"), and it silently
moved the live workspace away from the row.

The move then made `set_session` disagree with itself: `here` came from the live
handle (the server's directory) while the echoed `workspace.cwd` named the row's
directory, so `same_directory` said "different", `cwd_moves` said "a move", and
`check_placement` refused the move — the operator's setting was refused because the
server had invented a directory.

## Fix

A row's directory is used exactly as recorded, whether or not this machine still has
it; only a row that states none falls back to where this machine starts (what
`Workspace::of` already does for `None`). `check_placement` still refuses a stated
`--cwd` the destination does not have — the rule stays at the statement, never at a
start that reads a row.

## Evidence (worktree `.worktrees/missing-cwd`, build `cargo build`, exit 0)

Real server, disposable home under `.dev/repro2`, session created at
`.dev/repro2/gone`, directory removed, server restarted:

```
before the fix:  set_session (settings + echoed cwd) -> ok, cwd "…\missing-cwd"   (server's dir)
                 set_session (echoed cwd again)       -> ok:false
                     "--cwd …\repro2\gone does not exist on this machine"
after the fix:   set_session (settings + echoed cwd) -> ok, cwd "…\repro2\gone"
                 set_session (config only)            -> ok, cwd "…\repro2\gone"
                 ls_session                           -> row cwd "…\repro2\gone"
                 send_message                         -> message accepted, turn ran
```

Gates: `cargo build` 0, `cargo fmt --check` 0, `comments-check` 0, `test-layout-check` 0,
`scripts/git_check.sh` 0, `scripts/submodule_clean_check.sh` 0,
`scripts/server_dry_run_selftest.sh` PASS, `scripts/skill_contract.sh` PASS,
`scripts/python_check.sh` 0 (run in the main checkout: the worktree has no
initialised submodule for `gongga-agents`).
