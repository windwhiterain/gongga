# Gongga Harness
-- Rust Coding Agent Harness --

## Crate Structure
all crates has name "gongga-xxx", alias with name "xxx" in workspace manifest, live inside directory "crates/xxx".
- [protocol]: library, define the cmd schema protocol, name some semantic cmd client use directly,
- [server]: binary, define the cmd schema.
- rpc: sending server cmd checked under schema.
  - [cli]: python.
- [client]: binary, all client logic, communicate with xxx-UI via channel, xxx-UI only for rendering.
  - [tui]: binary.
- [bundle]: binary, bundle server/cli/tui's binary, route the cmd.
  - `tui [--client_only]`: `bundle server` and connected to it, kill/exit will cancel the server it spawn.
    - `--client_only`: suppress auto spawn server.
   - `server (route to server: [--home <path>] [--check-config] [--dry-run])`: extract server/cli into `<home>/bin/`, if previous binary exists and are running and version does not match, cancel server, skill cli, then replace.
    - `--check-config`: read the home's config the way a start would, print the file it read, and exit 0; a config this build cannot read is a refusal, exit 2. Nothing is claimed, bound or opened — no home lock, no db, no port, no ship install. A handover asks this with the successor's binary *before* it cancels the server that config belongs to: a config the old build wrote and the new one dropped is a home left with no server, and a cancel cannot be taken back.
     - `--dry-run`: validate a disposable home through content/config/provider validation, migration, prompt validation, database open and model-client construction, print `dry run ok`, and exit 0; a refusal exits 2. It may write migrations or content updates to the supplied home, so the caller must supply a disposable copy. It never takes the home lock, binds a port, installs binaries, or resumes turns. `evolve` must snapshot the home with SQLite backup and run the successor's `--dry-run` on that copy before any cancel.
- [...]: more crates may be added, with the same naming and layout.

## Client
save a copy of the server states.
- server send delta, client update.
- validate against server, delete invalid states.
- request only what is missing and need rendering.
- the client states the sessions it renders; the server sends conversation bodies
  only for those, and the client accepts no body it is not rendering. Everything
  else (the roster, watermarks, the catalog) is state: synced cheaply, never parsed
  as content. Showing a session again refills it from the server.
- granularity must be the finest.

## Server Client Connection
- UDP.
- key.
- the server sends deltas only: a session change is that one row, a message is
  the part that grew, and nothing re-sends a table a client already has. The whole
  session list travels once, in the greeting, because that is the one moment a
  client has none.
- a connection states the sessions it renders (`watch`); the server forwards a
  conversation's body events only to connections watching that session. State
  events reach every connection. Traffic is minimal: what nobody renders is not
  sent.
- every event on the stream carries its position (one counter per connection, one
  step per event forwarded to it), so "what did this client miss" is a comparison
  and never a guess; filtering never holes the numbering. A command's own answer
  has no position: it belongs to its connection.

## LLM API
standard OpenAI Response API/Anthropic API.
- image, video and audio attachments: File API where the provider face accepts a file id; otherwise the modality's inline API part.
- auto validate and fix the latest saved step that counld be a half step that been interrupted.
- a refusal for a spent allowance is neither a bad minute nor a refusal to retry: the roster's quota reader is asked, the reset instant it states for the spent window is waited for, and a reading stating none is re-read once an hour until it shows allowance. A provider whose roster entry publishes no quota reader ends the turn instead of waiting.

**Invariant: everything must store and send**

## Session name
path, rendered in hierarchy.

## Path
A path is the only thing that names a machine, and it does so in its own spelling:
- `remote://<name>/<path>`: that machine's file. `<path>` must be whole in that machine's
  spelling (`/home/x`, `C:/x`), so a peer's path is `remote://<name>/<its own absolute>`
  and gives two slashes in a row.
- `remote://local/<path>`: this machine, stated; the same file as the bare path.
- a bare path: the caller's own machine, or the one an enclosing `cwd` names.
A name this server does not configure is refused, never quietly this machine.

## Tool
all tool call have extra parameter `discription: optional[str] = none`
`#summary` is a recursive annotation.

```python
Channel := path # sticky; a channel name in one session, or a prefix of one
Result := {id: Channel, output: any, time: time, waited: time, mactehd: bool, exit: int|none}
fn exec(
  bin: path = channel[id].bin, #summary
  args: list[str],
  input: optional[str] = none,
  persistent: bool = false,
  detached: bool = false,
  id: Channel = "/{bin}/default",
  wait: optional[time] = none, #summary
  until: optional[str] = channel_default(),
  cwd: optional[path] = <session's cwd>) -> Result
):
  # `input` is stdin text and may contain newlines; code belongs here, not in `args`.
  # `persistent` is read only when a channel starts. A non-persistent channel ends
  # after its first successful `until` match; timeout and interruption never end it.
  # An existing channel keeps the value it was started with.
  # a non-persistent channel is one write: the call that writes its `input` ends its
  # stdin there, so a program that reads its whole program from stdin runs and exits,
  # and a later call carrying `input` is refused. `persistent` keeps it open.
  # `detached` is read only when a channel starts too, and stays for its whole life:
  # a stop of this server (`cancel`, a signal, the server closing) never ends a
  # detached channel, and a later start adopts it. The harness still lists it, reads
  # and writes it and notices its end, and `del_channel` or `del_session` still ends
  # it. An existing channel keeps the value it was started with.
  # create a channel running the binary at `bin` if `id` does not exists.
  # if `id` exists and `bin` arg doesn't match the channel's `bin`, report error.
  # if `id` exists and `args` is given, report error: the channel already exists.
  # `cwd` says where the program runs and so which machine: it settles the channel's
  # machine when the channel is created, and a channel keeps it. `bin` is a program on
  # that machine, found there. The name `gongga_cli` selects the server-command route:
  # it runs the home's command-line client beside this server, and `args` are that
  # client's words. Waiting belongs to this call, not to the server command.

fn wait(
  time: time, #summary
) -> time
fn gongga_cli(
  cmd: Cmd #summary
):
  # route to server cmd with caller session in environment, get by `caller()`
  # cmd schema is dynamically found via skills.
<tool>(**args):
  # equal to gongga_cli(Cmd{name: <tool>, args: args})
```
- channel: a sub-process that can detached and adopted to live across server restart.
  # a channel started with `detached = true` is detached for its whole life: no stop of
  # this server ends it, an adopted one is not armed into the server's life again, and
  # `del_channel` or `del_session` is what ends it. Any other channel is kept across a
  # stop only by `cancel(keep_alive)`.
  # a channel is non-persistent by default and ends after its first successful `until`
  # match. `persistent = true` at startup keeps it for later input. Timeout, cancellation
  # and an arriving message never end it.
  - when a wait stops without its answer -- the clock ran out, a message arrived, or a
    `cancel` -- set the channel's wait flag; `wait: 0` is no wait and sets none.
  - `exec` will reset channel's wait flag.
  - when channel matched the util or finished, if there is wait flag, reset it and notice the session with `Result`.
- wait: if none, wait default time, if 0, return immediately. A tool's stated or default
  wait is silently capped at the active model cache tier's window; a model with no stated
  cache window leaves the wait unchanged.
- util: wait util macthed certain string, config default value for channel based on its name.
- id: in each session's namespace.
- output: new output since last read.
- time: how long ago this channel was last given input: a call that wrote measures from that
  write, a call that only read from the last write before it (the program's start, before
  any). It is the age of that input, never what this call cost.
- waited: what this call itself spent, from the moment it spoke to the channel: the wait it
  was given, or less when the marker matched or the program ended.

## Exec Permission
A session's mode (`SessionConfig.mode`) decides which tools may run. `chat` refuses every tool call before lookup
or execution, states the refusal reason, and leaves the request's stored tool head unchanged;
native server commands are not tools. Every mode change appends one explanatory notice after
the stored head; it never re-renders that head. `all` runs programs as this server. `read` keeps the
relay as this server's trusted process and starts the program on Windows with a
write-restricted, Low-integrity token; it needs no local account, password or ACL setup.
- the restricted token carries the current logon SID and Everyone as its restricting SIDs,
  disables maximum privileges, and merges Everyone into its default DACL so process startup
  and piped streams work.
- the relay alone writes the channel's `cmd`, `in`, `out`, `err` and `status` files. The
  read-mode program and its descendants cannot write the channel directory or ordinary
  Medium-integrity files, and cannot delete or rename them.
- token construction, integrity adjustment or process creation that fails fails the channel.
  It never retries as an unrestricted process. A platform without this launcher refuses
  `read` rather than silently widening it.
- reads, sockets and process visibility are not confined: the program can read what this
  user can read, including SSH private keys and the home key. Low-integrity objects,
  devices and hard-link aliases keep their own ACL behavior. AppContainer package ACEs
  can make a file unreadable to a Low-integrity token even when this user can read it
  through an unrestricted process.
- a channel on a peer runs as that peer's connecting user; this launch path does not carry
  the restricted-token request across the link.

## Server Cmd
each cmd has internal timeout that timeout will abort with a harness bug result.

sytax:
- `<struct>{..}`: struct update type, e.g. `{a: int, b: float}: {a: int, b: float, c: str}{..}`.

```python
Cmd := {
  name: str, #summary
  args: dict[str, any],
  skill: Skill = none # none: a native server cmd; some: that skill's function `name`, `args` its keyword arguments
}
Session := path # sticky
SessionPath := path # sticky; a path in a session's namespace: a session's own name or a prefix of one
fn new_channel(id: optional[Channel] = none, name: str, cwd: optional[path] = none, persistent: bool = false, detached: bool = false, session: Session = caller()):
  # a name in use is refused: `exec` speaks to that one.
  # `persistent` is read only here, at startup; later calls inherit it.
  # `detached` is read only here, at startup, and stays for the channel's life: a stop
  # of this server never ends it, and a later start adopts it.
  # `cwd` is where its program runs, and so which machine: a stated one that names a
  # machine is there, else the session's own.
fn new_channel_id(prefix: optional[path] = none, session: Session = caller()) -> Channel
  # the first `<prefix>/<n>` no channel of this session holds; `none` is `/channel`.
  # A caller that must start a channel under a fresh name asks here, because asking
  # `new_channel` for one it made up is a race it cannot win alone.
fn input_channel(id: Channel, input: str, session: Session = caller())
fn rename_channel(id: Channel, new_id: path, session: Session = caller())
fn ls_channel(path: Channel, session: Session = caller())
fn del_channel(path: Channel, session: Session = caller())
Model := {provider, model} # sticky
ModelConfig := { # sticky
  model: Model,
  thinking: Thinking = provider_default(), # re-default if model change
  ctx_limit = 70%, # re-default if model change
  cache_tier = provider_default() # re-default if model change
  live_compact: LiveCompact = default(),
  prefix_cache_plan: bool = true,
}
Workspace := { # sticky
  cwd: path = ".", # `remote://<name>/<abs path>` puts the session on that machine
  worktree: optional[str] = none, # if any, auto create workspace bound to session's lifetime
}
SessionConfig := { # sticky
  model_config: ModelConfig = gongga_free_default(),
  workspace: Workspace = default(),
  dream: bool = false, # if auto send message to interrup waiting when approaching the cache alive deadline.
  mode: "all" | "read" | "chat" = default(), # which tools this session may run; default all
  # plus the fields installed skills declare for it: a package skill's schema.json
  # states them under `session_config`, and the server spells no skill's field itself.
}
SubagentConfig := {config: SessionConfig, roles: dict[str, SessionConfig]} # the subagent skill's field `subagent_config`
LiveCompact := { # sticky; the opt-in is a switch, never a token count
  enabled: bool = default(), # unset follows the home's [agent] live_compact_enabled
  interval_tokens: int = default(), # the threshold only; [agent] live_compact_interval_tokens
  mode: "cut" | "mask" = default(), # unset follows [agent] live_compact_mode
}
MemoryCommit := {id: str, source_range: Range, view_generation: int}
MemoryRecall := {recalled: list[str], auto_masked: list[str], view_generation: int}
fn new_session(id: Session, config: SessionConfig)
fn set_session(id: Session, config_delta: SessionConfig{..})
fn ls_session(path: SessionPath)
fn del_session(path: SessionPath)
  # also delete all channel/subscription under the session.
fn sync_session(id: Session,  trajectory: Range)
fn send_message(session: Session, message: str, continue: bool = true)
  # inject message when step end.
  # interrupt if tool waiting.
  # continue=false only builds context: no agent loop is started.
Goal := {prompt: str, state: "running" | "paused"} # one per session
fn set_goal(prompt: optional[str] = none, paused: bool = false, session: Session = caller())
  # `prompt` omitted keeps the prompt the goal already carries, and `paused` omitted is
  # `false`: the state is written every time, so a goal pauses only while a call says so.
  # A goal whose turn failed or was interrupted is paused; nothing else pauses one.
fn ls_goal(path: SessionPath, session: Session = caller())
  # one row per goal below `path`; a session with none is not a row.
fn del_goal(session: Session = caller())
fn mute_keepalive(session: Session = caller(), mute: bool = true)
  # mute the keepalive timer until a message arrives; mute=false clears it.
fn interrupt_session(id: Session):
  # for waiting channel, make it early return.
  # stop llm streaming and loop
fn trigger_event(event: Event)
Subscription := path # sticky; the name a subscription is armed and dropped by
fn subscribe(id: option[Subscription] = none, pattern: Pattern, cmds: list[Cmd], session: Session = caller()):
  # when pattern matched triggered event, run each cmd in order, stopping at the first refusal.
  # a string argument may name a field of the matched event, `{event.answer}`: a record's
  # payload sits at that level, and every event has `name` and `session`.
fn del_subscription(path: Subscription, session: Session = caller())
fn ls_subsscription(path: Subscription, session: Session = caller())
Schedule := path # sticky; a scheduled job's own id
fn set_schedule(id: Schedule, time: time, days: int, cmds: list[Cmd],
                window: optional[time] = none) -> Schedule
  # `id` is the job's own name: a second call with it states that job again -- a new
  # `time`, `window`, `days` and `cmds` -- and never adds a second one.
  # `time` is milliseconds from this call until the first fire; the row stores the instant
  # it names, so a restart waits what is left of it and a fire missed while the server was
  # down is owed one fire, not one per period.
  # `window` is how long that instant stays open: a fire's interval is
  # `[fire_at, fire_at + window]`, and a wake outside it drops that fire -- nothing runs,
  # and a repeating job's next fire is measured from the instant, not from the wake. A
  # one-shot whose interval closed before the machine woke is dropped, not kept.
  # Omitted is no window, and then the fire runs however late it is woken -- what a job
  # stated before there was a window does.
  # `days` is the period in whole days; `days = 0` fires once and the job is done.
  # A fire runs `cmds` in the caller's session, in order, stopping at the first refusal --
  # the same rule `subscribe` gives its own list. The job belongs to the caller, so an
  # argument of sticky kind `session` a command leaves out is stated once, here, as the
  # caller's session. No budget: a job ends only when `del_schedule` stops it, and its
  # session's delete takes it along.
fn ls_schedule(path: Schedule)
  # every job whose own id is *below* `path` -- a prefix listing, so `/wake` names
  # `/wake/1`. Each row states the session a fire runs in, which is not the job's name.
fn del_schedule(path: Schedule)
  # stops the one job *at* this id, and the fires it already ran stay: a job whose id
  # merely starts the same way is another job and goes untouched.
cancel(keep_alive: bool = false):
  # queue following notices.
  # for running sessions that are not waiting, set canceled flag to them, restart will auto continue session with cancel flag.
  # for running sessions that are waiting, set waiting flag to them, restart will continue their waiting for the lefting time.
  # interrupt every running session, then quit, by default kill all channel except a detached one, if keep_alive, make every channel detached, restart will adopt them.
  # killing channel/failed to adopting channel will produce channel end notice.
live_compact(settled: str, next: str, continue: bool = true, session: Session = caller())
  # `next` is stored as a user turn, so the request after the checkpoint answers it
  # rather than the model's own words.
  # continue=false only builds context: the turn ends after this step, and the next
  # message answers `next`.
memorize(summary: str, session: Session = caller()) -> MemoryCommit
  # mask-mode checkpoint: summarize the segment through the latest complete ordinary
  # round, keep the summary call/result visible, and register the span as an unmasked
  # memory block. A memorize masks nothing: only the visible ceiling masks a block.
recall(ids: list[str], session: Session = caller()) -> MemoryRecall
  # unmask original spans in argument order; the harness masks the earliest entries
  # in the current unmasked set when the session's `unmasked_ctx_limit` is exceeded.
fn import_skill(path: path, name: optional[str] = none, session: Session = caller())
  # the directory holding SKILL.md, in any path spelling; a bare path is read where
  # the session stands, a relative one hangs off its cwd. The import is a row of this
  # session only: it shadows an installed name here and nowhere else, and the row's
  # delta carries it in the session's `state`. A second import of the same name states
  # it again with the new path. `name` omitted is the header's name, else the
  # directory's own. A directory whose SKILL.md cannot be read is refused.
fn del_skill(name: str, session: Session = caller())
  # removes one import; installed layers are untouched, and a name the import
  # shadowed resolves to the installed skill again.
fn ls_outline(session: Session = caller()) -> list[{turn: int, index: int, label: str, marked: bool}]
  # one node per turn that ended with a final answer, in turn order: `index` is the
  # transcript row of the turn's last assistant text row, `label` its first non-empty
  # line, `marked` whether the node is a key node. Read from the session's `turn_end`
  # records; a turn that ended without an answer, or one recorded before the outline,
  # states no node.
fn set_outline_mark(session: Session = caller(), index: int, marked: bool = true)
  # states one outline node's key mark. Server state, shared by every client: one
  # row per marked transcript row, and every client applies the change to the node
  # it holds. `marked: false` clears it.
fn mark_path(path: SessionPath = caller(), marked: bool = true)
  # pins or unpins one path. A marked path and every session under it are drawn in
  # the session list's fixed bottom section, as a tree, and none of them is ever
  # archived. The path need not name a session. Server state, shared by every client.
```
## Python Cmd
provided by a shipped uv python package.

```python
Skill := path # sticky; abstract naming space
fn ls_skill(path: Skill, session: Session = caller())
fn get_trajectory(session: Session, range: Range)
fn clone_session(source: path, dest: path, dream_of: bool = false)
  # dream_of=true marks a disposable dreamer: its true turn end discards it.
```

A skill's function is reached by `Cmd.skill`, not by a command of its own. The call
takes the same optional sticky `session` argument as other commands: it runs as the
named session, or as the caller's session when `session` is omitted. `session` is
reserved for the caller and is removed before `args` bind the function's own
parameters; a function's target session uses another name such as `target`.
A skill's package is on the machine its path names, and its function runs there; the
harness and general layers remain this server's. Every device a skill call or `ptc`
kernel runs on holds the session's reachable skills, a peer's included, and one uv
environment built over all of them; `ptc` imports those skills, whichever machine it
runs on.

## Server State
everything in database (sqlite) under a home directory, structured for agentic retrieval/mutation.

## Session Archive
- a session inactive for `[session] archive_after_secs` (default three days; `0` archives
  nothing) is moved out of the live database into `archive.db` beside it, a database
  no migration touches.
- activity is the latest of creation, the session's last turn end, and the last watch a
  client stated. A session watched right now, one a marked path covers, one running or
  waiting, and one that still holds work (goal, draft, dream, schedule, subscription,
  channel, detached job, pending task) is never archived.
- the archive database is one fixed table `archived_rows(session, table_name, row,
  archived_at)`: each row the JSON object of its columns. The copy commits before the
  live rows go, and the session disappears from every client like a deletion.
- `mark_path` pins a path: the path and every session under it are drawn in the session
  list's fixed bottom section, as a tree, and none of them is archived. A path need not
  name a session. The marks are server state, the whole set sent in a greeting, one
  change as one event, and a session's pin in `ls_session` is derived from them.

## Prompt
after the system prompt, before the first user message, inject two messages: one with useful information about session name, harness version (commit id), cwd, time; one introducing the parameters every tool call shares besides its own arguments. they are stamped once with the session's first prompt row and never re-rendered.

**Invariant: canonical context only has append/cut API; a memory mask changes only the provider view**

## Meta
preprocess before saving to transcripts.
- `@multimodal(<path>[, fps = <float>])`, append id to it `@multimodal(<path>[, fps = <float>]) (id)`.
  - copy the media file to the transcript, dedup by path (and bytes): `fps` rides on the mention's attachment, not on the copy, so one copy serves different rates.
  - `fps` is an optional video sampling frequency: finite and `> 0` (MiniMax range `0.2–5`, default `2`; the provider enforces its own range, never clamped or defaulted by the harness). Omitted `fps` sends no `fps` field and the provider default applies. `fps` is sent only to MiniMax video parts (`source.fps` on Anthropic Messages, `video_url.fps` on Chat Completions); other providers' video parts carry no `fps`.
  - `fps` on a non-video file refuses the attachment. A non-positive or non-finite `fps`, an unknown keyword, a repeated `fps` or an empty interior member is not a reference (the group stays literal). A path holding `,` is quoted (`@multimodal("a,b.mp4", fps = 2)`); one trailing comma before `)` is tolerated. `@multimodal` links jump to `<path>` alone.
- `@skill(<name>)` append path metadata to it `@skill(<name>) (path)`.
- `@file(<path>)` no replace.
- a file's text enters only through the plan: a message carries `@file(<path>)` as written, and nothing expands it.
in cmd_input, those should be auto complete. `@multimodal` completion is isomorphic to cmd JSON completion: the prefix candidate writes paired `@multimodal()` with the caret inside; inside, member 0 completes path tokens (without touching `)`, quoting comma paths), and after `,` the `fps` key writes `fps = $0` and its value position offers sampling rates, on the same token-range, trailing-comma and `subject` rules as cmd JSON.

Detect the modality from the bytes and the model's accepted modalities from the roster.
Project each attachment into the selected provider face's image, video or audio part;
use an explicit text notice when that face has no part for the modality.

Where the face accepts a provider file id, upload the saved copy in advance and replace
its transcript copy id with the mapped File ID for that request. Never store the
provider file id in the transcript.

### Meta Prefix Cache Planning
a cache tree is simulated for each model or (model, some config) that shares prefix cache.

for the first user message to a empty session, find all meta references recursively with the prompt as the root, plan the price optimal meta content order in the cache tree, append the meta's content with its raw form (without replacement) as plan to the system prompt, then per session dynamic content. `prefix_cache_plan = false` skips this injection entirely: the head carries only instructions, card and parameters, and a `@file(...)` in a message stays the path it is -- no file body enters that session.

## Live Compact
- every session that starts in `all` mode opens the starting checkpoint before its first user message; a session created in read opens it when the agent switches from read to `all`. `chat` opens none. The checkpoint does not depend on the opt-in: the `live_compact` tool is always available.
- the opt-in is the session's own `live_compact`; a session that states none follows the home's `[agent]` setting. It governs one thing only: whether the server asks.
- after the starting checkpoint, at a step boundary whose tape has grown by the current interval since the last checkpoint, the server asks the agent to call `live_compact` in cut mode or `memorize` in mask mode, and creates a new checkpoint. An ask the agent ignores doubles the interval; a committed checkpoint resets it to the configured interval.
- `live_compact` summary can reference meta that directly embed in the summary, creating a new checkpoint.
- the summary include `settled`/`next` two part, `settled` will be placed before the new check point so accumulated, `next` will be placed after the checkpoint so won be accumulated.

## Memory Mask
- `live_compact.mode = "mask"` selects memory checkpoints instead of transcript cuts. The opt-in, interval, backoff and complete-ordinary-round boundary are the same; `memorize` and `recall` are always offered.
- the canonical transcript and the provider's KV tape are append-only. A mask never deletes rows, moves token positions or rewrites KV. The summary call and its id-bearing result stay visible, and a block's own source span stays visible until the visible ceiling masks it.
- the harness is the only writer of visibility. Provider pressure and attention may change GPU/host residency, never the view. Masked KV may be offloaded and recalled KV must be restored at its original logical position before the forward that reads it.
- `unmasked_ctx_limit` is a session's own visible ceiling. It starts at the provider's `unmasked_context` (the session's `ctx_limit` of it), lives in server state, and outlives a restart.
- A capacity refusal — the provider explicitly refusing the request for capacity or device memory, and nothing else — halves `unmasked_ctx_limit`, and every refusal halves it. It never drops below the current ordinary tail, which masking cannot remove; a refusal with the view already at that tail ends the turn as a failure. A streak of successful requests raises it one step at a time, and it never passes the provider's `unmasked_context`. A timeout, a dropped connection or an unreadable answer is not a capacity refusal and moves nothing.
- Every refusal that lowers the limit is an eviction: it commits cause `refusal` and advances `view_generation` before the next request, and the retry sends the smaller view rather than the same request again.
- `recall` unmasks original source spans in argument order. Every recalled block moves to the tail of the unmasked queue, so a block just recalled outlives one recalled earlier; a duplicate id still moves it only once. Visibility has one limit, `unmasked_ctx_limit`: the harness masks the earliest entries in the current unmasked set while the provider's measured visible count exceeds it, and returns their ids as `auto_masked`. The current ordinary tail is not evictable. A block the provider has not measured yet is masked by its queue position alone, and the next request's measured count decides whether another must follow; a character estimate never stands in for a measurement.
- every `recall` and automatic displacement commits its cause and advances `view_generation` before the next request; a `memorize` changes no view and advances nothing. A request pins `(upto_index, view_generation)` and every retry sends the same pair and view.
- a mask-capable provider receives the full projected tape and declarative index ranges; physical block ids and tokenization are the provider's. An endpoint that does not declare this capability uses cut mode; silently treating a mask view as an ordinary prompt is forbidden.
- masking reduces attention work and offload reduces resident KV; neither makes the tape's last position smaller. The roster's `context` is the full-tape input+output ceiling and `unmasked_context` is the visible input+output ceiling, falling back to `context` when unstated. In mask mode `ctx_limit` and output-space calculation use the visible ceiling, while live-compact growth counts the tape, which a mask never shrinks. A mask-capable provider reports standard `input_tokens` as the full tape, plus `gongga_unmasked_input_tokens` and `gongga_memory_tokens`; context reporting states visible tokens and tape position separately, and cache ratios use the full tape.

## Goal
a standing instruction a session keeps answering until somebody stops it.
- a session holds at most one goal: `{prompt, state}` with `state` in `running`/`paused`.
- setting a goal writes it, delivers `prompt` as a user turn, and lets the turn run. Whenever that turn ends and the goal is still `running` and the session is idle, the server starts the next one with a goal notice instead of a user line: the prompt is stated once, the notice carries it, and the round repeats until it is paused.
- a goal whose turn failed, or whose turn `interrupt_session` ended, is paused rather than repeated: a failure is the provider's or the harness's to explain before another turn spends the same thing again. `cancel` is not that -- it continues the turn it cut, and the goal that turn serves stays running.
- `paused` is the switch, never a token count, and it is `false` unless a call states it: `set_goal --paused false` continues at once with a fresh turn. A call that says nothing about the switch asks for a running goal.
- a goal is deleted with its session, and `del_session` takes both.

## Dream
when a session turn end, a timer start to count, when step into the dangerous zone that cache is nearing cold, ask the session to decide whether fork a dreamer(organize documentation) or handoff without continue.

when the dreamer turn end, delete the dreamer, if the original session hasn't receive new message since the creation of dreamer, start a new timer to count, when step into the dangerous zone, ask the original session to handoff.

## Mentor
an archive of a session: its transcript, copied row for row by the `handoff` skill, so a
continuation can read back what the copy came from.
- the archive records `mentor_of`: the session it archives. `none` is an ordinary session.
- an archive is told its size and asked for nothing. A Context notice there carries the
  current context and the total, never the handoff request: what it holds *is* the
  transcript, so folding it deletes the archive, and handing it off writes a second copy
  of the same size, born at the same ceiling. It answers what it is asked, and says so
  when it can no longer.

## Monitor
- providers: spawn/notice when a session failed on an llm request (refused, or the
  answer never finished). Reasons are the provider's, the roster's or the key's;
  the session is handed the `providers` skill.
- disk: spawn/notice when free space is under certain threshold.

## UI
- main (vertical)
  - horizontal
    - [session{pin, name (click: toggle show, if show change to true, set sticky session, if false and sticky, del sticky session; a modifier click toggles that one alone, a shift/alt+click (Alt in the Windows Terminal and VS Code, which reserve Shift for text selection) selects the visible rows from the last plain click through this one, one shown set)}] (vertical scroll, tree: a prefix of a name is a group row, a click on its marker folds it away)
      - the pin column (two columns at a row's left, every row's) toggles the row's path
        mark; a click on the name keeps the gesture above. A mark is a path: the marked
        path and every session under it are drawn again in a fixed bottom section below
        a rule (the same tree, cut at the shortest marked paths, never scrolling), and
        the tree above holds no session a marked path covers.
    - [{session(show = true){name, context (in tokens), cached (in n%, latest), tps (latest), ttft (latest), cwd, worktree{merged, changed}, model, thinking_effort, context_limit}(click: set sticky session), events, outline}] (horizontal split):(vertical)
  - [active_quota{[provider, [mouth n%] [week n%] [5h n%] [credit n] [money n¥]] [resets: [mouth MM-DD HH:MM] [week MM-DD HH:MM] [5h MM-DD HH:MM]]} (horizontal, wrapped)]: update each step end. A window's reset instant is shown as `MM-DD HH:MM` in the front-end machine's local zone beside it only when the provider reported a parseable instant with an explicit offset; unstated or unreadable stays unstated.
    - the `k` providers asked most recently, one row each, in that order; the rows are drawn side
      by side and wrap at the window's width. `k` is the client's own number.
    - each endpoint is asked at most once per `quota_interval_secs` (`0` asks every step end);
      in between the row keeps the numbers it last read.
  - last cmd and its cmd_result (non session related)
  - cmd_input: perfix select, auto complete (match candidates in any char position).
    - `/<cmd>`
    - `<pure text>` expand to `/send_message --message "<pure text>"`: need escape.
  - hot-keys reminder

event :=
  | user_message
  | harness_injection
  | assistant_message_item{reasoning | toolcall | output}: streaming.
  | tool_result:
    - channel's output streaming.
  | session related cmd
  | session related cmd result
  | error

events (vertical) :=
  [
    |summary{
      symbol (colored), content (gray),
      |reasoning{beginning (line), ending (line)} (vertical)
      |toolcall{tool_name·[*summary_args]·description·time}: while the tool runs,
        `time` is what it has spent so far, redrawn as it grows; it leaves the row
        when `tool_result`'s own `time` states the one the server measured
      |tool_result{ok, time}
      |harness_injection{beginning (line)}
    } (horizontal, click fold/unfold(show all information), block_size, inner scroll, horizontal_scroll_margin)
    | output: colored markdown
    | user message: symbol (colored), content (white)
    | cmd/cmd_result: symbol (colored), content (gray)
    | error(red)
  ] (vertical scroll),
  streaming: currently stream, block_size, scorll if block_size!=0

- scroll
  - if scrolled from bottom, do not auto scroll, show a go to bottom button.
  - an opened block never hands its scroll to the events: its rules and its `box_edge`
    columns are the events'. scrolling where the pointer is decides, once.

- hot-key
  - Shift+Enter: new line in cmd_input.
  - PageUp/PageDown (Fn+Up/Down): scroll the sticky session.
  - Ctrl+Down: move sticky session to bottom
  - Shift+Delete: delete sticky session.
  - Ctrl+V: paste (text/image).
  - Ctrl+C: copy the selection.
  - Shift+Up/Down: last/next cmd input.
  - Click: select that session alone.
  - Ctrl+Click: toggle that one session's window.
  - Shift/Alt+Click: range-select the visible rows from the last plain click through this one.
  - Ctrl+Q: exit.
  - Ctrl+O: fold/unfold the history outline (`set_render --outline_width`).

### History Outline
- each shown session's window splits its events area horizontally: the events on the
  left, the session's outline in `outline_width` columns on the right; `0` folds it away.
- a node is one turn's final answer: the transcript row of the turn's last assistant
  text row. A turn that ended without one states no node.
- the outline has no title. Its column splits vertically: the scrolling node list in
  turn order above, and -- only while a node is marked -- a fixed key section below (a
  rule, then the key nodes newest first). The key section never scrolls, so a mark stays
  clickable wherever the list is scrolled.
- the node list follows its newest node and obeys the same scroll rules as every other
  scroll view: the wheel over the outline scrolls the outline and never the events, and
  while it is scrolled off its newest node it shows the same go-to-bottom hint; clicking
  the hint pins it to the newest node. The events keep their own scroll and go-to-bottom.
- a click on a node's label jumps the events to that row, the answer at the pane's top;
  a click on its mark column toggles the key mark. Both the node list and the key section
  answer clicks.
- key marks are server state (`outline_marks`, one row per marked transcript row),
  stated by `set_outline_mark` and shared by every client of the server: a mark
  outlives a connection because the row it names is append-only, and every client
  applies a changed mark to the node it holds.
- nodes are server state: the `turn_end` record carries `turn` and `answer_index`, and
  `ls_outline` reads the session's whole outline and its marks. A client asks it for
  the sessions it shows and appends nodes as `turn_end` records arrive.

## Sticky
sticky is a client feature for convinence.
stikcy value will auto fill in missing argument in cmd with corresponding type.
default value only applies if there is no sticky value.
use argument with certain type will set the sticky value with corresponding type.
use struct update type will also update the sticky value with corresponding type.


## Client Cmd
```python
def set_sticky(type: type, value)
def del_sticky(type: type)
RenderConfig := {
  block_size: int = 8, # max line count of non-output block, auto scroll.
  box_edge: int = 2, # columns at each side of an opened block where the wheel scrolls the
  outline_width: int = 24, # columns each shown window gives its history outline; 0 folds it
}
def set_render(config: RenderConfig[..])
def jump_to(session: Session, index: int)
  # place the session's events at a transcript row, the answer at the top of the pane.
ClientSessionConfig := {
  client: bool = default(), # if create in client, defailt true, else false
  show: bool = default(), # if create in client, default true, else false.
}
def set_client_session(config: ClientSessionConfig[..], session: Session)
def connect_server(port: Port, ip: IP = localhost)
def serve(port: Port, home: path = "~/.gongga")
```

## Git Managed Config
auto choose the latest commit at the exact same protocol; a mismatch refuses to start, personal(local) change rebase on official(remote).

## Bundled binary: Remote Runner, Relay...
Bundle or binaries placed in the same directory should:
- Auto detect, validate and install each other with latest compatible protocol.

**Invariant: filesystem-derived state is refreshed only by an explicit `update_xxx` cmd**

## Filesystem Refresh
Nothing the server reads from the filesystem is refreshed by watching, stamp-checking or
polling. Each domain of filesystem-derived state has an `update_xxx` cmd that re-reads it
and republishes what changed:
- the agent calls `update_xxx` after it edits the files of that domain;
- the harness calls the same `update_xxx` internally right after it itself writes them.

`update_skills` re-reads the skill declarations and republishes the command catalog;
`update_ship` fetches and settles the shipped content, then refreshes the skills it
installed. `update_config` re-reads config.toml and installs the tool registry and prompt
templates derived from it; `update_providers` re-reads the roster and keystore;
`update_remotes` re-reads the remotes file; `update_agents` syncs the community checkout
and links its skills. Each republishes only what changed. There is no periodic remote
fetch: content arrives when `update_ship` is called, community content when
`update_agents` is called.
(Amended from "ALL Config File Must Be Live Tracked": live tracking by stamp check is
replaced by the explicit cmd, by the user's verdict.)

## Skill
provider uv python package, API can be called by harness cmd or python import.

searching directory:
- <cwd>/.agents/skills/
- ~/.agents/skills/
- ~/<GONGGA_HOME>/ship/skills/

A session also holds its own imports, the `session` layer: `import_skill` adds a skill
at any path to this session's namespace, `del_skill` removes one. Precedence is
session > project > harness > general; an import shadows an installed name in that
session only. Imports are rows of the session, not files anywhere: nothing is copied,
and the session's delete takes them along.

## Skill: Gongga
do whatever user can do to the server. The shipped `gongga` skill is the agent-facing
reference for native commands, their tool / CLI / Python doors, and mode boundaries.

## Skill: Subagent
- create a new session under caller session's name.
- subscribe new session's turn end event, with the command that sends the news back to
  the caller (`send_message` to `$GONGGA_SESSION`); a match runs nothing else.
- send_message to new session.
- optionaly wait.

## Skill: Evolve
restart server should still keep its lifetime unchange, e.g. tui spawned server's lifetime bound to tui.

## Skill: Polity
agents play certain roles to keep context focus.

roles:
- justice (pro/sota): talk to the user, record user's requirements.
  - judge if plan is conform to the spec and approve to implment.
  - judge if report is conform to the spec and approve.
  - judge if proposal is in spirit of the spec and send to user for approval.
- premier (flash):
  - orchestrate subagents (flash, pro for hard) to implement the plan.
  - review the implementation
  - present implementation report to justice.
- advisor (sota): plan, proposal
  - present plan for implementation to the justice.
  - present proposal of changes to the spec.

record:
- requirement{proposals, plans, reports, solved}
- proposal{example, expected, actual, actual_spec, expected_spec}
- plan
- report
- judgement over proposal/plan/report{spec violation: none | premise | direct}
- spec amendment{ref proposal, ref judgement}
