# TUI entry body and view state

Date: 2026-12-22
Branch: `fix/tui-entry-view`
Worktree: `.worktrees/tui-entry-view`

## Problem

A tool result can expand to an empty or stale body, and its verdict time can be
printed twice. The cause is structural: `Entry` holds several body sources
(`text`, `sections`, and markdown `source`) while `Entry` and `Ledger` both hold
view state. Expansion switches body sources instead of projecting one canonical
body, and the label is copied into a body that the renderer labels again.

## Root fix

- Make `Entry.text` the only canonical body for every kind.
- Materialize a structured tool call's detail into `text` when its head arrives.
- Keep markdown source in `text`; client-fitted `styled` rows are derived state.
- Remove `sections` and `source`.
- Move expansion and scroll state out of `Entry` and into `Ledger::OpenView`.
- Render folded summaries, streaming bodies, and opened bodies as projections of
  the same entry. A label is never body content.
- Reflow only when content, a call head, or width changes. Plain appends remain
  incremental.

## Verification

- No Rust test is added.
- Add real-window cases to `scripts/tui_gate.py` for result expansion and call
  expansion.
- Run targeted client/TUI tests, the TUI gate, build, formatting, and repository
  checks.
- Record the build sha and observed frames under `.dev/verify/`.

## Status

- [x] Worktree and branch created.
- [x] Canonical entry body implemented.
- [x] Ledger view state implemented.
- [x] Documentation updated.
- [x] Real-window regression cases added.
- [x] Verification gates passed.

## Observed verification

- `cargo check -p gongga-tui -p gongga-client`: exit 0.
- `cargo test -p gongga-client -p gongga-tui`: 15 passed, 0 failed.
- `uv run --no-project python scripts/tui_gate.py`: 13 cases, 0 failures.
- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `comments-check --config comments-check.toml`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `bash scripts/ship.sh --check`: exit 0, protocol 32 on both sides.
