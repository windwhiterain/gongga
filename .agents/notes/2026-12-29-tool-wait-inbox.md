# 工具调用刚开始等待时，inbox 里已有的消息立即结束等待并在下一 step boundary 注入

用户 2026-12-29 要求：**toolcall 刚开始等待时，如果有 inbox 消息，就立即结束等待并注入**。

## 根因

`waited()` 只看 `InboxSignal::arrived()`：它比较的是调用开始时取的那份
`SessionInner::inbox` 计数。若消息在工具调用拿到信号副本**之前**已经进 inbox
（例如模型流式输出期间、或同一 step 里前一个工具调用期间写入的 `inject` 行），
计数在快照里已经包含它，`arrived()` 永远为 false。`wait` 工具自己轮询 inbox 行所以
没暴露；`exec` 等依赖 `waited()` 结束等待的工具会一直等到自己的 `wait` 到期。

## 改法

- `crates/server/src/inbox.rs`：新增 `waiting_message(store, session)`，判断该会话
  是否已有任意 `inject` 行；读库失败不是消息（记 warn，按无消息继续等待）。
- `crates/server/src/tools/mod.rs`：`waited()` 在进入 select 循环前取一次该判断，
  第一个 tick（`interval` 立即触发）看到它或 `ctx.inbox.arrived()` 就按 `"message"`
  结束等待：取消本次调用自己的 token，等待工具按既有 early-return 路径回答；
  下一 step boundary 的 `deliver_inbox` 照旧把消息注入 transcript（不在
  function_call/output 之间插入 user 行）。
- 文档：`docs/notes/server-tools-mod.md`（The wait, and the clock）、
  `docs/notes/server-session.md`（SessionInner::inbox）。

## 验证（真进程 + 真 sqlite）

- 临时探针 `.dev/wait-inbox/probe.sh`（已删）：真服务端 + 临时 home + fake LLM 在
  发 function_call 前暂停 6s；暂停中 `send_message` 入 inbox；随后模型调用
  `exec {bin:"bash", args:["-lc","sleep 30"], wait:60000}`。观测：
  `tool_result elapsed_ms=664`、`waited="0.030s"`、`exit=null`；消息在
  tool_result 之后的 index 14 以 `inject` 行进入 transcript；`pending_tasks` 中
  inject 残留 0；`probe exit=0`。不修复时该调用会等满 60s 等待（探针的 25s
  turn_end 超时会 FAIL）。
- `bash scripts/inbox_turn_selftest.sh`：PASS · inbox-turn · 20s · 1673888a
- `GONGGA_SHIP_URL=/c/resource/gongga/ship bash scripts/tool_selftest.sh`：
  PASS · 70s · 1673888a
- 门：`cargo build` exit 0；`cargo fmt --check` exit 0；`comments-check --config
  comments-check.toml` exit 0；`test-layout-check --config test-layout.toml` exit 0；
  `scripts/git_check.sh` PASS；`scripts/submodule_clean_check.sh` exit 0；
  `scripts/server_dry_run_selftest.sh` PASS；`scripts/skill_contract.sh` PASS。
- 没跑：`python_check.sh`（worktree 的 `gongga-agents` 子模块未初始化，报 no
  community pyproject.toml）、`ship.sh --check`（未改 `ship/`）、
  `handoff_selftest.sh` / `migrate_chain_check.sh`（未改 schema/handoff/VERSION）。
