# TUI command row rendering and trajectory boundary (2026-12-04)

## Objective

User reported:

1. `cmd` was not rendered.
2. Read-only commands must not enter a session trajectory.

Constraints: no new Rust tests, no panicking code, builds only through `cargo`, isolated test home, no changes to `SPEC.md`.

## Observed root causes

- `draw_rows` always reserved a streaming row, including for the command pane. A one-row command area therefore had zero history rows and drew only the empty streaming reservation.
- Local and server command answers cleared the command row before drawing, so the typed command was replaced by its result even after the area became visible.

## Changes

- Session panes keep their streaming reservation; the command pane draws its whole area as finished history.
- A new command clears the previous command/result pair. Its answer appends below it.
- Client-side command answers, server `cmd_result` answers, and missing-argument errors use the append path.
- Documentation states that command rows are front-end state only; read-only commands never become session transcript rows.

## Verification

Evidence: `.dev/verify/14129a14-tui-cmd-render.json`.

- `cargo check -j 1 -p gongga-client -p gongga-tui`: exit 0.
- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0, 0 violations.
- `bash scripts/skill_contract.sh`: exit 0, 11 skills.
- Real TUI harness on the rebased build: exit 0, 9 frames, 19.048 s. The local-command probe showed both `/set_render --block_size 2` and its result; the extended probe showed `$ ls_session` and its JSON result.
- Pair replacement probe: `/set_render --block_size 2` disappeared after `/set_render --block_size 3`.
- Read-only SQLite probe: `main_messages=0` after creating session `main` and running `/ls_session`.
- `comments-check --config comments-check.toml`: exit 1 on both the final baseline `daa8c0da` and this branch, with the same 109 per-file violations; this change adds none.
- `bash scripts/ship.sh --check`: exit 3 because `origin` did not answer; protocol matched at 21 in both the real checkout and this build.

## Unresolved

- The live TUI has not been restarted, so the user's current window still runs the old binary.
- `ship.sh --check` remains network-unverified (exit 3), not a protocol mismatch.
