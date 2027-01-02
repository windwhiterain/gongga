# A width change must re-place history and keep the centre message where it was

Date: 2026-12-26
Branch: `fix/resize-center`

## Requirement

When the pane's width changes, history is re-placed (every block re-wrapped and the
run laid out again), and the message at the middle of the window keeps the screen
row it was rendered at.

## Two holes found

1. **`block_for_index` never found a held block.** `slot_of` answers "the slot an
   absent row takes" (it returns `None` when the index is already held), and
   `block_for_index` built on it with `slot_of(...)?` and a `== index` check that
   can never be true. So `Log::document` (a restated document: the client's
   `Columns` refit after a width change, or a done whole-body frame) and
   `Log::describe` never found the history block: they allocated a new block and
   attached it as an open stream, and the history block kept its old rows. In the
   real TUI a narrowed window therefore drew pre-wrapped rows cut at the new width,
   with the run never re-placed (`wide` fixture: `DOC` lines still 30 rows at 42
   columns, no document frame applied).
   Fix: `slot_of` returns `Option<(slot, held)>`; `attach` drops when `held`;
   `block_for_index` returns the held block. A restated document now replaces the
   block's rows and calls `place_run`, so the blocks after it follow its height.

2. **The resize anchor was a visible *user* block nearest the middle.** Most
   viewports have no user message in view, so the anchor was usually `None` and
   nothing restored the reading position; and for a block whose rows changed, the
   anchor kept its top row, not what the operator was reading.
   Fix: `Log::Anchor { block, inner, rows, row }` -- the block whose rows cover the
   viewport's middle row (whatever its kind), the row inside it and the block's row
   count when read, and that row's screen row. Restoring maps the same share of the
   block's rows (`inner * new_rows / rows`, rounded) back onto that screen row, so
   a re-wrapped message stays where it was read. `resize`/`anchored_offset`/`resize_anchor`
   and `Pane::resize_anchor`/`drawn_anchor` use it; `tui-log.md` updated.

## Evidence (real TUI 100x30, own home copy)

Fixture `wide`: eight 30-line assistant documents (rows 6..13); at 100 columns each
line is one row, at 70 columns two, at 60 columns three (42 content columns).

- 100 → 70 → 100 (width only): the centre row (content row 9) shows `DOC 04 line 22`
  in the frame before, at 70 columns, and after widening back; content row 1 is
  `DOC 04 line 14` before and after. Before the fix the 70-column frame still drew
  the 100-column rows cut at the width and no re-place happened.
- 100 → 60 → 100: centre row `DOC 04 line 22` → `DOC 04 line 22` → `DOC 04 line 23`;
  the one-line drift is the pane height dropping 17 → 15 (the command hints wrap at
  60 columns) and integer rounding, not the anchor.
- `dangling-row/probe` first open still lands on its newest rows (`→ cloned 918
  row(s) ...`), no bottom hint; `.dev/fill-edge-check.sh` PASS · 22s.
- `scripts/tui_gate.py`: 18 cases, 5 failures -- the same 5 fail on main before this
  change (`replace_does_not_move_view`, `tool_result_expands_once`,
  `tool_call_expands_once`, `command_expands_in_reservation`,
  `rowless_stream_never_enters_history`).

## Gates

`cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check` (13/0),
`cargo test -p gongga-tui --lib` (10), `cargo test -p gongga-client --lib` (5),
`bash scripts/head_refill_selftest.sh`, `submodule_clean_check`, `git_check`,
`skill_contract`, `migrate_chain_check` -- see `.dev/verify/<sha>-resize-center.json`.

## Evolve

Evolved live at 06:24 UTC, stamp `20261227-062404`, `parts [client, ui]`, from
`.worktrees/resize-center` (branch `fix/resize-center`, merged as `01aa6915`); the
window runs `.worktrees/resize-center/.dev/evolve-20261227-062404/gongga-{tui,client}.exe`
(TUI 75164, client 83504; server `<home>/bin/gongga-server.exe`, parent 75164).
That worktree stays until the next evolve; `.worktrees/open-bottom` is still alive
only as the console supervisor (TUI 36256).
