# TUI empty expanded streaming reservation

Status: repaired and verified.

An expanded streaming reservation kept `streaming_expanded` after its last active
block sealed into history. With no `streaming` or `viewed` block left, the reservation
still occupied the whole pane and rendered blank rows, hiding both history and the
answer that had just finished.

`Log::seal` now collapses an empty reservation after attaching the finished block.
The protocol and stored transcript are unchanged. Operators can collapse the stale
state in an already-running window by clicking its empty session content area once.

The focused real-window probe expanded a stream, completed it, and then drew both
`history row 40` and `finalanswer` in the last frame (exit 0). The existing TUI gate
passed all 10 cases, and the TUI unit suite passed all 10 tests.

A second live probe against `clear` found that replay can omit empty stored rows.
The client treated those missing indexes as a broken page, kept only the last row,
and rejected every older page whose boundary was absent. Refills now accept every
returned row in transcript order and span their indexes. Running sessions also
rebuild placeholders for unanswered tool calls, not only waiting sessions. The
final no-wipe ConPTY probe drew 20 history rows plus the streaming placeholder and
moved to older rows on three PageUp presses (exit 0).

The first sparse-page patch temporarily broke the front-end invariant by allowing
object ordinals to diverge from transcript indexes. The final repair removes that
client-side relaxation. The server now emits one replay event for every stored row,
including empty rows, so the client keeps its original contiguous-edge checks and
the UI keeps one object per transcript index. All 10 TUI stability gates pass again,
including viewport-position cases.
