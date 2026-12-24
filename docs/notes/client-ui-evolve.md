# Selective client/UI evolution

`evolve` stages independent binaries and can replace `server`, `client`, or `ui`.
The default remains `server`; `ui` implies `client`. Bundle distribution is not part
of the handover.

## Request path

`evolve swap` calls the native `request_evolve` command with the target TUI pid,
selected parts, staged build, and staged client/TUI paths. The server validates the
request and writes it through `Agent::log_event` as a free-form event-log record:

```json
{
  "owner": 1234,
  "parts": { "server": false, "client": true, "ui": false },
  "build": "...",
  "client": ".../gongga-client.exe",
  "tui": ".../gongga-tui.exe"
}
```

This reuses `Event::Record`; the wire protocol does not change. Every client receives
the broadcast, but only the client whose `--parent` matches `owner` acts on it.
Before executing anything, the client canonicalizes both paths, requires them to be
beside one another, checks their program names, and runs `--version` on each.

## Client-only handoff

The successor inherits the predecessor's standard streams. The predecessor writes
the successor pid into `client.lock`, then waits without reading or writing the UI
pipes. The successor adopts that lock and keeps the original `--parent`.

A client-only successor skips the runtime's initial server stop/spawn branch. The
server's lifetime still belongs to the unchanged TUI, so replacing the client must
not restart it. When server evolution was not selected, the predecessor also passes
its current server path through `GONGGA_SERVER_BIN`; a later UI handoff therefore
cannot accidentally start the staged server binary.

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

If the old server belonged to the TUI, normal client shutdown cancels it and keeps
the pending turn. The successor TUI starts the same server binary and resumes. If the
server is remote or unowned, it is left running. When `server` was selected, the
successor may use the staged server; otherwise `GONGGA_SERVER_BIN` pins the old one.

## Failure direction

- Missing paths, mismatched builds, or a different owner leave the old processes up.
- A client lock handoff failure kills the just-started successor before the old
  client exits.
- A UI successor that cannot start leaves the terminal restored by the failed
  process or its supervisor; it never runs two renderers over the same raw-mode
  console.
- `evolve swap` still requires the server successor to be started detached, heartbeat-fresh,
  outside the cancelled job, and able to run `--dry-run` on a SQLite-consistent copy
  of the home before server cancel.

## Verification

`scripts/client_ui_evolve_selftest.sh` starts one real TUI in a ConPTY with a temporary
home and kernel-assigned UDP port. It then runs two scenarios in that lifecycle:

1. `client`: client lock pid changes; TUI and server pids stay the same.
2. `ui`: a successor TUI appears, the client lock changes again, and the owned server
   restarts with the old binary and `--parent` set to the new TUI.
   The captured handoff output must not contain `LeaveAlternateScreen` before the
   successor's first frame.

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
