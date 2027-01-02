# TUI command and result share one line (2026-12-04)

## Objective

User reported that `cmd` still did not render after `set_session{..}`. SPEC defines the non-session area as one `last cmd | cmd_result` row.

## Root cause

The previous fix made the result replace the command. That prevented stacking but removed the command itself. The correct shape is one combined line: command name while it runs, then `name | answer`.

## Changes

- `Client` remembers the command currently shown and renders its answer as `command-name | answer` on the same line.
- The command name is summarized from the first token so long JSON arguments do not wrap the row.
- `Panes::chrome` fixes the command area at one visual row; it can no longer grow into a stack.
- Documentation now describes the combined line and fixed height.

## Verification

Evidence: `.dev/verify/6992a371-tui-command-one-line.json`.

- `cargo check` for client/TUI: exit 0.
- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `test-layout-check`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0.
- Real TUI probe: exit 0, 7 frames, 16.870 s. It observed `set_session | session is now main`, then `/set_render | render block_size = 2, box_edge = 2`, with only the latest combined line remaining.
- `comments-check`: exit 1 on both baseline `6992a371` and this branch with the same 128 per-file violations; none added.
- `bash scripts/ship.sh --check`: exit 3 because `origin` did not answer; content and build both declare protocol 22.

## Unresolved

- The live TUI must be restarted after this commit is merged and the main binaries are rebuilt.
