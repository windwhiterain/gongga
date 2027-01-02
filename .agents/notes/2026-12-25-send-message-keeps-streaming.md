# Sending a message must not interrupt the streaming display

Date: 2026-12-25
Branch: `fix/streaming-send`

## Problem

Operator report: 「我给session发消息打断了streaming的显示」. Sending a message to a
session whose answer was streaming froze the streaming region for the rest of the
part, then reset the window when the part completed.

## Root cause

The streaming display was gated by the transcript row interval.

- A sent message writes the command and its result as transcript rows through
  `record_command` (`server/src/net.rs`) while the streaming item's draft has held
  the next index (e.g. 11). The two rows land after it (12, 13) and are announced
  as whole-write `Transcript` watermarks.
- `Client::announce_transcript` closed `joining` for any announcement index >= the
  joining row, so 12 pulled the unfinished row 11 into `held` and cleared
  `joining`. The later Below fill (12..13) moved `held.hi` to 13, so `held`
  contained 11.
- `Client::show_row` applied the interval gate to every event with a row number,
  including streaming chunks: `held.contains(row)` dropped each later delta for 11
  as a duplicate, so the streaming block froze. The fill answer also replayed the
  open part as its whole text, which the client appended to the block that already
  held it: the last frozen frame showed the doubled text.
- When the item's row was finally written at its reserved index 11, `announce_row`
  published `Transcript { index: 11, first: None }` although the transcript ended
  at 13; the client read `index < known` as a truncation, forgot the window and
  refilled it (one full repaint).

## Fix

- `Client::show_row`: a streaming chunk (`!row_done`) is not a row: it is drawn
  whatever `held` holds; the interval gate applies to complete rows only. The
  `joining` mark is still recorded when the chunked row is `held.hi + 1`.
- `Client::announce_transcript`: only an announcement naming the joining row
  itself (`open == index`) closes it; an announcement of a later row says nothing
  about a part still being written below it.
- `Agent::announce_row`: a row written below the session's transcript end is
  announced as a range write (`first: Some(index)`) instead of a watermark that
  moved backwards.
- `Client::settle_fill` / `Client::open_part`: an open-part replay sets the block
  to the text it states (empty rewrite then stream) instead of appending it, and
  the part's row joins `Window::snapshots` so the stream's own events up to
  `as_of` are not applied twice.

## Verification

- `tui_live.py` scenario (fake stream 120 chunks x 80ms, message sent mid-stream):
  frames never stop after the message, the streaming row grows through reasoning
  and answer, no duplicated word row, no repaint above 800 cells after the
  message (no window reset). Run: `.dev/live/20261225-132316/`.
- Shorter stream so the queued message is delivered inside the run
  (`.dev/live/20261225-132402/`): `❯ second message while the answer streams` is
  drawn, the turn finishes idle, no duplicated text.
- `scripts/tui_gate.py`: 15 cases, 0 failures.
- `cargo test -p gongga-client`: 5 passed; `cargo test -p gongga-server agent::tests`:
  12 passed.
- `cargo build`, `cargo fmt --check`, `comments-check --config comments-check.toml`,
  `test-layout-check --config test-layout.toml`,
  `bash scripts/submodule_clean_check.sh`, `bash scripts/git_check.sh`,
  `bash scripts/skill_contract.sh`: all exit 0.
