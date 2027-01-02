# Session command summaries

Date: 2026-12-04
Branch: `fix/tui-command-tag`
Base: `371205bb`

## Problem

`crates/server/src/net.rs` stored a session command and its answer as one
`Kind::Command` row. Replay mapped that row to `ResponsePart::Input`, so the TUI
drew it with the user-message mark and joined command and result with ` | `.

## Change

- A harness-state command now stores and publishes a `command` summary row and a
  separate `command_result` row, joined by a `cmd:` call id.
- The command uses `HeadKind::Cmd`; the result uses `HeadKind::Ok` or `Failed`.
  The client draws those as the command and result/error marks.
- Command arguments come from JSON values directly. No `--flag` spelling is
  generated. `send_message.message` is kept as an expanded field with
  `summary = false`.
- Old combined `command` rows without a stored head still replay as the legacy
  input line.
- A structured command head folds and expands even though `LineKind::Command`
  is not otherwise a folding kind. Terminal `cmd:` result blocks are no longer
  discarded as running tool results.

## Evidence

- Real TUI process driven by `scripts/mock_ui.py` produced two adjacent rows:
  `$ send_message·tui2` and `→ message queued`. The message body was absent from
  the folded command row.
- `cargo build`: exit 0.
- `cargo check -p gongga-server -p gongga-client -p gongga-tui`: exit 0.
- Server tests: 47 passed with the known unrelated
  `memory::tests::a_stated_capacity_refusal_counts` filtered out. The unfiltered
  run failed only that test.
- Client/TUI tests: 5 + 10 passed.
- `cargo fmt --check`: exit 0.
- `test-layout-check`: exit 0; 0 violations.
- `bash scripts/skill_contract.sh`: exit 0; PASS.
- `bash scripts/ship.sh --check`: exit 0; content and build both protocol 23.
- Changed Rust files compared with `HEAD`: 0 new comment violations. The
  repository-wide comment gate remains red on existing violations.
- A temporary-home sqlite probe was attempted but did not reach a trustworthy
  command/result observation because the temporary CLI/direct-UDP probe timed
  out during startup/handshake. It is not counted as passing evidence.

## Invalidators

- Command persistence or replay changes.
- `Head` summary field selection changes.
- Client command-result kind mapping changes.
- TUI folding or result sealing changes.
