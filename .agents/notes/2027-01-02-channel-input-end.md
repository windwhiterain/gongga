# A channel's input ends where its write does (session `why delayed channel output so much`, 2027-01-02)

## What was observed

- `exec(bin="bash", args=["-lc", "for i in 1 2 3 4 5 6 7 8; do echo tick $i; sleep 1; done"])` with no
  `wait`: answer at 4.034 s with ticks 1–4 and `exit: null`; ticks 5–8 arrived later as a harness notice
  (`time: 9.207s`, `waited: 0.000s`, `[a call's wait ran out before this arrived; …]`).
- After that notice landed, every following `exec` in the session answered in ~1 ms with
  `output: ""`, `exit: null`, and its output arrived one step later as another notice. Cause:
  `deliver_injected` → `deliver` → `add_pending_task("inject")` + `session.note_message()`
  (`crates/server/src/commands.rs`, both call sites), which bumps the inbox epoch that `talk`'s
  `stop_of` polls (`channel.rs: inbox_arrived`). A channel notice therefore ends the *next* call's
  wait, and its own leftover becomes the next notice. Still unfixed — it is a separate question.
- `python -u -` with a script in `input` never exited: `python -` reads its program from stdin until
  EOF, and the relay closes stdin only on `kill` (`relay.rs:374`). Two such channels sat 1120–1132 s
  and were ended only by a `cancel`.
- `exec(bin="python", input="print(1+1)")` matched the startup `>>> ` prompt (0.174 s, banner only):
  `[channel.python].until` was the interpreter's own prompt, which is on screen before any input
  reaches the program.

## The decision (user)

1. A non-persistent channel is **one write**: the call that writes its `input` ends its stdin there.
   `persistent = true` keeps the stream open. The single-write consequence was accepted explicitly.
2. Prompt-framed grammars take a **per-write sentinel** (the bash/ptc shape), not a write-time
   baseline: the write lands before the interpreter prints its banner, so an offset taken at write
   time is 0 and the banner would still match.
3. A start with no write (e.g. `exec(bin=bash, wait=0)` then a later `input`) does **not** close the
   stream: a start is not a write, and a read must never end another call's channel. (An
   `end_input` at start was implemented and removed after `channel_selftest.sh` showed the pattern.)

## What changed (merge `c04c36c2`, content commit `3f72100`)

- `crates/relay/src/relay.rs`: `in` gained the `close` verb (`Program::close_stdin`, no kill);
  `relay::PROTOCOL` 2 → 3.
- `crates/server/src/tools/channel.rs`: `talk` appends `close` to the same `in` batch as the input
  of a non-persistent channel, records `channels.input_closed`, and refuses a later write with a
  sentence instead of letting the relay drop it (`write_stdin` no-ops with no stdin).
- `crates/server/src/store.rs`, `schema_tables.sql`, `migrate.rs` (`VERSION` 29) and
  `ship/migrate/28-to-29.py`: the `input_closed` column.
- `ship/config/config.toml`: `[channel.python]` and `[channel.powershell]` frame with
  `{{sentinel}}` (`print("…")` / `Write-Output "…"`); the `input` and `persistent` sentences state
  the one-write rule.
- `SPEC.md`: the same rule in the `exec` comment.
- `scripts/channel_selftest.sh`: 4c asserts the refusal; 4e (`python -` runs its script and ends) and
  4f (the startup prompt is not the reply) cover the two fixes.

## Verification (worktree, exit codes)

`cargo build` 0, `cargo fmt --check` 0, `comments-check` 0, `test-layout-check` 0, `git_check.sh` 0,
`migrate_chain_check.sh` 0, `skill_contract.sh` 0, `submodule_clean_check.sh` 0,
`ship.sh --check` 0, `python_check.sh` 0 (after `gongga-agents` init), `server_dry_run_selftest.sh` 0,
`handoff_selftest.sh` 0, `channel_selftest.sh` PASS (68 s), `channel_remote_selftest.sh` skip (no peer).
The 28-to-29 migrator ran twice on a scratch db: added once, then "already recorded".
