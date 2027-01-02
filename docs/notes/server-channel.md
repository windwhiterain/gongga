# `crates/server/src/tools/channel.rs`, `crates/server/src/relay.rs`

## A channel is a program, and a directory

`SPEC.md`'s `exec` starts a program with `bin`, and speaks to it again by `id`. Both
are the same thing: a **channel** — a child process, the two streams it writes, and the bytes of
them nobody has read yet.

Its path is a name in this server's namespace, not a place on disk (`SPEC`'s
`id: path`, and the decision that the files are internal). On disk one channel is a
directory under `<home>/channels/ch-<opaque>/`:

| file | who writes | what it is |
| --- | --- | --- |
| `cmd` | the server, once | the words the program was started with |
| `out` | the relay | its stdout, and its stderr too unless `cmd` says the streams are split; append-only |
| `err` | the relay | its stderr alone, when `cmd` says the streams are split; append-only |
| `status` | the relay | pid, start, exit, end; written in place — a torn read parses as nothing, and the next look reads again |
| `in` | the server | commands: `input <base64>` or `kill` |

A row whose `session` is `NULL` is the harness's own. It is absent from the doors
that ask by session (`ls_channel`, `del_session`) and present in every door that asks
by process (`mark_keep_alive`, `stop_every`, `adopt`, `adopt_kept`). Its end is a log
line, because there is no session to queue a notice for.

A channel *here* starts in a directory this machine has, whatever the session's own
answer was: `Channels::start` passes the session's directory through
`tools::standing_dir`, so a session whose directory is on a peer, or is gone, still gets a
channel -- in this server's own directory. A channel on a peer keeps the path as that
machine spelled it; only that machine can say whether it exists. And because `exec` falls
back to the session's directory, `exec` refuses an unusable one *itself*, by name, before
anything is started: a directory is never reported as a program that could not run.

Both `exec` and `new_channel` resolve a relative `cwd` against the session's directory
before either validation or launch. The relay starts under `<home>/channels`, so writing
a relative path unchanged would place it against that directory instead. A relative
path on the session's peer is joined in the peer's spelling, never with the Windows
host's separator.

Whose process it is depends on the session's mode: `all`, the default, starts the
program as this server's own process, and what it may not do is a shape
`tools::destructive` refuses; `read` starts the relay normally but asks it for the
Windows restricted-token launcher. The relay alone writes the channel directory; the
program runs at Low integrity with write accesses restricted. A channel on a peer runs as
the connecting SSH user, and the mode's token jail does not follow the link (see
`docs/notes/server-explore.md`). See `docs/notes/server-exec.md`.

### The name is not the path

The name is not the path because a live program's files cannot be moved: a Windows
move of a directory whose file is open is refused. Measured on this machine with a
junction standing in for the name — the link could be created and removed while the
target's file was held open, and the target itself could not be moved. Since the
name is only ever a namespace key, nothing has to move.

## The relay is what makes a channel outlive the server

A pipe belongs to the process tree that made it: when the server dies, its end of the
child's stdin is gone and no later process can re-open it. So the child is not the
server's — it is a **relay**'s (`gongga-server --relay <dir>`), started detached, and
the relay is what the server talks to through two files. The server may die and come
back: `out` keeps growing, `status` says what became of the program, and `in` is still
appendable.

That is why `--relay` is answered before clap and before the watchdog: a supervised
relay would be started again the moment its program ends.

## The pair is a protocol, not a build

`cmd` and `status` are a contract between the relay that writes them and the server that
reads them, and that contract's version is `relay::PROTOCOL`, declared beside the two
structs it is about. The server names its own on the command line (`--protocol <n>`), and
a relay of another one refuses with exit 3, naming both numbers. `--build` rides along
for the refusal's words alone: SPEC's rule for programs that travel together is the
latest *compatible protocol*, so two commits that left `Words` and `Status` untouched are
one pair. A check on the commit instead (the guard as first written, 2026-11-11) refused
every rebuild, and since a copy it could not replace was reused in silence, a home ended
up with channels that all died on `exit 3` with nothing but a line in each `relay.log`.

A channel table is constructed before the server/relay install is joined, so it keeps
the home and resolves `relay_for_channel` on the first launch rather than during
construction. The installer still finishes before the port binds; lazy resolution only
keeps two writers from racing for the same relay name while the catalog is built.

A relay of another protocol is therefore not the end of a start. The server asks
`refresh_relay` for the copy beside itself (a build tree, or a bundle's `payload/<stamp>`),
places that in the home's `bin`, and tries once more. When there is nothing to update from
— a server running from `bin` has only the copy it is looking at — the start fails at once
with the relay's own words instead of waiting out `START_DEADLINE`, and a copy pinned by a
relay that is still holding a channel (Windows will not replace a running image) is the
same answer. `scripts/channel_pair_selftest.sh` is the proof of all four: same protocol and
another build, no protocol named at all, a copy that gets replaced, and a copy that cannot.

The `.run` of a relay is a loop of two questions — are there new commands in `in`, and
has the child ended — every 50 ms. The poll is the floor on a write's round trip, and
a `kill` also waits for one.

## The relay pumps the streams; it does not hand the child a file

Both streams are pipes the relay reads, and it appends what it reads to `out`. The
first design handed the child an inherited file handle for stdout and stderr, and
Git's bash on this machine — the program an agent runs most — then said nothing at
all: its status came back (a command that ended with `exit 3` answered 3), and `out`
stayed at zero bytes. `cmd.exe` writing to the same handle worked, and the same bash
writing to a file opened by another parent worked, so the handle was sound and the
program was not. Pumping through a pipe is also what interleaving wants: two streams
of one program in one file, in the order they arrived.

One program is started the other way. When a program's protocol lives on stdout, a
line of logging between two frames is a frame nobody can parse, so its `cmd` says
`split_streams` and the relay keeps its stderr in `err`. That word, and the `close` verb
of `in` below, are why `relay::PROTOCOL` is 3: a relay of 1 reads neither and merges the
streams, and one of 2 logs `close` as no command and drops it, so a non-persistent
channel there would never see its input end. Either refuses the pair instead
(`--protocol`, above).

## What an `exec` reads

`out` is a file, so "what did this print" and "what have I not read" are two different
questions: a reader may `tail -f` it, and that is not this server's cursor. The cursor
is the server's own, per session, and taking the window is what advances it — so a
finished channel's notice and an `exec` never hand the same bytes over twice.

`until` is the marker a reply ends at: the window is cut there and the marker is not
returned, because `matched` is the answer to "was it there". A call that names none takes
the name's own (`[channel.<name>]`), and the one `bash` has is `{{sentinel}}` -- the text
this server writes into the command line, `echo __gongga-...__$?`.

That value is sticky per channel (`channels.until_sentinel`): the write that makes one
remembers it, so an `exec` that writes nothing still knows where the last reply ends and
`matched` can answer for it. Generated per write and thrown away, as it was before the
column, a read-only `exec` had no marker at all -- so it could only ever answer at its
`wait`, which is the shape a model then learns to live with: every read costs the whole
ceiling.

`time` is the age of the input, never what the call cost: an `exec` that writes measures
from that write, and one that only reads from the channel's last write (the program's
start, before any) -- so a channel that has been alive for an hour answers a fresh
command with the milliseconds since its command, and a poll of it would answer with the
hour. The row records `wrote_at` beside the cursor for that.

`waited` is what *this call* spent, and it is the number a reader asking "how long did I
wait" wants: from the moment the call speaks to the channel to the answer, whether the
marker matched, the program ended or the wait ran out. A poll of an hour-old channel
states both, and only one of them is about the poll: a `wait: 1000` that found nothing
answers `time: 3600.000s` beside `waited: 1.000s`.

## A channel is persistent only when it says so

`persistent` is startup state. A new channel defaults to false; command exit or
its first successful `until` match ends the program and removes the row. Starting it
with `persistent = true` keeps it after either event, and every later call inherits the
stored value. The flag is not read again on a later `exec` or `input_channel`.

Command exit and a match end a non-persistent channel. A wait that runs out, a
cancellation, or an arriving message returns the output seen so far and leaves the
channel exactly where it was, so the next call can continue it. Ending a non-persistent
channel stops its relay and process tree rather than waiting for background descendants
to release inherited streams.

Channels that predate this rule were persistent under the old contract. The 23-to-24
migrator marks those existing rows persistent, while the schema default for every new
row is false.

A session's tool head is append-only. A session stamped before protocol 41 keeps the
schema it was sent; start a new session to offer the new `persistent` argument.

## A non-persistent channel is one write (`close`, `channels.input_closed`)

A non-persistent channel takes one write, so its stdin ends with it. The call that writes
`input` appends `close` to the same `in` batch as the write, and the relay ends the
program's stdin without ending the program (`relay.rs`). A program that reads its whole
program from stdin — `python -`, `bash -s`, `pwsh -File -` — therefore runs and exits
instead of waiting for an EOF no call would ever send. Measured before this: two
`python -` channels sat in `read(0)` for eighteen minutes, printed nothing, and were ended
only by a `cancel`.

A channel started with no write keeps its stream open: a start is not a write, and a call
that reads or waits on it must not end another call's channel. Its first write is what
ends the stream, so a program that reads its program from stdin is handed exactly the one
write that filled it.

`channels.input_closed` is the record: written once, never cleared, because a relay has no
stdin to reopen and `Program::write_stdin` would drop a later write without a word. A call
that carries `input` for such a row is refused with a sentence naming the rule.

The other side of the rule is the cost: a wait that ran out no longer leaves a channel a
later call can still write to. A channel that takes more than one write is started with
`persistent = true`, whose stream stays open for every later `input`.

`close` is why `relay::PROTOCOL` is 3: see above.

## A detached channel is never the server's (`detached`)

`detached` is the channel's own startup property beside `persistent`: what `exec`
(`detached = true`) or `new_channel --detached` states when it starts, and a later call
keeps the value it was started with. It governs the channel's relation to this server,
not its program's exit: a detached channel is not this server's to stop.

- **No job object.** On Windows a relay is put under an armed job (`KILL_ON_JOB_CLOSE`)
  so the server's death takes it; a detached channel's relay is spawned unarmed
  (`Arming::Never`), so a signal, a window leaving or a killed server cannot reach it.
  On every platform `stop_every` skips the row, with the rows a handover kept: `cancel`
  ends every channel that is neither `keep_alive` nor `detached`.
- **The flag stays.** `adopt_kept` takes over the rows a `cancel --keep_alive` kept and
  clears `keep_alive` once their relay is re-armed; a detached row is never in that
  list (`kept_channels` excludes it) and `detached` is never cleared. It needs no arm:
  its relay was never the server's to hold.
- **Still the harness's.** The row is what it always was: `ls_channel` lists it,
  `exec` and `input_channel` read and write it, the watcher notices its end for a wait
  flag, `adopt` notices and reaps one that ended while no server ran, and `del_channel`
  (or `del_session`, which ends the channels its session started) still sends `kill`
  and removes the row. A non-persistent detached channel still ends on command exit or
  a successful `until` match, as any other channel does.
- **The flag is renamed, not reused.** The handover flag `cancel --keep_alive` writes
  is `keep_alive`; `detached` is the channel's own. `25-to-26.py` renames the old
  column (which only ever meant the handover) and adds `detached`.

## A call streams what it waits on

SPEC's UI draws a `tool_result` as the channel's output streaming, so a waiting `exec`
publishes the window's growth while it waits, not only the answer at the end. `talk`
takes an optional `Tail` -- the call's `tool_answer` sink and its `call_id` -- and `exec`
builds it from `ToolContext::events`; the `input_channel` server cmd has no call to
stream into and passes none.

The stream is a **view, never a read**: publishing a chunk moves no cursor, so the
window the call answers with is the one it would have answered without a watcher. Each
poll shows the newly-arrived whole lines (`sayable`), holding back a partial line and a
line break that ends the window -- a split marker is never drawn, and the cut at the
marker cannot retract what was already shown. `Tail` counts characters against the
call's one `max_output` budget; zero leaves the stream uncapped, and an exhausted budget
publishes no more chunks. When the call answers, the remainder (its last, partial line)
goes out before the verdict only while budget remains. A call whose stop, arriving
message, or wait clock ends the wait answers with the whole lines it already streamed
and advances the cursor past them; the model therefore receives the same bytes the
window saw. Such a call also leaves the wait flag -- whichever of the three stopped it --
so the watcher later delivers only the unread remainder.

The agent's forwarder counts what it published. An uncapped verdict carries no body,
so the stream is the one displayed result. A capped verdict carries the spill notice
instead, and the client replaces the streamed block with that notice; the complete
output is already on disk. Neither path appends a second copy.

## `[channel.<name>]`: what a name is

One section per program `exec` knows, keyed by the program's name (a path is read by its
stem), and nothing there is about a tool:

```toml
[channel.bash]
spawn = ["--norc", "--noprofile"]
write = "{{input}}\necho {{sentinel}}$?\n"
until = "{{sentinel}}"
```

`pwsh` is an alias of `powershell`, so both names share one row. An interactive program
is framed by a sentinel this server wrote with the input, never by the prompt it draws:
`PS ` and `>>> ` are printed when the interpreter starts, before it has read the line a
call wrote, so a prompt taken for the reply answers the first call with the banner and
ends the channel before the code ran.

```toml
[channel.powershell]
spawn = ["-NoLogo", "-NoProfile"]
write = "{{input}}\nWrite-Output \"{{sentinel}}\"\n"
until = "{{sentinel}}"
alias = ["pwsh"]
```

`alias` gives other program names the same row. `python3` is an alias of `python`, whose
blank line is what closes a block the input left open:

```toml
[channel.python]
spawn = ["-u", "-i"]
write = "{{input}}\n\nprint(\"{{sentinel}}\")\n"
until = "{{sentinel}}"
alias = ["python3"]
```

Explicit `[channel.<name>]` rows and aliases cannot collide. A config that gives
one alias name to two rows, or aliases a name that already has an explicit row, is
refused.

## What `exec` advertises

Every `exec` row's `bin` schema publishes the configured channel names as `examples`,
including aliases, and repeats them in its description. The examples are suggestions,
not a closed set: `bin` still accepts any program name or path.

The same schema explains the persistent-shell contract: start an interactive configured
channel with `persistent = true`, then call `exec` again with the same `id` and `input`,
omitting `bin`. The process, working directory and environment persist until `del_channel`
or the server ends the channel. Without `persistent = true`, the first successful marker
match ends it.

`spawn` is what the program starts with when a call gives no words of its own;
`write` and `until` are the framing, and `exit_from_marker` says the marker's tail
carries the status. The marker rides on a line of its own, never glued after the input
with a `;`: an input that is empty, ends with a newline, or ends with an operator is
still one script bash accepts, and a glue would turn each of those into a line bash
refuses -- measured 2026-12-03, when every empty-input read of a session's channels
came back as `syntax error near unexpected token ';'`. The table is named for the noun
it describes, not for a category
of helper: an earlier draft called it `util`, which said nothing about what it held.

A name the table does not mention is raw: started with the call's own words, framed by
whatever `until` the call states, and by no marker when it states none. `bash` is not raw:
its sentinel is the table's, and the model never carries it.

## The `gongga_cli` route

`exec` translates `bin = "gongga_cli"` before it starts a channel. The route runs the
home's `skills/gongga/gongga_cli.py` with `uv run --project <home>/ship/skills/gongga python`,
prefixes the call's `args`
with that script, and supplies the server's key for the client. It is a real channel:
`wait` belongs to `exec`, the command keeps running when that wait ends, and a later
call reads the same `id`.

The route is server-local. A session whose workspace is on a peer still addresses this
server's command layer, so the channel starts beside this home and ignores the call's
`cwd`. The command itself reads the caller's session and uses that session's own space.
The route follows the same persistence rule as any other channel: its first successful
marker match ends it unless it was started with `persistent = true`.

## The `ptc` channel

`exec` recognises `bin = "gongga-ptc"` / `gongga-ptc.cmd` (any directory, `.cmd`/`.exe`
stripped, case-insensitive) by its stem. A new channel is the chosen device's built skill
environment's interpreter run as `-u -m gongga_repl`
(`tools::skill_env::ptc_kernel`), with the set root's environment, and `cwd` settles the
machine and the starting directory exactly as for any other channel -- `run_code` passes
the call's `cwd` through. `Channels::start` takes an optional `program` for this: the row
keeps `bin` as the name later calls speak by and the grammar is still `[channel.ptc]`'s,
while the process that starts is another file. An existing channel is spoken to by its
`id`, whatever program its row holds.

## A channel on a peer

`new --remote <name>` starts the program on that machine, and the channel means there what
it means here: a directory, a relay that outlives this server, and two files this process
talks to. Three things differ, and each has one reason.

**The peer chooses the directory.** Only the peer knows which home it has -- `GONGGA_HOME`
there, else `~/.gongga` -- so `Op::Relay` carries no path and answers one, the way `open`
answers the directory it accepted. The client stores that spelling and hands it back for
every read and append; it never builds a peer path of its own. The peer writes `cmd` and an
empty `in` before it starts the relay, so no write races the relay's first look, and the
words travel inside the relay request rather than as a file this side names.

**The program runs with the peer's environment.** This machine's `PATH`, `GONGGA_HOME` and
`GONGGA_CLI` name paths the peer does not have, so a channel there is started with no
environment of ours -- the same rule a remote shell already follows. `Channels::start` no
longer clears an environment itself: the caller that knows which machine it starts on
passes the one that machine owns (`exec` passes nothing for an ordinary program on a
peer, and the PTC kernel's set-root environment on either machine).

**The connection is the server's, one per peer name.** A channel is read on every look, so
the runner is kept; a connection that has ended is not reused, because a peer that was
restarted must not answer with the silence of the run before it. It is not a session's
connection: the channel outlives the session's shells either way.

Everything else is the same three files: `out` from the row's cursor, `status` whole, `in`
appended. Their shape is part of the remote protocol, for the same reason the frames are:
the peer's relay writes them and this side reads them, so a build that changes the layout
raises `PROTOCOL` instead of pairing with a peer that keeps the old one. A relay started by a peer's runner leaves every job this connection is in, so a
`cancel`, an ssh that drops and a server that restarts all leave the channel running --
which is what `scripts/channel_remote_selftest.sh` proves by killing the server and asking
the same channel again.

## A call never dials

A channel on a peer is two things in that order: a row, and then a program. The row is
written by the call (`Channels::begin`, `begin_channel`: the name taken, `dir` empty, pid
0) and the start is spawned behind it, so what a start needs from the peer -- the dial,
the directory, the relay, the pid -- is never something a call waits for. `talk` is the
wait, so the start is the first thing a wait waits on, and it reads it from the row like
any other silence: inside the caller's own `wait`, and answered as "still starting" when
that runs out. Every other reader -- `ls_channel`, `reap`, `del_channel`, a stop, the
watcher -- reads through `place`, which uses a connection that is already up and never
dials one.

Measured, before this: a peer's ssh dropped mid-turn and the server's per-machine dial
mutex was never released, because the greeting it waited for was inside the lock and
nothing bounded that wait. Four turns sat in `tool start` with no `tool end` for forty
minutes, `new_channel` for the same peer ran out the command layer's own 120 s, and the
watcher -- which dialled too, through `place` -- stopped noticing every other channel with
it. SPEC's `interrupt` cannot end such a turn: it does not break a tool call. So the
invariant is not that a stuck wait gets interrupted; it is that a tool's every await has
a clock.

The dial is shared, not locked. `Dial` is one per peer: the start that finds none running
leads it, and a start that finds one joins its outcome instead of queueing on a mutex, so
a peer that never answers costs its own start and no other. The entry goes when the dial
ends, and the next start dials for itself.

A start that fails is the network's failure and is stored as such (`start_error`), never as
an exit status: a program that never ran has no status to give, and a caller told one would
read the peer's silence as the program's own failure. SPEC's `Result.exit` stays `null`.
Whoever reads it first says it -- the call inside the start window as an error naming the
machine, the watcher for a call whose wait ran out first -- and the row goes with the
answer, so the name is free again. A start that is cancelled, or whose row went while it
was in flight, ends what it started on the peer rather than leaving it for nobody.

## Who reads what

`exec` is a row of `[tool.*]`, like every other tool, and it is `tunneled = false`: a
channel already is what `background` used to mean, and `wait` is the call's own clock
(`0` is no wait, absent is this server's default).

`new_channel`, `input_channel`, `rename_channel`, `ls_channel` and `del_channel` are
commands, not tools: a program started, one line written, one column renamed, a list,
and `kill` in a channel's `in`. They are the command layer's door to the same thing the
`exec` tool is a model's door to, which is what makes a `GONGGA_CLI` channel
and a subscription able to do what a call does. `del_session` ends the channels its
session started, so a name is never left pointing at a dead directory.

The watcher is what turns a wait into a notice, and it speaks only for a channel
somebody is waiting on. `exec` sets the channel's wait flag -- the marker the call
has to see, `""` for the end alone -- and the watcher looks at nothing else. Two things
answer it: the program ending, or the marker appearing in what it printed. The flag is
the claim: whoever clears it is the one that tells. A call clears it when its own answer
is what delivered the event, and the watcher skips a channel a call is inside. SPEC gives
the flag to every wait that stopped without its answer -- the clock running out, a
message arriving, a `cancel` -- because none of the three ends the channel: the call said
what it had seen, the program runs on, and the rest of the window is still owed. `wait: 0`
is no wait at all and leaves it clear, and so does a call its own answer satisfied, which
took the window with it. What keeps a flag from telling the same window twice is the
cursor: a stopped wait moves it past every whole line it streamed, and the notice reads
from there.

Before all three left the flag, only the clock did. A wait cut by a message or a `cancel`
cleared it and left nothing, so the channel ran on with no speaker at all: the program's
end reaped no row, `ls_channel` kept listing a channel nobody would answer for, and what
the program printed after the cut was never read -- on this machine, thirty rows, one
session holding eleven. The cut is the common case now: a queued inbox message ends a
tool's wait at once (`docs/notes/server-tools-mod.md`), so more channels lose their call
early than run out of clock.

That is also the end of a double notice: one end told twice, once as a result and once
as a notice. Measured on this machine before the change -- four calls in a row returned
`exit: 0` in their own answer and each was announced again a step later. What arbitrates
it was a column update (`ended_at`, "only if not already moved"), and it answered
`Ok(())` whether or not it had moved the row, so the `is_err()` guarding the notice never
fired. The arbiter is the DELETE now (`claim_channel_end`), which says how many rows it
removed, so one end is one speaker.

It is a task on the server's shutdown token, so a `cancel` announces nothing it just
ended: each pass reads `status` and the new bytes of every channel carrying a flag, and
queues an `inject` row marked `notice: "channel"` -- the same door a finished background
job uses. The flag lives in the channel's row (`wait_marker`), so an offer to notice
survives a restart, and it is also what the row means: this session asked to be told,
so the end is news it owes a turn for.

An end nobody waited for is the other row. SPEC still wants it stored ("killing channel /
failed to adopt channel will produce channel end notice"), and the row carries `queued`,
which `owes_a_turn` reads as "the next turn that runs, never a reason to start one".
Without it, closing a server ends every channel a session's last turn left behind, and
the next start wakes that session for each one -- turns nobody asked for, about work
that had already been read.

The notice **is** the answer: the same `Result` an `exec` returns, built by
`Outcome::result` with the same cap, and it takes the window with it -- a notice that
carried the bytes and left the cursor where it was would be the way to hand the same
window over twice. The row is stored as `inject`, so the reader draws it as the harness
talking while the model still reads a user turn.

One thing the `Result` cannot say on its own: this is the *rest* of a call that had
already stopped waiting, not a fresh answer. `exit: null` marked the call's own half, so
the notice says it in words, appended inside `output` the way the cancelled end does --
`[a call's wait ran out before this arrived; this is the rest of that call's answer]` --
and SPEC's `Result` keeps its shape. Measured on this machine: a call with no `wait`
answered after 4 s with `exit: null` and the whole lines it had already streamed; the
unread tail arrived as one notice when the program ended. A reader that took the first
half as the whole answer reported a command's echoes as missing.

## An end is the row's end

A channel is the program, so the program's end is what removes its row -- and with the
row goes the name: the next `exec` under it starts a program instead of answering a
corpse with the window it printed before it died. Three places see an end and all three
finish it the same way, by removing the row: a call inside the channel (`answer`, when
the relay's `status` says the program is gone), the watcher (a channel carrying a flag),
and `Channels::reap` -- which `adopt` runs over every row at start, and `exec` runs over
one row when a call asks to start a program under a name that is already taken.

So `ended_at` and `exit` are not a state a channel can be in, and the columns that held
them are gone (`migrate` sweeps the rows an older build left, then drops them). What an
end still owes is the notice: the last thing that channel will say, and the only copy of
its final window. That is why every removal reads first -- `reap` and the watcher take
the bytes, then claim the end with the DELETE, which is the only speaker.

## Still owed: the eighteen go

SPEC's tool surface is `exec` and `wait`; a skill is run by a call that states `skill` and
never by a tool, which is why nothing here carries a skill index. Everything the
channel replaced is still here as a row marked `offered = false` **and** as a helper the
command layer or a subscription still reaches: about 5200 lines across
`tools/bash.rs`, `tools/python.rs`, `tools/interpreter.rs`, `tools/detached.rs`,
`tools/exec*.rs`, `tools/python_remote.rs`, `remote/shell.rs`, `remote/shell_set.rs`.
No name means two things any more: the channel commands are `*_channel`, so a tool
`del_job` (background jobs) and a command `del_channel` are read without a choice to
make. What is left is the tools themselves, which no `[tool.*]` row offers and only a
leftover helper still reaches.

Delete in this order, one slice at a time, each slice building and passing
`channel_selftest.sh`, `channel_remote_selftest.sh` and `tool_selftest.sh`:

1. **Their promises in prose.** The notice texts that name `check_job`/`check_bash`
   as the reader of what a program printed (`bash`'s and `python`'s summaries, the
   finished-job notice) belong to the tools and go with the slice that removes them.
2. **Runners.** `tools/bash.rs`, `tools/exec.rs`, `tools/exec_remote.rs` and the
   `[tool.bash]`/`[tool.remote_bash]`/`[tool.exec]`/`[tool.remote_exec]` rows: a shell
   is a channel now, so a session's `bash` tool is `new bash`.
3. **Interpreters.** `tools/python.rs`, `tools/interpreter.rs`,
   `tools/python_remote.rs`, `remote/shell*.rs` and their rows. Subscriptions already
   run in a channel; the interpreter's REPL semantics are what a `python` channel gives.
4. **Detached processes.** The `background` and `timeout_ms` arguments and the job
   row behind them are gone: a channel is what outlives a turn, and `exec`'s `wait`
   is how long a call stays to listen.

## Deleted so far

**`exec`/`remote_exec`**, and the carrier behind them: `tools/exec.rs`,
`tools/exec_remote.rs`, `tunnel::run_own_program` with its `Running` guard,
`tunnel::promote_child`, `words::Own`/`spawn_own`, `Store::job_of_call`,
`ToolContext::endpoint` and the `CANCEL_LETS_GO` flag nothing read any more. Their two
rows went with them, and `scripts/job_selftest.sh` retired too: it tested "a call's own
program becomes a job", which is what a channel is for now. The job row that
answered a `background` call went with them.

What stays: `read_file`, `write_file`, `replace` (a model has no other door to a file),
`list_paths`, and every command in `commands.rs` that the channel world added.
`Shells::names`, `ToolContext::peek` and the job view are used by live paths today; the
slice that removes their last caller removes them.

## Adopting what a stop kept (`Channels::adopt`, `Channels::adopt_kept`, `Channels::stop_every`)

`cancel --keep_alive` marks every row `keep_alive` and says the next start adopts them.
A channel is not a process the server owns -- it is a program a relay keeps,
read and written through its files -- so "adopted" is not a step taken at start: it is
the relay's watcher speaking for a row that is still live. What a start can say is the
other half: which of those rows are not. `adopt` reads each row's status, and one that
has ended is told to its session as a channel end notice -- what it printed, and the exit
it ended with -- and then removed (`Channels::reap`). The notice goes before the turns
that would read it, which is why `run` adopts before it resumes anything.

**The flag is a state, not the stop's argument.** `keep_alive` is a column, so it
outlives the stop that wrote it: a later stop that asked for nothing spares those rows
too. That is the whole fix -- before it, `keep_alive` was read once and forgotten, so
any default `cancel` after the handover ended what the handover had kept (a window
leaving, a second evolve). `stop_every` skips a row carrying `keep_alive` or `detached`.

**Adoption needs the relay's own id.** The row's `pid` is the *program's*, read from the
relay's `status`, so a successor holding only that can see the program is gone but cannot
find the relay to take over. `relay_pid` and `relay_started_at` are written at start, and
`adopt_kept` verifies the process still matches before it arms a job -- an arm kills on
close, so a recycled pid would make this server's death somebody else's. A row with no
relay id (a remote channel, whose relay the peer started and this side holds no handle
for) is left marked: adopting it is nothing this side can do.

`stop_every` is the same debt on the way out. A default `cancel` ends every channel it
does not spare, and with its row gone the relay's watcher can never see it end -- so the
kill is the only voice left, and it has to say so: the end notice carries what the channel
had printed until then. SPEC names this pair as one rule ("killing channel / failed to
adopt channel will produce channel end notice"); the two functions are where it lands.

Both functions take the row's wait flag before they speak, and hand it on as
`ChannelEnd::waited`. That is the whole difference between the two rows: a call was
waiting for this end, so it owes the session a turn, or nobody was, so the notice is
queued. Neither is ever dropped -- the bytes and the exit are the last thing that
channel will say, and a session that reads them a turn later has lost nothing.

A stop is bounded. The kill and notice above assume the channel answers, but a
peer can go silent, and a stop that waits for it holds the port and home open --
the window is gone and no new server can start. `stop_every` therefore shares one
deadline across all rows, this home's `[remote] answer_timeout`, and a row that
misses it is left for the next start's `adopt` rather than blocking the exit. The
notice keeps its promise for every channel that did answer; a silent one owes no
bytes, and its row is still there for the successor to say what it ended with.
