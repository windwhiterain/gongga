# Unify JSON path argument completion

Session: `unify_path_complete`

## Requested behavior

For a JSON string argument completed from `CompletionSource::Paths`, the first
candidate is the path currently typed. The first Tab accepts that path with the
caret inside its closing quote; the second Tab accepts the same path with the
caret after the closing quote. Child candidates remain available for descending
into a directory.

## Implementation

- `crates/client/src/catalog.rs::values` prepends the current nonempty fragment
  for path completion.
- The replacement range gains the closing quote after the first acceptance. Its
  length, rather than `Place::quoted`, distinguishes the two Tab states because
  the caret can stand immediately before the closing quote.
- On the second acceptance of the current path, the snippet is `"path"$0` rather
  than `"path$0"`.
- Completion contracts are updated in `docs/notes/client-complete.md` and
  `docs/notes/client-catalog.md`.

## Verification

- `cargo build`: exit 0, final workspace build 22.04s.
- `cargo fmt`: exit 0. The preceding `cargo fmt --check` found one line-wrap diff;
  formatting was applied and no extra gate was run after formatting.
- `comments-check --config comments-check.toml`: exit 1 on the existing baseline
  with 112 violations across 32 files. The changed Rust file alone passed:
  `comments-check --config comments-check.toml crates/client/src/catalog.rs`,
  exit 0, `no comment compliance violations found`.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 12 skills passed.
- Real ConPTY TUI run with a temporary home in this worktree: exit 0. Input
  `/new_channel{"id":"x","name":"bash","cwd":"cra` offered `"cra"` first and
  `"crates/"` second. After the first Tab the frame held `"cra"` with
  `cur=38:49`; after the second Tab it held the same text with `cur=38:50`.
- `handoff_selftest.sh` and `ship.sh --check` were not applicable: no handoff or
  schema change, and no `ship/` content change.

Temporary homes, frames, traces, scripts, and the offline `ship` clone were
removed after verification. No Rust tests were added.
