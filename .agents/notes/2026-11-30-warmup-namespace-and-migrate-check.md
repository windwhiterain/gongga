# 2026-11-30 — warmup 的命名空间，与 call_memories 迁移的真数据验证

接手 `benchmark` 的交接单，做完「未结案」第 1 条与第 3 条。两条都有数字，
数据落在 `.dev/verify/321fdc81-migrate-and-warmup.json`。

## 1. warmup 进了共享命名空间 —— 已修（rig `0ed8ea7`）

交接单说「共享树根部是 warmup 的分支」，并且把这个当成一次真实的 miss。**这个判断只对
一半**：`KDBG stopkeys` 里那唯一一条 `prefix=1 tape=34264` 的停下，在位置 1 树里是 608
（`'The'`）、请求是 130072 —— 位置 0 是同一个 token（BOS），所以那一次只损失了 1 个 token，
不是 34 k。**warmup 从来没有挡住任何真实会话的 head**，它只是让「空树」这条判据读起来像
「别人的分支」。

修法仍然是值得的，因为它把一条会误导人的信号从日志里拿掉：`_execute_server_warmup` 的
`/generate` 现在带 `cache_salt` 与 `extra_key` 都是 `__sglang_server_warmup__`
（前者分树，后者分 `gongga_positions` 账本）。两侧都量了：

| 请求 | 修前 | 修后 |
| --- | --- | --- |
| warmup 同文本，无 salt | `cached=6/7` | `cached=1/7` |
| warmup 同文本，带自己的 salt | — | `cached=6/7` |

剩下的那 1 个 token 是 `/health` 那条 `input_ids=[0]` 的探测请求写进共享树的 BOS；它和任何
请求的首 token 本来就一样，是**真命中**，不是污染，没必要动。

## 2. `call_memories` 迁移：真 home 上从没跑过 refill 路径 —— 现在跑过了

`1a91a010` 把唯一键从 `(session_id, call_index)` 换成 `(session_id, call_index, start_index)`，
SQLite 改不了约束，于是「改名、重建、回填、重算计数」。**活着的 home 是同一份 build 迁过的，
但当时 `call_memories` 是 0 行**，所以回填与重算那一段在任何真数据上都没执行过——
这正是交接单担心的「发布给别人的 home 之前先拿副本跑一次」。

做法（`.dev/migrate-check/`）：sqlite backup API 取活 home 的快照，把 `call_memories`
换成上一版的 DDL 并写入 6 行（session 441 有 memory 视图：`view_generation=2`、
`unmasked_tokens=14556`；session 300 没有），再把 441 的 `unmasked_count` 故意设成 999。
用 321fdc81 的二进制在这个副本上起服务端（随机端口、自己的 key、dial 到 greeting 为准）。

结果：

- `call_memories_legacy` 已 drop，唯一键是 `(session_id, call_index, start_index)`；
- 6 行的 `memory_id` 原样保留（1..6）；
- `start_index` 按 transcript 重算：441 是 `9→7, 12→11, 16→14`，300 是 `6→6, 10→9, 12→12`；
- `end_index` 一律等于 `call_index`；
- `unmasked_count` 999 → 2（1 个可见 block + 1 个可见 call），**没有**给 300 凭空造 state 行；
- 第二次启动逐行一致 —— 迁移是幂等的。

一个顺带发现：迁移代码里那句注释「Invariant: the table set aside has no `start_index` or
`end_index`」**是错的**——上一版的表两个字段都有。回填时把它们的值丢掉、从 transcript 重算，
语义上没错（重算出来的就是同一段），但注释与事实不符，谁读谁被误导。

## 第 2 条：答案预留改成 ceiling/4 的上限（`e7d8b952`，已合 main）

用户的裁决是 `min(max_output, ceiling/4)`。落地时多了一件事：**预留的那个数必须就是请求
自己声明的答案预算**，否则每次请求都会送出一份 provider 必然拒绝的 body（`fit_answer`
能纠正，但每一步都多一个来回）。所以两处共用一个 `LlmClient::output_reserve(ceiling)`：

- `memory_token_limit`：可见上限 = `min(limit, ceiling) - reserve`；
- `stream` 新增 `answer_budget` 参数，请求的 `max_output_tokens` 就是它。

两侧都在 rig 上量了（同一份 roster、同一个问题、一条请求）：

| build | rig 记下的 `requested_output` | 可见行留下的 |
| --- | --- | --- |
| 321fdc81（改前） | 4096 | 8000 − 4096 = 3904 |
| e7d8b952（改后） | 2000 | 8000 − 2000 = 6000 |

roster 声明 `unmasked_context = 8000`、`max_output = 4096`，所以 `8000/4 = 2000` 才是那个
起作用的数；20000 的 provider 上这个改动**一个数都不变**（`min(4096, 5000) = 4096`）。

没观测到的：遮罩本身。可见上限是同一个数、同一个式子减出来的，但要看见一次真的遮罩，
需要一条可见 tape 超过 6000 的会话 —— 那是��轮 bench，不是一次探针。

## 没做、要用户裁决的

- 交接单第 4 条：offload 释放的行下次要用时 `host_hit=0`，退化成整条 tape 重算。
- `2026-11-29-why-the-tree-forks.md` 里那个「`gongga_positions` 账本是全局的」——真实
  会话全走 `extra_key=None`，两个 mask 不同的会话在同一位置会拿到对方的键。是潜在**正确性**
  问题，但这一轮没有任何一次观测到（六次停下全是 token 不同、mask 都相同）。
