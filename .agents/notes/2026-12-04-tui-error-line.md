# TUI error rows and the one-row command contract (2026-12-04)

## Objective

User reported:

- the session `error` line was not rendered;
- the non-session command area stacked several `cmd_result` lines even though SPEC gives `last cmd | cmd_result` one row;
- `send_message` still seemed absent from the trajectory and window.

Constraints: no new Rust tests, no panicking code, builds only through `cargo`, no `SPEC.md` edit, isolated runtime homes.

## Observed root causes and findings

- `Agent::write_error` stored an `error` row but published only an unindexed `Event::Log`; the client drew that as a status note, not as the row. `commands::row_event` replayed errors the same way.
- The previous command-row fix incorrectly appended each answer below its command. SPEC's non-session area is one line: the command while it runs, then its answer replacing it.
- `send_message` storage and rendering were not reproduced as broken. The live question was present at `tui` index `842` as an `inject` row. Isolated probes passed for the first row, a message queued during a streaming turn, and plain prose with a sticky session. A queued message is delivered at the next step boundary, as SPEC requires.

## Changes

- `Event::Log` gains an optional `index`. Unindexed logs remain status news; an indexed session log is drawn as its stored transcript row and participates in client interval bookkeeping.
- Live and replayed `error` rows carry their transcript index.
- `Client::answer` replaces the one command row again. The renderer still avoids giving that row to an empty streaming reservation.
- Documentation distinguishes indexed transcript logs from notes and restates the one-row command contract.

## Verification

Evidence: `.dev/verify/9af0656c-tui-error-line.json`.

- `cargo check` across protocol/server/client/TUI: exit 0.
- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `test-layout-check`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Session error probe: exit 0; final grid drew `! main: failed to model request: HTTP 400 ...`.
- Single command-row probe: exit 0; after two `set_render` commands only `render block_size = 3, box_edge = 2` remained.
- Three `send_message` probes: exit 0; first, queued, and plain-prose rows all rendered.
- `comments-check`: exit 1 on both final baseline `e4bb59c3` and this branch with the same 129 per-file violations; none added.
- `bash scripts/ship.sh --check`: exit 3 because `origin` did not answer; content and build both declare protocol 22.

## Unresolved

- The live TUI must be restarted after this build is merged to load the new client/server binaries.
