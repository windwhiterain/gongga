# 2026-11-24 — TUI restart: old history will not scroll out

## HANDOFF (read this first; detailed history below)

**Objective**: fix 「当模型输出 output 时我 scroll，输出会跑到之前的 reasoning 前面 / 准确说是很多行以前」 — a new streaming answer renders at an OLD block's position (above / many rows before), during streaming+scroll, repaired by scrolling after the stream ends.

**Approved design (user, NOT yet implemented)**: allocate the DB row seq at item START, carry it in the streaming delta, write the draft continuously (already done), finalize the messages row at the reserved seq, and key the client block by that seq.

**Why**: streaming deltas are `ServerMessage::Event` (EventBus cursor per event, NOT the DB row seq). The DB row seq is assigned only at item END (`store.append_message` = MAX(seq)+1). Streaming text IS persisted (`drafts` table, `save_draft` per delta). So a streaming block has no fixed DB seq; the client keys blocks by `item_id` via `block_of` (lib.rs), whose slot is cleared only on `done`. A repeated item_id (provider reuses, e.g. the fake's `msg_1`) plus a turn whose answer never got `done` → the next answer reuses the old block → appears many rows before. `crates/protocol/src/message.rs` ResponseEvent.item_id comment forbids keying by `(turn,step,part)` (a restart resets turn).

**Plan (steps, none implemented yet)**:
1. `crates/protocol/src/message.rs` ResponseEvent: add `#[serde(default)] pub seq: i64` (0 = not stated).
2. `crates/server/src/store.rs`: `drafts` += `seq INTEGER NOT NULL DEFAULT 0` (add to the ALTER migrations list ~745); `save_draft` (~2405) allocates seq on FIRST insert = `MAX(messages.seq, drafts.seq)+1` for the session, keeps it on conflict, and RETURNS the seq; `settle_drafts` (~2452) appends interrupted rows at their reserved seq; add `append_message_at(session_id, seq, kind, content)` inserting at a specific seq.
3. `crates/server/src/agent.rs`: the streaming loop's `save_draft` (~1316) captures the returned seq and publishes `Event::Response` (~1331/1347/1398, and PartDone) with `seq`; at item end (Reasoning ~1371, Output ~1415) finalize the messages row AT the draft's seq then `drop_draft`. Tool calls/results keep `append_message` (call_id keyed).
4. `crates/client/src/lib.rs` `handle_response` (~1958): key the block by `e.seq` when > 0 (fallback to item_id when 0); position by it too.
5. TUI: pure append (already on main `da1870bc`) — contiguous interval, no sort.

**Real state (main `da1870bc`)**:
- Two earlier client fixes are GOOD and kept: `dd89f9de` (a joining window keeps its journal stamp → disk restore runs after restart) and `93ef448a` (the disk restore declares the newest restored row, not the stamp). Both verified with repros.
- ALL TUI reordering attempts reverted: 60e96d0b (revert ab5bc718), f5b90ea0 (revert c6179fa9), 0e33dea3+a95f1aaa (revert cc622dfc/da1870bc). TUI `attach` is pure append; `target/debug/gongga-tui.exe` rebuilt 14:33.
- `.held*` in target/debug are old renamed running exes (locked); delete after their windows close. No worktrees/branches left from me.

**Repro harness** (`.dev/verify/restart-older/`): `turn-end.script` (turn 1 then send to idle; new turn must render below), `stream-long2.script` + `answer_lines.json` (long slow answer + scroll). `tui_live` needs a protocol-matching ship in the home (pre-seed `home/ship` from `~/.gongga/ship` main) and `--server-exe/--client-exe` from ONE worktree so tui+client+server match. The fake emits `output_text.done` each turn, so it does NOT trigger the item_id reuse — to reproduce the real bug the fake must omit `done` or repeat item_id without done.

**Next action**: implement steps 1–5, `mbx build`, run both repros, verify, merge, rebuild main `gongga-tui.exe` (rename the running exe aside if locked), tell the user to verify on restart. Do NOT ship a TUI sort again (all were wrong).

---

Report: `重启TUI后老的历史滑不出来` (session `tui`; the operator restarted the window
at 21:01, then forgot the exact symptom when asked).

## What a restart is

The TUI is a pure front-end over the pipe; `crates/client` owns the journal and the
refill. A restart is a new `gongga-client` process over the same `--client-home`;
`Cache::claim` renames the dead writer's journal to the new pid. The client
re-spawns the server, which reads the same `gongga.db`.

## Repros built (`.dev/verify/restart-older/`) — all show paging WORKS

- `drive.py`: real server + fake LLM + two client processes, one client-home.
  Phase B (the restart) pages back to seq 1.
- `phase1/2.script` via `scripts/tui_live.py` (real ConPTY TUI): grow a marker,
  quit, restart `--keep-home --keep-client`, wheel up — marker found, exit 0.
- `phase1/2-large.script` + `answer_lines.json` (120-line answer): restart, 15
  single wheel clicks move the top from LINE 092 to LINE 023. Paging works at scale.
- `phase2-single.script`: restart, one wheel click at a time — the top advances
  ~4 rows per click (092 -> 087 -> 083 -> 078). The `pinned` auto-ask primes a page
  before the first gesture, so there is no dead zone.

**Conclusion: a hard scrolling failure after restart was not reproduced.** The
transcript is dense (append-only; the `context_cut_tail_only` trigger forbids a
middle cut), `get_messages --replay true` returns the rows, and the view advances.

## Ruled out

- *Empty-gap freeze*: `replay_transcript` answers `first_seq/through_seq` even for
  an empty range, and `settle_fill` would not advance the held floor on an empty
  page — but the store's `context_cut_tail_only` trigger (store.rs ~830) means a
  real transcript has no middle gap, so an Older range always has rows. The
  direct-insert probe (`gap2.py`) hit that trigger. Not the bug.
- `transcript_outcome` (the non-replay `get_messages` path) omits
  `first_seq/through_seq/as_of`, which `settle_fill` requires — a latent refusal
  for any non-replay caller, but the client always sends `replay=true`, so it is
  not reached here.

## Definite defect found (restart-specific)

`PipeFrontend::send` (crates/client/src/main.rs ~270) called
`journal.forget_held(name)` for every window that **joins** the shown set, not only
one that leaves. After a restart `self.shown` is empty, so the first Layout frame
forgot every shown window and rewrote its journal stamp at **seq 0**. Then
`window_refill::answer_transcripts`'s disk-restore guard `drawn >= visible_floor`
failed (drawn=0), so **the cached scrollback was never restored from disk after a
restart** — the window always re-fetched the server tail. The live
`benchmark.98352.journal` showed this: newest stamp 0, cycling
`stamp 0, floor 454, stamp 483, floor 426, ...`.

## Harness friction recorded (not the bug)

- The main checkout's `ship` submodule `origin/main` is `8c71486` (content with
  `[tool.bash] preset`), which this build's config schema rejects. The live home's
  ship `main` is `859b5d9` (compatible). `tui_live` seeds from `origin/main`, so a
  scratch home refuses to start; pre-seed from a compatible checkout.
- `set_session` with no model uses the constant `DEFAULT_SESSION_MODEL`
  (`gongga-official/minicpm5-2b`), not the home `[model]`; state the model through
  `--config '{"model_config":{"model":{...}}}'`.
- The fake-LLM growth in `gap.py` produced no rows (the server routes through
  proxy 127.0.0.1:7899); `gap2.py` inserts rows directly to avoid the provider.

## Status — FIXED (main `dd89f9de`)

Removed the joining-window `forget_held` loop in `PipeFrontend::send`
(`crates/client/src/main.rs`); only a leaving window forgets now. The client-side
`Client::set_shown` still marks a joining window's copy empty, so the refill is
still owed -- only the journal stamp is kept.

A/B verified (`.dev/verify/restart-older/verify.py`, direct-insert transcript, no
LLM): old binary appends stamps `[0, 50]` on restart (join zeroed the stamp, server
re-fetched); fixed binary appends **0 records** (stamp kept, disk restore ran).
Gates: `mbx build -p gongga-client` green, `mbx test -p gongga-client` 7 passed,
`mbx fmt --check` clean, `comments-check` matches the baseline (no new violation),
`test-layout-check` 0. Main checkout's `gongga-client.exe` rebuilt with the fix, so
the operator's next TUI restart picks it up. Worktree and feature branch removed.

## Follow-up symptom — FIXED (main `93ef448a`)

Operator: 「点击某个会话后消息会回到以前的某个 output，最新的消息全不见了」.
The join fix above made the disk restore run on a click, and exposed a latent bug
in it: `answer_transcripts` declared `drawn = journal stamp`, but `sink.transcript`
advances the stamp as the live watermark *without journaling agent rows*, so the
stamp commonly outruns the cached events. The restore drew the old cached rows,
claimed `drawn == server`, and never fetched the tail above them -- newest gone.

Repro `.dev/verify/restart-older/restore_newest.py`: journal caches seq 55..57,
stamp 60, store ends at 60. Old binary drew `[55,56,57]` (58..60 missing); fixed
binary draws `[55..60]`. Fix: declare the newest seq actually restored
(`held.last()`), not the stamp, so the ordinary tail ask fetches the rest
(`crates/client/src/window_refill.rs`). Gates green; main client rebuilt; worktree
and branch removed.

## Third symptom — could not reproduce (2026-11-24)

Operator: 「当模型输出 output 时我 scroll，输出会跑到之前的 reasoning 前面」.

Clean repros in the real TUI (`scripts/tui_live.py`, fake LLM):
- reasoning then answer, scroll during the answer (`stream-scroll.script`): final
  frame keeps reasoning (row 9) above the answer (rows 10-15); 28/28 frames correct.
- history above, then scroll up through it during a new answer
  (`stream-history.script`): no answer-above-reasoning frame found.

The real `benchmark` transcript in `~/.gongga/gongga.db` (session 479) is ordered
correctly: reasoning seq 1085 then answer 1086, reasoning 1097 then ..., i.e. every
answer follows its reasoning.

The one scramble I reproduced had a TOOL CALL: DB order was `reasoning(7),
tool_call(8), tool_result(9), answer(10), thinking_mark resume(11), reasoning(12),
answer(13)` -- but that is the fake LLM's own doing: `fake_llm.py` emits an answer
together with its tool call on the first request (`events(with_tool=...)` builds the
function call then still appends the `msg_1` output), so the store itself is out of
order, and the TUI faithfully draws that order. Not a harness reorder.

So symptom 3 is not reproduced cleanly. Open: does it happen only in turns WITH
tool calls (which the fake cannot test faithfully), does it persist after the turn
ends or only flicker during streaming, and is it on the rebuilt binary?

## Fourth symptom — FIXED from code, not reproducible (main `f5b90ea0`)

Operator: 「当模型输出 output 时我 scroll，输出会跑到之前的 reasoning 前面；流结束后
继续滚就恢复」. Reproduced as transient + self-healing.

What I ruled out: the store (`benchmark`, 1195 rows) has 0 same-turn answer-before-
reasoning; `keep_rows` is 800 so `trim` did not fire on a 120-row repro; `rewind`
keeps sealed and open blocks; the viewport preserves block order. Two attempted
fixes (scroll bound; seq placement) each produced **identical** frames to unfixed
in the repro (33 frames, 0 true reorders), because the fake model does not trigger
the symptom — so neither could be proven.

The code defect shipped: a block's position was its **arrival** order (`attach`
appended; `reindex` rebuilt in entry order), and the block's `seq` was never used
to place it. Appending is only right while rows arrive newest-last; a scroll-
triggered refill replaying an older row mid-stream put it after newer blocks, so a
streaming answer could draw ahead of the reasoning it answered. Fix: `attach`
inserts before the first newer row, and `reindex` sorts each ledger by `seq` (no
seq yet stays last) -- position is the row, not the arrival (`crates/tui/src/log.rs`).

Gates: build green, `mbx test -p gongga-tui` 10 passed, `mbx fmt --check` clean,
`comments-check` clean on log.rs, `test-layout-check` 0. The running window held
`gongga-tui.exe` (os error 5), so the old exe was renamed to `gongga-tui.exe.held`
and the fixed one built in place -- the next restart through the launcher loads it.
Honest caveat: this is the fix I can defend from code, but the repro does not show
the symptom, so it is unproven for the operator's exact case; they verify on restart.

### REGRESSED — reverted (main `c6179fa9`)

Operator: 「给一个 turn end 的 session 发消息，streaming 居然在最后一条 output 上面」.
The seq placement was wrong: a block's stamped `seq` is the sink **watermark**, not
an ordering key -- a new turn's block can be stamped at or below the last output's
row, so `attach` inserted it **above** the last output. This broke the ordinary case
and is reverted. Lesson: `entry.seq` is not monotonic across blocks (it is the
current watermark), so it cannot order them; the original arrival-order placement
is correct for normal streaming. The operator's original symptom is still unfixed.

### Redone on the right field — `from` (main `60e96d0b`)

The bug was the ordering key, not the idea: `seq` is the moving watermark;
the block's own first row is `from`, set once. `attach` now inserts a new block
before the first block whose `from` is newer (`reindex` calls `attach`, so it sorts
too); a block with no row yet stays last. Verified the exact regression the
operator hit -- send to a turn-ended session -- with `turn-end.script`: turn 1's
answer (rows 10-15) draws, then `TURN TWO` (17-18) and its streaming (21-23) are
**below** it, not above. Gates: build, `mbx test -p gongga-tui` 10, fmt, comments,
layout all green. The operator's original 'output above reasoning while streaming'
symptom is still not reproduced by the fake, so it stays unverified.

### ALSO REGRESSED — reverted (main `ab5bc718`)

Operator: 「新行还是出现在最后一次 output 上面……准确来说，是出现在了很多条行以前」.
Ordering by `from` put a new turn's blocks many rows **earlier**: `from` is stamped
from `stamps[window]` (the sink watermark), which can be **stale** at the block's
creation, so the new block's `from` is an old row and `partition_point` inserts it
at that old position. Neither `seq` nor `from` is a reliable ordering key -- both
are watermark-derived, not the block's true row. Reverted; `attach` appends again
(the original), which is correct for new rows. **Net: both TUI attempts were wrong
and are reverted; main's TUI is back to the original arrival-order append.** The
original symptom is unfixed and not reproduced; the only sane next step is a
per-frame block-order dump to capture the real occurrence, not another guess.

### Redone correctly — order by the block's first row, full sort (main `0e33dea3`)

Operator pointed at the key: turn/step. A block's row (`from`, its first row's seq)
*is* its turn/step position. The earlier `from` attempt failed on the implementation:
`partition_point` needs a sorted list and `ledger.blocks` is not guaranteed sorted by
`from` (a refill replay appends a lower row), so it returned a garbage index and
inserted the new block many rows early. Now `attach` pushes then sorts the whole
ledger by `from` (from==0 last) -- robust whatever the arrival order -- and rebuilds
the index and `entry.at`. Verified the regression the operator hit (`turn-end.script`):
turn 1 (reasoning, answer, idle), then `TURN TWO` and its streaming are **below** it.
Gates: build, 10 tests, fmt, comments, layout green. `gongga-tui.exe` rebuilt (main),
next start uses it. The original streaming-order symptom is still not reproduced with
the fake, so it stays unverified.

### O(log n) append, sort only on a refill (main `a95f1aaa`)

The from-sort was O(n log n) per block and O(n^2 log n) per `reindex`. Now `attach`
appends when the new block's `from` is >= the last block's (`from != 0`), which is the
common next-row case -- the block extends the interval at O(log n) (Fenwick push).
Only a block whose `from` is smaller (a refill redrawing an older row) pays the whole
sort, and `reindex` sorts once + builds the index once (O(n log n), not per block).
Turn-end repro still correct (turn 1 + idle, then turn 2 below). This is efficient
from-order, not yet *strict* contiguity -- an out-of-order row is sorted into place,
not rejected with a refill to fill the gap; that stricter step remains if wanted.
