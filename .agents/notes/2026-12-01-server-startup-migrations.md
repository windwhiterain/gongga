# Version-gated store migrations
> Superseded on 2026-12-02. The user rejected the unapproved `PRAGMA user_version` /
> `STORE_SCHEMA_VERSION` mechanism. The implementation below is historical and is being
> removed; `<home>/version` is the only home migration version. See
> `2026-12-02-home-version-migrations.md`.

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

- `STORE_SCHEMA_VERSION = 2` is stored in `PRAGMA user_version`.
- `Store::open` runs the schema batch and `store::migrate` only when that revision is
  behind, and records it only after success. A newer database is refused.
- The migration open drops `context_no_update` before historical row repairs; the
  migration's final batch recreates the triggers, so an interrupted migration retries.
- `commands::answer_open_calls` and `commands::settle_drafts` still run before every
  serve, but ask candidate-only store queries first.

## Verification

- `cargo build`: pass; the repository's existing 31 dead-code warnings remain.
- `cargo fmt --check`: pass.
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

## Python and manifest startup caching

User approved removing repeated Python probes and repeated manifest introspection from
the startup path.

- `config::detect_python` now probes once per process and tries `python` before
  `python3` on Windows. Migrators reuse the same answer.
- `ContentCommands::discover` asks each declared package once per catalog build, not
  once per command.
- Successful discoveries are persisted in `<home>/cache/content-commands.json` with
  the content commit, declarations, and package `__init__.py` size/mtime. Stale or
  unreadable caches are ignored; failed discoveries are not cached.

Three real starts on the same 830 MB database copy:

| start | listening | scripts | declared | manifest cache |
| --- | ---: | ---: | ---: | --- |
| cold, no cache | 4536.2 ms | 1 ms | 330 ms | written |
| warm | 1694.5 ms | 1 ms | 17 ms | hit |
| warm | 1536.9 ms | 1 ms | 19 ms | hit |

The previous warm run spent about 135 ms in `scripts` and 364 ms in `declared`.
Verdict: PASS. Data: `.dev/verify/c7a6479a-dirty-startup-cache.json`.

- `cargo build` and `cargo fmt --check`: pass.
- Existing focused tests: 10 tool tests and the first-prompt command test pass.
- `comments-check` against HEAD: no new violations in `config.rs`, `migrate.rs`, or
  `content_commands.rs`; the existing `config.rs` violation is unchanged.
- `test-layout-check`: 0 violations. `skill_contract.sh`: PASS. `ship.sh --check --local`:
  in agreement, exit 0.

## uv project runner correction

User verdict: the shipped Python package runs through `uv`, not a directly detected
Python. Use project mode and ignore `python/.venv` in the content repository.

- Default skills, manifests, scripts, migrators, and CLI shims now run
  `uv run --project <home>/ship/python python ...`.
- Runner arguments are carried through `PythonConfig`, `Skills`, and `skill::Package`.
- Direct Python detection remains only for optional provider/quota scripts and is no
  longer on the normal startup path.
- Content commit `e3b186b` publishes `python/.venv/` in `ship/.gitignore`.

The feature branch was rebased onto current main (`63d32407`), so final verification uses
the same protocol-19 line as the main checkout and live home. Content commits `e3b186b`
and `b0474e6` publish the ignore rule and the uv configuration prose.

Real-process verification in a new worktree-local home:

- first start: 3428.8 ms; `ship/python/.venv` created; manifest cache written;
  `declared` 1589 ms.
- second start: 1132.3 ms; manifest cache hit; `declared` 18 ms.
- `git -C <home>/ship status --short` is empty after uv creates `.venv`.
- both POSIX and native CLI shims run `ls_session` against the real server and exit 0.
- verdict: PASS. Data: `.dev/verify/a73e08a5-dirty-uv-project.json`.
- `cargo build` and `cargo fmt --check`: pass.
- Existing focused tests: 10 tool tests and the first-prompt command test pass; the skill
  crate has no tests.
- `comments-check` against the uv commit's parent: no new violations.
- `test-layout-check`: 0 violations. `skill_contract.sh`: PASS. `ship.sh --check`:
  in agreement and published, exit 0.

## ship validate/update split

User verdict: `ship content` becomes read-only `ship validate`. All writing work lives
in `ship update`, which runs in the background after the port binds. If validation fails
and update may recover the home, startup awaits update and validates again; a second
failure refuses the start.

- `validate` never reads `.git` and never starts Git. It reads only the working-tree
  `ship.toml`, requires the current protocol, checks declared paths, and records the live
  answer with an empty commit identity. Freshness, refs and history belong to `update`.
- `update` owns adopt, clone, origin pointing, fetch, rebase, settle, tidy and live-answer
  replacement.
- Normal startup no longer has a `ship follow` phase and migration never waits for the
  background fetch.

Real-process verification:

- missing checkout: validation failed, synchronous update took 3274 ms, revalidation
  took 801 ms, and the server listened after the cold uv setup.
- valid checkout with an unreachable configured remote: validation took 614 ms, the
  server listened in 1142 ms, the background update failed afterwards, and the server
  stayed alive.
- verdict: PASS. Data: `.dev/verify/9ef96581-dirty-ship-split.json`.

After the user removed Git from validation entirely:

- packed refs plus a failing `git` shim first on `PATH`: validation took 12 ms, the
  server listened in 405 ms, the background update failed afterwards, and the server
  stayed alive. This proves validation started no Git.
- missing checkout: synchronous update took 1608 ms, disk-only revalidation took 7 ms,
  and the server listened normally.
- verdict: PASS. Data: `.dev/verify/eb4f3ebd-dirty-disk-validate.json`.

Final user verdict removed freshness from validation entirely. With `.git` moved away and
a failing `git` first on `PATH`:

- first start without a manifest cache: validation 4 ms, listening 885.9 ms;
- second start: validation 4 ms, listening 421.7 ms, manifest cache hit;
- both background updates failed afterwards and both servers stayed alive.
- verdict: PASS. Data: `.dev/verify/077e5010-dirty-no-git-metadata.json`.
- `cargo build` and `cargo fmt --check`: pass.
- `comments-check` against HEAD: no new violations.
- `test-layout-check`: 0 violations. `skill_contract.sh`: PASS. `ship.sh --check`:
  in agreement and published, exit 0.

## Final overlap, candidate repair and indexes

The remaining synchronous binary install is split from command-shim preparation. After
the home lock, `install_pair` runs on a blocking task while migration, catalog and
transcript repair proceed. `Channels` keeps the home and resolves its relay on first
use, so construction cannot race the installer. The task is joined before channel
adoption or a resumed turn.

`bindir` first asks the operating system whether source and installed are one file. The
normal warm install is a hard link, so file identity skips both FNV hashes; different
files keep the original byte-hash path. Windows uses `GetFileInformationByHandle`;
Unix uses `dev`/`ino`.

Startup repair asks candidate-only queries. Drafts come from the draft table; open
calls use the same newest-step rule as `open_calls`. Store revision 2 adds three
indexes: `messages_by_latest_step`, `events_by_kind_id`, and
`events_by_session_kind_id`. `events_after` now names only the filters a caller stated,
because `(? IS NULL OR column = ?)` prevents SQLite from using those indexes.

Real-process verification on the 868 MB / 133k-message snapshot:

| start | listening | store | repair | pair install | sweep |
| --- | ---: | ---: | ---: | ---: | ---: |
| revision-2 migration | 10,735.7 ms | 10,367 ms | 19 ms | 0 ms | 77 ms |
| next warm start | 110.7 ms | 12 ms | 4 ms | 0 ms | 0 ms |

The first row is the one-time index-build cost. The warm row is the steady-state
result, and the same run started and deleted a real channel successfully. Verdict:
PASS. Data: `.dev/verify/e725b885-dirty-startup-overlap.json`.

## Current repository state

- Feature worktree: `.worktrees/server-startup-migrations`; this commit records the final
  state on top of `e725b885`.
- Main is 21 commits ahead / 8 behind this feature. The feature is not merged; do not
  force it into shared main without coordinating with the other session.
- Content checkout is clean on `main`, matching `origin/main`, protocol 19.

## Final verification

- `cargo build`: pass; the existing 31 server dead-code warnings remain.
- `cargo fmt --check`: pass. `git diff --check`: pass.
- `cargo test -p gongga-bindir`: pass, no tests in the crate.
- `cargo test -p gongga-server commands::tests::`: 1 passed.
- Real process: PASS; revision-2 migration 10,735.7 ms, next warm start 110.7 ms,
  real channel start/delete succeeded. Data:
  `.dev/verify/e725b885-dirty-startup-overlap.json`.
- `comments-check`: every changed Rust file reports zero violations. The full-tree
  gate still reports baseline violations only in unchanged files.
- `test-layout-check`: 0 violations. `skill_contract.sh`: PASS.
- `ship.sh --check --local`: in agreement, exit 0. `ship.sh --check`: remote did not
  answer, exit 3; protocol is 19 on both sides.

## Remaining work

Rebase or merge only after coordinating with the other session.

No new test was written.
