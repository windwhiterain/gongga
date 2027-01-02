# A drawing frame carries its own row

Date: 2026-12-25
Branch: `fix/frame-carries-its-row`

## Report

Answers and tool rows landed out of transcript order and piled at the tail of the
history pane: an older row drawn after a newer answer, a live tool call and its
result never drawn at all, the same answer drawn twice.

## Root cause

The transcript row reached a front-end as a window-scoped `Row { window, index }`
stamp that had to precede the drawing frames of that row. Three client paths
emitted drawing frames with no stamp:

- `show_row`'s `held.contains(row)` branch (a done frame for a row a page already
  placed) called `handle_event` with no stamp;
- `open_part` (a running part restated by a fill) sent `rewrite` + `stream` with
  no stamp;
- `PipeFrontend::refit` (a width change restating every body) sent `Document`
  with no stamp.

A block created without a stamp keeps `index == 0` forever: `Log::attach` treated
index zero as "the newest live object" and appended it after every indexed row.
Index zero is also outside the client's counted prefix, so the row dangled at the
tail while the interval asked for it again — hence the duplicate.

Two more defects of the same kind: `Log::is_completed` remembered a stream *key*
for the life of the window, and a provider that reuses a call id (`c:<id>`,
`t:<id>`) made the next turn's call and result silently dropped; and
`Log::entry_by_key` found a block by scanning the ledger, so a key naming two
blocks flipped whichever it reached last.

## Fix

- `RenderMessage::{Line, Stream, Document, ToolCall}` carry `index`; the `Row`
  frame is gone. `WireSink` holds the per-window row the client stamps around a
  row's frames and writes it into every drawing frame it builds, so a frame cannot
  be emitted without it. `Answer` keeps the row so a width refit restates the same
  one.
- `Log` places a block once, at its transcript row: indexed blocks are an ascending
  prefix and index-zero live objects the suffix, a slot is found by binary search
  on the row number, a row the run already holds is dropped (one index, one
  object), and existing blocks are never reordered. `Log::attach` lost the
  in-history "ordered" re-place, `entry_by_key`, `is_completed` and `complete_key`.
- `Log::insert_page` places the client's ordered page at `before` whole; the
  client owns deduplication, so the front-end no longer scans the run for
  duplicate rows.
- `Relabel` and `Rewrite` address the open stream by key; `describe` and
  `document` address the block by key when a stream is open, else by row.

## Evidence

- Real window, fresh home: `.dev/live/20261225-150728` (`single-stream`), rows
  drawn in transcript order.
- Real window, a home with history, two live turns: `.dev/live/20261225-150842`;
  the final frame holds `❯ NE`, `$ send_message`, `→ accepted`, `◇`, `▸ exec·bash`,
  `✓ 1.0s`, answer, `↳ resume`, `◇`, answer, `❯ TWO`, `$ send_message`,
  `→ accepted`, `◇`, answer — the same order as the sqlite rows 43..57. The run
  before the fix (`20261225-143348`) had `47/48` (the tool call and its result)
  missing.
- `uv run --no-project python scripts/tui_gate.py`: 17 cases, 0 failures.
- `bash scripts/desktop_selftest.sh`: PASS.
- `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `scripts/submodule_clean_check.sh`, `scripts/git_check.sh`,
  `scripts/server_dry_run_selftest.sh` (PASS · server-dry-run · 4998f21d),
  `scripts/skill_contract.sh`, `scripts/python_check.sh`: exit 0.
- `cargo test -p gongga-tui --lib`: 10 passed; `cargo test -p gongga-client
  render_wire`: 4 passed.

No Rust test was added. No live home was modified.
