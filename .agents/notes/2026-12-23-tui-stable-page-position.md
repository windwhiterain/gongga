# Page insertion preserves the reader's screen row

Date: 2026-12-23
Branch: `fix/tui-stable-page-position`

## Invariant

A drawn history row is `top - offset`. When a page inserts before the visible
suffix, the suffix `top` and the pane `offset` move by the same page height:
`Δtop == Δoffset`, so `top - offset` is unchanged.

## Regression

`5ea99e79` fixed late `Newer` ordering but inserted a middle page without moving
the suffix. In a contiguous log the rows before the insertion point already
belong to the preceding block, so the page overlapped that block and the draw
walk added an extra row. Existing content jumped, disappeared, or stopped
scrolling correctly.

## Fix

- `Log::insert_page` moves every suffix block's `top` by the inserted page height.
- `Panes::insert_page` captures the first visible object before insertion. When
  the insertion is at or above it, `offset` increases by the same row count.
- The invariant is documented on `Pane::offset`, `Log::insert_page`, and
  `Panes::insert_page`; the module docs state the same formula.
- Desktop remains on the shared `Newer.at` protocol and is unaffected by TUI
  viewport geometry.

## Evidence

- Full real TUI gate: 17 cases, 0 failures.
- `late_newer_page_keeps_transcript_order`: strict `IDX01..IDX04` order.
- `newer_page_above_scrolled_view_keeps_rows`: 21 visible rows kept their exact
  screen rows after a late `Newer(at=2)`.
- `older_page_above_scrolled_view_keeps_rows`: 21 visible rows kept their exact
  screen rows after an `Older` page.

No Rust test was added. No live home was modified.
