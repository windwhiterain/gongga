# markdown link 没成 link：wrap 把 target 丢了

Session: `markdown_link`

## 用户问

`agent-animation/benchmark` 输出的 markdown link 为什么没有被正确解析并建立 link。

## 根因

`crates/client/src/document.rs` 的 `inline()` 把 `[words](url)` 解析成两个带
`LinkTarget::Path` 的 `DocumentSpan`（`words` 与 `" (url)"`）——`markdown_target` 也
对 `C:/...` 给出 `LinkTarget::Path`。但 `document::parse` 的每一行走的是
`block(...)` → `inline(...)` → `wrap(...)`，而 `wrap` 逐字符重建 span：`push(row, text,
class)` 只接 `class`，落回 `DocumentSpan::of(text, class)`，其 `target` 是 `None`。
所以整份文档里每个 span 的 `LinkTarget` 在 wrap 之后都没了。

TUI 的 `document_row` 只在 `span.target` 上建 `LinkRange`，并且 `class == Link &&
span.target.is_none()` 时把 Link 降回 Text；所以那些 `(url)` 画成普通文字、没有可点
区间。Desktop 的 `ink::document` 同样只看 `span.target`。同一路径的 `@file(...)` /
`@multimodal(...)`（`reference()` 里 `with_target`）也在 wrap 里被抹掉。

不是语法问题：`document::parse("[x](C:/a.txt)", 80)` 出来的两个 span 已是
`{text:"x", class:Text}` 与 `{text:" (C:/a.txt)", class:Link}`——结构认出来了，只是
`target: None`。与全角括号、反斜杠、`file://`、相对路径这些写法无关。

## 修

- `wrap` 的 `push` 改为接 `&DocumentSpan`，保留 `class` 与 `target`；相邻合并还要
  `last.target == span.target`（否则相邻的两个链接会被并到一个人的 target 上）。
- `wrap` 的 invariant 注释补上 target。

## 验证（worktree，`crates/client/examples/docprobe.rs` 临时探针，未提交）

- 修前：`actual answer: width=80 rows=15 spans=24 with_target=0`；tiny
  `[x](C:/a.txt)` `with_target=0`。
- 修后：`actual answer: ... rows=15 spans=26 with_target=20`；tiny `with_target=2`；
  `@multimodal(C:/a.mp4)` `with_target=1`。
- gates（本 worktree）：见提交后的记录。
