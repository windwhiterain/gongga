# Late tool results keep visible answers fixed

Date: 2026-12-25
Branch: `fix/tui-split-anchor-perf`
Status: fixed and deployed in a replacement live window.

## Regression

After tool results received transcript indexes, a late result inserted before a
visible answer shifted the whole suffix down. A scrolled pane kept its offset,
so the answer moved under the viewport and disappeared.

## Fix

`Panes::stream` passes the first visible ledger ordinal for a scrolled pane.
`Log::attach` uses it when a newly indexed result arrives above that suffix:
only the hidden prefix moves, and visible answer blocks keep their `top`.
Following panes still settle at the newest row.

## Evidence

- Focused real TUI mock: scrolled `ANSWER_VISIBLE`, then a ten-row late result;
  final frame still contains `ANSWER_VISIBLE`, exit 0.
- Two-turn real client/server/TUI replay: `call -> result -> assistant` twice,
  exit 0.
- Staged build `1fca08174bd3` opened the live session with answers rendered.
- Replacement window: TUI `59476`, client `57656`, separate client home under
  `.dev/fixed-window-client`.
