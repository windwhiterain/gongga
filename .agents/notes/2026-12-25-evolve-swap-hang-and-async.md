# evolve swap hang (>1000 s), async question, client death (2026-12-25)

User asked three things in a row; first two not yet answered:
1. "evolve这么重的cmd为什么不是async?" — why a heavy cmd like evolve is synchronous.
2. "刚才evolve超过了1000s，我手动重启了" — swap took >1000 s and user restarted.
3. "我的client咋突然被杀了" — why their client died at 21:13:19 local.

## What was done / found

- I ran `evolve stage` (12:33:57Z → 20:37 local, 221 s, stamped 20261225-123357, parts
  server,client,ui, build 0161b53b) then `evolve swap 20261225-123357` in the then-live
  server worker 37744 (session 825 "evolve").
- swap stuck in `prove_on_snapshot` → `snapshot::copy` (`crates/server/src/evolve/snapshot.rs`):
  `rusqlite::backup::Backup::run_to_completion(64 pages/step, 10 ms pause)`. SQLite's
  backup API **restarts the copy from page 0 whenever the source db is modified by
  another connection between steps** (it is; gg db is live, 1.5 GB, busy sessions) →
  livelock, never finishes. Evidence: `.dev/evolve-20261225-123357-check-home/gongga.db`
  creeping at 1.17 GB, mtime moving; no `-dry-run.log`, no `-launch.*`; old worker 37744
  alive with 3 threads. Fix direction: one-step backup (`step(-1)`) or `VACUUM INTO`,
  not a paged loop with sleeps.
- 20:57:42 the user closed the old window (TUI 66008): old client 54676 sent
  `cancel(keep_alive=false)` → server_stop; `net: server stopped` logged. But worker
  37744 **stayed alive** because the in-flight swap's `spawn_blocking` copy never
  finished (and runtime drop waits on blocking tasks). Its `HomeLock` (server.lock)
  was already dropped, so a new server could start.
- 20:58:27 user opened a new window (TUI 36420 from powershell 57640) → client 68564 →
  supervisor 680 → worker 49660.
- ~21:00 I ran `evolve clean --artifacts`: lease kept (pid 37744 alive), 91 old artifact
  files removed.
- 21:11:35 I killed the leaked old tree: `taskkill //PID 59040 //F` (old supervisor),
  `taskkill //PID 37744 //F` (old worker) — verified command lines
  (`--home C:\Users\17124\.gongga --parent 66008`), both SUCCESS.
- 21:13:19.099Z server 49660: `signal: asked to stop … reason="the process this server
  follows (pid 36420) ended"` → server stopped, turns interrupted (session 825 turn
  interrupted steps=45; 858/862/… also). Handoff "resume" came, then user asked
  "我的client咋突然被杀了".
  - New TUI 56120 (21:13:23, same powershell 57640) → client 66400 → supervisor 68936 →
    worker 64920 (server.lock=64920, client.lock=66400).
- Investigated the client death: searched all sessions' messages 21:01–21:13 for
  taskkill/Stop-Process/gongga-client/gongga-tui → only my own kill at 21:11:35.
  No Windows Application event-log entries for gongga. `~/.gongga-client/client.log`
  last written 20:58 (old lines: "磁盘空间不足 (os error 112)" many times; two
  "another gongga client is already using this home" errors from pids 70840/16652; a
  last warning `gongga-server … 拒绝访问 (os error 5)`). TUI exits when its child
  client process ends (`crates/tui/src/pipe.rs`: reads client stdout, `process.wait()`).
  **Unresolved: what ended TUI 36420 / client 68564 at 21:13:19** (~104 s after my
  kill of 37744/59040). Candidates to check next: job-object closure of the killed old
  worker (tools::job `arm/hold_served`), whether the client died first or the TUI,
  console/ctrl event, or another process.
- Cleanup done just now: `evolve clean --artifacts` → "lease … abandoned; released";
  removed `.dev/evolve-20261225-123357*`, `.dev/evolve-current`, `.dev/evolve-lease`.
  Disk freed (34G free).

## State

- main HEAD `db5ab383` (other sessions' work on top of 38d8b8e2/56f45b86);
  main has WIP `M AGENTS.md`, `?? crates/desktop/~/` (NOT mine — leave).
- Live tree now: TUI 56120 → client 66400 → supervisor 68936 → worker 64920; relay
  66848; server.lock 64920; client.lock 66400.
- My previous work is all merged: b0744798 (evolve cmd), 97760688 (client-door
  is_none_or fix, events implicit session keeps session-less rows, request_evolve
  refuses dead/non-TUI owners), 326d1fa0 (cmd JSON wording), 77f42693 (hardlink pitfall).
- `scripts/evolve_selftest.sh` & `client_ui_evolve_selftest.sh` were PASS at 97760688.

## Next actions (for continuation)

1. Answer the user: (a) why the swap exceeded 1000 s (snapshot backup restart livelock,
   see above); (b) why evolve is sync today (synchronous command in `OWN_CLOCK`,
   written so the refusal is the answer before anything changes) and propose making it
   async: `evolve stage/swap` answer a receipt and do the work in a spawned task,
   outcomes via event/notice (`deliver_injected`, `{"notice":"finished"}` exists in
   docs but not code), drop `evolve` from OWN_CLOCK; (c) report the client-death
   investigation status (unresolved).
2. Fixes to make in a feature worktree (not yet done):
   - `evolve/snapshot.rs`: replace the 64-page/10 ms `run_to_completion` loop with a
     single-step backup (`Backup::step(-1)`) or `VACUUM INTO` so a live writer cannot
     livelock it (also much faster on 1.5 GB).
   - Make stage/swap async and/or bound; ensure the in-flight snapshot copy cannot
     hold the old server's runtime alive forever after a stop.
   - Investigate what killed TUI 36420/client 68564 at 21:13:19.
3. Re-run gates + selftests after the change; merge; delete worktree/branch.
