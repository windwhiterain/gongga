# update_ship must fetch on every call — fix record

Session `ptc`, 2026-12-23. Branch `fix/ship-update` (from main edf96360) in the ptc
worktree. User verdict: "update必须能update啊".

## The bug

SPEC `## Filesystem Refresh` (SPEC.md:458-473): "content arrives when `update_ship`
is called"; invariant: filesystem-derived state refreshes only by an explicit
`update_xxx` cmd. `ship.rs`'s `start_fetch` kept "one round trip per process": a
second `update_ship` in the same process settled the checkout it already had.
Observed live: update_ship answered "content settled at 8362282d; catalog unchanged"
while origin/main had moved to 68f13a0. `agents::refresh` already syncs per call —
only ship had the one-shot fetch. AGENTS.md's "hourly fetch" claim contradicts SPEC
("There is no periodic remote fetch") — stale documentation, reported, not edited.

## The fix

`crates/server/src/ship.rs`: FETCH + FETCHED replaced by one `Mutex<Fetch>` state
machine — `Idle`, `Running(receiver)`, `Done(answer)`.

- Invariant: one round trip at a time, shared. `fetched()` holds the lock across the
  recv, so a second caller blocks and then reads the same answer instead of starting
  a second round trip for one update.
- Invariant: a finished fetch never blocks the next update. `start_fetch` returns
  early only while `Running`; `Idle` and `Done` both start a fresh fetch.
- `fetched()` returns `Result<Sync, String>` by value; `update()` drops its `.clone()`.
- No panic paths: recv failure and spawn failure become `Done(Err(...))`; mutex
  poisoning recovers via `into_inner`, the codebase's convention.

`docs/notes/server-ship.md` synced: every call fetches again; callers share an
in-flight fetch. No protocol bump: build-side behavior moving toward the existing
content contract; content unchanged.

## Selftest repair + new scenario

The committed `scripts/ship_selftest.sh` scratch declaration lacked `ptc` (required
since protocol 38): every scratch server died at TOML parse ("missing field ptc"),
so 9 assertions failed (FAIL 9 · 741s · edf96360) — a stale fixture, not a regression
from this fix; the fetch code never ran on a live server in that run.

- `seed_content` copies the reference ptc project; `content_commit` declares
  `ptc = "ptc"`.
- New scenario "update_ship fetches again within one server lifetime": start on D,
  push E to the scratch remote while the server lives, POST /cmd `update_ship`
  through the HTTP door (curl --max-time 60), assert ok + the settled commit sha +
  marker E + installed HEAD == E, all on one pid.

## Gates

- cargo build exit 0 (12.97s); cargo fmt --check green after cargo fmt.
- comments-check --config comments-check.toml: 0 violations.
- test-layout-check --config test-layout.toml: 0 violations.
- ship_selftest.sh: **PASS · 173s · ship-protocol · edf96360** (third run; first run
  FAIL 9 was the stale ptc-less fixture, second FAIL 1 was the assertion grepping the
  full sha where the message carries 10 chars). Decisive lines: `update_ship:
  {"ok":true,"message":"content settled at 51cb9575c3; ..."}` on a server that started
  on D, then marker E and installed HEAD == E on the same pid.
- skill_contract 0, submodule_clean_check 0, git_check 0, ship.sh --check 0
  (mirrors at f131ecf, the other session's .gitignore chore on top of c7a971d).

## Disposition

User verdict "别合并": no merge to main. The fix stays on `fix/ship-update`; the PTC
docs stay on `feature/ptc`; the main checkout is left alone (its ship mirror was
already at f131ecf). The live server picks the fix up at its next evolve from main
once these branches land there by the user's own hand.

## Branch layout note

The session's PTC notes live on `feature/ptc` (main + 4 docs commits); this fix is on
`fix/ship-update` (main + fix). Both merge to main when the main checkout is free of
the other session's staged WIP. This file is separate from the ptc note so the two
branches share no file.