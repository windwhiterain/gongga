# Handoff state after UI/input recovery (2027-01-02, session `perf`)

## Current status (user confirmed UI normal)
User confirmed "现在UI正常了" and invoked handoff. All work from this continuation
is merged into `main` and live. Main checkout `C:\resource\gongga` is clean at
`f206d2c0` (plus any commits after it), branch `main`, origin
`git@github.com:windwhiterain/gongga.git` (not gongga-ship). Local main is ahead of
`origin/main` by 30 commits and **not pushed** (user has not asked to push).

## Merged & live commits from this continuation
1. `cc29bbe1` (feature `9a647018`): socket `SO_RCVBUF`/`SO_SNDBUF` sizing via socket2,
   ARQ batch drain, one PipeSink per burst, Document/Relabel coalescing, stdout/stdin
   pipe batching, replica `PendingRow` batch commit + trigger-safe writes, sticky
   batch writes, server outline JSON parse outside store lock.
2. `bb7b69b4` (merge `e932a195`): B1(1) streaming Assistant `Document` paint cadence
   (`DOC_PAINT_INTERVAL = 50 ms`, first & `done` immediate, timer in `PipeFrontend::next_event`
   between sink lifetimes on `out` queue). Real-process A/B: Document frames 144 -> 18,
   window pipe bytes ~5.49 MB -> ~0.93 MB, final `rows` identical.
3. `3fa34e33` (merge `e1cc13ea`): B2(1) `ContentCommands` lock decoupling —
   `route()` clones `Arc` route map under short std `RwLock` read; `commands()` runs
   serialize on separate `refresh` mutex, discovery/cache IO outside `state` lock,
   catalog+routes built from same `manifests` in `install` before releasing `refresh`.
   Offline A/B (`lock_ab.py`): ~575 ms uncached Python discovery during `update_skills`
   had `ls_outline` HTTP p50 RTT 556.9 ms (8 calls) on old server vs 12.6 ms (196 calls)
   on new server.
4. `00688425` (merge `f206d2c0`): input row drain fix — `announce_transcript` calls
   `drain_waiting_rows` after advancing `held.hi`; external `show_row` calls go through
   `show_row_and_drain` (non-recursive). Fixed user input rows getting permanently
   parked in `waiting_rows` (client emitted only 1/12 user Lines before, 12/12 after).

## Live processes and worktrees (DO NOT DELETE THESE)
Live stamp `20270102-125929` (parts server,client,ui, phase `settled`, `noticed: true`)
root = **`C:\resource\gongga\.worktrees\evolve-input-fix`** — MUST KEEP:
- server: lock pid 17884 (parent supervisor 20588), from
  `.worktrees/evolve-input-fix/.dev/evolve-20270102-125929/gongga-server.exe`.
- active leaf TUI: pid 12416, from same stamp `gongga-tui.exe`; parent supervisor TUI
  12656 is from `.worktrees/evolve-ui-latency/.dev/evolve-20270102-113648/gongga-tui.exe`
  -> **`C:\resource\gongga\.worktrees\evolve-ui-latency` must also be kept** while
  supervisor 12656 lives. Outer console supervisor TUI 25520 runs from main
  `target/debug` (never build in main checkout).
- active client: pid 24584 (`~/.gongga-client/client.lock` = 24584), from stamp `125929`.
- Post-handover log check: 0 panics, 0 ERROR, 0 `client is not reading`; server resumed
  pending turns (`resumed=2`).
- Server protocol 14; wire schema unchanged. B2(1) server fix is LIVE now (part of `f206d2c0`).

Already cleaned worktrees: `evolve-b2-server`, `evolve-b1-client`, `debug-input`,
`perf-b1-doc-cadence`, `perf-b2-command-catalog`, `fix-input-drain`. Old B2 server-only
staged stamp `20270102-122120` was cleaned via `evolve clean` (never swapped).

## Verification records (gitignored `.dev/verify/`, in main checkout)
- `.dev/verify/cc29bbe1-post-evolve.json`
- `.dev/verify/bb7b69b4-b1-doc-cadence.json` and `.dev/verify/b1-doc-cadence/` (probe + A/B logs)
- `.dev/verify/3fa34e33-b2-command-catalog.json` and `.dev/verify/b2-command-catalog/` (`lock_ab.py` + report)
- `.dev/verify/00688425-input-drain.json`
- Notes: `.agents/notes/2027-01-01-ui-latency.md`, `2027-01-02-b1-doc-cadence.md`,
  `2027-01-02-b2-command-catalog.md`, `2027-01-02-input-drain.md`.

## Remaining work / next steps if user continues (NOT started)
1. Read-only live post-check of B2(1) and full-stack latency: parse `server.log` after
   handover (`>= 2027-01-02T13:01:50Z`) for `command ran` `took` distribution of
   `ls_outline` / `get_trajectory` (were 70–77 ms spikes before) and `waited`, plus an
   isolated `--client-home` pipe RTT probe against live UDP `127.0.0.1:9700` (read key
   from `<live home>/server.key`, pass `--client_only`, never write live home).
2. Optional cleanup once old supervisor exits: old stamp `125340` in `evolve-input-fix`
   no longer runs; `evolve clean --artifacts` on roots only after confirming no running
   process path uses a stamp (`ExecutablePath` check). Never delete `evolve-input-fix`
   or `evolve-ui-latency` while processes run from them.
3. Discuss before bigger work: B2(2) store/RO connection or `replay_transcript` outside
   store lock is RISKY because of `bus.as_of` snapshot causality (writer commits DB row
   before publishing to bus; mentor warned RO connection could read rows published after
   cursor). B3 (ARQ RPC priority / Tokio hop reduction) also untouched and undecided.
   Main push to origin not done (30 local commits unpushed).

## Environment / tooling gotchas learned this session
- Pass clean env to bash scripts: prepend `C:\SoftWare\git\Git\usr\bin` and `...\bin` to
  PATH (Windows `find`/`sort` otherwise break `python_check.sh`) and **do NOT set
  `MSYS_NO_PATHCONV=1`** (it turns `/c/...` paths into invalid literal paths for
  `uv.exe` and `git.exe`).
- Initialize `ship`/`gongga-agents` in fresh worktrees from LOCAL clones
  (`git clone --no-hardlinks C:/resource/gongga/ship <wt>/ship` + checkout gitlink sha;
  github submodule URL fetch hangs/fails `early EOF`; partial `.git` gitfiles break
  `git submodule update` unless dir removed with read-only `onerror` chmod).
- `exec` custom `id`s occasionally return "no channel" or return early when a channel
  completion notice injects into session; running script files via default
  `python/default` channel or detached Python drivers writing a results JSON works
  reliably.
- `catalog_refresh_selftest.sh` has an inherent race: local git fetch can land
  `reviewer` ~120 ms before client connects (`INITIAL=True` fail); clean re-run passes
  (`INITIAL=False LANDED=True FINAL=True UPDATE=True`).
