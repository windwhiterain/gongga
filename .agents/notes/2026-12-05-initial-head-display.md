# Initial head missing from a newly started session's TUI history

## Problem

A fresh session writes head slots `1..=5` after its opening command and user rows.
The head write is silent, so a client already holding the later rows never draws
the head until a viewport refill happens to request index 1.

Observed in `agent-editor`: commands at indexes 6..14 were written at
12:30:41, while head slots 1, 3, 4 and 5 were written at 12:30:45. The prefix plan
existed in SQLite and appeared only after scrolling back.

## Cause

- `Agent::step_inner` announces a re-stamped head only when
  `head_missing && generation > 0`; a fresh session has generation 0.
- `prompt_in_force` and `tool_set_in_force` write the head without publishing row
  events.
- `Client::show_row` draws only `held.hi + 1`, so later-arriving lower indexes
  cannot join the current contiguous run.

## Plan

1. Announce every missing head after it is written, including generation 0, as
   `Transcript { first: Some(1), index: HEAD_SLOTS }`.
2. Remember a written range the window does not hold and fetch its missing side
   as one Older/Newer page (or Replace for an empty window), preserving one
   contiguous held interval.
3. Clear the owed range only after a successful fill actually holds it.
4. Update the protocol/client notes that currently exempt fresh sessions.

## Constraints

No new tests are being written without the user's permission. Verification uses
the existing build, formatting, focused tests and head-refill self-test.

## Status

Implementation complete on `fix/head-initial-display`.

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `cargo test -p gongga-client --lib`: 5 passed, exit 0.
- `cargo test -p gongga-server --lib head`: 2 passed, exit 0.
- `comments-check`: red on the existing baseline; changed Rust files have the
  same violations as `main` (client 16, server agent 6), with none added.
- `test-layout-check`: 0 violations, exit 0.
- `scripts/skill_contract.sh`: exit 0.
- `scripts/head_refill_selftest.sh`: exit 1 before its scenario. The script uses
  the refused flat `set_session --model` spelling, and its `uv` content setup also
  times out in this environment. It does not reach the head assertion.
- `scripts/ship.sh --check`: exit 1 because this worktree's `ship` submodule is
  not initialized; the pre-commit hook explicitly skips that case.

No new regression test was written, per the standing rule requiring permission.
