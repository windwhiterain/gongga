# Compare the applied path target with the current token

Session: `unify_path_complete`

## Requested rule

A path candidate equal to the current path finishes the string. A different
candidate keeps the caret inside. The comparison uses the text actually being
replaced, not `json_place`'s fragment boundary.

## Implementation

- Path-valued completion items carry a `path` marker.
- The client always generates their caret-inside form.
- When the TUI applies a path item, it compares the candidate label with the
  current replacement text, ignoring surrounding quotes. An equal target moves
  the caret after the quote; a different target leaves it inside.
- No pending state is kept between key presses.

## Verification

- `cargo build` with the existing complete Rust toolchain: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check` passes for `crates/client/src/catalog.rs` and
  `crates/client/src/complete.rs`. `crates/tui/src/lib.rs` still reports its
  pre-existing preamble violations at unrelated lines.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Real ConPTY TUI run with an already closed `workspace.cwd` string and a
  different child selected: the caret stayed inside at `cur=42:63`, and the popup
  continued to show that child's children.
- Real ConPTY TUI run with the equal current path selected: the first Tab moved the
  caret outside, `cur=42:58` to `cur=42:59`.
- `handoff_selftest.sh` and `ship.sh --check` were not applicable.

No Rust tests were added. Temporary homes, frames, scripts, and the offline `ship`
clone are removed after verification.
