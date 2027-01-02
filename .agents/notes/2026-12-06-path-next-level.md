# Path completion stops at the next existing level

Session: `unify_path_complete`

## Requested behavior

A path candidate is the next existing component under the directory currently
typed, never an arbitrary deeper full path. For session names, typing `work/a`
may offer `work/api` or `work/api/`, but not `work/api/deep`.

## Implementation

- `CompletionSource::Sessions` now uses `session_paths` instead of generic
  substring matching.
- The builder reads only the next segment below the typed parent, deduplicates
  siblings, and keeps a trailing `/` when that segment is a prefix with children.
- The already-written fragment remains the first candidate, preserving the
  two-Tab contract.
- Filesystem path generation already lists immediate children and is unchanged.
- Completion notes state the next-level rule.

## Verification

- `cargo build` with the existing complete Rust toolchain: exit 0, 1m11s.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 1 on the existing baseline
  with 112 violations across 32 files. The changed Rust file alone passed with
  exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Real ConPTY TUI run created `work/api`, `work/api/deep`, and `work/web`, then
  completed `/set_session{"id":"work/a`. The popup offered only `"work/a"` and
  `"work/api/"`; `"work/api/deep"` was not a candidate.
- `handoff_selftest.sh` and `ship.sh --check` were not applicable: no handoff or
  schema change, and no `ship/` content change.

No Rust tests were added. Temporary homes, frames, scripts, and the offline
`ship` clone are removed after verification.
