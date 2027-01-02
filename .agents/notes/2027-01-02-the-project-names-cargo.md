# The project names cargo, never a machine's own wrapper

Verdict (2027-01-02, operator): the build wrapper that lives on this machine is a local
stand-in for `cargo`, not part of the project. Nothing the repository writes -- rules,
scripts, code, error strings, notes -- may name it; every gate, message and recorded
command says `cargo`.

## What that changed

- `AGENTS.md`: the build rule and the gate list speak `cargo`; the section about the
  wrapper's own cache commands is gone, and the checkout-managed check it named
  (`scripts/target_managed_check.sh`) is deleted with it.
- `scripts/build.sh` no longer sets the wrapper's cross-compiler switch: which compiler a
  target gets is the cross build's own business, and it exports the wrappers itself.
- `crates/server/src/evolve/stage.rs` and `waiter.rs` resolve `cargo` on PATH and run
  `cargo build` / `cargo clean` for a stage and for the armed clean; the lines they report
  name `cargo`.
- Every string that told a person to build (`crates/client/src/server.rs`,
  `crates/bundle/src/main.rs`, the evolve status line, `crates/bundle/Cargo.toml`,
  `README.md`) says `cargo build -p ...` / `cargo install ...`.
- `.agents/skills/evolve/SKILL.md` loses the bullet about the wrapper's hardlinked
  `target/debug` artifacts: it described no behaviour a plain `cargo build` has.
- Notes keep their incidents and drop the wrapper: a `[cache]: N hits` build line, a
  `gc --dry-run` table row, `AppData\Local\...` ACL rows, a `PID` seen beside a build.

## Gates (branch `feature/mbx-to-cargo`, merged `7069e8a0`)

`cargo build` 0 · `cargo fmt --check` 0 · `comments-check` 0 · `test-layout-check` 0 ·
`git_check` 0 · `skill_contract` 0 · `migrate_chain_check` 0 · `submodule_clean_check` 0 ·
`python_check` 0 · `server_dry_run_selftest` PASS · `handoff_selftest` FAILURES: none.

Content published alongside: ship `81a6f84`, gongga-agents `3c4964c`.
