# A newly opened window is not at its newest row, and the wheel down is inert

Date: 2026-12-26
Branch: `fix/open-bottom` (merged as the commit named below)

## Report

The operator opens a window on a long session (their own, or the `dangling-row/probe`
copy of its trajectory) and the pane does not land at the bottom: its last visible
line is somewhere inside the newest text block. Wheel down changes nothing; wheel
up scrolls, and wheel down returns to the same wrong place. Stable.

## Root cause: a block grew after the run was placed

`Entry::rows()` for a fitted document block is `styled.len()`. A page entry
(`Log::insert_page` → `page_entry`) is built at the ledger's width, which is 0
before any frame has measured the pane: `fit_document(0)` leaves **one placeholder
row**. The first layout (`lay_out` → `rebuild` → `reflow` → `layout`) then hits the
document arm of `Entry::layout` and returns without styling the rows, so
`place_first_layout` computes every position with the document at one row — and
every block after it sits one row apart.

The rows appear later, at draw time: `Entry::ensure_links` (called only for the
blocks a frame draws) sees `document && links_stale` and sets `styled =
document_lines(document_rows)` — 73 rows for the answer that is row 917 of the
probe session. Nothing re-places the run: `bounds` (and so `max_scroll`) still ends
at the last block's stale position, which is 72 rows above the drawn end.
`pane.offset = max_scroll` with `follow = true`, `from_bottom() == 0` (no bottom
hint), so the pane is "at the bottom" of a bound that excludes the tail of the
document and the three blocks after it (918, 919, 920), and wheel down clamps to
`max_scroll` → no change, no frame.

The same hole explains any "first open is short of the bottom": it needs one text
row long enough to be a multi-row document near the end of the first page — which
is every session whose last answer is long. It is also why the earlier `Replace`
offset fix (`ca708bf6`) and the refill work did not cover it: the client's interval
was right; the TUI's own bounds were wrong.

Evidence (real TUI 100x30, own home copy, script `.dev/open-bottom.script`):

- opened pane last line was the 3rd line of row 917's text, with no bottom hint;
  wheel down 6 → **no frame**; wheel up 3 → a frame with `↓ bottom · Ctrl+↓`;
  wheel down 3 → back to the same wrong frame.
- temporary dump in the TUI (`draw_rows`) at that moment: `pane off=3 first=-40
  max=3 follow=true last_height=17 last_rows=60`; ledger `idx=917 pos=16 rows=73`
  followed by `idx=918 pos=17 rows=1`, `919 pos=18`, `920 pos=19` (positions from
  the one-row placeholder); `bounds first=-40 rows=60` = 20 - (-40), ending at the
  last block's stale position.

## Fix

`Entry::layout` now styles a fitted document when it is laid out for the first time
(`measured == 0`, i.e. the block was fitted at width 0 and no frame has measured it):
its rows exist before `place_first_layout`/`place_run` place the blocks after it.
Link recognition at draw time (`ensure_links` → `document_lines`) produces the same
row count, so a measured block cannot grow under its successors. `tui-log.md`
updated ("A fitted document block is the same: at width 0 it holds one placeholder
row, and the first layout styles its rows before anything places the blocks after
it").

After the fix, the same scripts open at the newest rows (`✓ 411.3s`,
`$ clone_session·dangling-row/probe·dangling-row`, `→ cloned 918 row(s) …` for the
probe session; the last tool row and its error line for `dangling-row`), no hint;
wheel down is inert because the pane is at the bottom; wheel up 3 / down 3 returns
to the same bottom frame.

## Checks

`cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check` (13/0),
`cargo test -p gongga-tui --lib` (10 passed), `cargo test -p gongga-client --lib`
(5 passed), `bash scripts/head_refill_selftest.sh`, `bash scripts/submodule_clean_check.sh`,
`bash scripts/git_check.sh`, `bash scripts/skill_contract.sh`, `bash scripts/migrate_chain_check.sh`
(all exit 0; see `.dev/verify/<sha>-open-bottom.json`).
