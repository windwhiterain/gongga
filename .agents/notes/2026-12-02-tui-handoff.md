# TUI streaming 区 / cmd 行 / 重复渲染（2026-12-02）

## 目标

用户报的四个 bug：渲染两遍、发消息不回 bottom、重开 session 后 cmd block 消失、streaming 区展开后不能滚动/不显示内容。

## 已确认的事实（有证据）

**1. "渲染两遍" 在受控测试里无法复现，我之前的截图是两轮对话。**
fake LLM 每轮回答同一段文字；相邻两轮各一份，看起来像同一行两份。
用唯一句子测：`--answer-lines '["unique alpha sentence only"]'`，帧里出现两次的那一帧，
中间夹着 `idle` 和新的 `$ send_message`，即两轮。真正同轮重复：0 帧。
命令见 `.dev/verify/main-kb3-frames.txt`。

**2. 重开 session 后 cmd 行消失——根因已定位，未修完。**
直接读测试 home 的 sqlite：`.dev/live-home/gongga.db`，`messages` 表。

```
index  kind          role
6    text          user      {"role":"user","content":"reopen keeps cmd"}
7    reasoning
8    text          assistant
```

- 用户消息**有**存（`kind='text'` + `role=user`），所以 user 行重开后能回来。
- `crates/server/src/store.rs:5010` 的 `pub(crate) enum Kind` 里**没有 cmd / cmd_result**，
  所以 `send_message` 的命令行从来没进 transcript，重开自然没有。
- 另一侧：`crates/client/src/main.rs` 的 `PipeSink::line` 原本完全不写 journal，
  所以 client 自己打印的 cmd 行也没有存档。

**3. streaming 区的确定缺陷（已修，在 worktree）**
- `Log::describe` 通过 `stream(...)` 建块并留在 `ledger.streaming`，导致 tool call
  （截图里的 `exec·bash·30000`）占着流式区 → 改为直接 `attach` 进历史。
- 展开绘制用了 `first: start` + `head: start`（双重偏移），内容画出界 → 无内容；
  改为 `first: start, head: 0`。
- `streaming_expanded` 存在 `Ledger` 上，流的生命周期（attach_stream / seal / done）
  都不改它；抓帧确认第二条流到达时区域仍展开。
- 折叠态显示最新一行、展开态显示最后 `block_size` 行，共用同一个 `entry.inner` 偏移与
  `max_scroll`；滚轮走 `scroll_block` 的 streaming 分支（`bound = rows - body`）。

**4. keep-bottom 已验证可用。**
`Panes::line` 收到 `LineKind::User` 就 `pin(name)`；`pin` 同时清 `wants`/`wants_newer`。
`Tui::prepend_rows` 只在 pane 仍 scrolled 时才 `hold_place`，迟到 Older 页不会把 offset 加回去。
L3 `.dev/verify/back-bottom-frames.txt`：wheel up 30 → wheel down 60 → 新消息 `m4 delta`
出现在可视区（`↳ m4 delta`）。

## 当前代码状态

- 主仓 `C:/resource/gongga`：`d8784b9d`，**有用户自己的未提交改动**，不要覆盖：
  `crates/server/src/body.rs`、`llm.rs`、`transcript.rs`（RequestBody 从流式改为整包
  组装 + `Content-Length`）、`crates/tui/src/log.rs`（3 行）。另有未跟踪
  `scripts/monitor_drive.py`。
- worktree `C:/resource/gongga/.worktrees/tui-unlimited-scroll`，分支 `fix/tui-newer-anchor`，
  最新提交 `fafee08f`（wip，未合并），`cargo build` 0 error：
  - `client/src/main.rs`：`PipeSink::line` 把 Command/Result/User/System/Error 写进 journal
  - `client/src/window_cache.rs`：新增 `Cache::line` / `Cache::local_lines`
  - `client/src/window_journal.rs`：`WindowJournal::local_lines`
  - `client/src/window_refill.rs`：`WindowFacts::local_lines`，重放时先画本地行再放事件
  - `tui/src/log.rs`：describe 进历史、展开偏移修正
- 已合并到主仓的历史修复（都在 `d8784b9d` 之前）：`19fd9790`、`933b5bdb`、`9c40567d`、
  `2de268e9`、`a619ed71`、`804e930f`。

## 未结案

1. **重开 session 后 cmd 行**：根因已找到、已修、已用真帧验过（见文末「16:30」一节），
   但改动动到一条 `# Invariant` 的前提，**合并前要用户点头**。
2. **server 侧是否加 `Kind::Cmd`/`Kind::CmdResult`**：已证明**不需要**——重开不需要服务器
   记住 cmd 行，client 的 journal 就有；加 Kind 会动 SPEC 的 transcript 语义与 protocol。
3. 主仓二进制 `target/debug/gongga-tui.exe` 是 15:45 构建、TUI 进程 PID `27708`
   15:46 启动，**不含** `fafee08f`；构建新 exe 需要用户先关掉 TUI，否则
   `os error 5 拒绝访问`。
4. TTFT 10s+：用户报过，server 日志显示 `headers status=200 elapsed=3.9~6.1s`、
   `stream ended elapsed=12~24s`，是 provider 真实延迟，未继续。用户说先不管。

## 下一步

1. 用 worktree 二进制（未被占用）重跑 `.dev/verify/reopen-cmd.script`，确认
   `$ send_message ...` 与 `❯ ...` 重开后都在、且每帧各一份。
2. 通过后把 `fafee08f` 合并进主仓；合并前确认不碰用户那 4 个未提交文件。
3. 请用户关闭 TUI，再 `cargo build` 出主仓新 exe。
4. 只有用户明确同意后才动 server 的 `Kind`。

## 16:30：重开后 cmd 行的真正根因（已修，待批准合并）

**现象（可复现）**：`/set_render_session --session main --show false` 再 `true` 之后，
user 行、答案行都回来，`$ send_message ...` 与 `message accepted by main` 不回来。
`.dev/verify/reopen-cmd6-frames.txt` 的 frame 186。

**根因**（三条，缺一不可）：

1. `Client::set_shown` 把**进出画面两侧**都 `forget_held`：`sync.loaded=false`、`drawn=0`。
2. 于是 `ask_transcript` 取 `-room:` → `FillKind::Whole` → `settle_fill` **清窗**后只重放
   这批行。而 `get_messages` 重发的是 **transcript 行**；cmd 与 cmd_result 只在 `events`
   表里，任何 fill 都带不出来。
3. 上一轮加的 `WindowFacts::local_lines` 重放在 `answer_transcripts` 的 restore 分支，
   其守卫 `drawn >= visible_floor` 在 `drawn=0` 之后永不成立——**那段代码对 rejoin 不可达**，
   所以它从来没生效过（也就解释了为什么上一轮“改了却没验出来”）。

**为什么不是 server 的活**：cmd 行本来就在 client 的 journal 里（`PipeSink::row` 无条件
`journal.event`），渲染器也没有因为窗口隐藏而丢掉它。缺的只是“重开时不要拆窗”。

**修法**（`0efec428`，只动 `crates/client/src/lib.rs`）：`set_shown` 不再声明窗口为空；
`Client::forget_held` 失去唯一调用者，删掉，它那条 “a window that left the frame has no tree”
的 Invariant 随之搬到 `declare_empty`（真正该“从头来”的那条路：transcript 换了）。

**真帧**（`.dev/verify/2026-12-02-reopen-cmd.json`）：

| 场景 | 结果 |
| --- | --- |
| reopen（一轮结束后隐藏再显示） | frame 170 完整：cmd 行、user 行、结果行、tool call、两条答案、idle，钉在新行 |
| 隐藏→显示两轮 | frame 172 两轮都在，两个 `$ send_message` 各一份；再 wheel up 100 能滚回旧行 |
| **轮次进行中隐藏、结束后显示** | frame 159 整轮都在（隐藏期间到达的行没丢） |

**门**：`cargo build` 无新 warning；client 7 + tui 10 单测通过；`cargo fmt --check` 通过；
`comments-check` 对基线持平（基线 2 条，改后同样 2 条）；`test-layout-check` 0 violation。

**合并前要用户点头的一点**：这条改动撤掉的是 `forget_held` 文档里那条 Invariant
（“窗口离开画面就没有树，所以它的行必须重新要”）。上面三个场景说明这条前提已经不成立
（渲染器确实保着隐藏窗口的块），但**改 Invariant 需要授权**。

**另外两件事，不属于这条改动**：

- `scripts/tui_live.py` 生成的 roster 缺 `[provider.model.price]`，本 build 直接拒起服务器
  （`provider fake model "stream-model" states no price`）。`e1a950a7` 之后所有 selftest 的
  roster 都是这个形状。我每次跑 L3 都临时补三行零价再还原；要不要真修（roster 加价）另说。
- “渲染两遍”这次的 run 里又能看见（frame 110-185 两个答案），但 sqlite 说得很清楚：
  `messages` index 10 与 index 13 是**同一轮的两步**（turn=1, step=0 与 step=1），文字相同只因
  为 fake 端点每一步都答同一句。不是 client 画了两次。

## 参考

@file(.agents/notes/2026-12-02-tui-streaming-tail.md)
@file(crates/tui/src/log.rs)
@file(crates/client/src/window_refill.rs)
@file(crates/client/src/window_cache.rs)
@file(crates/server/src/store.rs)
@file(docs/notes/tui-log.md)
