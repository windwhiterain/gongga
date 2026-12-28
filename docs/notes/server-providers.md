# server/providers.rs

## providers

The machine's LLM roster: one `providers.toml`, from the community checkout.

One file already describes every provider a group of machines can reach: endpoints,
keys, model catalogue, context windows. Reading it is what lets a session say
`--model deepseek-official/deepseek-flash` and be understood, instead of every
caller restating a base URL and the name of an environment variable.

## three layers, one shape

A roster that names a model once per way of reaching it repeats what the model is:
`ernie-5.5-flash-preview` arrived twice (千帆's metered face and its Token Plan),
`qwen3.8-max` twice, DeepSeek's models once per reseller. The repeated facts are the
same facts; what differs is the price and the name on the wire, and both differ per
route.

So the file states three tables and this module reads them as one:

- `[[model]]` -- what a model is, wherever it is sold: context, longest answer, the
  levels it reasons at, modalities, parameter count.
- `[[route]]` -- a way of reaching a provider: endpoints, the variable its key lives
  in, cache lifetime, quota queries. It is what `[[provider]]` was.
- `[[serving]]` -- one route selling one model: `route`, `model`, optionally
  `wire_id` (the name that route's API takes, defaulting to the model's id) and any
  field this route states differently, price mostly. The shared model's id stays on
  the expanded row as `model_id` (`Entry::model_id`), whatever `wire_id` renames the
  route's own `id` to; `Catalog::model_id` resolves any spelling of a model to it,
  and that is the space an argument alias is kept in (`docs/notes/model-aliases.md`).

`expand` turns the three into `[[provider]]` rows before anything else reads the file,
so there is one parse path and no second way to assemble a catalog. It runs before
`resolve_scripts`, so a route's `quota_query.script` is still resolved against the file
that wrote it. A model row's `max_output` -- the roster's spelling -- becomes
`max_output_tokens`, which is what this crate deserialises.

A serving naming a route or a model no table declares is a refusal that names it: a
typo must not become a provider selling nothing. A `[[route]]` that declares its own
models is refused for the same reason -- that is the duplication this replaced. Two
servings of one model on one route are refused too.

`[[provider]]` still parses exactly as it did: the same row spelled inline, which is
what a route that sells a single model keeps using.

## Price

The roster records what each model charges -- `[serving.price]`, or the inline
`[provider.model.price]` -- and the price is not optional: `input`, `cache_read` and
`output` are three numbers the row must state, and none may be negative. Zero is a price:
a relay may charge nothing, and a free row says so instead of leaving the field out. A
missing number fails the roster's parse; a row with no price at all is refused with
`states no price` when a session's model is resolved. A zero is never rewritten: the plan
reads the rates as the row states them. A bare row may still take its price from a route's
catalogue, which is the one way a price arrives at runtime.

The unit is the roster's own and this module never reads it. Converting a currency or
normalising a unit would need a table of every provider's convention, and it would buy
nothing: the plan that consumes the price compares sums within one model, so the unit
cancels. `output` is required and unused -- nothing here plans against what an answer
costs.

The file carries a lot this server has no use for -- quota endpoints,
holiday calendars. Only what a request needs is parsed and the rest is ignored,
so the roster can keep growing without breaking this.

Nothing here is fatal. A missing roster is a server that falls back to its own
defaults; a broken one is the same, plus a line saying why. Refusing to start
because a file we merely *prefer* is malformed would make the roster a worse
dependency than not having it.

## cache_ttl_secs

How long a provider holds a cached prefix is that provider's fact, so the roster states
it per `[[provider]]`, in seconds, and `Entry` carries it to the plan: a chain whose front
is older than that is dropped before the next plan chooses. The roster writes it in two
layers on purpose -- `cache_ttl` and `cache_ttl_estimate` are prose for a person ("5
分钟，命中即续期", "约 5 分钟"), and `cache_ttl_secs` is the number a program reads.
Nothing here parses prose, so a provider that states no number keeps `None`, and the plan
treats it as holding its cache forever.

A provider with more than one tier keeps its other tiers in `cache_ttl_tiers`, and
`cache_ttl_tier` names the one `cache_ttl_secs` is. What modes exist, which wire field
selects a tier, and how each of them bills: `docs/reference/prefix-cache.md`. Neither is read here: this server
sends no cache directive, so the tier in force is always that one, and the others are a
fact for whoever later teaches it to ask. See `docs/notes/server-prefix-cache.md`.

See `docs/notes/server-prefix-cache.md` for what the plan does with it.

## roster_paths

One file: `~/.agents/gongga-agents/providers.toml`, the community repository's
checkout. `GONGGA_PROVIDERS_CATALOG` still names a file and means it — an
override is a test rig or a fork.

**This used to be two files, merged field by field**, and the reason it is not is
the one the merge could never answer: a machine's own facts (its keys, its private
gateway, its self-hosted llama.cpp) had no home of their own, so they lived in an
overlay that had to be re-merged on every read, and the overlay and the checkout
disagreed about what "the current price" was. The machine's facts are now a branch
of the checkout: `local` on top of `main`, upstream changes arriving as a rebase.
A rebase is a conflict a person resolves once; a merge on every read is a
disagreement nobody looks at.

It also decides what can be committed. The repository is public, so it never
holds a secret: `key_env` names the variable, and the value lives in the
environment. A machine that keeps one on disk keeps it on its own branch, off the
remote.

An **empty** `key_env` is the one stated exception, and it is a claim about the
route rather than a missing name: `key_env = ""` says the endpoint needs no
credential. Resolution answers it with an empty key and an empty variable name
(`credential`), `LlmClient::new` accepts that pairing instead of refusing the
start, and every request goes out with no `Authorization` header at all
(`with_bearer`). A route that names a variable still must have a value: sending
the request unauthenticated would come back as a provider error nobody can read.

## refresh

The roster and `~/.agents/keys.toml` are read once at startup. After that they are
snapshots, not live views: editing either file changes nothing until
`update_providers` re-reads both. The command advances the roster generation only
when the read states different facts (the providers and the keys), and republishes
`Models` and the command catalog only when the generation advanced. An unchanged
refresh retires nothing and publishes nothing.
A cached LLM client carries the generation it was built for, so the next request
after a changed refresh builds a client from the new endpoint and credential.

A malformed roster leaves the last good snapshot and its generation in force;
`update_providers` reports the parse problem without retiring working clients.
There is no stamp check, watcher or generation poll. Discovery scripts still
announce rows when they finish, through the same publication door, but that
announcement does not advance the filesystem-read generation.

## Catalog::load_file

One file, read once. A missing roster is the normal case for a fresh machine and
is not worth a line; a file that does not parse is reported once and costs the
whole roster, because there is no second layer to fall back on — the roster the
machine runs on is the only one there is.

Nothing but what a request needs is parsed. `[calendar]`, `[peak_off_peak]` and
the per-model fields this server ignores (`tier`, `params`) are carried through
untouched: the roster is also read by tools that want them, and a parser that
dropped what it did not understand would make the file un-annotatable.

## models_script, attach_scripted_models

A relay can offer more models than anyone would name by hand, and the set moves
with the subscription. Such a provider names a `models_script` instead of a list
of static `[[provider.model]]` rows: the script GETs the relay's own catalogue
and prints a `FileModel` array on stdout, which is read exactly like a static
row. The key is never an argument -- the script reads the variable the entry's
`key_env` names, the same contract the quota scripts use, and the server sets
that variable to the credential a request would use (keystore first, `key_env`
as the fallback), so the process's inherited copy can never shadow a key rotated
in `keys.toml`.

`merge_scripted` joins the scripted rows to whatever static rows exist. A
scripted id a static row already names fills that row's gaps instead of adding a
second one: `Model::fill_gaps_from` sets only the fields the file left empty, so
a relay supplies the price and the title it alone knows and cannot restate a
context the roster states. That is what lets a relay sell a model whose facts
another route already carries -- the serving names the shared model, the script
hands it a price, and no second copy exists. A provider with no static rows is
simply all script. Either way the two sources never duplicate an id; the script's
output is parsed through `model_from_file`, so the JSON field names are the ones
this crate deserialises -- `max_output_tokens`, not the TOML-only `max_output`.

The run is a bounded child process (`run_bounded`): stdout and stderr are pumped
on their own threads so a pipe that fills cannot deadlock the child, and a
watchdog kills a child that overruns `SCRIPT_TIMEOUT`. A failure is never fatal
to the roster -- no Python, a bad exit, a timeout, or bad JSON is a
`tracing::warn!` and the static rows stay in place, never emptied. A relay whose
catalogue is momentarily unreachable still answers on every model it already had
rather than coming up with none.

A reread through `update_providers` rebuilds the roster from the file, which
states the static rows and nothing about the scripted ones -- so the rows a
script found are gone until that refresh's script run joins them again. The run
is keyed to the generation it was started for (`SCRIPTED`), and a reread starts a
new one. Starting it once per process instead would empty a scripted provider
until a restart.

## QuotaQuery, resolve_scripts

`[[provider.quota_query]]` is how this machine reads what a provider still
allows: `unit` says what the numbers mean (`percent-left`, `cny-left`, ...), and
`script` names the reader that fetches them. The roster's other fields there
(`url`, `jsonpath`, `auth`, ...) describe the endpoint for a human; nothing in
this crate speaks them.

`script` is a path inside the roster that wrote it, and it survives as the
absolute path it names: `resolve_scripts` rewrites each relative `script` while
the directory it came from is still known, because a path relative to a file is
only meaningful next to that file. Only a query that names a script is kept as
something the server can read.

## Catalog::quota_of

A provider's quota queries in file order, plus the credential a request to that
provider would use -- the scripts read the key from the environment variable
their own entry names, and passing the resolved key in is what makes a literal
key in the roster work as well as an exported one.

## One file, no merge

There is no `merge_into` any more, and the paragraph that used to sit here
described why not to replace a provider whole. Both were answers to a question
that no longer exists: with one file there is nothing to merge, and a machine's
disagreement is a commit on its own branch rather than an overlay.

File order still means what it meant — it is the default preference order
(`Catalog::default_entry`) — and `[model] provider` in `config.toml` is still
how a server's own choice is stated.

## Model::context and Model::unmasked_context

`context` is the complete-tape input+output ceiling, when the provider publishes one.
`unmasked_context` is the visible input+output ceiling of a memory-mask endpoint. In
mask mode it is what `--context_limit`, output-space calculation and memory eviction
use; an endpoint with no separate value falls back to `context`. Masking never changes
the full-tape ceiling or token positions.

## Model::endpoints

Paths this model is known to accept. Empty means "not stated", which is treated
as "assume the provider's OpenAI endpoint works" -- the roster predates this
server and most entries never filled the field in.

## Model::reasoning_levels

Reasoning levels this model accepts, as the roster spells them (`low`, `xhigh`,
`on`/`off`, ...). Empty means "not stated", and a level is then passed through
untranslated: letting the provider answer for itself is better than this server
inventing a mapping.

## Entry

One model as a caller picks it: which provider serves it, what name the API is asked
for, and where to ask. Nothing about whose key pays for it.

`model` is the pair and `model_name` is the half the API takes: the first is what a
session records and what a title shows, the second is what goes into a request's
`model` field. Two fields rather than one string split at the first slash on every
use, because the split has exactly one right answer and it belongs where the roster
is read. `model_title` is the roster's human name for it.

Kept separate from `Choice` because the two callers need different things.
`--model` must be able to say "this is wrong" at the moment it is typed, so it
wants a key. Startup must not: the server's own key comes from a longer chain
(an exported `GONGGA_API_KEY`, its `key_env` variable, or `keys.toml`), and
refusing to boot because `providers.toml` did not hold one would be a step
backwards.

## Model::modalities

Text is the baseline for every chat model and is not repeated in the roster.
The field lists non-text modalities: `["image"]`, `["image", "video"]`, or
`["image", "video", "audio"]`. A text-only model states an explicit empty list,
`modalities = []`; an omitted field remains unstated.

Treated as the whole of the attachment-capability question. A model whose explicit
list lacks the detected `image`, `video` or `audio` modality is refused that
attachment **by us**, naming the roster entry -- the alternative is sending it and
getting an opaque 400 from a provider that never says which field it disliked.

An omitted field is not an explicit empty list: unstated means the roster has no
opinion, and no opinion must not become a refusal. Roster files in the wild
often omit the field. The server therefore parses this field as
`Option<Vec<String>>`: `None` admits attachments, while `Some([])` is text-only
and refuses them.
## Model::builtin_tools

Tools the provider runs on its own side, in **the provider's own spelling**:
`web_search`, `web_search_preview`, a provider's own `web_fetch`, and so on.

Sent verbatim, with no mapping table. The names differ per provider because what
providers offer genuinely differs, and a table here would encode a vocabulary
this server cannot keep current. The roster is the right place because it is
edited by whoever knows the provider.

Absent means none are offered, and that default is load-bearing -- but not for
the reason first written here. A provider that does not recognise a tool may
fail every request, and may equally **silently ignore it**:

| Declared | Provider | What happens |
|---|---|---|
| `web_search` | `deepseek-v4-pro` | real searches; answers with `web_search_call` items |
| `web_search` | `deepseek-flash` | ignored, HTTP 200, no `*_call` item, model says it has no web access |
| `deepseek_web_search`, `deepseek_read_url` | `deepseek-flash` | real searches since 2026-11-13; `web_search_call` items with `kind=deep_search`, `action.sources` and `page` |

The second row is the dangerous one: nothing errors, the transcript looks
healthy, and the model simply answers from memory. So declaring a capability is
a claim that must be verified against the model **and the tool name** it is
declared for, not against the provider or an older note about it. A roster entry
asserting what a model cannot do is worse than an absent entry, because it
produces confidence instead of an error.

DeepSeek's own Responses guide states the general rule: unsupported parameters
are silently ignored so that existing clients can connect unmodified. That is a
compatibility feature for them and a trap for a roster.

## A tool name is a capability, not a provider fact

DeepSeek's 2026-11-13 release put the App's server-side tools on `deepseek-flash`
across Messages, Responses and Chat Completions, under names of their own:
`deepseek_web_search` (search, with citations; deep thinking search when
reasoning is on) and `deepseek_read_url` (fetch a URL in the last user message).
The older Responses `web_search` remains flash-ignored and Pro-only. Verified
2026-11-20 against `/v1/responses` with `store: false`: HTTP 200, `web_search_call`
items carrying `kind`, `action.type`, `action.sources`, `page` and `signature`,
plus `response.web_search_call.*` beats and `output_text.annotation.added` source
annotations. Feeding those items back verbatim in `input[]` was accepted, so the
replay risk recorded in `docs/notes/server-llm.md` does not bite this provider.

Why the note was stale: a capability once measured absent on a model can appear
later under a different name. The fix is not to trust the old measurement but to
check the tool name against the provider's current spelling, exactly as the
verbatim-no-mapping-table rule above already implies.

## A function tool in the same request loses the server tools

Measured 2026-11-23 against `/v1/responses` (`deepseek-flash`, `store: false`,
`max_output_tokens` 300-900), one question every time -- "必须先用 deepseek_web_search
搜索 …，再据结果回答" -- and only `tools` changed:

| tools | searches over three runs |
|---|---|
| `[read, deepseek_web_search, deepseek_read_url]` | 0, 1, 0 |
| `[deepseek_web_search, deepseek_read_url]` | 3, 3, 1 |

With a function tool alongside them the model does not merely decline to search:
it says its tools are `del_channel, edit, exec, …` and never sees the server tools,
no `web_search_call` item is produced, and nothing errors. The `tools` array is
byte-identical between a session stamped on this model and one switched to it from
another provider (measured through a recording proxy), so a model change is not the
cause -- the mix is. The request is probabilistic, not constant: single runs with a
function tool did search, which is why this reads as "it sometimes works".

The Anthropic face does not have the problem: `web_search_20250305` beside two
function tools on `/anthropic/v1/messages` answered with `web_search_tool_result` in
2 of 2 runs, and that is the face Claude Code uses. Server-side search is also free
since 2026-11-18 (token-billed only), while the standalone `/v1/tools/search` the
`web-search` skill uses is billed per successful request -- so the face decides
whether this capability costs anything.

For this server, which always declares its own function tools, a `builtin_tools`
entry on this provider is a capability the model mostly cannot use when the
provider-native type is sent beside function tools. The harness now projects each
builtin into an ordinary function schema for the main agent and executes it in an
isolated builtin-only request, so the broken mixed array is never sent. The other
ways out remain the face (Anthropic, where the mix is stable), the billed
`web-search` skill, or the provider's own fix. The original provider-bug
measurements remain at `.dev/verify/17999b54-deepseek-server-tools.json`.

## Entry::key

The key as written in the file, when it was written there. `None` is normal: a
roster that names a variable does not have to carry a secret.

## Entry::reasoning_levels

What the roster says the model's reasoning levels are, in the roster's own
spelling. Copied onto the entry so a command can validate a level without going
back to the model list.

## Entry::level_in_force

The level a session runs at when the command naming it does not say: SPEC's
`--thinking <thinking>(initial: default)`, where the initial is this model's own.

1. the level the session already had, when this model still publishes it;
2. this model's `reasoning_default` -- the provider's own default, mapped through
   `reasoning_mapping` like any other level, so a roster that states it in a caller's
   spelling still answers with one the request can carry;
3. the highest level this model publishes, ranked by [`LEVELS`].

Every answer is filtered through `reasoning_levels`, so it is only ever a level a
request can carry. A model that publishes no level answers `None` even when it states
a default, because `reasoning_default = "off"` (as MiniMax-M3 does) is a mode rather
than a level.

Step 2 is why `--thinking default` is a word worth offering: it says "whatever the
vendor defaults to", which is not the same as the hardest rung -- DeepSeek publishes
`none/low/high/max` and defaults to `high`, so answering `max` there would be the
harness's opinion rather than the provider's.

Step 3 needs an order, and a roster entry need not have one: `["on", "off"]` describes
a switch, not a scale. `rank` answers `None` for a spelling that is not a rung, so a
model that states no default and ranks none of its own payloads answers `None`. This
is why the order lives in one `LEVELS` table rather than in each caller's guess. The completion does not offer this
table: `--thinking` completes the levels the model itself publishes, which is what
`set_session` will check the value against.

Called from `set_session`, which is what makes the stored level and the displayed one
the same value. See `docs/notes/server-commands.md`.

## Entry::reasoning_effort

Resolved at `set_session` time rather than per request: a level the model does
not take is a typo in the command that made it, and the roster can say what it
does take while the caller is still looking at what they typed.

## Catalog::problem

Why a layer could not be read, when one could not be. Kept rather than returned
so startup can proceed and still report it once, and kept as the *first*
complaint: with two layers, the one that failed parsing is the one worth naming,
and a list of three errors on one line reads as a broken roster rather than a
broken file.

## model_table

[`Catalog::models`] with what each model publishes, as the wire spells it: the greeting
carries it and [`Event::Models`] republishes it, and both read this one function so a
client cannot be greeted with one table and refreshed with another.

Levels travel with the model rather than as a table of their own because they are the
same fact asked twice: `--model` completes the names, `--thinking` completes what the
model named there takes, and a roster edit changes both at once.

## Catalog::models

Every model a request could actually be sent on here, spelled `provider/model_name`
in file order. This is the completion list for `--model`, so it promises only what
will run: a provider whose credential resolves takes part, and one that names a key
this machine does not have is left out.

The opposite choice -- offering the model and reporting the missing variable when it
is picked -- was tried and rejected: it makes Tab a list of what the roster knows
rather than a list of what this machine can do, and the failure it produces is one a
draw across providers cannot see coming. [[Catalog::resolve]] stays the authority on
whether a named model can run; `models` is only its answer, published early.

## Catalog::resolve

Resolves a model into a destination plus the key to use for it. This is what
`--model` is checked against: if it resolves, the next turn has somewhere to go and
something to authenticate with.

## Catalog::entry_by_name

A bare model name, searched in every provider in file order. It is what makes
`--model deepseek-flash` work when only one provider carries that name, and what
startup uses to turn `model_name = "deepseek-flash"` into a provider.
`resolve_by_name` is the same search for a caller that wants the key too.

## Catalog::first_entry_of

The first model of a provider, for `provider` configured without a model: naming
only the company still has to pick something.

## Catalog::default_entry

The entry a server with nothing configured should use: the first one that has an
OpenAI-compatible endpoint and can speak Responses.

File order is the preference order -- whoever keeps this roster puts the
provider they would reach for first at the top -- so this only skips what cannot
work rather than re-ranking what is left.

## openai_endpoint

`openai-responses` is preferred when a provider lists both flavours, because it
is the one this server actually speaks.

## credential

The keystore wins over the environment variable. A variable is copied into a
process once, at creation, so a stale one would shadow every edit to the file
and make a rotation need a restart; the keystore is re-read by `update_providers`,
so a rotation takes effect on the next request after that explicit refresh.

The environment is the second source: for a one-off (`FOO_KEY=... cmd`) or a
machine that has not written a keystore.

## tokens_for_percent

This is exact arithmetic on a number the roster states: no character-to-token
guesswork belongs here. Converting the transcript into tokens is the agent's
job, and it does that by measurement rather than by a constant (see `Meter`).

## FileModel::reasoning_levels

Levels this model accepts, as the roster spells them. Empty means the roster
does not say, which is the common case for anything older than the field.

## parse_value

Takes the merged tree rather than text, because merging happens on TOML values:
a layer can only override a field it can see, and the parse is what assigns the
merged result its meaning. Duplicate ids would make `--model` ambiguous, and the
resolution above silently takes the first. Keep the first and drop the rest
rather than pretend both exist.

## roster, Live, read_fresh

Read once per file, not once per process: an edit to either `providers.toml` reaches
the next `set_session --model` and the next `get_trajectory` completion list without a
restart, which is the whole reason a roster is a file rather than a build-time
table. The stamp is taken per file, because the files change for different
reasons: the community one when the clone is refreshed, the private one when a
reader edits it, and a server must not re-read 65KB for either.

That per-file question is also what lets the community layer arrive late. A
clone that lands 30 seconds after startup is not a restart: the next read sees a
file where there was none and merges it in.

The handle is an `Arc`, never a `&'static`. A `&'static` was honest while the file
was read once; keeping it through a reload would mean the retired list stays
alive in whatever holds it, which is worse than a copy: the server would resolve
against a provider the user has already deleted.

Each read is numbered, and `Agent::client_for` keys its cached clients by that
number too. A cached client is the one thing a reload must invalidate, because it
carries the base URL, the key and the model of the entry it was built from: reuse
one after the roster moved and the request goes to the old endpoint with the new
model name, which fails in a way no log line near the turn explains.

A turn still finishes on the client it started with. That is not the reload
failing; it is the same rule the timeouts follow, and the reason a long answer
does not change providers mid-sentence.

## roster

One file, one read: the command catalog asks for it to build completions on
every connect, and the agent asks for it on every turn that names a provider.

## tier

`tier` is carried as written -- `flash`, `pro`, `sota`, `test`, whatever a roster
author typed -- and never mapped onto a ranking of the server's. It is a judgement
about where a model belongs, so a server that re-derived it would disagree with the
file it just read. Nothing but SPEC's monitor reads it today (see
`server-monitor.md`); the rest of the roster still ignores it.

`Catalog::speaks_responses` is the same test `default_entry` applies, asked about
one named model. A caller choosing between models needs it: the roster knowing a
model is not the same as this server being able to drive it.

## cache_ttl_tiers

`[[provider]] cache_ttl_tiers` is the roster's statement of which cache tiers a
request can actually ask for, by the endpoint's own spelling. It used to be a
field nobody read; `FileProvider` -> `Provider` -> `Entry` now carries it, and
`ModelConfig::for_entry` hands it to the client so a configured tier is checked
before it is sent, and `tier_accepts` publishes the same table to every front-end as
`ArgSpec.accepts` -- one list, so a completion and a refusal cannot disagree. A provider that states none gets no cache directive, which is
the default tier. The lifetime of that default is still `cache_ttl_secs`: one
names which tiers exist, the other how long the one in force lives, and the two
are not merged.
