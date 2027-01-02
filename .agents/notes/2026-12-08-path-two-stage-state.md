# Path completion closes only when the target equals the current fragment

Session: `unify_path_complete`

## Requested rule

If the selected path candidate equals the fragment already in the input, accepting
it finishes the string. If the candidate differs, accepting it keeps the caret
inside the string so completion can continue into the selected path.

## Implementation

- `crates/client/src/catalog.rs::values` compares each path-like candidate label
  with `place.fragment`.
- An equal candidate is written as `"value"$0`.
- A different candidate is written as `"value$0"`.
- No TUI state machine or new completion-item field is needed.
- Completion notes state the equality rule.

## Verification

- `cargo build` with the existing complete Rust toolchain: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 1 on the existing baseline.
  The changed Rust file alone passed with exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Real ConPTY TUI run with an already closed `workspace.cwd` string: the current
  fragment candidate moved the caret outside on the first Tab (`cur=42:58` to
  `cur=42:59`).
- Real ConPTY TUI run selecting the different `crates/` candidate: the caret stayed
  inside at `cur=42:53`, and the popup continued to show `crates/` children.
- `handoff_selftest.sh` and `ship.sh --check` were not applicable.

No Rust tests were added. Temporary homes, frames, scripts, traces, and the
offline `ship` clone are removed after verification.
