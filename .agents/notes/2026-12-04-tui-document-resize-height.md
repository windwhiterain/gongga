# Document block heights on resize (2026-12-04)

## Objective

Completed non-summary document blocks must adopt the row count of the client's
new width-fitted rows. The previous resize fix repositioned plain blocks, but a
completed answer document was rejected as a late delta, so its styled rows and
height stayed at the old width.

## Root cause

- The TUI reports new pane columns after a resize.
- The client re-emits every completed answer as a whole `Document` frame.
- `Log::document` returned early for any completed key, so those refit frames
  never replaced `Entry::styled`.
- `Pane::settle` clamped an anchored offset after the first resize frame, before
  asynchronous document refits could finish.

## Changes

- A completed history document accepts a done whole-body refit without reopening
  the generation to late deltas.
- Replacing a history document's styled rows re-places every block in that window
  using the new heights.
- The pane retains its resize anchor until the next scroll or bottom action and
  reapplies it after each document refit.
- A stale anchor is cleared if its block leaves the retained interval.
- Documentation records the refit exception and anchor lifetime.

## Verification

Evidence: `.dev/verify/e45b4d0e-tui-document-resize-height.json`.

- `cargo build`: exit 0, final TUI SHA-256
  `1179291b74a6fa40d399dfb715e08af55cb934efbc3b7d104ebf76433db575ca`.
- `cargo fmt --check`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 11 skills.
- `bash scripts/ship.sh --check`: exit 0; content and build both declare protocol
  22 and the content checkout is published.
- `comments-check`: exit 1 with 124 violations on both exact base `e45b4d0e` and
  this branch; stable-identity diff reports 0 added violations.
- Real TUI document probe: exit 0, 10 frames, 31.28 s. Before narrowing, each
  `DOC_ANSWER_01..04` source line occupied one row. After narrowing and client
  refit, each occupied two rows, and the following user block and second answer
  were laid out with those new heights.
- No Rust tests were added.

## Operational state

- The real-TUI harness cleaned up its server, client, fake endpoint and relay.
- The live TUI must be restarted after this branch is merged and main is rebuilt.
