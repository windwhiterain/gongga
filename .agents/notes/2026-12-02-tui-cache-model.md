# TUI 的缓存模型与门禁（2026-12-02 交接，续）

## 本轮结案的两件事

### 1. 滚轮根本没被发送 —— 不是窗口的问题（`4b4ed550`）

`mock_ui.py` 的 `gesture()` 闭包读的是外层 `rows`，而帧循环里 `rows = grid.rows_text()`
**重新绑定了同一个名字**。于是 `play()` 拿到的是一个 list，`rows // 2` 直接
`TypeError`，线程静默死掉，一个字节都没写。`play()` 没有 `except`，所以每次跑都像
「窗口忽略了滚轮」。这就是前一轮把字节、坐标、间隔都验过却仍找不到原因的全部原因：
**它从没到达窗口**。

- `point` 在帧循环之前算好，是个 tuple，谁也改不了它；手势失败现在会打印。
- `scroll_symmetric` 第一次跑就绿。
- `blocks_survive_scroll` 随后红在自己的断言上：它读最后一帧，而最后一帧已经回到最新行，
  顶部那两个块**不可能**在屏上。改成读「两个标记都在、且看不到 `filler 30`」的帧
  （只有滚动上去才可能），并要求最后一帧回到最新行。
- 门禁：7/7 绿，约 60 秒。

判据：`python scripts/tui_gate.py` → `7 case(s), 0 failure(s)`。

### 2. 每个窗口一个区间，按一屏搬（`accc9fe6`）

- `note_landed` 只记「窗口到哪一行结束」，**不再**用报告改写 `held`。报告是上一帧画的，
  中间落地的 fill 会被它抹掉——上一轮「重复渲染 / 行消失」就是这么来的。
  `held` 只由 `hand_over`（交出一行）和 `trim_held`（区间收走）写。
- `expected` = 视口 ± 两屏；只有当视口离开「距两边各一屏」的带子才搬一次。
  搬家时两半都丢掉区间外的东西，`ask_the_interval` 去要区间够到而手上没有的那一段
  （手上什么都没有时要的是 tail，不是 transcript 的第一行）。
- 门禁全绿，client 7 + tui 10 单测通过，comments-check 每个改动文件都不高于基线。

## 未结案，且这一条很关键

**门禁看不见 client。** `mock_ui.py` 把 `gongga-mock-client.exe` 复制成
`bin/gongga-client.exe`，窗口启动的是它——`expected` / `held` / `hand_over` 一行都不跑。
所以「每一类 bug 都由门禁钉住」对 **TUI** 成立，对 **client 的缓存模型**不成立。
后者只能靠真进程（`tui_live.py`）。

**真进程这条路现在不通**（本轮实测）：

- `.dev/live-home/ship` 是一个没有 `ship.toml` 的半截 clone，server 直接拒绝启动：
  `is not a clone, so it is not the shipped content`。删掉 `.dev/live-home` 后能起。
- 起了以后跑 `--scenario wheel-after-unfold`，50 秒、254 帧，**没有一帧有 session**
  （`grep -c ctx` = 0），最后一帧是 `0 session(s)`。server 日志里 content checkout 在
  13:31:27 才移动到目标 commit，而窗口 13:31:07 就连上了——**这是启动竞态，不是缓存模型的
  证据**。下一次要跑真进程，先确认 frames.txt 里出现过 session 再读结论。

## 下一步（按 note 原顺序）

1. **`Held` 收成两个数**（`first`/`last`）：`hand_over` 已经保证只在边缘接行，所以
   `runs` 永远只有一个；`hole` / `cut_above` / `floor` 随之消失。纯化简，改完跑门禁。
2. **纯 delta**：`Stream`/`Document` 去掉 `done`，新增 `RenderMessage::Seal`。这会动
   `render_wire` 与**所有**门禁脚本的帧（现在都写着 `"done":true`），要一起改。
3. 门禁补 `edge_append` / `outside_dropped` —— 注意上面那条：它们能钉住的只是 TUI 的
   渲染，钉不住 client 的区间。

## 参考

@file(scripts/tui_gate.py)
@file(scripts/mock_ui.py)
@file(crates/client/src/runtime.rs)
@file(crates/client/src/window_refill.rs)
