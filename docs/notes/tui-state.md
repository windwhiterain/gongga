# client/window_state.rs — the window's own state

The source moved from `crates/tui/src/state.rs` into the client library. The note
keeps its name because it is about the window's state, not about a crate.

The window's own state, in `<client-home>/client.toml` -- by default
`~/.gongga-client/client.toml`. Everything the operator sets once and expects to find
again lives here: the sticky entries and the values they were used with before, which
sessions are drawn, the block size and the box edge, and the address
`connect_server` last pointed at.

It lives in the client home, not the harness home, because it is the window's and each
window has its own home: two windows shared one file only because they shared a
directory, and the last writer won. The home is already claimed by `client.lock`
([`home-lock.md`](home-lock.md)), so one home has one window and one config.

`config.toml` and `server.key` stay in the harness home: those are the server's, and
every window dialling that server reads the same ones.

The rule this file exists for: **client state is the window's**. A one-shot
`gongga-cli` reads none of it and writes none of it -- it is a script or a model that
names every argument it means -- so `client.toml` has exactly one reader and one writer.
Before this it had two of each: an agent's `set_session` wrote the operator's sticky
session, and an agent's bare `send_message` landed in whatever session that entry
named.

## One file, one writer per key

Each structure reads the file, replaces its own key, and writes it back, so a
`set_render` never clobbers the sticky entries it just read past. That is also why
the file is not rewritten from a single in-memory copy: a stray second writer -- a
build from another worktree, a hand edit -- would be silently dropped.

`Sticky` owns the section's two keys -- `sticky_cmd_arguments` and
`used_cmd_arguments` -- and writes them in one save: they are one subject (what a
kind states, and what it was used with before), and a use changes both.

A missing or unreadable file is never fatal. A client that cannot remember its
defaults is still usable, and refusing to start over a corrupt `client.toml` would make
the file a single point of failure for the whole harness. An unparseable *value* in
an otherwise readable file falls back to the default the type publishes.

## Sticky

`sticky_cmd_arguments[{name, value}]`, keyed by **type**, never by name: SPEC marks
`Session := path # sticky`, `Model := {provider, model} # sticky`,
`ModelConfig := {...} # sticky`, `Workspace := {...} # sticky` and
`SessionConfig := {...} # sticky`, beside the namespace paths `SessionPath`, `Channel`,
`Skill`, `Subscription` and `Schedule` (each `:= path # sticky`). The entries are named in
lower snake case after the type: `session` and `session_path` (words), `channel`, `skill`,
`subscription`, `schedule`, `path`, `bool`, `int`, and the object entries `model`,
`model_config`, `workspace` and `config`. One type, one entry: a `Channel` path and a
`Session` on one command never fill each other, and `session` names a session's own name.
A field inside a structured document carries a named type's kind only: `cwd`, `remote`,
`thinking` and `dream` are members, and they travel inside those objects. Every kind is
`protocol::argtype::sticky`'s answer from the type; the catalog states none by hand.

### What fills

A slot is filled when its published `kind` names a sticky entry and the line left it
open. A sticky value precedes the type's default, including a defaulted leaf such as
`thinking`, `ctx_limit`, `cache_tier`, `cwd` or `mode`, and a defaulted struct such as
`workspace` or `live_compact`. A struct **update** (`set_session`'s `config_delta:
SessionConfig{..}`) is never filled at all: it says what changes, and `new_session`'s
`config: SessionConfig`, a value, is the one that is filled.

### What a type's value is

A structured type is one value, so a field carrying a type is filled from that
type's entry as a whole, then from the wider entry it sits in, and the line wins:
`model` over `model_config` over `config`, and `workspace` over `config`. One walk
does it (`value_of`), and `prune` keeps every field the schema knows at every depth,
including a field with a default: the sticky value is the one that wins.

An entry is text; what a leaf makes of it is its **type's** decision and not its
name's (`crate::leaf::Leaf`): a switch becomes a JSON boolean, a string keeps the
word, and a model is the object SPEC spells. The completion writes with the same
reading, so a value filled into a partly typed object and a token the popup inserts
are one value. Until it did, `dream` was recognised by name, and any other
switch would have travelled as the string `"true"`.

`fill` fills what the line left open by that rule; an object nobody contributed to is
left out instead of sent empty.

### What a line writes back

An accepted `new_session` or `set_session` writes back what the line stated, and only
that: `absorb` prunes it, merges the whole object into the entry of the argument's own
type (`config`), and gives each field with a kind its own entry (`model_config`,
`model`). Merging is why a delta can say `dream` today and `model_config`
tomorrow without forgetting either. A value the entries supplied is not written back,
because it is already in the file.

`commands::sticky_kinds` is the one list of types that can fill, and `set_sticky`'
refusal, `--type`'s completion and the write-back all read it, so an entry nobody
could set is never recorded either.

### What a use remembers

`used_cmd_arguments[{name, value}]`, newest first within each kind, is the history
of the entries above: a value enters it when a line or a click *uses* it, which in
SPEC's words is what sets the sticky value -- a session a command or a click named,
a setting an accepted `set_session` / `new_session` stated. `set_sticky` states an
entry by hand and is not a use, so what it sets is not remembered behind the entry
in force; `del_sticky` forgets the entry and keeps the history, because a value
that was used is still one that was used.

No cap: an entry leaves when the file is edited, never because a newer one crowded
it out. `used::Used` keeps each kind as a range of `(kind, newest first)` places,
so one kind's list is a range read and a repeated use moves one value instead of
scanning. The completion offers them after the sticky value
(`docs/notes/client-catalog.md`). A place grows with each use, so the read walks the
file backwards: the newest pair is remembered last and takes the highest place. In
file order the newest would take the lowest, and every reload turned the list around.

## Sticky to xxx

SPEC's `sticky to `<kind>`` -- `--thinking` and `--ctx_limit` follow `model`,
`--cwd` follows `remote` -- is data on the published argument (`ArgSpec.sticky_to`),
not a table here. Setting an entry forgets the entries that follow it, and so does
clearing it; a command that carries both is the one case where the follower is
written after its parent and survives.

Two details that were bugs until they were written down:

- **Only a different value is a change.** Re-typing the model a session already had
  is not a reason to forget the level that belongs to it.
- **Only what the operator typed is written back.** `set_session --model B` with a
  sticky `thinking = low` sends `thinking` too (the fill supplies it), but writing
  `low` back as if it had been stated would keep it alive across the model change --
  which is exactly the mismatch the rule is for.

## The stale entry and the closed set

A remembered level is not a level the next model takes. The published argument says
what its command accepts (`ArgSpec.accepts`, see `docs/notes/protocol-message.md`),
so the window drops a filled value that set does not take and says so in one line.
A value the operator *typed* is sent as typed and judged by the server: that one is
a statement, and a statement is worth a refusal.

`refused_values` walks structured values as well as top-level arguments, because a
sticky entry may now fill a defaulted leaf with an `accepts` set. A refused leaf is
removed only when the line did not state it; an explicit value remains the operator's
statement for the server to judge.

## Shown

`render_session[{name, value}]`: `true` for a session drawn beside the list. It is a
view, never a deletion -- a session left hidden keeps every block it ever carried --
and a session nobody set is hidden, because the window draws what it was told to
draw (2026-11-05, the operator's ruling). `stored_show` still reads the words a mode
once spelled (`full`, `line`, `none`), so an older file keeps meaning what it meant.

Showing a session makes it the sticky one and copies its `SessionInfo.config` through
the published `new_session` schema: `session`, `config`, and every nested kind
(`model_config`, `model`, `workspace`) become sticky together in one save. Hiding
the sticky session clears the `session` entry. That is the same rule the click
uses, so a session the operator named and a session a command named end up on
screen the same way.

## Client membership

`client_session[{name, value}]`: `true` for a session that belongs to this client,
and so is the only kind whose turn end raises a toast. SPEC's `ClientSessionConfig`
has two flags set by one command, `set_client_session --config '{...}' --session`;
one JSON object carries `client` and `show`, and field left out keeps what it was.

A session with no entry is not this client's: membership is stated, never inferred
from `render_session`. SPEC's default writes `true` once, for a session this window
created -- its own accepted `new_session` or `set_session` naming a session the
server did not already hold. Drawing a session, typing to it or hiding it again
writes no mark, so a subagent or a dream the operator looked at ends its turn
without interrupting them. A file with no `client_session` section at all predates
this rule and is seeded once from the sessions it draws. See
`docs/notes/client-notice.md`.

## BlockSize and BoxEdge

Two numbers, each with one default constant, because the file may say anything:
`DEFAULT_BLOCK_SIZE` (8, SPEC's `initial: 8`) and `protocol::DEFAULT_BOX_EDGE` (2).
`0` is a value the operator can type and the only way to say "no cap"; a fresh home
never starts at it, which is what the constants are for.

## connection

`connect_server` writes the address before the window is told, so a redial at once
reads the new one. It is read exactly once, when the window starts: from then on the
address in force is the one this process dials, not the one a file says. The IP is
parsed back as an address rather than formatted into one -- `"::1:9700"` is not a
socket address, and a fallback to the default would have sent later dials to the
wrong port.
