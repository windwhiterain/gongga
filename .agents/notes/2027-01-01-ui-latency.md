# UI / client-server latency investigation (session `perf`, 2027-01-01)

## Observed evidence (live home, read-only; probes used isolated client homes)

- Live `gongga.db` 1.54 GB, single global `Store` `Arc<Mutex<Connection>>`.
- HTTP `/cmd` vs pipe client over UDP for the same read-only `get_trajectory` on `agent-security-research`:
  - range `1:2`: HTTP p50 1.6 ms vs pipe+UDP ~52 ms (first broken probe reader); clean `os.read` probe:
    `/ls_outline` (99 B answer) pipe+UDP p50 13.34 ms (max 151 ms), HTTP p50 ~0.36 ms.
  - `range 1:80`: HTTP p50 19 ms, pure Python ARQ (w=64, rcvbuf 4MB) p50 19.2 ms, pipe+UDP p50 162 ms.
- Pure Python ARQ on loopback `ls_outline`: p50 0.61 ms -> raw UDP + ARQ itself is sub-millisecond.
- OS UDP default `SO_RCVBUF` on this Windows host = 65,536 bytes. Burst of 64 x 8000 B datagrams
  delivered only 9 of 64 to a socket whose owner had not drained it yet (kernel queue holds ~9 such
  datagrams). Gongga loopback uses `mtu = 8192`, `window = 64` (~525 KB in flight) with no socket
  buffer sizing -> kernel drops + ARQ retransmit + strict in-order head-of-line stalls.
- Real client pipe duplicates command answers: `Stream` carries full label in `prefix`, then `Relabel`
  carries the identical full label in `tag` (e.g. 18,387 B and 18,342 B lines for one answer).
- `runtime::run` claims one sink per burst (`BURST=64`) but calls `ui.sink()` anew per message, so
  `PipeSink` flushes every delta separately. `PipeFrontend::answer` re-parses and re-sends the whole
  document for every Assistant delta (O(N^2) bytes and CPU); TUI ignores `Stream` for Assistant anyway.
- Client replica (`state.db`, WAL `synchronous=FULL`):
  - `store_row` runs per chunk and per fill row: SELECT session + JSON Value + `DELETE` (autocommit #1)
    + `INSERT OR REPLACE` (autocommit #2).
  - Server `schema_triggers.sql` (`context_cut_tail_only`) is installed on the replica:
    explicit `DELETE` of a row below current MAX(index) aborts; `remove_session` deleting all rows
    aborts on the first non-tail row. Verified in sqlite3: `INSERT OR REPLACE` alone is NOT enough
    because `messages` PK is `id` autoincrement and `(session_id, [index])` is a non-unique index
    (`REPLACE` inserted a 4th row). Safe trigger-preserving path: insert missing rows without a prior
    DELETE, replace only the current max-index row, and delete a session's rows in DESC index order.
  - Replica `agent-animation/fur` held max index 1028 vs live server max 816; its `state.db` had zero
    row writes after 10:00:40 while live events failed trigger DELETEs and errors were discarded (`let _`).
- Server `outline_nodes` parses all `turn_end` JSON payloads while still holding the global store mutex.

## Plan (keep SPEC and existing safety/durability invariants)

1. Protocol ARQ: size OS `SO_RCVBUF`/`SO_SNDBUF` from window * MTU headroom via `socket2` (already in lock);
   drain `inbox` / `out_rx` batches per `select!` pass instead of one frame per pass.
2. Client pipe & runtime: one sink across a wire burst; adjacent identical-key `Document` coalescing in
   `WireSink`; drop redundant `Relabel` right after a terminal empty-text `Stream` with identical tag/kind;
   skip Assistant `Stream` on pipe when `Document` is emitted (TUI already ignores Assistant `Stream`);
   batch stdout frames into one write+flush per writer wakeup (bounded by `BURST_BYTES` per write buffer,
   never dropping queued frames).
3. Client replica writes: queue row writes on `Client` and flush them once per runtime loop step inside
   one transaction (`Store::upsert_rows`), insert new rows without a prior `DELETE`, replace only tail rows
   in place via `INSERT OR REPLACE` (verified safe under triggers), fix `remove_session` to delete in
   descending index order inside one transaction, and heal stale `sessions` name-to-id mapping in
   `upsert_session`. Keep all server tables and triggers intact.
4. Server `outline_nodes`: release global store mutex before JSON payload parsing; `prepare_cached` for
   outline queries.

## Results (verified)

- Pipe+UDP benchmark against unchanged live server (`probe_pipe_raw.py` with `os.read`
  chunk reader, isolated `--client-home`, old vs new worktree client; both exit=0):
  - `/ls_outline` p50 10.71 -> 9.28 ms, p90 15.09 -> 11.41 ms.
  - `get_trajectory` `1:25` p50 57.34 -> 36.05 ms; `1:50` p50 91.00 -> 61.97 ms and
    p90 260.40 -> 70.04 ms; `1:80` p50 134.36 -> 98.96 ms.
- Replica real-process probe (exit=0): 40-row `Room` fill wrote 40 rows to isolated
  `state.db`, 0 duplicate `(session_id, [index])` groups, 0 replica error logs; DESC
  session delete removed all 40 rows under server triggers.
- Gates with real exit codes 0: `cargo build`, `cargo fmt --check`, `comments-check`,
  `test-layout-check`, `submodule_clean_check.sh`, `git_check.sh`,
  `server_dry_run_selftest.sh` (after initializing worktree submodules),
  `skill_contract.sh`, `python_check.sh` (with GNU `/usr/bin` ahead of Windows find/sort),
  `migrate_chain_check.sh`, `cargo test -p gongga-protocol -p gongga-client`,
  `cargo test -p gongga-server outline`, `cargo test -p gongga-server store`, L3
  `client_input_selftest.sh`, `client_copy_selftest.sh`, `outline_selftest.sh`.
- Not run: `handoff_selftest.sh` (schema/handoff untouched), `ship.sh --check` network
  part (ship content untouched; pre-commit local check runs). Live `evolve` not run
  (awaiting explicit user decision).

## Deferred (discuss after this lands)

- Streaming `Document` still re-parses full accumulated text per loop batch (O(N^2)
  over a whole answer): coalesce Document build/parse to paint cadence or delta rows.
- Server global `Store` mutex + `dispatch` `declared.route()` mutex contention with
  `commands()` holding the mutex across fingerprint/discovery; read-only DB pool /
  `spawn_blocking` vs consistent snapshot `bus.as_of` ordering.
- Cross-task Tokio hop overhead (~7 ms residual on tiny pipe command roundtrip vs
  0.61 ms single-loop Python ARQ) and strict event/RPC sharing of one ordered stream.
