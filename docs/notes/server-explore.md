# `crates/server/src/explore.rs`

## A mode is what a session may call

`--mode` on `set_session` picks, per session, which tools may run. Three words,
tightest last:

| mode | tool permission | ordinary files |
| --- | --- | --- |
| `all` (default) | this server, this user | every right, deletion included; the one shape refused is `tools::destructive`'s match |
| `read` | Windows write-restricted Low-integrity token | no write, delete or rename; the relay alone writes channel state |
| `chat` | none; every call is refused before lookup or execution | unchanged; no program starts |

`chat` does not change the request head. The stored tool head, shared parameter text and
provider-builtin projection stay as they were, because rewriting them would invalidate the
prefix cache. Every mode change appends one explanatory notice after that head through the
same pending-task path. The refusal is the second belt at `ToolRegistry::run`, so it also
covers an unregistered name that would otherwise route to the command layer. Native server
commands are not tools and remain available.

`read` is a permission, not a sentence. The relay stays trusted and starts the program
with the restricted token described in `docs/notes/server-exec.md`; the program and its
descendants inherit it. No account is created. The harness's write-shaped tool refusals
and before/after workspace report remain a second belt. A platform without the Windows
launcher refuses `read` instead of running it as this server.

`no-del-home` is gone (2026-12-08). It ran its programs as a second account whose ACLs
said "read and write, never delete", and an account that cannot delete cannot commit a
cache either: `uv` answered `failed to remove file …: 拒绝访问。(os error 5)`, and cargo,
pnpm and every tool that replaces a file by renaming failed the same way. Carving holes
in the grant never converged, because every cache the machine had not thought of yet was
a new hole. What stands in its place is a guess at the command's shape — see
`docs/notes/server-destructive.md` — and `15-to-16.py` rewrites the rows that carried the
word.

The read token does not confine reads. A read program can read everything this user can
read, including `.ssh` private keys and `<home>/server.key`; a program that reads the key
can greet the server as any session. The jail stops writes as this process, not
impersonation of a writing session. Low-integrity objects, devices, hard-link aliases and
AppContainer package ACLs retain the boundaries documented in `server-exec.md`.

## The ladder, and who may move a session

`chat` is the top of the ladder, `all` the floor. A session may tighten its own mode
(`all` -> `read` -> `chat`) and may not widen it; it may not change another session's mode at all;
and it may not create a session in a looser mode than its own, including by omitting the
mode and taking the default. The operator — the caller that names no session — is free
in all three. `Mode::looser_than` is the one comparison, so a ladder added later is
added there.

## Mode

Three words, `all`, `read` and `chat`, and `all` is what an absent word means.
`Mode::parse` accepts only those words. `15-to-16.py` rewrites retired rows during
migration. Any unknown
word still found in a row reads as `read`: the one thing this build must not do with a word
it cannot read is hand it every right.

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
ran Gongga has no token jail this home can impose, so a remote channel runs as the
connecting SSH user with whatever rights that user holds -- `read` included. No refusal:
the harness's write-shaped tools are still refused here, but the restricted-token boundary
does not follow the link, and the program can write with the peer user's rights. The remote
channel-start call does not carry a token-launcher request; the wire carries the mode's
intent, never this home's token or identity. A writing mode keeps its prior behaviour across the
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

## the sentences are templates

None of what this module says is written here any more. A mode change is
`explore_notice`, `work_notice` or `chat_notice` -- one template per shape rather than one
with a conditional, because a session keeps the bytes it already sent and a prompt with
three shapes is three templates. Every mode change uses the same appended-notice path; a
later refused chat call carries `chat_refusal` (`{{tool}}`). The late report
is `explore_changed` (`{{tool}}` and `{{changed}}`), and the read-mode refusal is
`explore_refusal` (`{{tool}}`). They live in the home's `config.toml` over the pinned
content, they are all in `prompts::REQUIRED`, and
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
