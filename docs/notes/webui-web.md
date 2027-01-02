# webui/web/

The phone page: one HTML file, one stylesheet, one ES module, no build step. It is
deliberately not a terminal drawn on a phone screen — it is the "glance from bed" view,
so it draws less than the TUI on purpose.

## What it draws

- **The list** (home): every `Layout.listed` row — status dot, name, status word, title.
  A session under a marked path (`Layout.marks`) is starred. Running and waiting rows
  first, then errors, then the server's own order. A tap opens the session:
  `Operate::SelectSession { gesture: plain, visible }`.
- **The session**: the run's rows in transcript order, filtered to five kinds — user
  lines, assistant documents, tool calls (one line), errors and warnings, and a toast
  for `Stopped`. Reasoning, inject, system, command, result, tool output, outline,
  completion, the command window and link previews are not drawn at all.
- **The input line**: text goes to the sticky session, which is the one just opened;
  the 停止 button (only while that session is `running` or `wait`) sends
  `/interrupt_session <session>`.

## No streaming

`Stream` is ignored and `Document` is used only when `done` is true: an assistant body
appears once that message is finished, while a tool call shows up live from its
`ToolCall` frame (its tag, such as `✓ 1.4s`, comes from `Relabel`).

## The wire part it must do

- The run: `Replace` replaces every row, `Insert` adds rows by transcript index, `Trim`
  keeps the closed interval `[lo, hi]`. Rows are keyed by index; live objects (`index`
  zero) sit after the run and are dropped when a row with the same key arrives.
- `Viewport`, `Room` and `Columns` are what makes the client fetch and wrap. `Room` is
  the pane's height in whole items (the page size), `Columns` is measured from the
  rendered monospace font — the width the client fits documents to — and `Viewport`
  reports the ordinals of the visible run rows plus `follows`. Reports are compared in
  whole pages, the same rule as the TUI's `same_view`.
- `follows` is only what the scroll position says: at the bottom it follows, scrolling
  up stops it, and sending a line resumes it.
- No completion, so no byte-offset cursor work: the page sends no `Complete` intent.
