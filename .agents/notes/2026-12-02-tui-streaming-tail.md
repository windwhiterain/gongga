# TUI streaming tail handoff (2026-12-02)

## Objective

The user requires the active streaming block to live outside each window's sealed-history `Vec`, to be rendered separately, and to remain visible at the newest position while history scrolls. This followed two regressions:

- after scrolling down, newest messages did not return because `Log::held` used the server sink as the Newer anchor;
- a late Newer page could land after a newer live block, making the streaming row appear several messages earlier.

All builds in this session used `mbx`; no bare `cargo` build was run.

## Completed and verified before the current WIP

- Per-window stable block IDs replaced the global entry vector and global reindex.
- `Log::held` now uses the first/last cached block edges rather than the server sink.
- A late Newer page is inserted at its seq position with `partition_point`.
- Live verification for the Newer anchor passed: `.dev/verify/newer-anchor-frames.txt`.
- Earlier per-window Log verification passed with 156 frames and zero duplicate user-message rows: `.dev/verify/window-log-refactor-frames.txt`.
- Client tests: 7 passed. TUI tests: 10 passed (before the current streaming-tail WIP).

## Current WIP (committed as a checkpoint, not finished)

- `crates/client/src/window_index.rs`: `Ledger` now has `streaming: Vec<u64>` beside sealed `blocks`.
- `crates/tui/src/log.rs`:
  - stable storage remains `HashMap<BlockId, Entry>`;
  - `attach` seals into the ordered history Vec;
  - `attach_stream` keeps active blocks in `Ledger.streaming`;
  - `shift` ignores active streaming blocks;
  - `seal` moves a streaming block into history;
  - `document(..., done = true)` moves into history;
  - `held` includes streaming edges.
- This WIP is incomplete: active streaming blocks are currently excluded from `Log::window` / `rows` rendering, so they can disappear until the render split is finished.
- No build or test has been run after the streaming-tail storage changes.

## Next action

1. Add `Log::streaming_rows`, `streaming_window`, and streaming hit-testing.
2. In `crates/tui/src/render.rs::draw_rows`, reserve the bottom rows for streaming output, use the remaining height for sealed history, and always append the active streaming tail.
3. Route clicks/wheel in the streaming tail through `Screen::item_at` / `Screen::box_at` in `crates/tui/src/lib.rs`.
4. Ensure trim/anchor/room use the history height, not the full pane height.
5. Run `mbx build`, `mbx test -p gongga-client`, `mbx test -p gongga-tui`, then an L3 slow-stream + scroll scenario.

## References

- @file(crates/tui/src/log.rs)
- @file(crates/tui/src/render.rs)
- @file(crates/tui/src/lib.rs)
- @file(crates/tui/src/panes.rs)
- @file(crates/client/src/window_index.rs)
- @file(docs/notes/tui-log.md)
- @file(.dev/verify/newer-anchor-frames.txt)
- @file(.dev/verify/window-log-refactor-frames.txt)
