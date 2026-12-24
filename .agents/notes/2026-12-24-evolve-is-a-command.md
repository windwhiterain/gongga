# evolve is a native server command (2026-12-24)

User verdict: option **A** — fully native, not a cmd wrapping the bash skill.
`launch` folds into `swap`; the skill becomes thin documentation of the cmd;
`scripts/evolve_selftest.sh` is rewritten against the native waiter (permission
granted with A).

## What changed

- `crates/server/src/evolve.rs` + `evolve/{os,snapshot,stage,swap,status,waiter}.rs`:
  the `evolve` command (`stage | swap | status | clean`), in `OWN_CLOCK`,
  `writes_harness_state`, and the whole-harness namespace guard.
- The waiting successor is `gongga-server --evolve-wait <manifest>`: std-only,
  no runtime/lock/bind/supervisor (`answers_alone`), polls liveness by handle
  and the port by probe-bind (no `tasklist`/`netstat` per tick), keeps the
  hung-shape escalation (image guard, supervisor-first, pid-only, no total
  deadline), then spawns the staged exe with the old argv (unix: exec).
- `swap` spawns the waiter itself, detached, no job armed: the server sits in
  no channel job, so the bash skill's relay-channel laundering is gone. Proof
  of the waiter has no total deadline — either it beats or the child exits.
- Old-server facts come from the server process itself (argv/pid/home/bind),
  never CIM CommandLine parsing. `copy_home.py` → `evolve/snapshot.rs`
  (rusqlite `backup` feature added).
- Manifest/lease/current-pointer file names are unchanged, so `clean` reaps
  bash-era artifacts too.

## State

- Complete and verified: every gate green (see `.dev/verify/29374807-evolve.json`).
- `scripts/evolve_selftest.sh` rewritten: clean shapes on a real temp-home
  server's pid chain, waiter driven directly for the image guard and hung
  escalation, one real stage+swap handover. PASS · evolve · 70s.
- `scripts/client_ui_evolve_selftest.sh` unchanged and PASS.
- Skill reduced to the cmd's contract; evolve.sh/copy_home.py deleted;
  DESIGN §10/§11, docs/notes and the dry-run selftest synced.
- Worktree submodules initialized; community clone fast-forwarded for its
  uv.lock (environment, not a source change).

## Invariants kept (DESIGN §10)

- dry-run on a SQLite-backup snapshot before any cancel;
- waiter alive + fresh heartbeat before cancel; cancel keeps the turn;
- only the newest stage takes the home; lease = one handover at a time;
- no total wait deadline; hung shape = alive && port-free past grace only;
- kills pid-only, image-guarded, supervisor-first, never /T;
- successor lands in `server.cwd`, carries the old argv incl. --parent,
  and does not inherit GONGGA_SUPERVISED/SUPERVISOR/LAST_EXIT.