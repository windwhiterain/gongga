# 2027-01-02 — the IM bridge is dropped

**Superior's verdict:** 放弃并删除 `crates/bridge`。手机上的需求改成"原生 gongga client"；
控制电脑上的 gongga 不靠聊天平台，靠大厂 harness 自带的远程连接（手机 → 大厂 harness → gongga）。

## What was removed

- `crates/bridge/`（`gongga-bridge` 二进制、`channel/qq.rs`、`chat.rs`、`config.rs`、`main.rs`）。
- `Cargo.toml`：members、default-members、`[workspace.dependencies]` 的 `bridge` 别名；
  `Cargo.lock` 随之掉了 `gongga-bridge`、`tokio-tungstenite`、`async-trait` 等只剩它在用的条目。
- `docs/notes/bridge-*.md` 五份与 `docs/notes/README.md` 的 `### bridge` 索引。
- `DESIGN.md` 的 §9（IM 桥接）整节，以及 §1 目录表、§1 形态 1 的客户端模型、§3 `REPLAY_TURN`
  说明、§7 验证表里的三行 bridge 条目。
- `scripts/dev.sh` 的 `bridge` 子命令与 usage（`stop`/`status` 里的 bridge 也一并去掉）。
- 其他 note 里把 bridge 当例子的句子：`cli-bin-gongga.md`、`protocol-channel.md`、
  `protocol-message.md`、`protocol-retry.md`、`server-commands.md`、`server-shell-command.md`、
  `server-subscriptions.md`；说的事实（`get_trajectory` 的 range / cursor、`REPLAY_TURN`、
  `tune_for_peer`）保留，只把"bridge 是调用者"的举例去掉。

## What was left, and why

- `.agents/notes` 里提到 bridge 的旧记录（2026-11-25、2026-12-03、2026-12-04、2026-12-26）是
  历史记录，不改。
- 盘上没有 bridge 的产物：看过 `.dev` 与 `~/.gongga`，没有 `bridge.toml`、没有 bridge 的 journal。
  `pty_bridge.py` 是 `scripts/tui_live.py` 造 ConPTY 的脚本，与这个 crate 无关。
- `protocol::retry`、`get_trajectory --range`、`REPLAY_TURN`、`tune_for_peer` 都是服务端/客户端
  自己的东西，不随 bridge 走（`client` 与 `server/net` 仍在用）。

## Gates (in `.worktrees/remove-bridge`)

`cargo build`（退出 0，锁文件更新）、`cargo fmt --check` 0、`comments-check` 0、
`test-layout-check` 0（12 packages）、`scripts/git_check.sh` 0、`scripts/submodule_clean_check.sh` 0、
`scripts/skill_contract.sh` PASS。
