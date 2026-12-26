# An answered call's output stays behind the call

Date: 2026-12-26
Branch: `fix/tool-result-order`
Worktree: `C:/resource/gongga/.worktrees/tool-result-order`

## Symptom

Session `@monitor/providers` (id 746) sat in `error` and every message was answered
`HTTP 400 Bad Request: No tool output found for tool call
call_00_H8EyqcZGD9UpjFZ1XWsJ3448` (14:33:34 and 14:33:45, `deepseek-official/deepseek-flash`).
The same model answered 200 in other sessions a minute later, and a probe against
`api.deepseek.com/responses` with the same key reproduced the message exactly when a user
item sat between a `function_call` and its `function_call_output`.

## Cause

- 14:16:06 exec failed with `could not write …\channels\ch-…\cmd: 磁盘空间不足。 (os error 112)`.
- 14:16:08.650 the model called a tool (row 575, turn 2 step 114); 22 ms later the turn
  panicked (`turn panicked: unknown panic`, payload not `&str`/`String`). Row 575 was
  left without its `function_call_output`, and `steps` row 104046 stayed `completed = 0`.
  `mbx` (918) was left the same way in the same second (row 1175, step 104036).
- 14:33:33.566 the operator's `？` was written (row 576) by `send_message` → `begin_turn` →
  `append_user_conn`. Only then did `begin_step` run `repair_step_conn`, which appended
  the synthesized `tool call interrupted` output at the tail: row 579, *after* 576.
- `Transcript`'s walk only holds an output in front of later calls of the same step; it
  never pulls a late output back before a row already stored. Every request therefore
  sent `call(575), user(576), output(579)` and the provider refused it. The design of
  the walk says "Every output of a step goes out before any row that follows the step"
  and that was false here.

## Change

- `Store::repair_incomplete_conn` closes every `steps.completed = 0` row of a session;
  `append_user_conn` calls it before writing a user/inbox row, and `begin_step` calls the
  same helper, so the answer an incomplete call is owed can only be appended behind its
  call.
- `Transcript::load` runs `attach_late_outputs` over the window: a `tool_result` whose
  `call_id` names an earlier `tool_call` goes to the end of that call's step block, and
  the rows it was stored after follow. The call is what decides the block, never a step
  label, because `turn`/`step` labels repeat across runs. Stored rows are unchanged.
- `docs/notes/server-transcript.md`, `server-store.md`, `server-body.md` record both.

## Verification

`scripts/tool_result_order_selftest.sh`: a real server on a disposable home, a fake
Responses endpoint that dumps every request body, and rows written straight into the
disposable database.

- With this build: `PASS · tool-result-order · 28s · ac0994c3`, exit 0.
  - A (incomplete step, then a message): request item places `call=3 output=4 line=5`
    — the synthesized answer is written behind the call and the user row after it.
  - B (stored `call, user, output`, then a message): `call=3 output=4 line=5 second=6`
    — the walk puts the late output back with its call.
- Negative control, `.worktrees/live-read-exempt/target/debug` (main before this
  branch): `FAIL · tool-result-order · 3 scenario(s)` — `call=3 output=5 line=4`,
  the shape session 746 stored.
- The same `attach_late_outputs` rule over the live database (read-only, session 746,
  indexes 551..590): `575 tool_call`, `579 tool_result`, `576 text`, `581 text`.
- `mbx build`, `mbx fmt --check`, `comments-check`, `test-layout-check`, `git_check`,
  `submodule_clean_check`, `server_dry_run_selftest`, `skill_contract`, `python_check`,
  `migrate_chain_check`: exit 0.
- Not yet observed: the live server running this build, and the two stuck sessions
  (`@monitor/providers`, `mbx`) answering a new message after the swap.

## Delivered live

Merged to main as `1e913676`. `evolve stage 20261226-153738` (parts: server, root
`.worktrees/tool-result-order`) and `evolve swap 20261226-153738` replaced the live
server: old pid 68392 stopped, successor supervisor 64460 / server 78220 runs
`.worktrees/tool-result-order/.dev/evolve-20261226-153738/gongga-server.exe`.

- `@monitor/providers` resumed on the successor (15:39:12Z) and its request went
  through: `step start`, `tool start`, `provider usage` rows and no
  `No tool output found` after the swap; it wrote rows 594..599.
- The live walk over that session's stored rows (551..590) yields `575 tool_call`,
  `579 tool_result`, `576 text`, `581 text`.
- The worktree is kept: the successor runs from its `.dev/evolve-20261226-153738/`.
