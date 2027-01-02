# 一轮在结束边界遇到 inbox 里的 continue=true 消息：算一次 turn end，消息另起一轮

用户 2026-12-28 报告：**"现在 session turn end 的时候 inbox 有 continue = true 的 message
时候 continue，好像没有算成 turn end"**。选定方案 A：

- 最后一格 `Finished` 时若 inbox 还有 `continue=true` 的消息，就让这一轮以 `Done` 结束
  （`turn_end` 记录、`Status(Idle)`、outline 节点都照写），消息另起一轮，在 epilogue 里
  立刻起（像 goal 那样，不等 2s tick）。
- 续起的那一轮，客户端的 turn-end notice 也要一起处理（不弹 toast、不标 unseen）。

## 原来的原因（查过的）

`9e89a8da` 在 `StepResult::Finished` 加的 `deliver_inbox` + `if delivered > 0 { step += 1;
continue }`，注释原文：*"The model says it is done, but something may have landed while it
was finishing. Deliver it and go round again rather than end the turn with a message
unread because it arrived one step too late."* 当时还没有 `nudge_inboxes`（后来的
`acba6881` 才有），所以在这里结束会真的把消息漏在 pending 里。另外 SPEC 的
`send_message` 是 "inject message when step end"，运行中的 turn 把消息折进来是原意。
现在 `nudge_inboxes` 兜底了，于是"晚一拍"的消息会先 `turn_end` + `Status(Idle)` 再被 tick
起一轮，两条时序行为不一致。

## 改了什么

- `protocol`：`Event::Status` 加 `continues: bool`（协议 12）。服务端会立刻续下一轮时为
  true（running goal 的下一轮，或 inbox 里欠着一轮的消息）；非终态状态恒为 false。
- `server/store.rs`：`deliver_pending` 收 `Boundary`（`Step` / `TurnEnd`），返回 `Delivered`
  （`count`、`waited_ms`、`rows`、`end_turn`、`owed`）。`TurnEnd` 时不投递"自己欠一轮"的
  inject（`continue=true` 且不是 `queued`/`explore`），把它留在 inbox 并置 `owed`；
  terminal inject（`continue=false` first prompt / context notice）照旧投递并结束回合。
- `server/inbox.rs`（新）：`continues` / `reads_at_its_own_turn` / `inject_owes_turn` /
  `owes_a_turn` / `has_context_only_inject` / `inbox_owes_a_turn`，从 `commands.rs` 挪来共用。
- `server/agent.rs`：`Finished` 边界用 `Boundary::TurnEnd`，`end_turn || owed` 都 `break Done`；
  `run_turn` 在发终态 `Status` 前算 `continues`（`outcome == Done && dream_of().is_none() &&
  (goal_running || inbox_owes_a_turn)`）。`Boundary::Step` 用于循环顶、interrupt fold、sweep。
- `server/commands.rs`：epilogue 在 `goal_after_turn` 之后加 `inbox_after_turn`（只对 `Done`
  生效，走 `claim_recovery(Recovery::Inbox)` + `spawn_turn`），续轮不再等 tick。
- `client`：turn-end notice 的闸门改成看 Status 上的 `continues`，不再从 `SessionInfo.goal`
  推 goal 是否在跑。
- `bridge`：`Idle` 带 `continues` 时不读回（读回挪到链条真正停下那一轮）。
- 文档：`docs/notes/{server-agent,server-commands,server-lib,protocol-message,client-notice,bridge-main}.md`。
- L3：`scripts/inbox_turn_selftest.sh` + `scripts/inbox_turn_drive.py`。

## 验证

- `cargo build`、`cargo fmt --check`、`comments-check`、`test-layout-check`、`git_check.sh`、
  `skill_contract.sh`、`migrate_chain_check.sh`、`server_dry_run_selftest.sh`：exit 0。
- `bash scripts/inbox_turn_selftest.sh`：`PASS · inbox-turn · 19s`（真服务器 + 真 client 子进程
  + 慢速 fake LLM；两个 `turn_end`（turn 1、2，answer_index 11/15）、`steps` turn [1,2]、
  消息是 `inject` 行且在 turn 1 结束之后写入、inbox 无残留、客户端只有 1 个 toast）。
- 变异检查：把 `Finished` 的边界换回 `Boundary::Step` 后同一脚本 FAIL（只 1 个 turn_end、
  1 个 answer row、且续起的回合弹了 toast），改回即 PASS。
- 没跑：`python_check.sh`（worktree 没初始化 `gongga-agents` 子模块，报
  "no community pyproject.toml"）、`ship.sh --check`（worktree 的 `ship` 子模块未检出；
  本次没动 `ship/` 内容）、`handoff_selftest.sh`（没动 schema/handoff）。

## 留下的

- `scripts/goal_notice_selftest.sh` 的 roster 缺 `price`、drive 用 `set_session --model`，
  在今天的 `set_session --config` 下已经过期；本次没改它。
