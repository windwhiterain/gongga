# `crates/server/src/meta.rs`

A message may name three things with an `@` reference, and each one means
something different:

| written | becomes |
| --- | --- |
| `@multimodal(<path>)` / `@multimodal(<path>, fps = <float>)` | the mention plus the id of its copy: `@multimodal(<path>) (id)` (or the `fps = ...` mention, unchanged, plus ` (id)`), with the media on the row and `fps` on its `MediaRef` |
| `@skill(<name>)` | its spelling kept, with the `SKILL.md` it names: `@skill(<name>) (<path>)` |
| `@file(<path>)` | nothing: a mention, left exactly as written |
| `@session(<name>)` | nothing: a literal session pointer, left exactly as written |

Keeping the spelling is what makes the plan work, and it is why `@file(...)` is left
alone entirely: without a spelling to match on, `@file(x)` would have to be guessed
at, and a message about a picture would attach a picture the user only meant to talk
about. The prefix decides, not the file's extension.

The `id` a picture carries is not the provider's: it is the copy this home keeps
(`docs/notes/server-multimodal.md`), which is what a row can still show years later. Nothing
replaces it in the text, because a provider's file is not something a row may record: it
expires. A request resolves the copy to whatever file the provider holds *now*, and that
is the only value in the body that is looked up rather than copied.

## planned on the first turn: the root set

The table above is what a reference becomes when it is expanded *in place*. The first
turn in addition builds an plan: a session's first prompt row carries the `AGENTS.md`
its directory keeps (`roots`'s `RULES`), every reference its messages name, and
everything those name in turn, as `spelling` and the text it stands for, appended to the
system instructions.

The reason is the prefix cache. Whatever is in the system instructions is charged once
and then reused by every later request of that conversation; whatever is inline in a
message is re-sent as part of the transcript from that point on. A skill body is the
one thing whose size makes that difference matter: SPEC asks for the metadata to be
appended in place (`append path metadata to it`) and for the body to ride the plan,
so `@skill(...)` expands to a pointer rather than to prose, on the first turn too.

That pointer is not a courtesy. The plan carries a skill's body and nothing about
where the file is, so a first message that kept only `@skill(<name>)` sent the model
hunting the three roots for the directory; measured on 2026-11-04 in one session, four
`ls`/`skill` calls before it found `SKILL.md`. `@file(...)` is the opposite case: its
spelling *is* its path, so it is left exactly as written and still keys the plan.

The body an entry carries is two halves and neither is re-rendered: the `SKILL.md`, and
the `schema.json` its publisher generated beside `__init__.py`, appended as written under
the `skill_arguments` template. So the model reads one API once -- what a function is
for, and what its arguments are -- and no `SKILL.md` keeps a second copy of the second
half.

Each planned file is capped at the home's `[tools] max_output_chars`, the same default
answer size the `read` tool uses. The reader gets the first that many characters and a
truncation notice; the rest stays on disk for an explicit `read`. The cap is per file,
not per plan, and the rules file remains verbatim. This keeps a large evidence artifact
from turning a handoff note's reference list into an unsendable request body.

## the rules file is sent, not planned

`AGENTS.md` in the session's own directory opens the plan on every request, verbatim and
in front of every planned entry: what a directory keeps as its rules is standing
instruction for the work done in it, and a session that has to be told to read it has
already spent the turn it was meant to save. It is one file, and no ancestor's copy:
`cwd/AGENTS.md` and nothing above it, so a subdirectory with none of its own inherits
nothing.

It is deliberately *not* a memory module of the prefix cache. As a planned entry the rules
were a node like any other: a chain that carried them later could be the cheaper one, an
edit inside `plan_change_tolerance` kept the stale copy at the head and appended what
changed after the whole plan, and an expiry could drop them. What a model has to read as
written is not something a price gets to move. So `meta::rules` reads them and `plan_of`
prints them first, out of the plan's reach.

What the plan does receive is what the rules *name*: `meta::roots` walks their references
first -- ahead of the ones a message names, because every session of a directory shares
them -- and nothing else about the file. So `rooted` does not carry `@file(AGENTS.md)`
anymore, which is also what the warm-prefix walk needs: it must see the chain that really
went out, and that chain starts at the first root the plan ordered.

A message that names it leaves the spelling exactly as written and carries no text of its
own: a file body reaches a request through the plan and through nothing else. So the rules
are never sent twice, and a message that quotes another session's text quotes a
`@file(...)` rather than a body. The file is read when the prompt row is stamped, like
every root, so an edit reaches
the next row rather than a request already sent: `scripts/append_only_selftest.sh` pins
that an edit to it moves no head.

Where it is read changed on 2026-11-02, and the reason is the SPEC invariant it broke. It
used to be read from whatever directory the shell reported for that turn, and that is not
the session's directory: `SessionHandle::cwd()` is the shell's position, refreshed with a
`pwd` after every command. A `cd` inside a tool call therefore read another directory --
or none -- and appended a new system row, so the map disappeared exactly when a session
began to explore. Measured: 21,400 → 12,017 → 21,400 characters across three rows of one
turn, all caused by `cd`.

So `roots` now reads everything in one directory: the session's, the one the prompt row
records. Not a hybrid -- the first attempt kept the shell's directory for references a
*message* names, and a message naming `@file(docs/notes/tui-main.md)` lost that root the
moment the shell `cd`d away. A relative path in a sent message means one file for the
life of the session; that is what "already sent" has to mean for a map carried in the
prompt. `scripts/prompt_selftest.sh` holds the line.

Two consequences, both accepted:

- a session whose directory has no `AGENTS.md` reads none, even if its shell later `cd`s
  somewhere that has one. To reach another directory's rules, name them:
  `@file(/that/dir/AGENTS.md)`.
- a reference in a message is relative to the session's directory, not to wherever the
  shell stood when the message was typed. Absolute paths and references written before a
  `cd` are unaffected; a model that `cd`s and then names `src/x.rs` means `home/src/x.rs`,
  so it should write the full path.

## A session is handed no skill it did not name

`roots` seeds nothing: a session on a peer used to get `@skill(remote)` whether or not it
named it, and that was removed on 2026-12-27. A plan holds only what the rules file or a
message named; a session that needs the `remote` skill names it.

The content side of the same rule: a `SKILL.md` names another skill or file with a
reference only when that document cannot be understood without it. A pointer ("see the
`handoff` skill") is plain text in backticks, because an `@skill(...)` there enters the
walk and drags that skill's whole body into every plan that carries the pointing one.

## the path a skill mention gains is the reader's

`@skill(<name>)` expands to `@skill(<name>) (<path>)`, and that path is spelled in the
reading session's space (`space::shown`), not the machine that holds the file: bare for a
skill this machine holds when the session stands here, `remote://local/...` when the
session stands on a peer, and `remote://<peer>/...` for a peer's own. `ls_skill` rows
carry the same spelling, and the tail is always forward-slashed (SPEC's `C:/x`), so one
file has one spelling. A local session keeps the machine's own absolute path; a session
on a peer must name this machine, because a bare path would be read on that peer. See
`docs/notes/server-space.md`.

## `roots` is the walk

`roots` is the walk: breadth first, first seen, once each. A file that names itself, or
two files that name each other, is two entries rather than a loop, because `seen` is
consulted before every enqueue. A reference the walk cannot read -- a picture, which is
not text, or a skill this machine does not have -- is left out entirely rather than
invented: its mention stays literal in the message, so the reader sees a name with
nothing behind it, which is the truth.

`@multimodal(...)` is never planned (a picture is not text), so it is copied and attached
wherever it is named, or a first message that pointed at a screenshot would lose it.
An unknown skill is the same shape -- no text to plan, so it answers with its path
instead of a hint about a file. `@skill(...)` is neither: what the plan holds is its
body, and a body does not say where the file is.

`spelling` is one function because it must be one spelling. The plan carries it and
`expand` writes it back into every `@skill(...)` mention, so a message naming a skill a
second time keys the entry already there. `@skill(handoff)` and `@skill(handoff)` are one
reference, and the canonical form is the one with no space.

## the queue, and why the plan is not only the transcript

A message delivered while the session has no prompt row yet keeps its `@file(...)` mentions
as written, on the promise that the row about to be written will plan them. That
promise is only true if the row reads the inbox too, so `agent::plan_of` takes
`store.user_texts` (the transcript) *and* `store.queued_texts` (the messages still
waiting there). Without the second, a file queued during the first turn would be named
by a message and carried by no entry. The handoff note is marked `first_prompt` when
it enters the queue, so it lands as a `text` row and `user_texts` sees it too; a
harness `inject` row would keep the mention literal and carry no entry for it.

## the plan's prose is the config's

The sentence introducing the entries is a `[prompts]` template, `reference_index`,
required like every other word the model reads. It was a `const` in this module for one
commit, which is exactly the thing `prompts::REQUIRED` exists to prevent -- and the
startup check caught it: a build whose pin did not yet carry the template refused to
start rather than sending a prompt with a hole in it.

## which message's references reach the plan

`agent::plan_of` runs on the request that writes the session's prompt row, and
`prompt_in_force` returns that row from then on (see `server-agent.md`), so "when was
this named" decides whether it is in there at all:

| named in | `@file(...)` | `@skill(...)` |
| --- | --- | --- |
| the session's first user message | in the plan; the mention stays as written | in the plan; the mention becomes `@skill(<name>) (<path>)` |
| a message already queued when that row was written | the queue is read too, so it is in the plan as well | same |
| any later message | not in the plan -- it is stamped once and never grows -- and the mention stays as written: a file body is never a message's | expanded to `@skill(<name>) (<its SKILL.md>)`; the body is not in the plan, so the reader opens the file itself |

`meta::expand` gives no message a `@file` body, whatever the plan holds: the mention is
the path, and the plan is the one place a file's text enters. So a late reference costs a
`read` rather than a copy in every later request, and a message that quotes another
session's text carries its `@file(...)` spellings rather than that session's files.

One more row, because skills name each other: a root's own mentions are walked, so a
first message naming `@skill(chain)` whose body says `@skill(leaf)` carries both bodies.
That is what lets the shipped chapter `ship/skills/prefix-cache` be referenced from four
other places without being copied into them.

The first two rows are why the writing rule is a rule and not a preference. Measured at
`52c180a` with a fake provider (`scripts/subagent_selftest.sh`, scenarios 0 and H): a
session whose first message named `@file(early.md)` kept
`rooted = ['@file(early.md'])` through three turns, its later message's `@skill(late)`
was stored as `@skill(late) (<path>)`, and the request behind that turn carried `EARLY`
and no `LATE`. One `system` row, not one per request.

Until 2026-11-03 this section said the plan was rebuilt on every request, and that a
later message joined it on the next rebuild. That was `plan_of`'s rule before the head
was stamped, and the stamped head is the answer to a measured bill: a 24k-character
plan edited by one line cost one session 292,992 cached tokens (`server-agent.md`).
The head still never moves; what a later message names is carried by that message, so
the two things a session can do -- name it early (planned, cacheable) or name it late
(in the message, at the end of the prefix) -- both reach the model.

What a reader should still take from this is a writing rule: name what the work needs in
the first message. `ship/skills/prefix-cache` holds that rule, the spelling table, and
the examples -- for a reader who is about to write a brief or a lesson.

## the parentheses are the delimitation

`@file(src/meta.rs)` is a prefix, a group, and the `)` that closes it. Nothing else is
required of the writer: the `@` need not open a word, the value need not stop at a
space, and a path holding one needs no quoting. `看下@file(src/meta.rs)这个文件` is one
sentence holding one reference, and the prose around it is never guessed at.

That is the whole grammar, and it is why it is a grammar rather than an inference. The
same message used to be written `@file: src/meta.rs`, which left the end of a value to
be decided from the text: a name written against Chinese had to be separated from it by
a rule about which characters may follow a name, and a name written against more of the
same script could not be separated at all without asking the disk which prefix exists.
Both questions are gone with the `)`: the value ends where its group does.

What the parser does with the group, in order:

- a `(` after `@file`, `@skill` or `@multimodal` opens it; `@file` with nothing after it is
  prose, so a sentence about the spelling is a sentence;
- nested parentheses count, and a quoted run carries its own, so `@file(a(b).md)` is
  `a(b).md` and `@file("a)b.md")` is `a)b.md`;
- the value is what stands between them, trimmed of the spaces around it and of one
  pair of quotes if that is all it is -- the way to name something that itself starts or
  ends with a space;
- `@multimodal(...)` is the one multi-member group: `<path>` first, optional
  `fps = <float>` after a top-level comma (`multimodal_args`, see
  `protocol-reference.md`). A path with a comma must be quoted. `Mention.value` is the
  path alone and `Mention.fps` holds the rate; `spelling` writes a comma-bearing value
  quoted and a stated `fps` back as `, fps = <v>`, so it round-trips.
- a group with no closing `)` is not a reference at all: the operator is still typing,
  and prose is not a hole.

Two things this buys beyond the parse. A picture pasted into the prompt is written as
`@multimodal(<path>)` with the path as it is, spaces and all. And the monitor's own session
name, `@monitor`, is not a reference and never was: it opens no group.

`fps` is a video sampling rate. On a non-video attachment it refuses the attachment
rather than riding along unused: in a user message `meta::attachment` logs and leaves
the mention literal (nothing attached), and in a tool result `attach_references` leaves
the file unattached with a note naming the reference and `fps applies only to video`.
Invalid `fps` syntax is refused earlier, by `written` returning `None` (no mention,
literal text), matching how an empty `@multimodal()` is prose.

The completion popup inserts what the parser reads (`client-catalog.md`): for
`@file`/`@skill`/`@session` the prefix candidate is `@file(` and a chosen value is
`path)`; `@multimodal` instead writes paired `@multimodal()` and completes its members
inside (`client-catalog.md`).

## which machine a reference is read on

A reference is read on the machine that produced the text it is written in: a tool's
output on the machine that ran the tool (`Tool::machine`), a user's message on the
machine the session stands on. Never on whichever machine happens to have a file with a
similar name -- that is how a Windows spelling of a peer's path once made this server
read a *different* checkout's `AGENTS.md` into the prompt.

One `Space` answers it (`docs/notes/server-space.md`): `meta` takes a `Machines` and asks
`in_space(remote)` for the machine a mention names, defaulting to the session's own. The
space then does the rest -- `spell`, `read_bytes`, `list`, `is_local` -- with no second
way to read a reference and no "unreachable" third answer: a peer whose link cannot be
dialled is still a peer, so its reference stays literal instead of being read here.

## a reference may name its machine: `remote://<name>/<value>`

`@file(remote://p/x)` is read on peer `p` whatever machine the session stands on, and is
joined against the session's directory as `p` spells it. The prefix sits *inside* the
reference's own group, so a reference stays one group and one value: a second group would
be a second thing to complete and a second thing to forget in a hand-typed message. The
machine is part of the spelling, because `@file(x)` on this machine and `@file(x)` on a
peer are two different texts; the plan keys them apart.

The prefix counts only when it is whole -- `remote://` then a name then `/`. A value that
merely begins with those letters is a path that begins with them. `remote://none/` is the
session's own machine.

A name this machine does not configure is not a peer: it reads as it would have without
one, and never as a path this machine invented.

A skill is the one kind that is always looked up where it runs: `installed_in` reads the
session's project layer on the session's machine -- so a peer's own checkout `.agents/skills`
is a skill here -- while the home's and the machine's layers are read here, because that is
where a skill's program runs.

The session's directory belongs to one machine, and it is the *placement* -- what
`set_session --cwd` last said -- not where its shell happens to stand: a `cd` moves a
shell and not a session. The placement at the first request is what the prompt row
records; a later move changes where tools run but not the bytes already sent, so no new
prompt row follows it.

A path is joined the way the reading machine joins paths, so a peer's `C:\Users\...`
and a Linux `/home/...` each stay what they are. A reference that cannot be read is
read on no other machine: it stays literal.

See `.agents/notes/2026-11-02-a-session-has-two-machines.md`.

## expanded once, at delivery

`expand` runs in `commands::deliver`, before the row is written. The stored row
therefore never carries a reference a later request would resolve differently: a
skill keeps the `SKILL.md` path the name resolved to (what that file says may change
afterwards, exactly as it may for `@file(...)`), and an image keeps the file id it was
uploaded as.

That is also what makes the pending-inject path carry the same thing: the payload
holds the expanded text and the pictures (`Expanded::to_json`), so a message
queued behind a running turn arrives as it was sent, not as the machine looks
when the turn gets round to it.

Every replacement keeps text now -- a skill's pointer, a picture's mention and id --
so none of them touches the space in front of it. It used to: a picture was replaced
by nothing, and the rule that closed the sentence up around that hole was applied to
every mention, which glued `and @skill(late)` into `andskill` until 2026-11-03.

Expansion is idempotent, by the suffix each kind appends: a `@skill(...)` mention
already followed by ` (its SKILL.md's path)`, or an `@multimodal(...)` mention by
` (the stored copy's id)`, is left exactly as it stands. Stored rows are
re-sent verbatim -- the monitor's retry carries the report it was given,
unchanged -- and without the guard every such pass appended the pointer a
second time, so the row the reader saw was `@skill(monitor) (path) (path)`.

## a reference that cannot be resolved stays text

An unreadable picture, a skill this machine does not have, a picture named for a
model whose roster entry says no images: each one leaves the reference exactly as
written. A message is never refused because one of its references was stale, and
the model reads "there was supposed to be a picture here" instead of a hole in
the sentence.

An upload is not part of that list. It is the one step whose failure loses nothing:
the copy is already in this home, the row keeps it, and `multimodal::files` sends those bytes
when there is no file id. A File API that is down costs a bigger request.

## the upload, and what happens without it

The File API call happens when a request is written, not when a message arrives, and
that is the difference between a transcript and a log of one: a file the provider minted
is deleted by the provider, so the id is looked up at the moment it is needed and a
stale one is replaced. Delivering no longer costs a round trip; the first request that
needs a picture does, and every later one reuses the file while it has life left.

It is an optimisation with a fallback, not a requirement: an upload that fails makes
`multimodal::files` inline the copy instead. An unreachable Files API costs a bigger request
and never the message.
