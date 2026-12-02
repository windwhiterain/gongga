# 虚拟位置 + 流式区域展开（2026-12-02，用户新要求）

## 用户要的系统

1. **每个 block 有固定的虚拟位置**。scroll 只改变窗口的虚拟 `offset`，block 按
   `virtual_top - offset` 画在实际的屏幕行上。现在「一加载新的消息整个位置就乱飘」，
   因为位置是每次按块序现算的（Fenwick 前缀和），任何一块长高都让后面所有块的
   屏幕位置变。
2. **不再原地展开**。点开一个 summary，内容不插进历史里（那会让下面的每一行都移位），
   而是渲染在**流式区域**（那个固定高度的 reservation）里。
3. 截图里还看到：同一条 user 消息画了两遍；`▸` 的 tool call **完全不出现**，
   只有它的输出（`↳ {...}`）画出来了。

## 为什么这是一次改写而不是补丁

现在的位置是**推导**出来的：`Ledger.blocks: Vec<BlockId>` + `RowIndex`（Fenwick），
「第 N 行属于哪块」靠前缀和。一块长高 → `reindex_window` → 后面全部移位。

要固定，位置必须**被分配**而不是被推导：

- `Entry` 增 `top: u64`（虚拟行号），创建时分配一次；`height` 可变但 `top` 不变。
- 历史里块的顺序 = 分配顺序；`top` 只增不减。一块长高时，它后面的块的 `top`
  **要么一起平移，要么不允许长高**。
- 用户给的答案是后者：**历史里的块不长高**。会长的东西（流式答案、展开的内容）
  只在流式区域里长，而流式区域是固定高度、贴着窗口底部的，它的增长不改变历史。
  块封口进历史时高度已定，`top` 一次性分配。

这样 `RowIndex` 整个消失：`line_at` 变成对 `top` 的有序查找（二分），
`offset` 是窗口自己的数，不依赖别的块。

## 需要的接口变化（草案）

```rust
struct Entry { top: u64, /* ... */ }        // 分配后不变
struct Ledger {
    blocks: Vec<BlockId>,                    // 按 top 递增
    offset: u64,                             // 窗口的虚拟 offset，滚动只动它
}
impl Log {
    fn place(&mut self, at: BlockId);        // 封口时分配 top = 末尾
    fn window(&self, window: &str, height: usize) -> Viewport;  // 用 offset 找起画点
    fn scroll(&mut self, window: &str, rows: i64, height: usize) -> bool;
}
```

`max_scroll = total_virtual_rows - height`，滚动夹在 `[0, max_scroll]`。
「贴底」= `offset == max_scroll`，新块到达时若原本贴底就跟到新底（用户说的
"不要 auto scroll"仍然只对非贴底生效）。

展开：`toggle` 不再改历史块的行数；它把该块的内容交给流���区域画
（`Ledger.streaming` 从 `Option<BlockId>` 变成「一个被查看的块 + 一个正在写的块」，
或直接复用 `Entry::inner` 让 reservation 读它）。

## 动手顺序

1. **先复现截图里的两个 bug**（重复的 user 行、缺失的 `▸`）。它们是**数据的**
   问题，不是布局的问题，改布局之前必须先弄明白，否则改写会把它们埋得更深。
   判据：真进程（窗口）+ 一次带 tool call 的回合，帧里 `▸` 出现且 user 行只出现一次。
2. `Entry::top` + `Ledger.offset`，`RowIndex` 退场；门禁 7 条必须保持绿
   （`scroll_symmetric` / `blocks_survive_scroll` 正好守这个）。
3. 展开改画在流式区域；`block_size` 的含义随之变成「reservation 的高度」。
4. 门禁补两条：`new_row_does_not_move_view`（贴底时新行到达，屏上已有行不移位）、
   `expand_does_not_move_history`（点开一个 summary，历史行位置不变）。

## 状态

本轮已完成并提交（见 `2026-12-02-tui-cache-model.md`）：滚轮根因、门禁 7/7、
client 的区间。**本节的工作尚未开始** —— 开��前要先做第 1 步的复现。
