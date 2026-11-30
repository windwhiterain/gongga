# 2026-11-30 — offload 的真相：被遮的位置根本不持有 KV

## 根因（实测，不是推理）

`KVSPAN` 探针（`gongga_keys` 里、按 `KVMASK_SCHED_DEBUG` 打开，对被遮位置查账本）：

```
drops=6 {'sink': 51}
```

**每一个被遮位置持有的都是 slot 0 —— 池子的 sink。** 来源是
`gongga_prefill.scatter_sparse_extend`：它只为可见位置分配 slot，其余整行写 0。

后果链条，每一环都有数字：

- `gongga_offload_masked` 走的就是这些位置 → `slots` 全是 0 → 写进 host 的是零行、
  `free()` 掉零个真 slot；`freed` 数的是 `len(value)`，不是真的行数；
- 所以 212 条请求 `host_hit` 全是 0（bench 三轮都是），recall 一次都没跑过；
- 所以「offload 改好了」这句话当时唯一成立的证据是 `freed=77/636` 与「30k prefix 在 23k 池上跑通」——
  后者成立是因为被遮行本来就不占池子，跟 offload 无关。

## 改了什么（`gongga/2b-serving`，WIP，**未部署**）

| 改动 | 为什么 |
| --- | --- |
| `scatter_sparse_extend` 变成对分配结果的恒等；`visible_slot_count` 数整条 extend | 被遮位置要拥有真 slot，offload 才有东西可搬 |
| 新增 `slot_extend_len`，池子���账六处改用它 | 记账必须与分配一致，否则先 OOM 后 offload |
| `alloc_for_extend` 在分配前先 offload 本请求自己的被遮 span | admission 把内部节点也算作可驱逐，估计偏乐观 |
| `_track_write_through_node` 在 host 写之前登记 | 不登记则 ack 找不到条目：第一次真 offload 就 `KeyError: 39` |
| 交还后 `value = None`（而不是 `zero_()`） | 零值仍宣称拥有那些行，下一次驱逐二次 free：`pool memory leak detected ... protected=2008`，恰好等于 `freed=2008` |

改后逐条量到：

- 被遮位置：`{'device': 51}`；
- 被搬走的 span：`KVOFFSPAN rows=306 nonzero=306`（每个节点）；
- 释放：`freed=8026 need=9669`；
- **host 读回第一次发生**：`host_hit=3009/3763/559`。

## 仍然是红的

压力探针（`RIG_BLOCKS=40,50,60,68`，池 23 323）几步内就让 scheduler 抛异常，最后一次是
`freed=1836/3043` 之后 `host_hit` 仍然全 0。未结的三条：

1. **tape 大于池子这件事没有解**：120 块 × 306 ≈ 36 720 token 对 23 323 的池，一旦「每个位置都
   拥有 slot」，整条 tape 不可能常驻；被遮 span 必须能**从整棵树**被 offload，而现在只走
   「本请求自己的 drops 且 ≤ prefix_len」。
2. offload 与驱逐的次序：admission 把内部节点算作可驱逐，`alloc_token_slots` 在 offload 补足前
   就抛 OOM。
3. 泄漏那条只是**表面修好**（`value=None`），真正的二次 free 是否绝迹，要等 1、2 修完后重测。

## 服务状态

- rig 上**运行的**是 `0ed8ea7`（最后一次不崩的提交），`rig-2b` healthy；
- WIP 在分支 `gongga/2b-serving` = `a74fad4`（本地领先 origin 3 个提交，**没有推**）；
- 数据：`.dev/verify/eeda3ea-offload-keeps-kv.json`。

## 下一任从哪里开始

按上面 1→2→3 的顺序做，判据不变：一轮里被 offload 的 span 再被读到时 `host_hit>0`、
`cached == 上一条 tape 总长`、**零崩溃**。探针在 rig 的
`exp/2b-rig/masks_prefix_probe.py` 与 `offload_span_probe.py`，日志 `/home/whting/kv-mask/exp/2b-rig/2b-mask.log`。
