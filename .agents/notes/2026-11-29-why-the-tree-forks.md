# 2026-11-29 — 树为什么会分叉：它本来就只有一棵，而位置账本也是全局的

## 事实一：`extra_key` 从来没有被设过

- rig 侧：`extra_key` 只来自请求体那个字段（`protocol.py:1988`，`serving_responses.py:618`）；
  **`prompt_cache_key` 在 `entrypoints/openai/` 与 `managers/` 里一次都没出现**，没有任何地方把它
  映射成 `extra_key`。
- harness 侧：只发 `prompt_cache_key`（`llm.rs` 的 cache_affinity 分支），从不发 `extra_key`。

所以每一次请求的 `extra_key` 都是 `None`，`RadixKey(token_ids, None, cache_salt)` —— **所有会话
共用一棵树**。这正是「不同 session_key 也要合并一个 tree」，不是 bug。

## 事实二：共用一棵树 + 共用同一段 head ⇒ 在第一条不同的消息处分叉

所有会话的 head（instructions / tools / agents_md / index）是同一段文本，于是每个新会话都从同一个
根往下走，走到第一条不同的消息才分开。量到的 `at=2235` 就是 head 的末尾：树上那格是另一个会话的
第一条用户消息（`ct`），我们的是 `@file(...)`（`@`）。`at=2953` 的 `{"` 对 `{'` 同理——两段不同的
工具输出在同一位置上恰好写成两种引号。

这是分叉的**正常**形态：两条 tape 在那一格之前逐字节相同，之后不同。

## 事实三（真问题）：位置账本也是全局的

```python
self.gongga_positions: dict[Any, dict[int, tuple[int, int]]] = {}   # unified_radix_cache.py:219
```

键就是 `extra_key`，而它恒为 None，所以这张「第 p 格写在了哪个节点」的表**被所有会话共用**：

- 两个会话在同一位置 **token 不同** → 键不同 → 分叉（正常，就是上面量到的）；
- 两个会话在同一位置 **token 相同、mask 不同** → `gongga_keys` 会复用**对方**存下的键，等于把对方的
  mask 当成自己的。这是错的，而且从外面看不出来。

树共享是对的（同样的 `(token, mask)` 序列，KV 就该一样），但**位置账本记的是「我写过什么」，必须
每个会话一份**。

## 修法

- 树的 `RadixKey` 保持不带 `extra_key`（继续一棵树）；
- `gongga_positions` 换成按会话分（rig 的请求体里有 `session_id`，harness 也已经在发
  `prompt_cache_key`，两者任选其一，只要真正传到 `Req` 上）；
- `gongga_holder` / `gongga_keys` / `gongga_slot_at` 三处跟着换键。

这一轮只查清、没有改代码。
