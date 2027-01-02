# Delete session leaves an empty TUI window

The client already removes a deleted session from `Layout::shown`, but
`Tui::set_layout` appended the sticky session whenever it was not in that split.
The sticky value survives deletion, so the next layout recreated an empty pane.
The same stale value could still receive plain input after its session was gone.

`set_layout` now treats `Layout::listed` as authoritative: it appends the sticky
session only while that name is still listed, and otherwise clears the stale
sticky value. Hidden live sessions still keep their forced pane.

## Verification

- `cargo build`: exit 0.
- `cargo test -p gongga-tui --lib`: 10 passed; `cargo test -p gongga-client --lib`: 5 passed.
- `cargo fmt --check`, `test-layout-check`, and `scripts/skill_contract.sh`: exit 0.
- `comments-check`: exit 1 on both `main` and this worktree, with identical counts
  (4 heading violations and 118 section-length violations); no new violation.
- Real-process TUI scenario: `[main]` appears after `set_session`, disappears after
  `del_session`, the final status is `0 session(s)`, and SQLite returns `sessions=[]`.
  A late trajectory refetch may replace the delete confirmation with `no session named
  "main"`; the session and pane are already gone at that point.

Machine-readable evidence is in `.dev/verify/5d49e31d-tui-delete-session.json`.
