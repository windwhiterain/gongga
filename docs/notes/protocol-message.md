# protocol/message.rs

## message

Everything on the wire is JSON inside the reliable channel's message frames. JSON
is not the smallest encoding available, but this protocol carries human-scale
events at human speed, and being able to read a datagram in a packet dump is
worth more than the bytes.

## Exact protocol

The protocol is lockstep. `decode_server` decodes the exact `ServerMessage` shape; an
unknown tag, missing field, or unreadable event is an error. There is no unknown-event
fallback and no serde defaults. A client and server pair only when their wire protocol
numbers match, so a new event or field ships with the protocol bump that declares it.

## No build field (protocol 10)

`ClientInfo` and `ServerInfo` no longer carry `build`. Protocol 10 removes the field:
an older peer cannot decode a message without it, so the shape change moves the
protocol number. `version` stays the package version.

## History outline (protocol 11)

Protocol 11 declares the history outline: a `turn_end` record states its turn and the
transcript row of its final answer (`turn`, `answer_index`), the native command
`ls_outline` reads a session's nodes from those records, and the window gestures
`Operation::JumpToNode`, `Operation::MarkNode` and `Operation::ToggleOutline` exist.
The gestures are the client's own (`as_command` answers `None`); the server never sees
them. A protocol-10 pair has none of these, so the number moves with them. The record
payload is free-form data -- the new keys are a contract the bump declares, not a new
`Event` variant. See `docs/notes/history-outline.md`.

## A status that continues (protocol 12)

Protocol 12 adds `continues` to `Event::Status`: the server starts another turn at
once, so the stop this status announces is a round of a run and not a session that
finished. Two things set it -- a running goal's next round, and a message that
arrived as the turn finished and now takes the next turn (`inbox_after_turn` in
`docs/notes/server-commands.md`). The turn's `turn_end` record, its outline node and
its `ended_at` are still written: what continues is the session, not the record.

A client gates its turn-end notice on this field alone
(`docs/notes/client-notice.md`). The field is required and is `false` on a
nonterminal status, and the number moves with the shape like every other one.

## Marks and the pin (protocol 14)

Protocol 14 moves the outline's key marks to the server and adds the session pin:
`SessionInfo.marked` (required, like every field on `SessionInfo`),
`Event::OutlineMark { session, index, marked }` (state, not body: it reaches every
connection and a client without such a window ignores it), `Operation::MarkSession`
and `Operation::MarkNode` now name server commands (`mark_session`,
`set_outline_mark`) through `as_command`. `ls_outline` answers each node's `marked`.
`set_outline_mark` is no longer a client command, and `OutlineNode.marked` is what the
server stated instead of what the client merged. See `docs/notes/history-outline.md`
and `docs/notes/server-archive.md`.

## Path marks (protocol 15)

Protocol 15 moves the pin from a session to a path: `ServerMessage::Hello` carries
`marks` (the whole marked path set, the way it carries the whole session list),
`Event::MarkPath { path, marked }` is one change (state, not body: it reaches every
connection), and `Operation::MarkPath` names the server command `mark_path` through
`as_command`. `SessionInfo.marked` is gone: every pin a client draws is derived from
the set it holds (`protocol::marked_by`), so marking one path pins everything under
it with one answer. `ls_session` still answers a derived `marked` per row.
See `docs/notes/server-archive.md` and `docs/notes/client-tree.md`.

## ClientMessage::Watch

`Watch { sessions }` states the whole set of sessions whose conversation this
connection renders. The server keeps the last set stated and forwards body events
(`Event::is_body`: response parts, calls and their output, log and record rows) only
for those sessions; state events (roster, watermarks, catalog, usage, quota) and
session-less control rows reach every connection. A connection that never states a
watch renders nothing and receives no bodies. The set belongs to the connection, so
it is stated again after every greeting; the client daemon re-states it whenever its
shown set changes, and the one-shot CLI states the session it reads (or every listed
session when it named none) before its command. Protocol 8 added this message and
made the stream counter per-connection (see `docs/notes/server-net.md`).

## ClientMessage::Hello

The server answers with `ServerMessage::Hello`, or `ServerMessage::Denied` when
`key` does not match the one the server was started with.

## ServerMessage::Hello — the ship protocol

`ship` is the content protocol this build reads (`crates/server/ship.toml`), stated by
the server so a client can tell whether the shape of the copy it keeps is the shape
this server stores. It is not the wire's `protocol`: one says whether these two
programs can read each other, the other says what is written down between them.

The field is required. A greeting without it is not a protocol-7 greeting. See
`docs/notes/client-store.md`.

## ServerMessage::Hello — models

The greeting carries the models a request could run on here: names, and nothing else.
What a model *takes* travels on the argument that takes it (`ArgSpec.accepts`), because
that is the set the command will not refuse -- the roster is only how the server works
it out. An entry with no levels in it is not a hole in the roster: such a model takes
whatever it is sent, which is what an absent `PerModel` key says.

The table is required; a greeting without it is not a protocol-7 greeting.

## ServerMessage::Event — the stream's cursor

Every event the bus publishes is numbered: one counter for the whole server, one
step per event, handed out where it is published and never changed. `index` is that
number, and it is the answer to "which of these did a client miss" without anybody
having to guess — an event numbered above the one after the last it applied is a
hole, and nothing in this build invents the events inside it.

`None` is a connection-local command echo or `cmd_result`, not a published event:
both belong to the connection that sent the command, and neither advances the
stream cursor.

A command's answer is one `cmd_result { id, ok, result }` and nothing else: `ok` is
the verdict and `result` is the command's own return value. A transcript read answers
with its rows -- `[{index, event}, …]`, oldest first -- where `index` is the stored row
number and `None` is a part the stream is still writing. There is no separate row
message and no range bookkeeping in the answer: the requested range is the requester's,
and where a transcript ends is the session's `Transcript` watermark, which the client
keeps beside its own cursor.

The number restarts with the process, so it is only comparable with events from the
same `ServerInfo::pid` — which is why a greeting states the position its stream
starts from (`Hello::cursor`) rather than leaving it to be inferred.

## Event::Session, Event::SessionGone, Event::Transcript

A session changes as one row, and a deletion as one name. The whole table is sent
once, by the greeting, because that is the one moment a client has none; after that
it applies these two.

`Event::Transcript` is the other half of the same idea: every stored row is followed
by where the transcript now ends, so a client's own record of what it drew can be
compared with the server's without either side shipping the transcript. It is a
number about a *session*, never a line of one: no window draws it.

`index` can go backwards. A failed step's rows are truncated, and the watermark says
so; a window that drew them is then stale in the other direction, which is why the
comparison is "different", not "behind".

## SessionInfo — worktree

`worktree` is the branch a session was born in and the two facts a card draws about it:
`merged`, whether its commits are all reachable from the main line, and `changed`,
whether it holds anything that line does not. Both are the server's reading, not the
client's arithmetic -- a client has no filesystem on that machine, and a peer's is not
its own. Absent means no worktree, or one nothing has read yet. The spelling of the
three states is `client-lib.md`'s.

## SessionInfo — transcript

`transcript` is the index of the session's last stored row, read from the transcript
rather than counted, and it is what a greeting's session list is *for*: a client
compares it with its own journal's stamp. Equal is in sync; behind is a gap that
will be fetched when that window is next drawn.

`created_at` sits beside it because a name the server hands out again is a different
session whose rows start over: `index` alone compares two unrelated transcripts
happily, and `(created_at, index)` does not.

## SessionInfo — ended_at

`ended_at` is when the session's last turn ended, and it is the key the session list
is ordered by: the store lists the turn that ended last first, and a client puts a
delta row back in that order from the same number. `None` is a session that has not
finished a turn yet, which stands at its `created_at` -- a number every client
already has, so "newest first" needs no second field.

It is not `updated_at`, which is on the wire as well: a tuning change rewrites that
one, and a list ordered by it would move a session because its model was chosen.

## ResponsePart

The SPEC models a response as `{session, reasoning, toolcall, output}`; the
session name identifies the turn and the other three are interleaved deltas.

`Input` is the operator's own words: published when the row is written, and replayed
by a transcript read in exactly that shape. There is no local echo to lean on —
the window that sent nothing, a second window, and a session `send_message` reached
from a shell all draw the line from this event — so a row published after its own
`Event::Transcript` is a row nobody draws. See `docs/notes/server-agent.md`.

`Activity` is a fourth: a tool the *provider* ran on its own side -- a web
search, a web fetch, an image generation -- plus the sources it cited. It is not
`ToolCall`, because `ToolCall` means this harness called a tool and owes the
model an output; an activity has already been executed where it happened, and
nothing is owed. A front-end that ignored it would leave the operator unable to
see that the model went to the network at all.

## CmdArg

Sticky arguments are a client-side concern -- the window keeps them, fills them into
commands before sending, and never tells the server about them. The type lives here
only so the window's in-memory map and its on-disk state file agree on one shape.

## CompletionSource::Arguments

This is what a command takes when its value *is* an argument type, such as
`set_sticky <type>`: the kinds the published catalog declares are the only
sticky entries there are, so completing them is completing the settable ones.

## CompletionSource::Paths

For arguments that take a path rather than a word. The directory is the addressed
session's, not the client's: the server resolves the value in that session, and the
client is one process that may be standing anywhere.

## CompletionSource::OfNamedArgument

Complete this value the way arguments of the type the line names would be
completed: `set_sticky session <TAB>` offers sessions. The client needs this
because the shape of the value depends on which type it is going to fill.

## CompletionSource::Models

`Models` completes `provider/model_name` from the greeting's table. What each model
*takes* is not a source at all: it is `ArgSpec.accepts`, because that is what the
server's validation will accept, and a client that derived it from the roster
disagreed -- a level the roster maps (`medium` -> `high`) was offered by nobody and
dropped as one the model refuses.

## ArgSpec::accepts, ArgSpec::sticky_to

`accepts` is the closed set of values the argument takes, or `None` when it takes any.
It is published, not derived: the server's own validation is where the values come
from, so a front-end can answer "is this value accepted?" from the catalog alone. Two
shapes, because the roster is per model: `Same(values)`, and `PerModel` keyed by
`provider/model_name`, where an absent model accepts anything (the roster has no
opinion) and an empty list takes none (which is an answer too). `--cache_tier` carries
both facts: every model lists its declared tiers plus `NONE_VALUE`, and a model that
declares none therefore lists exactly `none`.

An argument with `accepts` publishes `CompletionSource::None`: one list per argument,
so a suggestion can never be read as a requirement. `--ctx_limit` keeps its ten
percentages as an offer while accepting any of a hundred.

`sticky_to` is SPEC's `(sticky to <kind>)` as data: `--thinking` and `--ctx_limit`
follow `model`, `--cwd` follows `remote`. The reader that keeps the entries applies
the rule without knowing a name.

## Event::Commands

A catalog is a snapshot of the roster, because an argument publishes the values the
roster lets through. Editing `providers.toml` therefore makes the greeting's catalog
stale, and the server republishes the whole of it beside `Event::Models` -- never a
delta, for the same reason the table is whole.

## Event::Remotes

`update_remotes` changes the machine names a `remote://` path may use. The greeting
carries that set in `ServerInfo.remotes`; this event carries the whole replacement set
when an explicit refresh changes it. It exists because the command catalog publishes no
remote names, so republishing `Event::Commands` cannot update path completion.

The Rust client applies it with `Catalog::set_remotes`, replacing the names used by
`CompletionSource::Remotes`. The event contains names only: hosts, identity paths and
runner programs stay on the server. Protocol 6 adds this event shape.

## Operation

The gestures a window offers, as API rather than as commands. `sticky_session`,
`render_session`, `select_session` and `delete_session` are what a click means; a
window asks for one of them and answers the three that are its own state itself,
while the server answers the one that is not -- and it answers it where it answers
`del_session`, so one deletion has one behavior however it was asked for.

`select_session` is the session-list click both front-ends spell the same way: it
carries a `plain`, `toggle` or `range` gesture and the session rows the list draws
at click time, and the client's `window_select` keeps the anchor a range spans
from. `render_session` stays the vocabulary of a typed `set_render_session`, with
`solo` the one part a typed line cannot ask for.

The reason it is not a command line: the window would carry the command syntax,
and every change of that syntax would break the window. The reason it is not a
second way to say the same thing: `Operation::as_command` is where the two meet,
and the client-side operations never reach the server at all.

## ClientMessage::Operation

Beside `Command`, on the same wire: the message kind a window's gesture is
carried in. It carries an id like a command, so the answer is addressed the
same way, and the server answers it with a `CmdResult` -- the same answer, from
the same handler.

## ClientMessage::Command - the arguments are JSON values

SPEC's `Cmd.args` is `dict[str, any]`, so `Args` is a JSON object and not a map of text:
a stated `null` stays `null`. `Given` is the one reading of one argument -- `Nothing`
(the argument's default applies), `Null` (the type's empty value: no remote, no
directory, no count) and `Value` -- so "said nothing" and "said null" are two
instructions no reader conflates. `PROTOCOL_VERSION` 4 is that change: a 3 client sent
every value as JSON text, and the four letters `null` are not the value.

An argument's type is SPEC's own spelling, published per argument as `ArgSpec.type_of`
(`optional[path]`, `list[str]`, `time`). `protocol::argtype` is the one table
mapping it to the JSON Schema type, to the value a typed line becomes, and to the kind a
call is held to -- so a schema, a line and a refusal cannot disagree about a type.

A literal union is a type too: SPEC writes `mode: "cut" | "mask"`, so `type_of` spells
`"cut" | "mask"`, `schema_types` reads it as a string like any other, and
`argtype::literal_values` states the set. The closed set travels as `ArgSpec.accepts`
(`Accepts::Same`), which is what both the refusal and the static candidates read; there
is no second list, and `CompletionSource::Static` stays for a type that names none.
`protocol::argtype::completed` and `sticky` are the same one table: a value's completion
source and hint, and the sticky entry its type fills, both follow from the type and never
from the argument's name.

The server accepts a coercible superset of that canonical type: before validation or a
handler runs, every value whose schema requires only a string is converted to one string.
An existing string stays verbatim; a number, boolean, object, array or non-admitted `null`
becomes its compact JSON text. The same walk converts string items in `list[str]` and
string leaves inside structured arguments, including local `$ref` shapes. An optional
string keeps an admitted `null`, and a union that also accepts a non-null non-string kind
keeps that kind. Tools, native commands, scripts and skill functions share this rule.
The published type says so: a string-only parameter is `any`, and `list[str]` is published
as `list[any]`; the canonical type stays inside the server for coercion and validation.

## ArgSpec::kind

A sticky entry keys on the argument's *type*, never its name: SPEC's `<session>`
is the kind `session` whether the flag spells `--name` (set_session,
send_message) or `--session` (get_trajectory, set_render_session). `argtype::sticky`
is the one table, and names the entry in lower snake case after the type: `Session` →
`session`, `SessionPath` → `session_path`, `Channel` → `channel`, `Skill` → `skill`,
`Subscription` → `subscription`, `Schedule` → `schedule`, `path` → `path`, `bool` → `bool`,
`int` → `int`; `SessionConfig` → `config`, `Model` → `model`, `ModelConfig` →
`model_config` and `Workspace` → `workspace` keep the entries they always had. One type,
one entry: two kinds never collide in one command. The kinds the
published catalog declares are the only entries there are -- the cmd surface decides the
sticky vocabulary, and a value lands only where a kind names it. A fill reaches any omitted
argument or structured field whose `kind` names an entry; a sticky value precedes the
slot's default. A structured argument says which of the two it is through
`ArgSpec::update`, and a field publishes its default through the schema -- both below.

## No positional flag (protocol 9)

Every argument on the wire is named: `ArgSpec` carries no `positional`, and a client
sends `Cmd.args` by argument name. A bare word is the operator's command-line sugar,
and the rule for where it lands belongs to the client and the catalog's order:
**a bare word binds the first unfilled argument in declaration order**. So a front-end
parses and completes every server command from the catalog alone; it keeps no list of
its own, which is the "transparent wrapper, does not know server cmd" half of the crate's
contract. The client's own commands are the one list it does carry (the published
`client_commands`), because they have to work before a server exists.
See `docs/notes/server-commands.md` and `docs/notes/client-commands.md`.

## CommandSpec::target

Who runs a command, published rather than assumed. `server` means the server
runs it in-process; `server_script` means a script registered with the server
runs it on its behalf; `client` means the caller runs it against its own state
and the server never sees it.

Before this field existed, each front-end kept its own list of "the commands I
handle": the CLI had five client commands baked in, and anything else was
"unknown". Two lists meant two answers to "does this command exist", and the
client's list could not gain a command without a client rebuild. Now there is
one catalog, sent in the greeting, and a front-end dispatches on `target` -- so
a command registered by a script at runtime is complete, documented and
runnable with no client change at all.

An entry that omits the field reads as `server`: that is what every entry meant
before it existed, so an older catalog decodes with its meaning intact.

## connect_server, serve

The two client commands that name a process rather than the client's own state.
`connect_server` takes `--ip`/`--port`; `serve` takes a required `<port>`, with
an optional `--home` -- a port is what the command is *about*, so it reads as
the sentence's object.

`serve` is the one command a front-end cannot run *for* you -- it takes the whole
process -- so the window answers it with where to type it, and the command line
runs it before any runtime exists (`cli::main`). Publishing it here anyway keeps
one catalog: what a client can run is what the greeting says, and a client
command that only one front-end can honour still belongs to the list.

## CompletionSource::StickyArguments and ::EventFilters

The server publishes the client's own commands, but the candidate values are the
client's state: which sticky arguments exist, which event filters exist. These
two sources say "complete against that list" without shipping the list, which is
the same arrangement as `Sessions` -- the server names where a value comes from,
and the side that owns it fills it in.

`set_render_session <session> <show>` completes the show word through a static
list, because `true` and `false` are the protocol's own words (`SHOW_VALUES`), not
the client's state. Its session completes through `Sessions` like every other
session argument.

## UsageEvent, Usage

SPEC's `context`, `cached`, `tps` and `ttft`, on the wire twice and for two
different readers: `SessionInfo::usage` is the last measurement, so a window that
dials now can draw a title before any turn happens, and `Event::Usage` is the same
numbers announced when a request completes.

`Usage` carries `cached_tokens`, not the percentage SPEC's title shows: the tokens
are what the provider reported, and a percent is a division the reader's side can
decide to spell. `context_tokens` is visible input, while `tape_tokens` includes masked
spans as well; cache percentages divide by `tape_tokens`, falling back to visible input
for ordinary providers.

`Usage` is split out of `UsageEvent` so the numbers can be carried without a
session name in the one place that does not need it -- the session is the field
next to it -- and `#[serde(flatten)]` keeps the wire shape flat. Sent per step,
not per turn, because the title says "latest": a step is a request, and a turn
that calls three tools made three of them.

Every field on `SessionInfo` is required in protocol 7. A greeting missing one is a
protocol error, not a partial title.

## ClientInfo — no owner

`label` says who is talking, for a log line. Nothing else here is acted on: a hello
is a client saying it is reading, and a server's lifetime is decided by whoever
started it. There used to be an `owner` field -- the pid a window claimed an
unowned server with, so that server stopped when that window closed -- and it made
every server somebody started by hand die with the first window that connected.
`ServerInfo::owner` remains: it is the server *telling* a reader whose lifetime it
shares (`--parent`), which is a fact, not a claim.

## ClientInfo — session

`session` is the session this process was started from, read off `$GONGGA_SESSION` by
the client. It is required and may be `null`. Only the process knows it: a command's
`session` argument names who it *acts on*, and `subscribe` is the one command where the
two questions are different -- a pattern names what to watch, the caller is who hears
about it.

## Event::Log

A log line may name a session, and `index` optionally names the transcript row it
is. Without an index it is status news and never enters the model's context. With
one it is the stored row itself: the client draws it in that session's window and
joins it to the window interval before the following transcript stamp. The field is
required and may be `null`.

## Event::name

The name a `subscribe <name> <pattern>` pattern is matched against: a log row's own `kind`, and
every other event's variant (`status`, `usage`, `sessions`, `log`, `cmd`, ...). Not a
second dispatch table -- a new row kind needs no entry, which is the same reason
`Record` carries its kind as data -- and the reason a pattern can spell a kind the
server has never heard of.

## Event::Status — `detail` and `outcome`

`detail` is the sentence a person reads beside the status word (`idle (cancelled)`),
and it is not a fact a program may parse: `"see log"` is a nudge, not a reason.
`outcome` is the machine's half, present exactly on the status that ends a turn, and
it is `TurnOutcome` -- `done`, `cancelled`, `failed`. `wait` is nonterminal: the turn
is waiting for a tool call and will return to `running` or finish with one of those
outcomes. A client announces a turn end only for `idle` or `error`, never for an
intermediate status, and never when `continues` (protocol 12) says the server starts
the next turn at once.

`PROTOCOL_VERSION` 5 adds `SessionStatus::Wait`: a 4 client cannot decode the new
status variant, so the handshake refuses the older pair rather than dropping the
event.

The distinction exists so `cli::Client` can ask the one question it has to answer
without reading prose: was this turn stopped by somebody? `Sink::stopped` is told
about a turn that ended, and a cancelled turn was ended by an operator asking for it,
so it is not announced on the desktop and its session is not marked as having
finished out of sight. The field is required and may be `null`; a status without it
is not protocol 7.

## SessionInfo — model, thinking_effort, context_limit

SPEC's `full` pane title lists them beside the measurements, so they travel with the
session rather than with a turn. They are what the session would send *now*: the model
and the notice share are resolved on the server, because only the server holds the
roster, while `thinking_effort` is the level the session was given -- the server stores
a model's default as a level rather than adding one to the title, so the title never
claims a level the request does not carry. All three are required in protocol 7.

`model` carries the whole model, `provider/model_name`, and not the provider alone: a
provider is only half of what a turn spends, and a title that named it without the
model would say whose account a step draws on but not what answered. `Quota` is where
the provider stands alone, because an allowance belongs to the account, not to the
model.

`cwd` was already here; it is part of the same title. It is where the session's own
shell says it is, not where the session was placed, because a tool reads that
directory and a front-end completing a value has to read the same one.

## SessionInfo — config

`config` is SPEC's `SessionConfig`, resolved by the server from the same live tuning
and stored row as the flattened model fields. It exists so a client selecting a
session can copy the whole configuration into its sticky entries without guessing
which title field belongs to `model_config` or `workspace`. The server states the
workspace's recorded `cwd`, prefixed with `remote://` when the session is on a peer;
the separate `cwd` field remains the shell's current directory, because that is
where a tool reads. `config` is required in protocol 7.

## Event::Models

The roster a client completes from, republished when the file changes. The whole table
travels, never a difference, and that is now the exception rather than the rule: a
*conversation* has a stamp and a store to fetch the rest from, while this roster is one
file a person edits, with neither -- so a reader applying differences would have to know
what it missed while it was away, and nothing on the wire says. It changes by hand,
rarely, and a greeting carries it anyway.

It is sent after the greeting, which already carries the same list, for the window that
stays connected while the file is edited. Nothing else in the client changes: the
`--model` and `--thinking` completions read the table, so the next completion offers what
the file says now.

## Quota

SPEC's `active_quota` rows on the wire: the provider, the three window shares, a
credit, a balance, and the currency the balance is in -- one `Quota` per provider,
because the block shows several of them side by side.

Every figure is `Option`, and absent means "this provider did not report it" --
a month's share and a wallet balance are different facts, and a `0.0` default
would claim an allowance was spent. `note` is the provider's own words when it
flagged something (a spent window, an unavailable account) or the reason no
reading could be made at all, which is why the row can say why it is empty
instead of vanishing.

`request` is the ordinal of the last request this server sent to that provider,
from one count shared by every provider. It is what says which rows are the recent
ones, and it is *not* the event's position: an answer can arrive long after the
request that earned it, and a slow reader must not make its provider look like the
one that was asked last.

`Event::Quota` is a delta published at a step's end rather than a field of
`SessionInfo`: a row is about the *provider*, not a session, and a step that names a
provider is what makes it one of the recent ones. A window that attaches between two
steps is told every row once, in the greeting's own replay: `Event::Quota` carries no
position, so there is no gap for one to fall into.

## Head, Field and HeadKind

A block's introduction: what kind of thing it is, and the arguments it was given,
each with a label and a `summary` flag.

The split is one the protocol can make and the server must not. **The schema is
SPEC's**: `toolcall{tool_name·[*summary_args]·description}` says which arguments
summarise a call -- SPEC's `exec(bin, wait)` and the older `bash{name, background,
timeout}` set are the same kind of list -- so that list is the protocol's own
vocabulary, not a rendering choice. What the server adds is the *verdict per field* --
this call set `name`, and `command` is the detail's -- because only it knows what the
model actually passed.

`description` is the one argument that is not a `Field`: it is what the call is *for*,
in the model's own words, and it is read last -- `exec·bash·check the state` -- where
SPEC puts it. The rest of that row is the marked values, spelled bare and joined by the
same `·`: the name an argument is read under belongs to the open item, which has a row
for it. `Head::summary` spells the mark once, and `Head::title` spells the open item's
first row, so neither front-end joins anything itself. A front-end may wrap that row:
SPEC gives `toolcall` no `(line)`, so its summary is a block.

So the wire carries `Field { label, value, summary, marks }` and never a table of
names. A front-end composes two rows from one list: the folded `summary` is the values
marked `summary`, the open item is all of them, each under its label. Opening therefore
costs no message -- both rows were sent, once. For `gongga_cli`, `cmd.name` and
`cmd.skill` are summary fields and `cmd.args` is the detail, so the folded row names
the routed command and skill instead of only the `gongga_cli` door.

`marks` is `PathMark { start, end, path }`: the bytes of `value` that draw a file's
path, and that path in SPEC's spelling. The server marks the arguments whose declared
type is `path` (or `list[path]`, one token each) from the tool's own row, because only
that row knows an argument's type; `Channel` and `SessionPath` are a session's
namespace, not a file, so they carry no mark. A routed command's `args` field is marked from the
command's own published row: `commands::command_row` reads the generated package schema
synchronously, so the server marks it where the head is written. `path` is the decoded value
while the range covers the bytes drawn, because a JSON value prints `C:\\x` for `C:\x`.

A front-end never scans text for a path: a link is a mark, a span target, or nothing.
`docs/notes/tui-links.md` is the whole of the recognition.

What the server must *not* send is a style. `HeadKind` is a closed semantic set that a
front-end maps to its own glyph and palette; a `color: "green"` on the wire would be one
program with opinions about another's screen, and the day two front-ends disagree the
wire grows a negotiation.

`value` is spelled where the server owns the unit -- a duration, a token count --
because a number and its unit are one fact. It is never a whole row's prose:
assembling the row is the front-end's, from the fields.

## ToolCallEvent, and a call's stream

A call is published as structure when its item is done: `call_id`, and a `Head` whose
fields are the arguments the model passed.

It also **streams**, as it always did: `ResponsePart::ToolCall` carries `bash(` then
the argument deltas then `)`, and every one of those chunks carries `call_id` (new on
`ResponseEvent`), so a front-end draws one block for the call from its first delta to
its verdict. The structured event that follows *fills that block* --
`Sink::rewrite`, then `Sink::relabel` -- instead of opening a second one.

That id is the whole reason it is on the wire: a streamed part is keyed by turn and
part, and a call is keyed by the id its result will carry. Without it the two halves of
one call became two blocks, one of them a bare `bash(`.

## REPLAY_TURN

A transcript row read back is an event, not a field of a result, and it is one of the
events the row was published as while it arrived: `response` for the parts an answer
has, `tool_call` for a call the model asked for, `tool_answer` for a tool's output,
`log` for what the harness told the reader.
Two things follow, and both are the point: delivery is **addressed** -- the rows are
that call's own `cmd_result`, which is connection-local, so a read stays a read -- and
the shape is **ordinary**, so every front-end renders it through
the path it already has for a streamed block. A replay that arrived as a special
envelope would be a second way to show a line, and the second way is where the two drift.

What a live stream has and a stored row does not is a turn that is still being written.
Turns count from 1, so `REPLAY_TURN` -- `0` -- is the mark a re-sent row carries: it
opens its own block instead of appending to the answer a running turn is writing under
the same part. It is also the only sign a front-end has that this part answers its own
read rather than a turn still streaming.

The row's `index` is on the wire: each row is `{index, event}`, and the reader advances
by the session's `Transcript` watermark rather than by anything the answer states.

## BLOCK_SIZES

`--block_size` is a count of lines: any number is a valid answer, so the list here
is what is worth offering at a Tab, not the set that is allowed. The server's
`--context_limit` does the same thing with percentages, and for the same reason
-- a completion popup that offers nothing for a free-form number teaches the operator
nothing about what the number is for.

`0` is in the list first because it is the only word for "no cap". There is no mode
name to remember: the setting that replaced this one (`set_event_detail --mode`) had
to name a behaviour, and its two names differed only by whether a block folded.

## BOX_EDGES

`--box_edge` is a width in columns, so this list is what a Tab offers and not what is
allowed -- the same reasoning as `BLOCK_SIZES`. The starting value comes first, which is
`DEFAULT_BOX_EDGE` and not `0`: a box drawn edge to edge leaves a window with nothing to
grab under it, and `0` is a shape an operator picks rather than the absence of one.

## `draining`

`ServerInfo::draining` is true when the server is finishing a `cancel`: it is still
answering through the notice window, and it will not start another turn.
The field is required in protocol 7. A window already attached learns the same fact
from the `server_stop` row the cancel writes -- see `SERVER_STOP` and
`docs/notes/client-lib.md`.

The field exists because both states look like silence on a wire. A `cancel` now
interrupts every turn and leaves, but the quarter-second acknowledgement window is
still a gap in which the socket answers nothing a window asked before -- a reader
who has to guess between "it is stopping" and "it is gone" guesses wrong, and the
guess it made was to print "reconnecting" for a cancel that was going fine.
`cli::Client` carries it into the status line: "stopping — its turns were
interrupted and it is leaving".

## `supervisor`

`ServerInfo::supervisor` is the watchdog a server runs under, when it runs under
one. It is required and may be `null`.

The field exists because the process a front-end spawned is no longer the process
answering: without it, "did I start this server" is not answerable, and a stop that
kills only the answering process is undone by a restart.

## ArgSpec::structure, ArgSpec::update

A structured argument publishes its shape -- the fields, their completion sources,
the sets a model refuses, each leaf's **type** and each leaf's default -- so a
front-end can complete inside it without knowing any command.

A leaf states `type_of` in the same SPEC spelling `ArgSpec.type_of` uses
(`str`, `bool`, `int`, `path`, `Model`, `optional[Remote]`), and `protocol::argtype`
reads it through the one table. That is what makes a value writable without
asking what it is: a client quotes a string, writes `true` for a switch and leaves
a count as a number, from the type alone. A type this table does not know is not a
silent string; the completion offers nothing beyond the published list.

`kind` names the sticky type a field carries, and only the types SPEC marks carry
one: `model_config` (a `ModelConfig`), `model` (a `Model`) and `workspace` (a
`Workspace`) inside a session's config. A field with a kind is filled as a whole from
that type's entry, and written back to it as a whole; its default is only the fallback
when no entry supplies the value.

`update` separates SPEC's two spellings of one type. `new_session(id, config:
SessionConfig)` takes a **value**, so omitted fields may be filled from sticky
entries. `set_session(id, config_delta: SessionConfig{..})` takes a **struct update**:
it says what changes, so it is never filled -- a fill would restate the whole config
on a line that asked for one field -- and what it stated is written back to the
entries instead.

## ToolCallEvent::started_at — a call's start is the server's (2026-11-19)

A call that is still running shows how long it has been running, and the number it
counts from had to be decided once. It is `started_at`: milliseconds since the
epoch, stamped by the one process that measured the call, published in the event
that announces it and in the row the transcript keeps.

Rejected: a front-end stamping its own arrival. It costs no field, and it is wrong in
the two cases that matter -- a window opened halfway through a four-minute tool
printed `100ms`, and two windows on one session disagreed about the same call. A
client is a copy of the server's state; an instant it invented is not part of it.

The field is required in protocol 7; `0` says "no start was kept" rather than a
moment in 1970.

`spent` moved here from `server/agent.rs` for the same reason. The verdict spells a
finished call's duration with it, and a window spells a running one with it: two
spellings would let the duration change shape -- `4.4s` to `4300ms` -- on the frame
the verdict lands, and a row that grows an extra column at the end of a call is a
row that jumps.

## Transcript: a watermark, or a written range

`Event::Transcript { session, index, first }` is the watermark by default (`first`
absent): every row up to `index` is written, and a smaller `index` is a truncation. The
transcript is not always dense, though -- a handoff cuts the head and the server
re-stamps it on the next request, so for a moment ordinary rows stand while indexes
`1..=5` are empty. A watermark cannot say "rows below the end appeared".

`first` stated makes it a *range write* `first..=index`: those rows are written below
the end, the end does not move, and nothing is truncated. A client fetches the part
of the interval it does not hold (one `get_trajectory` range, an Older page) and never
infers `held` from the end or the requested range -- `held` is exactly the rows it
drew. The first head stamp and every re-stamp announce
`first: Some(1), index: HEAD_SLOTS`, so a fresh session fetches the same prefix as
a recovered one. A row that settles a stream's reservation is the other case: its
number was reserved first, so a row appended while the stream was open sits past
it and the settlement is written below the end -- `first: Some(index), index` for
that one row, never a watermark that moved backwards. See
`docs/notes/client-refill.md` and `docs/notes/server-agent.md`.
