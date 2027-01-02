# Home-version-only migration remediation

Date: 2026-12-02  
Session: `speed`  
Worktree: `.worktrees/server-startup-migrations`  
Branch: `fix/home-version-migrations`

## User verdict

- The only migration version is `<home>/version`.
- The existing migrator is responsible for migrating the home.
- `PRAGMA user_version`, `STORE_SCHEMA_VERSION`, and Rust historical repair logic must be removed.
- `protocol` remains the external compatibility boundary, not the home migration version.
- The previous addition of the user-version gate and schema revision was not approved; do not describe its removal as a refactor.

## Current state

- Branch `fix/home-version-migrations` was created from current main at `56384121`.
- The Rust remediation, documentation update, and content migrator are implemented.
- Content commit `1304338` is on the local content `main`; protocol remains 19.
- `scripts/ship.sh --check` reported "NOT PUBLISHED" on 2026-12-02 18:20: content commit `1304338` was local only, so the real home (version 9) could not find `migrate/9-to-10.py` and its server exited at start. `scripts/ship.sh` then pushed `45214c2..1304338` to `origin/main`; protocol remains 19.
- The real home (`~/.gongga`) was the one home not reading the local `ship/`: no `GONGGA_SHIP_URL`, no `[ship] url`. Its server could not see `ship/migrate/9-to-10.py`, and the background content update (`lib.rs`, spawned after `bind`) never ran because the start exited first. Unblocked by a `git fetch` in `<home>/ship`; the migration then ran on the real database and `version` is 10. The home now carries `[ship] url = "C:/resource/gongga/ship"` as commit `6331efb` on its checkout's `local` branch. `--check-config` parses it (exit 0); the origin switch happens at the next start and has not been observed yet.
- No measurement server or Python process from this session remains.

## What was tried

- Re-read `migrate::bring_forward`: it already runs Python migrators before `Store::open`, stamps `<home>/version` only after success, and skips migration for a home with no database.
- Inventoried `store::migrate`: it still contains schema changes and historical repairs, including drafts/channels rebuilds, column adds/renames/drops, `seal_calls`, `backfill_steps`, `backfill_wire_items`, `repair_reasoning_items`, `backfill_ended_at`, `settle_handover`, trigger creation, and calls into `live_compact::migrate` and `memory::migrate`.
- Read the existing Python migrators `0-to-1.py` through `8-to-9.py`. They cover early home/schema/head migrations but not all later Rust catch-up work.
- Began mechanically extracting current schema SQL with `.dev/verify/extract_schema.py`. The first extraction produced `.dev/verify/current-schema.sql`, but it missed the live-compact and memory SQL because the extractor could not decode some Rust string literals. This is unfinished tooling, not a source change.

## Implementation

- `migrate::VERSION` is 10.
- `STORE_SCHEMA_VERSION`, every `PRAGMA user_version` read/write, and all Rust historical repair helpers are removed.
- `Store::open` creates the full current schema only when the database has no tables. Existing databases are opened without repair.
- New-database schema includes the final session/channel/detached-job columns, message indexes, transcript triggers, and live-compaction/memory tables and triggers.
- `steps` records `(session_id, turn, step, start_index, end_index, completed)`; a partial unique index permits one incomplete step per session.
- Every step exit repairs its own rows before writing `completed = 1`; startup visits only incomplete steps.
- `ship/migrate/9-to-10.py` ports the remaining schema changes and repairs: drafts and channels rebuilds, column renames/adds/drops, handover settling, interrupted-call sealing, step backfill, wire-item backfill, reasoning repair, ended-at backfill, live-compaction and memory migration, legacy `call_memories` rebuild, indexes, and triggers.
- Older migrator prose no longer says the server recreates triggers or fills wire items on open.

## Verification

- `cargo build`: pass; the existing 31 server dead-code warnings remain.
- `cargo fmt --check` and `git diff --check`: pass.
- Focused existing tests: two head tests and the first-prompt command test pass. Three memory tests pass; `a_stated_capacity_refusal_counts` fails in the unchanged pure `llm::capacity_refusal` classifier, the same baseline failure recorded before this remediation.
- Synthetic legacy schema: pass, including idempotence, handover preservation, call sealing, legacy memory rebuild, indexes, and triggers.
- Real 868 MB database copy with step grouping: 25,464 steps registered and completed; two unpaired calls repaired in their own steps; second run 94.0 ms and a no-op. Data: `.dev/verify/steps-copy.json`.
- Real process step lifecycle: a normal tool turn produced two completed steps; a server killed during a streamed thought left one incomplete step and one draft, and restart repaired both to zero. Data: `.dev/verify/step-live.json`.
- `comments-check`: the full tree remains baseline-red. `store.rs`, `commands.rs`, `lib.rs`, `live_compact.rs`, and `migrate.rs` are clean; `memory.rs` has 9 violations versus 12 at the parent revision, and `agent.rs` has 3 versus 3, so this change adds none. `test-layout-check`: 0 violations. `skill_contract.sh`: PASS. `ship.sh --check`: in agreement and published, exit 0.
- `scripts/ship_selftest.sh`: PASS.

No new test was written.

## References

- @file(.agents/notes/2026-12-01-server-startup-migrations.md)
- @file(docs/notes/server-migrate.md)
- @file(docs/notes/server-store.md)
- @file(crates/server/src/migrate.rs)
- @file(crates/server/src/store.rs)
- @file(crates/server/src/live_compact.rs)
- @file(crates/server/src/memory.rs)
- @file(ship/migrate/)
- @file(.dev/verify/steps-copy.json)
- @file(.dev/verify/step-live.json)
