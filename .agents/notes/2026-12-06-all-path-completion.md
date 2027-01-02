# Every path-typed argument uses path completion

Session: `unify_path_complete`

## Requested behavior

Path completion is selected by the argument's path type, not only by a particular
completion source. Every nonempty path-typed fragment is offered as the first
candidate; the first Tab accepts it with the caret inside the closing quote and
the second Tab moves the caret after the quote. Session names remain equivalent
path values.

## Implementation

- `crates/client/src/catalog.rs::values` treats `x-completion.hint == "path"` as
  path-like, plus `CompletionSource::Paths` and `CompletionSource::Sessions`.
- The current fragment is offered even when the completion source publishes no
  candidates, instead of returning early through the generic string fallback.
- Existing child candidates are preserved when a source has them.
- Completion notes state the type-based rule.

## Verification

- `cargo build` with the existing complete Rust toolchain: exit 0, 2m06s.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 1 on the existing baseline
  with 112 violations across 32 files. The changed Rust file alone passed with
  exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Real ConPTY TUI run for `ls_session.path`, whose hint is `path` and whose
  completion source is `None`: input `/ls_session{"path":"work/` offered
  `"work/"` as its only candidate. After the first Tab the frame held `"work/"`
  with `cur=38:28`; after the second Tab it held the same text with `cur=38:29`.
- `handoff_selftest.sh` and `ship.sh --check` were not applicable: no handoff or
  schema change, and no `ship/` content change.

No Rust tests were added. Temporary homes, frames, scripts, and the offline
`ship` clone are removed after verification.
