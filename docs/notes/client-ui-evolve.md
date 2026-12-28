# Selective client/UI evolution

`evolve` stages independent binaries and can replace `server`, `client`, or `ui`.
The default remains `server`; `ui` implies `client`. Bundle distribution is not part
of the handover.

## Request path

`evolve swap` calls the native `request_evolve` command with the target TUI pid,
selected parts, and staged client/TUI paths. The server validates the
request and writes it through `Agent::log_event` as a free-form event-log record:

```json
{
  "owner": 1234,
  "parts": { "server": false, "client": true, "ui": false },
  "client": ".../gongga-client.exe",
  "tui": ".../gongga-tui.exe",
  "receipt": "C:/.../evolve-<stamp>-receipt.json",
  "phase": "C:/.../evolve-<stamp>-phase.json"
}
```

This reuses `Event::Record`; the wire protocol does not change. `receipt` and
`phase` are `null` (or omitted) when the caller asks for no outcome file.

### Owner resolution

`owner` may name any live `gongga-tui[.exe]` in the window's TUI chain: `stage`
defaults it to the server's `--parent` (the outermost console supervisor) and no
longer refuses a different live TUI `owner` than that `--parent`. Both `stage` and
`request_evolve` resolve it through `active_tui_owner` (`evolve.rs`) down direct
OS `gongga-tui` children from one process-table snapshot to the active leaf TUI.
A live `gongga-tui` whose OS parent is a `gongga-tui` is a UI-handoff successor
whose parent only supervises the console. More than one live TUI child at any
layer is refused as ambiguous rather than guessed. The record carries the leaf
pid, which is exactly the `--parent` of the client serving the active TUI.

Every client receives the broadcast, but only the client whose `--parent`
matches the resolved leaf `owner` acts on it. Before executing anything, the
client canonicalizes both paths, requires them to be beside one another, and
checks their program names.

### Outcome receipt and phase baton (`protocol::evolve`)

`receipt` names an absolute local file that does not exist yet (`request_evolve`
refuses an existing file). `write_receipt` serializes `{ok, pid, message}` to a
temporary file in the same directory and `hard_link`s it onto `path`: atomic
create-only-if-absent, so the first writer wins and an `ok` receipt is never
overwritten by a later failure or exit observation.

**Receipt invariant:** an `ok` receipt means the handoff successor is **ready**
at its staged protocol: a live pid, the client lock held, its runtime started,
and its own compiled `PROTOCOL_VERSION` is the staged build's protocol. It never
means "connected to the old server"; same-protocol and cross-protocol swaps use
the one meaning, and the new server starts after the old is cancelled.

`phase` names an absolute local phase file (`evolve-<stamp>-phase.json`) whose
JSON records the handoff's ordered steps and the session that asked for it:
`requested` (swap, before publishing the request) → `ready` (successor) →
`committed` (swap, immediately before the server cancel) → `served` (waiter
took the home and spawned the successor server) → `settled` (successor server
is serving and notifies the session) with `failed` recorded beside them when a
step refuses. Each transition is a temp file renamed onto the target; steps are
never erased, and `failed` never hides a `committed` step that was reached. The
phase file exists iff a phase-aware swap began the handoff; a handoff begun by
a build that predates phases carries no phase file.

`swap` removes its per-stamp receipt and phase files before proving, then polls
the receipt every 100 ms with no total deadline. Each poll re-resolves
`active_tui_owner` down the TUI chain instead of pinning the first leaf, so a
UI handoff's old supervisor and its successor leaf are both seen. It accepts
success only when `ok` is true and `pid` is still alive.

## Client-only handoff

The successor inherits the predecessor's standard streams. The predecessor writes
the successor pid into `client.lock`, then waits without reading or writing the UI
pipes. The successor adopts that lock and keeps the original `--parent`.

A client-only successor skips the runtime's initial server stop/spawn branch
(`--evolve-from` is set). The server's lifetime still belongs to the unchanged
TUI when server evolution was not selected. When server evolution was not
selected, the predecessor also passes its current server path through
`GONGGA_SERVER_BIN`; a later UI handoff therefore cannot accidentally start the
staged server binary.

The successor client is started with `--evolve-receipt <path>` and
`--evolve-phase <path>` when given. As soon as it holds `client.lock` and its
runtime is up — before any dial — it writes `ok: true` with its own pid and
advances the phase to `ready`; `write_receipt` being first-writer-wins makes
that permanent. `swap` treats that receipt as proof the client handoff is ready,
releases the lease and notices the outcome **without** cancelling the server
(unless `parts.server` is also set, in which case the server handover proceeds
below). The successor then dials on its own; on a successful connect it advances
the phase to `settled`.

If the handoff fails before that `ok` receipt (spawn failure, `client.lock`
handoff failure, or successor exit without a prior `ok` receipt),
`handoff_client` writes `ok: false` and calls `HomeLock::reclaim` to restore the
predecessor's lock (refusing a live third-party holder). The predecessor
**stays running with its old link** and draws an error note instead of exiting.
A `prepare` validation refusal also writes `ok: false` and keeps the old client.

## UI handoff

For a UI request the client sends the local `RenderMessage::Evolve` control frame.
The TUI keeps the alternate screen and raw terminal, stops its input reader, and
lets the old client exit normally. On Windows the reader owns a non-inherited
duplicate of stdin and waits on that handle, so it can be stopped and joined
without touching the original handle the successor will inherit. The staged TUI
then attaches to the existing alternate screen instead of entering a new one or
restoring the shell buffer. A visible cover's protocol and cell measurement travel
with the handoff, so the successor does not start a second terminal capability
query that could compete for input. The old process remains alive only as the
console supervisor until the successor exits, so the shell and console host keep
waiting on the original process without a second reader stealing keys, mouse
events or terminal capability replies.

The draft and byte cursor travel in `GONGGA_TUI_DRAFT` and `GONGGA_TUI_CURSOR`. The
successor restores them before its first event wait. Cover visibility travels with
the handoff as well: a cover the operator dismissed stays dismissed, while a cover
still visible at the handoff is shown again.

When `server` was not selected (`request.server == false`): if the old server
belonged to the TUI, normal client shutdown cancels it and keeps the pending
turn. The successor TUI starts its child client with `--evolve-from <old client
pid>`, `--evolve-spawn-server` and `--evolve-phase <path>`; that client adopts
`client.lock`, starts the same server binary (pinned via `GONGGA_SERVER_BIN`)
with the new TUI as `--parent`, and passes the handoff baton to it as
`GONGGA_EVOLVE_PHASE`. The old server died with the handoff, so no swap worker
is left to report the outcome: the successor server settles the baton when it
binds — it records `settled`, releases the lease the handoff still holds and
notices the session `swap` recorded. A remote or unowned server is left
running: the successor client adopts it without starting one, and the old
server's swap worker notices the outcome as in a client-only handoff.

When `server` **was** selected (`request.server == true`): the server is being
handed over by `evolve swap`'s waiter, so the old client skips `open.cancel()` on
its way out (`server_owned_by_swap`), and the successor TUI starts its child
client with `--evolve-wait-server` and `--evolve-from <old client pid>`. That
client adopts `client.lock` through `HomeLock::acquire_inherited` (waiting for
its predecessor's handoff or exit instead of failing on a live holder), skips
the runtime's initial server stop/spawn, and dials the still-running old server.
When its runtime is ready (lock held, before any dial), it reports the local
`RenderMessage::EvolveReady { protocol }` frame; the successor TUI writes the
`ok` receipt with its own TUI pid and advances the phase to `ready`.
The supervisor TUI's exit from `child.wait()` writes `ok: false` only if no
receipt was written yet — first-writer-wins makes it a no-op after success. With
the receipt in hand, `swap` verifies waiter liveness and fresh heartbeat, writes
`committed` to the phase file, notices the session with `continue_turn = false`,
and calls `cancel(keep_alive = true)` on the old server. The waiter then checks
that the owning window is alive and the phase is `committed`, takes the home,
records `served`, and starts the staged server; the successor client redials it
automatically, and the successor server records `settled` and notices the
session once it is serving. The successor server carries the old
`--parent` (the still-living outer console supervisor TUI) and its own
`PROTOCOL_VERSION` as `--parent-protocol` (rewritten by `waiter.rs`) so it
follows that window instead of unfollowing a mismatched protocol number.

## Settled belongs to the successor server

`settled` is the step that carries the outcome notice, so exactly one process
may write it per handoff: the successor server (the waiter's, or the one a
`--evolve-spawn-server` client starts). It records `settled` once it binds and
notices the session the phase names. The successor client and the successor TUI
advance `settled` on connect only when no successor server will do it — a
client-only handoff, or a UI handoff over a server that stays up — which keeps
an early connection from silencing the notice. The successor server also
releases an `evolve-lease` that still names its stamp, so a client/UI handoff
whose swap worker died with the old server leaves no abandoned lease behind.

## Cross-protocol protection

- `dial` reads `Hello.protocol` from raw greeting JSON before `decode_server`, so
  a greeting whose `ServerInfo` shape changed still fails cleanly. A protocol
  other than this client's `PROTOCOL_VERSION` is
  `DialFailure::ProtocolMismatch`: the window keeps running, keeps its draft and
  stays closable with Ctrl+Q instead of dying on a decode error.
- A handoff successor waits quietly for its successor server. While
  `--evolve-wait-server` is set, an expected protocol mismatch or a no-listener
  gap is silent retrying with one stable waiting status; the ordinary mismatch
  note is coalesced per message class instead of repeated on every 250 ms
  attempt. Once the old server is cancelled and the successor binds, the
  successor client connects and the window resumes.
- `swap` always queries the staged server's `gongga-server --protocol-version`
  (a supervisor-free, home-free query flag in `main.rs` and
  `supervise::answers_alone`). A client/UI-only swap whose staged protocol
  differs from the running server's `PROTOCOL_VERSION` is refused: a non-server
  handoff cannot replace the server the new client must speak to. A server-only
  swap whose staged protocol differs is refused unless `parts.client` is also
  selected, because it would strand the window's incompatible client. With
  `server` selected, both same-protocol and cross-protocol handoffs use the
  ready receipt above: the window moves first, its old server is cancelled after
  `committed`, and the successor server starts before any connection is needed.
  `stage` builds all four binaries from one checkout, so staged server and
  staged client speak the same protocol.

## Failure direction

- Missing paths, an existing `receipt` path, or a dead/non-TUI/ambiguous owner
  leave the old processes up and are refused by `request_evolve`.
- A failed client-only handoff kills any just-started lock-less successor, writes
  `ok: false` (never overwriting an `ok` receipt), reclaims `client.lock` for the
  predecessor and leaves the predecessor serving the window.
- A failed server+client swap before `ready` never cancels the old server; the
  failure is recorded (`ok: false` receipt and phase `failed`) and the owner
  remains the process the wait loop re-resolves. The swap records `committed`
  only immediately before its cancel, and the waiter takes the home only while
  the owning window is alive and either the phase reached `committed` or — for a
  handoff begun before phase files existed — an `ok` receipt with a live pid
  proves the old swap committed. Otherwise the waiter withdraws without taking
  the home. When no server part holds the lease, a failed non-server `swap`
  releases the lease so a later stage is not blocked.
- A UI successor that cannot start leaves the terminal restored by the failed
  process or its supervisor; it never runs two renderers over the same raw-mode
  console, and its supervisor writes `ok: false` and a `failed` phase step if
  the successor never became ready.
- `evolve swap` still requires the server successor to be started detached, heartbeat-fresh,
  outside the cancelled job, and able to run `--dry-run` on a SQLite-consistent copy
  of the home before server cancel.

## Verification

`scripts/client_ui_evolve_selftest.sh` starts one real TUI in a ConPTY with a temporary
home and kernel-assigned UDP port. In that one lifecycle it checks:

1. `client`: client lock pid changes; TUI and server pids stay the same.
2. `ui` twice (cover visible, then dismissed): a successor TUI appears, the client lock
   changes again, and the owned server restarts with the old binary and `--parent` set
   to the new TUI. The captured handoff output must not contain `LeaveAlternateScreen`
   before the successor's first frame. After the two handoffs an outer TUI supervisor
   is the ancestor of the active leaf TUI.
3. Outer-owner `client` with `receipt`: naming the original outer TUI pid resolves to
   the active leaf client, writes an `ok` receipt naming a live pid equal to the new
   `client.lock` pid, and keeps the active leaf TUI and server pids.
4. Failing `client` handoff with `owner` = outer TUI pid: a staged `gongga-client.exe`
   (a copy of `gongga-server`, which exits in clap on client flags) writes `ok: false`,
   leaves the old client, TUI and server alive, and reclaims `client.lock` to the old
   client pid. A follow-up good `client` handoff with the outer owner then succeeds.
5. `gongga-server --protocol-version` prints the numeric `PROTOCOL_VERSION` without
   touching a home.

`scripts/server_dry_run_selftest.sh` covers the server preflight: it keeps a source
SQLite connection open in WAL mode, snapshots the home the same way `evolve/snapshot.rs`
does (SQLite backup API plus the tree without runtime claim files), runs the
successor's `--dry-run` twice on the copy, and checks that only the copy reaches
version 24 with its append-only trigger restored and no `server.lock`/`server.http`.

The script removes only processes whose pids it recorded from its own status/lock
files and deletes its worktree-local home. It starts with the real cover, dismisses
it with a key, and after UI handoff verifies that the successor keeps the cover
closed and reads a real `Ctrl+Q` from the pseudo-console. PID and lock checks alone
cannot see two `EventStream`s competing for one console.
