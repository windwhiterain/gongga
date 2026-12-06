# Exec account profile environment

- Session: `ssh`; worktree: `.worktrees/exec-account-env`; branch `fix/exec-account-env`.
- Reported session `agent-editor/correction` runs as `gongga-agent`, but Git Bash still read `C:/Users/17124/.ssh/id_ed25519` and failed with `Permission denied`.
- Cause: `tools/account.rs` gave the logon relay the server's environment block. MSYS Git Bash trusts `HOME`, so the restricted token still used the server profile.
- Change: resolve the account SID and `ProfileImagePath`, then replace `USERPROFILE`, `HOME`, `HOMEDRIVE`, `HOMEPATH`, `USERNAME` and `USERDOMAIN` before starting the relay. Sort the environment block case-insensitively.
- Remote exec had a separate operational failure: the running bundle at `target/bundle-payload/debug` lacked the Linux runner and relay. `scripts/build.sh --remote-only --cargo mbx` placed both; a real `remote://whiting_main` exec returned `/home/whting/Rusd`, `whting`, exit 0.
- Verification: `mbx build` exit 0; `mbx fmt --check` exit 0; `comments-check` on `account.rs` exit 0. No Rust test was added.
- Remaining: commit and merge. The running server must restart to use the new environment block; existing channels keep the environment they started with.
