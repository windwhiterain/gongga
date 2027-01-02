# handoff keeps nothing: one note, once

Round of 2026-11-24, after the `benchmark` session woke up to the note twice and to a
user line ahead of it.

## What was observed

Session `benchmark` (id 440) after its ninth handoff:

- index 6 `tool_call` — the handoff call, its `arguments.cmd.args.note` 9056 chars;
- index 7 `tool_result` — the answer that closed it;
- index 8 `inject` — `why no tool call no answer text?`, queued 10:43:00, **before** the
  handoff started at 10:43:05;
- index 9 `text` — the same 9056 chars again.

The note was read twice (once as the kept call's argument, once as its own message),
and the user's line landed ahead of it because `deliver_pending` delivers the inbox in
`pending_tasks.id` order, oldest first: the note was queued *after* it.

## The decision (user's)

1. Keep no in-flight call. Empty everything. Only one note may appear.
2. The note does not go through the inbox, but must still trigger the first prompt.

## What the server now states

- `Store::append_message_conn` refuses a `tool_result` whose `tool_call` is no longer in
  the transcript. A cut takes both; an output without its `function_call` is a request
  no provider accepts. `Agent` skips the announce and the `ToolAnswer` chunk for a
  refused answer.
- `Store::write_first_prompt` writes a first prompt into a session the running turn just
  emptied, as a `text` row (index 6: `append_message_conn` already reserves 1..5 for the
  head), and resets the live compact lineage the previous one owned.
- `commands::deliver` takes that path when the turn is busy, the message is a first
  prompt, and the transcript is empty. Queued, it would wait behind whatever was
  written against the transcript that was cut.

## What the skill now does

`ship/skills/handoff`: copies every row into the mentor, verifies, deletes every row
(the call it runs included), and sends **one** message — the opening instructions
(which used to ride on the refused answer) followed by the note. `kept_call` is gone
from the report; the archive still gets the call and the answer that closes it, or a
mentor could not be asked.

## Evidence

- `ship/skills/handoff/test_handoff.py` (run as `scripts/handoff_selftest.sh`): 7 ok.
- Real process, `.dev/verify/handoff-e2e.sh`: real server + fake provider + the real
  skill, one handoff — 13 checks PASS. Rows after the cut: head 1..5, note at 6, then
  only the model's answer; no `tool_call`/`tool_result`; the head's plan roots at the
  note's own `@file`; `live_compact_origin_index` NULL; the request after the cut carries
  the note once.
- `cargo build`, `cargo fmt --check`, `comments-check` (at the baseline: 4 pre-existing
  files), `test-layout-check` (0), `scripts/skill_contract.sh` (PASS),
  `cargo test -p gongga-server` (43 pass, 1 pre-existing red:
  `memory::tests::a_stated_capacity_refusal_counts`, red on main too).

## Publishing order — this is the constraint

The new skill **requires** the new server. Against an older build the answer to the cut
call is appended as a row and the next request fails: the transcript would be broken
for good. So:

1. build and run the new server (this branch merged to main, `cargo build`, restart);
2. only then `scripts/ship.sh -m "handoff: keep nothing but the note"`.

The content commit is `fe558d3` in `ship/`, unpushed on purpose.
