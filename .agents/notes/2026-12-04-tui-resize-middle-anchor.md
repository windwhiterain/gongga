# Resize anchors the middle user block (2026-12-04)

## Objective

When a session pane changes width, re-lay out its blocks and keep the user block
nearest the middle of the current viewport at the same screen row. Appends and
other ordinary updates keep their stable-position behavior. A pane following the
bottom continues to follow it.

## Root causes

- `Log::lay_out` reflowed blocks at a new width, but `remeasure_all` was a no-op.
  Block tops therefore kept heights measured at the old width.
- `Pane::settle` preserved a scrolled pane's numeric offset and clamped it to the
  run. Correct block tops alone are insufficient after reflow, and clamping can
  move an anchor when widening reduces the rows above it.
- Layout can first be triggered by `streaming_rows`, before `draw_rows` settles
  the pane, so resize anchoring must run before the first width-dependent query.

## Changes

- Width changes reflow every history block and reassign tops in drawing order.
  Ordinary appends, seals and labels still leave existing tops alone.
- Before reflow, the log captures the visible user block nearest the history
  viewport's middle and its screen row. After reflow, the pane adopts the offset
  that restores that row.
- A scrolled resize offset may lie outside the run's normal bounds. The history
  viewport pads the exposed side instead of clamping the anchor; the next scroll
  gesture clamps back into the run.
- Hit testing and viewport reports use the same padded coordinates as drawing.
- Documentation records the width-only repositioning and anchor contracts.

## Verification

Evidence: `.dev/verify/9718cb8f-tui-resize-anchor.json`.

- `cargo build`: exit 0, final TUI SHA-256
  `932a328cca03585ff27663af438305c3e72161a7d8b4989b9b504120ecbfe61f`.
- `cargo fmt --check`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 11 skills.
- `bash scripts/ship.sh --check`: exit 0; content and build both declare protocol
  22 and the content checkout is published.
- `comments-check`: exit 1 with 124 violations here versus 128 on clean main
  `9718cb8f`; stable-identity diff reports 0 added violations.
- Real TUI baseline probe: exit 0, 15 frames, 46.21 s, widths 100 -> 68 -> 82 ->
  112 in isolated homes.
- Real TUI fixed probe: exit 0, 17 frames, 49.59 s, same widths and PageUp
  scrolling. The selected middle user block remained on row 8 through the narrow
  and intermediate layouts.
- An isolated 82 -> 112 trace observed `follow=false`, an anchored offset, and a
  non-following settle. The temporary trace was removed before the final build.
- No Rust tests were added.

## Operational state

- All probe servers, clients, fake endpoints and relay processes were started by
  `scripts/tui_live.py`, which cleaned them up on exit.
- The live TUI must be restarted after this branch is merged and main is rebuilt.
