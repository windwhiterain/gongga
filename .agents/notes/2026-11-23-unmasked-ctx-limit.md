# 容量驳回驱动的 unmasked_ctx_limit（WIP）

分支 `unmasked-ctx-limit`，worktree `.worktrees/unmasked-ctx-limit`。

这份是**实现记录**（分支、门禁、e2e）。设计来源与当时那台 peer 的测量在
`2026-11-22-unmasked-context-limit.md`（名字相近，职责不同；那份的 Contract 一节已标注四条被
取代的条款）。当前契约在 `docs/notes/server-live-compact.md` 与 SPEC「Memory Mask」。

## 已实现

- SPEC「Memory Mask」新增三条：会话级 `unmasked_ctx_limit` 初值 = provider 的
  `unmasked_context`（× `ctx_limit`）、每次显式容量驳回减半且不低于普通尾部、连续成功
  升一档且封顶；每次下调提交 cause `refusal` 并推进 `view_generation`。
- `crates/server/src/llm.rs`：`capacity_refusal(message)` —— 超时、断连、坏答案、4xx 参数错
  都不算。**已由 `f30a35b8` 收窄**：不再认裸 503/507，只认明说设备内存 / KV cache / 窗口数的
  措辞（裸 503 现在算可重试的瞬时错误——代理的 HTML「temporarily unavailable」曾把新会话的
  可见上限砍到 nothing）。副作用：旧测试
  `memory::tests::a_stated_capacity_refusal_counts` 仍按旧措辞断言，长期红；未经用户许可不改测试。
- `crates/server/src/memory.rs`：`memory_state` 新增 `unmasked_ctx_limit` /
  `unmasked_ctx_streak`（幂等 ALTER 迁移）；`Store::unmasked_ctx_limit`、
  `record_capacity_refusal`、`record_unmasked_success`；FIFO 头驱逐抽成 `mask_fifo_head`
  供限制与驳回共用。
- `crates/server/src/agent.rs`：`memory_token_limit` 取会话级值并夹到 ceiling；
  驳回时下调→记录事件→重新走一步（不是重发同一请求）；成功计数每 3 次升一档。

## 判据

- `cargo build -p gongga-server` 通过。
- `cargo test -p gongga-server --lib memory::tests` 4 passed；
  `--lib agent::` 12 passed。
- 门禁：`cargo fmt --check` 干净、`test-layout-check` 0 violations、
  `scripts/skill_contract.sh` PASS、`comments-check` 与基线同为 10 条（无新增）。
  `ship.sh --check` 在 worktree 里没有 `ship` checkout，未判。

## 已补：真进程 e2e（2026-11-24）

原「未做」的那条已经跑过：`bench2b/sy2`（rig 的 minicpm5-2b，sympy-13091）撞到真实容量驳回，
`memory_view_events` 出现 `action=mask, cause=refusal`，两个 block 被驱逐
（`unmasked_count=0`），`unmasked_ctx_limit` 减半到 12468，下一次请求带着更小的 view。
证据：`.dev/verify/bench-new/home/gongga.db`；读数见
`2026-11-24-mask-2b-harness-coordination.md` 与
`.worktrees/mask-2b/.dev/verify/7663f6a0-tail-composition.json`。

仍未做：把这条 e2e 固化成 `scripts/*_selftest.sh` 形态。`.dev/probe/diff_mode_probe.sh` 已经是
一行 verdict 的门禁脚本（22 checks，一个服务端生命周期），但它跑的是 mask-capable **fake**；
缺的是真模型那一侧的 selftest。

## The strongest e2e so far, and one refinement (2026-11-24, real 2B)

Data: `.worktrees/mask-2b/.dev/verify/d6be6bdc-two-designs-real.json`. Two instances, one server
lifecycle, diff mode, `rig-lan/minicpm5-2b`.

`django__django-16560` is the clearest refusal-driven run measured on this machine: the limit
walked **20000 -> 10000 (19 blocks masked) -> 15735 (20 masked) -> 18127**, `view_generation`
61, while the tape grew to **30622** and the visible set was held at **18127** — a 12495-token
gap. All 11 file ranges and 39 of 40 thought blocks were masked; the one left visible was the
current round's tail.

**Refinement worth carrying: a capacity refusal is not always a masking event.** The rig refuses
on *input + output*, e.g. `unmasked input 16158 plus requested output 4096 exceeds
KVMASK_UNMASKED_CONTEXT=20000`. On `sympy__sympy-13091` four such refusals were absorbed by
shrinking the requested output (4096 -> 3842 -> 3348 -> 2861): the limit stayed 20000 and
**nothing was masked**. Only django's `21348 + 1671`, which no output shrink could fit, lowered
the limit. So "refusals happened" and "the view was reduced" are two different measurements, and
a run can have the first without the second.
