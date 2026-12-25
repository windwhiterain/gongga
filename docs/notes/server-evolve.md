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
  server itself sits in no channel job: `swap` spawns the waiter detached
  directly, with its own group and **no job armed** (`evolve/swap.rs`).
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
  API (the `backup` feature) plus the tree without runtime claim files,
  symlinks re-made as links.

## Module map

| file | what it owns |
| --- | --- |
| `evolve.rs` | `Run` paths, `Manifest` (key=value, bash-era compatible), `Parts`, lease, `evolve-current`, root walk, stamp, `same_as_server`, verb dispatch |
| `evolve/stage.rs` | lease → `mbx build` → `migrate_chain_check` → copy four binaries → build id → own facts → owner validation → manifest + pointer |
| `evolve/swap.rs` | current/lease checks → snapshot + `--dry-run` → detached waiter spawn → pid/beat proof (no total deadline; child exit is the refusal) → `request_evolve` in-process → `cancel(keep_alive)` in-process |
| `evolve/waiter.rs` | `gongga-server --evolve-wait <manifest>`: std-only loop, supersede exit, hung-shape escalation, takeover (cd `server.cwd`, spawn old argv; unix exec) |
| `evolve/status.rs` | `status` and `clean` (pid-only kills, server/parent guard, lease release, `artifacts`) |
| `evolve/os.rs` | alive / image / terminate / port probe / disk free, no shell per tick |
| `evolve/snapshot.rs` | the disposable home copy for the dry run |

`main.rs` carries `--evolve-wait`; `supervise::answers_alone` includes it, so
the waiter gets no supervisor. The command is in `OWN_CLOCK` (a build and a
handover answer on their own clock, not the 120s harness-bug guard), in
`writes_harness_state`, and in the whole-harness namespace guard.

## Invariants (unchanged from DESIGN §10)

- dry-run on a SQLite-backup snapshot before any cancel; a refusal leaves the
  old server and the turn exactly as they were.
- waiter alive + fresh heartbeat before cancel; the proof waits on the child's
  own exit instead of a budget.
- only the newest stage takes the home; the lease admits one handover at a
  time; a failed stage releases it.
- no total wait deadline; the only escalated shape is port-free/pid-alive held
  past the grace (`GONGGA_EVOLVE_HUNG_GRACE`, default 60s, self-test seam).
- kills pid-only, image-guarded, supervisor-first, never a tree.
- the successor lands in `server.cwd`, carries the old argv including
  `--parent`, and does not inherit `GONGGA_SUPERVISED/SUPERVISOR/LAST_EXIT`.
- the waiter writes no `detached_jobs` row: an abandoned waiter is a pid file
  and a heartbeat, reaped by `clean`, never an adopted job.

## Verification

`scripts/evolve_selftest.sh` (rewritten for the native path): one real
temp-home server for the clean shapes (dead pid, the server's own pid, its
live supervisor, a superseded waiter), the waiter driven directly for the
image guard and the hung escalation, and one real `stage` + `swap` handover:
old worker and supervisor gone, `server.lock` naming a new pid whose
`ExecutablePath` is the staged binary, the command door answering again, the
lease gone. `scripts/server_dry_run_selftest.sh` now inlines the same snapshot
instead of calling the deleted copier.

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
   owner whose image is not `gongga-tui[.exe]`.

Still open (design): evolve requests are one-shot broadcasts. `sync_session`
resends transcript rows but not event records, so a client that misses the
broadcast (redial, lag) never recovers the request. Replay on connect is not
implemented.
