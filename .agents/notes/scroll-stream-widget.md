# Separate scroll streaming widget

Status: complete

- History and streaming use disjoint rectangles; the separator belongs to streaming.
- History keeps the pane offset; streaming keeps the shown entry's `inner` row.
- Streaming wheel input is consumed by streaming, including at its scroll bounds.
- Session-list and history wheel routing are unchanged.
- No tests or SPEC changes.

Verification:

- `cargo build`: exit 0.
- `cargo fmt --check`: exit 0.
- `test-layout-check --config test-layout.toml`: exit 0.
- `bash scripts/skill_contract.sh`: exit 0.
- `python scripts/tui_gate.py widget`: exit 0.
- `python scripts/tui_gate.py expand`: exit 0.
- Real-window probe: exit 0; frame 10 kept `HISTORY_ANCHOR` while streaming showed lines 5-12, and frame 71 kept the same anchor while streaming showed lines 1-8 after wheel input.
- `comments-check --config comments-check.toml`: exit 1 on existing repository-wide violations; no finding points at a newly added line.
- `bash scripts/ship.sh --check`: exit 1 because this checkout's `ship` submodule is not initialized; no ship content changed.
