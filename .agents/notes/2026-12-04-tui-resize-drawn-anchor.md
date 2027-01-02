# Resize from the last drawn viewport (2026-12-04)

## Objective

Keep the user block nearest the middle of a scrolled session viewport on the
same absolute terminal row across width changes and asynchronous document refits.

## Root cause

`Panes::resize` captured its anchor from the current log at the moment a width
change was processed. Completed answer documents can already have been refitted
at the new width before the next frame is drawn, so those log coordinates no
longer describe the viewport the operator is looking at. The resize could select
a different user block even though the displayed middle block had not changed.

The anchor also stored only a viewport-relative row. A width-dependent header
change can move the history viewport's screen origin, so preserving the relative
row alone does not preserve the absolute terminal row.

## Changes

- Every drawn frame records its visible middle user block and viewport origin.
- Width changes use that last drawn anchor, falling back to the current viewport
  only when the recorded block is gone.
- The active resize anchor compensates for a change in the history viewport's
  screen origin and remains active across asynchronous document refits.
- Drawn-anchor bookkeeping is separate from active resize state, so ordinary
  scrolling and document updates keep their existing clamp behavior.
- Documentation records the drawn-anchor and viewport-origin contracts.

## Verification

Evidence: `.dev/verify/bd5c03d5-tui-resize-drawn-anchor.json`.

- `cargo build`: exit 0; TUI SHA-256
  `9d4645ac4466bb6dbd9bcd39886439832ce70a2efe28eb574f11635a619c795a`.
- `cargo fmt --check`: exit 0.
- `test-layout-check`: exit 0, 0 violations.
- `skill_contract.sh`: exit 0, 11 skills.
- `comments-check`: exit 1 with 124 violations, matching the 124-violation
  baseline; 0 added.
- `ship.sh --check`: exit 1 because remote `origin/main` advanced past the
  isolated protocol-22 content checkout. Content and build both declare protocol
  22; this is publication drift, not a protocol disagreement.
- Real TUI probe: exit 0, 23 frames, 40.977 s, widths 100 -> 68 -> 112.
  `USER_ANCHOR_02` is the middle visible user block and remains on terminal row
  12 before resize, after narrowing/refit, and after widening/refit.
- No Rust tests were added.

## Operational state

- The live harness cleaned up its server, client, fake endpoint, and relay.
- Temporary trace files and probe scripts were removed after evidence capture.
