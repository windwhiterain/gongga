# server/config.rs

## DEFAULT_SESSION_MODEL

The model a session runs on when the session itself names none, as
`provider/model_name`. It is a constant and not a config key on purpose: a config
key would be a *server* setting that quietly decides what every session runs on,
and a session's model is something a caller states.

`set_session --model` still overwrites it per session, and that write is what the
session keeps. A build that leaves this empty instead makes `set_session` require
`--model`, which is the right answer for a machine with no fleet-wide default but a
poor one for interacting: creating a session from a window would mean typing a
model name every time.

The stated value is `gongga-official/minicpm5-2b`: the community roster's
free, keyless endpoint, so a machine that has just installed gongga starts a
session without an account, a key or a price list. It is a *default*, not a
policy — anything else the roster carries is one `--model` away, and a machine
whose roster lacks that entry fails at `set_session` naming the model it could not
find.

## DEFAULT_MAX_OUTPUT_CHARS

Tool output larger than this is capped and spilled to disk. Sized so an ordinary
command still comes back whole while a `cat` of a source file does not smuggle
the whole file into every later request.

## DEFAULT_COMPRESS_ABOVE_TOKENS

Compress once a single request would carry more than this many input tokens.
Only a fallback for a model whose context window the roster does not state;
otherwise the threshold is a share of the window itself.

## DEFAULT_CONTEXT_LIMIT_PERCENT

The share of a model's window a `--context_limit` percentage defaults to: SPEC's
`initial: "70%"`. The rest of the window is headroom for one step's output.

It used to be a constant in `agent.rs`, which made SPEC's initial unreachable: a
home could not change the one number every session started at. It is
`[agent] context_limit_percent` now, and both readers of it -- the notice budget and
the `context_limit` a `session_info` reports -- ask the config, so the title and the
request cannot disagree about it the way they once did about a level.

## ModelConfig::provider

Roster id of the provider this configuration points at, when it points at one.
`None` means the built-in default was used because the machine has no roster,
and it is only used in messages.

## ModelConfig::model_name

The half of a model the API takes in its own `model` field. `ModelConfig::model` is
the whole thing -- `provider/model_name` when the provider is known, the bare name
when the roster could not place it -- and it is what a session records and a title
shows. The two exist because a request needs the second and every answer about "what
are you running" needs the first.

## ModelConfig::context

Context window of the model, when something told us. `--context_limit` is a
percentage of this, so without it a percentage has no meaning.

## ModelConfig::headers_timeout

The provider has this long to answer with response headers, the upload of a
request included. A provider that accepts the connection and then goes quiet
never sends them, and nothing else in the process is waiting to notice. It
bounds nothing about the body: see `idle_timeout`.

## ModelConfig::idle_timeout

The longest the model may go without *saying* something. Only an event that
carries content moves this clock -- a chunk holding nothing but keep-alive
noise does not -- so a provider that holds the socket open while it thinks is
as stalled as one that sends no bytes at all.

There is deliberately no wall-clock bound on the body. A total deadline covers
the response as well as the answer, and it cannot tell "not answering" from
"still writing": measured on real runs, one response reached 470 s (46.8k
output tokens), and every cut-off landed at the deadline to the millisecond
rather than at any network event. A response's length is bounded by the
provider's own output cap, not by a socket timer.

## ModelConfig::max_retries

Extra attempts after a request fails, times out, or comes back with no content
at all. `0` is no ceiling: retry until the turn is cancelled; the shipped content
states `5`. The value in force is the one in the installed snapshot -- the read at
startup or by `update_config` -- never a fresh look at the file: editing the home's
`config.toml` or restoring it with `git checkout` without `update_config` leaves
the old ceiling running (`docs/notes/server-llm.md`, measured 2026-12-30).

## ModelConfig::retry_base

First retry delay; every further attempt doubles it, with no ceiling, so a provider
having a bad minute is waited out rather than hammered. The ceiling that used to
follow it is gone with `[model] retry_ceiling_ms`: a delay that is never capped has
no cap to configure, and a field that no longer means anything is worse than a removed
one. A home still carrying the key is read and the key is ignored. See
`docs/notes/protocol-retry.md`.

## No timeout is configured

A call's wait is the call's own: `wait` on `exec`, `time` on `wait`, and a call
may ask to wait as long as it likes. What is left in code is `CALL_TIMEOUT_MS`, and
it is not a wait at all: a tool uses it inside itself, against an execution it
runs, to tell a hung mechanism (a fault) from slow work. No caller sets it, no
caller is told about it, and while the harness is correct nothing a caller sees
depends on it.

## ToolsConfig::max_wait

The longest one call may wait for its answer: `[tools] max_wait_ms`, or
`GONGGA_TOOL_MAX_WAIT_MS`, sixty seconds when neither says. Read from the same
`[tools]` table the shell and interpreter settings live in, because it is the same
subject one level up.

It is a ceiling on waiting, not on the work. A call that would need longer is refused
and told to say `detached`, which is a call that answers at once and reports when it is
done -- so the ceiling never costs the work, only the turn's hold on it.

## ToolsConfig::max_output_chars

The longest answer one tool call returns, in characters: over it the answer is the
notice alone and the whole thing is written to disk. Without it a single `cat` of a
source file parks tens of kilobytes in the transcript and every later step pays for
it again. `read` is not capped (`laws::capped`): it pages itself with `offset` and
`limit`, and its schema does not offer `max_output`.

One cap for every capped tool call, whatever answer it carries, and a call's own
`max_output` overrides it for that call. A tool that capped as well would be a second
answer to the same question, and the smaller number would win -- which is why no tool
caps. A command door is not a tool call and is not capped. `0` is no cap. See
`server-tools-mod.md`, "laws: the arguments every tool call carries".

## AgentConfig::compress_above_tokens

Send the context notice once a request would carry more than this many input
tokens. `0` disables the notice, which will eventually hit the provider's context
limit.

## AgentConfig::plan_change_tolerance

How much of a planned entry's lines may change before the entry is re-sent instead of
kept and patched. The default is the size of one edit a reader makes in one place: a
paragraph, a rule, a row. `0` restores the old behaviour exactly -- any change to a file
the plan carries is a new item and a re-billed prefix.

A share rather than a count of lines, because these files are of wildly different sizes
and one file's paragraph is another file's whole content. What the share is compared
against, and why the comparison is the larger of the removed and added lines, is
`docs/notes/server-diff.md`.

## AgentConfig::prefix_cache_plan

Whether a session's head carries the one-shot meta plan at all. `true` (the default)
plans the references the first message names and stamps them into the prompt row;
`false` skips the injection entirely, so the head is only instructions, card and
parameters, and a `@file(...)` in a message stays the path it is: no file body enters
that session. The switch is
for a small-context model whose window the planned head would fill: the plan is
stamped once and no `memorize` can mask it, so a session that cannot afford it must
never be given it.

A model's own `prefix_cache_plan` (SPEC's `ModelConfig`) overrides this default;
`None` follows the file. Like every head fact it is read when the head is stamped and
never re-rendered: changing it moves only sessions that have no head yet.

## Config::load_with_home

`--home` is the most specific thing the operator typed, and it also decides where
the config is looked for when `--config` is not given. Everything downstream --
database, logs, detached-job records, the instance lock -- already keys off this
one field, which is why there is nothing else to override.

## Config::load_with_home (`[session] mode`)

A new session is born in the mode the home's `[session] mode` states -- `all` or
`read`; absent or empty is `all`, which is also the value a row that stored no mode
reads as. It is the creation default only: `set_session --mode` moves a session
afterwards, and an old row keeps reading as `all` whatever the file says now, so a
config edit cannot hand an existing session more rights.

## Config::load_with_home (`[session] archive_after_secs`)

How long a session stays inactive before the archive sweep moves it into `archive.db`
beside the live database; absent is `DEFAULT_ARCHIVE_AFTER_SECS`, three days, and `0`
archives nothing. `GONGGA_ARCHIVE_AFTER_SECS` states the same value. It is a threshold,
not a budget: what it decides is when a row is moved, never whether it is kept. See
`docs/notes/server-archive.md`.

## Config::load_with_home (key)

Without a key anyone on the network could drive this machine's shell, so an
unconfigured server mints one and writes it down rather than starting open.

It writes it to `server.key`, beside the config and not inside it. A config file
is content the harness ships, a reader edits, and the two merge; a minted secret
has no business in a document with two authors, because the merge would either
overwrite the secret or be blocked by it. `[server] key` is not read.

## Config::load_with_home (remotes are not here)

A remote — a `host`, a private key's `identity`, a `runner` path — is this machine's
fact, and this file is the merged one. So the list is read from
`~/.agents/remotes.toml` (`crate::remotes`) and a `[remotes.<name>]` table left here is
warned about at startup rather than honoured. The reasoning is the key's, one section
up, and the file is `docs/notes/server-remotes.md`.

## Config::load_with_home (`[remote] answer_timeout_ms`)

The longest a peer may stay silent, at its greeting and at every answer, default 30s.
It is the network clock: on expiry the request is an error naming the operation. It is
**not** the clock a call goes to the background on -- that one is the call's own
`timeout_ms`, measured on this machine -- and the two are deliberately not one number,
because a peer that never answers must not be able to keep a turn waiting. See
`docs/notes/server-remote.md`, "two clocks, and neither is the other's".

## Config::load_with_home (roster)

The roster (`~/.agents/gongga-agents/providers.toml`) is the machine's own list of
providers, endpoints and model context windows. Consulting it means the common case needs
no configuration at all, and it is the same list `--model` accepts, so there is one
answer to "what models exist".

## Config::load_with_home (api key order)

The roster is the machine's own answer, so a key written in it is used before
any fallback: a file that names the key is more specific than one that only
names a variable.

A provider key comes from one of three places, in order: `GONGGA_API_KEY`, the
variable that provider names (`api_key_env`), or the `key` written in the roster.
Nothing outside this repository is consulted.

## Config::load_with_home (max_retries)

`0` is no ceiling: retry until the turn is cancelled. A long run must not die
because a provider had a bad minute at hour three, and nothing about a
provider's recovery time is knowable in advance. A nonzero value counts attempts,
not the delay, which doubles with no ceiling of its own.

## pick_model

Precedence is "the more specific word wins": a model named in full carries its own
provider and is placed whatever else is said; otherwise a provider and a model name
are the two halves of one model; a model name alone finds the provider that carries
it; nothing at all takes the roster's first usable entry.

The first rule is what lets `model = "deepseek-official/deepseek-flash"` and
`model_name = "deepseek-flash"` be the same setting written two ways, instead of two
settings that could disagree.

A configuration that names something the roster cannot place is a warning rather
than a failure -- the built-in default still gets the server up, and the line
says what was actually used, which is how a typo is found.

## ModelConfig::builtin_tools / ModelConfig::modalities

Both come from the roster entry the session is on, never from this file. They are
capabilities of a *model*, not of the server: a session pointed at another
`--model` must not inherit the default entry's web tools or its eyes, which is why
`for_entry` copies them along with the base URL and the model name.

`accepts_modality` and `modality_refusal` are the one reader of `modalities`, and
`modality_refusal` quotes the list back, so the refusal names the roster entry that
said no. An omitted list is unstated and refuses nothing; an explicit empty list is
text-only and refuses every attachment. Text is implicit for every chat model and is
not repeated in the stored list. See `docs/notes/server-providers.md`.

Both fields are taught in the shipped config's comments, which is the file a home
actually receives -- see `docs/notes/server-ship.md`. Nothing here writes a config:
a value the loader invented would have to be copied into a file to be edited, and
the copy is how this project lost the argument about which of the two was true.

## ModelConfig::for_entry

A session that names its own `--model` is choosing a different brain, not a
different protocol: timeouts and retry policy stay exactly as configured.
The prose is not part of this struct any more at all -- a prompt belongs to
the request and is rendered per step, so a model swap cannot carry an
instruction from the model it replaced.

Provider-level session affinity is part of the brain too: `for_entry` must
overwrite `cache_affinity` and `session_id_headers` from the entry, not keep
the default model's values. A session pointed at a provider that requires a
session header otherwise sent an empty list and was rejected with HTTP 400;
the fake LLM never checked the header, so only the real relay exposed it.

## prose this module no longer owns

Two tests used to read the system instructions out of a compiled-in file and
complain about a stray escape or a missing space. The prose left the binary, so
the tests left with it: a Rust test that asserts a sentence in another repository
is a build-order dependency disguised as a test. What is still checked in Rust is
the shape of the hand-over -- that `modality_refusal` receives the roster's own
modality list and that an unstated list refuses nothing -- which is this module's
claim, not the config's wording.

## Config::config_path

`Config::config_path` is the file the loader actually read, kept on the struct so the
prompt templates are read from that same path. A server started with `--config
/tmp/other.toml` would otherwise take its values from that file and its prose from
`<home>/config.toml`, which is two answers to one question -- and the second one is
where a test home's edits would silently never land. It is made absolute for the same
reason `home` is: a relative path means something different to whatever child reads it
next.

## persist_key, read_key_file

One line, the key, nothing else: the file is read with a trim, so an editor's
trailing newline is not part of the secret. An absent file and an empty file mean
the same thing -- "not here" -- so a half-written key file falls through to the
next source instead of authenticating with an empty string, which would be the
same hole as having no key at all.

## the section is `[model]`

The table says what a session runs on, so it is named after the thing it holds: the
`[model]` table, `ModelConfig`, and a `model_name` inside it for the half the API
takes. It was `[llm]`, then `[provider]`, and the second name was the mistake: a
provider is the company, not the brain, and a table called `[provider]` holding a
`model` was the same confusion one level down. Both older spellings are still read
-- `[llm]` fell back to the roster, `[provider]` is a serde alias -- so an old home
keeps working and the next content change brings the new table in.

## where the file is, and who writes it

Not this module either way. A home's config is the content's own file, read in the
checkout the home keeps (`<home>/ship/...`, see `server-ship.md`): nothing copies it into
the home, so `--config` is the only thing that reads a different file, and an edit to the
content's file is read at the next request. A home whose checkout has no such file is
refused at start, naming the path; `config_path` is that path made absolute, so the prompt
templates and the values are always the same file.

`[server] home` is the one key a config cannot decide when it is read from inside the home:
the file would have to be found before the home it names was known. It is still read for a
config outside the home (`--config`), and a config inside a home that names another one is
warned about and ignored.

## cache_tier / cache_affinity

`[model] cache_tier` (or `GONGGA_CACHE_TIER`) names the cache tier to ask for. It
is a request, not a command: `LlmClient::new` keeps it only when the roster's
`cache_ttl_tiers` says this provider offers it, because a field an endpoint ignores
would price the plan for a tier that was never in force. Absent means no cache
directive at all, which lands in the provider's default tier -- still the only
tier `docs/reference/prefix-cache.md` allows a plan to price.

`cache_affinity` says whether a request may carry `prompt_cache_key`, and **it is a
provider's fact, so the roster owns it**: `[[provider]] cache_affinity = true` means this
provider documents a field that keeps requests sharing a prefix on one node. LongCat
states it (measured on this machine: 0/5 cached without the key, 5/5 with it); MiniMax's
pages document no such field, so nothing is sent there and no reading of it can be
explained by a key. A provider that states nothing is sent nothing -- a field nobody
documents buys nothing, and an endpoint that rejects an unknown one fails the request.

`[model] cache_affinity` (or `GONGGA_CACHE_AFFINITY`) still overrides the roster for one
home. The value is the session's stored **affinity key**, not a directory or its row
id. Independent sessions receive independent opaque keys; `clone_session` copies the
source's key, because its transcript is a copy and should reuse the prefix the source
warmed. It creates no cache and costs nothing; it only routes. See
`docs/notes/server-prefix-cache.md`.

## session id headers

The same stored affinity key also travels in headers when a provider documents one.
Rather than one switch per vendor, the roster lists exact wire names:

    [[provider]]
    session_id_headers = ["X-Session-ID"]          # Tencent: pin an inference instance
    session_id_headers = ["x-opencode-session"]   # OpenCode Go: per-conversation routing

`[model] session_id_headers` (or the comma-separated `GONGGA_SESSION_ID_HEADERS`)
overrides it for one home. Every listed name gets the same value as
`prompt_cache_key`, and an empty list sends nothing -- an unknown header is not the
same risk as an unknown body field, and a provider may document one without the
other. The other OpenCode Go requirement, a client-specific `User-Agent` rather than
a generic library name, is already met by `gongga-harness/<version>`.

`[model] api` (or nothing: the roster's `[[provider]] api`) names the face a request is
sent in. `openai-responses`, `openai-completions`, and `anthropic-messages` each decide
the URL, body, stored-row conversion, and stream parser, so the label is read once when
the client is built. `max_output_tokens` comes from the roster's model
entry when the home says nothing; the anthropic face requires it, and a request in that
face with neither is refused rather than given a guessed length.

`[model] cache_margin_pct` (or `GONGGA_CACHE_MARGIN_PCT`, 5 by default, capped
at 50) sets where in the tier's window the next heartbeat fires:
`window * (100 - pct) / 100`.

Whether a session has a heartbeat at all is the session's own state, not a
machine setting: `set_session <name> --config '{"dream":true}'` turns it on; `false`
turns it off. The default is `false`; server-created monitor sessions default to
`true`. A fire of a new checkpoint first dreams, the second
fire of that checkpoint asks for handoff, and no more arrive until a new user
prompt; a fire with no generation stage to advance sends `(time notice: ...)`.
The tier is likewise the session's: `set_session <name> --cache_tier <name>` fixes
the tier every request sends, and omitting it takes the shortest tier the model
declares. Both live in the `sessions` row, so a restart restores them and re-arms
idle sessions. With no declared tiers the window is zero and the heartbeat is
inert. See `docs/notes/server-commands.md` and `server-dream.md`.

## What is refreshed, and what placed the process

`config.toml` is a file the machine's owner edits, not a startup argument. The
server reads it at startup and then only when `update_config` is called. Two
things come out of it, and they are not the same kind:

| what | when it is read | why |
| --- | --- | --- |
| the model, the timeouts, the retries, the shell, the tool rows, the `[channel.*]` names, the agent numbers, the disk threshold | from the installed snapshot (`Current::now`) | an edit changes the next request or channel after `update_config`, without a restart |
| `home`, `db_path`, `bind`, `http_bind`, `key` | once, at startup (`Current::anchor`) | a database and listening sockets do not move |

`http_bind` is loopback-only in this build and defaults to `127.0.0.1:0`; the kernel chooses its port. The bound address is written to `<home>/server.http` and exported as `GONGGA_HTTP`. It is an anchor value because a listener cannot move after startup.

`commands::refresh_config` is the one refresh door. It validates a complete
read, installs the config snapshot, rebuilds the tool registry, replaces the
prompt snapshot, and compares the command catalog before and after. A changed
catalog is republished as one whole `Commands` event, its documented change
unit; an unchanged catalog publishes nothing. The harness calls the same door
after a background ship settle and `update_ship` writes the config.

The values built *from* the file are keyed on the read that built them
(`Config::read`): a `LlmClient` carries its base URL and timeouts, so the next
route after a successful explicit read rebuilds it. The tool table is rebuilt by
the refresh door rather than lazily by a reader. Two explicit reads of identical
bytes still advance the read, because only a successful read says the file was
intentionally installed.

`Channels` holds the `Current`, not a copy of these tables: after `update_config`,
a `[channel.<name>]` added while the server runs is the next start's. A session's
mode is stored in its row and read at each channel launch, so a mode changed mid-turn
lands on the next program. There is no exec-account table or setup prompt.

Legacy `[exec]`, `[exec.read]` and `[exec.setup]` tables are unknown to the loader and
ignored; no code creates an account or reads a password from them. Content protocol 32
removes the shipped setup table and retires the `exec-setup` skill. See
`docs/notes/server-exec.md`.

A file that stops parsing is refused by `update_config`: the last good config,
tool registry and prompt snapshot all keep serving. Readers never stat, watch or
poll the file. The home's `[prompts]` win over the pinned defaults in the same
installed snapshot.

`[transport]` in `config.toml` feeds `TransportConfig`, which becomes a
`ChannelConfig` in `server/transport.rs`. A `mtu`, `window`, `keepalive` or
`idle_timeout` written here is taken as the operator's word: `tune_for_peer`
changes only fields still at their defaults, so an explicit `mtu = 1400` stays
1400 on a loopback peer too.

The template writes `mtu = 1200` and `window = 64`, which are exactly the
defaults. That is deliberate: leaving them at the defaults is what lets a local
window pick up the loopback tier (0 ms ACK delay, 1 ms tick, 8192-byte frames,
10 s keepalive) without a config change. Changing either to a non-default value
opts that field out of the tier. See `docs/notes/protocol-channel.md` for the
whole table and the SSH-tunnel blind spot.
