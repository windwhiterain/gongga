# A different path candidate leaves the string open

Session: `unify_path_complete`

## Requested rule

When the selected path differs from the current path, write only the path and
leave its JSON string open with the caret at the end. When the selected path
equals the current path, write the closing quote and move the caret outside.

## Implementation

- Path candidates are generated in open-string form.
- At application time the TUI compares the target with the replaced text,
  stripping leading and trailing quotes independently.
- Only an equal target closes the string; a different target stays open.
- No state is kept between key presses.

## Verification

- `cargo build` with the existing complete Rust toolchain: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check` passes for `crates/client/src/catalog.rs` and
  `crates/client/src/complete.rs`; `crates/tui/src/lib.rs` retains unrelated
  baseline preamble violations.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Real ConPTY TUI run from an already closed `workspace.cwd` string: selecting
  `c:/resource/Rusd/` removed the closing quote and left the caret at the open end
  (`cur=42:63`). The next Tab offered the now-current path, added the closing quote,
  and moved the caret outside (`cur=42:64`).
- `handoff_selftest.sh` and `ship.sh --check` were not applicable.

No Rust tests were added. Temporary homes, frames, scripts, and the offline `ship`
clone are removed after verification.
