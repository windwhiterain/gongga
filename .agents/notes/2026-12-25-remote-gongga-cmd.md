# Remote gongga commands

Session `remote_skill_cmd`, branch `feature/remote-gongga-cmd` in worktree
`.worktrees/remote-skill-cmd`. Status: implemented (user chose A, the runner-bridged
loopback HTTP door).

## User's instruction

"现在远端也能运行skill cmd了，需要在远端上支持gongga 往server发cmd"

After `feature/skill-env-unify` a peer skill runs on its peer in the session skill set,
but `gongga.connect()` inside a peer process has no server endpoint: the peer skill's
environment carries only `GONGGA_SKILL`, `GONGGA_SKILL_LIB`, `PYTHONPATH` and
`GONGGA_SESSION` (`docs/notes/server-tools-skill.md`, "Where it runs"), the HTTP command
door binds loopback only (`crates/server/src/config.rs:705-706`), and the key never
leaves this machine. This task is to make a peer skill's `gongga.connect()` -- and the
`gongga_cli.py` that shares `gongga.py` -- reach this server's command layer.

## What exists (for design)

- The command door is loopback HTTP/1.1: `GET /hello` (key-gated; catalog, server info,
  http address) and `POST /cmd` (`{name, args, skill}` plus `X-Gongga-Session` /
  `X-Gongga-Label`), `crates/server/src/net_http.rs`. Its address is
  `GONGGA_HTTP` in every session shell env and `<home>/server.http`.
- `gongga.py` reads `GONGGA_HTTP`, `GONGGA_KEY` (else `<GONGGA_HOME>/server.key`),
  `GONGGA_SESSION`; `Client` speaks `http.client` HTTP to that endpoint.
- A peer is reached by one `Runner` child process over stdio JSON lines
  (`crates/server/src/remote/protocol.rs`, PROTOCOL 6). `Op::Open` gives a shell on the
  peer; `Event::Out`/`Event::End` stream its output; every answer is a `Reply` by `id`.
- The peer skill env is built in `crates/server/src/tools/skill.rs::run_found`
  (peer branch: `PYTHONPATH`, then `GONGGA_SKILL_LIB`, `GONGGA_SKILL`, `GONGGA_SESSION`).
  `tools/skill_env.rs::ptc_kernel` builds the peer PTC kernel env the same way
  (`GONGGA_PTC_SKILLS`, `GONGGA_AGENTS_HOME`, `GONGGA_SESSION`,
  `UV_PROJECT_ENVIRONMENT`).

## Design choices

### A. Runner-bridged loopback HTTP door (recommended)

The server already holds a live, authenticated stdio connection to the peer. Use it as
the route: the runner (on the peer) opens a loopback-only HTTP listener, the server
answers from `net_http`'s command implementation by sending answers back through the
same connection. `gongga.py` does not change: the peer skill env gets
`GONGGA_HTTP=127.0.0.1:<runner-side port>` and `GONGGA_KEY=<a per-connection token>`,
and the ordinary HTTP wire is spoken end to end.

Shape:

- New runner protocol op (PROTOCOL 7): ask the runner to open an HTTP door; it answers
  its loopback address and a random token. Or the greeting carries a door made at
  startup.
- A door request is an event to the server; server calls the same `dispatch` as
  `net_http::route` with the caller session from `X-Gongga-Session`, and returns
  `{ok, message, data, rows}` as the HTTP response. Server config and the real
  `server.key` do not change.
- Lifetime: one door per runner connection (one remote has one shared connection); the
  token dies with it.

Pros: no new listening surface and no new configuration; the real key never crosses;
works wherever the runner works (SSH, direct); same response schema as local
`gongga.connect()` by construction. Cons: protocol bump, code in protocol/transport/
runner plus a small HTTP server in the runner (hyper is already a server dependency).

### B. Make the HTTP door network-reachable (the old Phase 2 wording)

Remove `config.rs`'s loopback guard, bind to a configured interface, and hand a peer
skill `GONGGA_HTTP` = a server address plus `GONGGA_KEY` = the real server key.

Pros: the smallest code change; existing HTTP route unchanged. Cons: assumes the peer
can reach the server by TCP (SSH-only setups cannot); opens a network-facing listener
that the one master key guards; the key leaves this machine; needs a new
configured/reported host name. The existing note calling the key/loopback limitation
"accepted" would be reversed.

### C. ssh `-R` forward of the server's loopback HTTP port

Add a remote forward to the ssh runner command and put the allocated port in
`GONGGA_HTTP`. Pros: the existing HTTP door is reused with no protocol change. Cons:
needs sshd port forwarding permission (often off), allocated-port parsing is ssh-version
dependent, no direct-endpoint equivalent, another per-connection port. Not recommended.

## Recommendation and open questions

Recommend A. Questions for the user before implementing:

1. A vs B vs C (or another route you have in mind)?
2. If A: door per runner connection (shared by sessions on that peer) or per skill
   call? Per connection is simpler and still bounded by the connection.
3. Should a peer command count as `Origin::Client` for the session, and should the
   current session's mode rules (chat/read/all) apply unchanged?
4. Any commands to refuse on a peer side call, or all of the command layer?

## User's decision

"好，A" — the runner-bridged loopback HTTP door, one door per runner connection.

## Implementation result

- `remote/protocol.rs`: `PROTOCOL` 7 adds `Event::Hello.http: Option<HttpDoor>`
  (`endpoint`, `key`), `Event::HttpRequest` and `Op::HttpReply`.
- `remote/runner.rs`: `serve_stdio` binds a `127.0.0.1:0` listener, mints a uuid token,
  and serves `GET /hello` / `POST /cmd` under it; a request is an `Event::HttpRequest`
  answered by `Op::HttpReply`.
- `remote/transport.rs`: saves the door from the greeting; an `HttpRequest` goes to
  `net_http::submit_peer` and its answer back as `Op::HttpReply`.
- `net_http.rs`: `answer_peer` shares `hello_value` and `command_answer` with the local
  HTTP door; `Origin::Peer { label, session }` is its origin; `submit_peer` is a queue so
  the transport reader never waits for a command.
- `space.rs::http_door` → `Runner::http_door`; `tools/skill.rs::run_found` and
  `tools/skill_env.rs::ptc_kernel` put `GONGGA_HTTP` and `GONGGA_KEY` (the connection
  token) in a peer skill/kernel env. `server.http_bind` stays loopback-only.
- Docs: `server-remote.md`, `server-tools-skill.md`, `server-skill-env.md`.
- `scripts/remote_skill_selftest.sh`: new `call_server` peer function calls `ls_skill`
  through `gongga.connect()` over the door and asserts the answer.
- Verification at HEAD is in `.dev/verify/<sha>-remote-gongga-cmd.json`.
