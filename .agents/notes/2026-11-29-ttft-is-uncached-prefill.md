# 2026-11-29 — TTFT is the uncached prefill, and what still makes it large

真 bench 上量了一遍（`sympy__sympy-12419`，mask 模式，`feature/mask-visible` 的构建，
`18afa0bb`，rig 服务 `rig-2b` 在 8313，roster `unmasked_context = 20000`）。

## 现在的 ttft（home-16887，一轮 174 秒、14 次工具调用）

```
#   step  input cached uncached   ttft     lat   out
0     0   3132   2238      894    333    6573   398
1     1   3600   3530       70     93    4364   268
2     2   3938   3868       70     85    6629   407
3     3   4415   4345       70     96    6298   386
4     4   4871   4801       70    102   15407   889
5     5   5933   5681      252    129    1370    75
6     6   6071   5991       80    108   10365   633
7     7   6775   6115      660    257   47077  2881
8     8   9771   9656      115    121    2516    99
9     9  10611   9870      741    423    8597   475
10   10  11933  11086      847    392   22329  1343
11   11  13322  13276       46    142    6912   372
12   12  18302  13694     4608   1990   29489  1479
```

十一步里 `cached` 一直跟住 `input`（差 ≤ 900），ttft 85–423ms。第 12 步一次 4608 token 的
重算把它抬到 1990ms。

## 结论：ttft 就是没命中的 prefill

rig 的 prefill 约 2.3k token/s，`ttft ≈ uncached / 2300`。同一份输入、`cached≈input` 时
ttft 是一两百毫秒，说明排队、head 构建、传输都不贡献。

## 旧的那 16–42 秒是缓存塌了，不是慢

旧 home（`bench-ctn/home-16492`，改前代码）里 cached 在 35754 冻住，input 一路长到 50730，
于是每一步都重算 5k–15k，ttft 16–42s；另有一处 `cached=0 input=9524` 的整段重来（85s）。两个
成因都已修：

- masked 请求算出的 KV 从不进树（本 session 之前的 rig 提交）；
- 分裂把节点的起点挪走、而 `gongga_positions` 还记着旧 id，`gongga_keys` 于是按本请求的 mask
  重算这一格的键 → 一个位置两个键 → 缓存停在那里（rig `4df988a`）。

## 还剩下什么：视图一变，尾巴就全部重算

第 12 步的 4608 是这么来的：请求 84915 字节、可见 18302 撞上 rig 的 `KVMASK_UNMASKED_CONTEXT=20000`
→ **503**（`llm_attempt` seq 63）→ harness 按 SPEC 把 `unmasked_ctx_limit` 折半（`memory_limit`
事件 `cause=refusal, unmasked_ctx_limit=18302`，`view_generation` 1→2）→ 下一次请求带着新的
可见区间重发（seq 67，200，ttft 1990ms），而**从第一个被遮住的位置往后，键都变了**，所以那一段
只能重算。

紧接 seq 69、72 又各吃一个 503，turn 以 `origin=provider` 失败结束。也就是说：在 rig 上，
可见上限（20000）与 KV 池（`total=23323` 个 token）几乎一样大，tape 一旦接近上限，每次驱逐都
要付一整条尾巴的 prefill，连吃几次驱逐就结束回合。

## 这一轮没做的

- 没有动「驱逐之后要��要保住尾巴的缓存」这个设计问题（要改就得让 mask 边界不动，或让 rig 接受
  更大的可见集——后者的天花板是 23323 个 token 的池子）。
- 2B 这一轮 14 次调用仍然一次都没写文件（patch 0 字节），"能行动" 这个目标没进展。
