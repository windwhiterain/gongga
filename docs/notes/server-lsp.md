# server/lsp

The language servers a project speaks, and the channel each one keeps. The contract is
SPEC's `## Server Cmd`; this note is why the shape is what it is.

## One hierarchy: language, server, command

The community clone's `language-servers.toml` is read the way its `providers.toml` is:
one file on the machine's `local` branch, never an overlay merged on every read. A
language declares the manifests that say a project speaks it and the servers that may
serve one that does, in the order to try them. A server carries the program and its
words. The same program under two languages is written twice, once under each: the
hierarchy is the whole registry, not a table of servers beside a table of languages.

A project's own `.agents/lsp.toml` may name one server for a language. It is read in
the project's root and nowhere above it, the way `AGENTS.md` is read in the directory
it belongs to. A language the file leaves open is tried in the registry's order: a
candidate that cannot start, or ends before it answers `initialize`, gives way to the
next. A server the project names is the only one tried.

## A project is found by its manifests

From the document a request names, or from `cwd`, or from the caller's own directory,
the walk goes up to the checkout's root: the nearest directory holding `.git`, or the
volume's root when there is none. Every language with a manifest on that path is a
language the request may ask about. The highest directory holding a manifest of the
chosen language is that language's project, so a workspace member's own `Cargo.toml`
does not start a second server for the same workspace.

The walk is on the machine the directory is on, through `Space`. A peer's manifests
are read on the peer, and the server runs there with that machine's environment. The
root is canonicalized here and kept in the peer's own spelling there; that spelling
and the peer's name are the row's identity.

A request that names no language is refused when the path speaks several, with the
list. A language is chosen by what the project is, never by the extension of the file
being asked about.

## The program is a channel no session holds

`language_servers.channel` points at a row of `channels` whose `session` is `NULL`.
That column used to be `NOT NULL`; a migration rebuilds the table from the same
statement and copies the columns the two statements have in common, so a home that
arrives from any older build keeps every value. A row no session holds is absent from
`ls_channel`, `del_session` and the end notices, and present in every process-wide
door: `mark_detached`, `stop_every`, `adopt` and `adopt_kept`.

That is the whole of `cancel(keep_alive)` for a language server. The flag is written
on the channel row, the stop spares it, and the next start verifies the relay's pid and
start time before it arms that relay to the new server's life. The handshake's answer
and every document's version are in the tables, so the adopted server continues
without a second `initialize`. A default `cancel` ends it through the same `kill` every
other channel gets.

The relay writes the program's stdout to `out`; a language server's stderr goes to
`err`, because a line of logging between two frames is a frame nobody can parse.
`Words::split_streams` says so, and the pair's protocol is 2: a relay of 1 would read
the word not at all and merge the streams. The relay joins both stream pumps before it
writes an exit, so a reader that sees the exit can also read the last frame.

## A start is lazy, and one start is shared

The first request for a project and language leads the start; a caller that finds one
in flight waits for its outcome. The start is a task of the server's, not of the turn,
and the command has no `wait` argument. An agent that needs a bounded wait runs the
command through `exec` with `bin = "gongga_cli"`; the channel keeps the command alive
when the call's wait ends. The same shape a peer's `Dial` has, for the same reason:
one leader, and everybody else reads its answer.

The handshake sends `processId: null`. A kept server outlives the server that started
it, so it must not be told to follow one. The client declares full-text sync and the
operations the skill reads, and nothing about configuration, registration or progress;
a request the server sends anyway is answered `MethodNotFound`, so nothing on its side
waits for a client feature this harness does not have.

## The disk is what the server is told

Before a request, every document its params name is read on the project's machine. A
digest of the bytes says whether anything changed: the same bytes cost no notification,
and a change is a whole-text `didOpen` or `didChange` with the next version. The agent
may edit by any means -- `edit`, a shell, `git` -- so the disk is the only change the
harness knows, and it is the one the server hears about.

A file URI's drive colon is escaped as `%3A`. An unescaped `file:///C:/...` parsed as a
different document in rust-analyzer: syntax requests still answered from the text it
was handed, while every semantic answer was null. The canonical spelling is used in
`didOpen` and in the request; a result's URI is the server's own.

## One caller owns the stream

A server has one stream lock. Its owner writes the notifications and the request, then
reads `out` until the response with that id arrives. Another caller waits for the lock,
so two sessions cannot interleave a write with another's read. The lock is also why a
request's document sync and its request are one act: the position the caller computed
belongs to the text the server was just told.

`cursor` is the bytes parsed into messages and belongs to the channel row; `read` is
the bytes taken from `out` into a possibly split frame. A successor keeps the first
and reads the rest again. A response nobody waits for is dropped; a notification is
kept, and `textDocument/publishDiagnostics` replaces the one answer stored for its
document. The live-row lock is dropped before a stop: a project edit that replaces
its server must not deadlock on the registry it is holding.

`textDocument/diagnostic` is the one method read two ways because LSP defines it two
ways. A server that declared `diagnosticProvider` is asked. One that did not is read
from the publish that follows the document's sync; a stored publish for the current
version is the answer an editor would already be showing.

## Stop

`del_lsp` sends `shutdown`, then `exit`, and gives the pair one clock to end. If it is
still there, the relay's `kill` is the last word. The program's end takes the channel
row and, by foreign key, the server row and its documents and diagnostics with it. A
later request starts a new one.

## State

`language_servers` is one row per machine, project root and language: its channel, the
server that answered, the capabilities it answered with, and the relay protocol it was
started under. `lsp_documents` holds each document's version and digest.
`lsp_diagnostics` holds the last publish for each document. In memory are the starts in
flight, the live servers, and the stream each one locks.

## What was observed

On a scratch home in the worktree, with a temporary community file and a port the
kernel picked:

- a Rust fixture and a Python fixture in one path named both languages; an unnamed
  request was refused with the list, and each named one reached its own server;
- rust-analyzer answered definition and references, and ty answered hover, definition,
  references and diagnostics; both were started by the first request and listed by
  `ls_lsp` before and after;
- `cancel(keep_alive=true)` left ty's pid alive; the next start listed the same pid,
  answered hover again, and the channel's command file held exactly one `initialize`;
- a default `cancel` ended that pid;
- `exec` with `bin = "gongga_cli"` and `wait: 0` returned immediately, then read a
  real `ls_session` answer from the same channel; the catalog's `lsp_request` row
  listed only `method`, `params`, `language` and `cwd`;
- `del_lsp` ended a server cleanly, and the next request would start a new one.

The two channel selftests fail identically on the baseline in this worktree: their
`set_session` call lacks the `config` this build requires, so no session is created and
no channel starts. The relay's protocol checks pass, and a real channel was driven by
hand through start, input, list and delete on the protocol-2 pair.

## Known limits

A server that does not watch the disk sees files nobody opened as they were when it
started. `workspace/didChangeWatchedFiles` is the protocol's answer and needs a
workspace look this harness only has in explore mode. The first request on a large
project waits for an index; run it through an `exec` channel when that wait should not
hold the turn. `out` grows for as long as a server lives, as a channel's does. One
server per worktree that asks is also one index's worth of memory per worktree; lazy
start keeps it to the worktrees a session actually asked about, and `del_lsp` is the
valve.
