# Sparse head refill marks missing rows as held

## Problem

`agent-editor/correction` runs a server with the initial-head fix, but its TUI
still has no plan block. The live client copy contains head rows 1 and 2 only;
rows 3, 4 and 5 are absent even though the server stored them.

The server writes tools at index 2 at `03:19:17.221Z`, then instructions,
agents_md, plan and info at `03:19:21.199Z`. A refill snapshot between those
writes returns rows such as `2, 6..10`.

`Client::settle_fill` currently reduces every returned row set to
`span(first_returned, last_returned)`. That turns the sparse answer into
`held = 2..10`, so the owed `1..5` range appears satisfied after only row 1 is
fetched. Rows 3..5 are never drawn.

## Fix

Keep `held` contiguous and based on rows actually returned and adjacent to it:

- Replace takes the contiguous suffix of the returned rows.
- Above takes the contiguous suffix only when it reaches `held.lo - 1`.
- Below takes the contiguous prefix only when it starts at `held.hi + 1`.
- Every returned row is still stored in the client copy, and snapshots cover
  each contiguous returned run rather than one inferred dense range.

## Constraints

No new tests are written without the user's permission. Existing focused tests
and build gates are run; the stale head-refill self-test is reported separately.

## Status

Implementation complete on `fix/head-sparse-refill`.

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `cargo test -p gongga-client --lib`: 5 passed, exit 0.
- `cargo test -p gongga-server --lib head`: 2 passed, exit 0.
- `comments-check`: baseline remains red; the changed client file has the same
  16 violations as `main`, with none added.
- `test-layout-check`: 0 violations, exit 0.
- `scripts/skill_contract.sh`: exit 0.
- `scripts/head_refill_selftest.sh`: exit 1 before its scenario. Its
  `set_session --model` call uses a spelling the current command refuses, so the
  `probe` session is never created.
- `scripts/ship.sh --check`: exit 1 because the worktree's `ship` submodule is not
  initialized; pre-commit skips that case.

No new regression test was written, per the standing rule requiring permission.
The live `agent-editor/correction` client copy independently confirmed the sparse
answer shape: it holds rows 1 and 2 but not 3..5, while the server has all five.
