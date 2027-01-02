# 被打断的等待留下通道的 wait flag

2026-12-29。session `delay`，分支 `fix/channel-cut-flag`，worktree
`.worktrees/channel-cut-flag`。

## 用户问的和选的

用户问「现在的 harness 下 session 产生长时间挂起的 channel 显著变得频繁，何原因？」。
查完后给了两个方案，用户选 **A**：等待被 message / interrupt 打断时，channel 还活着就把
wait flag 设回去，由 watcher 按既有协议通知并回收。

## 根因（两条叠起来）

1. `talk` 进门口就 `take_channel_wait`（`channel.rs`，SPEC：`exec` 会重置 wait flag），
   只有**自己把时钟跑完**才 `set_channel_wait`。等待被 message 打断（`inbox_arrived`）
   或被 interrupt/cancel 打断（`cancel_fired`）时走 `answer_stopped_wait`，flag 不再设。
2. `watch()` 对 `wait_marker IS NULL` 的行直接 `continue`（“Nobody is waiting on it:
   however it ends, it owes no notice.”）。于是程序后来退出也没人 `reap`、没人通知，
   行留在 `channels` 里；`ls_channel` 一直列着它，`exec` 那半边答案是 `exit: null`、输出空。
3. 2026-12-29 08:52 的 `e79b992f`（`waited()` 里 `waiting_message`）让**等待开始时**
   只要该 session 有一条 pending `inject` 行就立刻以 `message` 结束等待，被打断的等待
   从少数变成多数。

现场数据（live home 只读查）：`channels` 30 行，29 行 `wait_marker IS NULL`，22 行
`upto=0` 且 `wrote_at IS NULL`；本地 21 行里 16 行程序早已退出（`OpenProcess` 验过）而行还在，
最老 76.8h；一个 session（`benchmark2/round-video`）攒了 11 条。`server.log` 里
`the wait ended before the call answered tool=exec why="message"` 12-24..12-28 是
6/9/17/9/7 次，12-29 是 43 次（38 次 <0.1s）；`tool_calls` 里 `exit:null, matched:false`
且 `waited<0.5s` 的 exec 占全部 exec：12-24..12-28 0.16–0.37%，12-29 新 build 之后 4.75%。

## 改法

- `crates/server/src/tools/channel.rs`：`answer_stopped_wait` 收 `marker`，在 `answer`
  之前把 wait flag 设回去（`row.session` + `row.path`），三个停止点（时钟跑完、message、
  cancel）都只有这一个出口；超时分支原本自己 `set_channel_wait` 的那两行随之删掉。
  新增 `stop_of(cancel, inbox)` 把两个打断分支合成一个（`tokio::select!` 里一条）。
  `wait: 0` 不进 `answer_stopped_wait`，所以轮询仍不留 flag；`answer` 里 `matched || gone`
  仍会清 flag，所以“自己的答案就是事件”的那种调用仍不清不欠。
- 不会重复告诉：`answer_stopped_wait` 把 `upto` 推进到已经流式给模型的那几行之后，
  通知从那里读起。
- `SPEC.md`：wait flag 那条改成「a wait stops without its answer -- the clock ran out,
  a message arrived, or a `cancel` -- set the channel's wait flag; `wait: 0` is no wait
  and sets none」。
- `docs/notes/server-channel.md`：改「The watcher is what turns a wait into a notice」
  一段（原来写“SPEC gives the flag to the call that *ran out* of waiting and to no
  other”），并改「A call streams what it waits on」那段里的同一句。

## 验证（真进程 + 真 sqlite）

- 探针 `.dev/probe/cut-flag.sh`（已删）：真服务端 + 临时 home + fake LLM，模型调
  `exec {"bin":"bash","args":["-lc","echo cut-hi; sleep 6"],"id":"cut","wait":60000}`，
  1s 后 `interrupt_session id=cut`。
  - 改前（stash 掉 channel.rs，重编）：日志 `the wait ended ... why="interrupt"
    elapsed=3.70s`；行一直是 `[('cut', None, 6)]`，程序已死也在，`ls_channel` 还列着。
  - 改后：日志同一条 `why="interrupt" elapsed=3.53s`；行变成 `[('cut', '', 6)]`
    （flag 是 `''`），程序结束后行消失（`[]`），`ls_channel` 报没有这个 channel，
    通知带 `a call's wait ran out before this arrived; this is the rest of that call's answer`。
- `GONGGA_SHIP_URL=C:/resource/gongga/ship bash scripts/channel_notice_selftest.sh`：
  `PASS · 69s · fed1514f`（exit 0）
- `GONGGA_SHIP_URL=C:/resource/gongga/ship bash scripts/channel_selftest.sh`：
  `PASS · 108s · fed1514f`（exit 0）
- 门：`cargo build` 0；`cargo fmt --check` 0；`comments-check --config comments-check.toml` 0；
  `test-layout-check --config test-layout.toml` 0；`scripts/git_check.sh` PASS；
  `scripts/submodule_clean_check.sh` 0；`scripts/skill_contract.sh` PASS；
  `scripts/server_dry_run_selftest.sh` PASS；`scripts/python_check.sh` 0（在主 checkout 跑，
  worktree 的子模块没初始化）。
- 没跑：`handoff_selftest.sh`（没动 schema / handoff）、`ship.sh --check`（没动 `ship/`）、
  `migrate_chain_check.sh`（没升 VERSION）。

## 还没做的（要用户点头）

- 通知里那句带后缀的话仍是「a call's wait ran out before this arrived」；现在 flag 也覆盖
  被 message / cancel 打断的等待，这句话对被打断的那种不完全准确。改字要动
  `scripts/channel_notice_selftest.sh` 的断言，所以没动。
- 可选后续：`waiting_message` 会不会被陈年 `inject`（12-21/12-22 留下的 8 条 `queued`
  通知）永久点亮；以及 `watch()` 要不要静默回收「无 flag 且程序已验证结束」的旧行。
