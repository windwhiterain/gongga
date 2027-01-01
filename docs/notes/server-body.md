# server/body.rs

## why the body is written, not built

A request used to be one `Value`: the transcript decoded into items, re-encoded,
measured by character count, and handed to the client. That made the cost of a turn
proportional to the history three times over -- the rows, the items, the string --
and it made a retry send a body that had already been read.

`RequestBody` is a `Stream` of byte chunks instead. The head is the only part
serialized as JSON on an ordinary face; every item after it is the bytes the
database already holds, and the array is closed with a tail. The memory-mask
Responses face is the one exception: it parses each item to add `gongga_index`,
then emits the same item with that annotation. Ordinary Responses and Anthropic
bodies never carry the private field. Chat Completions converts each stored row to
its message shape and never carries the private field either.

After an endpoint explicitly refuses `encrypted_content`, the one rebuilt Responses
request parses reasoning items and removes that field before emitting them. This is
the only request-time rewrite of a stored Responses item besides the memory
annotation; the database row remains unchanged.

## the card is the head's first message

SPEC: "after the system prompt, before the first user message, inject one message with
useful information about session name, harness version (commit id), cwd, time." So the
request's head opens with it -- one `input` item, ahead of every row.

Four positions have been tried, and each was measured:

- **Inside `instructions`.** A change there costs the plan and the whole transcript,
  which is the entire prompt: 24k characters of plan edited by one line cost a session
  292k cached tokens (`server-prefix-cache.md`). And a per-session value in the head
  makes every new session's first request one the provider has never seen.
- **Its own item, after the transcript.** A value written after the rows is a *new
  message on every step*: a live session read that as "the harness keeps injecting" and
  spent a 45-step turn answering it.
- **In front of the first user message's text** (its own item folded into it). Tried,
  then reverted: compared side by side with the other two on the body this server really
  sends, the three were indistinguishable -- a new card is cold wherever it sits and the
  same prompt again is ~99.9% (see `server-prefix-cache.md`). So it bought nothing
  measurable and cost a rewrite of a stored row on the way out.

As its own item in front of the messages, the card is the first byte two sessions
differ in, so a provider with a shared prefix cache can serve the tools and the prose and
nothing after the card -- the plan included. That is the one cost of this position, and
it is accepted: it is where SPEC puts it, the model reads the facts before the request
rather than after it, and on the provider measured here the position made no difference
at all. Measured on the real server after the change: three of ten fresh sessions of one
directory came back 14,336-14,391 of ~14,440 cached; the other seven were cold, and the
three were the ones not fired within a few seconds of a first send (see
`server-prefix-cache.md`). `carry` in `body` is the one place the text is rewritten, and what it prepends
comes from the stamped prompt row, so a replay sends the same bytes.

The card itself is stamped once, with the session's first prompt row, and replayed
verbatim from the store after that: the minute it says is the session's start, not the
current time. `prompt_in_force` returns that row and never re-renders it -- it used to
re-render on a "move", which a shell reporting its directory under another spelling was
enough to trigger, and each one threw the transcript away.

The rule for any future prose: a value that changes every turn goes last among the
*stable* things and never after the transcript; a value that never changes goes first.

## a valid transcript is made valid on the way in

SPEC asks for three things at once: everything in a message is stored and sent, a
transcript that has been sent is not changed, and an invalid transcript is recovered
automatically. The provider's own rule is the one that decides what "valid" means, and
it is positional: **a `function_call` is answered by the item after it.**

For a year this module resolved that at request time, by buffering a step and
reordering it: results moved up beside their calls, unanswered calls got a placeholder,
rows whose payload had gone were skipped, a picture's File ID was substituted on the way
out. Every one of those is a way for the same transcript to leave as two different byte
sequences, and a provider caches a *byte prefix*, so each one invalidated everything
behind the point it landed. Measured on this machine: one session lost 292k cached
tokens when a planned file was edited, another lost 315k because a card was
re-rendered for a new spelling of a directory.

Recovery therefore happens where the row is written, not where the request is built:

- **A call nobody answered** -- the turn was cancelled -- is answered by
  `agent::answer_interrupted` at the moment the answer is known to be missing. The row
  says the outcome is unknown, and it is a row like any other.
- **A step is stored as its calls run** -- `call, output, call, output`.
  `Transcript` moves that step's outputs behind its calls, and the Chat Completions
  body joins a step's assistant rows into its one assistant message (`content`,
  `reasoning_content`, `tool_calls`), followed by the tool messages. Separate assistant
  messages would put the second call before the first call's tool output, which the
  provider refuses.
- **A step is repaired before the next row lands** -- `Store::append_user_conn` closes
  the session's incomplete steps first, so the answer an incomplete call is owed is
  written behind its call and not after the user row. A transcript that already stores
  `call, row, output` is still sent whole: `Transcript` puts that output back with its
  call's step (`docs/notes/server-transcript.md`).
- **A result whose call is missing** cannot arise from this server any more; if one
  does, it is a row it did not write, and it is sent as stored. Leaving a row out of a
  request is a silent rewrite of every item behind it.

## Chat Completions keeps one assistant turn per step

Chat Completions represents one assistant turn as one message object, with `content`,
`reasoning_content` and `tool_calls` at its top level, and requires an assistant
`tool_calls` message to be followed by its tool messages before the next assistant turn.
The walk yields a step's rows separately (`reasoning, text, call, output`), so
`RequestBody` holds every assistant-side row of a step and emits one assistant message:
text joins `content`, reasoning joins `reasoning_content`, and calls merge into
`tool_calls` (with `content: null` for a call-only turn and `""` when a reasoning-only
half-step has no answer). Then it emits the held tool outputs. The stored rows are
unchanged; only this face's message grouping is decided while the body is written.

## the sent shape is decided once

`store::wire_item` is the only place a row's replayable request shape is decided. It
runs inside the insert, so the `content` column holds the standard item every later
request starts from. Attachment resolution happens while the body is written: the home
copy id stays in `display`, and a provider file id is request-local. A provider-side
item's payload is already read back from its blob. A blob that cannot be read makes the
item non-replayable at insert time, not at the tenth replay.
`Transcript` is the consequence: a walk that yields stored items plus their index.
`body.rs` writes them between the head and `]}`, comma-separated. A row with
attachments keep their index beside the asynchronous resolution, so the memory
annotation cannot be lost on the slow path.

## RequestSource — what a retry replays

The source names a session and a pinned `upto_index` rather than holding a body,
because a body is consumed by the attempt that sends it. Retries are `LlmClient`'s
own loop, and every attempt pins the window again (`RequestSource::repin`): the
transcript as the store has it then, which holds what the attempts before it
completed, in index order, for the same request. In mask mode the source also owns
the complete `MemoryView` -- generation and every masked index span -- which the
re-pin reads again, and the head stating it is rebuilt from it.

## encrypted reasoning recovery

Reasoning blobs belong to the endpoint that produced them, but older transcript
rows carry no producer stamp. The request therefore starts with the stored bytes.
If the provider answers `Encrypted content is not supported`, `LlmClient` rebuilds
that request once with `include:["reasoning.encrypted_content"]` removed and with
`encrypted_content` removed from every Responses reasoning item. A provider that
accepts the blobs keeps the original byte-for-byte path. The recovery is per
request, does not rewrite the append-only transcript, and does not guess a
producer from the session's current model.
