# Transcript-indexed page merge and stable scroll bounds

Date: 2026-12-23
Branch: `fix/tui-scroll-bounds`
Status: superseded by `.agents/notes/2026-12-23-offset-invariant.md`; the offset
compensation described below was an invariant violation, not an approved rule.

## Invariants

- Every transcript index owns exactly one render object, in strictly increasing
  transcript order.
- A drawn history row is `top - offset`. When a page inserts before the visible
  suffix, `Δtop == Δoffset`, so the reader's screen row is unchanged.
- A wheel or page key clamps against current `first`/`max_scroll`, never stale
  geometry from the previous frame.

## Root cause

`Newer.at` was only a ledger ordinal. Live rows, `Drop`, and replay pages can
change the ledger while a fill is in flight, so the client's held-object count and
the TUI's actual object order diverged. A late page could be inserted after newer
live rows or duplicate an index. Page/drop mutations also left pane bounds stale
until the next frame, so an immediate scroll gesture clamped against old geometry.

## Fix

- `PastRow::{Call,Line,Block}` carry their transcript `index`.
- `RenderMessage::Row { window, index }` stamps live objects; the stamp is reset
  after each numbered event so it cannot leak onto later unnumbered deltas.
- `Log::insert_page` merges page rows by index, skips an index already in history,
  and inserts before the first newer or unstamped live block.
- Inserted pages move the suffix `top`; `Panes::insert_page` compensates a scrolled
  `offset` by the same row count.
- History mutations refresh pane bounds immediately.
- Existing `pin` behavior is unchanged.

## Evidence

- `cargo build`: exit 0.
- `cargo check -p gongga-client -p gongga-tui -p gongga-desktop`: exit 0.
- `cargo test -p gongga-client render_wire::tests`: 4 passed.
- `cargo test -p gongga-tui --lib`: 10 passed.
- Full real TUI gate: 17 cases, 0 failures.
- Real 10-turn `keep_rows=20` client/TUI run exercised `Drop`, `Older`, and `Newer`
  races while scrolling; history no longer collapses to a single row.
- Default `keep_rows` real run retains all four turns and returns to the newest
  message after scrolling.

No Rust test was added. No live home was modified.
