# server-evolve: the handover as a native command

`evolve` is a server command (`crates/server/src/evolve.rs` and `evolve/`), the
native form of what `.agents/skills/evolve/evolve.sh` used to do. The skill is
now thin documentation of the command; the script and `copy_home.py` are gone.
User verdict 2026-12-24: option A, fully native; `launch` folds into `swap`.

## Why native

The bash skill's hardest parts existed only because it ran outside the server,
in the agent's shell:

- the agent's shell is inside the turn's job, so `launch` had to launder the
  launcher through a live relay channel (base64 into `channels/*/in`). The
  server itself sits in no channel job: `swap` spawns the waiter through
  `tools::detached::DetachedJob` with `Arming::Never` -- its own group and
  **no job armed** (`evolve/swap.rs`), the same unarmed spawn a detached
  channel uses.
- the old server's argv/home/bind/pid had to be parsed from CIM `CommandLine`.
  The command runs inside the very server it replaces: the facts are
  `std::env::args_os`, `std::process::id`, `d.agent.home`,
  `d.agent.config.anchor().bind` (`evolve/stage.rs`).
- MSYS pids are not Windows pids; the bash launcher needed `/proc/$$/winpid`.
  A native process's own pid is already the one every check uses.
- per-tick `tasklist` + `netstat` spawns exhausted MSYS's fork when abandoned
  waiters polled at 5Hz. The waiter queries liveness by handle
  (`OpenProcess`/`GetExitCodeProcess`, unix `kill(pid, 0)`), the image by
  `QueryFullProcessImageNameW`, and the port by probe-bind (`evolve/os.rs`).
- `uv run python copy_home.py` became `evolve/snapshot.rs`: rusqlite's backup
  API (the `backup` feature) plus an allowlist of what `--dry-run` reads
  (`ship`, `blobs`, `version`), symlinks re-made as links.

## Module map

| file | what it owns |
| --- | --- |
| `evolve.rs` | `Run` paths (incl. `receipt_file` = `evolve-<stamp>-receipt.json`, `phase_file` = `evolve-<stamp>-phase.json`), `Manifest` (key=value, bash-era compatible), `Parts`, lease, `evolve-current`, root walk, stamp, `same_as_server`, `active_tui_owner`, `notice_settled`, verb dispatch |
| `evolve/stage.rs` | answer a receipt → lease → background: `cargo build` → `migrate_chain_check` → copy four binaries → own facts → resolve `owner` to active leaf TUI (`active_tui_owner`) → manifest + pointer → notice the outcome |
| `evolve/swap.rs` | answer a receipt (current/lease/staged/session checks) → background: always query staged `--protocol-version` (refuse a non-server or server-only cross-protocol swap) → snapshot + `--dry-run` → detached waiter spawn → pid/beat proof (no total deadline; child exit is the refusal) → phase `requested` → `request_evolve` in-process with `receipt` + `phase` → wait for the `ready` (`ok`) receipt naming a live pid while re-resolving the active leaf TUI (no total deadline; owner exit or failure receipt refuses) → phase `committed` → notice → `cancel(keep_alive)` in-process (or notice only and release lease when no server part); any `Err` releases the lease before returning |
| `evolve/waiter.rs` | `gongga-server --evolve-wait <manifest>`: std-only loop, supersede exit, hung-shape escalation, takeover gated on the owning window being alive and the phase reaching `committed` (withdrawing otherwise; a pre-phase handoff with an `ok` receipt and live pid bridges `ready`/`committed`), writes `served` and passes `GONGGA_EVOLVE_PHASE` to the successor (cd `server.cwd`, spawn old argv with `--parent-protocol` rewritten to the successor's `PROTOCOL_VERSION`; unix exec) |
| `evolve/status.rs` | `status` and `clean` (pid-only kills, server/parent guard, lease release, `artifacts`) |
| `evolve/os.rs` | alive / image / terminate / port probe / disk free, no shell per tick |
| `evolve/snapshot.rs` | the disposable home copy for the dry run: `ship`, `blobs`, `version` allowlist plus one SQLite backup step, on a thread the runtime does not own |

`main.rs` carries `--evolve-wait` and the hidden `--protocol-version` query; both
are in `supervise::answers_alone`, so the waiter gets no supervisor and the
protocol query starts no child. The command is in `writes_harness_state` and in
the whole-harness namespace guard; it is **not** in `OWN_CLOCK` any more, since
`stage` and `swap` answer a receipt before their work runs.

`stage`, `swap`, `status` and `clean` require a `root` argument: a directory in
the checkout (any depth; the first `Cargo.toml` above it is the root the
handover reads `.dev` under and builds). The checkout is stated by the caller,
never inferred from `origin.session().cwd()`: one server serves sessions in
different worktrees, so a session's cwd is no statement about which tree a
handover builds.

The staged binaries and manifest stay in `<root>/.dev/evolve-<stamp>/`; the
successor runs from that copy for its whole life, so the checkout named by
`root` must survive until the next evolve (`clean --artifacts` removes old
stamps).

The successor's stdout/stderr and the waiter's own `evolve:` lines append to
`<home>/server.log` -- the same file a client-started server writes
(`crates/client/src/server.rs::log_path`). A handover continues that server's
life, so the one log a reader knows must not stop at the old server's
`server stopped` (`docs/notes/server-supervise.md`). That file also holds the
proof that turns were resumed (`resuming turns left pending by the last run
resumed=N`, then `turn start session=...`); no message is sent to a resumed
session.

## The call answers before the work runs (2026-12-25)

`stage` and `swap` used to answer only when their work was done, and were
exempt from the harness's command clock to survive that. A build and a
snapshot of a 1.5 GB live home take minutes, and the snapshot could take
forever (below), so the call now answers a receipt naming the stamp and the
outcome is noticed to the calling session on the ordinary message branch
(`deliver_injected`, the same door a channel's end takes).

- What the arguments and the files decide is still the answer itself: the
  lease, a stage that is still building, the `evolve-current` pointer, the
  staged binaries, and the calling session (`stage`/`swap` refuse a call that
  names no session, as `subscribe` does: an outcome needs an addressee).
- The noticed outcome of a handover that cancels is written **before** the
  cancel with `continue_turn = false`: the old server is still the writer, the
  successor's resume reads the row, and no turn is started only to be cut.
- A UI-only handoff of a window that owned its server stops that server before
  the successor is ready, so the swap worker (a task inside the old server)
  dies with it. That handoff's outcome notice comes from the successor server
  instead, which settles the phase baton once it binds
  (`docs/notes/client-ui-evolve.md` §Settled belongs to the successor server).
- `status` and `clean` answer directly; neither builds nor waits.

## What the snapshot copies, and why it is small

`--dry-run` reads a home's `ship` checkout (`config/config.toml`, prompt templates,
`ship.toml`, skill `SESSION_CONFIG` packages and git blobs for migrator scripts), its
`version` stamp, and `gongga.db`. It also runs `Store::open` (which creates an empty
`pictures/` beside the database) and, on a home old enough for `9-to-10.py`, reads
legacy `result_blob` JSON files under `blobs/`. `migrate/` scripts are fetched from
`ship` and written into the copy itself.

So `snapshot::copy` copies **only** `NEEDED_DIRS = ["ship", "blobs"]`,
`NEEDED_FILES = ["version"]` and a one-step SQLite backup of `gongga.db`. Everything
else is never copied -- `.ptc-venvs` (20 GB, 250k files on one live home), `skill-set`,
`bin`, `cache`, `channels`, `outputs`, `pictures` image bytes, `archive.db` (1.3 GB),
`server.log`, locks, `server.key`/`server.http`. An allowlist rather than a blocklist
means a new home directory is excluded by default instead of silently adding minutes
and gigabytes to every handover. Copy order is the allowlist first and the database
last; the snapshot directory is removed once the dry run finishes.

## The snapshot is one step, on a thread the runtime does not own

Two defects from the 2026-12-25 incident:

- `Backup::run_to_completion(64 pages, 10 ms)` never finished. SQLite restarts
  a multi-step backup from page 0 whenever another connection modifies the
  source between steps, and the live home always has writers, so the copy
  livelocked (`.dev/...-check-home/gongga.db` crept at 1.17 GB, mtime moving,
  no dry-run log for >1000 s). `Backup::step(-1)` copies in one step under one
  read transaction and cannot be restarted; measured 6.3 s on the same live
  1.5 GB database. A busy/locked answer is a refusal, never a retry.
- The copy ran in `spawn_blocking`. `Runtime::drop` joins blocking tasks, so a
  server stopped while a paging copy was stuck never finished its teardown:
  the old worker stayed alive as a process after `main: dropping runtime`
  (hours), holding its name in `<home>/bin`. The copy now runs on a plain
  `std::thread`, awaited through a oneshot: the thread dies with the process,
  and the next swap removes the half-written directory. The dry-run child is
  `kill_on_drop(true)` so a stopped server does not leave it orphaned.

## Invariants (unchanged from DESIGN §10)

- dry-run on a SQLite-backup snapshot before any cancel; a refusal leaves the
  old server and the turn exactly as they were.
- waiter alive + fresh heartbeat before cancel; the proof waits on the child's
  own exit instead of a budget.
- a selected client/UI part is proved **ready** by its `ok` receipt naming a
  live pid at the staged protocol before any server cancel (the same meaning for
  same-protocol and cross-protocol handoffs; connection happens after the
  server swap); `request_evolve` owner is resolved down direct TUI-to-TUI
  successor children to the active leaf TUI, and the swap wait re-resolves it
  each round instead of pinning the first leaf.
- the phase baton (`requested`, `ready`, `committed`, `served`, `settled`,
  `failed`) is written atomically (temp + rename), steps are never erased, and
  `committed` is written immediately before the server cancel. The waiter takes
  the home only while the owning window is alive and the phase reached
  `committed` (or, for a pre-phase swap, an `ok` receipt with a live pid proves
  it); the successor server records `settled`, releases a lease that still names
  its stamp and notices the session once it binds. That is the outcome notice
  of a client/UI handoff whose server the window stopped: the swap worker died
  with the old server, so the successor server is what reports the handoff.
- a staged server speaking another wire protocol is refused for a server-only
  swap; select `client` or `ui` so the window's client moves with it. A
  client/UI-only swap whose staged protocol differs from the running server is
  always refused: the server is not replaced, so the new client could never
  speak to it.
- only the newest stage takes the home; the lease admits one handover at a
  time; a failed `stage` or a failed `swap` (before any server cancel) releases
  its own lease. `lease/pid` is the server pid that ran `stage`; liveness reads
  live waiter pids, terminal phase steps (`failed`/`settled`), manifest state and
  that server pid for a still-building stage, never `os::alive(server pid)` as
  proof a task is still running. `evolve clean` releases any lease that has no
  live current/server waiter once the stage has a manifest (or failed).
- no total wait deadline; the only escalated shape is port-free/pid-alive held
  past the grace (`GONGGA_EVOLVE_HUNG_GRACE`, default 60s, self-test seam).
- kills pid-only, image-guarded, supervisor-first, never a tree.
- the successor lands in `server.cwd`, carries the old argv including
  `--parent` with `--parent-protocol` set to its own `PROTOCOL_VERSION`, and
  does not inherit `GONGGA_SUPERVISED/SUPERVISOR/LAST_EXIT`.
- the waiter writes no `detached_jobs` row: an abandoned waiter is a pid file
  and a heartbeat, reaped by `clean`, never an adopted job.
- `stage`/`swap` answer a receipt before the work; the outcome is a notice to
  the calling session, and a handover's notice is written before its cancel.

## Verification

`scripts/evolve_selftest.sh` (rewritten for the native path): one real
temp-home server for the clean shapes (dead pid, the server's own pid, its
live supervisor, a superseded waiter), the waiter driven directly for the
image guard and the hung escalation, and one real `stage` + `swap` handover:
both answer a receipt, both outcomes are noticed to the calling session (the
swap's survives in the successor), old worker and supervisor gone,
`server.lock` naming a new pid whose `ExecutablePath` is the staged binary,
the command door answering again, the lease gone.
`scripts/server_dry_run_selftest.sh` now inlines the same snapshot instead of
calling the deleted copier.

First measured run: PASS · evolve · 70s · 29374807 (2026-12-24).

## Bootstrap

The first handover after this lands still uses the old skill once: the running
server predates the command. Every later handover is `evolve` with `verb: "stage"` and
`verb: "swap"` + `stamp`.

## 2026-12-25: why agents saw "cannot evolve"

Three independent causes, diagnosed against the live server:

1. **The client door dropped session-less bodies.** `cc86c3b5` ("the client
   watches only what it renders") added a client-side watch filter with
   `is_some_and`: a `Record` with `session: None` (an `evolve` request, a
   `server_stop`) failed the predicate and was discarded, while the server
   forwards it (`is_none_or`). Request accepted, row written, client never
   acts. Bisected with `scripts/client_ui_evolve_selftest.sh`: green at
   `ed9d22f7`, red at `cc86c3b5`. Fixed to mirror the server predicate.
2. **`events` hid session-less rows from every session shell.** The command
   applies the caller's `GONGGA_SESSION` as an implicit session filter, and
   `evolve`/`server_stop` rows belong to no session. Agents read an empty
   `events --kind evolve` as "the event log never advanced". The implicit
   caller filter now keeps session-less rows (`events_after` gained
   `include_unscoped`); an explicit `--session` still excludes them, as
   documented.
3. **`request_evolve` accepted owners that could never run.** A request
   naming a dead pid (after an agent killed the window) or a non-TUI process
   returned ok and was a silent no-op. It now refuses a dead owner and an
   owner whose image is not `gongga-tui[.exe]`. Later (2026-12-26) the same
   check gained `active_tui_owner`: a UI-handoff ancestor TUI is accepted and
   resolved to its live leaf TUI, because after a UI handoff the server's
   `--parent` is still the outer console supervisor while `client.lock` and
   `--parent` on the live client belong to the leaf.

Still open (design): evolve requests are one-shot broadcasts. `sync_session`
resends transcript rows but not event records, so a client that misses the
broadcast (redial, lag) never recovers the request. Replay on connect is not
implemented.
