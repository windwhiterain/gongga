# Tool result transcript order

Date: 2026-12-24
Branch: `fix/tui-split-anchor-perf`
Status: fixed, verified, and live at `5377e5b4`.

## Report

Tool calls and their results were drawn in separate groups: all calls appeared
before all results, and later assistant text could appear before an earlier
result. The server trajectory itself was correctly ordered.

## Root cause

The client did not stamp a tool-answer row on every delivery path. The TUI then
hit the terminal replacement branch in `Log::stream` (`text.is_empty() && done`)
and sealed the result without applying the current row stamp. The result kept
index zero, so the ledger placed it in the live suffix after every indexed block.

The earlier ledger-order fix kept indexed blocks before the index-zero suffix,
but it could not order a result whose index never arrived.

## Fix

- `Client::handle_tool_answer` stamps `e.index` before opening or replacing the
  result stream.
- `Log::stream` applies the current stamp before sealing a terminal replacement.

Both paths preserve the existing invariant: indexed history is an ordered prefix,
index-zero live blocks are the suffix, and physical `top` order follows the same
ledger order.

## Evidence

- Real disposable server, real client, real TUI, and a fake endpoint across two
  turns: final frame showed `call -> result -> assistant` twice, exit 0.
- Server rows for the first turn were `tool_call 11`, `tool_result 12`,
  assistant `13`; the fixed frame drew them in that order.
- Live TUI/client report `5377e5b4e0fa-dirty`; process chain was
  `47584 -> 65052 -> 49792`.
- `cargo build`, `cargo fmt --check`, `comments-check`, `test-layout-check`,
  `submodule_clean_check`, `git_check`, `server_dry_run_selftest`,
  `skill_contract`, and `python_check`: exit 0.
