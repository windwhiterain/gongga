# Ledger index-order invariant

Date: 2026-12-24
Branch: `main`
Status: implemented, verified, and evolved live at `c196e7a2`.

## Report

Opening a side-by-side session could make the original window appear to lose
intermediate messages. The client interval trace remained contiguous, so the
investigation moved to the TUI ledger's client-facing ordinal mapping.

## Root cause

`Log::visible_history` counts indexed history with
`partition_point(|block| entry.index > 0)`. That is valid only while indexed
blocks form a ledger prefix and index-zero live blocks form a suffix.

`Log::attach` violated that invariant: it appended every sealed block with
`ledger.blocks.push(at)`. A live object can be created with index zero and receive
its positive transcript index later, so a later indexed block could land after
an index-zero block. An index-zero block already in history could also be stamped
positive in place by a document refit or call description.

A focused mock sequence (`Replace [1,2]`, unnumbered live line, `Row 3`, indexed
live line) produced:

- old `attach`: `[1,2,0,3]`, `indexed=2`;
- fixed `attach`: `[1,2,3,0]`, `indexed=3`.

The old count silently omitted the indexed block after the index-zero object,
which could make the client refill or trim the wrong transcript range.

## Fix

`Log::attach` now places a sealed block at its transcript-ordered position
before the index-zero suffix. It is idempotent for blocks already in history, so
a later positive stamp moves the existing block instead of leaving it in the
suffix. Index-zero blocks stay in arrival order. Every move adjusts the affected
blocks' `top` values so physical order has neither a gap nor an overlap.

## Evidence

- `.dev/ledger-order.mock`: focused frame sequence.
- `.dev/ledger-order-old.log`: old `[1,2,0,3]` trace.
- `.dev/ledger-order.log`: fixed `[1,2,3,0]` trace.
- Both focused runs used the real TUI and mock client, exit 0.
- Final focused mock against the completed fix: exit 0.
- `cargo build`: exit 0.
- `cargo test -p gongga-tui --lib`: exit 0, 10 passed.
- Real scrolled two-pane scenario (`link` scrolled up, `escape` added, new `link`
  message written): exit 0.
- `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `scripts/submodule_clean_check.sh`, `scripts/git_check.sh`,
  `scripts/server_dry_run_selftest.sh`, and `scripts/skill_contract.sh`: exit 0.

## Live evolve

- Stamp: `20261224-200532`; parts: `client,ui`; build: `c196e7a27d01`.
- Old TUI/client/server: `59656` / `76384` / `70344`.
- Successor TUI/client: `73088` / `55988`; `client.lock=55988`.
- Successor server parent: `73088`; `server.lock=63536`.
- Staged TUI and client both report `c196e7a27d01`; the server binary remains
  `C:/resource/gongga/target/debug/gongga-server.exe`.

## Delivery

The fix is committed on `main` and the live UI/client run it. Final evidence is
at `.dev/verify/c196e7a2-ledger-index-order.json`.
