# 2026-11-28 — a split moved the node, and the key followed it to a second owner

交接里未结案的第 2 条（`pool memory leak detected`，450 个槽）查到了，根因不在所有权簿记，
在**取键**这一步。

## 复现

rig，`rig-2b.service`，`masks_prefix_probe.py`：blocks 8 一次 → 无泄漏；blocks 8 再 12 →
第二条请求结束后 `on_idle` 报

```
[full] total=23323, available=20772, evictable=3001, protected=0, session_held=0, uncached=0
```

`available+evictable = 23773`，比 total 多 450。把 `visible` 换成「全可见」（`RIG_VISIBLE=12`，
同一份 tape、同一 chunk 切分）→ 不泄漏。所以是 mask 特有的，不是通用 chunked prefill。

## 定位

临时在 `_check_full_pool` 的泄漏分支里加一次普查（`all_values_flatten()` 与
`get_all_free_pages()` 对账），跑完即撤：

```
node_slots=4225, backed=3001, unique=2551, dup_free=0,
repeated_slots=450, repeated_sum=450, repeated_lo=840, repeated_hi=1289
```

- `unique=2551` 正好等于 `total-available`：没有任何树槽是空闲的，450 不是「释放了别人的槽」，
  而是**同一个槽被两个节点各记了一次**。
- 树形状（id, 起始位置, 键长, 槽数, 非零槽）：

```
(13,    0, 2048, 2048,  824)   请求 1 第一块 prefill
(16, 2048,  450,  450,  450)   请求 1 第二块（450 个可见槽）
(14, 2498,    4,    4,    4)   请求 2 匹配停在 2498，切出来的右半
(17, 2048, 1651, 1651, 1651)   请求 2 插入的新节点
```

  16 与 17 是节点 13 的两个**兄弟**，起点都是 2048；17 的键首 token 是 `44 | 1<<40`（掩码位），
  16 的是 `44`。同一个位置两个键。
- `gongga_positions` 在泄漏时的内容：位置 2048/2497 → 节点 14（起点 2498），位置 2498 → 节点 17。

## 根因

`gongga_keys` 用「记录下来的节点 id」加 `_gongga_node_start`（按父链算起点）来取这一格存下的
pair。分裂保留 id、挪动起点，而这一次 id 落在了**右半**：位置 2048..2497 仍记着那个现在已经
从 2498 开始的节点，于是每个 offset 都是负的，取不到，`gongga_keys` 落回「按本请求自己的 mask
重新算键」。

那正是 `ea1b3ec` 立下、`gongga_keys` 文档里写死的不变量要防的事：一个位置第二次被赋键 →
分支在同一位置劈成两叉 → 新节点把请求行里那份（从旧节点抄来的）槽重新发布一遍 → 450 个槽两个
所有者。`ea1b3ec` 的守卫（存下的 pair 必须携带本位置的 token）只能拦「用错 pair」，拦不住
「不用 pair」。

## 修法（rig `4df988a`）

覆盖这一格的节点是记录节点的**祖先**，而 `gongga_holder` 早就在走这条链。把那段走法提成
`_gongga_covers(node_id, position)`，`gongga_holder` 与 `gongga_keys` 共用：

- `gongga_keys` 按记录 id 缓存 `(node, start)`，一次请求里每个 id 只走一次父链；
- 走不到覆盖节点（位置确实不在树里）才落回本请求的 mask；
- 顺手删掉 `_gongga_node_start`（修完没人再用）。

## 判据（rig 上真跑，服务不重启、泄漏计数不变）

- `masks_prefix_probe.py` 8/12/16/20/24：`cached 2498/3695/4875/6055` 对上一条 tape 的
  `2502/3699/4879/6059`，`#new-token` 只剩各请求自己新增的 1184..1201，ttft 0.22–0.38s。
- `bench_shape.py`：`R2 ok 82.7s`、`R3 ok 26.7s`，`vis=11680`。
- `verify_big.py`（之前必崩）：`full0 2.89s·fact· mask1 6.19s· pressure0 34.22s· mask2 6.09s·
  recall3 25.77s· full5 2.83s·fact`，事实两次都答对。
- 三次都 `grep -c 'pool memory leak'` 不变（15，全是本次修复前的历史行），`is-active` 仍是 `active`。

## 仍未做

真 bench 的 TTFT 与 2B 的塌缩计数（交接第 1、3 ��）——这一轮没跑。
