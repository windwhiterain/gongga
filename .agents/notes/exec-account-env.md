# Exec account environment reverted

- Session: `ssh`; worktree: `.worktrees/revert-exec-env`; branch `fix/revert-exec-env`.
- The account environment rewrite in `db401bd9` is reverted. Relays inherit the server's complete environment again, as before; no toolchain-specific variables are synthesized.
- Reason: rewriting `HOME` made rustup derive `C:\Users\gongga-agent\.rustup`, which has no complete toolchain. Plain `cargo`/`rustc` failed while the server's `C:\Users\17124\.rustup` worked when selected explicitly.
- SSH does not depend on that rewrite. Content `7b50ad0` keeps the per-account config/known_hosts copies and the marked `Match all` identity fallback in the operator config. Default Git Bash SSH, Windows OpenSSH and remote exec all returned exit 0 with that fallback.
- The Linux runner/relay placement remains in `target/bundle-payload/debug`; remote exec is operational.
- Verification: `cargo build` exit 0; `cargo fmt --check` exit 0; targeted `comments-check` on `account.rs` exit 0; `test-layout-check` exit 0; `skill_contract.sh` exit 0; `ship.sh --check` exit 0. Full `comments-check` remains red on 132 pre-existing violations in unchanged Rust files. The running server still has the rewritten environment, so build and layout commands selected the server toolchain explicitly for verification only; the reverted code does not set toolchain variables.
