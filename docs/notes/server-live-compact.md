# Live compaction, as the server implements it

Clause 3 of the SPEC's Live Compact section is the trigger: the server asks, the
agent writes the summary, and the server commits it with its result. What follows
is how the code keeps that bargain, and the decisions that surprised me.

## The ask backs off

The interval is a threshold, not a switch. With live compact switched on, a step
whose context has grown a whole interval past the last checkpoint queues one
notice; the interval doubles, and the next notice waits for that wider stretch.
An agent that ignores a notice is asked again later instead of at every step, and
one that answers is measured from the checkpoint it just wrote, at the configured
interval again.

The interval in force lives in `sessions.live_compact_interval_effective`, `NULL`
meaning "the configured base", so a restart keeps the backoff. It is raised by
`deliver_pending` and nowhere else: a task the step boundary drops (an incomplete
round, a switch turned off, a context generation that moved) leaves it where it
was, because an ask nobody saw must not raise the bar for the next one.

## A call commits what the transcript says now

A `live_compact` call commits a checkpoint from the transcript as it stands at
the call: the segment starts at the last checkpoint's cutoff (or the origin) and
ends at the newest complete ordinary round, which is kept verbatim. The summary
is the agent's words and carries no row numbers, so nothing has to be frozen when
the ask is queued.

That is what makes the tool usable without an ask: the checkpoint is opened for
every work session, so an agent whose session has live compact switched off can
still fold its own context. A call with nothing to fold -- no origin, or no
complete round since the last checkpoint -- returns a successful result that says
so, appends nothing, and changes nothing.

It used to fail when no ask was outstanding, and the failure was written into the
transcript as an `ERROR` result. That is what invites a retry loop: the model sees
an error, assumes the call was malformed, and calls again -- and the head it
re-sends is paid for. "Nothing to compact" is an answer, not a failure.

## Every work session has a checkpoint

The origin opens in two places, neither of them looking at the switch. A session
that starts in work mode opens it before its first user message (`deliver`, which
is where the first true operator row lands); a session created in explore opens it
at plan finish, the explore -> work transition. A session that never leaves
explore has none, and its `live_compact` calls answer as above.

The opt-in (`live_compact`) therefore governs exactly one thing: whether the
server asks. It cannot govern whether the origin opens, or the tool would be
unusable in the mode the operator chose.

## A summary may cite a file

Clause 4 is a capability: a summary may carry `@file(<path>)`, and the citation
embeds that file whole into the summary, so a later turn reads the content
without opening it again. It is the agent's call, and the notice and the tool's
parameter description say what it costs rather than whether to use it: an
embedded file travels in every later request, and a summary is never a cache hit.

## `next` is a user turn, and `continue` says whether the turn goes on

Both halves are one decision: the checkpoint is context, and who answers it is what
decides whether the model reads it as a continuation or as a restart.

`next` used to be stored as assistant text after the tool result. That made it the
model's own words at the end of the transcript, which is exactly a half step a
request cannot answer, so the next step's `fill_resume_mark` appended the home's
`resume_mark` (`<harness>resume</harness>`) and the model re-oriented as if it had
just been restarted. Measured in one session: 155 of 155 `live_compact` calls
carried a non-empty `next`, and 111 of its 118 resume marks sat directly behind a
row that call wrote. The step that wrote one had `output_chars=0`,
`output_deltas=0`, `tool_items=1` -- the trigger was never "the step had tools",
it was "`next` was stored in the model's voice".

So `next` is `Kind::Inject` with `role: user` now. `answerable_tail` reads the wire
item (a non-assistant role is something the model answers), no mark is filled, and
the request after the checkpoint carries `next` on the user side.

`continue` is the other half, and it mirrors `send_message(continue = false)`:
the default writes the checkpoint and lets the next request read it; `false` ends
the turn there, so the checkpoint is context only and the next message answers
`next`. The call reports the flag on its `Committed`, the step returns
`StepResult::Finished` for it -- but only after every call of that step has been
answered, because a call left unanswered is a provider `400` (see the section on
cuts above; the same rule, the other direction).

Verified on real processes (`.dev/verify/live-compact-continue`): with the flag
omitted the turn sends three requests and the checkpoint's `next` rides the third;
with `continue = false` it sends exactly two, the turn ending `Done` at the
checkpoint, and neither transcript carries a resume mark.

## The schema is stored, not offered per request

See `docs/notes/server-tools.md`: the tool list is a stored row written once, so
the `live_compact` schema is in the head of every session, always -- not gated on the
switch, not gated on the origin, not added while a request is outstanding and
withdrawn after its commit. That entry and exit sat inside the cached prefix and
invalidated the whole conversation at every checkpoint. It cannot follow the switch
either: the head is written once, so a schema that depended on it would be missing
from every session that switched the feature on afterwards, which is exactly the
session that asked for it.

## A cut never splits a call from its output

The origin opens at plan finish, which is the agent's own act inside its turn: the
newest row at that moment is the `tool_call` of the very command switching the mode,
and its output is appended after the origin. Taking `MAX(seq)` therefore recorded a
permanent prefix ending on a call the walk could not complete, because compaction
drops everything between that origin and the latest round.

The request carrying it was refused whole:

```
400 invalid_value  No tool output found for function call:  call_95e31c78e755489594fe7c54
```

Same key, same model, same endpoint: the identical call *with* its output answers
200. So the provider was never at fault, and no other model could carry that
transcript -- every conformant endpoint refuses a request holding half a pair, the
Anthropic adapter included, since it turns the same rows into `tool_use` and
`tool_result`.

Two rules hold it now. `start_live_compact` takes the newest row that is not a
`tool_call`, so a new checkpoint stops at the end of a step. And `Transcript::open`
moves a projection's prefix end back the same way, which is what lets a checkpoint
written under the old rule still be read: the row the checkpoint names is checked
against the cut, not the other way round.

## Mask checkpoints change a view, not the transcript

`live_compact.mode` chooses `cut` (the behavior above) or `mask`. Both modes share the
origin, interval, backoff and complete-ordinary-round selection. Mask mode requires an
endpoint whose `api` is exactly
`openai-responses-memory-mask`; an ordinary provider never receives a full tape with the
mask fields simply omitted.

A `memorize` call inserts a checkpoint whose `kind` is `mask`, its summary artifacts and a
`memory_blocks` row in one transaction. The block joins the tail of the unmasked queue: a
memorize masks nothing, and nothing about the view moves. The checkpoint row
temporarily has `result_seq = 0` inside that transaction: its stable public id contains
the checkpoint id, and the id-bearing tool result cannot be written before that id
exists. The result seq is filled before commit, so no reader can observe the
placeholder. Unlike a cut, a mask checkpoint does not advance `context_generation` or
clear measured context: the canonical transcript did not shrink.

`memory_state` owns the monotonically increasing `view_generation`, the next FIFO order
and the trigger-maintained unmasked count. `memory_state.unmasked_tokens` is the current
view's projected visible size, calibrated by provider usage rather than inferred from
characters. Each `memory_blocks.token_count` is likewise provider-tokenized; a model
change invalidates these measurements. `recall` validates and de-duplicates ids, assigns
orders in argument order, and adds newly visible blocks to the projection. Eviction runs
at every request boundary: the FIFO head is masked while the provider's measured visible
count exceeds `unmasked_ctx_limit`, and a block the provider has not measured yet ends
that pass, so the next response's count decides whether another must follow. No
character estimate stands in for a measurement. A view change — recall or eviction —
clears the interval baseline the way a cut does, so the next request stamps it. Every recalled
block moves to the tail of the unmasked queue, so re-reading an old memory postpones its
eviction instead of leaving it next in line; a re-recalled block is not added to the
token projection twice. A later cut retires older memory ids
explicitly; recalling one is an error rather than an unmask that the cut projection
would silently ignore. Configuration changes and every request boundary run both
checks. Eviction stops when no historical raw block remains: the always-visible summary
and ordinary tail can exceed a small configured share without turning a configuration
change into an error or advancing a generation without a view change, and the provider
still enforces the actual request ceiling.

The tool result is written in the same transaction as the view. `memorize` returns the
id, inclusive source range and generation; `recall` returns newly recalled ids,
`auto_masked` ids and the generation. `memory_view_events` is the durable audit for
automatic displacement as well as explicit operations.

A mask request owns a `MemoryView`: the pinned upto-seq, generation and complete masked
span snapshot. `Transcript` applies only the latest `cut` projection and otherwise sends
every row. `build_head` adds `gongga_memory` and the body adds `gongga_seq` to every
stored item, including one whose pictures resolve asynchronously. Retries reopen rows
but reuse the same owned view, never a newly queried current generation. The private
fields are absent in cut mode and on ordinary providers.

## Diff mode: the act is the handle

`live_compact_mode = "diff"` is a third mode beside `cut` and `mask`
(`CompactMode::Diff`). It keeps the mask machinery and changes who writes the blocks:
instead of the agent summarizing a span, the harness registers a block per act, and
repeating the act is what recalls it. SPEC's `LiveCompact.mode` still lists only `cut`
and `mask`, so this mode is ahead of the SPEC; the gap is recorded in
`.agents/notes/2026-11-24-mask-2b-harness-coordination.md` and awaits the user's word.

Three sources feed one queue:

| source | table | what masks | what stays visible |
| --- | --- | --- | --- |
| a read | `file_ranges` | the range's earlier text | the newest read, and the patch against it |
| a write | `file_ranges` | the call row, whose arguments hold the content | the result row, which carries the resolved path |
| any call | `call_memories` | the reasoning rows between the previous call and this one | the call and its result |

**`edit` registers no range, and that is a gap, not a decision.** The written-payload path is
gated on `tool == "write"` (`agent.rs`, the `written` binding), and it reads the path from the
result envelope's `replaced` field, which only `write` produces. An `edit` therefore leaves its
payload unmaskable even though it changes a file exactly as a write does. Measured consequence:
in the two-instance real-2B bench sympy made 1 edit and django 4, and none of those payloads
entered the ledger — django's 11 ranges all came from its 17 reads. Data:
`.worktrees/mask-2b/.dev/verify/d6be6bdc-two-designs-real.json`.

`call_memory_rows` holds a call block's reasoning rows the way `file_reads` holds a
range's reads. The call's key is `prefix_cache::digest(tool + NUL + arguments)`: the
handle is the act, not the words around it, so the same tool with the same arguments is
the same call and repeating it brings the attached reasoning back at the queue's tail.

### A write masks its call row, not its content field

A mask span is a whole row, and a write's `content` lives inside `arguments` in the same
row as `name` and `path`. Fields cannot be split by a seq range, so the call row is what
masks and the result row is the handle. Masking drops attention, not the item: the call
is still present in the tape and its output is not orphaned, and the result already
carries the resolved path, bytes and lines. The path is read from the result envelope
(`replaced`), never from the argument, because a relative argument would key a different
range than the read that follows it. Registration happens only for a write whose status
is `ok`.

### One ceiling governs both ledgers

`enforce_diff_limit` selects one FIFO head across `file_ranges` and `call_memories` by a
single `visible_order`, against the same limit mask mode uses: `memory_token_limit` is
`unmasked_ctx_limit` capped by the provider's unmasked ceiling. Two ceilings would let
either source spend what the other was holding. `auto_masked` names its victims
`file:{range_id}` and `call:{memory_id}`.

The newest `call_seq` is never a head, and that guard is unconditional in the query
rather than passed in by each caller: the current round's thought is not evictable. The
first version protected it only from `register_call_memory`, and a read's own
registration then evicted the thought it had just recalled.

A block whose `token_count` is still `NULL` ends the eviction pass, leaving the stored
visible count unmeasured so the next response decides whether another block must go. No
character estimate stands in for a provider measurement.

### Every mask source must be known to the measurement path

`note_memory_tokens` resolves a span's id to the table that owns its tokens. A source it
does not recognise must not fall through to another resolver: a `call:` span reaching
`checkpoint_from_public_id` bailed, which discarded the *entire* completion measurement,
so `memory_state.unmasked_tokens` froze while the provider kept reporting real numbers.
The symptom looked like "recall does not work" -- the recalled block was evicted again in
the same step -- and nothing about recall was wrong. Adding a mask source means teaching
this function its id in the same change.

## A table of a removed design is dropped, not left behind

`641e875f` brought `call_memories` back and dropped the `DROP TABLE IF EXISTS
call_memory_rows` that had gone with the diff mode. Not restoring a table is right; not
dropping it is not, and this one bites twice over.

`call_memory_rows.memory_id` named `call_memories` in its foreign key, so `migrate`'s
`ALTER TABLE call_memories RENAME TO call_memories_legacy` rewrote that key to the legacy
name -- SQLite rewrites a child's reference along with the rename. Dropping the legacy
table afterwards then left a child pointing at a table that is gone. With
`PRAGMA foreign_keys = ON`, the session cascade cannot resolve it, so **every**
`del_session` failed, with `no such table: main.call_memories_legacy`, and nothing about
deletion had changed. Observed on the live home 2026-11-30:
`deleted 0 session(s) under "Rusd": ...; 7 session(s) were left in place: ... no such
table: main.call_memories_legacy`.

The table is now dropped at the top of `migrate`, before the rename, so the rewrite never
happens, and unconditionally, so a home already left in that state is repaired by opening
it. The rule for the next removal: a table nothing reads is dropped in the same change
that stops reading it, because a rename elsewhere can turn its foreign key into a
reference to a table a later migration drops.
