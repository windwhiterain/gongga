# The command name had two writers

## Report

On 2026-12-26 two sessions that had just been handed off (`dangling-row` 12:55,
`agent-animation/benchmark` 13:01 UTC) answered every next request with

```
HTTP 400 Bad Request: Failed to parse the request body as JSON: input: trailing comma
```

and their handoff notes were lost. Three faults stacked: the request body's head
ended with a comma (fixed in `3075f046`), the note had nowhere to go, and the
handoff skill sent it by spawning `<home>/bin/gongga-cli` -- which, on this home,
was a `gongga-client` binary that answers:

```
gongga-client speaks the pipe protocol; a command belongs to gongga-cli
```

## Root cause: `crates/client/src/server.rs::install_commands`

`crates/cli` (the `gongga-cli` binary) was deleted in `e437b07b` (2026-11-05: "the
command line is the home's Python"). Since then the command is written into
`<home>/bin` by the **server** at startup: `shell_command::command` writes
`gongga-cli` (a `#!/bin/sh` shim) and `gongga-cli.cmd`.

The client kept its older duty. `install_commands` -- called by both `serve` and
`start` (the window's auto-start) -- placed `(SERVER, server)` **and**
`(COMMAND, this exe)` into `<home>/bin`. `COMMAND` is `gongga-cli`, and there is no
`gongga-cli` program any more (`crates/*/Cargo.toml`: the client's bin is
`gongga-client`), so the client installed **itself** under the command's name.

On Windows `bindir::install` writes `gongga-cli.exe` and removes the other spelling
(`gongga-cli`, the shim) -- "one directory holds one answer to the lookup `PATH`
does". `$GONGGA_CLI` is `<home>/bin/gongga-cli` without an extension, and
`CreateProcess` appends `.exe`, so a native start of the command (handoff's Python
`subprocess`) ran the client. A shell (bash) running the same path ran the shim, so
the fault read as "handoff only".

Measured on this home: `bin/gongga-cli.exe` and `bin/gongga-client.exe` were the
same file, written 2026-12-26 20:35:10 local -- inside the 12:32 UTC `evolve` that
replaced server, client and UI; the new window's client started the new server and
installed itself.

## Fix

- `crates/client/src/server.rs`: `install_commands` installs the server and the
  runner only (`install_server`); the command's name is not the client's to write.
- `crates/server/src/shell_command.rs::command_in`: on Windows, writing the shims
  drops a `gongga-cli.exe` beside them. No build makes that program, and it shadows
  both shims.

## What would have caught it

Any test that mentions `bin/gongga-cli` was written as "the shim" (`scripts/*selftest.sh`
run `$home/bin/gongga-cli ...` from bash, which picks the shim even when the `.exe`
is there). A check that a home's `bin/gongga-cli` is a text file after a client
start -- or that `GONGGA_CLI` starts the same way from a native caller -- is the
missing one.

## References

@file(docs/notes/client-server.md) @file(docs/notes/server-shell-command.md)
@file(crates/client/src/server.rs) @file(crates/server/src/shell_command.rs)
