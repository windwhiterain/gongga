# 2026-12-04 — 会话模式即账户（`all` / `no-del-home` / `read`）

目标（用户 2026-12-04 定的）：通道程序的权限由**会话的模式**决定，而模式落到**账户**上——

| 模式 | 账户 | `~` 下 |
| --- | --- | --- |
| `all` | `[exec.all]` | 全部权限，含删除 |
| `no-del-home`（默认，旧的 `work`） | `[exec]` | 读、写、不删 |
| `read`（旧的 `explore`） | `[exec.read]` | 只读、可执行；只有自己的 channel 目录可写 |

`.ssh` 的例外原样保留（目录和 `config` 可读，私钥只 `17124`）。三个账户拿同一条 `(OI)(CI)(R)`；`all` 对 `.ssh` 也只有 R——实测 `all`/`ro` 都是 config 可读、目录可列、`id_ed25519` 拒绝、写入拒绝。`[exec]` 就是旧表，升级的家零改动。

## 改动（branch `feature/mode-permissions`，base `daa8c0da`）

1. **`explore.rs` 的 `Mode`**：三词一个枚举，`parse` 拒 `work`/`explore`（迁移器负责把旧行改掉），`of` 把读不懂的列值当默认（新 build 写的行不该让旧 build 拒绝服务），`looser_than` 是唯一的方向比较。
2. **配置**（`config.rs`）：`[exec]` 读成 `no_del_home`；新增 `[exec.all]` / `[exec.read]` 子表（`user` + `password_file`）。一条不变式：表里写了 user 就必须写 password_file，半截表是配置错误而不是更安静的 home。`all`/`read` 没有账户时**拒绝**该模式的通道，绝不退化成"以 server 身份跑"。
3. **启动路径**（`tools/channel.rs`）：server 按 `session.mode()` 选账户，用 seclogon 起 relay（上一分支 `ed35244f` 的形状：relay 自己是账户，程序用普通 `CreateProcessW`，32767 上限）；relay 不变，只是"账户是谁"由 server 这跳决定。
4. **`read` 的 channel 目录**：启动前 `icacls /grant <user>:(OI)(CI)(RX,W)` 一次——`W` 不含 `DELETE`，所以 `out`/`status` 原地写能得到，目录本身仍删不掉；relay 的 `status` 本来就是原地写。
5. **梯子**（`commands.rs` 的 `guard_mode`）：会话只能收紧自己的模式（`all`→`no-del-home`→`read`），不能放宽；不能改别人的模式；新建子会话不能比调用者松（不写 mode 即默认值，也要比）。操作者（不带会话的调用者）两边都自由。`guard_mode` 接 `Option<Mode>`：`None` 是普通重设（不改模式），新会话里 `None` 按默认值检查——这条是自测场景 9 抓出来的：客户端把未设置的 `GONGGA_SESSION` 发成 `""`，`Origin::session` 现在把空名当无名（操作者）。
6. **远程**：`read` 的远程通道直接拒绝（对端没有这个账户，不能假装本机的第二道保险跟得过去）；写模式在对端保持原行为。
7. **迁移**：`VERSION` 14→15，`ship/migrate/14-to-15.py` 把 `work`→`no-del-home`、`explore`→`read`，幂等，缺 `sessions.mode` 列时跳过；`ship/migrate/test_14_to_15.py` 3 个用例。
8. **协议 21→22**：写给会话的通知里出现 `{{mode}}`，`read` 的监狱措辞也变了，protocol 21 的 build 渲染不了这两份内容——所以两边 `ship.toml` 同时升一档，老 build 走到旧提交上。
9. **文案与文档**：`ship/config/config.toml` 的 `work_notice`/`explore_notice`/`explore_changed`/`explore_refusal`，`ship/skills/self-control/SKILL.md` 的阶梯；`docs/notes/server-explore.md`（模式=账户、阶梯、read 监狱、远程拒绝、钥匙洞）、`server-exec.md`（三张表）、`server-channel.md`、`server-commands.md`（`set_session --mode` + 守卫）。

## 验证（真服务端 + 真账户，2026-12-04）

- 新场景在 `scripts/relay_account_selftest.sh`（1–5 是上一分支的账户/悬崖/生命周期场景，6–9 是本轮的）：
  6. `no-del-home` 在真实 `~` 下写探针、`rm` 被拒且文件还在；
  7. `all` 删掉它；
  8. `read` 读得到、写不进、能写自己的 channel 目录、`del_channel` 收得掉、`gongga_cli` 路由照跑；
  9. 梯子：操作者建 read 会话；会话可自收紧、不可自放宽、不可建更松的子会话；操作者可放宽。
  两个账户由 `.agents/notes/2026-12-04-mode-accounts.ps1` 以管理员跑出（exit 0；脚本幂等，
  重跑只会打印 already exist）：`gongga-agent-all`（Users，`~` = `(OI)(CI)(F)`）、
  `gongga-agent-ro`（Users，`~` = `(OI)(CI)(RX)`），`password-all`/`password-ro` 写入后锁成
  `17124`/`SYSTEM`/`Administrators` 且关继承。结果：`PASS · 43s · 0 failures · 0 skips ·
  9b63aacafacc`。
- `scripts/channel_selftest.sh`：`PASS · 79s`（上一轮那条"一次性输出尾部带控制台转义"的存量红这轮没出现）。
- `scripts/handoff_selftest.sh`：FAILURES: none；`scripts/skill_contract.sh`：PASS 11 skills；`cargo build`/`cargo fmt --check`：0；`test-layout-check --config test-layout.toml`：13 packages，0 violations。
- `scripts/ship.sh --check`：content HEAD `d8eecfba0025`，protocol 22 = 22，已推送。
- `comments-check`：整仓本来就是红的（130 条存量，32 个文件）。对本次改过的 11 个 `crates/server` 文件按 base `daa8c0da` 逐文件比：无一新增（`config.rs` 1→0、`store.rs` 2→0，`agent.rs` 6→6 只是加了一行字段）。
- 记录：`.dev/verify/a67d9fd9-mode-permissions.json`。

## 排查中发现：`bash -c "sleep 30"` 的 `del_channel` 会等满 20 秒

场景 8 最初用 `bash -c "sleep 30"` 当被持有的 channel，`del_channel` 20 秒后答
"was told to end and did not"。把 relay 单独跑同一个目录、临时加 `GONGGA_RELAY_TRACE`
打印后看到：`drain` 读到了 `kill\n`，`child.kill()` 也结束了 bash；但 bash fork 出来的
`sleep` 继承了 `out`/`err` 管道，relay 写 exit 前要 `join` 两个 pump 线程，而 pump 要等管道
EOF——于是等到 `sleep` 自己结束。`del_channel` 的 20 秒 deadline 先到。

- 与模式无关：`no-del-home` 跑同样的形状一样会等；上一分支的 relay 起法本来就只
  `TerminateProcess` 直接子进程。
- 场景 8 因此改成 `ping -n 60`（直接子进程，和第 3 场景同形）：它测的是 read 账户和目录
  授权，不是 relay 的 tree-kill 语义。
- 真正的修法在 relay：Windows 上收到 `kill` 时先结束 job（整棵树）再 join pump，并确认
  chair job 不允许 cygwin breakaway。这轮不动，留作单独的一件事。

## 裁定：`all` 就是用户自己的账户（2026-12-04）

用户决定：`all` 不是第三个账户，直接就是 server 的身份（`17124`）。之前做成独立账户是我按“账户是边界”推的，用户否了。

- 代码：`Exec` 删掉 `all` 字段；`account(All) = None`；`launch_relay` 的 `None` 分支对 `All` / `NoDelHome` 都走 `launch_as_server`，只有 `Read` 无表时拒绝。`[exec.all]` 不再读。
- 后果（预期）：`all` 的程序能读 `~/.ssh/id_ed25519`、能 kill server、能改 harness——“无边界”模式。`no-del-home` / `read` 仍是独立账户，默认保护不变。
- `.ssh`：两个账户仍是目录/`config` R、私钥 `17124`-only；`all` 是 `17124`，所以它读得到私钥（push 需要的正是这个）。
- live 清理（等新二进制起来后做）：删 `gongga-agent-all`、`password-all`、它在 `~` / `<home>` / `.ssh` 上的 ACE；live config 去掉 `[exec.all]`。
- selftest：场景 7 改成 `whoami` = `17124` + 删除成功；热更新由场景 8 证明（先拒 “names no account”，append `[exec.read]`，同一个 server 再读成功）。`PASS · 43s · 0 failures · 0 skips`。

## 后续：`[exec]` 必须热更新（SPEC 的 ALL Config File）

`Channels` 原来在 `for_home` 把 `[exec]`、`[channel.*]`、stop 的时钟快照进结构体，违反 SPEC 的 **"ALL Config File Must Be Live Tracked"**：live home 在运行中加了 `[exec.all]`，同一个 server 仍报

```
mode all names no account: this home has no [exec.all] table
```

必须重启才生效——这不是配置没写对，是代码把启动时的那一读当成了永久值。

修法（已合入 main `917d40b3`）：`Channels` 持 `Arc<Current>` 而不是表副本；`start_here` 每次启动读 `self.config.now().exec.account(mode)`，并且把这一次选出的 account 同时用于目录授权和 logon（一次启动一张表，避免两次 `now()` 之间落进一次编辑）；`grammar_of` 与 stop 的 deadline 同样读 `now()`。没有调用者的 `Channels::new` / `without_words` 删除。

selftest 场景 7 改成真正测热更新：同一个 server 生命周期里，先断言 `all` 通道被拒（"names no account"），再向它正在读的 config append `[exec.all]`，然后同一个 session 用同一个 server 成功删除。结果 `PASS · 41s · 0 failures · 0 skips`，`channel_selftest` 也 81s PASS。

`.ssh` 的错已在 main `91a60598` 修正：两个新账户拿到和 `gongga-agent` 一样的 `(OI)(CI)(R)`，私钥仍只 `17124`；不是把整个 `.ssh` 对新账户关掉。

换到 `917d40b3` 后第一次实测 `all` 仍失败：logon 报 `ERROR_DIRECTORY` (267)。原因是 live home 的 `<home>`（`~/.gongga`）有自己的 DACL、不从 `~` 继承，新账户到不了 `<home>/channels`——而它正是 logon 的工作目录。已在 `~/.gongga` 上给 `gongga-agent-all` `(OI)(CI)(F)`、`gongga-agent-ro` `(OI)(CI)(RX)`，建账户脚本也补了这一段。实测：`sign` 的 channel `whoami` = `gongga-agent-all`，`~` 下写、删都成功；`render` 的 channel `whoami` = `gongga-agent-ro`，`~` 下写被拒，`.ssh/config` 可读，私钥被拒。

## 远端：没跑过 Gongga 的 peer 就用 SSH 权限（2026-12-04 用户裁定）

远端 channel 的 ACL 是**执行机**的属性，过不了网线；网上只该传 mode，不传 user/密码/ACL。用户裁定：peer 上没有对应权限（没跑过 Gongga / 没有这个模式的账户）**不报错**，就用 SSH 连接用户自带的权限。

- 代码：删掉 `channel.rs` 里 `read` 远端的一律拒绝；远端一律走 connecting SSH user，和写模式的 prior behaviour 一致。
- `read` 的边界因此只在本地成立：harness 仍然拒绝写形状工具、仍然报本地 workspace 改动；但远端程序可以用 SSH 用户的权限写，且远端改动不报告。
- 本地不变：空账户 → 启动 relay 时提权补（UAC）；用户取消 → 这次 channel 失败，不降级。
- peer 若自己跑着 Gongga、有该模式的账户，要由 peer 的 provider 解析；那是后续（wire 带 mode + peer 的 AccountProvider），不是本地替 peer 建用户。

## 已知边界：钥匙

`read` 账户读得到 `<home>/server.key`，因为 `gongga_cli` 路由需要它。读到钥匙的程序可以冒充任意会话来 greet server——所以这个监狱拦的是"程序以自己身份写"，不是"程序冒充写会话"。模式守卫读的也是调用者**自称**的会话。要堵得发 per-session 凭证，这轮不做；已写进 `server-explore.md`。

## 合并与生效

1. **合并**：main 原样停在 `daa8c0da`，所以 `feature/mode-permissions` 是快进。另一个 session 的 WIP（11 个文件、360 insertions，含 5 个未跟踪笔记）先 `git stash push -u` 存好，快进到 `882a988d`，再 `git stash apply`：无冲突，只有行号和 index 哈希变化（`diff -u` 两份 patch 验证），随后 `stash drop`。分支已删，worktree 已移除，WIP 原样留在工作树里。后续 `fix/exec-live`（热更新）也快进到 `917d40b3`；它只改 `channel.rs`、`lib.rs`、docs、selftest 和这份笔记，与那个 session 的 WIP 不重叠，所以没有再用 stash。
2. **构建与当前卡点**：合并后的代码 + 另一个 session 的 WIP 编译通过（`cargo build -p gongga-server -p gongga-relay` 退出 0）。现在 live server（PID 45364，15:11 起）和它的 TUI（PID 55288）还跑着旧二进制并锁住 `target/debug/gongga-server.exe` / `gongga-tui.exe`，所以 `cargo build` 只失败在 `failed to remove file`——文件锁，不是编译错误。关掉 TUI → `cargo build` → 重开。
3. **live home 现状**：`~/.gongga/version` = 15，`14-to-15.py` 已跑；ship `main` = `19491d5`，`local` = `0ebfb4f`（三张 exec 表都在）。剩下的只是重启到 `917d40b3`：重启后 `[exec.all]` / `[exec.read]` 可用，并且以后改 `[exec]` / `[channel.*]` 不再需要重启。当前运行的仍是快照 build，所以现在改表仍然要重启——这正是这个 follow-up 修掉的东西。

内容的分发路径本机是 `C:/resource/gongga/ship`（live home 的 `[ship] url`），不是 GitHub。记录时它的 `main` 停在 `315d852`，而且与 GitHub 的 `main` 分叉（缺 `8e5f1ed` 的 marker 改动）。已把 `origin/main`（`d8eecfb`，含 `8e5f1ed` + `b7ef81e` + 本轮 modes）merge 进这个 checkout 的 `main`：`19491d5`，树与 `d8eecfb` 完全一致（`git diff 19491d5 d8eecfb` 为空），并推回 GitHub（`origin/main` = `19491d5`，`scripts/ship.sh --check` 退出 0）。保留 merge 提交而不是把 main 指到 `d8eecfb`，是因为 live home 的 `main`（`315d852`）不是 `d8eecfb` 的祖先：只有第一父是 `315d852` 的 `19491d5` 能让它**快进**，而 home 的 fetch 只做快进。live home 下一次 fetch 会到 `19491d5`，再把它的 `local`（`3e6c739`，加 `[exec]`）rebase 上去。

这两条观测已经满足：`git -C ~/.gongga/ship rev-parse main` = `19491d5`，
`migrate/14-to-15.py` 在，home 的 `version` 也已经是 15（迁移已跑过）。剩下的只是把
二进制重启到 `917d40b3`。

SPEC 第 279 行已按用户批准改成 `no-del-home` / `read`（commit `ed46fe6b`）。
