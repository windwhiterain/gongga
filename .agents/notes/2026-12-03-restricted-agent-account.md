# 2026-12-03 — 受限账户跑 agent（`gongga-agent`）

起因：agent 的 PowerShell 递归删过 `C:\Users\17124`。在同一个 SID 上加 deny 是两头堵：
只 deny 目录本身 → 内容照删；deny 继承到内容 → 连编辑器保存（替换式写）都失败。
所以换成第二个账户：ACL 只对别人的 SID 有意义。

目标定为：**能读、能写，不能删**。

## 账户与原则

- 本地用户 `gongga-agent`，标准用户，不在 `Administrators`。
- `C:\Users\17124` 的 DACL 关闭继承，原来只有 `SYSTEM` / `Administrators` / `17124`。
  新账户要获得什么，必须显式给 —— 没有"默认允许"。

## 关键 ACE

```powershell
icacls 'C:\Users\17124' /grant:r 'gongga-agent:(OI)(CI)(RX,W)' /C
```

`W`（Write）**不含** `DELETE` / `DELETE_CHILD`，所以是"读写但不能删"。这条继承到整棵树，
第一次铺开约 140 秒（几十万对象）。

需要保留删除的三个例外（它们要清理自己的临时/缓存文件，否则编译器和工具直接报错）：

| 路径 | 权限 | 原因 |
| --- | --- | --- |
| `~\.cargo` | `(OI)(CI)(M)` | cargo 替换 registry / git db 文件 |
| `~\AppData\Local\Temp` | `(OI)(CI)(M)` | 工具删自己的临时文件 |
| `~\AppData\Local\mbx` | `(OI)(CI)(M)` | mbx 构建缓存 |

结论：**没有 deny ACE**。删除被拒是因为"没有 DELETE 授权"，不是因为有拒绝项，
所以以后要给某个子树放行删除，直接加 Allow 即可，不用动 deny。

## 实测（真以 gongga-agent 起进程）

| 动作 | 结果 |
| --- | --- |
| 列 `~`、读文件 | OK |
| 原地覆盖 / 追加 | OK |
| 新建文件 / 新建目录 | OK |
| 删文件（自己新建的也一样） | `UnauthorizedAccessException` |
| 重命名 / 覆盖式移动 | `UnauthorizedAccessException` |
| 送回收站（VB API） | 失败 |
| `Remove-Item ~\Documents -Recurse` | 失败，目录与内容都在 |
| `Remove-Item ~\Desktop -Recurse` | 同上 |
| 删 `~\.gitconfig` / `~\.ssh` | 拒绝 |
| 以 17124 读写删 | 全部照常，无回归 |

## 语义边界（必须记住）

- **不能删 ≠ 不能破坏**：有写权限就能把文件内容清空（truncate）或覆盖成垃圾。
  这条 ACL 只挡住"整个目录消失"，挡不住"内容被改写"。
- **重命名被拒**是"不能删"的直接后果：重命名 = 删掉旧名字。所以原子替换式保存
  （写临时文件再 rename）在 `~` 里会失败；原地覆盖没问题。
- **能写 = 能埋开机自启**：`~\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup`
  之类的位置现在可写，将来会以 17124 的身份执行。要堵就把这几个目录设成只读。

## 运行入口

`C:\resource\agent-env\as-agent.ps1 <命令…>` —— 以 `gongga-agent` 跑一条命令并返回真实退出码。

两个坑（都在脚本里避掉）：

- `Start-Process -Credential` 不保证把调用者的环境块带过去，所以 PATH / TEMP /
  `GIT_CONFIG_GLOBAL` 写进临时 `.cmd` 作业文件里显式 `set`。
- 非管理员无权 wait 别人的进程（`WaitForExit` 要 SYNCHRONIZE），退出码由作业自己回写到
  marker 文件。`echo %errorlevel%>file` 里的 `0>` 会被 cmd 当成 stdin 重定向，必须写
  `>file echo %errorlevel%`。

配套：

- `C:\resource\agent-env\gitconfig` — `safe.directory = *` + 用户身份 + `autocrlf=input` /
  `longpaths=true`（不能 `[include] ~/.gitconfig`，那时它对 agent 已不可读；现在可读了，
  但仍用这份独立的，免得 agent 改到你的 git 配置）。
- `C:\resource\agent-env\tmp` — agent 的 TEMP（`C:\resource` 对两账户都可写）。
- 密码：`C:\Users\17124\AppData\Local\agent-account\password.txt`，ACL 只有 17124 + SYSTEM。

## 撤销

```powershell
icacls 'C:\Users\17124' /remove:g gongga-agent            # 递归移除需要 /T
icacls 'C:\Users\17124\.cargo' /remove:g gongga-agent
icacls 'C:\Users\17124\AppData\Local\Temp' /remove:g gongga-agent
icacls 'C:\Users\17124\AppData\Local\mbx' /remove:g gongga-agent
Remove-LocalUser gongga-agent
```

## harness 接上了（同日）

原来只对 `as-agent.ps1` 起的进程生效。现在接在 harness 自己的那条出口上：
`gongga-relay` 启动 channel 程序时用 `CreateProcessWithLogonW` 以 `gongga-agent` 登录并启动，
`~/.gongga/ship/config/config.toml` 的 `[exec]` 说这件事（在 home 的 `local` 分支上，
提交 `f63dc0b`）。账户与密码由 `launch_relay` 放进 relay 自己的环境
（`GONGGA_EXEC_USER` / `GONGGA_EXEC_PASSWORD_FILE`），不进 `cmd` 文件，也不进子进程环境。

- 密码：`~/.gongga/exec/password`，DACL 是 `/inheritance:r` + `17124/SYSTEM/Administrators`，
  agent 读不到。
- home 本身从 `M` 改为 `RX`（`icacls <home> /inheritance:r …`）：channel 不能改
  `config.toml` —— 那是这条限制自己的开关。
- 真服务端实测（临时 home，真 `exec`）：输出 `yanyangtheselec\gongga-agent`，
  `write=ok`，`delete=denied`。relay 单测里退出码 7 也原样带回。
- 子进程必须带 `CREATE_NO_WINDOW`：`CreateProcessWithLogonW` 起的控制台程序会在没有控制台的
  父进程下**新开一个可见控制台**，表现就是每次 `exec` 弹一个 shell 窗口。带上之后
  `GetConsoleWindow()` 返回 0，`bash` / `cmd /c <批处理>` 照常工作。
- `~\.ssh` **不能**带这条 ACE：`icacls ~ /grant:r` 继承进去之后 OpenSSH 报
  `Bad owner or permissions on C:\Users\17124/.ssh/config`，于是**本机所有 ssh**（包括服务端连
  远端 runner 的那条）都断 —— pcg 看到的"远端访问断了"就是它。修法是给 `.ssh` 自己的保护
  DACL：`icacls '~\.ssh' /inheritance:r /grant:r '17124:(OI)(CI)F' 'SYSTEM:(OI)(CI)F'
  'Administrators:(OI)(CI)F'`，之后对 `~` 重新授权也不会再渗进去（`.ssh` 关了继承）。
  实测：`ssh whiting-remote 'echo ok'` → `ok`；`remote://whiting_main//home/whting` 上起
  channel，`hostname` = `whiting-main`，exit 0。
- 设计记录在 `docs/notes/server-exec.md`，包括为什么不用受限令牌：
  `CreateRestrictedToken` + `WRITE_RESTRICTED` 确实"能写不能删"，但 `whoami`/`powershell`
  在 `main` 之前就 `0xC0000142` 挂掉，`cmd /c <批处理>` 静默退出 1 —— 限制 SID 会参与
  `\KnownDlls`、`\BaseNamedObjects`、窗口站这些对象的访问检查，而它们只授给用户/登录 SID。

**要生效需要重启服务端**：跑着的那个进程仍是旧二进制、旧环境，它起的 relay 不会带这两个变量。


## 附带

`C:\$Recycle.Bin\<SID>` 上保留 `Everyone` deny（Write/Delete/ChangePermissions/TakeOwnership），
所有删除都变永久删除，回收站不再堆积。

## 2026-12-04 — 规则收敛（用户裁定）

**只保留两条限制：~ 下不能删、`.ssh` 特例。** home 的定点 RX 撤销。

- `<home>` 全树（1721 个对象，`icacls /T`）传播 `gongga-agent:(OI)(CI)(RX,W)`——账户在 home 子树
  **可写不可删**。`config.toml` 从此对账户可改（可改不可删，用户明示接受此语义——"不能删 ≠ 不能破坏"
  本节开头就写了）；`gongga.db`、`ship` 内容检出同理。
- 密码文件保持独立 DACL：`/T` 传播会把账户 ACE 显式写回它，传播后 `/remove:g gongga-agent`
  摘回——它仍然只有 `17124/SYSTEM/Administrators:F`。
- `~\.cargo` / `~\AppData\Local\Temp` / `~\AppData\Local\mbx` 三个 `(M)` 删除例外保留：它们是
  "不能删"的实现洞（工具要清理自己的缓存），不是额外限制。
- `.ssh` 特例的现行形状（`4a0d1f30` 已提交）：目录与 `config` 对账户可读（远端渠道要 ssh config），
  `id_ed25519` 等密钥文件只有 `17124:(R)`——OpenSSH 拒绝别人可读的密钥。
- 实测（真 relay + 真 gongga-agent 的 `cmd /c`，2026-12-04）：`channels/` 下写文件 OK、
  `del` → Access denied、`type ~\.ssh\config` 可读（按现行特例预期）。
- **不枚举（同一轮，用户裁定）**：`setup.ps1` 不再列任何子目录。`$CacheHoles` 与 `Set-CacheHoles`
  整个删掉，`Grant-Profile` / `Remove-Rights` 的 `Get-ChildItem` 循环也删掉——现在只有四条
  `icacls` 语句、四条固定 Windows 路径（`~`、`%LOCALAPPDATA%`、`<home>`、`.ssh`），靠继承铺下去。
  `.ssh` 改用 `/inheritance:d` 把继承来的 ACE 变成自己的，再用 `/grant:r (R)` 替掉账户那条，
  所以窄授权不再与继承的 `(RX,W)` 叠加。代价：新账户首次 setup 付满传播（实测 201 s），重跑靠
  `Test-Grant` 仍是秒级；洞原本买的是 89 s 和更窄的可达范围，而"不可删"本身没变。
- **缓存被挪出 home（2026-12-08 最终口径）**：不用 profile 的分区当可删面（那会把 `Local\Programs`
  里的程序也变可删）。改为用 Windows 自己那两个变量把缓存/临时指向 home：server 起通道时设
  `LOCALAPPDATA=<home>\cache\local-app-data`、`TEMP`/`TMP=<home>\cache\temp`，`exec-setup` 只给
  `<home>\cache` 一条 `(OI)(CI)(M)`。于是任何工具（不管叫什么）写的缓存都落在可删的那一格，
  profile 里什么也不变：程序、`.cargo`、`target` 都保持原规则。不认工具名字、不枚举。
  起它，命令行本来就短），从而把账户子进程的命令行上限从 1023 提到 32767。

## 2026-12-08 — uv 的缓存删不掉：不新加机制，只把跳过清单写成 Windows 路径

触发：`no-del-home` 下 uv 报 `failed to remove file …: 拒绝访问。(os error 5)`——cache 的提交是
「解包到 `.tmpXXXX` → rename」，rename/remove 都要 `DELETE`，而 `~` 的 `(RX,W)` 没有。

相对 HEAD 的最终改动只有这些：

1. `Grant-Profile` / `Remove-Rights` 里那三条 `(M)` 字面量删除（`.cargo`、`AppData\Local\Temp`、
   `AppData\Local\mbx`）——那是“给缓存设权限”，用户不许；`Grant-Profile` 里对应 `.cargo` 的
   豁免一并删掉（它只为保住那条 `(M)`）。
2. `<home>` 的定点 `(OI)(CI)(RX)` 删除——2026-12-04 的裁定就是“home 的定点 RX 撤销”。
3. `$CacheHoles` 只剩**一条 Windows 自己定义的位置**：`$ProfileRoot\AppData\LocalLow`（低完整性位置）。
   原先那 12 条（`xwechat_files`、`Roaming\Tencent|QQ|QQEX|qq_guild|NVIDIA|Image-Line|Thrive`、
   `Local\Tencent|Steam|NVIDIA Corporation`、`.thumbnails`）删掉：它们是应用自己起的名字，
   Windows 不知道 QQ 是什么，拼成完整路径仍然是名字。`Set-CacheHoles` 直接循环这份路径表，
   `Grant-Profile` 的过滤器改比 `$_.FullName`。

用户原话依次是：「不能靠名字，必须靠 windows 路径」「不允��枚举」「原来不是有跳过吗，你怎么又新���
逻辑」「我不是说了只能用 windows 路径吗」。中间我加的 guard、`Skip-CachePartition`、`lib.rs` 里的
`LOCALAPPDATA`/`TEMP` 重指、`<home>\cache` 授权，全部撤回（`lib.rs` 无 diff）。

结论：uv 在通道里依旧不能删它自己的缓存——缓存不在跳过清单里，所以它跟其他目录一样吃 `(RX,W)`。
要改只有两条，都要用户点头：把缓存路径作为 Windows 路径加进跳过清单，或给某条路径写 `(M)`。

- **最终（同日）**：`$CacheHoles` 改为两个 Windows 环境变量（`%LOCALAPPDATA%`、
  `%USERPROFILE%\AppData\LocalLow`），没有应用名；`Set-CacheHoles` 里的 PATH 守卫
  （`195fd97` 加的）按用户“删了”删除。后果：挖洞会真搞掉账户的 ACE，`%LOCALAPPDATA%`
  下那 12 条 PATH 目录（`mbx`、`mbx\bin\cargo.exe`、`pnpm`、`dotnet`、`WindowsApps`、
  WinGet 包）在通道里将不可达。
