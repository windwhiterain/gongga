# No automatic go-to-bottom

Date: 2026-12-28
Branch: `fix/no-auto-bottom`

## Report

The operator: sending a message made every session jump to the bottom, and
re-opening a session window did the same. Both were automatic pins the TUI wrote
on the operator's behalf:

- `Enter` in the input called `Panes::pin_newest`, pinning every event pane (all
  shown sessions and the command window) to its newest row.
- A `LineKind::User` row pinned its session window again when it arrived.
- `set_sticky_session`, a plain click on a session row and a header click pinned
  the pane they selected.
- `Panes::replace` forced `follow = true`, so a re-shown window (whose refill is a
  whole-run `Replace`) landed on its newest row.

## Contract

Only the operator's own gestures pin a pane: `Ctrl+Down` and the go-to-bottom
button (and the list's own bottom hint for the list). Sending a line, selecting a
session, clicking a header and re-showing a window leave every pane where its
reader left it.

`Panes::replace` carries a scrolled pane's reading row across a whole-run
replacement by transcript index: the block with that index keeps its screen row,
otherwise the first block after it holds the top of the pane, and when the run
holds none after it the last block does. The restored offset is clamped into the
new run, so the viewport never opens on padding and never lands on the newest row
by itself. A following pane still follows the newest row.

## Verification

- `cargo build` exit 0; `cargo fmt --check` exit 0; `comments-check` exit 0;
  `test-layout-check` exit 0; `git_check.sh`, `submodule_clean_check.sh`,
  `skill_contract.sh`, `server_dry_run_selftest.sh`, `migrate_chain_check.sh`
  exit 0.
- `cargo test -p gongga-tui --lib` exit 0 (10 passed).
- `uv run --no-project python scripts/tui_gate.py`: 14/18 cases pass, including
  `replace_does_not_move_view`, `new_row_does_not_move_view`,
  `scroll_symmetric` and both page-above-scrolled-view cases. The 4 failures
  (`tool_result_expands_once`, `tool_call_expands_once`,
  `command_expands_in_reservation`, `rowless_stream_never_enters_history`) are
  pre-existing: the gate's `tool_call` helper omits `Field.marks`, which
  `fe42b551` made required, and the window refuses the frame with `missing field
  marks`.
- Real window (`scripts/tui_live.py --script .dev/no-auto-bottom.script`, fake
  model, 100x30): filler rows to exceed the pane, a `BEFORE_MARKER_ONE` message,
  PageUp until it is off screen, then `send-message AFTER_MARKER_TWO`; exit 0 and
  the run keeps `↓ bottom · Ctrl+↓` with `AFTER_MARKER_TWO` never drawn.
- `python_check.sh` and `handoff_selftest.sh` fail only because this fresh
  worktree has no initialized `ship`/`gongga-agents` submodules; neither area
  changed. The desktop crate was left alone: it does not compile at main (missing
  `evolve_phase` in `crates/desktop/src/pipe.rs`) and another worktree owns it.

## Live evolve

The live window was moved to this build with `evolve stage` + `evolve swap`
(`parts: ["client","ui"]`, stamp `20261228-044351`). Status: `current` is that
stamp, and the live `gongga-tui.exe` (pid 85980) and `gongga-client.exe` (pid
53132) run from `.worktrees/no-auto-bottom/.dev/evolve-20261228-044351/`.

The swap's outcome notice never reached this session. A client/UI-only swap has
no server part, so `swap` waits for the UI handoff receipt and then notices
`evolve: client,ui handoff confirmed ...` to the calling session. The UI handoff
restarts the client that had spawned the old server; that client's exit cancelled
it (`server stopped`, pid 78120), killing the swap worker before its notice was
delivered. The new server (pid 84364) resumed the cancelled turns. The dead
worker also left its lease behind; `evolve clean` released the abandoned lease
(current stamp kept, live binaries kept).

## References

- `crates/tui/src/panes.rs` (`replace`, `line`, `pin`, `pin_newest` removed)
- `crates/tui/src/log.rs` (`index_of`, `index_position`)
- `crates/tui/src/lib.rs` (Enter, `set_sticky_session`, header and list clicks)
- `docs/notes/tui-panes.md`, `docs/notes/tui-log.md`, `docs/notes/tui-lib.md`,
  `docs/notes/client-lib.md`
