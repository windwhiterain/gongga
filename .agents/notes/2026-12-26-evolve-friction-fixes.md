# Evolve friction: root docs, one log, and the real proof lines

Date: 2026-12-26
Branch: `fix/evolve-log-and-docs`
Worktree: `C:/resource/gongga/.worktrees/evolve-fixes`

## Symptom (from the read-page handover, `20261226-112610`)

- `AGENTS.md` still said `evolve` finds its checkout by the calling session's
  cwd and told the caller to run `stage` from that worktree's session; the
  command requires `root` and never reads cwd (`evolve.rs::checkout_of`).
- After a handover the successor and its supervisor wrote to
  `<root>/.dev/evolve-<stamp>-launch.log`; `<home>/server.log` stopped at the
  old server's `server stopped`. `docs/notes/server-supervise.md` says
  `server.log` is the only file a reader needs (`crates/client/src/server.rs`
  puts a started server's output there), so the handover broke that.
- The `evolve` skill's proof section named `replaying a turn` and
  `turn start ... resumed=true`, neither of which the server writes. The real
  lines are `resuming turns left pending by the last run resumed=N` and
  `turn start session=<name> ...`; resume sends the resumed session no message.
- The skill did not say that `<root>/.dev/evolve-<stamp>/` holds the successor
  binary, so the checkout named by `root` must outlive the handover.

## Change

- `crates/server/src/evolve/swap.rs::start_waiter` launches the waiter with
  `<home>/server.log`; `prove_beating`'s refusal names that path.
- `crates/server/src/evolve/waiter.rs::take_home` opens
  `<old_home>/server.log` for the successor's stdout/stderr (was
  `run.log_file`).
- `crates/server/src/evolve.rs`: removed the now-unused `Run::log_file`.
- `AGENTS.md`: `evolve` is named by `root` (mandatory, not cwd); root is a
  worktree, never the main checkout; its `.dev/evolve-<stamp>/` holds the
  successor, so the checkout stays until the next evolve.
- `.agents/skills/evolve/SKILL.md`: the same `root`/checkout note; proof in
  `<home>/server.log` with the real log lines; resume is silent.
- `docs/notes/server-evolve.md`, `docs/notes/server-supervise.md`: same.

## Verified

- `cargo build`, `cargo fmt --check`, `comments-check --config comments-check.toml`,
  `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/evolve_selftest.sh`: `PASS · evolve · 105s · 4698f80b`.
- `bash scripts/evolve_selftest.sh -v` kept `.dev/evolve-selftest-21778`:
  `home/server.log` holds `evolve: taking the home ...`,
  `resuming turns left pending by the last run resumed=1`, and
  `turn start session=evolve-selftest ...`; no `evolve-*-launch.log` was
  created.
- `submodule_clean_check`, `git_check`, `skill_contract`, `migrate_chain_check`,
  `python_check`, `server_dry_run_selftest`: exit 0.

## Pending

- Commit, merge to main, delete this branch and worktree.
- The live server started by `evolve swap 20261226-112610` still logs to the
  old `-launch.log`; the next handover that runs this waiter will append to
  `<home>/server.log`.
