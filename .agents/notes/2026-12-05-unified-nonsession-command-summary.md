# Unified non-session command summaries

Date: 2026-12-05

## Problem

The non-session command area still used plain `Sink::line` rows. It had the
right marks after the earlier fix, but not the structured summary/expansion
behavior used by session commands.

## Change

- Added `Head::command`, the single constructor for session and non-session
  command summaries. It reads JSON argument values directly and marks
  `send_message.message` as detail only.
- Non-session command echo now opens a `HeadKind::Cmd` summary block and a running
  result row under one stable `cmd:non-session` call id.
- Non-session answers relabel that result row instead of clearing and redrawing
  plain lines. A new command still clears the previous pair.
- Command text echoed by front-ends is parsed from either `/name{json}` or
  `/name --flag value` into the same structured head; no flag spelling is shown.
- Server session persistence now uses the same `Head::command` constructor.

## Evidence

- Real TUI process driven by `scripts/mock_ui.py` produced adjacent non-session
  rows `$ send_message·tui2` and `→ message queued`; the message body was absent
  from the folded command row.
- `cargo check -p gongga-server -p gongga-client -p gongga-tui`: exit 0.
- Client/TUI tests: 5 + 10 passed.
- `cargo fmt --check`, `test-layout-check`, and `skill_contract.sh`: exit 0.
- Changed Rust files compared with `HEAD`: 0 new comment violations. The
  repository-wide comment gate remains red on existing violations.
- `ship.sh --check`: protocol agrees at 23; exit 3 because origin did not answer,
  so publication could not be verified.
- A temporary worktree built `gongga-tui` and `gongga-mock-client` successfully for
  the frame probe. The main checkout's running TUI holds `target/debug/gongga-tui.exe`,
  so a main-tree binary overwrite was not attempted.

## Invalidators

- `Head::command` field selection changes.
- Non-session echo parsing or result relabeling changes.
- Command-area layout or result sealing changes.
