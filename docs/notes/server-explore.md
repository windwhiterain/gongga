# `crates/server/src/explore.rs`

## A mode is the account a session's programs run as

`--mode` on `set_session` picks, per session, the account the home names for its
programs. The mode is a permission, not a sentence: the server logs the relay on as that
mode's account, and the rights that account holds are the rights a program has. The
harness's own refusals are a second belt, for the one surface no account on this machine
is stopped from writing — a workspace outside `~` — and for a mode whose account the
home has not named.

Three words, tightest last:

| mode | runs as | `~` |
| --- | --- | --- |
| `all` | this server, this user | every right, deletion included |
| `no-del-home` (default) | `[exec]`'s account | read and write, never delete |
| `read` | `[exec.read]`'s account | read and execute; a channel's own directory is the one writable face |

`no-del-home` is what `work` was, and `[exec]` is the table a home that predates the
modes already had, so an upgraded home keeps its behaviour with no edit. `read` names its
own table; a home that does not name it has no account for that mode, and its channels
are refused rather than run as this server. `all` is not an account at all: a program
under it is this server's own process, with this user's rights — the key, the server's
process, everything — which is what the mode is for.

An account the home permits the server to make is made when the first local channel in
that mode starts: `[exec.setup] create = true` plus a missing local user, password file
or setup stamp is **pending**, and the `exec-setup` skill runs before the relay. That is
local only. A channel on a peer still runs as the connecting SSH user, and the server
never creates an account on another machine; the mode's account jail does not follow the
link in either direction (see `docs/notes/server-exec.md`).

A read session is a jail in the directions the machine's ACLs cover: `~` is read-only to
it (the channel's own directory excepted, because that is where the relay writes `out`
and `status`), and its programs inherit that. What it may write outside `~` is its own
account's ACLs — the workspace's `Authenticated Users: Modify` on this machine, for one —
which is why the harness still refuses the write-shaped tools outright and still reports
a program that wrote anyway. Neither belt is undone: reverting would delete work that is
the operator's. Both accounts read `.ssh`'s directory and source `config`; the source
private key stays `17124`'s alone, because OpenSSH refuses a key another user can
read. With `ssh = "copy"`, each account instead holds its own copy and its own
config and known_hosts. `all` is `17124`, so it is the one mode that holds the
source key — that is the escape hatch, not a hole.

The home's key is readable to a reading account, because the `gongga_cli` route needs it,
and a program that reads the key can greet the server as any session. So the jail stops a
program writing as itself; it does not stop one that impersonates a writing session, and
the mode guard reads the session a caller *claims*. A per-session credential is the fix
this build does not make.

`all` and `no-del-home` differ by more than deletion: `all` is this user, so it can also
terminate the server, read every key, and rewrite the harness. `no-del-home` deletes
nothing under `~` and is not this user; `read` only looks. The ladder is `all` ->
`no-del-home` -> `read` because each step gives up an identity, not just a right.

## The ladder, and who may move a session

`read` is the top of the ladder, `all` the floor. A session may tighten its own mode
(`all` -> `no-del-home` -> `read`) and may not widen it; it may not change another
session's mode at all; and it may not create a session in a looser mode than its own,
including by omitting the mode and taking the default. The operator — the caller that
names no session — is free in all three. `Mode::looser_than` is the one comparison, so a
ladder added later is added there.

## Mode

Three words, `all`, `no-del-home` and `read`, and `no-del-home` is what an absent word
means. `Mode::parse` refuses `work` and `explore`: the version 14 -> 15 migrator rewrites
the rows that carry them, so meeting one means a home skipped its own migration. A value
this build cannot read is the default rather than an error: a session is judged by the
row that holds it, and a row written by a newer build must not make an older one refuse
to serve it. The compiler is asked for the refusals rather than a list being kept beside
them.

## Watch

One snapshot per session, kept here rather than in the store: a snapshot is not state a
restart must restore. Missing a change across a restart means one reminder not sent, and
a restarted server has no session that was mid-read with a memory worth keeping -- the
next look starts the chain again.

The probe is `git`, not a walk of the tree. Walking the workspace measured 76 seconds on
this repository (a `.dev` directory of 3.3 GB and a build `target/`), while
`git status --porcelain` measured 83-136 ms and `git --version` alone 76-121 ms -- so the
list of tracked paths is nearly free and the process is the entire cost. A directory
that is not a repository has no probe: the exit status says so, the look is `Blind`, and
the chain ends. It never falls back to the walk.

`GIT_OPTIONAL_LOCKS=0` is not tuning. `git status` takes the index lock unless it is
told not to, which refreshes `.git/index` as a side effect of reading -- the next look
would then compare the workspace with the record of its own last probe and call the
index a change.

The state is a mutex, and a poisoned one is `Blind`. A lock that was poisoned means a
look panicked holding it, which must not become a second panic on every later call: the
mode's honesty is worth more than its precision.

## Watch::look

The comparison is between two sets of status lines, so it reports a path that entered
the set and a path that left it. `First` and `Blind` are not `Same`: a look with nothing
to compare against must not read as "nothing happened".

## explore::prime

The chain has one end that must not be left loose. `First` is silent, so the first change
after the mode went on would *be* the baseline and would never be reported -- and that
first change is the common case, not the corner: an operator switches a session to
read and the agent's next `bash` writes. So the baseline is taken when the mode goes
on (`set_session`) and when a session that was reading materialises after a restart.
Both take it on a task of their own and drop the answer: a primer that reported would
report the whole tree it had just met.

## is_program

The calls whose result is a program's: `bash`, `exec`, `python`, a call that states `skill` and the
`remote_*` family. A file tool's writes are its identity and are refused, so looking
after one would be looking twice. `read_file` is not in the list because it cannot
write.

## after_job

Called where a call ends: `ToolRegistry::run` -- the one funnel of a model's call, a
command layer's and a subscription's alike. A channel that ends later is a channel
row, not a call, and it looks when its end is seen.

The foreground half sits in `run` around `invoke` rather than in the turn, because the
turn is not the only caller: an operator's `bash <session> ...` and a subscription's
`--bash` action reach the same `run`, and the workspace they touch is the session's.
Placing the look once, there, is also why a refused call looks at nothing -- it returns
before the look, having spawned nothing to look after.

The look runs on a task of its own. The alternative is for the step to wait for a
process, and a step already waits for the tool: the harness runs a tool call inside the
stream's event loop, so no request goes out until that tool answers. A 100 ms process
added to every call would be one more thing the turn waits for, for a reminder the
model reads a moment later either way.

`remote.is_some()` is skipped and this is a real hole: a peer's workspace is not on this
filesystem, so a remote call's writes are neither refused nor reported. A peer that never
ran Gongga has no account this home can name, so a remote channel runs as the connecting
SSH user with whatever rights that user holds -- `read` included. No refusal: the
harness's write-shaped tools are still refused here, but the account jail does not follow
the link, and the program can write with the peer user's rights. A peer that states its
own account for the mode is the peer's provider's work; the wire carries the mode's
intent, never this home's user or ACL. A writing mode keeps its prior behaviour across the
link (`docs/notes/server-remote.md`).

## the pending task and its kind

The reminder is a `pending_tasks` row of kind `inject` carrying `notice: "explore"`.
That value is a row's own kind, not a mode word, and it stays as the rows a restart
replays already spell it: it is what marks the row as advice for the turn that is
running. `owes_a_turn` is false for it, so a row that arrives when the session is idle
waits for the next real turn instead of spending one, and `claim_recovery` has nothing
to reclaim. Every other notice value owes a turn -- news about work that ended is news
an idle session has nobody else to read. The text is still a message: the step boundary
delivers it into the transcript, and the next request is built from it.

The kind is not `background`. `resume_pending` rewrites a `background` notice into a
real message that owes a turn, because a job the stopped server never reported is news;
an `explore` row that a restart replays is a reminder about a workspace the restart did
not touch, and it keeps its own kind so the pass leaves it alone.

## the four sentences are templates

None of what this module says is written here any more. The mode change is
`explore_notice` or `work_notice` -- two templates rather than one with a conditional,
because a session keeps the bytes it already sent and a prompt with two shapes is two
templates; the writing modes share `work_notice`, which takes `{{mode}}` so the session
is told which of them took force -- the late report is `explore_changed` (`{{tool}}` and
`{{changed}}`), and the refusal is `explore_refusal` (`{{tool}}`). They live in the
home's `config.toml` over the pinned content, they are all in `prompts::REQUIRED`, and
each function takes the `&Prompts` its caller holds, so a missing template is a refusal
to start rather than an empty sentence. What the code still builds is the indentation of
the changed paths: two spaces and a line break, which is layout, not prose.

## What is not covered

Said once here so that nothing else has to repeat it: `subscribe --bash --cmd` and
`subscribe --python --code` run on an event, not as a tool, so neither layer sees them;
anything written outside the session's `cwd`, to an ignored path, or into the network
(`git push`, `curl -X POST`) leaves no status line; and the mode does not cover a second
server sharing the same directory. The refusal is exact and the reminder is late -- it
arrives after the write, which is why its text says what was changed, that nothing was
undone, and how to put it back.
