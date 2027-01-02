# Late newer pages keep transcript order

Date: 2026-12-23
Branch: `fix/tui-newer-page-order`

## Invariant

Every transcript index owns exactly one render object in its window, and render
objects strictly follow transcript index order. Live rows, replay pages,
`Older`/`Newer`, and `FillKind::Below` all preserve that order.

## Root cause

`0735115a` removed transcript position metadata from `PastRow` and changed TUI
page insertion to append at `ledger.blocks.len()`. A late `FillKind::Below` page
therefore landed after live blocks that had arrived while the request was in
flight. The first anchor attempt also exposed a geometry bug: an inserted page
started at the following block's `top`, overlapping and hiding that live block.

## Fix

- `RenderMessage::Newer` carries `at`, the number of older transcript objects
  already held when the page lands.
- `Client::settle_fill` computes `at` from the current held interval for
  `FillKind::Below`; live rows that already joined `held` are counted, while
  newer unheld live rows remain after the insertion anchor.
- TUI `Log::append_page` inserts at that anchor instead of the ledger end.
- Inserted pages start at `insertion_top - page_height`, so they occupy their own
  rows and never overlap the live block that follows them.
- Desktop applies the same window-local anchor and stamps page entries with
  their window.

## Evidence

- `cargo build`: exit 0.
- `cargo check -p gongga-client -p gongga-tui -p gongga-desktop`: exit 0.
- `cargo test -p gongga-client render_wire::tests`: 4 passed, exit 0.
- Real TUI gate `late_newer_page_keeps_transcript_order`: exit 0; final screen
  order was `IDX01, IDX02, IDX03, IDX04` after `IDX04` was already drawn and a
  late `Newer(at=2)` inserted `IDX03`.
- Real server/fake-LLM/UDP-delay-proxy/real-client probe captured a late
  `Newer.at=11` after live transcript objects advanced the held run to 11; the
  page carried the final `t:call_1` result for the already-live result key.
- `cargo fmt --check`, `comments-check`, `test-layout-check`, `git_check`, and
  `skill_contract`: exit 0.
- Default `submodule_clean_check` is red on the user's pre-existing live-home
  `skills/subagent` edits. The same gate passes with a session-owned clean home.

No Rust test was added. No live home was modified.
