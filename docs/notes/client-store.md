# 客户端的那份状态（`crates/client/src/store.rs`）

## 形状

client 开自己的 sqlite，**用 server 的 schema 原文**：`crates/server/src/schema_tables.sql`
与 `schema_triggers.sql`，两个 crate 都 `include_str!` 同一个文件。所以一行在两边是
**同一行**，主键相同。

写者只有一个：`Store::upsert_row`，它只被“server 的 delta 到达”这条路径调用。
`(session_id, seq)` 是 server 给这行的身份，写入是 `INSERT OR REPLACE`——同一条 delta
应用两次就是一次。

## 这解决的是什么

旧实现把“交出去的行”写成 append-only 记录（`window_cache`）。mirror 是一段区间，
文件是写入次数的函数：同一批行被重放 N 次，文件就长 N 倍。按主键 upsert 之后，
文件的上界是 transcript 大小，与重放次数无关。

## 还没接上的部分

- 线上还缺 session 的数字 id：`messages.session_id` 引用 `sessions(id)`，而
  `SessionInfo` 只带 `name`。要先在 protocol 加 `id`（`#[serde(default)]`，老客户端忽略），
  再把 `Sink::row` 的写入改到 `Store::upsert_row`，并让 `events()` 改读这张库。
- 在接上之前，`window_cache` 仍是当前的写者；`Store` 已建库、可读写，但还没有调用方。
