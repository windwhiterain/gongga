# client/window_command.rs — the window's own commands

The source moved from `crates/tui/src/command.rs` into the client library. It is
still the window that parses these lines; a one-shot `gongga-cli` does not.

The commands the window runs itself: every spec `protocol::client_commands()`
publishes -- `set_sticky`, `del_sticky`, `set_render`, `set_render_session`,
`connect_server`, `serve`. A line whose head is one of those never reaches the
command layer.

## Why the window parses them

They act on `client.toml`, and `client.toml` is the window's (`docs/notes/tui-state.md`).
Two owners of one file is how an agent's `set_session` came to rewrite the operator's
sticky session; one owner that is not the command layer also means `gongga-cli` has
no state to inherit, which is the whole point of the split.

The catalog is still the server's, and still one: the window's completion is seeded
with `protocol::client_commands()` and delegates every other line to the client's
completer (`Window`, below). So the names, their arguments and their value hints are
published once, by `protocol`, and both sides read that one list.

## What each command answers

The answers are the ones the command layer gave before it stopped owning them,
because they are what an operator's fingers know:

- session and non-session commands are summary blocks: their folded rows carry
  the command name and summary arguments, and their results are separate rows
  with the result mark; `send_message.message` is expanded detail, never a
  summary argument. The command pane uses the same history/reservation split as a
  session pane: clicking the summary opens the structured body in the reservation,
  never in the rows above it;
- command rows are front-end state only, so a read-only command never enters a
  session's trajectory;
- `set_render` with no argument is a read, not a reset;
- `set_sticky` refuses a type no published argument declares, while a window with no
  greeting still stores one: an empty catalog cannot prove a name wrong;
- `serve` says where to type it, because the process *is* the server.

`connect_server` is the one command whose answer is an address: it saves it, tells
the caller, and `Done::Moved` is how the loop learns to drop the link and repoint.

## operate

The window's gestures arrive as `protocol::Operation` rather than as lines
(`docs/notes/tui-lib.md`, `handle_mouse`), and they end where the command that says
the same thing ends -- `write_sticky` and `write_session`, the two functions both
paths call. That is why a click on a session's name answers `render <name> = <show>`
and moves the sticky session exactly as `/set_render_session` does, and why a click
on a header answers `sticky session = <name>`: one behavior per gesture, whichever
way it was asked for. Making a session sticky also copies its published
`SessionConfig` through the `new_session` schema, so the wider `config` entry and
every nested sticky type are saved with the session in one write. The one part a typed line cannot ask for is `solo`, the plain
click's "and close the others": `write_session` applies it where the shown set is
written, so the whole gesture costs one file write and one result line rather than
one of each per window closed. A list click arrives as one `SelectSession` carrying
a `plain`, `toggle` or `range` gesture and the rows on screen: plain and toggle run
the two `write_session` paths unchanged, and range runs `write_range` --
`Selection` resolves the span and `Shown::show_set` writes the whole replacement set
once, with the clicked row and its configuration left sticky. `delete_session` is not the window's state,
so `operate` hands it to `Client::apply` unchanged and the server answers it. Nothing
here spells a command line: the window names what the operator meant, and the syntax
stays the command layer's.

## Window

The completion wrapper. A line whose head is a client command is completed from the
window's own catalog -- the one seeded with `protocol::client_commands()` -- and every
other line is the server's completer's business. `refresh` pushes the state the
completion needs (the sticky entries and the values used before them, the session a
bare message goes to, the live session list, the roots) after any change, so a popup
and the line it completes never disagree.

The command word itself is neither side's: `/set` is the server's `set_session` and
this window's `set_render`, so `Window::complete` answers that word from both
catalogs, with the prefix matches first across the merged list rather than within
each half -- two lists sorted apart would read as one list in a strange order. A line
past its command word has one owner and only that owner answers, so an argument is
never completed from the wrong catalog.

## follows

The published dependencies, read off the catalog: `(kind, sticky_to)` for every
argument that declares one. The window applies SPEC's rule from this list and never
from a table of its own, so a command that declares the dependency -- a script's, one
day -- is followed the same way.
