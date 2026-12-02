# TUI 的缓存模型与门禁（2026-12-02 交接）

## 目标

用户报的 TUI bug 全部修好，并且**每一类都由门禁钉住**；模型的最终形态是用户定的：

- client 是 server 状态（journal）的副本，自己问服务器；UI 只渲染，**缺什么就向 client 要**；
- 每个窗口的缓存**永远是一个区间，没有洞**；区间外的东西一律丢弃，丢弃时区间不动；
- 两套区间：`expected`（期望，由 scroll + 视口 + margin 算出）与 `actual`（实际持有）；
  新行落在 `actual` 边缘且不超出 `expected` 才接上；
- `expected` 不是连续变化：**滚动累计 step 行才搬一次**，且 `margin ≥ step` 兜住这段连续滚动；
  搬家时「丢掉 `actual \ expected`、请求 `expected \ actual`」；
- 帧是**纯 delta**：`Stream`/`Document` 只带内容；封口要单独的 `Seal`（尚未实现，见「下一步」）。

## 已经做成并提交在 main 上的

1. **门禁**：`python scripts/tui_gate.py`，5 条绿（`user_mark`、`answer_no_mark`、
   `reasoning_streams`、`summary_not_in_region`、`tool_call_once`），**约 18 秒**；
   两条滚动用例（`scroll_symmetric`、`blocks_survive_scroll`）目前红，原因见下。
2. **替身 client**��`crates/mock-client` + `scripts/mock_ui.py`。真窗口 + 替身，无服务器/无模型，
   一条用例 3–7 秒。三个坑已填：封面要按键才走（每 0.3s 送 `x`，并用 `--until` 结束）、
   窗口启动会向终端提问（runner 代答 `ESC[16t`/`ESC[5n`/`ESC[c`/`ESC_Gi=31`）、
   脚本必须以 `server`/`status`/`layout` 三帧开场，`Layout` 还要求 `command`/`quota`。
3. **已修的 bug**（都提交在 main）：
   - `c839d6aa` 滚轮：盒子**真能移动**才收下手势，否则交给窗口（原来会静默吞掉）；
   - `10c72d77` summary 块不参与区间裁剪（它的「位置」其实是 stamp，会被整组裁掉）；
   - `1b34a2e6`/`e3cdb4e6` `❯` 用户标记恢复（之前 `symbol()` 里 `User` 被重复匹配成空串）、
     答案无标签、`folded()` 要求 `sealed`、`attach_stream` 只拒绝已封口块、工具调用重复到达原地更新；
   - `FillKind::Tail => {}`（不再 `rewind`）与 `rewind` 保留 summary 块；
   - `Panes::landed` 对空窗口上报 `(0,0)`，`note_landed` 收到 `(0,0)` 即视为「未加载、不持有」→
     client 会重新发尾部请求。**这是「UI 清空后没人问」的闭环**。

## 红着的两条与原因

`scroll_symmetric` / `blocks_survive_scroll`：runner 注入的滚轮**完全没被窗口接收**
（发 `up30` 后画面一动不动，仍是最后 21 行）。字节与 `tui_live.py` 的 `mouse_sequence` 一致，
坐标也照它的 `rows-6`，仍无效。下一步要复用 `tui_live.py` 里**确实有效**的 `Driver.wheel`
（它走 `self.send` + `wait_ms`），或这两条用例直接交给 `tui_live.py` 跑（40 秒）。

## 当前代码状态

- main HEAD = `f5c38f3b`（wip: an unstated interval refuses nothing），`mbx build` 0 error。
- 刚落的 WIP（`0f233206` + `f5c38f3b`）：
  - `Sync.expected: (i64, i64)` 新字段；
  - `Client::hand_over` 增加「边缘 + 区间内」判断，`Held::bounds()`；
  - **尚未有人计算 `expected`**（仍是 `(0,0)`，为此加了「`(0,0)` 表示还没人声明 → 一律放行」的护栏，
    否则所有行都会被丢，窗口画不出东西）。
- 分支 `fix/tui-newer-anchor`（worktree `.worktrees/tui-unlimited-scroll`）仍保留今天的另一套历史，
  main 上的 squash 已包含其中被验证的部分；**不要再从该分支合并**，以 main 为准。
- 用户自己的未提交改动：`.agents/notes/2026-12-02-home-version-migrations.md`（M）、
  `.agents/notes/classify.py`（??）、`scripts/monitor_drive.py`（??）——���要动。
- `target/debug/gongga-tui.exe.locked*` 是运行中窗口锁住后改名的旧二进制，可删。
- 用户的 TUI 在自己会话里跑，重编 main 前若 `os error 5`，用「改名让开 + 重编」的办法。

## 下一步（按顺序）

1. **`runtime.rs` 里算 `expected`**：收到 `UiIntent::Landed`（`actual` + scroll）时，
   以 `step`（一屏）为步长、`margin ≥ step` 判断是否搬家，搬家则
   `ui.sink().trim(expected)` + 请求 `expected \ actual`（用现有 `begin_fill(range)`，追加不清）；
   同时 `client.note_expected(name, first, last)`。
2. **把 `Held` 收成单区间**（`first`/`last` 两个数）：删 `hole()`/`cut_above`/`drop_range`/`trimmed`
   以及 `run` 列表——模型里没有洞。
3. **纯 delta**：`Stream`/`Document` 去掉 `done`，新增 `RenderMessage::Seal{window,key}`；
   client 在 `done` 处改发 `Seal`；TUI 的 `folded()` 只依赖 `sealed`。
4. **门禁补三条**：`edge_append`（期望区间内边缘新行接上）、`outside_dropped`（区间外新行不应用、
   滚到才出现）、`scroll_symmetric`/`blocks_survive_scroll`（滚轮用 `Driver.wheel` 的通道）。
5. 全部绿之后才动 server（`tool_call` 的 head 是否需要进 transcript 由用户定）。

## 参考

@file(scripts/tui_gate.py)
@file(scripts/mock_ui.py)
@file(crates/mock-client/src/main.rs)
@file(crates/client/src/runtime.rs)
@file(crates/client/src/lib.rs)
@file(crates/tui/src/log.rs)
@file(crates/tui/src/panes.rs)
@file(.agents/notes/2026-12-02-tui-handoff.md)
@file(.agents/notes/2026-12-02-tui-streaming-tail.md)
