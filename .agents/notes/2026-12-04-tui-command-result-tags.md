# TUI command/result tags and streaming clock spacing

Date: 2026-12-04
Branch: `fix/tui-command-tags`
Base: `bd5c03d5`

## Change

- The non-session command area still clears the previous pair when a new command
  arrives. The current command's result is redrawn below it as a second row, and
  each row keeps its own `LineKind` mark.
- The command area's height follows the current pair's wrapped row count instead
  of being fixed at one row.
- A running tool result's spinner/elapsed label ends with a space before streaming
  output.

## Verification

- `cargo build`: exit 0.
- `cargo test -p gongga-client -p gongga-tui --lib --tests`: exit 0; client 5 passed,
  TUI 10 passed.
- `cargo test -p gongga-client -p gongga-tui`: exit 101 because the existing
  `crates/tui/examples/frame_cost.rs:75` passes `usize` where `i64` is required.
  No test or example was added or edited.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: repository-wide exit 1 on existing
  violations. Comparing every changed Rust file with `HEAD` reports zero new and
  zero removed violations in each file.
- `test-layout-check --config test-layout.toml`: exit 0; 0 violations.
- `bash scripts/skill_contract.sh`: exit 0; PASS.
- `bash scripts/ship.sh --check`: exit 1 because the pinned content speaks protocol
  21 while this build reads 22. No `ship/` content changed.

## Invalidators

- Any change to command echo/answer handling or command-area sizing.
- Any change to the running-result label format.
- A change to the pinned `ship` submodule or either protocol version.
