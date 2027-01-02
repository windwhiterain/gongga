# Offset invariant

Date: 2026-12-23
Branch: `fix/offset-invariant`
Status: all invariants verified, merged, and evolved live.

## Contract

`Pane::offset` is the absolute history coordinate of the pane's first drawn row.
A drawn row is `top - offset`.

`offset` has two ordinary writers and no more:

1. the operator's scroll gesture;
2. going to or keeping the newest row.

A history interval change is not a scroll. `Older`, `Newer`, `Drop`, live appends,
block growth, and bound changes must not write `offset`. They preserve the reader
by changing block placement around the unchanged viewport, never by moving the
viewport itself.

Width reflow and whole-run replacement may reconstruct `offset` from an anchor
captured from the last drawn frame. That is coordinate restoration after the old
block identities or widths are gone, not an ordinary history mutation.

## Page insertion

When a page inserts at or above the first visible object, the visible suffix keeps
its `top`; the hidden prefix moves up to make room. When a page inserts below the
first visible object, the visible prefix keeps its `top`; the hidden suffix moves
down to make room. In both cases `offset` is unchanged and the first visible row
keeps its screen row.

`Pane::settle` leaves a scrolled offset untouched on ordinary bound changes. When
geometry changes and no resize anchor exists, it clamps once to the new bounds;
when an anchor exists, the anchor-restored offset may remain outside the run and
the viewport pads the exposed side. The next scroll gesture performs the normal
clamp.

## Rejected behavior

`fb61c552` introduced `pane.offset += added as i64` in `Panes::insert_page`, and
`0733a3a4` retained it. That made page insertion a third offset writer and caused
the live scroll jump. The fix removes that write and places the page by moving
hidden blocks instead.

## Evidence

- `cargo build`: exit 0.
- `cargo test -p gongga-tui --lib`: exit 0.
- `cargo test -p gongga-client render_wire::tests`: exit 0.
- Full real TUI gate: 17 cases, 0 failures.
- Real `keep_rows=20` client/TUI run: scroll up, deliver `TURN07` while scrolled,
  scroll back down, `expect TURN07` passed; exit 0.
- `cargo fmt --check`, `comments-check`, `test-layout-check`, and
  `submodule_clean_check`: exit 0.
- Real client pipe probe on the final staged build: 3339 frames, including live
  messages during Older/Newer fills; per-window indexes were unique, gap-free,
  and strictly increasing.
- Real TUI resize replay on the final staged build: `ROW25` stayed on terminal
  row 12 from width 100 to 60.
- Real TUI layout replay on the final staged build: opening a second session kept
  the first pane's `ROW25` on terminal row 12.
- Final live UI evolve: build `4de65780287c`, TUI `55000`, client `63572`,
  `client.lock=63572`, server parent `55000`; server replayed and resumed 3 turns.
