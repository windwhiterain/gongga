# A UI-only evolve swap loses its outcome notice

Date: 2026-12-28
Branch: `fix/evolve-ui-notice`

## Report

The operator: a session that ran `evolve swap` with `parts: ["client","ui"]`
never received the outcome notice (`evolve: handover confirmed ...` /
`evolve: handover settled ...`). `evolve status` then showed the lease still
held by that stamp until `evolve clean` released it.

## Cause

`evolve swap`'s work is a `tokio::spawn` inside the old server
(`crates/server/src/evolve/swap.rs`). A UI-only handoff of a window that owned
its server stops that server: the old client exits, and its way out calls
`Link::cancel` on the server it owns (`crates/client/src/runtime.rs`). The
worker dies with the server it was in, before it can read the handoff receipt,
remove the lease or notice the calling session. Nothing else in the handoff
reported the outcome, and the successor server was never told about the
handoff at all.

Reproduced from the live log: `the server is stopping ... by=gongga-client/pid-72996`
→ `server stopped` (pid 78120) at 04:44:21, the successor server (pid 84364)
came up at 04:44:27 and resumed the interrupted turns, no notice row was
written and the lease was still on disk.

Second defect found while reading: `crates/tui/src/handoff.rs` passed
`--evolve-from <old client pid>` for every handoff, and
`crates/client/src/runtime.rs` skips the initial server stop/spawn whenever
`--evolve-from` is set. A UI-only handoff therefore started no successor
server at all after the old one was stopped. The existing
`scripts/client_ui_evolve_selftest.sh` asserts that restart and was red on
`main`.

## Contract

- The successor server owns `settled`, the outcome notice and the lease of a
  handoff whose server it replaced. The successor client and the successor TUI
  advance `settled` on connect only when no successor server will: a
  client-only handoff, or a UI handoff over a server that stays up.
- A UI handoff whose old server belonged to the window tells its successor TUI
  `--evolve-spawn-server`; the successor TUI hands it and `--evolve-phase` to
  its child client; the client starts the kept server binary with the new TUI as
  `--parent` and `GONGGA_EVOLVE_PHASE` in its environment.
- The successor server settles the phase baton at bind: it releases an
  `evolve-lease` that still names its stamp, writes `settled` and notices the
  session the swap recorded (the existing `notice_settled` path).
- A client/UI handoff over a remote or unowned server is unchanged: the server
  stays up and its swap worker reports the outcome.

## Verification

All run in `.worktrees/evolve-ui-notice` at `a5eb1ea5` + this change:

- `cargo build` exit 0; `cargo fmt --check` exit 0; `comments-check --config
  comments-check.toml` exit 0 (the inline comments were shortened to the
  120-character note budget); `test-layout-check --config test-layout.toml`
  exit 0.
- `git_check.sh`, `submodule_clean_check.sh`, `skill_contract.sh`,
  `migrate_chain_check.sh`, `python_check.sh`: exit 0 each.
- `scripts/client_ui_evolve_selftest.sh`: exit 0, `PASS · client-ui-evolve`.
  New scenario: `new_session evolve-notice`, a phase file naming it and an
  `evolve-lease` under the phase's directory, `request_evolve` for `ui`; the
  successor TUI/client/server start, `settled` is written, the lease directory
  is gone, and the session holds a row with `handover settled` in it.
- `scripts/evolve_selftest.sh`: exit 0, `PASS · evolve · 161s`, the server-part
  swap still notices and releases its lease.
- `scripts/server_dry_run_selftest.sh`: exit 0 on this worktree (content at the
  recorded gitlink `af39f26`, protocol 54).
- Red on unmodified `main` (`bfd9045b`, `a5eb1ea5`'s parent):
  `scripts/client_ui_evolve_selftest.sh` exit 1 — `UI with cover restarted the
  server it owned` FAIL, then the window has no server at all.
- Not run: `scripts/handoff_selftest.sh` (no schema or handoff change),
  `scripts/ship.sh --check` (no `ship/` change). The main checkout's `ship`
  submodule is currently checked out at `7aa3830` (protocol 55) while this
  build reads 54; the worktree's content clone is at the gitlink `af39f26`
  (protocol 54). `server_dry_run_selftest.sh` fails on main's own build with
  that protocol-55 message, before this change and after it.
- Not verified live: the running home was not touched. The first handoff after
  this lands still runs the old build's swap worker (bootstrap limit, as before);
  the successor-server settle applies from the first swap whose running build
  carries this code.

## References

- `crates/client/src/runtime.rs` (spawn decision, ready/connect, `settled`)
- `crates/client/src/server.rs` (`spawn`/`start` carry the phase baton)
- `crates/client/src/lib.rs`, `crates/client/src/child.rs` (`--evolve-spawn-server`,
  `--evolve-phase` forwarding)
- `crates/tui/src/handoff.rs`, `crates/tui/src/pipe.rs`
- `crates/server/src/evolve.rs` (`notice_settled`, `release_lease`)
- `scripts/client_ui_evolve_selftest.sh` (new notice/lease scenario)
- `docs/notes/client-ui-evolve.md` §Settled belongs to the successor server
