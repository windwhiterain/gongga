# WIP: a running row's clock keeps its deadline — `fix/tui-tool-clock`

用户报：TUI 里 tool running 时渲染时不时卡住（不转，时间不动）。
设计记录在 `docs/notes/tui-pipe.md`，"The clock branch"。

## 根因

`crates/tui/src/pipe.rs` 的时钟分支是 `tokio::time::sleep(CLOCK)`，而这个 sleep
在 `select!` 的**每一轮**重新创建。别的分支（client 的帧、键盘、关窗）只要在
100ms 内先返回一轮，这一轮的 100ms 就白等了。于是帧的到达间隔短于 100ms 时，
tick 永远不触发：时钟行钉在最后一次写下的字上，流一停才跳一大步。

工具一边跑一边吐输出正是这种流，所以"tool running 时卡住"。

复现（`scripts/tui_live.py`，fake endpoint，工具在 3.5s 里输出 46 行）：
整段读作 `⠧ 1.0s` 不动，输出停下后的第一帧直接跳到 `⠋ 4.3s`。

## 修

deadline 属于 loop，不属于某一轮：`sleep_until(next_tick)`，tick 触发后再上弦。
空闲时 deadline 停在过去，一个调用开始时立刻补一帧，那本来也是流要的一帧。

## 证据

- 修后同一场景：`1.1s → 4.2s` 全程在走，输出每秒上百行的同时帧间隔仍 ~100ms。
- `scripts/tui_live.py --scenario single-stream` 的闪烁数字与修前一致
  （blank 2 / collapse 1 / erase 2 / row-loss 1），没有多出重绘。
- 工具结束后窗口安静：最后一帧之后 1.7s 内不再重绘。
- 机器可读记录：`.dev/verify/<sha>-tui-clock.json`。

## 门

`cargo build`、`cargo fmt --check`、`test-layout-check`、`scripts/skill_contract.sh` 绿；
`comments-check` **红**，但红在 `crates/client/src/{frame,lib}.rs` 的 10 条
既有 section-too-long 上，与 main 逐条比对相同（本改动没有新增，pipe.rs 不在列表里）。
