# Evolve handoff reliability: active TUI owner, outcome receipt, protocol guard

Date: 2026-12-26
Branch: `fix/evolve-handoff` (worktree `.worktrees/evolve-handoff`)

## Incident

The live window (outer TUI 77904 -> successor TUI 76712 -> client 78588 with
`--parent 76712`) lost its server connection after three chained events:

1. `evolve stage` recorded `owner` from the server's `--parent` (77904) and refused
   any other `owner` (`stage.rs`). `evolve swap` for `parts=client` published
   `request_evolve` with `owner=77904` and immediately reported
   `Done::Requested`, but no running client had `--parent == 77904`, so the
   request was ignored (stamp `20261226-143044`).
2. A later server-only swap moved the server to protocol 10 (`4a0f2038` removed
   `ServerInfo.build`) while the window client stayed on protocol 9. The old
   client failed `decode_server` on every greeting (`missing field build`) and
   redialed every ~0.5s; the server also stopped following `--parent` because of
   `--parent-protocol 9 != 10`.
3. On a failed client-only handoff, `runtime.rs` broke its loop with `Err`, which
   closed the client pipes and dropped the window connection instead of keeping
   the old client serving.

`request_evolve` also published a TUI-only owner without resolving handoff
successor TUIs: a `gongga-tui` whose OS parent is a `gongga-tui` is a UI handoff
successor, and the parent stays alive only as its console supervisor.

## Approved plan

User approved fixing all three defects (invariants on stage owner guard and swap
ordering explicitly approved for adjustment), no new Rust tests, no wire protocol
shape change, no compatibility fallback, no timeout budgets, SPEC.md untouched.

- Owner: `stage` accepts any live `gongga-tui` `owner` (default: server `--parent`);
  `request_evolve` resolves `owner` down the live `gongga-tui` parent-child chain
  to the active leaf TUI (refusing ambiguity if more than one live TUI child).
- Outcome receipt: `request_evolve` accepts an optional `receipt` path. The
  successor client writes `ok` once connected (after adopting the lock); for UI
  handoff the successor TUI writes `ok` once its client reports a server link.
  Failure paths write `ok: false` with the reason. Writes use an atomic
  create-only-if-absent hard link so the first outcome wins and a later exit
  cannot overwrite an earlier `ok`. `swap` waits for the receipt (polling files,
  no total deadline) before reporting success or cancelling the old server, and
  fails fast if the target TUI exits without reporting.
- Failure direction: a failed client-only handoff keeps the old client, its server
  link and the TUI alive; `HomeLock::reclaim` restores the predecessor's pid in
  `client.lock` after a failed post-handoff exit. When server evolution is also
  selected (`parts.server`), the old client does not cancel the server itself;
  `swap` cancels with `keep_alive: true` after the client/UI successor is proved,
  and the UI successor's client skips its own server start/stop so the waiter owns
  server takeover.
- Protocol guard: staged server reports its wire protocol via hidden
  `--protocol-version`. `swap` refuses a server-only swap when the staged server
  speaks another wire protocol than the running server, telling the caller to
  include `client` or `ui`. Client `dial` checks `Hello.protocol` before decoding
  the full greeting and reports a clear protocol-mismatch retry message instead
  of a serde field error.

## Verification plan

Extend `scripts/client_ui_evolve_selftest.sh` (bash + real ConPTY processes):
drive `request_evolve` with the original outer TUI pid (and `receipt` paths) after
a first UI handoff, verify receipts and new client lock, and run a failing
client-only handoff (a `fail-stage` directory where the server binary is copied
under the client binary's file name, so clap rejects the client argv) asserting
a failure receipt is written, old client/TUI/server survive, `client.lock` is
reclaimed, and a subsequent handoff succeeds.

## Verification results

All run in `.worktrees/evolve-handoff`:

- `cargo build` and `cargo build -p gongga-desktop`: exit 0; `cargo fmt --check`: exit 0.
- `cargo test` (`--lib --bins` and `--tests`) for protocol/lock/client/server and
  `--lib` for tui: all ok. Full `cargo test` also compiles examples, where
  `gongga-tui` example `crates/tui/examples/frame_cost.rs` fails on `HEAD`
  (`log.push` arity mismatch, pre-existing).
- `scripts/client_ui_evolve_selftest.sh`: PASS (51 checks), including outer
  owner resolution + receipt, failure receipt + lock reclaim + survival, and
  follow-up handoff after failure.
- `scripts/evolve_selftest.sh` (169s), `scripts/server_dry_run_selftest.sh`,
  `scripts/parent_protocol_selftest.sh`: PASS (exit 0 each).
- `scripts/handoff_selftest.sh`: exit 0.
- `comments-check`, `test-layout-check`, `git_check.sh`, `skill_contract.sh`,
  `submodule_clean_check.sh`, `migrate_chain_check.sh`, `python_check.sh`,
  `ship.sh --check --local`: all pass.
