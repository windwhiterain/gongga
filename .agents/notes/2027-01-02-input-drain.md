# User input rows stuck in `waiting_rows` (2027-01-02, session `perf`)

## Symptom reported by user
After client/UI changes were evolved to live, about half of TUI user input rows were
missing from the conversation window. Server DB check confirmed user messages were
stored and `send_message` accepted; the loss happened in client -> pipe placement.

## Root cause (`crates/client/src/lib.rs` interval gate)
`show_row` parks any complete row with `row > window.held.hi + 1` in `window.waiting_rows`
("buffer rows above transcript gaps") and only advances `held.hi` for rows that join in
order. While an open streamed row (`row = 11`) is still writing (`window.joining = Some(11)`),
higher rows written by concurrent commands (`row = 12..33`) can arrive first and park in
`waiting_rows`. `announce_transcript` on `Event::Transcript { index: 11 }` then closed
`joining` and set `window.held.hi = 11` **without calling `drain_waiting_rows`**. The
later `done` event for row 11 hit `if window.held.contains(row) { ... return; }` which
also never drained `waiting_rows`. `held.hi` stayed pinned at 11 below parked row 12,
so rows 12..end parked in `waiting_rows` permanently — every subsequent complete user
input row (and command row) stopped reaching TUI while `!done` streaming Assistant deltas
continued to paint.

Why our burst/socket changes exposed it: `cc29bbe1` enlarged UDP socket buffers and
drained ARQ `inbox`/`out_rx` plus up to 64 wire messages in one runtime burst. Tightly
batched wire delivery makes neighbor command rows written while an Assistant row is
still open consistently arrive before that open row's closing stamp/done event.

## Instrumented proof (temporary debug build, eprintln per `show_row` branch)
On identical scenario (one session, 1 initial prose + 11 prose submitted during open
turn, DB rows 1..45 with 12..33 command pairs and 34..44 the 11 queued user input rows):
- Before fix: rows 12..33 logged `park_gap`, then `held.hi` became 11, then row 11 logged
  `skip_held`, rows 34..44 logged `park_gap`. Client emitted only `prose-00` `Line` (1/12
  user rows); 0 frames for rows 12..44. Reproduced identically on pre-session `old` client
  build too — latent pre-existing invariant gap exposed by tighter burst delivery.
- After fix: `announce_transcript` calls `drain_waiting_rows` right after its `held.hi`
  advance, and every external `show_row` call goes through `show_row_and_drain`
  (`drain_waiting_rows` itself still calls `show_row` directly so a long run never
  recurses). All rows 1..45 drawn in order: 12/12 user `Line` frames at indices
  8 and 34..44, all 11 command pairs 12..33, both final assistant `Document`s 11 and 45.

## Live rollout note
B2(1) server-only staged stamp `20270102-122120` (`.worktrees/evolve-b2-server`) was NOT
swapped (released lease via `evolve clean`). Live server was independently evolved by
session `why delayed channel output so much` to pid 26480 from
`.worktrees/channel-input-evolve/.dev/evolve-20270102-121545/` (commit `2084004d`, includes
B1). Our rollout for this fix uses client-only evolve (`parts: ["client"]`) so live TUI
and server are not restarted.
