# webui/args.rs

`clap` builds the command line out of `client::Args`, so the connection flags
(`--server`, `--home`, `--client-home`, `--key`) are the client's own and this program
adds only `--bind` and `--instance`.

## parse()

The page never starts or stops a server: `client_only` is forced on after parsing. A
page is a viewer; one a phone opens must not spawn a server, nor tell one to leave, on
the machine that holds the home.

## --bind

Default `127.0.0.1:9701`. `0.0.0.0:<port>` serves the local network; the token is what
keeps that safe (`docs/notes/webui-server.md`). No address is refused here beyond what
`socket_addr` refuses.

## --instance

The old Web UI's rule: a plain name only, one directory under the client home, so two
hosts on one machine hold two client homes.
