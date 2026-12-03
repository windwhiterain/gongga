# 2026-12-03 — relay 拒绝"长命令"：是 write 模板的 `; ` 胶水，不是 relay 有限制

起因：用户报"relay 总是拒绝长命令"。翻遍 live home 的 142 个 channel，找到 19 次
一模一样的拒绝（19:36–19:58，全部 `bash --norc --noprofile`）：

- `in` 解码后恰好是 `; echo __gongga-…__$?`，`out` 是
  `syntax error near unexpected token ';'`，status exit 2。
- 链路：模型用 `bash -lc "for i in $(seq 1 100); do …"` 起长命令（wait 1s 读不到），
  然后用 `input: ""` 轮询同一个 channel；名字已空时 exec 以默认 spawn 起新 bash，
  `""` 被 `[channel.bash]` 的 `write = "{{input}}; echo {{sentinel}}$?"` 拼成
  非法命令 → bash 拒绝 → channel 当场死。多行长命令以 `\n` 结尾时同理。
- **relay 对长输入没有任何限制**：`in`/base64/`Words` 全程无长度上限；被拒的从来
  是拼接后的非法命令。

## 修法（内容一行，语义不变）

`ship/config/config.toml` `[channel.bash]`：
`write = "{{input}}; echo …"` → `write = "{{input}}\necho {{sentinel}}$?\n"`。
marker 独立成行；空输入变成合法的探针（`matched:true` + 未读窗口），尾换行输入
合法；`$?`、marker 文本、窗口裁切、`exit_from_marker` 原样。protocol 不动（老 build
配新内容完全兼容）。已发布：内容仓 `8e5f1ed`（gongga-ship main），home 每小时
fetch、**服务端重启生效**。

主仓 `e8bfe61c`：selftest 说 12-01 的 session schema（`config.model_config.model`）
并把 setup 变成受检步骤、假 roster 补 `price = {0,0,0}`（"states no price" 是后来
新增的拒绝）、新增 3d/3e 两个场景；`docs/notes/server-channel.md` 同步。合并用
单文件 stash 过桥（主检出里改名 session 对同一文件有一个不相交 hunk，已干净弹回）。

## 验证

- 纯 bash 机制：旧拼法空输入逐字复现现场语法错误；新拼法空输入/尾换行输入合法。
- `channel_selftest.sh`（真服务端，临时 home 克隆**已发布**内容）：本改动全部场景
  ok；26/28。两个残余红均与本改动无关，证据在 `.dev/verify/e8bfe61c-bash-frame.json`：
  1. one-shot exit 断言：`exit:3` 正确，挂在 output 尾部的 `\x1b[H\x1b[2J\x1b[3J`
     ——隐藏控制台销毁转义，19:31 的真实 channel 就有。归属 console/account 线。
  2. `get_messages`：CLI 已不认识这个命令；改名 session 的未提交 hunk 正是修它。
- `set_session` 新形状与 `price` 都是"committed 脚本落后于 committed 服务端"的
  门槛修复，谁改 schema 谁补脚本的债记在原提交上。

## 顺带

- 密码文件 ACL 漂移已堵：`~/.gongga/exec/password` 实际是 `gongga-agent:(I)(RX,W)`
  （继承没关掉，与 restricted-agent 笔记"读不到"不符）；现改为
  `/inheritance:r` + `17124/SYSTEM/Administrators:F`，relay 一方（17124）实测仍可打开。
- `as-agent.ps1` 现在跑对照实验回 exit=123 无输出（它用自己那份密码副本），值得看一眼。
- mbx 构建一次死于 `build-script inputs changed during compilation`（跨 checkout
  缓存一致性），重跑即绿；磁盘曾低于 10 GiB 触发 gc，现已 16 GiB。
