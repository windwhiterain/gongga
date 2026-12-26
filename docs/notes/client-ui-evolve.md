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
  "receipt": "C:/.../evolve-<stamp>-receipt.json"
}
```

This reuses `Event::Record`; the wire protocol does not change. `receipt` is
`null` (or omitted) when the caller asks for no outcome file.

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

### Outcome receipt (`protocol::evolve`)

`receipt` names an absolute local file that does not exist yet (`request_evolve`
refuses an existing file). `write_receipt` serializes `{ok, pid, message}` to a
temporary file in the same directory and `hard_link`s it onto `path`: atomic
create-only-if-absent, so the first writer wins and an `ok` receipt is never
overwritten by a later failure or exit observation. `swap` removes its per-stamp
receipt before publishing `request_evolve` and then polls it every 100 ms with no
total deadline, ending on the receipt or on `!alive(owner)`. It accepts success
only when `ok` is true and `pid` is still alive.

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

The successor client is started with `--evolve-receipt <path>` when `receipt` was
given. On its first successful `dial` it writes `ok: true` with its own pid and
the message; `write_receipt` being first-writer-wins makes that permanent.
`swap` treats that receipt as proof the client handoff succeeded, releases the
lease and notices the outcome **without** cancelling the server (unless
`parts.server` is also set, in which case the server handover proceeds below).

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
belonged to the TUI, normal client shutdown cancels it and keeps the pending turn.
The successor TUI starts the same server binary (pinned via `GONGGA_SERVER_BIN`)
and resumes; a remote or unowned server is left running.

When `server` **was** selected (`request.server == true`): the server is being
handed over by `evolve swap`'s waiter, so the old client skips `open.cancel()` on
its way out (`server_owned_by_swap`), and the successor TUI starts its child
client with `--evolve-wait-server`. That client skips the runtime's initial
server stop/spawn and dials the still-running old server (protocol-guarded below).
Once that client reports a server link (`RenderMessage::Server { label: Some(_) }`),
the successor TUI writes the `ok` receipt with its own TUI pid.
The supervisor TUI's exit from `child.wait()` writes `ok: false` only if no
receipt was written yet — first-writer-wins makes it a no-op after success. With
the receipt in hand, `swap` verifies waiter liveness and fresh heartbeat,
notices the session with `continue_turn = false`, and calls `cancel(keep_alive =
true)` on the old server. The waiter then takes the home and starts the staged
server; the successor client redials it automatically. The successor server
carries the old `--parent` (the still-living outer console supervisor TUI) and
its own `PROTOCOL_VERSION` as `--parent-protocol` (rewritten by `waiter.rs`) so it
follows that window instead of unfollowing a mismatched protocol number.

## Cross-protocol protection

- `dial` reads `Hello.protocol` from raw greeting JSON before `decode_server`, so
  a greeting whose `ServerInfo` shape changed still fails cleanly. A protocol
  other than this client's `PROTOCOL_VERSION` is `DialFailure::Temporary` with an
  explicit `wire protocol mismatch` message: the window keeps running, keeps its
  draft and stays closable with Ctrl+Q instead of dying on a decode error.
- `swap` runs staged `gongga-server --protocol-version` (a supervisor-free,
  home-free query flag in `main.rs` and `supervise::answers_alone`) before the
  dry run. A staged server whose protocol differs from the running server's
  `PROTOCOL_VERSION` is refused unless `parts.client` is also selected, because
  a server-only swap would strand an incompatible client on a new server.
  `stage` builds all four binaries from one checkout, so staged server and
  staged client speak the same protocol.

## Failure direction

- Missing paths, an existing `receipt` path, or a dead/non-TUI/ambiguous owner
  leave the old processes up and are refused by `request_evolve`.
- A failed client-only handoff kills any just-started lock-less successor, writes
  `ok: false` (never overwriting an `ok` receipt), reclaims `client.lock` for the
  predecessor and leaves the predecessor serving the window.
- A failed server+client swap (failed `ok` receipt or owner exit before receipt)
  never cancels the old server; when no server part holds the lease, a failed
  non-server `swap` releases the lease so a later stage is not blocked.
- A UI successor that cannot start leaves the terminal restored by the failed
  process or its supervisor; it never runs two renderers over the same raw-mode
  console, and its supervisor writes `ok: false` if the successor never connected.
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
