# Channel persistence is opt-in at startup

User's instruction, 2026-12-23: a channel is not persistent by default. It is
stopped after its first successful `until` match. A wait timeout, cancellation, or
an arriving message must not stop it. `persistent = true` is read only when the
channel starts; later calls inherit the stored value.

`exec.input` is stdin text and may contain newlines. Code belongs in `input` (for
example `bash -s`) or a dedicated `code` parameter, not in `exec.args`.

## Invariants to implement

- `channels.persistent` is startup state, not a per-call option.
- Existing channels keep the value they were created with.
- Only `Outcome.matched` triggers the automatic stop of a non-persistent channel.
- Timeout and interruption return the outcome without stopping the channel.
- A channel whose program already ended leaves no row, as before.
- Channels created before this version were persistent under the old contract, so
  the migrator marks existing rows persistent.

## Verified

- `cargo build`, `cargo fmt --check`, comments, layout, submodule, git, skill,
  handoff, ship and migration gates all exited zero.
- Real-process channel, cmd, tool, PTC, async-skill and max-output selftests passed.
- The 23-to-24 migrator ran twice against a real SQLite fixture: the second run was
  a no-op and a post-migration row took `persistent = 0`.
- `spawn_dir_selftest` still has three unrelated stale scenario failures; its channel
  startup and cwd-refusal scenarios pass. `channel_remote_selftest` was not run to
  completion in this environment.
- Evidence: `.dev/verify/75bde783-channel-persistent.json`.
