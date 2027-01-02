# A channel started detached

2026-12-26. Session `cmd result`, branch `feature/channel-detached` in worktree
`.worktrees/channel-detached`.

## What the user asked

"给 channel 加 detached 参数，让 channel 始终 detached，永远不受到 spawner process 关闭的
影响。harness 仍然保留对 detached process 的监控和管理。"

Two decisions the user made up front:

1. The old `channels.detached` column (the flag `cancel --keep_alive` writes) is
   renamed `keep_alive`; the new permanent property takes the name `detached`.
2. `del_session` still ends its session's detached channels.

"spawner process" was read as the server process that spawns the channel's relay.

## What changed

- SPEC: `exec` and `new_channel` gain startup-only `detached: bool = false`; the
  channel bullet states a detached channel survives every stop and is ended only by
  `del_channel` or `del_session`; `cancel`'s line says a detached channel is spared.
- Schema VERSION 25 -> 26; `ship/migrate/25-to-26.py` renames `detached` to
  `keep_alive` and adds `detached` (idempotent twice).
- `keep_alive` keeps its old meaning: `cancel --keep_alive` sets it on non-detached
  rows, `adopt_kept` adopts them, arms the relay, and clears it.
- `detached` is read at start and kept for the channel's life: `stop_every` skips the
  row, `kept_channels` excludes it, and Windows' spawn does not arm the relay
  (`Arming::Never`) so a signal or a killed server cannot reach it.
- The harness keeps every management path: `ls_channel` lists it (the row reports
  `detached`), `exec`/`input_channel` read and write it, the watcher notices its end
  for a wait flag, `adopt` reaps and notices an ended one, and `del_channel` /
  `del_session` still kill it.
- Content protocol 44 -> 45 in both `ship/ship.toml` and `crates/server/ship.toml`;
  content commit 79b4df3 adds the `detached` parameter to `ship/config/config.toml`,
  `new_channel` to `ship/skills/gongga/commands.py` (schema.json regenerated), the
  `SKILL.md` rows, and the `25-to-26.py` migrator.

## Verified

- Gates: `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `git_check`, `submodule_clean_check`, `server_dry_run_selftest`, `skill_contract`,
  `python_check`, `handoff_selftest`, `migrate_chain_check`, `ship --check` all 0.
- Real processes in a disposable home (`.dev/channel-detached-e2e.sh`,
  `.dev/channel-keepalive-e2e.sh`): a detached bash channel survives a default
  `cancel` while a plain channel on the same server ends; the next server on the
  same home lists it, writes to it, and `del_channel` ends it. `cancel --keep_alive`
  still keeps, adopts, and clears its flag.
