# TUI completion regression fix

## Symptom

After `31706690` reached main, operators saw TUI `/cmd` completion rarely appear, blink on each keystroke, and take seconds to show.

## Root cause

1. `Tui::set_completion` updated `CompletionSession` but `apply_completion_update` only set `dirty = true` when `update.edit` was `Some` (Tab auto-accept). Normal popup answers returned `edit: None`, leaving `dirty == false`. `Tui::draw()` early-returns when clean, so the popup answer sat unpainted until an unrelated keystroke/status/clock frame dirtied the window (explains long perceived latency and random appearance).
2. Meanwhile `refresh_completion` in pipe mode closed the popup on every typed character and `next_event` drew a popup-less frame before sending `Complete`; the next answer usually never painted (same `dirty` bug), so what little appeared disappeared on every key (flicker).

## Evidence (real ConPTY TUI + pipe tap + real server/client)

Before fix (commit `25f2a5a5`, containing `31706690`):
- TUI sent 4 `Complete` queries (`/`, `/s`, `/se`, `/set`); client answered every one in 1-2 ms with 7/186/57/9 items.
- TUI painted **0** popup frames; final grid only showed `> /set`.

After fix:
- Keystroke `/` -> visible popup `> /` with items on ConPTY grid in **23.3 ms** (pipe answer latency 1-4 ms).
- Typing `/s`, `/se`, `/set` at 1.5 s pauses: `popup=YES` on every repaint after first open; **visibility transitions = 1** (initial open only, zero flicker-offs).
- Fast typing `/set_sess` at 25 ms/char: popup stays open across every intermediate line repaint; Tab at `t=5031.9ms` accepts `/set_session` into `/set_session{}` (caret inside) and draws field popup `┌ set_session ... ┐` with `"id"`, `"config"`, `"mode"`, `"must_create"` at `t=5052.4ms` (**20.5 ms** after Tab). Esc closes it and it stays closed.

## Fix design

- `CompletionUpdate` gains `changed: bool`; TUI sets `dirty = true` whenever `changed` or `edit` is present.
- `line_changed` no longer clears the drawn `popup`; it only updates `asked` and clears pending Tab/dismissal. The old popup stays visible until the fresh answer replaces it.
- `CompletionSession::is_open()` now means the popup answers `asked` (current line and caret). Stale popups still render briefly while a query is in flight but never accept keys/clicks or move selection (`move_selection`, `accept_pipe`, `tab_pipe` check freshness).
- `tab_pipe` on a non-open/stale popup with an already in-flight query for `(line, cursor)` marks `tab_asked` and returns no duplicate `Complete` request; its matching answer spends the Tab.
- `close` records `closed_for = asked` so an in-flight answer for a dismissed position cannot reopen the popup; `line_changed`, `refresh_pipe`, `tab_pipe` clear it.

## Verification (final, all exit=0)

- `cargo build` (exit 0), `cargo build -p gongga-desktop -p gongga-mock-client` (exit 0), `cargo fmt --check` (exit 0).
- `comments-check --config comments-check.toml` (0 violations), `test-layout-check --config test-layout.toml` (0 violations).
- `submodule_clean_check.sh`, `git_check.sh` (PASS), `skill_contract.sh` (PASS), `migrate_chain_check.sh` (exit 0).
- `scripts/server_dry_run_selftest.sh`: `PASS · server-dry-run · 25f2a5a5`.
- `scripts/desktop_selftest.sh`: 17/17 PASS (including physical Tab completion and follow-up popup), `exit=0`.
- Temporary `pipe_tap` example and ConPTY probe scripts deleted; no gongga processes from this worktree left running.
