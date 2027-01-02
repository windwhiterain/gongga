# cli/catalog.rs

## catalog.rs

The TUI supplies the token; this decides what could go there. There is one
catalog, and the server publishes it at connect time: every command completes from
the specs the greeting carried, whatever a script registered included.

There is no second list here: what a window runs itself is not in this catalog at
all. The window seeds its own catalog with `protocol::client_commands` and answers
those lines before they reach this crate (`docs/notes/tui-command.md`), so a one-shot
`gongga-cli` neither completes nor runs them.

# Invariant

A command the *server* runs still needs a greeting: with no link there is no spec
for it, and `submit_tokens` says "not connected" instead of "unknown command".

What a front-end does own is the *state* those specs point at, and it pushes it in
rather than keeping it here. The sticky entries and the values each kind was used
with before them arrive together (`Client::set_sticky_vocabulary`), a bare message
completes `@skill(...)` against the session the front-end says it goes to: the
server names the source, the side that owns it fills it in, the same way
`sessions` and `paths` already worked.

Values complete from whatever the spec says can be enumerated -- the live
session list, a fixed set, the argument types the catalog declares, the
filesystem, client state, another argument's list when the value is a type that
chooses one, or the greeting's model table when the value is about a model.

## Inner::sessions, message_session, server_cwd

Three fields, one question: *which directory does this line read?* The answer is
the addressed session's own, and the other two are the cases where there is no
session to ask.

`SessionInfo` carries `cwd` and `target`, so the catalog keeps the sessions as
published rather than as names plus a side map. `message_session` is the sticky
`session` value: a message is addressed by it, and a message is where an
`@skill(...)` reference is typed. `server_cwd` is the directory the server runs in,
which is where a session with no directory of its own starts.

The client's own process directory is deliberately *not* the fallback any more.
It used to be, and it is where the bug came from: a window launched from `C:/`
offered `C:/.agents/skills` for a session working in a checkout, while the
server's own skill table read the checkout's. Two directories that agree only
by luck is not a contract. `server_cwd` is the datum that makes them agree, and
it arrives in the greeting's `ServerInfo`, which already existed.

## place

Resolved once per completion, before the popup looks at any value: the machine the line
names, then the machine the line's session runs on, then this one -- and the directory,
which is the session's when the line has one. A path is the only thing that names a
machine (SPEC), so the first step reads the *token's own* `remote://` prefix: a token
carrying one is completed on that machine, and the line's session decides only a token
that names none. The session a line names is the value bound to its kind-`session`
argument, wherever the spec keeps that argument and however it is spelled, and
`session_named` reads it through `parse_args` -- the one binder, so completion and
submission can never disagree about what a line says. A message names no session on the
line, which is why `words` is empty for one: prose containing `--session` is prose, and
the session it goes to is the sticky one.

## set_remotes

The machine names a `remote://` value completes come from the greeting's `ServerInfo`, not
from the catalog: no command declares a machine as an argument any more, so reading them
off `ArgSpec.completions` found nothing and the popup could offer only `local`. `local`
is added here rather than published, because it is this machine's own spelling
(`protocol::local_machine`) and not a row in anyone's `[remotes]`.

## remote_paths, wanted, inflight, fail_paths

A peer's listing cannot be read synchronously, so the completion offers what has
arrived and asks for the rest: `wanted` holds the one directory each remote is
still missing, `take_wanted` moves it to `inflight`, and the answer lands in
`remote_paths` keyed by the pair it answered.

`inflight` is what stops the same question being asked on every keystroke, which
makes releasing it the whole of a refusal: an unanswered listing that stayed in
flight would never be asked again, and its popup would stay empty for good. A
refused or unanswered `list_paths` therefore calls `fail_paths`, and the next
completion asks again.

One entry per remote rather than one per directory is deliberate: a queue keyed by
directory asks for a listing per letter typed, answers them in order, and is always
behind the cursor.

## A machine and no directory

`remote://<name>/` names a machine and no directory, and that machine answers with its
own starting directory. A `remote://` tail has to be whole, so the machine's entries
cannot stand where the operator typed nothing: that would write a relative path, which
the server refuses. The listing is filed as a single candidate instead -- the directory
really read, spelled by the machine that read it -- and accepting it descends into it,
because the same listing is filed under that directory too.

`list_paths` states the directory it read in the answer's `path`, and the candidates are
built from that, never from the request: a question naming a machine and no directory is
the one case where the two differ, and only the machine can spell where it started.

## skills

The server's answer, not a walk of ours: `list_skills` names the session, the server
resolves it with the one `installed_for` that a skill call and `@skill(...)` read, and
this catalog keeps the rows under that session's name until `REVALIDATE` calls the
answer old. A missing answer is asked for; while it is in flight the popup offers
nothing, the way a remote's directory does.

It used to walk `<home>/skills` here, and that directory stopped being the content:
a home reads the checkout (`<home>/ship/skills`) and copies nothing into `<home>` any
more. The walk therefore offered the skills an older build had copied -- `heir`, which
the content had retired -- and missed every one the content gained since (`skill`,
`image`, `providers`, `prefix-cache`). One directory walk, on the side that owns the
checkout, is the only shape that cannot drift again.

## Ctx

Snapshotted out of the catalog so the lock is not held while the filesystem is
read: a directory read that blocks would otherwise hold the write lock out too,
for as long as the disk takes.

## Catalog::complete

One grammar, decided by the first character: `/` starts a command, and anything
else is a message to the agent. Completion is about commands, so a message --
free text, in any language, with whatever punctuation the operator likes --
offers nothing at all.

That is also what keeps the popup out of the way: without this rule, every
keystroke of an ordinary sentence matched some command name and opened a list
over half the screen, including while clearing the line.

## Catalog::complete — word_at_cursor

The word the cursor is in, when it is in one: that word is about to be replaced,
so it does not count as already on the line. Without this, typing `--sess` would
see a flag it considers filled and offer nothing.

## Catalog::complete — flag names

A flag already on the line is not a candidate: the command would take the second
value for the same argument (or refuse it), and listing it again hides the flags
still missing.

## Catalog::complete — command names

Command names, while the command has not been written yet. A space *after* it is
not a command name any more: offering the whole list there reopened the popup
over a line whose first word was settled.

## Catalog::complete — values

Past the command name, a word completes one of two things. A flag's value, when
it follows a flag: the flag sits one word back when the value has not been
started yet, and two when it has: `--remote <TAB>` and `--remote lo<TAB>`
complete the same list. Or the parameter a bare word would guess -- the same
rule the parser binds by, replayed over the line (`bound_words`): each word moves
one cursor, a flag past its parameter and a bare word to whatever
`next_unfilled` picks, so the popup names the parameter the next word lands on.
`/set_session <TAB>` offers sessions, with a session on the line models, and a
flag on the line moves the offer past it: `/set_session main --model flash <TAB>`
offers thinking. A parameter whose source is `None` offers nothing, which is how
`send_message --session <name> --message <text>` stops completing after the session.

## models, default_model, and the model a line runs on

`Catalog::set_models` keeps the greeting's table as published -- set on every greeting,
and again whenever the server republishes it (`Event::Models`, sent when
`providers.toml` is edited). So a window that stays open completes from the roster as
it is now, not as it was when the window connected.

What a model *takes* is not in the table: an argument publishes the values its command
accepts (`ArgSpec.accepts`), because that is the set the server's own validation uses
and this client must not derive it a second time. The table is the names.

`model_named` answers which model a line runs on, in the order the command itself
resolves one: the value bound to the line's kind-`model` argument, else the model the
session the line names already has, else the server's default. The middle step reads
`SessionInfo::model`, and the session is the one `session_named` finds -- the same
binder `place` uses, so a value that belongs to a session is read the same way wherever
it is read. `accepted_values` then picks that model's list out of the `accepts` table,
or the union when the line names none: a model the roster says nothing about takes
whatever it is sent, so nothing in the union can be refused.

## model_choices

`Catalog::model_choices` is the new-session form's roster: every model the greeting
published, each with the thinking levels the published `new_session` schema states for
it. The levels are read from the `config` argument's schema
(`properties.model_config.properties.thinking`, its `accepts` table), the same table
`accepted_values` reads, because that is the set the server's own validation uses. A
model absent from the table is offered with an empty list, which is the roster's "no
opinion" and not "takes no level"; `Catalog::default_model` is the model the greeting
named for a session created without one.

## cwd_choices

`Catalog::cwd_choices` is where a new session may work, as the form draws it: the
server's own directory first (a session that states none starts there), then every
session's stated directory in the list's order, then each configured machine's own
starting directory, each once. Every entry is spelled as `new_session`'s
`config.workspace.cwd` takes one, and none of the spellings is this layer's own: a
session's directory is the `config.workspace.cwd` the server published for it, so a
peer's arrives as `remote://<name>/<its own spelling>` -- the same text a `set_session`
or `new_session` would state back -- and a session that landed on a peer with no
directory yet is the machine entry `remote://<name>/`. Only the machine entries are
composed here, and they are the `remote://` prefix the catalog already writes for
completion (`protocol::meta_prefix`).

## refused_values

A remembered default that cannot apply is not applied: the same rule
`Entry::level_in_force` already follows on the server, where a stored level the model
no longer publishes is ignored rather than refused.

The question is answered from the argument's own `accepts` -- the values its command
will take, published by the server (`docs/notes/protocol-message.md`) -- and from
nothing else. A source that merely says what is worth offering is not a rule: the
`ctx_limit` list is ten percentages while `50` is a perfectly good value, and gating a
fill on one of those would drop values the server accepts.

A value the caller typed never reaches this: it is the difference between a
remembered default and a statement, and only the statement is worth a refusal.

## resolve

`depth` exists for the single case that points back into the catalog: a value
completed the way another argument's values are. `set_sticky`'s `value` completes
as its `type` does -- `session` offering sessions -- and the type is the catalog's
first argument, the one a bare word binds, read off the object being typed
(`leading_sibling`): a value still being typed leaves the line unreadable as a
whole, and the members already finished are what it states. One hop is enough for
the shape the client actually declares; the second is allowed only so a chain that
names itself is cut off rather than followed forever.

## The order of a leaf's candidates

The operator's order (2026-12-09): what is special to the place, then the sticky
value, then the values used before it, newest first, then the source's own list.
`Item::rank` carries it and `values` sorts by it once, stably; a front-end is
handed an ordered list and reads no rank.

- **Special** is the place's own: the path already typed, the `remote://` prefix
  beside a path, a machine's starting directory, the `{}` an object field opens
  with, and what a leaf with no list owes (`""`, `true`/`false`).
- **The sticky value** is the entry of the type that governs the leaf: the leaf's
  own kind, else the nearest field above it that states one (`model` under
  `model_config`, `cwd` under `workspace`), and an outer slot is asked only while
  the nearer ones state nothing here. That is the fill's precedence, so the popup
  offers what a fill would write. A whole structured value is remembered whole:
  at `config`'s own value place, `{}` is first and the sticky object follows.
- **Recently used** is `used::Used`: the values a use gave each kind before the
  entry in force, newest first (`docs/notes/tui-state.md`).

A remembered value never overrides the source. Where the source names a set
(sessions, models, a static list, `accepts`), `members` is the set it can name and
a remembered value stands only as one of its candidates -- it leaves the source's
list and stands ahead of it, in the order the window remembers: promoting it where
it stood kept the source's own order among the remembered ones, which for a roster
is file order and never the order of use. A session that is gone or a model the
roster retired is not offered. Where the source lists a place (paths, nothing), a
remembered value is a candidate of its own, and answers the typed fragment the way
that source's candidates do: a path by its front, anything else anywhere in it.

`values` writes every candidate through the one writing: a raw label becomes the
token the leaf takes, over the token's whole range, so a remembered value and a
source candidate are inserted the same way.

## flags_on_line

Both spellings count, `--name value` and `--name=value`. `skip` is the word the
cursor is in: it is the one being completed, so it is not yet a flag the line
has.

## pick and the command list — a match is anywhere in the word

SPEC asks for candidates "in any char position", so `pick` tests `contains` rather
than `starts_with`. An exact prefix match sorts first (a stable sort, so the
catalog's own order decides between equals): Tab on a word that is already whole
completes nothing instead of reordering the popup under the operator's eyes.

Listed values and remembered non-path values are matched case-insensitively. The
filter folds runs of whitespace, `-`, and `_` into one separator on both sides, so
`deepseek flash` finds `DeepSeek-Flash`; accepting the candidate still writes the
published label. Path-like completion keeps its exact prefix rule because its
separators navigate the filesystem.

The command list is the same anywhere-match rule, and it was the one place still prefix-only:
`/render` found nothing, because no command starts with "render" -- `set_render` and
`set_render_session` have it in the middle. `a_command_name_matches_anywhere` is the
test that would have caught it.

## reference — a message's `@` references

A line that does not start with `/` is a message, and the only thing worth
completing in one is an `@` reference: `@multimodal(...)`, `@skill(...)`, `@file(...)`
or `@session(...)` first, then the value each one names -- a path for a picture or a
file, a skill's name for a skill, a session's path for a session.

`@multimodal` is isomorphic to cmd JSON completion rather than two steps with a
closing `)` appended to files:

- Its prefix candidate writes `@multimodal($0)` (snippet over the typed `@...`
  token), landing the caret inside the paired parentheses -- exactly as a command
  name writes `/cmd{$0}`.
- `multimodal_interior` finds the innermost open `@multimodal(` group containing the
  caret (bounds via `protocol::reference::group`, or the newline/line end while
  unclosed), so paths with spaces and `fps = ` with spaces never fall out of a
  whitespace-token split. Once the caret is past the group's `)`, the group offers
  nothing.
- `multimodal_place` reads top-level commas before the caret: member 0 is `<path>`;
  later members are `fps` key or value positions. Already-stated keyword names are
  collected from earlier members (`fps` is never offered or valued twice).
- Path items come from `path_value`, with the typed fragment first at `Rank::Special`
  and sorted by `rank` like `values()`. A path containing `,` or an outer space is
  wrapped in `"..."`; otherwise it stays bare (spaces inside parens need no quotes).
  Items use `Item::at` snippet ranges over the path token alone and never write or
  swallow the group's `)`; when the line already holds a comma right after the
  token, the range takes that comma and writes `<token>,$0` back so the caret lands
  after the separator, ready for `fps`.
- Key position offers `fps =` writing `fps = $0` (no trailing comma invented when it
  is the last member); value position offers `0.2`, `0.5`, `1`, `2` (marked default),
  `5` through `narrowed`, writing `<v>$0` or `<v>,$0` when a trailing comma was taken.
  `Offered.subject` is `multimodal` (key slot) or `multimodal.path` / `multimodal.fps`
  (value slots), matching `object_completion`'s `subject` convention.

`@skill(...)`, `@file(...)` and `@session(...)` keep the two-step shape: the prefix
then the value, with a chosen value inserted as `path)`.

Session values use the same next-component candidates as `--session`: a complete
session closes the group, and the same segment as a parent keeps its trailing `/`
so the next Tab descends. When a segment is both, the complete session stands
before the parent. The reference stays literal when sent; it does not inline
another session's history.

The `@` need not open the word. The server reads `看下@file(src/meta.rs)` as a
reference (`docs/notes/server-meta.md`), so the popup asks from the `@` rather than
from the word's first character, and replaces from there: `Offered::start` carries
that offset, because a token's bounds are the word's and would take the prose in
front of the reference with them.

## paths

A directory comes back twice: its complete path first, then the same path with a
trailing `/` and without the usual trailing space, so Tab twice walks down a tree
instead of starting a new word. Every JSON value whose hint is `path` is completed
this way, as is a session name completed by `CompletionSource::Sessions`. The
fragment already typed is offered before any children, even when the source has
none. The TUI compares the applied target with the current replacement text: an
equal target finishes the string, while a different candidate keeps the caret
inside the closing quote.

Path candidates stop at the next existing component below the typed parent.
Typing `work/a` offers `work/api` and/or `work/api/`, never `work/api/deep`; a
segment that is both a complete path (a directory or a session) and a parent offers
both, the complete path first and then its trailing `/` so the next Tab can descend.

One function completes a path, whether it stands in `@file(...)` or as an argument's
value, and it reads the token's prefix first: `remote://` alone offers the machine names,
`remote://p/` offers peer `p`'s directories, and a bare token is completed on the line's
session with the prefix offered beside it as one candidate.

## directory

Read relative to the base `place` chose -- the session's own directory, or the
server's -- never relative to this process; `~` is expanded because
`--cwd ~/work` is how people write it.

## client_specs

Their arguments complete against the sticky arguments that exist right now, so
the specs are rebuilt on change rather than patched.

Two states feed it, and both rebuild the whole list: the sticky entries for
`del_sticky --type`, and the event filters for `del_event_filter --name`. Keeping
one setter would make each change erase the other's candidates, so `set_sticky`
and `set_filter_names` each write only their own field and re-derive from both.

`set_event_filter --name` offers the wire's field vocabulary instead of the
catalog's argument names, because it names an *event* field. Its `--value`
completes as the argument of the same name would -- `session` offers sessions --
through the same `OfNamedArgument` hop the sticky value uses.

A name can mean one thing in two commands (`set_session <session>` targets a
session; `show_session <session>` names one to draw), and the hop prefers the
argument that is *required*: that is the reading a free-form value should mirror.
Catalog order does not decide it.

## A refused filled value

`refused_values` answers "would the model this line runs on take this value", for
values the *window* filled in -- an operator's own word is a statement, and a
statement is worth the server's refusal. It reads top-level arguments and structured
leaves, because a sticky value may fill a defaulted leaf with an `accepts` set. Only a
leaf the line left open is removed; a stated value remains the operator's statement.
