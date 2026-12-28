# server/commands.rs

## commands.rs

The command surface: catalog and dispatch.

Stopping work is a command and only a command:
there is no side-channel that cancels a turn, so a script and a keystroke reach
the same code by the same door. Sticky arguments are a client-side concern and
never appear here.

There is no "current session". A command either names its session or fails; the
only way to get a default is the client's `persistant_cmd_argument`, which is
filled in before the command ever reaches the wire.

The catalog is the only list, and it is published to clients at connect time.
It has four parts -- the server's own commands, the commands the content declares
(one per function of a skill; see `docs/notes/server-content-commands.md`), the tool
commands (one per tool, generated from the registry; see
`docs/notes/server-tool-cmd.md`), and whatever scripts registered -- and one `target`
field on each entry says who runs it. The client's own commands are *not* here: they are the window's, and the window
seeds its own catalog with `protocol::client_commands` (`docs/notes/tui-command.md`). Dispatch
reads that field; so does the CLI. A command nobody implemented is not
"unknown" but a catalog entry with no handler, which the answer says outright.

Native commands that write harness state are stored after dispatch as a
`command` summary row and a `command_result` row in the session they act on, then
published before the connection's answer. Reads, name minting, tool commands and
skill commands do not enter that history. Neither stored row has a provider wire
item: they are audit data for the operator, not a second instruction to the model.
The command's JSON fields are summary data except `send_message.message`, which is
expanded detail only.

The catalog also decides the sticky vocabulary: an argument's `kind` is the entry that
fills it, derived by `protocol::argtype::sticky` from the argument's SPEC type, and named
in lower snake case after that type -- `Session` → `session`, `SessionPath` →
`session_path`, `Subscription` → `subscription`, `Schedule` → `schedule`, `Channel` →
`channel`, `Skill` → `skill`, `path` → `path`, `bool` → `bool`, `int` → `int`; the
five named ones keep the slot they always had (`SessionConfig` → `config`, `Model` →
`model`, `ModelConfig` → `model_config`, `Workspace` → `workspace`). Two types never
share an entry, so a command's `Channel` path and its `Session` are filled apart. And
`sticky_to` says which other entry it belongs to -- `--thinking` follows `--model`,
`--cwd` follows `--remote` -- so a reader that keeps the entries applies SPEC's rule from
the published data rather than from a table of names. `set_session`'s settings are all
optional with the initials SPEC spells -- `--model` omitted keeps the session's model (a
new one takes the configured default), `--cwd` omitted stands the session where the
server stands -- so a bare `set_session <name>` creates with every default, and each
setting a caller names becomes a mode the acknowledgement writes back.

## Native rows: the name is the code, the signature is the contract

`build_server_catalog` lists a native command by its name (`NATIVE`) and nothing else:
its description, its arguments, their order, their required marks, and from each SPEC
type its completion source, value hint and sticky kind all come from the gongga skill's
declaration (`skill_commands::native_rows`). The handler arm in `run_now` is the whole of
the code; a name no package declares is published with no arguments rather than with a
second copy here. `set_session` and `new_session` are the one addition the running server
makes: `session_config::declare_config` appends the fields installed skills declare and
hangs the `SessionConfig` schema with this machine's remotes, and `set_session`'s
`config` is an update (`SessionConfig{..}`), which a sticky entry never fills.

The catalog is cached per generation of the declaration (`skill_commands::generation`)
and per remote list, so a schema file that moved rebuilds it and a `set_session` call
does not. The same rule decides `ArgSpec` for tool rows (`tool_cmd`), declared content
commands (`content_commands`) and skill functions (`skill_commands::rows`): one table,
no two front-ends disagreeing about what a type completes from.

## Bare words are the client's sugar

No argument on the wire is positional (protocol 9). A typed line may spell an argument
bare, and the rule is the catalog's order: **a bare word binds the first unfilled
argument**, wrapping to the first unfilled one when the cursor has passed the end. The
same rule draws the syntax and the echo (`client/commands.rs`): an argument a line cannot
leave out prints as `<hint>`, one that has a default as `[--name <hint>]`. Python puts
every defaulted parameter after the required ones, so the required prefix is the bare one
and the catalog alone decides it.

## Dispatch::resolve

One decision for every kind of command: does the name exist, who runs it, and are
its required arguments here. `session` is not one of them: SPEC gives it `caller()`,
so a call that omits it is complete, and the handler reads the session it runs from.
A `Client`-target entry that reaches here is refused rather than executed: the server
cannot change a caller's own state. This build publishes none, so the arm is a guard
for a caller from another build rather than a path the window takes.

Native names are reserved in every catalog. Dispatch validates them against the
server catalog alone, so a trajectory read or a message does not rebuild the skill
and script catalog. The peer-independent native table is built once per declaration
generation; only `set_session` and `new_session` carry their remote-completion schema
per remote list. A name only the other sources publish takes the full resolver.

## Dispatch::catalog

Rebuilt per greeting and for a non-native dispatch, not cached: the script half is a
filesystem scan that re-reads only changed files, so a script added while the server
runs appears on the next connect; the declared half asks a package what it publishes
only when the content commit or that package moved.

## DEFAULT_MESSAGE_LIMIT

Enough to hold a whole turn (a turn with 20 tool calls is ~45 rows) without
making a caller read the entire history.

## Dispatch::providers

The machine's LLM roster, which is what `set_session --model` is checked against
and where its completion list comes from.

## session status publication

`Agent::published` is both the picture a greeting hands out and the mutex that
orders status changes against complete session snapshots. A status writer takes
it before changing the database, updates the pictured row, and only then publishes
`Event::Status`. `prime_sessions` and `publish_sessions` take the same lock before
reading the database.

The order is required: a snapshot read before a status change must not be
published after it. Otherwise an older `Session { status: Idle }` can reach a
client after `Status(Running)` and make a running turn look idle until its next
status event.

## session_info

A stored row as a client is told about it. One function, because more than one place
reports the same row -- the greeting and `publish_sessions` -- and two copies of the
fields drift apart the first time one of them asks for another.

Two of those fields are not in the row: `model` and `context_limit` are what the
session *would send now*, resolved through the roster -- `model` into the roster's own
spelling, `context_limit` into the default share. `model` has no further default: a
session that states none reports none, rather than the server's own -- the title would
otherwise name a model the session cannot send on. `model` is the whole model and not
the provider alone: the balance row already says whose account is being spent, and a
title that repeated it without saying which model answered would be the narrower fact
twice.

`cwd` is the live one when the session has a shell, and the row only when it has
none. The row is where the session was *placed*; the shell's own directory is where
every tool reads -- a skill call, `@skill(...)`, `@file(...)` all resolve against it -- so a
row that said the placement while the shell had `cd`-ed elsewhere would let a
front-end complete a name from one directory and send it to another. That is exactly
the bug the client was fixed for: its skills came from the window's launch directory,
because the published `cwd` was the only directory it had and the row's own answer was
the placement rather than the truth.

`thinking_effort` is the exception: it is reported as the row has it, because
A closed argument also publishes `accepts` (`providers::level_accepts`,
`providers::tier_accepts`): the values its command will not refuse, per model where the
roster says something different for each. A tier list carries `none` too, because the
one value every model takes is "send no tier" -- without it a session that inherited a
tier could not state on a model that declares none that it sends nothing.

`set_session` is where a model's roster default becomes a stored level. Filling it in
here as well made the title claim a level the request never carried -- the title said
`thinking high` for every session nobody had given one, while `build_head` sent no
`reasoning` object at all. See `LEVEL_IN_FORCE` below.

## set_session — a stated directory

`--cwd` is resolved to one path before anything is compared or moved:
`session::stated_directory` expands a leading `~` and reads a relative path from a
base. Which base is the whole distinction: a move that keeps the session on this
machine reads it from the session's own directory (the shell that would resolve it is
standing there), a move that brings it to this machine from a peer reads it from the
server's, and a move to a peer leaves it exactly as written -- only the peer can expand
it, and the endpoint canonicalises it anyway.

Resolving before comparing is what keeps `--cwd sub` from tearing down every shell of
a session already standing in `<its dir>/sub`. Resolving before storing is what keeps
the row meaningful later: it is handed to a shell at the next start, and a relative
path there would mean wherever that shell happened to be.

## set_session — worktree

SPEC's `Workspace.worktree` is applied here because this is where a session is created,
but unlike every other setting it is not re-tuned later: the branch and the directory are
made before the row (`worktree::create`), so a refused session leaves no branch behind,
and a session the row does not record cannot own one. An existing session refusing it is
`session::refuse_worktree_on_existing`, and a session that owns one refuses both a `cwd`
and a `remote` that would move it away. Which machine the branch is made on is the
session's own `Space`, never this process's -- see `server-worktree.md`.

The created directory becomes the session's `cwd`. What was stated as `cwd` named the
checkout to make the branch in, and resolving that here -- rather than at the next start
-- is what makes the row a directory that exists.

## set_session — mode, and new_session

`mode` is a `SessionConfig` field (`config.mode`: `all`, `read` or `chat`, default
`all`), stored in the session's row and applied before the answer. Every change is
told in one queued message -- a mode that moved silently would be a rule the agent never
read. The message is a notice (`notice: "explore"`), so it owes no turn: a person who sets
the mode on an idle session gets the setting, not a turn they did not ask for. It is
appended after the stored head, never rendered into it. A mode is also a permission: the row
is read at every call, so a mode changed mid-turn lands on the next one. Any caller may set
any session's mode: a mode is a tool permission, not a role, so a `read` or `chat`
orchestrator still creates and configures sessions. A local `read` channel asks the relay
for the Windows restricted-token launcher; a failure is a failed channel, never an
unrestricted retry. See `docs/notes/server-explore.md` and `docs/notes/server-exec.md`.

`new_session` is `set_session` with one difference and no argument of its own: a name
someone already holds is refused before anything is written. That is because
`set_session <name>` on a missing session is a creation and on an existing one a
*selection*, and both answer `session is now <name>`: a caller that means "start my own
session" and picks a name someone else already used would silently join the other
transcript, and the next `send_message` would land in the middle of somebody else's turn.
Scripts that fan out work (subagents, archives, per-chat bridges) are the callers that
make this reachable, and they cannot probe first without a race. The refusal says
`new_session` refuses to join it. See `docs/notes/server-session.md` for what a name may
be at all.

## LEVEL_IN_FORCE

The level a session runs at is resolved once, when `set_session` writes it, and stored:
this command's `--thinking` mapped through the roster, else whatever
`Entry::level_in_force` answers -- the level the session already had when this model
still publishes it, else the level the roster records as this model's own default,
else the highest it publishes. So a session this command creates, and one whose model
it changes, both come out with a level; a command that changes only `--context_limit`
keeps the level the session had.

`--thinking default` is not a level and never reaches the roster: it asks for exactly
what a command that says nothing would leave in force, so a level set earlier is
cleared rather than kept. That is the value the completion offers beside the model's
own, so an operator who set `low` once can go back without recalling which rung this
model tops out at.

Two consequences worth naming. A model that publishes no level (MiniMax-M3 states
`reasoning_default = "off"` and no levels) stores nothing, because `off` there is a
mode rather than a level the request could carry. And resolution at write time is what
keeps the title and the request from disagreeing: `build_head` sends exactly what the
row holds, so a session created before this rule -- one whose row still has no level --
shows no `thinking` field until something sets it.

## set_session — what the answer says

The confirmation is `session is now <name>` and nothing else. It used to append the
model spec, the thinking level and the notice threshold, which put
`(provider deepseek-official/deepseek-flash)` at the top of every new session's window --
the first line of the pane, above the conversation. Those three are SPEC's title
fields now, drawn over the pane, so repeating them in the answer was the same
sentence twice in the place the operator looks first.

The values themselves still travel in the result's `data`, where a script reads them.

## send_message

No implicit current session: the name is either here or the command is wrong. A
default is the client's business (a sticky `session`), not the server's hidden
state.

`continue=false` writes the expanded message into the session's context without
opening a turn. An idle session takes the row directly; a busy one takes it as an
inbox inject, where the running turn reads it at its next step. If that turn ends
without reading the inject, the inbox sweep writes the row but does not start another
turn. An ordinary context-only message does not end a running turn that continues.
The exception is a context-only *first prompt* after a handoff emptied the transcript:
the next boundary writes that note and ends the current turn without another model
request. The message still clears a keepalive mute.

A `continue=true` message that arrives while a turn is finishing is a turn of its
own: the turn ends `Done` at that boundary -- its `turn_end` record, its outline
node, its `Status` with `continues: true` -- and the message starts the next turn
at once (`inbox_after_turn`). Folding it into the ending turn would leave that
turn's end uncounted for a message that arrived one moment before the answer
stopped streaming. See `docs/notes/server-agent.md`.

## set_raw_sse

`set_raw_sse --enabled true|false` changes the home-wide raw SSE recording
switch for every later model attempt. It is runtime state: no restart, config
rewrite, or launcher change is needed. `GONGGA_RECORD_RAW_SSE` only sets the
initial state when the server starts.

## mute_keepalive

Writes `keepalive_handoff_at` for the named (or caller's) session, or clears it
with `mute=false`. This is the command `@skill(dreamer)` uses; the server never
writes the mark on its own.

A message that arrives while this session is working does not start a second
turn: it goes into the inbox and the running turn folds it in at its next step
boundary. Starting a turn would have meant queueing behind the gate -- the
operator's line unread until the agent had finished everything else and stopped,
which is exactly when it is too late to steer.

A message to a session with no prompt row is the first prompt of an emptied
session, not a harness block, whatever its origin. It is marked `first_prompt` in
the inbox task and lands as a `text` row at the boundary, the same row
`begin_turn` writes for a fresh session's first message. The mark follows the
session's state, not the caller: the handoff note rides the `gongga-cli` shim,
which greets on the wire as a `Client` rather than the in-process `Tool` origin,
and an origin test would therefore never mark it. That is what puts its `@`
references in `store.user_texts` for `agent::plan_of` to plan; without the mark
the note would be an `inject` row, invisible to the plan, and its files would
never enter the plan. See `server-handover.md`.

One read of `busy`, and it decides both things: what contract the row has and
whether this call starts a turn. Two reads were a race with a nasty shape -- the
first said "busy" (so the row was written as "inject", promising the message is
not in the transcript yet), then the turn ended before the second read, which
said "idle" and started a turn that wrote the message *and* left the row behind.
A crash after that made `resume_pending` write the same line a second time, and
"the agent repeated me" is not a symptom anyone can debug from the transcript.

`kind` records which contract the row has. "turn" means the message is already
in the transcript and the row only proves a turn is owed; "inject" means the
message has not been written yet and whoever consumes it must write it. A
restart has to tell them apart.

Remember which row is this message's. Clearing by session used to delete the
rows of messages still waiting their turn: the first turn finished and took the
second one's pending row with it, so a crash before the second turn ran lost the
message entirely -- it was neither in the transcript nor in the pending list.

The turn that was running will fold this in at its next step boundary. If it
ends first, the row is not stranded: `nudge_inboxes` starts a turn for exactly
this case, which is the same path a background job's completion takes.

The turn is done, so it is no longer something the next start owes -- unless a
`cancel` interrupted it, in which case staying pending is exactly what "save
what is left undone" promised.

## send_message (marking the inbox)

`note_message` is what makes "next step boundary" soon rather than eventual.
Waiting for that boundary used to mean waiting for whatever command this turn
happened to be running: a `bash` call asleep for its whole `timeout_ms` held
what the operator said hostage for the entire wait, because one step is the
model's request *plus* every tool call it asked for. Marking the inbox lets
whoever is waiting inside the turn stop waiting -- see `BashTool::run (a message
arriving mid-command)` in `server-tools-mod.md`.

The message itself is delivered by the same code at the same boundary as before;
what changed is how long that boundary is. The row keeps its "inject" contract,
so nothing downstream has to know any of this happened.

## set_session

`--model` is resolved here rather than at the next turn: a typo should fail the
command that made it, and the roster can answer with what would have worked
instead of leaving a turn to die later.

A percentage is a percentage of something. If the model has no context window on
record, the number has no meaning -- and quietly keeping the old budget would
look like the setting was applied.

`set_session` doubles as creation: naming a session is the only way to get one,
and refusing to create it would make the command useless.

One refusal before anything is created, and it is about the name itself:
`session::checked_name`, SPEC's grammar -- `/`-separated segments, none empty.
Nothing else about the name is refused: a space, a dot, a CJK segment and a leading
`@` are all a person's business.

The grammar is enforced here and only here, because this is the one path that makes a
session. Every name after it came from a row this command wrote, so a table that holds
a name is a table whose names have passed.

A monitor's session is made by this same path -- `commands::create_session` is this
handler with a name and nothing else -- which is why its name is not a namespace
anything reserves and its model is not a choice anything makes for it. See
`server-monitor.md`.

# Invariant

A session's model is the session's. Three sources, in this order: `--model` now,
the model its row already carries, [[DEFAULT_SESSION_MODEL]]. There is no fourth --
the `[model]` section of the config says what *the server itself* thinks with and
never becomes a session's model, which is why the model is written on every
`set_session` that changes anything: a row left holding the config's model is a
session that silently runs on a model nobody chose for it.

The third source is filled, so creating a session without `--model` works and
takes the constant. A build that empties it gets the refusal instead, naming the
flag and `model_pool pick`: a session with no model cannot send a request at all
([[Agent::route]]), and failing at the command beats failing at the first turn.

Checked against the model this session will run on: the entry named here, or the
one it already had. A level the model does not take is a typo in the command
that made it, and the roster can say what it does take while the caller is still
looking at what they typed.

Nothing in the roster describes this model, so there is nothing to check it
against. Passing it through lets the provider answer for itself instead of the
flag being unusable on an unlisted model.

Written down before it is applied: a restart has to bring the session back the
way it was left, and the in-memory copy is only what turns read.

The `cwd` it answers with is read without taking the default shell's lock
([`SessionHandle::cwd`]): this is the one command every operator types at a session,
and a session whose shell is mid-command was enough to leave the answer -- and the
`gongga-cli` call waiting for it -- hanging until that command finished.

## resolve_model

`provider/model_name` first, then a bare model name: model names may themselves
contain a slash, so the fallback is what makes `--model deepseek-flash` work without
making `--model goat/deepseek/...` ambiguous.

## parse_percent

Anything else is a typo, and a typo here would silently change how much of the
conversation survives, so it is refused rather than rounded.

## get_trajectory

`send_message` is fire-and-forget and streaming events are a delta soup: neither
is a good way for a caller that was not watching to learn "what did it finally
say". An IM bridge has exactly that problem -- it must reply with one message
body, minutes after it handed the turn over. So the transcript itself is
queryable, and the bridge reads the answer it is about to relay rather than
reassembling it from `response` deltas (which interleave with tool calls and
would need the same parsing rules as the UI).

Read-only and cheap: one planned range scan. It does not claim the session gate,
because reading a transcript while a turn appends to it is exactly what the TUI's
replay does, and neither has anything to write.

## get_trajectory answers with events

`Outcome` carries an `events` list beside the result, and `run_commands` writes it to
that connection before the `cmd_result`. Only `get_trajectory` uses it today. It is not
the bus: a broadcast would tell every client on the machine what one client read, and
the read is a private question.

`row_event` picks which event each stored row is, and the rule is what the server
published when that row arrived: `response` for the parts of an answer, `tool_answer`
for a tool's output (addressed by the call that asked for it, so the block is exactly
the one the live stream sealed), `log` for a notice or the prompt in force -- the
harness talking to the reader, which `error` already sends that way. A row with nothing
to show sends nothing.

A *connection's* result keeps `session`, `status` and `last_index` and drops the rows, so
there is one way to get a row rather than two. A caller with no connection -- an agent's
`gongga_cli` tool call -- has nowhere else to read them, so its own result carries them
(`server-tools-mod.md`). `last_index` stays because a poller advances its cursor
with it, and the snapshot rule -- rows, status and end from one read -- still holds.

## get_trajectory --range

There is one way to name rows: a range. The old `--after_index` + `--limit` pair
was this range plus a truncation policy -- "the newest n after the cursor" --
and a truncation policy is not something a terminal should hold: it silently
answers a different question than the one asked, and the caller cannot tell.
Both are gone.

A caller with a cursor (the IM bridge) asks from the row after it on: `12:` is
"what I have not been answered for yet", which is the range's own words rather
than a tail window filtered after it arrived. A caller reading a part of the
transcript asks for exactly that part.

The range leads the command line, as SPEC spells it, and may be omitted: an
omitted range is the whole transcript. The session is the `--session` argument, and the
caller's own when the line names none; a window fills it from the sticky entry.

The syntax is Python's, with two differences that are deliberate:

- **Both ends are inclusive.** `5:10` is index 5 through 10. Python's half-open
  range counts the gaps between elements; here every number names a row, and the
  unit is the row, so excluding the one the caller typed would be the surprise.
  The reply always states the range it actually returned (`3 row(s) at index 7..9`),
  so a reader never has to remember which convention this is.
- **A negative bound counts back from the newest row**, resolved against the
  session's `last_index` at read time: `-1` is the newest row, `-5:` the newest
  five, `-5:-2` the five-to-second-newest. This is the part Python and this
  command agree on exactly.

Everything else behaves like a slice: an omitted bound takes its end of the
transcript, and asking for more than exists is fewer rows rather than an error
(`-99:` on a ten-row transcript is all ten). A range that starts past the tail is
an empty window, and the reply says where the transcript actually ends.

What is refused, because each is a typo rather than an intention:

- a second colon (`1:2:3` has a step, and nothing here steps);
- `0`, in either direction of spelling -- index starts at 1, so 0 names no row;
- a range written backwards (`10:5`, `-2:-5`);
- `:` with neither bound, which names everything and is not what anyone meant;

The one limit left is the channel's: 8 MiB per message, because that is what it
can carry. A range bigger than that is not refused by this command -- it is
answered, and the channel says it cannot carry the answer. That refusal arrives
as a `cmd_result` naming both sizes, not as a dropped connection, which is what
it used to do.

## clone_session

A session written into the database behind the server's back is a session no window
ever lists: the tree is drawn from the `sessions` event, and a script's `insert` sends
none. The handoff copied its transcript that way, which is what this command exists to
replace -- the copy is the server's act, so the server can say it happened.

`dream_of=true` marks the copy as a disposable dreamer: its true turn end discards
it through the same path as an older `dream_of` row. A dreamer must not delete
itself with `del_session` mid-turn -- the delete waits on the gate its own turn
holds and is abandoned at the tool's 120s bound.

Two refusals, both structural. The source must exist, and the target name must be free
(`UNIQUE` on `sessions.name`, reported as "already exists"): a copy that joined a
transcript already under that name would be two conversations in one window, the same
reason `new_session` refuses a name already taken.

What is published is what a client needs to see the copy as it sees the source: the
session list first, then every copied row as the event it streamed as -- `row_event`
with `REPLAY_TURN`, the same rule a read answers with. This is the bus and not
`Outcome::events`, and that difference from `get_trajectory` is the point: a read is one
client's private question, while a clone is a session every client's tree should hold.
A failed re-send is a warning in the log, never an undo: the rows are already durable,
and a clone nobody was told about is still a clone.

## sync_session

A session's rows written straight into the database -- the handoff's copy and its cut --
are durable but silent: no window is told, because the write did not go through the
server. `sync_session` is how the writer says so after the fact. The server re-sends the
session row, then each row in the range as the event it was published as (`row_event`
with `REPLAY_TURN`, the same rule a clone uses), then the transcript stamp.

The stamp is what makes a cut visible: it can move backwards, and a window that receives
a stamp below what it drew forgets and refills. So the handoff's tail-cut needs no special
event -- the backwards stamp is the cut.

The rows are already durable when this runs, so a failed re-send is a report, never an
undo: a sync nobody received is still a written transcript. This is the bus and not
`Outcome::events`, for the same reason as `clone_session`: every client's tree should hold
the change, not just the caller that asked.

## del_session

Delete means "not this session and not what it is doing", so stop the turn first.
Queueing behind it would make the delete wait for the turn to finish on its own,
which is not what anyone asking for a delete means -- and it is why this does not
simply `claim` and wait.

The turn still has to let go of the transcript before the rows go, so the gate is
taken anyway. After an interrupt it is a wait measured in milliseconds; without
the interrupt it is the length of the turn.

Deleting a session is the one thing that means "the work it started is not wanted
either". `cancel` disagrees on purpose: background jobs exist to outlive a cancel,
and a delete is not one.

A session's own worktree goes first, before the turn is interrupted: git is asked for a
forced removal and the branch's deletion, and a git that will not let go answers instead
of the delete, leaving the session whole. The other way round leaves a session
interrupted and not deleted, with a branch nothing will ever remove.

Nothing in a delete waits for a process. What a session owned is taken out of its
hands -- its tool jobs cancelled, its detached bash taken off the registry, its
shells handed to a task that closes them -- and the rows go in one transaction
with the session. What stays is a log line per process that would not stop: an
answer that waited for `kill_tree` to confirm a tree could be delayed by any job
that refused to die, and a delete that refuses is a session the operator cannot
get rid of.

A path delete answers `ok` only when every row under it went. One that left a row behind
is a refusal, with the survivors named: measured on 2026-11-30, every `del_session`
answered `ok` while `no such table: main.call_memories_legacy` refused each one, so the
operator saw a delete that deleted nothing. A refusal buried in an `ok` sentence is a
failure nobody can see.

## interrupt

Stop one session's turn. The token is all this does: SPEC gives the canceled flag
to `cancel` alone, and `cancel` writes it itself, for every running session, before
the first token fires.

Three verbs stop a turn and SPEC gives each its own aftermath, so the caller says
which one it is (`Stop`): `Cancel` keeps this turn's rows and lets a restart
continue it; `Interrupt` ends the turn where it stands and keeps nothing for a
restart; `Delete` owes nothing at all. The verb is recorded on the session before
the token fires, because the status a window is told is read from it. No tool call
reads it: SPEC's answer to a waiting call is "make it early return", so what a call
answers is what it has, never the name of the verb that ended the turn.
That word is the whole difference between "idle (cancelled)" and "idle
(interrupted)": before it existed, an `interrupt_session` was reported as a cancel,
with a sentence about a server that was not stopping and a turn a restart would
have continued.

It used to be Ctrl+X, which meant only the TUI could do it: a script, and so the
model, had no way to stop a turn it had started. As a command it is reachable by
everyone who can reach the server. See also `interrupt_session`.

Shared by `interrupt_session` and `del_session`. Deleting a session means not
wanting what it is doing either, and queueing politely behind a turn would make
the delete wait for however long that turn takes -- twenty minutes, if that is
how long the turn takes. So delete interrupts first and only then waits, which is
a wait measured in milliseconds.

The token, not a boundary flag: a call stuck in a shell write has no boundary to
reach. What a stop clears is only what the session no longer owes -- an idle
session's leftover `turn` row -- and never the inbox: a queued message is received
input, and everything received must be saved to context. A busy turn's own row
stays for `finish_turn`, which keeps it for a cancel and drops it for an interrupt.

## interrupt_session

`peek`, not `get`: a session with no handle in memory is not running anything,
and materialising it would start its shells just to stop nothing. Both "idle" and
"no such session" are still worth saying out loud -- a silent success would read
as "the turn did stop".

SPEC asks this verb for no flag: for a waiting tool call it makes an early return,
and it stops the loop with everything received already in context, so the turn is over
rather than owed. It also mutes the session's dream timer before cancellation, so the
ending turn's epilogue arms nothing; the next message clears that mute. A marker here
would have a later restart finish a turn that had already ended. `cancel` is the only writer of the flag, and `sessions.canceled` is where
it lives rather than the process: a stop ends the process, and a marker that cannot
outlive it is a marker the next start never reads.

"Over rather than owed" is two things in the code, and this verb has to do both or it is
a cancel wearing another name: no `mark_resumable` (so `finish_turn` drops the turn's
pending row instead of leaving it) and `mark_interrupted` (so a window is told
`interrupted` rather than `cancelled`). The call itself needs nothing from here: its
token ends, it returns what it has, and the sentence is its own -- see
`docs/notes/server-tools-mod.md`.

The inbox is not the turn's to take: a message queued while the turn ran is folded
into the transcript as the interrupted turn ends -- `turn_inner` delivers it while the
gate is still held, after the interrupted answer's row. So it is saved to context and
`nudge_inboxes` finds nothing to wake a fresh turn for: an interrupt stops the loop, it
does not owe a new one. (A turn that *ends normally* with a message still pending is the
other case: there `nudge_inboxes` does start a turn.) A queued message is received input,
and everything received must be saved to context, so no stop but a delete may drop it.
A `cancel` owes the turn to the next start, so it leaves the inbox pending instead.

## cancel

SPEC's `cancel`: interrupt every turn and leave. `cancel` writes one row per
running session before the first token fires, and SPEC splits them: one that was
running and not waiting is canceled (`sessions.canceled`), so the next start
continues it; one inside `wait` gets the clock that wait was due to end at
(`sessions.waiting_until`) and keeps its rows, so nothing queued behind the wait
is lost and the wait itself is finished later rather than skipped.

That clock is a ceiling, not a schedule. A `wait` ends on what arrives, and a `cancel`
ends every channel, so a session whose inbox holds a row it owes a turn for has what it
was waiting for: the next start clears the flag and starts it at once. Only a session
with nothing to read sits out the time that was left. Without that, a stop that ended
the very channel a session was waiting on would leave it asleep for the whole remainder,
with the answer already in the queue. An idle session gets neither -- it has nothing to
continue.

The listen loop breaks as soon as
`shutdown` is pulled, without waiting for running turns to finish -- a call stuck
in a shell write or a model stream has no step boundary to reach, and a flag it
may never read is not worth holding the port for. What a turn did not finish
survives as its pending row, which the next start resumes.

Which rows those are is the channel's wait flag, not the row kind: an end something was
waiting for owes a turn, and one a `cancel` leaves behind only because it ended the
channel carries `queued` and waits for the next turn (`owes_a_turn`). That is the
difference between a stop that answers a `wait` and a stop that wakes a session which
finished hours ago to read about channels it had already forgotten.

Background jobs are the exception, and only for this one ask: they were started
precisely so that a `cancel` would let them go. Killing them here would make
`background` indistinguishable from foreground work, and would take away the one
thing an agent needs in order to replace the server it is running on.

Only a `cancel` that crossed the wire does this. A window closing, a console
interrupt and the end of the process this server follows reach `commands::stop`,
which calls the same `cancel` through `Origin::Signal` -- and SPEC's "kill server
kills all jobs" owns that path. `DetachedRegistry::stop_all` ends every armed tree,
workers included, and stops the registry's pids as well for a tree that failed to
arm. The rows are left for the next start, which reports a job killed while the
server was down. `release_detached` is the one act that lets a job object go, and a
client `cancel` is its only caller. The `server_stop` row says who asked and records
`released` or `killed`, so the difference is a fact in the log.

The acknowledgement announcing what was interrupted is worth more than a fast
exit, and the listen loop publishes it only after this handler returns. A quarter
second is well inside one round trip.

### Who asked

`cancel` records the ask once the turns are interrupted: an `events` row of kind
`server_stop` whose `payload.by` names the asker and whose counts say what is being
stopped. Publishing that row is the notice -- it is how a window that did *not* ask
learns the server is stopping, and it is the only place that says who asked. The
asker's own result answers the asker's connection; the status line that follows from
the row states the fact, not the name.

`Origin`, in this module, is the one place that answers "who". A command that
crossed the wire is a client: the label it gave in its hello, the peer it dialled
from, and the session the command was run from when a shell ran it -- which is also
the only thing `subscribe` ever needed to know. A stop that never crossed the wire
carries what reached the process instead: which console event, which signal, or the
end of the process this server follows. See `docs/notes/server-signal.md`.

## subscribe

Arms a pattern for the session it was run from. The command answers at once: it
registers rather than waits, and the news goes to the session as an inbox row --
see `docs/notes/server-subscriptions.md` for why waiting is the `wait` tool's job
and not a command's.

The session is the *caller's*, never the pattern's. It comes from
`ClientInfo::session`, which the client reads off `$GONGGA_SESSION`: who a command
acts on (`--session`) and who ran it are two different questions, and this is the
one command that needs both answered separately. A client that names no session is
refused, because a subscription with no addressee would fire and tell nobody.

`--persistant` is whether it survives its own match: without it one match is the
whole subscription, and the row is deleted as it fires. A pattern meant to fire
every time says so, and one that only ever needed to happen once stops costing
anything after it does.

## nudge_inboxes

The normal path needs no help: a message written while a turn is running is
folded into that turn at its next step boundary. This covers the edge -- the turn
ended in the same instant the message was written, or a background job finished
while the session was idle -- where the row would otherwise sit until the next
`send_message`. A mailbox nobody checks is not delivery.

A turn that ended `Done` hands its owed message over in the epilogue
(`inbox_after_turn`), the way a running goal takes the next turn, so the message
starts at once instead of on the next tick. The sweep is still what starts it
after a failed or interrupted turn, and the second claim finds the gate taken or
the row already delivered.

Starting a second turn for a "turn" row would ask the model to continue for no
reason. That is why the sweep's grouping is a hint only: `claim_recovery` reads
the session's rows again under its gate, because the turn that wrote a row can
finish while the sweep walks the earlier sessions, and a claim of the snapshot's
row would start exactly that second turn. The `cancel` flag's loop is the one
claim that starts a turn with no row to find: the flag is the memory.

A *notice* -- one of the server's own rows, `{"notice": "background"}` for a job
that ended or `{"notice": "finished"}` for a command that outlived its wait -- is
news this session is owed, not a person waiting, and it owes a turn on its own
too: a session that is idle has nobody else to read it, and SPEC's `wait` is
answered by exactly this kind of row. A wait a `cancel` kept needs no notice of its
own: its `turn` row is what wakes the session on the next start, which is where the
news it was waiting for arrives. The
one exception is `{"notice": "explore"}`: a reminder about the turn already
running, which an idle session would be woken to read about a turn it is not in.
See `docs/notes/server-explore.md`.

`None` as the owning row: this turn was not started from a message, so the
step-boundary drain may take every queued row it finds.

## resume_pending

A turn is replayed by asking the model to continue: its transcript is already
durable, so this resumes rather than restarts.

Kept for the log only: the turn is replayed from the transcript, not from this
payload, so the message must not be appended twice.

An "inject" row was never delivered: it was written while a turn was running, and
that turn (or the process) ended before the step boundary that would have folded
it in. Write it now -- the resume below replays a turn that reads the transcript,
and a message that is not in the transcript would be replayed into nothing.

Only this task is finished. Clearing the whole session would drop tasks a
second, still-pending turn of the same session recorded.

A `"background"` notice is dropped here rather than replayed. It says "what it
printed is in that shell's unread buffer", and the shell died with the process
that wrote the row: the buffer cannot be read by anyone, so delivering it wakes a
session to be told to look somewhere empty. How many went is logged per session.
The `"finished"` and `"detached"` kinds carry their output -- or the path to it --
in the row itself, so they survive and wake the session that was waiting.

## get_trajectory_pages_by_index

Reading is scoped to a session and paged by index: an IM bridge asks
"what appeared after the index I left off at", so a wrong default here would make
it resend old answers.

## a_report_is_one_document

A tool that wants to know what a run cost asks `report` and reads one
document. The alternative is what every adapter did before it: four ad-hoc
queries against tables whose column names are the server's business, which
is how a rename (`summary` to `handover`) broke a benchmark mid-run.

## `@` is a name like any other

The harness's monitors are `@monitor/providers` and `@monitor/disk`, and nothing
reserves the namespace: `set_session` takes any name the grammar takes, `@`
included, and a person who names a session `@monitor/disk` gets a session the next
disk report is delivered to. The harness knows its own sessions by the constant it
created them under, never by asking a name whose it is -- so it never has to
decide whether a session is its own, which is what the reservation was for and what
it stopped being worth once it made a monitor's configuration unreachable.

`#` was the first choice and lost on a detail: a word that *starts* with `#` opens a
comment in `shell_words::split`, which is what splits the input line and a script's
argv, so `--session '#monitor'` had to be quoted or written `--session=#monitor`.
`@` needs neither. It costs nothing on the reference side either: `@multimodal(...)`,
`@skill(...)` and `@file(...)` match on an opening parenthesis, so a bare
`@monitor/providers` is never read as one (`meta::mentions`).

## a session's own heartbeat

A session whose `Tuning::dream` is on gets a timer of
`window * (100 - margin_pct) / 100`, where `window` comes from that session's own
model and tier. The epilogue reads tuning *after* the turn, so enabling
`config.dream` mid-turn takes effect at that turn's end; `set_session` arms an
already-idle session at once. A timer that fires without dreaming delivers
`(time notice: 2026-11-04 09:57 UTC)` -- `clock::now()`, the same spelling the
prompt carries -- through the ordinary `deliver` / `begin_turn` path.

Every turn ends by scheduling the next notice, including a turn that was itself
a notice, so the chain has no last one. The timer retires itself when a request
during the wait refreshed the prefix (`last_usage_at`), when the session became
busy, when the tuning turned the heartbeat off, when the checkpoint generation
changed, or when the mute state changed. A busy session is never armed directly:
its own epilogue owns the next timer. A session set to `dream false`
stops the chain without waiting for a turn to end.

The timer is a task, not a process, so a stop takes it with it. The switch is a
row, though: the next start calls `arm_idle_keepalives` and gives idle sessions
with the switch still on a fresh timer.

A fire may dream instead of notifying, and the second fire of one generation asks
for handoff; both are in `server-dream.md`. While a dream is live the source owes no
timer at all: the dream holds its warm prefix, and the countdown to the second fire
begins at the dream's true end.

## How an argument is spelled, and what a `path` means

An argument type is SPEC spelling -- `optional[path]`, `list[str]`, `time`, `optional[str]` --
and `protocol::argtype` is the one table that turns it into the JSON Schema a
model reads, the value a typed line becomes, and the kind a call is held to. A value of
the wrong kind is refused with the kinds it takes; a stated `null` is the empty value of
the type (no remote, no directory, no count), which is a different instruction from
leaving the argument out, and leaving it out is what takes the default.

String-only arguments are the one coercible exception to that refusal: after the catalog
resolves a command and before its handler runs, `json_schema::coerce_strings` converts a
non-string value to its compact JSON text. Strings stay unchanged, optional `null` stays
`null`, and a union with another non-null kind keeps that kind. The walk is recursive, so
`list[str]` elements and string leaves in a structured argument follow the same rule as a
top-level string. Clients see the coercible contract: a string-only argument is published
as `any`, and a string list as `list[any]`.

Where an argument's type comes from: the `gongga` skill package publishes every server
command as a Python function (`ship/skills/gongga/commands.py`), `schemas.py` writes those
signatures into its `schema.json`, and `skill_commands::native_rows` builds the row of a
native command out of it -- one signature, read by the Python caller and by the server.
Each property carries the publisher's SPEC type (`x-type`: `Session`, `SessionPath`,
`path`, `list[Cmd]`, `"all" | "read" | "chat"`) beside JSON Schema's own, and
`argtype::{sticky, completed}` derive the sticky kind and the completion source from that
alone; a literal union's values are its closed set, and a `list[...]` of literals closes
its elements. A hint the type cannot give is `x-hint`, from `Annotated[str, "provider/model"]`
in the signature, and it wins over the type's own (`completed`'s second member); a
parameter with neither falls back to its own name in the client's popup. Each namespace path
type has its own kind and completion: `Session` and `SessionPath` (a session's own name or
its prefix) complete from `sessions` and fill `session`/`session_path`, `Channel`
completes from `sessions` (`channel`), `Skill` from `skills` (`skill`), and `Subscription`
and `Schedule` complete nothing (`subscription`, `schedule`). Only `Session` has kind
`session`, so the client's "the session this line acts on" is never a prefix or an id. An
argument no signature names publishes `any`, which
coerces nothing: a parameter Python cannot spell -- `continue` is a keyword, so the
package writes it another way -- is one, and the boolean it carries is read as one either
way. A structured argument's document is the server's (`session_config::schema` for
`config`, the tool row's schema for a tool), never the signature's bare `object`: its
fields are what a completion offers and what the sticky fill and the used-value queue key
on.

`session` is a default and not an extra argument: SPEC writes `session: Session =
caller()`, and `commands::session_of` reads it -- a stated session wins, an omitted one is
the session the call runs from (`Origin::session`, which a client fills from `$GONGGA_SESSION`).
So the catalog declares it `required: false` wherever SPEC gives it that default, and a call
that names neither is refused in words (`commands::caller_session`) instead of acting on the
empty name. A command whose session SPEC does *not* default -- `send_message`,
`interrupt_session`, `del_session`, `set_session` -- still requires one.

SPEC names three roles and the signature keeps the word: `session` is the session a
command acts *within* (`send_message`, `get_trajectory`, `ls_channel`, `ls_skill`), `id`
the one entity being addressed (`set_session`, `interrupt_session`, `rename_channel`,
`new_channel`, `input_channel`), and `path` a place in a namespace, which is a subtree
rather than a name (`ls_session`, `del_session`, `ls_channel`, `del_channel`,
`del_subscription`, `ls_subscription`, `ls_skill`, `del_schedule`). `clone_session` names
its two places `source` and `dest`, since neither is the one thing the call is about.
None of that picks a
kind or a completion: the type does. `Session` and `Subscription` name a session (`id` is
one too); `path` names a directory; `subscribe`'s optional name is `id`, typed
`Subscription`, SPEC's `id: option[Subscription] = none`.

A path is a component match, not a string prefix: `a/b` is under `a`, `ab` is not,
and empty is every path. That one rule (`commands::under`) is what makes deleting a
path delete what is under it -- `del_session main` takes `main` and `main/a`, a
`del_channel c/x` ends `c/x/1` and `c/x/2`, `del_subscription hook` drops `hook/one`
and `hook/two` and leaves `other`. The deletes themselves stay per entity: each
session's delete ends its own shells, jobs and channels, so the subtree is walked
one at a time rather than batched.

A path is spelled however the caller spells it: `/a/b` and `a/b` are the same place,
as are a trailing slash and none. `commands::path_of` is the one rule for that, and
every path a command reads passes through it before being compared or saved, because
a stored name carries no leading slash. Two things make the tolerant reading
necessary rather than cosmetic: SPEC writes the default channel `/{bin}/default`, so
the documented spelling is the one that did not match; and Git Bash rewrites a leading
`/` into one of this machine's before the program runs. `exec` already read its `id`
this way; the command layer compared the raw word, so `ls_session /probe` answered
"no session matches" about a session that was there, which is the shape of the
mistake that had one session reported as deleted when only its spelling was. The
check is `scripts/path_selftest.sh`, which asks a live server both spellings.

## ls_skill

SPEC's `## Python Cmd` gives skills a namespace, so a skill has a path -- and the path is
the skill's **name**: `evolve` for the checkout's own, `handoff` for the home's,
`polity` for the machine's. `Skill::name` is that name and nothing above it, which
is what lets a row this lists be pasted into a call's `skill` unchanged. Which root a row came
from is a field of its own (`bucket`), not part of the name: a caller who holds a name
should not have to know which of three directories answers to it.

The walk is the one a skill call and `@skill(...)` already make (`tools::skill::installed_for`):
the project layer needs the session *on this machine*, so a session whose directory is
on a peer is handed the home's and the machine's rows instead. `path` is filtered with
`commands::under` against a name **or** a bucket's word, so `harness` is every skill the
home installed, `gongga` is one, and `har` is nothing -- a component, never a string
prefix. A row is `tools::skill::row`, so the listing and the call never disagree about a
name.

A name two roots both hold is two rows with one name. `ls_skill` lists both, each with its
`bucket`; a skill call runs the most specific one, the row `@skill(...)` already read. There
is no second spelling for "the other one", because the point of dropping the prefix is that
the name is the name.

## A skill call (`Cmd.skill`)

A call with `skill` set is the only way to run a skill: `name` is the function the package
publishes and `args` is its keyword arguments -- an object, sent as one JSON line on the
process's stdin, never flattened into flags and never spelled as words. `skill` omitted is
a command this server answers itself. The skill has to be a Python package; a directory
without `__init__.py` is refused before a process starts, and the refusal names what to do
about it -- make it a package (see `server-tools-skill.md`).

The name resolves against the same walk and picks one root, which is the reason the name
exists: a name two roots spell is two rows, and the nearer one answers. The session is
the one the call names, else the caller's, through the same `session_of` rule as a
native command. `session` is taken off before the function binds its parameters; the
universal tool arguments (`description`, `max_output`) are the tool call's and never
reach this command door.

`skill_command` runs the skill through `tools::skill::Skills::run` -- the same door the
config's tool rows meet at, reached directly rather than through a registered tool, so it
does not depend on a row naming a `skill` tool. A declared command (`content_commands`) is
this same call under a shorter name. What a skill *is* decides what happens, in one place:
a package is imported from its own directory and the call binds to a published function;
anything else is refused, because a skill the model calls runs only as a Python call. A
function the package does not publish is refused by `gongga_skill` with the signature and
the list of what it does publish.

A function the package's `schema.json` marks `"async"` is refused before a process starts:
a command answers now, so a local refusal names the one door that may wait for it -- `exec`
with `bin="gongga_cli"`, whose channel holds the CLI process that runs the function
in place (see `server-tools-skill.md`, "Async functions"). A peer skill has no such
channel, so its async call is refused too instead of driven on the peer. A schema that
says nothing about a function leaves it to the runner, which drives a coroutine to
completion itself.

The catalog publishes one row per function a package skill publishes
(`skill_commands::rows`), each carrying its `skill`, so an operator's line completes from
the function's own arguments and the client fills `Cmd.skill` from the row. Every row
also carries the shared optional `session` argument with sticky kind `session`, so a
user-started window can name the session without a shell behind it. The function's own
arguments are the generated `schema.json`'s; a name this build already answers is not a
skill's to take.

The skill's own exit code is the call's, and its output is the answer: `[exit status
N]`. A tool call's answer is capped at that call layer; a command's answer is not
capped. Neither is re-encoded, because a skill's answer is what it printed.
