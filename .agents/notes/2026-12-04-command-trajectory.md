# Write commands enter trajectory history (2026-12-04)

## Objective

User reported that `send_message` and `set_session` did not render in session history. Requirement: every command that writes harness state must be stored in the trajectory and rendered; read-only commands must stay out.

Tool `writes` remains about workspace files and is not reused for this command-level classification.

## Changes

- Added `writes_harness_state` for native server commands and `trajectory_session` for target attribution.
- Added a stored `command` row kind. It is rendered live and replayed by `get_trajectory`, but `wire_item` returns `None`, so command audit rows are not sent to the model.
- `net::persist_command` stores the command and its verdict after dispatch, publishes the row, then announces the transcript index.
- The one-row command area is pinned to its first visual line so a long result cannot clip the command name.

## Verification

Evidence: `.dev/verify/2398ffc8-cmd-trajectory.json`.

- `cargo check` across server/client/TUI: exit 0.
- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `test-layout-check`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Live TUI probe on the rebased build: exit 0, 7 frames, 19.240 s. History showed `/set_session`, `HISTORY_SENTINEL`, and `/send_message`; `/ls_session` appeared only on the non-session row.
- SQLite probe: `command_rows=2; read_only_command_rows=0`.
- Fresh-client refill probe on the rebased build: exit 0, 6 frames, 20.980 s. Both write-command rows rendered after opening the existing session.
- `comments-check`: exit 1 on both final baseline `048b0bc5` and this branch with the same 128 per-file violations; none added.
- `bash scripts/ship.sh --check`: exit 3; origin did not answer and the content checkout has concurrent uncommitted changes. Protocol remains 22 on both sides.

## Unresolved

- The live TUI must be restarted after this is merged and the main binaries are rebuilt.
