# protocol/lib.rs

## lib

The crate is deliberately dependency-light so the CLI does not inherit the
server's runtime. The wire layers:

* `frame` — the fixed 26-byte datagram header.
* `channel` — a reliable, ordered, fragmented message channel over UDP.
* `message` — the JSON event vocabulary the two peers speak.

## version_line

`version_line()` answers `--version` with the package version, one line for every
program. There is no compile-time checkout identity.

## PROTOCOL_VERSION

`PROTOCOL_VERSION` is the one number that says whether two programs can read each
other's messages. A harness is split across a network on purpose: the window on a
laptop, the server on the box that has the keys and the database. Upgrading one end
is the normal case, not an edge one, and it is safe exactly when the wire did not
change.

A refusal keys on `PROTOCOL_VERSION` alone; the protocol is at version 10 -- see
`docs/notes/protocol-message.md`.

## ServerInfo::home

Which home the server owns, so a client can tell it reached its own. Two homes on
one machine share the default port, and the key is the only other thing that
would stop the mistake -- so an exported `GONGGA_KEY`, or a home copied from
another, is enough for one home's client to drive the other's server, writing
sessions into the wrong database with no complaint.

The client reports it (`sink.note` with `LineKind::Error`) and still works: a
deliberate `connect_server` to another home is legitimate, and refusing would
make it impossible. What it must not be is silent.

`cwd` could have been read for this and is not: a server started by `evolve`'s
launcher is `exec`ed after a `cd` to the repository, so its `cwd` is not its home.
