# tui-live roster fix (2026-12-24, follow-up to lazy-client)

User: `修复，继续查` — pursue the pre-existing two-sessions TUI failure.

## Root cause (found by instrumenting both sides, then removed)

`fake_roster` in `scripts/tui_live.py` documented "every model this run can name is
in the roster ... and the one a session created without a model takes", but the
fallback block it added was `deepseek-official/deepseek-flash` while the server's
`DEFAULT_SESSION_MODEL` constant is `gongga-official/minicpm5-2b`
(`crates/server/src/config.rs:32`; `set_session` falls back to the constant by
design, never to `[model]`/GONGGA_MODEL — commands.rs ~3447). So the two-sessions
scenario's bare `/set_session main` was refused
(`DEFAULT_SESSION_MODEL: ... no provider "gongga-official"`), no session was created,
and the script timed out waiting for its pane. The earlier "TUI freezes mid-run"
observation was a cascade of the same refusal in accumulated-state runs: with clean
state and the roster fixed, bus delivery and rendering are healthy (237 deltas
forwarded and applied, both sessions streaming, 97 frames, results drawn).

Fix: the roster now includes the server's actual default constant
(`gongga-official/minicpm5-2b`), keeping the deepseek block other scenarios use.

## Evidence

- two-sessions: FAIL on base ed9d22f7 (expect [main], 0 sessions) and on cc86c3b5
  before the fix; PASS ×4 after (incl. input-priority PASS).
- Instrumented runs (temporary, removed): server `bus publish/forward`, client
  `wire-*/delta/apply_session/send-layout`, TUI `geom_note` — showed the refusal
  chain and, after the fix, full delivery. No starvation in the TUI loop (frames
  applied continuously; 0 geometry-intent spam).
- single-stream `expect exec·bash`: flaky 2/3 on BOTH base and fixed build — the
  harness `expect` polls the current grid; a fast turn draws the call line and the
  view moves on before the poll. Pre-existing harness race, not a product bug;
  left as is (needs a harness design decision: scan history or pin the view).
- quota-block: identical failure on base (expect deepseek-official) — pre-existing.

## Gates (this worktree)

build / fmt --check / comments-check / test-layout / git_check / submodule_clean /
server_dry_run / skill_contract / handoff / python_check / migrate_chain /
ship --check --local: all exit=0.