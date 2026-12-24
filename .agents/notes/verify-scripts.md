# Verification scripts repair (2026-12-25, user: 都修复)

Follow-up to lazy-client / tui-live-roster. Every pre-existing verification failure
found was fixed; all 11 tui_live scenarios and the 4 repaired selftests pass.

## Product bug found and fixed (real, user-visible)

`Log::seal_quiet` dropped the command area's own answer block: its guard exempted
only `t:cmd-row:<index>` keys, but local command answers use `t:cmd:non-session`
(`NON_SESSION_CALL_ID`), so every sealed local-command answer was dropped as a
"verdict-less tool result" — `/set_sticky`, `/set_render`, refusals, all invisible.
Fix: `client::is_command_answer(key)` owns both spellings; the guard reads it.
Verified: window-state and session-tree went from FAIL to PASS; the headless probe
shows the answer frames; the tool-placeholder drop still works (sweeps pass).

## Harness fixes (scripts only)

- `tui_live.py` `expect`: presence scans the drawn grid history (a fast turn must
  not race the poll); absence stays current-grid. FrameWriter keeps `grids`.
- `fake_roster`: carries the server's DEFAULT_SESSION_MODEL (previous commit).
- quota-block: names the default provider explicitly (a reused home's recorded
  model otherwise turns both steps onto one provider); expects gongga-official.
- event-ui-toggles: `set_render_session` takes explicit --session/--show flags
  (positional order drifted); absence checks the pane header `▸ [peer]`, not the
  list row `○ [peer]` which stays.
- completion-through-client: the completion is snippet-based now (`"message":$0,`);
  the scenario types the quoted value at the stop, completes a full path/name and
  lets the completion quote it; expects the snippet's open form (no auto `}`).
- reference-in-word: completes a real prefix of the skill name (`gon`, not `sel`).
- window-state: thinking/cache_tier are model_config fields now (SPEC re-default),
  not sticky kinds; the scenario uses the catalog's kinds (model, model_config,
  session), checks the unknown-kind refusal, and drops the follower-clearing
  expectation (no argument declares sticky_to in the current catalog).
- head_refill / multi_client / client_notice: CLI speaks the HTTP door
  (server.http), not the UDP port; set_session takes config.model_config.model;
  roster models carry price; head_refill's drive reports pane geometry (refill is
  draw-triggered) and accepts the head page as Insert or Replace (the cut forgets
  the window, so the owed range opens a Replace); client_notice's turn-end signal
  is the roster row (status idle + changed title), and the refusal is accepted in
  either answer rendering (line or command-area result block).
- async_skill: the staged gongga module lives in ship/python, not ship/skills/gongga;
  the second probe also needed GONGGA_HTTP (not GONGGA_SERVER).

## Evidence

- Full sweep: 11/11 scenarios exit=0 (fresh homes).
- head_refill / multi_client / client_notice / async_skill: exit=0.
- Gates: build, fmt --check, comments-check, test-layout, git_check,
  submodule_clean, server_dry_run, skill_contract, handoff, python_check,
  migrate_chain, ship --check --local: all exit=0.
- Base comparison: the 5 sweep failures reproduced identically on ed9d22f7 with
  the fixed harness → pre-existing drift, not the lazy-client change.