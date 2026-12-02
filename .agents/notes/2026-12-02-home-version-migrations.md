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
- The worktree is clean; no tracked remediation code has been written yet.
- Main contains the earlier startup optimization commit `7382b0ee` as an ancestor.
- The live home already has `PRAGMA user_version = 2` and all three added indexes. Do not reset or downgrade it.
- No measurement server, rustup, or Python process from this session remains. The listed live server processes are pre-existing user/other-session processes.

## What was tried

- Re-read `migrate::bring_forward`: it already runs Python migrators before `Store::open`, stamps `<home>/version` only after success, and skips migration for a home with no database.
- Inventoried `store::migrate`: it still contains schema changes and historical repairs, including drafts/channels rebuilds, column adds/renames/drops, `seal_calls`, `backfill_steps`, `backfill_wire_items`, `repair_reasoning_items`, `backfill_ended_at`, `settle_handover`, trigger creation, and calls into `live_compact::migrate` and `memory::migrate`.
- Read the existing Python migrators `0-to-1.py` through `8-to-9.py`. They cover early home/schema/head migrations but not all later Rust catch-up work.
- Began mechanically extracting current schema SQL with `.dev/verify/extract_schema.py`. The first extraction produced `.dev/verify/current-schema.sql`, but it missed the live-compact and memory SQL because the extractor could not decode some Rust string literals. This is unfinished tooling, not a source change.

## Next action

1. Finish inventorying every Rust migration helper and the full `live_compact::migrate` / `memory::migrate` SQL.
2. Port all remaining schema and data repair steps into `ship/migrate/9-to-10.py` (or a small sequence of Python steps if needed), idempotently.
3. Bump `migrate::VERSION` from 9 to 10.
4. Remove `STORE_SCHEMA_VERSION`, all `PRAGMA user_version` reads/writes, and all Rust historical repair helpers.
5. Change `Store::open` so it creates the current schema only for a new/empty database and otherwise opens the already-migrated database without repairs.
6. Ensure the current Rust schema includes live-compact/memory tables, indexes, and triggers for new databases.
7. Update `docs/notes/server-migrate.md` and `docs/notes/server-store.md` to state that `<home>/version` is the only home migration version.
8. Verify `9-to-10.py` on old database copies and on the already-migrated live database copy; then run build, focused tests, comments/layout/skill/ship gates and a real-process warm start.
9. Publish the content migrator with `scripts/ship.sh -m`; do not bump protocol for this internal home migration.

## References

- @file(.agents/notes/2026-12-01-server-startup-migrations.md)
- @file(docs/notes/server-migrate.md)
- @file(docs/notes/server-store.md)
- @file(crates/server/src/migrate.rs)
- @file(crates/server/src/store.rs)
- @file(crates/server/src/live_compact.rs)
- @file(crates/server/src/memory.rs)
- @file(ship/migrate/)
- @file(.dev/verify/extract_schema.py)
- @file(.dev/verify/current-schema.sql)
- @file(.dev/verify/live-repro.json)
