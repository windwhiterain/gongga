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

## 第 12 步那 4608 个 token 不是缓存断了

先看两个数：第 11 步 `input=13322, out=372`，所以第 12 步这条 tape 的"上一条总长"是
`13322+372 = 13694`；而第 12 步 `cached=13694`。**`#cached-token` 正好等于上一条请求的总长，
`#new-token` 正好是本轮新加的那 4608（一次 read 的输出）。** 这正是文章给的 ACCEPT 判据，
一步没漏。

我先前在这里写"视图一变、从第一个被遮住的位置往后键都变了、只能重算"，那是错的，而且正
是文章判为 bug 的那种解释。按下限折半那件事也没有改任何键：`memory_limit` 事件里
`auto_masked: []`、`unmasked_ctx_limit=18302`——一个块都没遮，重发的是同一份几何，index 67 依旧
命中 13694。那 29 秒是生成 1479 个 token（55 tps），不是 prefill。

## 缓存真正断在哪里

按文章的模型（(token, mask) 逐位置 append-only，老位置永不改键，miss 即 bug），这个 build 上
这一轮**一次都没断**：13 步全部满足"cached == 上一条总长"。

唯一量到过的断裂是旧 home 那个：`cached` 冻在 35754、input 一路长到 50730。那是
`gongga_keys` 在分裂之后按本请求的 mask 重算了一格的键（一个位置两个键），也就是文章判为 bug
的那一类，已由 rig `4df988a` 修掉。


## 查了那几处小缺口：不是 mask 变了，是尾巴上的 token

两轮 bench 里，`cached` 少于"上一条总长"的只有五处：-79、-17、-589（home-16887）与
-242、-21（home-17397），其它每一处都正好是 0。这五处都发生在**没有视图变化**的步上
（`memory_limit` 事件整轮只有 0–2 条、`auto_masked` 全空、`view_generation` 没在该步推进），
所以不是"某个位置被重新赋键"，而是上一条 tape 尾部几十到几百个 token 的 token 级差异；代价
是 ≤257ms 的 ttft。按文章的判据它们仍是 miss，但没有定位到具体是哪一行——要定位得在
`gongga_keys` 里把 match 停下那一格的请求键与树里的键并排打出来。

## 真驱逐之后是否还命中：两次都没做成

- 上限 6000：head 2238 + 输出预留 4096 就已经 6334 > 6000，**第一条请求就被 503**。
- 上限 14000：tape 最高只到 9880，始终没碰到上限。

所以"驱逐遮掉一个老块之后缓存是否仍然全命中"**仍然没有在真会话里量到**。最接近的仍是
`masks_prefix_probe`（每轮把更老的块遮掉、`view_generation` 逐轮推进，cached 恒等于上一条
tape 减 4）。

## 顺带量到一个真问题：没测量过时，折半没有下限

上限 6000 那轮，`memory_limit` 连着记了 `10000 → 5000 → 2500 → 1250 → 6 → 3 → 1`，每一次
`auto_masked: []`，每一次重发的都是同一份 11058 字节的请求，最后 turn 以 provider 失败结束。
原因是 `record_capacity_refusal` 里的下限取自 **provider 测量过的可见数**：

```rust
let limit = halved_limit(current, visible.unwrap_or(0));   // memory.rs:1004
```

一个还没成功过一次的会话 `visible` 是 NULL，于是下限是 0，一路折到 1。SPEC 写的是「永远不低于
当前普通尾巴」以及「视图已经在尾巴上时的拒绝应当以失败结束这一回合」——这里两条都没做到：它
既不认尾巴，也不认"再折也没用"，只是把同一份请求重发十几遍。


## 尾部未命中的原因：是 token，不是 mask（2026-11-29 定位）

在 rig 的 `_select_prefill_admission` 里临时记一行（`KVMASK_MISS_DEBUG`，跑完已撤）：match 停在
`prefix_len` 时，把**树里那一格的键**、**本次请求那一格的 token**、以及本次会派生出的键并排打出来。

```
at=7818  tape=10312 req_token=130064 tree_key=130063  tree_masked=False derived_masked=False
at=10366 tape=10499 req_token=130064 tree_key=130063  tree_masked=False derived_masked=False
at=14187 tape=14247 req_token=25765  tree_key=4945    tree_masked=False derived_masked=False
at=14533 tape=16866 req_token=130064 tree_key=130063  tree_masked=False derived_masked=False
at=17658 tape=17793 req_token=130064 tree_key=130063  tree_masked=False derived_masked=False
at=2235  tape=2768  req_token=53     tree_key=330     tree_masked=False derived_masked=False
```

用 rig 自己的分词器把那些 id 解出来：

```
130063 '

'      130064 '


'
4945   '{"'        25765  "{'"
330    'ct'         53     '@'
```

**每一次停下都是"两边的 token 不同"，没有一次是"同一个 token、mask 位不同"**（`tree_masked` 与
`derived_masked` 全 False）。所以：

- **不是 mask 的问题**：视图、键的 append-only 都成立。
- 停下的位置是上一条 tape 的**末尾**：那条 tape 以 `

` 结束，新请求把工具结果接上去之后，
  分词器把这几个换行并成了 `


` —— 上一条 tape 的最后一个 token 因此换了 id，match 就停在
  那里。这是"解成文本再重新分词"在边界上的固有差异，代价是 1 个 token。
- 另有一处停在更早的 14187/14247（`{"` 对 `{'`），是同一类：那个位置上请求里的字节和缓存里的
  不一样（同一段内容两种引号写法）。

也就是说：**尾部未命中 = 请求文本在该位置与缓存时的文本不同**，不是缓存键被改写。要彻底消掉，
得让 wire 带上"上一条 tape 的 token 边界"（或者让 rig 接受一个显式的结尾 token），那是协议层的
改动，不在这一轮。

## 顺带：`at=2235` 那次是会话命名空间撞车

`at=2235` 正好是 head 的末尾，树上那格是 `ct`、请求是 `@`（第一条用户消息的开头 `@file(...)`）。
这是两个 home 的第一号会话共用 `extra_key = gongga-1` 造成的（交接里第 4 条记过），不是本次
请求自己的问题。


## 为什么尾部会变：后面的字节把前一个 token 并掉了

用 rig 自己的分词器直接验的（两条就是停下来的那两种情形）：

```
"x

"     -> [..., 130063]      # '

'
"x


"   -> [..., 130064]      # '


'   ← 多一个换行，前一个 token 换了 id
'x{"a": 1}'  -> [977, ...]          # '{"'
"x{'a': 1}"  -> [1052, ...]         # "{'"
```

也就是说：**BPE 在边界上会把新材料的开头并进前一个 token**。上一条 tape 以一个 `

` 结尾，
缓存下来的 KV 是那个 token 的；下一条请求把工具结果接上去以后，同一位置上变成了 `


`——
token id 不同，KV 当然不能复用，match 只能停在那儿。

为什么不是每一步都停？因为多数接缝上模板用的是原子 token（消息结束标记之类），后面接什么都并不
进去；bench 里绝大多数步 `cached == 上一条总长` 就是证据。停下的那几次都落在模板用**纯文本**
拼接的接缝上（assistant 输出结尾 + 工具结果的换行开头）。这是渲染/分词层面的，不是 mask 层面。

另一种（`{"` 对 `{'`、以及 head 末尾那次 `ct` 对 `@`）是同一位置上**字符真的不同**：和两个 home
的第一号会话共用 `extra_key = gongga-1` 撞在一起的现象一致，树里那一截是另一个会话的分支。

**要彻底消掉**：让每行渲染以原子分隔符收尾（或让 wire 带上上一条 tape 的 token 边界）。前者是
模板/渲染的事，后者是协议的事；两者都不在 mask 这一侧。


## 为什么"尾部变了"：一半是真变了，一半根本不是我们的尾巴

**真变了的那一半**（6 次停下里 4 次）：追加的字节把上一条 tape 的最后一个 token 并掉了。用 rig
自己的分词器验过：`"…

"` 的末 token 是 `130063`，`"…


"` 的末 token 是 `130064`。
模板在 assistant 结尾直接贴上工具结果的换行开头，那个位置上的字符因此从两个换行变成三个——**字节
真的变了**，KV 不能复用，match 只能停在那一格。这是文本协议的边界效应，代价 1 个 token 加本来
就要算的新内容。

**另一半不是我们的尾巴**：rig 的 radix 用 `extra_key` 分命名空间，而 harness 给的 key 是
`gongga-<会话数据库 id>`（`llm.rs:387`），**每个新 home 的第一号会话都是 `gongga-1`**，于是几个
home 的分支住在同一个命名空间里。判据是同一份代码下首个请求的 `cached`：

```
home-16887（rig 未重启）  首个请求 input=3132 cached=2238   ← 一个新会话不可能命中 2238
home-17612（rig 刚重启）  首个请求 input=3132 cached=1      ← 空树，对照组
```

`at=2235` 那次 `ct` 对 `@`（head 末尾撞上第一条用户消息的 `@file(...)`）与 `at=14187` 那次
`{"` 对 `{'`，都是树里那一格来自**另一个会话的分支**。跨会话命中本身不会错：键就是 (token, mask)，
能命中就说明 token 和 mask 都一样，KV 可以用；它只是让"树里这格的 token 和我们的不同"看起来像 miss。

顺带确认：harness **不会**改写已经发出去的行。`messages.content` 的两处 UPDATE 都是迁移
（`backfill_steps`、`backfill_wire_items`），不是每请求重写，所以 `{'` 那种"同一位置字节不同"
不是我们把行重渲染了。

**要动的话**：`extra_key` 里带上 home 的身份（比如 home 路径的短哈希），让几个 home 的会话不再
共用命名空间——现在无害，但它会白占别人的 KV，也让诊断变糊涂。

## 这一轮没做的

- 没有动「驱逐之后要��要保住尾巴的缓存」这个设计问题（要改就得让 mask 边界不动，或让 rig 接受
  更大的可见集——后者的天花板是 23323 个 token 的池子）。
- 2B 这一轮 14 次调用仍然一次都没写文件（patch 0 字节），"能行动" 这个目标没进展。
