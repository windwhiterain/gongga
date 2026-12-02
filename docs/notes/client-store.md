# 客户端的那份状态（`crates/client/src/store.rs`）

## 形状

client 开自己的 sqlite，**用 server 的 schema 原文**：`crates/server/src/schema_tables.sql`
与 `schema_triggers.sql`，两个 crate 都 `include_str!` 同一个文件。所以一行在两边是
**同一行**，`(session_id, seq)` 相同。

写者只有一个：`Store::upsert_row`，只被“server 的 delta 到达”这条路径调用
（`WindowJournal::event` ← `Sink::row`）。`messages.id` 是表的主键，而 `(session_id, seq)`
只是索引，所以写入是**先按这两个键删、再插**：同一个 delta 应用两次仍是一行。

`Sink::layout` 把会话表交进来（`Listed.id` ← `SessionInfo.id`），副本据此把 transcript
归到 server 的行 id 下；列表是 id 的唯一来源，副本不自己编。

## 这解决的是什么

旧实现（`window_cache`，已删）把“交出去的行”写成 append-only 记录。mirror 是一段区间，
文件是写入次数的函数：同一批行重放 N 次，文件长 N 倍。按 delta 的键覆盖之后，文件的上界
是 transcript 大小，与重放次数无关。

## 实测

`python scripts/tui_live.py --scenario single-stream --keep-client`：真服务端 + 真窗口，
客户端库里有 28 行、28 个不同 seq，`kind = response`，`session_id = 1`。

## 还没做的

- **跨重启的幂等**只由结构保证（删除+插入按同一个键），还没在同一个 endpoint 上跑两次量过：
  `tui_live.py` 每次换端口，所以每次都是新目录。
- **`sessions` 行没有镜像**：表要求 `session_key`、`model`、`cwd` 等列，线上只带 id 与名字。
  因此客户端库里 `messages.session_id` 暂时指向不存在的 `sessions` 行，外键在客户端
  关掉了（`Store::open` 里写了理由）。表结构与 server 一致，只是约束等行补上再开。
- 原来 `window_journal` 的两个单测（“stamp 跨进程存活”“repoint 忘掉旧 endpoint 的事实”）
  随模块重写一起去掉了：它们断言的是“stamp 单独存盘”这个已被替换的契约。
- 渲染位置重构（`expand_does_not_move_history`）仍是红的，与本文件无关。
