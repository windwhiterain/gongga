# server/shell_command.rs

## path

The agent drives its own server with a command line, so that command has to be
something its shell can find by name: `gongga-cli send_message --name x --message <text>`.

This module writes that name: the command is the home's Python shim, written into
`<home>/bin` on every start (below). It also makes the directory win, in the shape
the child will read it.

Why a directory in the home instead of the program's own directory on `PATH`: the
binary sits in `target/debug` during development, next to the server, the bridge
and every dll the build produced. Naming one directory for one command keeps the
agent's `PATH` from resolving whatever else happens to be in a build output. It
also keeps the server from having to know where that directory is -- it is always
`<home>/bin`, whatever staged the binaries.

## path, native_path

The same directory, two spellings, because there are two kinds of child: a shell
reads `PATH` split on `:` with `/c/...` entries, and a script's interpreter reads
the platform's own `;` and `C:\...`. Both are built from one list, so `gongga-cli` is
one file whichever of them looks it up.

## The command shim

`command` writes two spellings of the same command: `gongga-cli` for a POSIX shell
and `gongga-cli.cmd` for a native caller; startup calls `install_pair` and `command`
separately. Both shims run
`uv run --project <home>/ship/skills/gongga python <home>/ship/skills/gongga/gongga_cli.py`, so the CLI
uses the shipped package environment rather than probing for a system Python. The
project path is relative to `GONGGA_HOME`, which the shim resolves from its own location
when the variable is absent. The project's `.venv` is ignored by the content repository.
On Windows the same write drops a `gongga-cli.exe` in that directory: a pre-Python
client installed itself under the command's name, and `CreateProcess` resolves a
bare `gongga-cli` to the `.exe` before either shim.

## Why the `PATH` is rebuilt rather than inherited

A value named `PATH` handed to Git Bash in the native shape (`C:\a;C:\b`) is
rewritten at the child's startup and comes out mangled -- measured here as
`C:/c/a` for a perfectly ordinary drive-qualified entry. So every entry is
translated with `skill::shell_path`, joined with `:` the way a shell splits it, and
`bin` is put first. Empty entries are dropped: `PATH` treats one as the current
directory, and a shell that resolves commands out of whatever directory it happens
to be in is an accident waiting for a file named `gongga-cli`.

That POSIX `PATH` is for a shell. A script interpreter launched with it would
lose its own native lookups, so `script::Scripts` is handed the `GONGGA_*`
variables and the native `PATH` -- the same directory, spelled the way it reads.

## The shell's own tools are named, not inherited

`PATH` for a shell is not the server's `PATH` retyped: it is the home's `bin`,
then the shell's own tool directories, then what the server inherited.

The third of those was for a while the first two as well, and the result was a
shell that could not run `ls` -- `command not found`, while `find` resolved to
`C:\Windows\system32\find.exe`, a text search with none of GNU `find`'s flags.
An agent reads a shell that cannot `ls` as a broken shell, and the cause is not
the server's environment but the child's: Git Bash's coreutils live in
`<git>/usr/bin`, which a native `PATH` (`C:\Windows\system32`, `Git\cmd`,
`Git\bin`) never names. A terminal a person opens gets them from `/etc/profile`;
this shell is started `--norc --noprofile` and inherits nothing of the sort.

So `path` names them itself, as the shell spells them: an MSYS root is mounted at
`/`, so `/usr/bin` and `/bin` are right wherever Git is installed. They sit after
the home's `bin` -- the command layer still wins -- and before the inherited
entries, so that `find`, `sort` and `tar` mean the POSIX tools and not the
operating system's namesakes.

Each name appears once, first spelling wins. A handover hands the previous
shell's `PATH` on -- the successor is started by a shell, and inherits it -- so
the entries this adds would come back as inherited ones next time and the list
would grow by an entry per handover. It already had: two copies of the home's
`bin` and two of Git's `usr/bin` in one measured shell. Two spellings of one
directory are one name here, compared trimmed of a trailing separator and
case-folded, because on Windows they are the same directory.

Only for a shell. `native_path` is what a script's interpreter reads, and on Unix
nothing is added at all: there the tools a shell runs *are* the ones it inherited,
and an injected `/usr/bin` would put a distribution's copy ahead of whatever this
server was started with.

## Why `gongga-cli` and not `cmd`

`cmd` is the shorter name and the one SPEC uses for a harness command, but in
Git Bash it already resolves to `/c/Windows/System32/cmd`. A `PATH` entry that
shadows the operating system's shell would be a surprise nobody asked for; the
name that wins is the one the harness actually owns.

## install_pair and command

The directory is only half of it: an entry on `PATH` that holds nothing is a
shell with no command. The server therefore installs two programs into `<home>/bin`:
itself as `gongga-server`, and the relay a channel starts as `gongga-relay`. The
command itself is Python from the shipped project, so its two shims are written by
`command` without waiting for either binary to be hashed or copied.

Startup uses that split deliberately. After the home lock is claimed it starts
`install_pair` on a blocking task and prepares migration, the catalog and transcript
repair. The task first asks the operating system whether source and installed name the same
file. The normal warm path is a hard link, so file identity proves the bytes are shared
and both FNV hashes are skipped. A different file still uses the same FNV identity as
every other bundled install, hard-links when the filesystem permits it, and copies when
it does not. The shims are written separately on the startup thread, and the install is
joined before channel adoption or a resumed turn can resolve its relay. A clean warm
start therefore does not put two full binary hashes in front of the listener.

The pair is refreshed when it is not this build, not only created when missing. A
handover replaces the server, and a `bin` still holding yesterday's relay hands the
next channel a program from another build. A running copy cannot be replaced on
Windows: that start keeps the old one, and the next one replaces it. Half a program
is never visible: written beside, renamed in.

Not finding a source is a warning, not a refusal. Serving without a command still
serves; a server that refused to start would turn a missing file into an outage.

A channel runs the installed copy, not the source. `relay_for_channel` answers this
home's `bin`, and `Channels` keeps the home until the first launch rather than
resolving it during construction. That is what lets the pair install overlap the
catalog without two writers racing for the relay's name. The path is resolved once,
so a later rebuild cannot change the program that holds this server's channels. The
pair is held to `relay::PROTOCOL` rather than to the commit, and an explicit
`GONGGA_RELAY_BIN` still wins. See `server-channel.md`.

## GONGGA_CLI

Exported to every shell and script when the command was placed, as an absolute
path. `PATH` is enough for a shell, but a launcher or a script written by hand
should not have to trust a `PATH` that a shell may have rewritten -- and the
variable is what the skills already tell an agent to use.

## The peer's gongga-cli

A peer has no `GONGGA_HOME` to hang a path from: `GONGGA_CLI` is
`<device root>/bin/gongga-cli` (`<peer home>/.gongga/bin/gongga-cli`), a pair
`skill_env::prepare` writes into that device root's `bin` with `peer_cli` -- the same
two builders as this home's `bin`, not a second template. The shim's root word is
`GONGGA_SKILL_LIB`, the set root's runtime directory a peer skill's environment names:
it runs `uv run --project $GONGGA_SKILL_LIB python $GONGGA_SKILL_LIB/gongga_cli.py
"$@"`. The runner puts the uv directory first on every `Op::Open` child's PATH, which
is what lets the same `uv run` text work there.
