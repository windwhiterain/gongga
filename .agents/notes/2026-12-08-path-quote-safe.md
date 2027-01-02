# Keep path completion JSON-safe with member commas

Session: `unify_path_complete`

## Invariant

Completion never breaks JSON structure. Path candidates always keep their closing
quote; a following member comma stays outside the string. No state is kept between
key presses.

## Regression

The generic JSON value completion moved `$0` after a member comma for every item,
overriding the path candidate's caret-inside snippet. A previous open-string
approach also let following punctuation become part of the path.

## Fix

- Path candidates keep the closing quote and caret inside.
- When a member comma exists, path snippets append the comma without moving `$0`.
- `close_path` preserves that trailing comma while moving the caret outside.
- Equality comparison ignores the member comma.
- No open-string helper or pending state remains.

## Verification

- `cargo build` with the existing complete Rust toolchain: exit 0.
- `cargo fmt`: exit 0 after applying the two formatting changes.
- `comments-check` passes for `crates/client/src/catalog.rs` and
  `crates/client/src/complete.rs`; `crates/tui/src/lib.rs` retains unrelated
  baseline preamble violations.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Real ConPTY TUI run with `/new_session{"id":"agent-editor/",}` and an existing
  `agent-editor/publish` child: selecting the child produced
  `/new_session{"id":"agent-editor/publish",}` with the quote and comma outside the
  string and the caret inside at `cur=42:42`. The next Tab moved the caret to
  `cur=42:43`, after the quote but before the comma.
- `handoff_selftest.sh` and `ship.sh --check` were not applicable.

No Rust tests were added. Temporary homes, frames, scripts, traces, and the offline
`ship` clone are removed after verification.
