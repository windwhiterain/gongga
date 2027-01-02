# Encrypted reasoning replay recovery

日期：2026-12-05

## 问题

`pcg` 从 MiniMax M4 显式切到 `stepfun-plan/step-5` 后，历史 reasoning item 中的
MiniMax `encrypted_content` 被原样回放，StepFun Plan 返回：

```text
HTTP 400 Bad Request: ... "Encrypted content is not supported."
```

只读查询确认该会话有 31 条 reasoning 行带 blob。当前 schema 没有可靠的 producer
边界：`sessions.model` 只是当前模型，模型切换计数只在内存里，旧 reasoning 行也没有
provider/endpoint stamp。因此不能按当前模型猜测旧 blob 的归属。

## 设计

保持默认路径不变：普通 Responses 请求继续逐字节回放 stored item，DeepSeek 等接受
blob 的 endpoint 行为不变。

当 provider 明确返回 `Encrypted content is not supported` 且本次尝试尚未产生输出时，
`LlmClient` 只重建当前请求一次：

- 不发送 `include:["reasoning.encrypted_content"]`；
- 从 Responses reasoning item 移除 `encrypted_content`；
- 不改写数据库中的 transcript 行；
- 不根据 session 当前模型推断 producer；
- 第二次同样的拒绝按普通 4xx 失败，不循环。

这条恢复是 provider-agnostic 的，不需要修改 provider 配置，也不引入 schema migration。

## 验证

- `cargo check`：exit 0。
- `cargo build`：exit 0；最终构建 `4 hits, 1 misses, 1 incremental`。
- `cargo fmt --check`：exit 0。
- `test-layout-check --config test-layout.toml`：exit 0，0 violations。
- `bash scripts/skill_contract.sh`：exit 0，12 skills。
- `bash scripts/ship.sh --check`：exit 0，protocol 23 一致且已发布。
- `bash scripts/retry_model_switch_selftest.sh`：exit 0，15 个场景全部通过。
- `comments-check` 全仓仍有既有基线违规；逐文件对比 `main`：`body.rs` 3→3，`llm.rs` 5→5，没有新增。
- 隔离真实 server 探针：第一个请求带 foreign blob 收到 400；第二个请求去掉 `include` 和
  `encrypted_content` 后完成 turn；SQLite 原行仍保留 blob。exit 0，5s。
- 真实 provider 回放：StepFun Plan foreign blob=400、stripped=200；DeepSeek 自己的 blob=200。
  exit 0，5.217s。

证据文件：`.dev/verify/185d08ce-encrypted-reasoning.json`。
