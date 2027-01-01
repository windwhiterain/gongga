# server/llm.rs

## llm

Streaming client for the OpenAI Responses, Chat Completions, and Anthropic Messages APIs.

The wire format is server-sent events over a POST to the face's path:
`{base_url}/responses`, `{base_url}/chat/completions`, or the Anthropic messages
path. We parse it by hand rather than pulling in an SSE crate: the event set we
care about is small, and owning the parser means we can surface partial
tool-call arguments to the UI as they arrive.

`Face::of` maps the roster's endpoint label once, when the client is built.
`openai-completions` uses `chat.rs`; `anthropic-messages` uses `anthropic.rs`;
everything else keeps the Responses shape. The face decides the URL, request
body, stored-row conversion, usage mapping, and stream parser together.

Chat Completions carries a turn's reasoning in `reasoning_content` (or `reasoning`).
A stored assistant turn is one Chat Completions assistant message: its `content`, its
`reasoning_content` and its `tool_calls` sit on that one message, as the providers'
Chat Completions documents specify. Some long Step 5 responses instead put reasoning in `content` and
close it with `</think_<hash>>`. The Chat stream filters those markers while
streaming and, at completion, moves a marked reasoning prefix into the reasoning
item. A leading marker is only removed, so the answer after it remains text.

A Chat response with `finish_reason: "length"` is incomplete. Its text is
kept, but the agent marks the step as a resume half-step instead of a final
answer, so the next request continues the response. A `tool_calls` finish with
no parsed call is treated the same way rather than silently ending the turn.

## LlmClient::new

Every request to a provider says what is calling: the client sets
`User-Agent: gongga-harness/<version>` once, at construction, so no call site
adds it and no request can forget it. A provider log or a proxy on a shared key
can then attribute the traffic to this harness instead of to an anonymous client.
The version is the crate's, which is what a released binary reports anyway.

The client carries no deadline of its own. A client-wide timeout covers the
body as well as the answer, and a body that is still producing is exactly what
a long answer is entitled to do -- so the bounds sit where each one knows what
it bounds: `CONNECT_TIMEOUT` on the socket, `headers_timeout` on the answer's
headers (a floor, see "the wait for an answer grows with the session"),
`idle_timeout` on the content.

## LlmClient::model

The model this client asks for, `provider/model_name`.

Logged at the start of every turn, so "which model answered this one" is a
fact rather than something to infer from the transcript. The request's own `model`
field carries the other half -- the name alone -- because a provider does not take
its own id back.

## LlmClient::stream

The request's own items are the transcript's rows; the start card, when there is
one, is the only item built here rather than read from a row.

The entry also stamps the request for SPEC's `active_quota`: `quota::note_request`
takes that provider's ordinal here, before anything is built or sent, because the
block is ordered by when a provider was asked and never by when it answered. The
retry loop below is one request, so it stamps nothing further.

A request that fails, times out, or completes with nothing in it is retried
with a doubling delay, because all three look identical from here and all
three are the provider's bad minute rather than ours. The caller sees one
stream either way; a retry that is about to happen is announced as
`LlmEvent::Retrying` so the operator can watch it happen. That event carries a
`settled` sender the caller answers once it has written the boundary the next
request needs, and the retry opens the transcript from the store after it
(`RequestSource::repin`): the window is never the index this request started at.

The delay doubles and is never capped (`docs/notes/protocol-retry.md`): a provider that
is down for a day is waited out rather than quietly given up on, and with
`max_retries == 0` the cancel is the only end. The wait is spent where the cancel can
still reach it, so `interrupt_session` answers at once even inside a very long delay.

`max_retries` is the one ceiling this ladder has: `0` is *no ceiling*, `N` allows
`N` retries after the first message request, and the shipped content states `5`
(`ship/config/config.toml`, content `14ad31d`). Exhausted, the last failure is sent
as `LlmEvent::Failed` and the turn ends `Failed` -- by design: a provider that has
failed the same request six times is the monitor's business, not a wait. It counts
attempts, never the delay: the delays of those five retries are 1s, 2s, 4s, 8s,
16s.

The ceiling in force is the one in the installed config snapshot, never the file
on disk: `Config::Current` reads the home's `config.toml` at startup and on
`update_config` alone (`docs/notes/server-config.md`), and a client built after
that read takes `ModelConfig::max_retries` from that snapshot. A shell edit -- or
`git checkout` -- of the home's `ship/config/config.toml` changes nothing until
`update_config` is called. Measured 2026-12-30 (UTC): session
`agent-animation/benchmark2` set the home's copy to `5` at 11:54:36 and ran
`update_config` at 11:54:44 (`config refreshed read=5`); at 14:48:13 another
session restored the file with `git checkout -- config/config.toml` back to
`max_retries = 0` and refreshed nothing, so at 16:50:27
`agent-animation/benchmark2/hierarchy-3plus` step=33 (model
`minimax-cn-plan/MiniMax-M4`) was still on the `5` snapshot: HTTP 200 headers, then
the stream's `Internal server error. Please retry your request. (500)`, retried
`attempt=1..5` (delay_ms 1000, 2000, 4000, 8000, 16000) and ended `Failed` on the
sixth failure at 16:51:53 (session `status=error`, the monitor woken). The same
model reached `attempt=11` at 07:14 that morning, before the 11:54 edit, while the
snapshot was still `0`. The next refresh, at 17:25:57, read the file's `0` again.

One second thing reaches that wait: the model the session sends on. The request holds
the watch `SessionHandle::model_in_force` gave it, and a session that names another
model ends the stream with `LlmEvent::ModelChanged` rather than making another attempt.
The body belongs to the model it was built for, so it is not sent again; the caller
re-sends the request on a client for the model in force, and that call's own ladder
starts at the first rung. See `docs/notes/server-agent.md`.

An empty completion is worth asking for again: the provider acknowledged the
request and then said nothing, which is what an overloaded or truncated
response looks like. So is a stream that stopped without completing.

A *refusal* is not asked again. The event carries `retryable`, and a 4xx other
than `408`/`429` -- or a streamed error that names the request invalid,
`context_length_exceeded`, and the like -- says the request itself is wrong, so
every retry would get the same answer, forever, with `max_retries == 0`. That
is the shape a too-long transcript used to take: an endless "retrying" warning
and no failure, so nothing reached the operator. It now fails the turn at once
with the provider's words, and a size refusal gains the one instruction the
provider leaves out -- the `transcript.py collapse` command that makes it fit.

A streamed failure has no status line to read -- the `200` went out before the
provider changed its mind -- so the same rule is reached by other evidence (see
`error_retryable`): a kind whose name starts with `invalid` whatever its case,
or a status the provider states itself, as `{"code": "InvalidParameter"}` beside
`<400> ...` in the message spells it. A request carrying a picture the provider
cannot decode is exactly that shape, and unrecognized it went out again every
thirty seconds for as long as the turn lived. An error with neither piece of
evidence stays retryable: providers invent their own spellings, and giving up on
one this code has not heard of is worse than one extra try.

One refusal has an exact recovery. An endpoint that answers `Encrypted content is
not supported` has rejected a capability, not the conversation: before any output
is produced, the request is rebuilt once without the encrypted-reasoning `include`
and without `encrypted_content` on replayed Responses reasoning items. The stored
rows are untouched, normal requests remain byte-for-byte replays, and a second
refusal is reported normally rather than retried forever.

A panic is one attempt's failure, not the stream's end. Reading a response runs
inside `catch_unwind`, so a beat this code cannot survive arrives as a retryable
failure rather than unwinding past the loop. Before that, a panicking read
dropped the event channel, the caller saw a stream that had merely stopped, and
the turn ended in `Error` with no retry and no reason for either. A stream that
ends with neither a completion nor a failure reports itself the same way, and is
asked again on the same rule as any other attempt. What the attempt completed
stays in the transcript and the next attempt sends it (see
`## retryable`), so a stream cut after a thought resumes from that thought
instead of re-deriving it.
Silence is a different question with a different answer: `read_stream` moves its
idle clock only when the attempt *said* something (`Outbox`), never when the
socket merely carried bytes, so a long answer is cut by nothing but its own
silence, and a keep-alive cannot hold a turn open.

## AttemptProbe and the `llm_attempt` event

Every HTTP attempt writes one aggregated event after its last response event,
including failed and cancelled attempts. Deltas are counted in memory rather
than appended to SQLite one by one, so instrumentation does not turn into the
I/O bottleneck it is meant to measure.

The payload separates request-head construction and transcript opening from the
network attempt. It carries `started_at`/`ended_at`, outcome and HTTP status,
headers and first/last reasoning, output and tool-argument delta times, and
`effort` -- the reasoning level the request carried, so "the title showed one level
and the request sent another" is a question the rows answer. A summary delivered
whole in its done event counts as reasoning characters too, or a run with no deltas
reads as a run that thought nothing. Raw
chunks and bytes, SSE event kinds, tail events and parse errors make the actual
wire shape inspectable without storing another copy of the response.

`process_total_us` and `process_max_us` measure JSON parsing, event handling and
sending into the bounded LLM event channel. They are local work, not provider
generation time. Comparing them with attempt wall time identifies local parse
or backpressure overhead; tool execution is measured separately because tools
run while the response is still streaming.

The original provider `usage` object is included verbatim. Optional token
details such as `output_tokens_details.reasoning_tokens` therefore survive when
the provider supplies them, while character and delta counts remain available
when it does not. Characters are never presented as estimated tokens.

## raw SSE recording

`GONGGA_RECORD_RAW_SSE=1` sets the initial raw SSE recording switch at server
start. `set_raw_sse --enabled true|false` changes it for every later model
attempt without a restart. Files live under `<home>/raw-sse/session-<id>/`;
the `llm_attempt` row carries `raw_sse_path`, `raw_sse_bytes`, and
`raw_sse_error`. Recording is off by default because a raw stream can contain
the user's prompts, tool output, and model reasoning. A write failure is
reported on the attempt and never stops the model stream.

## LlmClient::build_head

The face's spelling for "how hard to think": `reasoning.effort` on Responses,
`reasoning_effort` on Chat Completions, and `output_config.effort` on Anthropic.
The roster records the model's accepted levels; the request carries the level
the session selected.

## extract_text

Pulls the assistant text out of a non-streaming Responses payload, falling back
to a slice of the body so a surprising shape is still diagnosable.

## LlmEvent

What the model produced, one chunk at a time.

`item_id` is carried on every variant because a single response can interleave
several output items; the loop does not need it today but the identity is the
thing that makes the events unambiguous if it ever does.

## LlmEvent::Retrying

The previous attempt produced nothing usable and another one is coming after
`delay`. Announced rather than hidden so a stalled turn reads as "retrying"
instead of "thinking".

## LlmEvent::Waiting

The allowance is spent and nothing is sent until `after` says so. It is not a
retry: `Retrying` counts an attempt and names the ladder's next rung, this one
leaves the rung where it was, because how long an account takes to refill is not
the request's problem. The agent prints it as a parked request rather than a
failed one -- see `server-quota.md`.

## retryable

Whether another attempt is worth making.

How far the attempt got is *not* part of the question. It used to be: an attempt
that had streamed anything was never resent, on the theory that asking again
would stand a second answer behind the first. That theory cost a whole turn to a
provider that died six characters into its answer. A provider that dies
mid-sentence is the same bad minute as one that dies before its first byte, and
the user's rule is explicit: retry always, unless the provider says the request
itself is invalid -- which is `error_retryable` and `status_retryable`, not this
function.

What the attempt completed is kept: `Agent::step_inner` truncates nothing when an
attempt fails, and `LlmEvent::Retrying` is answered only after the caller has
written the boundary the next request needs. The retry then sends the transcript
as the store has it (`RequestSource::repin`), so an attempt cut off after a
thought resumes from that thought with a resume mark after it instead of
re-deriving it from the same prefix. Measured 2026-12-30: MiniMax's Anthropic face
streams a whole signed thinking block and then its SSE `error` 10-22 s in, six
attempts in a row; before this, each attempt re-thought the same ground at full
price and the six copies either piled up in the transcript (when a later attempt
succeeded) or were all dropped (when the ladder ran out).

`max_retries == 0` is *no ceiling*: a long-running turn is not allowed to die on
a transient outage at hour three, so a home that sets nothing retries until the
turn's cancel token fires. The cancel is the only honest stop -- nothing about a
bad provider's recovery time is knowable in advance. The shipped default is `5`,
which stops after five retries and fails the turn.

## the wait for an answer grows with the session

`headers_timeout` is a floor, not the wait itself. An attempt's wait is

```
max(configured headers_timeout_ms, 2 x sessions.answer_headers_ms) x 2^(attempt-1)
```

-- the same `protocol::retry::after` ladder the retry *delay* climbs, so there is one
definition of "doubles" rather than two. `answer_headers_ms` is the longest wait this
session has ever seen, from `AttemptProbe::answer_wait_ms`, written back after every
attempt with `MAX` so a fast attempt cannot lower it.

A timeout counts as the wait it lasted, and that is the whole point: a provider that
needed 181 seconds once is not cut off at 180 again, and a session whose answer has
already taken four minutes is allowed eight. Measured on this machine, the same
650k-token request took 181 seconds at 14:00 and 390 seconds at 14:28
(`headers_ms=389983`) -- a fixed number was wrong for one of them, and the second is
what the first's record had already paid to learn.

The record is cleared when the session changes model (`set_session_tuning`): another
endpoint's latency is a different fact, and a session that never changed one keeps
its own.

## LlmEvent::Retrying

Carries `reason`, which is the *previous* attempt's own words. It used to carry
only how many and how long: the first failure of a request is the only clue to
what is going wrong, and once a retry answers, nothing else records it. The
agent prints it; the `tracing` line prints it too, so a retry storm in the
server's stdout says what it is retrying rather than only that it retried.

## retry_reason

The words for a `Retrying`. A failure the attempt reported keeps its own text;
otherwise the reason is read off what the attempt actually did -- completed with
nothing in it, spoke and stopped before completing, or ended with nothing at
all. Never empty, and there is a test for each of the three.

## status_retryable / error_retryable / with_size_hint

The three parts of "was that a bad minute or a refusal": an HTTP status, the
kind a streamed `error` event names, and the sentence a size refusal needs
added because the provider stops at "too long".

`error_exhausted` is the third answer to that question and the reason
`insufficient_quota` left `REFUSED_KINDS`: a spent allowance is refused by the
provider but is nobody's bad minute, and the retry it gets is the account's
clock rather than this ladder's. It is asked where the provider's own kind,
status or body still exists -- `Failed.quota` is stated there and never read
back out of prose later. `exhausted_words` deliberately leaves out the bare
`quota exceeded`, which several providers use for a per-minute rate limit.

`stated_status` is the bridge between the first two. A streamed failure has no
status of its own, so the one a provider writes inside it -- `code` as a number,
or a `400` opening the message -- is read out and handed to `status_retryable`:
the streamed face is then judged by the very rule the status line gets, and only
a status written where a status belongs counts. A number further into the prose
is prose, and treating it as a refusal ends a turn a retry would have saved.

## stream_once

One attempt at a streaming request, handed back as a channel.

Split out from `LlmClient::stream` so that a retry is just another call: no
attempt carries state into the next one, and the caller drains each the same
way.

Silence counts as failure. A connection that is still open but has stopped
sending is exactly the state that used to park a turn forever: no error, no EOF,
nothing to wake up on.

A stream that ends without its trailing blank line still sent a final event;
dropping what is left is how the last `response.completed` goes missing and the
turn looks like the model said nothing.

## LlmClient::builtin_tools

Provider-side tools are taken from the roster's `builtin_tools` for the model the
session is on. On the Responses, Anthropic, and Chat Completions faces, every
request projects each declared type into a function schema: the model sees a
callable `name` and `parameters`/`input_schema`, while the provider-native type is
retained for execution. Search-like types get a `query`, read/fetch-like types
get a `url`, and an unknown type gets a generic `input` object.

Chat normalizes `delta.server_tool_calls[].calls[]` into the same `web_search_call`
item and reads `delta.annotations` as citations. Stored reasoning is `reasoning_content`
on its assistant message, with that turn's `content` and `tool_calls`; it is not a message
of its own.

No provider vocabulary table lives here. The roster still owns the provider's
spelling; the projection only gives that declared type a shape the model can call.
Undeclared means unprojected and unsent.

A projected call is routed by the agent to `LlmClient::run_builtin`. That method
sends an isolated request containing only the provider-native tool type, parses
the provider's call item and sources, and fails if the response completes without
a call item. The main agent therefore gets an ordinary `function_call` and
`tool_result`, while the search itself still runs as the provider builtin.

### A long plan on the wire

On one endpoint a long `user` turn is measured against a small input ceiling even
though the model's own window is far larger. A single `user` turn carrying the
whole plan is refused with `... exceeds max 32768`; the same bytes split into
several `user` turns, each bridged by an `assistant` turn, are accepted. The check
reads one turn, not the request total, so the accepted request still reports an
`input` above the same number.

`build_head` always applies that shape: the plan is cut every
`PLAN_CHUNK_CHARS` characters on a UTF-8 boundary, an `assistant` `input_text`
bridge is placed between turns, and the last turn stays `user` -- the endpoint
refuses an `assistant` last turn before it reaches the length check. No text is
dropped or reordered; only the message boundaries change. The cut depends only on
the plan bytes, never on the model, tools or provider, so swapping any of those
leaves this prefix untouched. A short plan still fits in one `user` turn and gets
no bridge.

Every message in `input` spells its text `input_text`. A bare `{role, content}`
message is an `EasyInputMessageParam` and its content parts are input parts;
`output_text` is the part of a full output message item, and a strict validator
refuses a message that carries it.

## LlmClient::build_head — one `tools` array

Local functions and projected builtin functions share a single `tools` array on
Responses, Anthropic, and Chat Completions. Both are ordinary function schemas by
the time the main request is sent. The provider-native builtin types are sent only
in the isolated request that executes a projected call, so the main model always
sees a function it can name and call.

The key is omitted entirely when both are empty, because an empty array is not
the same as no `tools` key to some providers.

## handle — provider-side tool items

`web_search_call`, `web_fetch_call`, and whatever a provider invents next
(`*_call`) used to fall into `ItemKind::Unknown` and be dropped: the operator saw
a turn that went quiet while the model was reading the web.

The rule is the suffix, not a list of names -- a name this server has never heard
of must still be visible. `function_call` is matched first, because it is ours
and needs an output; a provider item was already executed where it ran and owes
nothing.

Each one becomes an `Activity` response part: the line opens with the tool's name
(`web_search`, `web_fetch`) and gains a tail from the item itself -- the query,
the URL, the generation prompt -- plus the provider's own progress beats
(`searching`, `in_progress`, `generating`) as they arrive, on the same stream
key. The front-end renders it as `[session] provider: ...`, distinct from
`[session] tool: ...`, because the two mean different things: one this harness
ran, one it did not.

## LlmEvent::Citation

`response.output_text.annotation.added` carries a `url_citation`: the source
behind a sentence. It becomes its own `Activity` line and an operator-only
`notice` row. A search whose citations nobody can see is unverifiable -- the
answer looks the same whether the source exists or the model invented it.

## LlmEvent::BuiltinCall

The provider's own item, kept verbatim (minus any binary payload) so the next
request can send it back.

This is the part that is easy to get wrong. A `function_call` is paired with a
`function_call_output` we produce; a `web_search_call` has no local output,
because the provider already ran it. Replaying it means putting *its own item*
back in `input[]`, exactly as it came. Dropping it rejects the transcript -- the
API sees a turn that mentions a search nobody performed -- and so does replaying
one that lost its payload.

`image_generation_call` carries a base64 `result`. The bytes go to a file beside
the home and the row keeps `result_blob`, so the transcript stays text and small
*and* the item can be sent again: see `docs/notes/server-blobs.md`. What that
replaced -- keep the item, drop the payload, warn at send time -- was cheaper to
build and wrong to live with: a session that generated one picture could not then
carry it in its own history, and every later request was silently shorter than the
one before it.

## 待确认：does every provider take its own `*_call` item back?

Open risk, not verified against a real provider. Replaying an activity item
verbatim assumes the provider accepts an item **it produced** appearing in
`input[]`. OpenAI's Responses API does, when the transcript is self-contained.
A provider that keeps the state on its side instead -- the ones that expect
`store: true` and a `previous_response_id` to continue a conversation -- may
reject it: most likely one HTTP 400 with an `invalid_request_error` naming the
item or the missing `previous_response_id`, on **every** request of a session
whose transcript holds one such item, which would look like a permanently broken
session rather than a bad item.

If that shows up: `[provider] store = true` is already a knob here, and the shape to
send becomes `previous_response_id` plus only the new items, which is a change to
`build_head` and to what `store` is allowed to hold. See
`docs/notes/server-store.md` for why the item is stored verbatim in the first
place.

## the attachment parts: `multimodal::files`

The one place a saved copy becomes a request content part, called from `body.rs` while
the request is written. A row keeps a path, MIME type, modality and home copy id. Image
file ids are resolved when the face accepts them; audio and video use the inline part
their face defines. The path is the last resort for a row written before copies existed.
When nothing can be read, the part becomes a text sentence naming the file. A turn that
has lost an attachment is still a turn.

The provider's id is looked up rather than stored because a provider deletes its files.
`Files` memoises image resolution for the request, so one copy named ten times is one
upload. A face with no part for a modality says so in text instead of receiving an
invented field.
## ItemMeta::text

Text accumulated from deltas. Providers do not all return the finished text on
`output_item.done` (MiniMax sends an empty `summary` array), so the deltas are
the only place the readable text ever exists.

## Usage, and the half of it that matters for cost

`usage.input_tokens_details.cached_tokens` is the provider's own answer to a
question this process cannot ask any other way: was this request's prefix the same
as the one before it? The struct keeps the nested shape it arrives in and exposes
`cached_tokens()`; `None` means the provider declined to say, and is deliberately
not turned into a zero -- a fabricated miss reads exactly like a real one in a log,
and the two have opposite meanings.

It is worth reading because this harness re-renders its prose before every request.
`instructions` sits in front of the whole transcript in the cached prefix, so an
edit to `[prompts]` costs the history behind it. Measured: a session warm at 99% dropped
to 35% on a one-sentence edit -- the tool schemas ahead of it stayed cached, the
conversation behind it did not -- and stayed at 35% after the sentence was put back,
because the next request has to match the request that carried the edit.

Walking into another directory does not cost it any more. The row still records where
the shell stood, but nothing is read off disk into the prose, so the prefix bytes are
the same on either side of a move.

`scripts/fake_llm.py` models the shape a real endpoint was measured to have: the
cache is a token prefix of the *whole* request, quantized to complete 128-token
blocks, so a change inside `instructions` keeps every block before it and
nothing after (see `docs/notes/server-prefix-cache.md`, "measured, against a
real provider"). `FAKE_LLM_CACHE_*` sets the block size, the minimum cacheable
prefix and one of the three lifetime semantics -- `renewing`, `deadline`,
`evicted` -- and `FAKE_LLM_CACHE_TIERS` keyed by `prompt_cache_options.ttl`
gives each tier its own numbers. `FAKE_LLM_CACHE_MODEL=units` restores the old
unit-by-unit model for a comparison. `FAKE_LLM_HOST` names the address it binds,
`127.0.0.1` unless stated, so a harness in a container can reach it through the
host gateway. The fake reports `cache_write_tokens` as
the tokens it wrote, which is a simulation: a real Responses endpoint reports
zero there, and `uncached_tokens()` below is what a bill is priced on. The point
is that a tier policy can be exercised without sending a single paid request.

`Usage::uncached_tokens()` is `input_tokens - cached_tokens`, both from the same
answer. That is the base a write is charged on. `input_tokens_details` also
carries `cache_write_tokens`, but a Responses endpoint was measured reporting
zero even on a cold request that wrote a whole prefix, so the field is kept for
the record and never used to price anything. See
`docs/reference/prefix-cache.md` for the four rates that make up the bill.

## cache directives on the wire

The head is the prose, the tool schemas, then two messages before the transcript: the
**plan** and the start card. The plan is a message and not part of the system text,
because a provider serves an unchanged prefix and drops everything after a changed byte --
a per-session plan inside the system prompt would make every session's prose and tool
schemas new. Measured on the provider that made this necessary: with the plan in the
system text a sibling read 189 cached of 20,158, and with it in a message, 189 again, so
on that endpoint the split buys nothing; what it does buy is a system prompt that no
session ever changes, which is the part a prefix cache can serve at all. See
`docs/reference/prefix-cache.md` for the boundary measurement.

A provider is spoken in one face per request, and the roster says which:
`[[provider]] api` names an endpoint the provider declares, `[model] api` overrides it
for one home, and a name the provider does not offer falls back to the built-in order
(`openai-responses` first). `anthropic-messages` is the second face; its request shape,
its events and what it costs are `docs/notes/server-anthropic.md`. Everything below
describes the Responses face, which is still what every provider but one speaks.

The exact api label `openai-responses-memory-mask` keeps that same Responses face and
declares one private extension. A mask request carries a complete snapshot, never a
delta or a key that means “query the current view again”:

```json
{
  "gongga_memory": {
    "upto_index": 1200,
    "view_generation": 9,
    "visible": [[1, 409], [689, 1200]]
  }
}
```

Every stored input item also has `"gongga_index": <index>`; index endpoints are inclusive and
`visible` is the request's whole geometry: ascending, disjoint, covering every index
through `upto_index`, so what is not in it is exactly what the request hides. Block
identity never travels -- a masked gap is one block, and the session holds them in the
same ascending order, which is what a provider's per-gap measurement is attributed by.
Head-generated cards and plan rows have no database index and stay unannotated. Wire
order is not index order because one step's calls precede its outputs. `upto_index` is the
tape's end, so it is the last item the request **carries**, never the last row the
session stored: the harness's own bookkeeping (`notice`, `live_compact_request`, a
builtin call it cannot replay) advances the event counter but has no wire form, and
naming one of those would be a position no item holds. `store::SENDABLE_ROW` is the one
predicate the walk and the tape's end both read. A request whose end names such a row is
refused -- `2026-11-23`, two mask sessions: `gongga_memory requires every index through
upto_index to be annotated`, because `upto_index` was `last_index` and the marker row sat at
the tail. The adapter must
map by the annotation, consume the fields out of band, and never render them as model
text. Both fields are absent in cut mode and on ordinary Responses endpoints.

The response's standard `usage.input_tokens` remains the full tape. A mask response also
carries `gongga_unmasked_input_tokens` and `gongga_memory_tokens`, the latter one size per
masked gap in the ascending order the view declares them; the harness attributes those to
its own ordered block list, so the request never had to name a block. It persists the
sizes for FIFO eviction and reports visible context and tape position separately.
Cached-token ratios continue to use full-tape `input_tokens`. A mask response that omits
these measurements is a protocol error, not a license to estimate token sizes from
characters.

`build_head` sends `prompt_cache_options` only when the configured tier appears
in the roster's `cache_ttl_tiers` for that provider, and `prompt_cache_key` only
when the roster's `[[provider]] cache_affinity` says this provider documents it (or
this home overrides that). The key carries the session's stored affinity key. New
sessions receive opaque independent keys, while a clone copies its source's key so
the identical transcript can reuse its warmed prefix; it is never a directory.
`docs/notes/server-prefix-cache.md` has what each provider does with it. The same key
also goes out in headers, named by
the roster's `session_id_headers` list rather than one switch per vendor
(`X-Session-ID`, `x-opencode-session`, ...): each listed name gets the same value.
The list travels through
`stream_once` -> `read_stream` -> `read_stream_inner` as `(name, value)` pairs and is
silent -- no header -- when empty. The plan's other requirement, a client-specific
`User-Agent`, is the construction-time `gongga-harness/<version>`, so no request can
forget it. A tier's
window is a claim about the provider, not a constant of this module: a probe
330 seconds into a nominal 300-second tier has too little margin, and no
control case, to say anything about it. See
`docs/reference/prefix-cache.md`.

## next_sse_block

Takes one complete server-sent-event block off the front of `buf`.

A block ends at a blank line, and providers do not agree on what a blank line
is: `\n\n`, `\r\n\r\n`, and even `\n\r\n` all occur. Knowing only one of them
looks exactly like silence -- no block ever completes, so nothing is parsed and
the turn dies on the idle timeout with "no response data", which blames the
provider for a separator nobody promised to send.

The block it returns has its trailing `\r` stripped, so line endings do not
leak into field names.

## parse_sse_block

An SSE `event:` field is optional (HTML 9.2.6 defaults the type to `message`),
and not every Responses provider sends one. LongCat's stream is `data:` lines
only, carrying the event name in the payload's `type`. Reading only `event:`
named every one of its frames `""`: `handle` matched none of them, so a full
200 response streamed nothing and was retried as "the stream ended with nothing
in it".

An explicit `event:` still wins. With none, the name comes from `data.type`;
a payload with neither stays unnamed and is ignored as before. `[DONE]` is
resolved before the JSON parse and keeps its own name.

## repair_arguments

Providers emit arguments that are not JSON: LongCat writes `"description": List
repo structure` with the value unquoted, and a model cut off mid-object can leave
a key with no value. A provider reading its own output back rejects the whole
request -- LongCat answers 500 `function_call arguments JSON parse error` -- and
no retry helps, because the bad text is already the transcript.

So arguments are repaired before they leave the stream parser, cheapest rule
first, and each candidate is kept only if it parses:

1. as sent, when it already parses;
2. with a comma before `}` or `]` removed, outside strings;
3. with a bare value after `:` wrapped in quotes -- the common case;
4. quoted first, then that trailing comma dropped;
5. cut back to the last complete pair and closed, when the tail is partial.

Anything no rule fixes becomes `{}`: a provider can read that, and the tool
result already says what was wrong with the call.

## handle (reasoning deltas)

Not every provider emits `output_item.added` before the deltas, so create the
entry if it is missing: `output_item.done` sorts out the kind from `type`
regardless of how we got here.

## handle (reasoning summary done)

`response.reasoning_summary_text.done` and `response.reasoning_text.done` carry the
whole summary in one event, which is sometimes the only copy: Kimi's endpoint streams
`reasoning_summary_text.done` with no deltas at all in most attempts, and its
`output_item.done` carries an empty `summary` array. Ignoring the done event left every
such step with no reasoning text: nothing to draw, and a stored entry whose summary was
the empty string -- which read, from the front-end, as a model that had not thought.

The done text is the full text by definition, so the item's accumulated text is its
prefix and only the remainder is news: one rule covers a provider that sends both
(nothing emitted) and one that sends only this (the whole text emitted as one delta).
A provider whose done text contradicts its deltas keeps what it streamed rather than
showing a second copy.

## handle (output_item.done)

The readable summary is the provider's if it sends one; otherwise the deltas we
accumulated are all there is. MiniMax is in the second camp: its `summary` array
on `output_item.done` is empty, so without this every stored reasoning entry
would have a blank summary forever.

A `summary` array is a list of *paragraphs* -- one `summary_text` per part -- so the
parts are joined with a newline. Joining them with nothing glued a multi-part summary
into a single line, which is how a reader lost every break the model made; the
front-end then had one row to draw where the model wrote several.

## history_item_to_input

A reasoning row replays as the thought it was, and what goes on the wire depends on
what the row holds.

With the encrypted blob, that is the whole item: the blob *is* the thought, so the
`summary` beside it stays off the request. Echoing both would put every thought into
`input[]` twice, which is a request the provider charges for and does not need.

Without a blob -- a thought a cancel interrupted, kept by `keep_streamed` -- the text
is all there is, so it is replayed as `summary`. Dropping it instead was the older
rule, and it made a cancel lose the half of the turn the reader had already watched.

## Comments moved out of the code

The checker holds a preamble to 120 characters and an `# Invariant` to 400, so the
argument behind a short claim lives here.

**Three bounds, knowingly.** There is no client-wide deadline on purpose: a wall clock
would cover the body too, and a body still producing is the one thing an answer of any
length is entitled to do. What is left needs bounds that know what they are bounding:
`CONNECT_TIMEOUT` for the socket, `headers_timeout` for the answer, `idle_timeout` for
the content. The identity is the client's, not one request's -- every call to a provider
goes through this client.

**`idle_timeout` measures content, not bytes.** Chunks that carry no event (keep-alives,
comments) do not move the clock, so a provider holding the socket open with nothing to
say is as silent as one sending no bytes at all. It is deliberately not "time since the
request started", which would cut a long answer in the middle of writing it.

**A dead file id.** Answered once by forgetting the id and sending again, and *not*
through `retryable`: that counts attempts against a configured ceiling, and this failure
is not a bad minute -- its fix is not another try of the same bytes.

**The stream's invariant, in full.** A failed, timed-out, or empty attempt is retried
with a delay that doubles and has no ceiling: the caller always sees one stream, and each
retry is announced as
`LlmEvent::Retrying`. A panic inside one attempt is that attempt's failure and enters
the same loop, so it never ends this stream by unwinding past it. How far an attempt got
is not a reason to stop: only the provider saying the request itself is wrong ends this
stream.

**Two lifetimes in `build_head`.** The plan joins the prose because both change only
when a file does. The card does not: the prose follows an edited template while the card
is stamped once.

**The tier is a per-request argument.** `stream` takes the tier its caller chose and
hands it to `build_head`, which writes `prompt_cache_options` only when the roster
declared that spelling. A retry replays the same head bytes, so one stream cannot
change tier halfway. The `usage` row records the tier actually sent, not the
client's static setting. See `docs/notes/server-agent.md`.

## A moderation verdict is retried, and a turn that keeps collecting them stops

`DataInspectionFailed` / "Output data may contain inappropriate content" reads like a
refusal and is not one. Measured on `qwen4-max-preview`: 5 refusals in 1,840 requests
(0.27%), reproduced against the same key and the same stored input, and fired once with
**zero** generated text -- with the verdict flipping on a field of the request rather
than on a word of it. The prompt replays clean, the captured thinking is ordinary work,
and a keyword scan of three sessions found nothing. So the inspection is misfiring, and
the request is worth sending again.

It is retried under `MODERATION_RETRIES` of its own, never under `max_retries`: a home
that sets that to 0 gets *no ceiling* from it, and a provider genuinely blocking
content must not loop for ever. Exhausted, the verdict stands, the turn ends,
and the failure is the monitor's -- which is the same path a refusal always took.

`agent` adds the second half: each absorbed verdict is counted per turn, and the fourth
stops the turn with a `ProviderFailure` naming the pattern. That is the case the retry
must not hide: a provider that keeps refusing is not a bad minute, and only the monitor
(and the person reading it) can decide about the tier.

## A budget that fits is not a budget that answers

`reserved_output_refusal` reads the input a mask backend named and resends the same view
with `ceiling - input` of answer. That fits **by construction** -- and that is the whole
problem: when the input sits two tokens under the ceiling, the budget that fits is two
tokens, which cannot hold an answer.

Measured on the rig (`minicpm5-2b`, ceiling 20000), A/B run `general-3`: input 19998, the
asked 4096 refused, the budget shrunk to 226, and the response came back `incomplete`
with `reason=max_output_tokens` and **nothing in it**. An empty completion is normally a
bad minute, so it was retried -- nine attempts, delays reaching 256 s, the view never
masked and the turn never ending. The session sat at the wall for a quarter of an hour.

The rule now: **a budget already shrunk to fit, whose response then completed empty, is
the view's refusal.** `ceiling - input` was tried and did not leave room for an answer, so
resending the same view can only repeat it. It is reported as a capacity refusal, which
the agent answers by halving the visible limit and evicting -- or, when the view is
already at the ordinary tail, by failing the turn. Mask more, or fail; never spin.

No threshold is invented for "too small to answer": the evidence is the provider's own
empty completion after the correction, not a guessed minimum.

L3: `.dev/probe/wall_probe.sh` pins the fake to that wall (stated input 19998 of 20000)
and asserts the turn ends, the reservation was tried first, a capacity decision was
reached, and no exponential-backoff resend of the same view occurred.

## The answer budget is the model's window; a refusal is the measurement

`wanted_output` used to ask for `window - last measured input`. That made a request whose
content fits unsendable, and it did so in the two ways a measurement can be wrong.

**A provider sometimes reports the sum of several passes.** `benchmark` turn 182 step 4 ->
turn 183 step 0: the body grew 0.3% (1,129,696 -> 1,135,271 bytes) and `input_tokens` went
296,224 -> **890,646**, with `cached` 883,968 = exactly `3 x 294,656`. The step's SSE carried
`response.web_search_call.in_progress/searching/completed`: the gateway ran the request three
times and summed it. The next step, with no search, read 298,680 again. The same shape
appears on `qwen-token-plan` and `kimi-coding` sessions with no provider-side tool at all
(`lichen-vm` 146,590 -> 292,326, `net` 230,927 -> 462,922, `linux` 69,534 -> 136,896), so it
is not one vendor's quirk -- 17 such spikes over 5 sessions, every one with the body within
6% of the step before.

**A measurement above the window has no remainder.** With `spent` at the inflated 1,349,618
and a 1,000,000 window, `window - spent` is negative, so the old code returned the model's
whole output window (384,000). The provider then refused: `674688 in the messages, 384000 in
the completion`, over its own 1,048,576 -- a request at 64% of the window that could not be
sent. The recovery path knew only the mask face's wording and resent the identical body
twenty times.

The rules now:

- **The budget is the model's `max_output`, every request.** It never moves with a
  measurement, so no measurement can spoil a request.
- **A measurement a body cannot hold is billed, never stored** (`usage_suspect`): a token is
  at least one byte, and no text is denser than two, so `input_tokens * 2 > sent_bytes` is
  not this body's size. A step whose provider-side tool ran is suspect for the same reason.
  The session keeps the last position it trusted, the row keeps its `tps`/`ttft`/cache, and
  `set_live_compact_baseline` is skipped so the compaction clock is not poisoned either.
  Measured separation: every spike is 0.66-1.81 bytes per token, and the 0.1st percentile of
  33,867 healthy requests is 2.57.
- **A window that refuses halves the answer** (`context_overflow_refusal`), four times at
  most, down to 4,096. The wordings it reads are measured: the OpenAI-shaped body names
  both halves (`in the messages` / `in the completion`; 2026-12-24 on DeepSeek's Responses
  and Anthropic faces), and MiniMax's Anthropic face answers `invalid params, context
  window exceeds limit (2013)` (2026-12-24, `agent-painter/tangent-fix` step 124, where the
  901,913-token body plus the 384,000 answer budget met its 1,048,576 window). A
  picture-bearing step is charged by its route rather than its bytes,
  so it reads as suspect too; the cost is one stale step, not a lost turn.
