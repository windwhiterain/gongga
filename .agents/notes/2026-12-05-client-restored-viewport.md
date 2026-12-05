# Restored viewport before the greeting

Status: fixed and verified with the real server/client/TUI path.

## Report

Opening a window on an existing session showed its header and prompt but left the
history blank. A keyboard scroll then fetched and drew the messages.

## Root cause

The client can emit the restored layout before it has a server link. The TUI draws
that layout and reports its viewport, but `Client::note_view` discarded the report
because the greeting had not created the session's `Window` yet. When the greeting
arrived, the identical layout was deduplicated, so the TUI did not report the same
geometry again. The first refill therefore waited for a later viewport change.

## Fix

`note_view` now keeps the report in `Window` even when that entry does not exist.
`stamp_server` fills the same entry at the greeting without clearing its viewport.
A name absent from the greeting is still removed by `set_sessions`; repoint still
clears every window.

## Evidence

The server home and client home were separate directories inside this worktree.
Five turns were written through the real input path, the window was closed, and a
new window was opened against the same endpoint and client home.

- Before the fix: `reopen-history.script` timed out after 12 seconds waiting for
  `history five epsilon`; the final grid had an empty history area.
- Before the fix, with `key pgup`: the same script then passed and the final grid
  contained all five turns.
- After the fix: `reopen-history.script` passed without a scroll key; the final
  grid contained `history five epsilon` and the preceding turns.

Raw observations are under `.dev/verify/` and `.dev/live/` in this worktree.
