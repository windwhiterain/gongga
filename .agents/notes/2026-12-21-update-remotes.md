# update_remotes WIP

Session `auto-review/remotes`, branch `feature/update-remotes`, worktree
`.worktrees/update-remotes`. Base `ad7b679f`.

## Directive

Filesystem-derived remotes are read once at startup and then only by `update_remotes`.
No watcher, stamp check or poll. The agent calls the command after editing
`~/.agents/remotes.toml`; the harness has no writer for this machine-owned file.

## Shape

- `remotes::Catalog` owns one `RwLock<Vec<RemoteConfig>>` snapshot. `refresh` reads the
  whole file before taking the write lock; a failed read leaves the last good snapshot.
- `SessionManager` and `Channels` receive the same `Arc<Catalog>`, so endpoint lookup and
  channel `cwd` machine resolution cannot disagree.
- A changed endpoint drops `SessionManager`'s cached peer `Space`s.
- `Space::peer` was removed because it bypassed `SessionManager` and called `remotes::load`
  directly, reintroducing filesystem monitoring. `meta::Machines` now resolves references
  through `SessionManager::space_for`; `Agent` holds a clone of that manager so agent and
  checkpoint reference expansion use the same explicit snapshot. The obsolete global peer
  cache went with it.
- `update_remotes` is a native server command with no arguments.

## Why `Event::Remotes` is needed

The greeting's `ServerInfo.remotes` is the client's initial completion set. The command
catalog contains no remote names, so `Event::Commands` cannot refresh path completion.
`Event::Remotes { remotes: Vec<String> }` carries the whole name set only when the names
change. The Rust client applies it through `Catalog::set_remotes`, replacing the values
used by `CompletionSource::Remotes`. Addresses, identity paths and runner programs never
cross the wire.

This is a new wire event shape, so `PROTOCOL_VERSION` is bumped from 5 to 6. Parent will
review the compatibility decision at merge.

## Verification

All gates passed with exit 0:

1. `cargo build`
2. `cargo fmt --check`
3. `comments-check --config comments-check.toml`
4. `test-layout-check --config test-layout.toml`
5. `bash scripts/skill_contract.sh`
6. `bash scripts/ship.sh --check --local`
7. `bash scripts/remotes_refresh_selftest.sh` — `PASS · remotes-refresh`

The selftest uses one temporary home, an explicit `GONGGA_KEY`, and a real UDP dial. A
small Python supervisor writes its own pid file and starts exactly one server child with
`GONGGA_SUPERVISED`, so cleanup kills one deterministic process tree rather than a child
that the built-in watchdog would restart. The serving pid comes from the greeting. It
covers: edit invisible before the command; command publishes and resolves the new name;
unknown name still refused; unchanged refresh silent. The temporary home is removed.
