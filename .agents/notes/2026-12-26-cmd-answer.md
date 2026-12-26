# A directly run command answers with its own shape

Date: 2026-12-26
Branch: `feature/cmd-answer`
Worktree: `C:/resource/gongga/.worktrees/cmd-answer`

## Symptom

The user's rule: SPEC's `Result` (`id`, `output`, `time`, `waited`, `matched`,
`exit`) is a channel tool's answer. `run_command` was building it for every command
and skill, so a `read` or a `gongga_cli` call answered `{"id": null, "output": …,
"time": "0.3s", "matched": false, "exit": 0}` -- a `time` that was the call's own
cost, next to no `waited` at all.

## Decision

- `run_command` answers with the command's own shape: `{"ok", "message", "data"}`,
  `message` being the documented JSON document when the answer is one, plus `events`
  when the command answered with rows. No `id`, `time`, `matched` or `exit`.
- The projection pointer moves with the payload: a skill function's default is
  `/message`, and every `RESULT_UNESCAPE` entry and declared `[[command]]` row in
  ship and in the community roster names `/message/...` instead of `/output/...`.
- `spill::result_split` knows both envelopes: `id` + `output` is SPEC's `Result`,
  `ok` + `message` is a command's, so a capped command keeps its `ok` and `data` and
  the cap replaces `message`.
- Protocol 50 on both sides (`ship/ship.toml`, `crates/server/ship.toml`): content 49
  names `/output` in every generated schema and in the `read` / `run_code` rows.

## Evidence

- `tool_selftest.sh`: `PASS · 52s · e300c65c`.
- `async_skill_selftest.sh`: `PASS · async-skill · 31s · e300c65c`; the wire text is
  `{"ok":true,"message":"<unescape>","data":null}` plus the label line and the text,
  and a capped skill answer keeps that envelope with the notice in `message`.
- `max_output_selftest.sh`: `PASS - one cap, every call`, including "a command call
  is held to max_output (327 characters under 1000)".
- Content published `f831799`; community published `47ea784`.
- Gates at `e300c65c`: build, fmt, comments-check, test-layout-check,
  submodule_clean_check, git_check, skill_contract, migrate_chain_check,
  ship.sh --check, python_check, server_dry_run_selftest -- all exit 0.

## Not this change's reds

- `content_selftest.sh`'s fixture `ship.toml` had no `ptc` field and copied from a
  `python/` directory the content no longer ships; fixed later in
  `2026-12-26-selftest-reds.md`.
- `async_skill_selftest.sh`'s fixture skill `asink` had no docstrings, which the
  protocol-46 generator requires; added the docstring paragraphs so the test runs.
- `channel_notice_selftest.sh` is stale in four places (recorded in
  `2026-12-26-tool-result-clarity.md`); untouched here.
