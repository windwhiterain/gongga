# `crates/server/src/tools/skill.rs`

## module doc

One skill, run: the function the Python package it is publishes, or the one refusal
naming what the directory would have to become. There is no `skill` tool and no `skill` command -- SPEC's `## Tool`
gives every call a `skill` field and `## Python Cmd` gives the namespace `ls_skill`; this module is what
a skill call runs. The table `ls_skill` prints is the same walk, for the reason that
matters to a reader: a row's `name` is what a call's `skill` takes, so a skill one lists is
a skill the other runs.

## Two shapes, one door

A skill is a directory holding a `SKILL.md`, and what else is in it decides whether the
model can call it. `Skills::run` is the one place that decides:

| shape | what makes one | what a skill call does |
| --- | --- | --- |
| **body** | only a `SKILL.md` | refuses: a body is prose, and prose is read |
| **package** | an `__init__.py` in that directory | runs it: the home's `gongga_skill.py` imports it and calls the function the call names, with its keyword arguments |

The refusal is one sentence for both, and it is not about a file being missing: a skill runs
only as a Python call, so it says what makes one -- a directory holding `__init__.py`, whose
public functions are the names a skill call takes -- and where an implementation that is not
Python goes (inside one of those functions). That is the change a model can make; a sentence
that offered a shell door would name a command this harness no longer has.

There is no third shape and no second door. `metadata.entry` is not read on any path, here or
in `crates/skill`: the command line stopped running entries too, because `gongga-cli` passes
server commands and a skill is reached by a call that states `skill` alone.

## The call

A skill call is SPEC's `Cmd := {name, args, skill}`: `name` is the function the package
publishes, `skill` names the package, and `args` carries the function's keyword arguments
plus the shared optional `session`. The server resolves `session` through `session_of`,
removes it, and only then binds the function's own parameters. `description` and
`max_output` are the universal arguments of a tool call and never reach a command. What
the skill receives is one JSON line on stdin,
`{"skill": ..., "function": ..., "args": ...}` -- nothing a caller wrote is on a command
line at all.

An `args` list is refused, naming the shape: a function's arguments are keyword arguments,
and a call has a shape rather than a position. `tools::skill` spells one word,
the contract, and never an argv.

A bare word is the whole call, and a string starting with `{` is an object, because an
operator's line spells `cmd` as text.

## What it answers

What the skill printed, and `ok` is `code == 0` -- the skill's answer *is* the call's
answer, unparsed. A **successful** call answers with the document the skill printed and
nothing else: appending `[exit status 0]` would make one JSON document into two, and a
caller that parses the answer would fail for a reason that has nothing to do with the
skill. A non-zero code is not an answer, so it carries `[exit status N]` after the text.
Re-encoding the text (into JSON, into rows) would be a second copy of a contract every
one of these scripts already keeps, and `jq`-ability is why they print what they print.
A tool call's answer is capped at the call layer: over `max_output` the text is spilled
to a file and the answer names it. A command's answer is not capped.

A package's return value is rendered by `gongga_skill.py`: `None` prints nothing, a
string prints as it is, an `int` is an exit code, anything else prints as JSON.

## Async functions

A published function may be `async def`. Its answer is the awaited one, never a coroutine
object: `gongga_skill.run` drives a coroutine function to completion with `asyncio.run`,
so the process form answers what the function answered. Which functions are async is
stated in the two documents a publisher writes, from the same `inspect` reading: the
manifest answers an `async` member (the function names that are coroutine functions), and
`schema.json` marks each such function `"async": true`. The server refuses a call whose
schema marks the function async (`commands::skill_command`) on any machine -- a command
answers now, and a channel's wait is the one thing that may hold an async call. A local
refusal names `exec`'s `bin="gongga_cli"` door; a peer skill has no channel whose wait
could hold it, so it is refused with that reason rather than driven one-shot on the
peer. The CLI that channel runs (`gongga_cli.py`) resolves the name with `ls_skill` --
the same walk, asked rather than repeated -- runs an async function in its own process
and exits with its answer; a sync function it forwards to the server unchanged, so the
two doors stay one contract. A
schema that says nothing about a function (or a stale one) degrades to the runner's
asyncio drive, bounded by the skill runner's own clock: never a wrong refusal, never a
coroutine object handed to a caller.

The kill half is the channel's: the CLI process is the program the channel holds, so
`del_channel` and a session's end stop the wait by stopping that process, and nothing
server-side was ever running to clean up. A skill that starts work meant to survive its
caller writes it to disk under its own name, the way any channel program's child must.

## Where it runs

A skill runs on the machine its package path names. A local package (harness, general,
local project or local import) runs on this machine in the session's directory as this
machine spells it; a package whose path names a peer -- a project skill on the
session's own peer, or a session import at a `remote://` path -- runs on that peer,
never here; an unknown peer is refused by `space_for`.

Every call runs in the session's **skill set** (`tools::skill_env`): one directory per
session on each device a call needs -- `<home>/skill-set/<key>` here,
`<peer home>/.gongga/skill-set/<key>` on a peer -- holding a copy of the content's
runtime (`gongga/`, `ptc/`), a copy of every package skill the session can open, and a
manifest (`.gongga-skill-set.json`) of what was copied. One uv environment is built
from that set by `gongga_ptc_env.py` (generations under the device root, selected by
`.ptc-environment.json`), and that same environment serves a skill call and a PTC
kernel: the skill runs in its interpreter with the contract at `<set
root>/gongga/gongga_skill.py`, and `GONGGA_PTC_SKILLS` names the set root to the
kernel. The set is built lazily, on the first call that needs it on that device, and
cached; a changed runtime file or marker (`pyproject.toml`, `uv.lock`) is a new
environment generation. See `docs/notes/server-skill-env.md`.

The package always runs from its own directory (`skill::request_at`), so an edit to it
is live for the next call; the set root's copy is what the uv environment installs
editable and what the PTC kernel imports. A local call keeps this machine's community
Python packages on `PYTHONPATH`, as it always has.

For a peer package the server keeps the peer's own path spelling, never a local
`PathBuf`, reads its `schema.json`, `__init__.py` and `pyproject.toml` through the
configured `Space`, and copies its tree to the peer through that space. The peer's
`uv` is the runner's (on its PATH or the standalone release in
`<peer home>/.gongga/bin/uv(.exe)`), `GONGGA_UV` names it to the content script, and
the runner puts its directory first on every child's PATH. The request is the same
one JSON line on stdin. The child receives the peer's ordinary environment plus only
`GONGGA_SKILL`, `GONGGA_SKILL_LIB=<set root>/gongga`, `GONGGA_CLI=<device root>/bin/gongga-cli`,
`PYTHONPATH=<set root>/gongga`, the session name and the runner's loopback HTTP door
(`GONGGA_HTTP`, `GONGGA_KEY`);
inherited `GONGGA_*` variables are removed so no harness home or this server's key
crosses. The door is the runner's own 127.0.0.1 listener with a key minted for that
connection: `gongga.connect()` in a peer process reaches this server's command layer
through it exactly as a local client does. The remote process stands in the session's directory
when the session is on that peer, else in the peer runner's starting directory. Its
timeout is the skill runner's clock, and on expiry the peer shell is closed; stdout,
stderr and the exit status are reported exactly as locally.

The PTC kernel is a channel like any other: its `cwd` picks the machine and directory
it starts in (`remote://<machine>/<abs>` runs it there, a bare path follows the
session's machine, omitted is the session's own directory), and the kernel is that
device's built environment's interpreter with `-u -m gongga_repl`, not a `uv run` or
the `gongga-ptc` shim. The shim stays for a shell that starts the kernel by hand.

A local package called by a session whose own directory is on a peer has none *here*, so
the process stands in this server's own directory (`tools::standing_dir`): a package
takes no `cwd` argument, so a directory it cannot stand in is a call that cannot be
made, not a failure to report. What it needs from the session's placement it reads from
the environment instead: `GONGGA_REMOTE` names the peer and `GONGGA_REMOTE_CWD` says
where the session stands there, which is what `image`'s `show` joins a relative path
against. See `server-tools-words.md`, "The directory a program stands in".

The run is the session's work: it takes `tool_cmd::context`, the command door's context.
A skill reached through a tool call has its answer capped and spilled at the call layer,
as any tool call's does; a command's answer is not capped. A tool call's
`explore::after_job` looks at the workspace afterwards as it does after a shell -- a
skill is a program of the named session's choosing.

## The layers

`installed_in` walks four layers, nearest first, and `@skill(...)` expansion, `ls_skill`
and a skill call all read that one walk:

| bucket | whose | where |
| --- | --- | --- |
| `session` | this session | the directories its `import_skill` calls named, on the machine each path spells |
| `project` | this checkout | the session's `.agents/skills`, on the session's own machine |
| `harness` | the content repository | the home's `skills`, here |
| `general` | this machine | `~/.agents/skills`, here |

The session layer is rows, not a directory: `sessions.skills` holds one JSON array of
`{name, path}` objects, `imported` reads each import's `SKILL.md` through the space its
path names, and the walk prepends the rows it could read. An import whose machine this
server cannot configure is skipped with a warning, never quietly read as this machine's;
an import whose file cannot be read is no row, and the stored import stays, so a call
names it and is refused. The stored `name` is the address: the header is not re-read to
rename what a call already spells.

The project layer is read on the machine the session stands on, through its `Space`: a
session on a peer gets that checkout's own skills, exactly as a local session gets its
own. The other two layers are this server's, so they are read here whatever machine the
session works on.

Each row's `path` is spelled for the session reading it (`space::shown`), not for the
machine that holds the file: a skill this machine holds is bare for a session standing
here and `remote://local/…` for one standing on a peer (where a bare path would be read on
that peer), and a project skill on a peer is `remote://<peer>/…` for every reader. The
tail is forward-slashed, so one file has one spelling. A stored import keeps the
machine-named form (`space::landed`) so a later read cannot land it on another machine,
and is re-spelled for the reader by the walk.

A name in two layers is two rows with one name, and a skill call runs the nearer one --
the row `@skill(...)` already read. There is no second spelling for "the other one":
where a row came from is its `bucket`, and a call never says it.

`roots` is the instance's construction, so a caller with no session can ask the same
question: the catalog is built before any client is greeted, and the command a piece of
content declares is a function of the home's or the machine's skills, never of one
checkout's or one session's. `Roots::dir(Bucket::Session)` is `None` for that reason: an
import is a row a session holds, and the instance never sees one.

## Session imports

`import_skill(path, name?, session)` validates one directory -- a readable `SKILL.md`
through the space the path names, a bare path read where the session stands -- and states
the whole import list back into `sessions.skills`, so no reader sees an import half
applied. A second import of the same name replaces its path; `name` omitted is the
header's name, else the directory's own. `del_skill(name, session)` removes one and
refuses a name the session never imported. Both call `publish_sessions`, the one door
every session-row delta goes through, so the import travels in the row's `state` without
a second event type. Nothing is copied and no installed layer is touched: an import
shadows an installed name in that session only, and the session's delete takes its rows
along (`del_session` deletes the row; `clone_session` copies every column, imports
included). What the skill *is* at call time stays `Skills::run`'s one door: a prose-only
import is accepted and refused there with the same sentence as in any layer.

## What proves it

`bash scripts/skill_call_selftest.sh` runs both shapes against one real server on a
temporary home: the package's function answering with the text it was given and the
`gongga` it imported, and the refusal a directory gets -- whether it is a body or declares an
entry in its frontmatter -- naming the package to make. It is also where
"`import gongga` resolves from the home's `lib/`" is measured rather than assumed.

`bash scripts/async_skill_selftest.sh` runs the async half on the same kind of server:
the command layer's refusal naming the `exec` door, the CLI running an async function in
its own process (the channel's own spawn shape included), and a real turn whose `exec`
call starts the CLI as a channel and reads its answer back.

`bash scripts/session_skill_selftest.sh` runs the session layer on real processes: import,
the stored row, `ls_skill session`, the call, an alias, re-import, shadowing an installed
name in one session while another sees only the installed row, the prose-only refusal, the
no-`SKILL.md` refusal, `del_skill`, persistence across a restart, and the 20-to-21 migrator
adding `sessions.skills` to a real version-20 home.

`bash scripts/remote_skill_selftest.sh` runs a peer-resident package on a direct runner
with its own peer home: the project skill's function runs in the peer's cwd, its schema
is read there and types its arguments, its async function is refused like a local one,
its exit status is returned, its body is refused with the peer path, the runtime is
placed under the peer home, its `GONGGA_HTTP`/`GONGGA_KEY` is the runner's loopback door
and a peer function calls `ls_skill` back through it, a peer function runs `$GONGGA_CLI`'s
shim and its command layer answers, and no harness home or this server's HTTP endpoint
reaches the child. A separate probe against the runner with `uv` removed from `PATH`
shows the runner fetching the standalone release into
`<peer home>/.gongga/bin/uv.exe` and answering that path.
