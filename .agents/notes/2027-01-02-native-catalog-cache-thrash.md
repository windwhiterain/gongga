# Native command catalog cache thrash: root cause and design decision (2027-01-02, session `perf`)

## User's design verdict
User rejected the minimal two-key patch and asked for the most essential, lowest-maintenance-mental-load design (`按照最本质的，最省后续维护心智负担的方法`). Recorded design: one native catalog, no `remotes` axis, one generation cache type.

## Root cause (proven by staged probe builds on disposable homes, commit base `f60ff246` / repro at `1fc556c1` era)
- Post-B2(1) live server still had periodic `ls_outline`/`get_trajectory` `took` spikes of 69–163 ms (up to 265 ms under probe load) where the next command on that connection had `waited` equal to the previous command's `took` and ran in <1 ms. B2(1) (`ContentCommands` lock decoupling) was live and working; those spikes were unrelated to `declared.route()`.
- Segmented `run_now` timing: 52/52 slow commands had all of `took` inside `server_catalog_static()` -> `native_cache` (`nat_ms` 140.7–160.7 of `took` 141.0–163.1 ms); resolve/coerce/route/handler/outside all <4 ms.
- `native_cache` cached a single `Built { generation, remotes, rows }` slot. `server_catalog_static()` called it with `&[]`; `server_catalog(&d.sessions.remote_names())` (called by `Dispatch::catalog()` for non-native commands/tools and by `set_session`/`new_session`) called it with 4 configured remote names. `remotes_n` alternated 4/0 while `generation` stayed 1, producing 96 misses in 133 calls; each rebuild took 39–95 ms synchronously under the `native_cache` mutex, with queued lock waits up to 163 ms.
- Why each rebuild cost ~73 ms: `session_config::declare_config` calls `extensions::Registry::load()`, which re-reads and re-parses every package skill's `schema.json` from disk without stamp caching.
- Why `remotes` was a key at all: before `454f542cc` (2026-11-22), `session_config::schema` built a `remote` field's completion values from `remotes`. `454f542cc` switched to machine-in-path (`remote://name/...`) and left `let _ = remotes;` plus stale comments saying `set_session`/`new_session` embed the remote roster. On 2026-12-25 `1cb4625ec` added `native_cache(remotes)` trusting that parameter and stale comment, merging the former `OnceLock` static (`server_catalog_static`) and uncached `server_catalog(remotes)` into one `remotes`-keyed slot.

## Fix (`perf/native-catalog` branch)
- Removed dead `remotes` parameter from `session_config::schema` and `declare_config`; deleted `server_catalog`, `server_catalog_static`, `native_cache` and `build_server_catalog`.
- Added one `native_catalog()` returning `Arc<Vec<CommandSpec>>` backed by a small generic `GenerationCache<T>` (`RwLock<Option<(u64, Arc<T>)>>`, read-lock hit, double-checked write rebuild on `skill_commands::generation()` only). `published_rows()` uses a second instance of the same type instead of a duplicated `Built` struct.
- Updated stale rustdoc/comments and `docs/notes/server-commands.md`; adapted existing `schema(&[])` test call to `schema()`. No new tests written, `SPEC.md` untouched.

## Real-process A/B (`.dev/verify/c11e7b55-native-catalog-ab.json` in main checkout)
4 legs (base `1fc556c1`, new `c11e7b55`, base2, new2), 30 s steady windows, identical client binary built from protocol-15 `1fc556c1` (a staged protocol-14 client from live stamp `125929` is rejected by protocol-15 test servers — do not reuse it for current-main disposable servers):
- 8 streaming fake-LLM sessions + 2 `exec` HTTP workers spawning real relay/bash channels (~50–64 channels per window, `exec` ok=1.0) + `set_session` churn + pipe and HTTP readers on `ls_outline`/`get_trajectory`.
- Pipe `ls_outline` `took` max: base 169.44 / 159.01 ms (>30 ms: 14 / 7) vs new 7.59 / 7.51 ms (>30 ms: 0).
- Pipe `get_trajectory` `took` p90 / max: base 92.46 / 223.24 ms and 114.63 / 190.58 ms vs new 4.52 / 7.46 ms and 4.65 / 9.25 ms (0 >30 ms both new legs).
- Pipe `waited` max: base 337.23 / 301.30 ms vs new 19.35 / 14.13 ms. HTTP `ls_outline` RTT p50/p90: base 18.51/151.46 and 29.84/150.30 ms vs new 5.31/20.21 and 5.35/20.77 ms.

## Gates (all real exit 0)
`cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`, `submodule_clean_check.sh`, `git_check.sh`, `migrate_chain_check.sh`, `server_dry_run_selftest.sh`, `skill_contract.sh`, `python_check.sh`, `ship.sh --check` (network included), `cargo test -p gongga-server command|session_config|tools::`, and L3 `cmd_selftest.sh`, `outline_selftest.sh`, `skill_call_selftest.sh`, `catalog_refresh_selftest.sh`.
Not run: `handoff_selftest.sh` (DB schema and handoff untouched). Local `main` not pushed (user has not asked); live `evolve` not run (awaiting user decision).
