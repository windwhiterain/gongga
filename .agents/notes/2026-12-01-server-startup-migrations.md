# Version-gated store migrations

Date: 2026-12-01  
Session: `speed`  
Worktree: `.worktrees/server-startup-migrations`

## User verdict

Startup data repair is only for an incomplete transcript left by an abruptly killed
harness. Historical schema and data migrations run only when the store schema version
changes.

## Measurements

- Bare `gongga-server --version`: 25.8 ms median.
- Latest real startup: 9.92 s to `listening`.
- `SELECT id, kind FROM messages WHERE content IS NULL ORDER BY id`: 2.1–6.2 s,
  depending on cache state; SQLite reports `SCAN messages`.
- The reasoning repair query scans `messages` for 1.83 s even when it returns no rows.
- Ten Git reads cost 591 ms. Windows `python3 -V` costs 268 ms when it is the Store
  alias; `python -V` costs 9 ms.

The two large scans are `backfill_wire_items` and `repair_reasoning_items`. Both are
historical migrations, not interrupted-turn repair.

## Decision

Track Rust store migrations with SQLite `PRAGMA user_version`. The existing
`<home>/version` file remains the Python migrator version. A new or older store runs
the schema and migration pass once and records the version only after success. A retry
after interruption remains idempotent; the append-only update guard is dropped for the
migration and recreated by the migration pass.

`commands::answer_open_calls` and `commands::settle_drafts` stay before every serve.
They repair calls and drafts left by a killed harness and are not schema migrations.

## Implementation

- `STORE_SCHEMA_VERSION = 1` is stored in `PRAGMA user_version`.
- `Store::open` runs the schema batch and `store::migrate` only when that revision is
  behind, and records it only after success. A newer database is refused.
- The migration open drops `context_no_update` before historical row repairs; the
  migration's final batch recreates the triggers, so an interrupted migration retries.
- `commands::answer_open_calls` and `commands::settle_drafts` are unchanged and still run
  before every serve.

## Verification

- `mbx build`: pass; the repository's existing 31 dead-code warnings remain.
- `mbx fmt --check`: pass.
- Existing focused tests: two head tests and the first-prompt test pass. Three memory
  tests pass; `a_stated_capacity_refusal_counts` fails in the unchanged pure
  `llm::capacity_refusal` classifier, so it is a baseline failure rather than a store
  migration regression.
- Real process, worktree-local copy of the 830 MB / 128k-row database:
  - first start from `user_version=0`: 3319.8 ms to listening; migration ran;
    `store` phase 873 ms.
  - second start from `user_version=1`: 2293.6 ms to listening; migration did not run;
    `store` phase 14 ms.
  - verdict: PASS. Data: `.dev/verify/32629e53-dirty-startup-migrations.json`.
- `comments-check` against HEAD: one existing violation before and after; zero new.
- `test-layout-check`: 0 violations. `skill_contract.sh`: PASS. `ship.sh --check --local`:
  in agreement, exit 0.

No new test was written.
