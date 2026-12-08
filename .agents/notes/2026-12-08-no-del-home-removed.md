# 2026-12-08 — 删掉 `no-del-home`，换成会失误的命令匹配

用户裁定（本轮）：

> 基于 windows ACL 的权限始终没法跳过所有可能的缓存，把 `no-del-home` 删掉，换成可能失误的
> 命令匹配。比如递归删掉 home。

之前的方向（`.agents/notes/2026-12-03-restricted-agent-account.md`、`2026-12-04-mode-permissions.md`）
是"模式 = 账户"：默认模式 `no-del-home` 以 `gongga-agent` 身份跑 relay，`~` 上 `(OI)(CI)(RX,W)`
——能写、不能删。墙是真的，代价也是真的：不能删的账户提交不了 cache，`uv` 报
`failed to remove file …: 拒绝访问。(os error 5)`，cargo / pnpm / 任何"写在旁边再 rename"的工具
一样失败。补洞（`.cargo`、`Temp`、`mbx`，再往后 `%LOCALAPPDATA%` 整个挖掉）永远追不上：每个没想到的
cache 都是新洞，每个洞既可能是通道清不掉的目录，也可能是它 `PATH` 上找不到的可执行文件。这条路此轮
作废，ship 里那份挖洞的 WIP（`setup.ps1` / `SKILL.md`）已回退到 HEAD。

## 现在的形状

| 模式 | 谁在跑 | 说明 |
| --- | --- | --- |
| `all`（默认） | 这个 server，这个用户 | 全权；唯一的拦截是"看起来在递归删 home"的命令 |
| `read` | `[exec.read]` 的账户 | 只读牢房，通道自己目录是唯一可写面，写形状工具直接拒 |

- `Mode`：`All`（默认）/ `Read`。`no-del-home` 作为**命令参数**被拒（`--mode` 说它已删除）；
  作为**列值**读成 `all`（它本来就是这个意思，迁移器会改写）。
- 配置：`[exec]` 只留 `[exec.setup]` 与 `[exec.read]`；家里还写 `[exec] user` 是启动错误。
- 迁移：`15-to-16.py` 把 `sessions.mode = 'no-del-home'` 改成 `'all'`，幂等；`VERSION` 15→16。
- 协议 24→25（内容要求 `home_delete_refusal` 模板、`work_notice` 不再带 `{{mode}}`、老 build
  认不得新行义），两边 `ship.toml` 同时抬。

## 新的拦截：`crates/server/src/tools/destructive.rs`

`exec` 启动程序的词、写进运行中通道的 `input`、`input_channel` 的 `input`，在这一处判：

- 程序表：`rm`（`-r`/`-rf`/`--recursive`）、`rmdir`/`rd`（同上或 `/s`）、`del`/`erase`（`/s`）、
  `Remove-Item`/`ri`（`-Recurse` 及其无歧义前缀）；
- 目标：`~`、`$HOME`、`${HOME}`、`%USERPROFILE%`、`%HOMEDRIVE%%HOMEPATH%`、home 字面量、相对的
  按 `cwd` 落位之后，等于 profile / `<home>` **或它们的祖先**（删 `C:\Users` 是同一件事，更糟）；
- 不做文件系统询问，纯成分比较（`.` 丢、`..` 折、大小写不敏感），因为目录可能已经被这条命令删了。

拒绝语来自内容（`home_delete_refusal`，在 `prompts::REQUIRED` 里），明说这是**匹配**、可能认错，
要做由操作者做。普通删除不管：`rm notes.txt` 是正常工作。

已知洞（写进文档也算诚实）：把删除藏进脚本文件、输入里用相对路径（拿不到通道自己的 cwd）、
`git clean` 之类不在表里的形状。

## 验证

- `mbx build`：exit 0；`mbx fmt --check`：exit 0。
- `15-to-16.py` 对真库副本跑：live `gongga.db` 拷贝里种一行 `no-del-home`，第一次改写 1 行、
  第二次 0 行（幂等），`sessions.mode` 变成 `('all', 8)`。
- `scripts/destructive_selftest.sh`：`PASS · 19s · ef3b6d8d`——真服务端、真通道，21 个断言。
  被拒：`rm -rf <home>`、上一级目录、`/`、`~`、`$HOME`、`%USERPROFILE%`、`$env:USERPROFILE`、
  `rd /s /q`、`find <home> -delete`、`<home>/*`、`<home>/.*`、上一级写一个 `*`（空变量留下的
  `rm -rf $var/*`）、cwd 在 home 里时的 `rm -rf *`、`bash -lc 'rm -rf <home>/..'`、
  写进运行中通道的同一行；照跑：`rm -rf <home>/sub/*`、一个无关 scratch 树、`rm -f` 一个文件。
  场景里的 profile 是临时目录（`USERPROFILE`/`HOME` 都指给它），所以没有一条场景可能碰到真的 `~`。
- `scripts/relay_account_selftest.sh` / `channel_selftest.sh` / `tool_selftest.sh` 在这个
  会话里**跑不了**：本会话的通道以 `gongga-agent` 身份跑（正是被删的模式），它写不进 uv 的 cache
  （`failed to persist temporary file … 拒绝访问 (os error 5)`），于是 `bin/gongga-cli`（`uv run`）
  根本起不来，脚本里每个 CLI 调用都失败。`destructive_selftest.sh` 因此直接跑
  `<home>/ship/python/gongga_cli.py`（同一份客户端、零依赖）。这三个脚本要由操作者（`17124`）跑。
- 内容 `exec-setup` 的 Python 测试：14/15 绿；`test_check_can_plan_the_ssh_copy` 红，**HEAD 上同样红**
  ——本会话的 shell 以 `gongga-agent` 身份跑，它的 profile 里没有 `~/.ssh/id_ed25519`，与本轮改动无关。
- 盘上垃圾：`~/.gongga-probe-test` 是本会话探权限时留下的空文件，`gongga-agent` 删不掉（正是
  `no-del-home` 的病），要操作者删；`~/.gongga-mode-selftest-*` 同理。

## 盘上产物

`~/.gongga/exec/password`、`setup-no-del-home.json`、账户 `gongga-agent` 及其 profile、
`~/.ssh/id_ed25519_no-del-home` 都是这个模式写下的。账户与 profile 由操作者删（要管理员）；
`<home>/ship` 的 `local` 分支里 `[exec] user` 那一段必须删掉，否则新 build 拒启动。
