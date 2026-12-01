# LSP as a standalone system daemon

2026-12-02. This replaces the Rust-kernel LSP design in
`2026-12-01-lsp-plan.md`. The earlier design is rejected: a native server command that
waits for a language server violates the rule that server commands must not block, and
an async imitation inside the Rust kernel would be a second protocol stack with no user
outside Gongga.

The approved direction is a system-level LSP daemon per project and language. The Python
skill creates, attaches to and closes that daemon. Other harnesses and IDEs use the same
daemon, so they share the language server process, its open documents and its diagnostics.

## 1. Shape

```text
project + language
        |
        v
standalone LSP daemon --------------------------+
  - owns the language server process             |
  - owns document text and versions              |
  - multiplexes clients and requests             |
  - stores diagnostics                           |
        |                                       |
        +--> Gongga `lsp` skill (create/close)   |
        +--> other harness Python/CLI client     |
        +--> IDE stdio proxy                     |
```

One daemon serves one canonical project root and one language. A workspace member uses
the workspace root, as the approved manifest rule already says. The daemon is lazy: the
first `create` starts it, and later callers attach to the same process.

The daemon is not a Gongga server channel, a session child or a relay program. It lives
at the system layer and outlives Gongga server restarts, session deletion and tool
channel cancellation.

## 2. Components

### 2.1 Community package

The community repository `gongga-agents` owns the machine-independent implementation:

```text
gongga-agents/
  language-servers.toml
  gongga_lsp/
    __init__.py
    registry.py       # project/language key, registry files, process identity
    daemon.py         # the standalone daemon
    client.py         # synchronous and asynchronous clients
    cli.py            # gongga-lsp create/close/request/proxy
    proxy.py          # stdio LSP facade for an IDE
    protocol.py       # JSON-lines daemon protocol
```

The package is importable by the shipped skill and installable by another harness. The
language server registry remains the approved single hierarchy:

```toml
[languages.rust]
manifests = ["Cargo.toml"]
ls = [{ name = "rust-analyzer", command = ["rust-analyzer"] }]
```

A project may name one candidate in `.agents/lsp.toml`; otherwise candidates are tried
in order. Project discovery walks manifests up to the checkout root. The project file
itself is read only in the project root.

### 2.2 Shipped skill

`ship/skills/lsp` is a thin lifecycle package. It publishes only:

```python
create(project: str, language: str, cwd: str | None = None) -> dict
close(project: str, language: str, cwd: str | None = None) -> dict
```

`create` is idempotent and nonblocking: it returns the live daemon's identity when one
exists, or spawns the daemon and returns its identity with `state: starting`. `close`
is also nonblocking: it signals the daemon and returns `stopping` or `stopped`.

No LSP function is registered as a Gongga tool row or declared command. Typed operations
are not skill commands; they belong to the system client/CLI in section 2.1.

### 2.3 System CLI and other harnesses

The community package installs `gongga-lsp`:

```text
gongga-lsp create --project <root> --language rust
gongga-lsp wait-ready --project <root> --language rust
gongga-lsp request --project <root> --language rust <method> <params-json>
gongga-lsp rename --project <root> --language rust <path> <line> <new-name>
gongga-lsp close --project <root> --language rust
gongga-lsp wait-closed --project <root> --language rust
gongga-lsp proxy --project <root> --language rust
```

`request` reads and syncs any file document named by its params before sending the
method. `rename` is the system-level write operation: it computes the UTF-16 position,
syncs the file, asks `prepareRename` when supported, applies the returned workspace edit
and reports the changed files.

A Gongga agent uses `exec` for a request when it wants channel waiting:

```json
{
  "bin": "gongga_cli",
  "args": ["{\"name\":\"create\",\"skill\":\"lsp\",\"args\":{\"project\":\"...\",\"language\":\"rust\"}}"],
  "id": "/lsp/create/rust",
  "wait": 0
}
```

The actual LSP request is a system CLI process, not a server command:

```text
gongga-lsp request --project <root> --language rust textDocument/definition <params>
```

Other harnesses call the same CLI or import `gongga_lsp.client`.

### 2.4 IDE proxy

An IDE normally expects to spawn a stdio language server. `gongga-lsp proxy` is that
stdio process:

1. the IDE launches the proxy with a project and language;
2. the proxy attaches to the daemon, creating it when necessary;
3. LSP frames from IDE stdin become daemon protocol messages;
4. daemon responses and notifications become LSP frames on IDE stdout.

The proxy holds no document state of its own. The daemon is the one language server
process and the one document-version authority, so the IDE and Gongga see the same text
and diagnostics.

## 3. Daemon protocol

The daemon listens on loopback TCP at a kernel-assigned port. Every connection carries a
per-daemon token from the registry file. Messages are JSON lines; the actual language
server keeps standard LSP `Content-Length` framing on its private stdio pipes.

### 3.1 Client to daemon

```json
{"type":"hello","token":"...","client":"gongga","protocol":1}
{"type":"sync","uri":"file:///...","language_id":"rust","text":"..."}
{"type":"request","id":7,"method":"textDocument/definition","params":{}}
{"type":"notify","method":"textDocument/didChange","params":{}}
{"type":"subscribe","events":["diagnostics","server_exit"]}
{"type":"shutdown"}
```

`sync` sends the whole document. The daemon hashes the bytes, keeps the version when the
text is unchanged, and otherwise assigns the next version and sends `didOpen` or
`didChange` to the language server. The answer is the document version the request will
use.

`request` ids are scoped to the client connection. The daemon assigns the real LSP id,
keeps the mapping, and routes the response back to the right client.

### 3.2 Daemon to client

```json
{"type":"hello","pid":123,"server":"rust-analyzer","project":"...","language":"rust"}
{"type":"synced","uri":"file:///...","version":4}
{"type":"response","id":7,"result":{}}
{"type":"response","id":7,"error":{"code":-32602,"message":"..."}}
{"type":"notification","method":"textDocument/publishDiagnostics","params":{}}
{"type":"event","event":"server_exit","exit":1}
```

Notifications are broadcast to subscribers. Diagnostics are also kept by the daemon as
the last publish per document, so a new client can ask for the current view without
waiting for a duplicate publish.

### 3.3 Concurrency

The daemon has one writer to the language server. Client requests may be in flight at
the same time; responses are demultiplexed by the assigned LSP id. Document sync and the
request that names the document are one ordered act, so a request never computes a
position against text the server has not been told.

A client disconnect removes its subscriptions and pending response waiters. It does not
stop the daemon, the language server or another client's work.

## 4. Registry and directory layout

The registry is user-local and outside the project, so it never dirties a checkout:

```text
Windows:
  %LOCALAPPDATA%/gongga/lsp/<key>/daemon.json
  %LOCALAPPDATA%/gongga/lsp/<key>/daemon.lock
  %LOCALAPPDATA%/gongga/lsp/<key>/daemon.log
  %LOCALAPPDATA%/gongga/lsp/<key>/server.log

Unix:
  $XDG_CACHE_HOME/gongga/lsp/<key>/...
  ~/.cache/gongga/lsp/<key>/...
```

`<key>` is the hex SHA-256 of the canonical project root, a NUL byte and the language
id. The registry file contains:

```json
{
  "protocol": 1,
  "project": "C:/work/project",
  "language": "rust",
  "server": "rust-analyzer",
  "pid": 123,
  "process_started_at": 1796130000000,
  "endpoint": "127.0.0.1:49216",
  "token": "...",
  "created_at": 1796130000000
}
```

`daemon.lock` makes one start per key atomic. A stale lock is recovered only after the
recorded pid and start time no longer match a live process. The token is checked on
every connection; registry and lock files are created with user-only permissions where
the platform supports it.

## 5. Lifecycle

### Create

1. Resolve the project root and language from manifests and `.agents/lsp.toml`.
2. Take the per-key start lock.
3. Read the registry. If its pid, start time and endpoint are live, attach and return it.
4. Otherwise remove the stale registry, choose the configured candidate and start it.
5. Start the daemon as a detached system process.
6. Return the daemon identity immediately with `state: starting`. The daemon starts
   the language server, performs `initialize` with `processId: null`, writes the
   ready registry and answers `wait-ready`.

A candidate that cannot start or does not finish `initialize` gives way to the next
candidate. A project-named candidate is the only one tried.

### Close

1. Read the registry and verify the daemon identity.
2. Send `shutdown` and return immediately with `state: stopping`.
3. The daemon sends LSP `shutdown`, then `exit`, and terminates its child.
4. `wait-closed` waits for that identity to disappear. If the daemon does not exit,
   stop the exact recorded pid after verifying its start time; never scan by image
   name.
5. Remove the registry only when that identity is gone.

There is no idle timeout and no automatic budget. A daemon lives until `close`, a fatal
server exit or system shutdown.

### Gongga and channel cancellation

Deleting a Gongga session, cancelling a turn or deleting an `exec` channel does not
close the daemon. Those actions stop only the client that was waiting. `close` is the
explicit system-level valve.

### Server failure

If the language server exits, the daemon records the exit, notifies subscribers and
exits. The next `create` sees a dead registry entry and starts a new daemon. A request
that was in flight receives the server's exit as an error.

## 6. Configuration and discovery

The community `language-servers.toml` remains the only public registry. A machine's path
or preference is a commit on that clone's `local` branch, as before.

The daemon does not read Gongga's `config.toml`. Another harness can point at the same
community clone with `GONGGA_AGENTS_DIR`, or install the community package and use its
default registry path.

Project discovery is by manifest, never by file extension. `.agents/lsp.toml` is read in
the project root and nowhere above it.

## 7. Migration from the Rust design

The Rust LSP code is merged locally but has not been pushed or published. It is replaced
before release rather than kept as a second implementation.

1. Delete `crates/server/src/lsp/` and the `lsp_request`, `ls_lsp` and `del_lsp` command
   handlers and catalog rows.
2. Delete `language_servers`, `lsp_documents` and `lsp_diagnostics` from the schema and
   migrations. Remove the sessionless-channel support if no remaining caller uses it.
3. Keep the relay's split-stream support and protocol 2; it is an ordinary channel
   capability and does not emulate LSP.
4. Remove the LSP clauses from SPEC and the Rust LSP notes. Record the rejected design
   in this note instead of leaving two sources of truth.
5. Return content and build protocol to 19 if no other protocol-20 requirement remains.
   Protocol 20 was introduced only for the Rust LSP commands and has not shipped.
6. Rewrite `ship/skills/lsp` as the two-function lifecycle wrapper. Keep its generated
   schema, but register no tool row and no declared command.
7. Add the community daemon, client, CLI and IDE proxy package under `gongga-agents`.
8. Update `AGENTS.md` and the community README to name the daemon and its registry.
9. Verify with real processes and record measurements under `.dev/verify/<sha>-lsp.json`.

No test or selftest script is written, per the superior's standing verdict.

## 8. Verification

Each observation uses a temporary project and the real system registry. No test touches a
live Gongga home or a user's language server.

| observation | proof |
| --- | --- |
| lazy create | no daemon before `create`; one registry row and one language server pid after |
| shared process | two clients receive the same daemon pid and language server pid |
| document sync | a write by one client is visible to the other without restarting the server |
| diagnostics | a publish from the server reaches both subscribers and is retained for a late client |
| IDE proxy | a stdio proxy attaches to the existing daemon pid and answers an LSP request |
| Gongga restart | stopping and starting the Gongga server leaves the daemon pid alive |
| close | `close` ends the exact daemon and language server pids and removes the registry |
| candidate order | a missing first candidate falls through; a project-named missing candidate refuses |
| no server-command blocking | all Gongga calls return while the daemon request is still running |
| cancellation | deleting a client channel stops only that client; the daemon and other clients remain |

Implementation status: the Rust LSP module, commands and tables are removed; the shipped
skill is a nonblocking `create/close` wrapper; protocol is back to 19. The community
package is implemented in
`C:/Users/17124/.agents/gongga-agents/.worktrees/lsp-daemon` and remains uncommitted
because the public pre-commit price gate is unresolved. `ship/main` is held at
`d24d8ee` so the live home cannot install the wrapper before the community package is
ready.

Observed with real `rust-analyzer`: two clients shared one daemon and server pid;
document sync assigned version 1; workspace symbol lookup found the fixture;
definition returned the declaration; references returned both occurrences; rename
changed both occurrences; the IDE proxy answered `initialize` and
`textDocument/documentSymbol` without stopping the daemon; `wait-closed` returned
only after both exact pids were gone. Fake-language-server processes additionally
covered diagnostics retention, candidate fallback, client cancellation and close
during initialization. An actual Gongga server restart was not exercised.

The earlier Rust observations in `.dev/verify/d9e835e7-lsp.json` and
`.dev/verify/2655a0ee-lsp.json` remain historical measurements of the rejected design.

## 9. Deliberate limits

- The first daemon runs on the project's machine. A peer project needs the same system
  package on that peer; the Rust kernel does not simulate a remote daemon.
- One daemon is one language server process per project and language. There is no idle
  stop.
- The daemon registry is user-local. Another user does not inherit it.
- The IDE facade is a stdio proxy; an IDE that cannot launch a proxy cannot attach to the
  loopback daemon directly.
- The daemon protocol is versioned independently of Gongga's content protocol.
