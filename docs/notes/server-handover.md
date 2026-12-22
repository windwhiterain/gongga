# Handover: the agent hands the transcript over, the server only measures

There is no compaction code in this server: no fold, no boundary column, nothing
that slices a transcript. `Agent::maybe_notify_context` measures
the context the provider reported, and when it crosses the threshold it queues one
message saying so. Everything else lives in the `handoff` skill, installed at
`$GONGGA_HOME/skills/handoff/`.

## Why it left the loop

Folding used to live in `Agent::maybe_compress`: at a token threshold the server
called a model of its own with a generated prompt, wrote the note and moved
a boundary column. That note was written by a process that had not done the
work — it could not tell a decisive failure from a retry it was about to abandon.

The threshold still exists, because somebody has to notice. The judgement does not.

## Why a script and not a tool

A handover's destructive state change is one statement:

```sql
delete from messages where session_id = ?;
update sessions set context_tokens = 0 where id = ?;
```

The token reset also advances `context_generation` through a database trigger, so
notices queued for the old transcript can be rejected without changing the skill.

Reading is one `select` over `kind = 'text'`. A server-side tool for that means a
change to the read shape costs a rebuild, a restart and a cancelled turn — which
is exactly what happened four times while this was a tool. The database is the
interface; WAL makes a second writer safe.

Measured, for the record: 100 external writes against the live server, 0
`SQLITE_BUSY`. The script sets `busy_timeout` anyway, because the one write that
must not fail is the fold.

## the note is a message, not a column

The first note used to be a column. `sessions.handover` held it, the server
rendered it through a `handover_preamble` template, and `llm::build_head` put it in
front of the transcript as an item that belonged to no row. Three consequences, all
of them the same consequence:

- It was a concept outside SPEC: a note the server knew about and no message was.
- Its `@` references were neither planned nor expanded. SPEC's prefix-cache
  optimization starts from the prompt, walks what it names, and appends that to the
  instructions -- and a column is not something the walk looks at. A note that said
  `@file(docs/notes/plan.md)` cost a turn to re-read a file the plan could have
  carried once.
- The prose had to be taught to each new reader: which template, which lifetime,
  which placeholder.

It is one `send_message` now, from the script, to the session it just emptied -- the
same command an operator would type. Everything the server already does for a
message then applies: `expand_message` decides what stays literal, the row is
appended at the next step boundary, and the *next* `prompt_in_force` finds the
note's references with `meta::roots` and puts them in the plan. The continuation's first
request is an empty session's first request, which is the case SPEC's `.agents`
optimization is written for.

The note has to be the *first prompt*, not a harness injection. Any message to a
session with no prompt row is marked `first_prompt`, whatever its origin -- the
marker is a fact about the session (it has no head row yet), not the caller: the
note arrives over the wire as a `Client` origin (see below), so an origin test
would never mark it. A continuing first prompt that arrives while a turn is still
running is a transcript that was emptied under that turn, so `commands::deliver`
writes it now, as a `text` row (`Store::write_first_prompt`), instead of queueing it:
the inbox is delivered oldest first, and a message written against the transcript
that was cut would land ahead of the note that explains where the work stands.
Landing it as `inject` would hide it from `store.user_texts`, so `plan_of` would write
the prompt row without ever planning the note's references: the mention would stay
literal and the file body would be missing from the plan. With the `text` row in
place, `prefix_cache::plan` runs on the note exactly as it runs after `new_session`
and one `send_message`.

`handoff(continue=false)` takes the busy-session inject path instead. The inject
carries `first_prompt` and `continue=false`; the next step boundary writes the note
as the first `text` row and then ends the current turn without another model request.
Other inbox rows stay pending for the next turn. If no turn remains, the inbox sweep
writes that same row without starting a continuation. The written marker stays in
`pending_tasks` until the turn's true end, so a restart cannot resume the old turn and
make the continuation request `continue=false` forbade.

The note goes back to the session through `gongga-cli`, so on the wire it is a
`Client` origin, not a tool's. Origin therefore cannot decide the keepalive mute.
`handoff(continue=false)` is identified by its `first_prompt` and `continue=false`:
writing that terminal context mutes keepalive in the same transaction. A message
that starts or continues a turn clears the mute. There is no window/RPC distinction
on the greeting; see `server-dream.md`.

`handoff` sends it rather than inserting the row itself: `send_message` is what
expands the note's references (`expand_message`) and what the server knows as a
first prompt, and both would be skipped by a row the skill wrote into the table.

If the send fails the note is printed instead, and the command exits non-zero: the
transcript is already empty, so that result is the only copy left. Losing it silently
is the one unrecoverable failure this command has.

## Agent::maybe_notify_context

Measures and asks; never folds.

How full the context is, as the provider last measured it. Not an estimate and not
derived from text length: `usage.input_tokens` already covers the instructions, the
tool schemas, the note and the whole transcript, tokenised by the party that
will bill for it.

The notice names the session, the numbers, and the two exact commands. A notice
that says only "you are near the limit" leaves the reader to guess; one that does
not name the session cannot be acted on, because the script takes it as an
argument.

Sent once per transcript state, not once per step: a turn that stays above the
threshold takes many steps, and repeating the notice on each would bury the work
it is asking about. `SessionHandle::note_context_asked` remembers the size it last
spoke at, so two things earn another notice: growing a quarter of the budget past
that size, and a handover, which empties the session and therefore re-arms it.

The notice is queued as an `inject` row and does not touch the inbox signal, so it
never ends a running command's wait the way an operator's message does. A
structured marker records its context generation and token limit. Usage writes
are conditional on the request's generation, and delivery drops a marked notice
when the generation changed or the current context is below that limit. The
response that streamed the handoff tool therefore cannot restore its old measurement
or notices. Ordinary user and background-job messages remain owed to the continuation.

## notice_budget

`configured` is the server's own number, used only when the roster does not say how
big the model's window is. A known window is the better measure: it makes the
threshold follow the model instead of the other way round. Zero turns the notice
off.

## transcript.py — messages, not rows

The unit is the message: what the model said, and what was injected into the
session. `tool_call`, `tool_result` and `reasoning` never appear.

That filter is the whole design. In this repo's own session the rows split 819 tool
calls, 818 results, 314 reasoning and 370 messages: the traffic is 84% of the rows
and close to none of the meaning. Reading it back to decide what to fold was
spending the context the tool exists to protect.

Forty messages with their whole text is about 3k tokens, so the body is returned in
full and there is no preview by default — this is the conversation, and it is what
the continuation's first note has to be written from.

## Why there is no partial fold

Version 1 removed `collapse` and the column that recorded where a note took
over, because a boundary the agent has to pick is a boundary it can pick wrong,
and a wrong one is silent. A run in this benchmark folded six times, was told
six times that it had worked, and stayed over its budget for two hours: each
attempt aimed past the end (`--upto 800`), the script refused because the cut
would orphan a `tool_result`, its advice named the boundary the note already
covered, and the retry that followed folded the same prefix again -- the command
reported *folded 756 row(s), 262 row(s) still sent* and nothing moved. The note
grew on every no-op, so every later request carried a longer note than the one
before it, which is why a note is now one message the agent writes once.

With the fold gone there is nothing to choose: a row is either here or in the
mentor. The measurement is still reset by the handover (`context_tokens = 0`),
because it counted a transcript that no longer exists; leaving it would make the
next notice fire immediately on every step.

## handoff: the copy is the archive, and emptying is the point

`collapse` changes what a session *sends*. `handoff` changes what a session *has*: it
copies every row into another session, verifies the copy, and deletes every row of its
own -- the call this command is running on included. The rows are gone from SQLite.

Four things make that acceptable rather than dangerous:

- **The archive is a session, not a file.** A mentor needs no new command, no export
  format and no sync protocol: `get_trajectory` reads it and `send_message` answers from
  it, which is what every client already does. An archive nobody can query is a file
  with extra steps.
- **The copy is verified before anything is deleted, in the same transaction.** Every
  row is re-read from the mentor and compared on `(kind, content, display, call_id)`; one mismatch rolls
  the whole thing back, including the `sessions` update. So the failure mode "the
  archive is half-written and the original is empty" cannot be reached -- the script
  exits non-zero and the transcript is untouched.
- **The call goes too, and its answer is refused.** The server runs a call the moment
  it streams (see `server-agent.md`), so the session's last row is this command's own
  `tool_call`, and its answer can only exist after the process returns. The call is
  cut with the rest; when the answer arrives, `Store::append_message_conn` refuses it,
  because an output whose `function_call` is absent is a request no provider accepts.
  That refusal is what makes the note the only thing the continuation reads: keeping
  the call would put the whole note in front of it twice, once as the call's argument
  and once as its own message.
- **The mentor is answered instead.** The archive holds the learner's `tool_call`, so
  the script appends the `tool_result` that closes it, and that row is what tells the
  mentor what it has become: read when asked, answer when asked, fold nothing of its
  own -- the notice template repeats the same branch, because a mentor can hit a
  threshold too.
- **The instructions ride in the note.** What used to come back as this call's result
  -- which session this continues, which mentor holds the archive, how to read and ask
  it -- is cut with the call, so the skill sends it inside the note. One message, once.
- **Index does not restart; the head slots do their work.** `append_message_conn` puts
  every ordinary row past `HEAD_SLOTS`, so an emptied session's note is index 6 and the
  head is stamped at 1..5 by the first request that reads it. Nothing records where a
  note ends, because there is no note: what is here is what is sent.

## the handover is also a row

The script writes one `events` row per handover -- mechanism, mentor, rows moved,
the index it covers, the call in flight (kept by the mentor), the note's size, and the
size the context was measured at -- in the same transaction as the action. Nothing reads it
to decide what to send: it exists so "how many times did this session compact" is
a count instead of an inference from two columns and a mentor's name, and so a
failed handover cannot leave a row claiming it happened.

## "The transcript is never rewritten" meant the server

That sentence was the user's own rule about a live template: reloading
`config.toml` must not reach into a conversation already under way and
edit what was said. It is still true, and the proof is that the store exposes no
writer for a handover at all. What was wrong was reading it as *nothing may ever delete
a row*.

The difference is who acts and when. A config reload rewrites the past without being
asked, mid-conversation, invisibly. `handoff` is asked, by the agent that owns the context,
in one step where it writes the note the next step will run on, and it names the
archive it just made. The server's hands stay off the transcript either way -- which is
why this is a script and not a tool: the tool surface is what the server will do to you,
and the shell is what you chose to do.

## transcript.py — the handoff refusals

| Refusal | What it prevents |
|---|---|
| `--session` and `--mentor` name the same session | the copy and the delete cancel each other: the archive is the thing removed |
| an empty `--note` | the session is emptied with nothing left to send, which is memory loss, not a fold |
| a session with no rows | reports instead of writing a mentor whose only content is a marker |
| a copied row that does not match | rolls everything back; the originals survive and stderr names the index |

A mentor that already has rows is appended to, never overwritten -- a second handover
into the same mentor is a continuation of the archive, and the first handover's marker
row is what tells them apart.

## What the server still owns

Nothing here. There is no note to read, no preamble to render and no item to put in
front of the transcript: a note is a message, and a message is a row. The server's
whole share is the threshold above -- `Agent::maybe_notify_context` -- plus three
rules about rows that meet a cut: `deliver_pending` decides when a queued message may
be appended, `append_message_conn` refuses an answer whose call is gone, and `deliver`
writes a first prompt now when the transcript under a running turn is empty. Writing
one has no method at all: a handover is the skill issuing its own
`DELETE FROM messages` over the same database.
That is the invariant in code form: **this server never compacts.** Deleting rows is not in this file's vocabulary at all;
the only `DELETE FROM messages` that touches a session's own rows is in the skill.

What changed is the telling, not the writing. A direct write is silent, so after its
transaction the skill calls `sync_session` for the mentor and for the emptied session:
the server re-sends those rows as deltas and the transcript stamp, and a stamp that moved
backwards is the cut a window refills on. The server still never writes the transcript --
`sync_session` only reads it and publishes what is already there.