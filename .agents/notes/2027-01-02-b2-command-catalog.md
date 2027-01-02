# B2(1): ContentCommands route/catalog lock decoupling (2027-01-02, session `perf`)

Branch `perf/b2-command-catalog` at base `e932a195`.

## Why
Live server on `cc29bbe1` still showed `command ran` `took` spikes of 70–77 ms for
native `ls_outline` and `get_trajectory` (occasionally 179 ms for `get_trajectory`).
Every `run_now` (native and non-native alike) calls `d.declared.route(name)`, which
used to take `self.state.lock().await` on `ContentCommands`. Meanwhile
`ContentCommands::commands()` (greeting `offered_catalog`, `refresh_catalog`,
`refresh_config` which calls `offered_catalog` twice, provider republish) held that
same `state` lock across `fingerprint()` file metadata reads, `cached()`/`write_cache()`
file IO, `discover().await` Python `uv run` subprocesses, and `publish` (`spec_of`
schema/type construction for every manifest).

## Change (`crates/server/src/content_commands.rs`, doc `docs/notes/server-content-commands.md`)
- `state` is now `std::sync::Mutex<State>` never held across an `.await`; `routes`
  removed from `State` and kept in `routes: std::sync::RwLock<Arc<HashMap<String, Route>>>`.
- `refresh: tokio::sync::Mutex<()>` serializes `commands()` calls only (single-flight
  discovery, last-completed publish wins). `route()` never touches `refresh` or `state`:
  it clones the `Arc` route map under a brief `RwLock` read and looks up lock-free.
- `fingerprint`, `cached`/`write_cache` IO, and `discover().await` all run with no
  `state` lock held. `install` builds catalog rows and `routes` together from one
  `manifests` slice while `refresh` is still held, swaps `routes` `Arc`, then calls
  `publish_arguments` before releasing `refresh` — preserving the invariant that
  a `commands()` result and `route()` routes come from one publication.

## Real-process lock-contention A/B (`.dev/lock_ab.py`, report `.dev/lock-ab-report.json`, exit 0)
Disposable server per label, scratch local `ship` clone, fake roster (`port 1`, no LLM
turns), uncached discovery forced by advancing `__init__.py` mtimes of skills `file`
and `ptc` and calling HTTP `update_skills` in a background thread while main thread
hammers HTTP `ls_outline`. Old server = staged `cc29bbe1` from `.dev/evolve-20270102-113648`;
new server = this worktree `target/debug/gongga-server.exe`.

- `update_skills` wall time: old 554–601 ms, new 568–583 ms — same real Python discovery.
- `ls_outline` completed during those windows: **old 8 calls, RTT p50 556.9 ms, p90 584.5 ms**
  (blocked behind discovery) vs **new 196 calls, RTT p50 12.6 ms, p90 25.0 ms**
  (idle baseline p50 old 14.2 ms / new 15.2 ms).
- Both: 0 incorrect `ls_outline` answers during refresh; `write {}` still answered
  cleanly with `write is missing required argument(s): path, content`.

## Gates / tests (clean env: Git `usr/bin` first in PATH, no `MSYS_NO_PATHCONV`)
- All exit 0: `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `submodule_clean_check.sh`, `git_check.sh`, `server_dry_run_selftest.sh`,
  `skill_contract.sh`, `python_check.sh`, `migrate_chain_check.sh`,
  `cargo test -p gongga-server command`, `cargo test -p gongga-server catalog`,
  `skill_call_selftest.sh`, `catalog_refresh_selftest.sh`.
- Note: `catalog_refresh_selftest.sh` failed once with `INITIAL=True` (script's own
  race: local git fetch landed `reviewer` ~120 ms before client connected, proven by
  server log timeline; unrelated to routing lock). Clean re-run `--keep` exited 0 with
  `INITIAL=False LANDED=True FINAL=True UPDATE=True` (its leftover dir cleaned after).

Not run: `handoff_selftest.sh` (session schema/handoff untouched), `ship.sh --check`
network part (ship content untouched; pre-commit local check runs).
