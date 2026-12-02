
**WRITING TEST IS NOT ALLOWED**
**CODE THAT WILL PANIC IS NOT ALLOWED**

- @file(SPEC.md) is the only source of truth (agents should not edit without user's permission).
- @skill(whiting-dev) must be followed.
- when designing new feature, search any existing wheels.
- setting any limit/budget is forbidden.
- **构建一律写成 `mbx <cargo 子命令>`**：`mbx build` / `mbx run` / `mbx test` / `mbx fmt` /
  `mbx install …`。写 `cargo` 会让构建退回裸的（PATH 上的 `cargo` 常常不是 mbx），既不进缓存
  也不进记账，还不报错。直接写 `mbx`。见「构建缓存（mbx）」。
- session turn end should kill all process it spawns so user won't use a process that tied to a session as a long running process.
- server home for tests should be local to each worktree: a shared home makes worktrees lock each other, and someone else's home is not yours to write in -- the program you run may stop the server on it.
- pointing at a home in use is not a read-only act: `GONGGA_HOME` on a live home makes the bundle place its payload there and retire the build it replaces, and that asks the home's server to `cancel` -- every turn it is running dies with the ask, unless the program starts no server of its own (as `--client_only` says). See `docs/notes/bundle-main.md`, "There is no read-only run".
- track your WIP under (notes)[.agents/notes/].
- 主仓上游是 `gongga.git`，**绝不是**内容仓 `gongga-ship`：`.gitmodules`/`crates/server/ship.toml` 里的 ship URL 只属于 `ship` 子模块。**已知成因不是人手敲错 URL**：`git -C <path>` 在一个目录里回答的是它**外面**那个仓库，而旧守卫只问 `.git` 在不在；测试 home 本来就落在工作树内，于是 `<home>/ship` 里一个被中断留下的空 `.git` 目录就让 server 的 `ship::point` 在主仓上执行了 `remote set-url origin <ship url>`（日志会是 `content origin follows this home's config home=... from=<主仓 origin>`）。现在 server 里的 git 一律显式 `--git-dir`/`--work-tree`，归属按**共同 git 目录**判（worktree 共享主仓 config，所以 worktree 形态的 `ship/` 同样不算自己的）；`scripts/ship.sh` 与 `scripts/tui_live.py` 的种子步骤同改，见 `docs/notes/server-fork.md`。设错就 `git remote set-url origin https://github.com/windwhiterain/gongga.git`（worktree 共享主仓 config，一处设错处处错），**然后 `git fetch --prune origin`**：错误期间 fetch 过的 `refs/remotes/origin/*` 是内容仓的提交，不修就两个不相干的历史互相计数——每个 worktree、以及 VSCode 的图都显示 `ahead 1000+ / behind 100+`。pre-commit 会拦 origin 指向 `gongga-ship` 的提交。

## Worktree

- 每个 session 在自己的 worktree 里干活，默认 `./.worktrees`；一件 feature 一个分支，parent 可以把 feature 派给子 session，也可以让子 session 用它的 worktree。
- 每个检查点把 feature 分支合回 main，让并行的工作能跟上；最终合并后删掉 feature 分支，子 session 的 worktree 由 parent 删。

## Disk low：立刻 Wait, 等待 Monitor 清理空间

### 跑法：不弹 UAC 的用户级路径

脚本提权走 `Start-Process -Verb RunAs -Wait` + `-NoExit`，在无人值守的会话里会留下
一个提权窗口。改跑它**自身的正文**（等价于用户在 UAC 点「否」的路径，系统级项目跳过）：

```bash
powershell -NoProfile -ExecutionPolicy Bypass -Command \
  "Invoke-Expression (Get-Content -Raw '<clean-disk.ps1 的绝对路径>')"
```

### 读结果：`SUMMARY_JSON` 与退出码，不要读散文

clean-disk 曾经在第 11 步虚报成功：`Clear-RecycleBin` 抛 `Win32Exception`，被
`-ErrorAction SilentlyContinue` 吃掉，然后无条件打印 `[完成] 回收站已清空`（实测
68 GiB 还在）；几十万文件时这一步还会**挂死**二十分钟不返回。已在
`gongga-agents` 的 `skills/clean-disk` 修掉（2026-11-07）：

- 第 11 步改成按 SID 目录走脚本自己的 `Clear-Folder` 镜像，删完**再量一次**残留；
- 每次结束打印一行 `SUMMARY_JSON`：`freed_bytes`（盘差，权威）、`item_freed_bytes`、
  `recycle_left`、`blocked`（没清掉的项目与原因）、`warnings`、`skipped_locked`、`log`；
- **退出码**：`0` 全清或本来就没有；`1` 有失败/残留/被占用；
- 无人值守用 `-NoElevate`（不弹 UAC、不留提权窗口）；
- 每段打印上一步耗时，用来分辨「慢」和「挂了」。

**功能删掉时，它在盘上的产物也要删。** `C:\ProgramData\gongga\gongga-disk-reserve`
就是 `disk::Reserve` 被 `9fb7b9bd` 换掉之后留下的一整个 GiB：代码里已经没有创建/删除它
的地方，于是它既不占任何逻辑、也不被任何清理扫到，只能靠人偶然发现。删一个 feature 的
时候顺手 `grep` 一遍它写过的路径。

判据：跑完先看 `recycle_left` 和退出码。`recycle_left > 0` 基本就是「回收站里有
别的账号建的东西」——`icacls /grant` 会 *Access is denied*，只有提权能删，别反复试。

**别相信任何一句「已清空」，要看数字。**（这条对旧版本副本仍然成立：别的机器上若还是
旧脚本，就得按下面手工镜像来清。）

```powershell
$empty = 'C:\resource\gongga\.dev\empty-mirror'; New-Item -ItemType Directory -Force -Path $empty | Out-Null
$bin  = 'C:' + [char]92 + [char]36 + 'Recycle.Bin' + [char]92 + '<当前用户 SID>'
& robocopy.exe $empty $bin /MIR /XJ /R:0 /W:0 /NFL /NDL /NJH /NJS /NP /MT:8
Remove-Item -LiteralPath $empty -Force -Recurse -ErrorAction SilentlyContinue
```

- 写 `'C:\$Recycle.Bin'` 会被 bash 展开成 `C:\.Bin`（`$Recycle` 变空），**静默扫到
  0 个目录**，看起来像「清完了」其实什么都没做。用 `[char]36` 拼 `$`。
- 同理，自己写的 `Get-ChildItem -Recurse` 探针在长路径上报错被吞掉时会返回 0——
  今天就被这个假 0 骗过一次，随后脚本自己的数字（3.39 GB 释放 / 15.89 GB 残留）才是真的。

## Verification

### Invariant：门禁必须真的跑过

**任何一道检查存在，就必须在它守的那一步真的跑过；跑过的证据是退出码，不是"应该没问题"。**

- **不许关 hook。** 不用 `git -c core.hooksPath= commit`、不用 `--no-verify`、不删
  `scripts/hooks/`。觉得 hook 太慢、太吵、和这次改动无关时，先读它为什么在那儿；
  它拦的正是你以为无关的那一类。
- **hook 只在它认得的路径上生效。** `pre-commit` 只在这次提交动了 `ship` 或
  `crates/server/ship.toml` 时才判 protocol；`ship/` 里的提交是子模块自己的 git，外层 hook
  看不见——而内容已经不需要在本仓库留下提交了（`ignore = all`），所以"改了内容"与"本仓库
  有提交"从此是两件事。推送内容之后仍要 `scripts/ship.sh --check`：退出码是契约
  （0 一致 / 1 真漂移 / 3 远端没应答），它不是可选项。
- **报"做完了"之前，这一轮的每一道门都要有一次真实的执行**：`mbx build`、
  `mbx fmt --check`、`comments-check`（对着**基线**比，别只看总数）、
  `test-layout-check`、`scripts/skill_contract.sh`、`scripts/ship.sh --check`，
  以及单测够不着时的 L3 真进程脚本。没跑就说没跑，跑红了就说红了。
- **不能只凭"代码看起来对"结案。** 同一类结论至少要有一个可复现的观测：真帧、真进程、
  真 sqlite 行、`exit=N`、`sha`。这一轮就吃过教训——我为了省一次网络往返关掉了
  `pre-commit`，于是把一个"pin 指向未发布 commit"的提交记了进去；hook 一直是好的，
  是我没让它跑。现在没有 pin 了，但同一类事还在：内容推上去没有，只有 `--check` 说得出。

- tests layout:
  ```
  mbx install --git https://github.com/windwhiterain/test-layout.git test-layout-check --locked
  test-layout-check --config test-layout.toml
  ```
- comments test:
  ```
  mbx install --git https://github.com/windwhiterain/comments-test comments-check --locked
  comments-check --config comments-check.toml
  ```

### 验证要快：一次真实的执行，别重付

慢的从来不是验证本身，是**每改一行就重新付一遍全栈的钱**（重新链接、重新起服务端、
重新 sleep、重新读日志判断）。

要看见的东西只有一种：真进程 e2e，一次几十秒起，只在别的手段看不见的地方用——信号/进程生命周期、
真实 `.db` 的迁移、跨进程握手、窗口里画出来的行。

本轮那个只有它能看见的 bug（窗口与它自己 spawn 的服务端 key 不一致）当初被我拿它当每轮的
便宜检查用，每轮几十秒、pid 读错、key 用错，三轮才把它逼出来。**该省的是轮数，不是不该跑。**

### L3 写成脚本，别每次手写 heredoc

参考 `scripts/handoff_selftest.sh`、`scripts/ship_selftest.sh`、`scripts/watchdog_selftest.sh`、
`scripts/monitor_selftest.sh`、`scripts/prompt_selftest.sh`：它们自带临时 home、自己收尾、
一行 verdict。硬性几条：

- **pid 从 greeting 或 `server.lock` 读，永远不要 `$!`**。Git Bash 的 `$$` 是 MSYS 编号，
  Windows 的 pid 是另一套；两者混用会得到「进程还活着」这种假失败。
- **就绪用 dial 判断，不要 `sleep` + 探端口**。服务端回 greeting 才是「能干活」。
- **临时 `GONGGA_HOME` + 端口让内核分配**，并按 session 名或 worktree 名加门牌；
  多 agent 共机时固定端口和固定 `/tmp/xxx` 就是互相踩。
- **key 显式传**。`GONGGA_KEY` 起的服务端**不写** `server.key`，只查 home 会拿到空。

- **起服务端时 scrub 模型环境变量**（`env -u GONGGA_MODEL -u GONGGA_PROVIDER -u
  GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV`）。从会话 shell 里跑测试时，
  这些导出变量（服务端现在会给 shell 导出 `GONGGA_MODEL`）会把测试 roster 放不下的
  默认模型塞给服务端，启动探针直接拒绝。`scripts/*_selftest.sh` 的每个服务端启动行
  都带；新写的验证脚本照抄。
- **`trap` 里 kill + `rm`**，否则下一次删不掉 `gongga.db`（busy）。
- **一行 verdict**：`PASS/FAIL · 耗时 · build sha`，别让下一个 agent 读日志自己判断。

**一个服务端生命周期跑完 N 个场景**：写成 `scenario | args | expected` 的表，
一次起服务端、跑完全表、一次收尾。进程生命周期类的场景（关窗口 → 服务端停）没法共用，
另开一个脚本，别混进去。

### 多 agent 共机的硬约束

- **每个 checkout 自己的 target，由 mbx 托管；不要手写 `CARGO_TARGET_DIR`**。共用一个
  `target/` 时并发 cargo 排队等锁，而且 Windows 锁着正在跑的 `.exe`，会直接
  `拒绝访问 (os error 5)`。mbx 给每个 checkout 一棵托管 target，正是这条要的形状；手设
  `CARGO_TARGET_DIR` 只让 mbx 跳过托管（缓存仍然生效），所以只有需要一棵独立侧树时才这么做。
- **`.dev/` 会长到 GB 级**：历次 `*-home/` 各带一份 `ship` checkout。验证脚本自带清理，
  或别在这里攒。
- **不允许在 `.dev/` 里构建 Rust；构建一律在自己的 worktree 里**。`.dev/` 只放临时 home、
  日志和脚本产物。把 `CARGO_TARGET_DIR` 指到 `.dev/` 会留下一棵没人回收的树，也不在 mbx
  的托管范围内（缓存仍然生效，但盘上的树没人清）：`paths-target` 2.2 GB、
  `target-dream-no-burst` 777 MB 就是这么攒出来的，2026-11-22 已删。需要一棵独立的侧树时
  也放在 worktree 内，不要放 `.dev/`。

### 绝不按镜像名杀进程

**`tasklist | grep gongga-server` 然后 `taskkill` 那一批，等于杀用户正在跑的服务端。**
2026-11-02 就这么干过一次：排除用的 pid 是几秒前读的，期间服务端被重新拉起、pid 变了，
于是它落进「其余全部」，把用户那一回合连同服务端一起打死。同时跑着的服务端在名字上
**没有任何区别**——同机多 worktree、同机多构建，`gongga-server.exe` 是同一个字符串。

只认 pid，且只认这三种来源：

| 要杀的 | pid 从哪来 |
| --- | --- |
| 测试服务端 | 该测试 home 的 `server.lock`（**不是 `$!`**，也**不是**镜像名） |
| 它的 watchdog | `Get-CimInstance Win32_Process -Filter 'ProcessId=<上面的 pid>'` 的 `ParentProcessId` |
| 测试用的 python（fake LLM 等） | 让它自己写文件：`open(pidfile,'w').write(str(os.getpid()))`。Git Bash 的 `$!` 是 MSYS 号，`taskkill` 杀掉的是另一个进程 |

补充几条，都是上面那条的推论：

- **判「是不是我的」用 home / 端口，不用名字**：`server.lock` 里的 pid 与
  `--home` / `--bind` 才是身份。清理前先确认那个 pid 的 `CommandLine` 里是**你的**临时 home。
- **`taskkill /T` 会带走整棵树**：服务端的 shell 是它的子进程，杀之前想清楚这一棵里有没有
  你不该动的东西（用户的 detached job 就挂在服务端下面）。
- **宁可留一个测试进程，也不扫一片**：清理失败就报出来，交给下一个 agent 或用户；不要
  「顺手都清了」。
- **`rm` 掉不掉 `.db` 是信号**：`Device or resource busy` 说明还有进程握着那个 home。
  这时去杀进程，不要去 `rm -f`。

### 2026-11-23：一个「全选」的过滤条件，把整台机器杀了五遍

`mask-offload` 在 `.dev/verify/field-move.sh` 的收尾里写了一个 killer，本意是「杀掉命令行里
出现这个测试 home 的进程」，实际每次运行都杀掉**除 bash.exe 与 powershell.exe 以外的所有进程**
——explorer、sihost、SearchHost、svchost。用户看到的是桌面和任务栏反复消失重建，像被注销；
机器根本没重启（`LastBootUpTime` 一直是 11-06），Winlogon 1002「外壳程序意外停止」一次接一次。

三件事叠在一起，每一件单独看都无害：

| 环节 | 事实 |
| --- | --- |
| `powershell -File x.ps1 -Homes a b c` | 只把**第一个**值绑到 `[string[]]`，`$Homes[1]`、`$Homes[2]` 是 `$null` |
| `'abc'.Contains($null)` | PowerShell 把 `$null` 转成空串，而 `Contains('')` 是 **True** |
| 排除名单 | 只有 bash / powershell，其余全部 `Stop-Process -Force` |

**判据（三条，都是硬约束）：**

1. **判「是不是我的」只能用 pid**，来源只能是该 home 自己的 `server.lock`（必要时加它的
   `ParentProcessId`）。按镜像名、按命令行子串、按「其余全部」，是同一个错误的三种写法。
2. **空模式匹配一切。** 任何 `Contains($x)` / `-like "*$x*"` / 正则 / `grep -v` 反选，只要
   `$x` 可能是 `$null` 或 `''`，它就是「全选」。先断言非空，再匹配。
3. **杀进程的脚本先「只打印不杀」跑一遍**，看清它到底匹配了哪些 pid 再决定。`-File` 的数组
   参数只绑第一个值这种事，也靠这种跑法验，不要凭印象。

写出过 killer 的脚本不留在树里：`field-move.sh` 已删除，它验的那组拒绝目前没有 L3 覆盖，重做时
按上面第 1 条写收尾。

同一天补了服务端那侧的同类隐患：`kill_tree` 只接受「pid + 创建时间」的 `Aimed`，不再用
`taskkill /T`（`/T` 按父 pid 现场展开，而父 pid 活得比进程久）。见
`docs/notes/server-tools-detached.md`。

### 别让程序替你杀

上面那一节讲的是**你**动手。真正难防的是另一种：你按下的键让别的进程去杀——
bundle 的 retire 会让旧 build 的服务端 `cancel`（除非那个程序自己不起服务端），
窗口退出时的 `cancel` 也一样。命令是你敲的，账记在你头上：那个 home 的服务端停了，
它在跑的 turn 一起没了。

判据还是「是不是我的 home」，只是提前一步：**跑任何会写 home 的程序之前，先确认
`--home` / `GONGGA_HOME` 指的是自己的**。指向一个在用的 home 不是只读——
见 `docs/notes/bundle-main.md` 的 "There is no read-only run"。

### 结果落成数据，不是笔记

`.dev/verify/<sha>-<area>.json`：build、命令、场景、结果、耗时。下一个 agent **先读**，
同一个 sha 命中就引用，只有 sha 或场景变了才付 L3 的钱。

这与「不要写交接笔记」不冲突：笔记是散文，会撒谎；这里每条的失效条件是写死的（sha 或
场景一变就重测）。**散文不写，测量要存。**

## 发布（改过 ship 内容之后）

**内容不再有 pin。** 二进制里只有内容仓库的 URL 和它读的 `protocol`；服务端把内容仓当成
`fork` 那种 checkout（官方 `main` + 本机 `local`，见 `docs/notes/server-fork.md`），从这个 checkout
里取「说它读的那个 protocol 的最新 commit」。不产生本仓库的提交、不重新编译。

本节有两个 `main`，指的不是一件事：**内容仓的 `main`**（本机 `ship/` 那个仓库）是发布目标；
**home checkout 的 `main`**（`<home>/ship` 里的分支）是它的镜像，只许快进。

**到达一台机器的是那台 home 自己的 origin，不是 GitHub。** 每台 home 在自己的
`config/config.toml` 里写着 `[ship] url`，本机是本地路径 `C:/resource/gongga/ship`；home 的 checkout
在启动时和每小时 `fetch` 一次，把 `local` rebase 到那个仓库的 `main` 上。所以**提交落到那个
`main` 上就算发布了**；push 到 GitHub 只是把同一个提交也给远端，与这台机器读不读得到无关。

四条，少一条内容就到不了任何一台机器：

1. 在 `ship/` 里改，并**在 `ship/` 里提交**（`scripts/ship.sh -m` 替你提交）；
2. 那个提交落到 home 的 origin——**内容仓的 `main`**——上（本机就是本仓库 `ship/` 的 `main`）；
3. home 下一次 `fetch` 把它 rebase 进 `local`；
4. **判据**：`git -C <home>/ship log --oneline -1` 是你的提交，且
   `git -C <home>/ship show HEAD:skills/<name>/__init__.py` 已是新内容。skill 是**每次调用就地读**
   `<home>/ship/skills/<name>` 的，不需要重启服务端。

**home checkout 的 `main` 是镜子，不接受任何本地提交。** 它只由 `fetch` 快进（在 `main` 上时
`merge --ff-only`，不在时走 refspec），本机私有配置只属于 `local`。往上面提交会**让启动直接失败**：
`fast_forward_official` 对 non-fast-forward 返回错误，错误里带着 `reset --hard origin/main`——
它被容忍的那些日子里，症状是「内容发布了却读不到」，而上面四条判据全都通过。
判据：`git -C <home>/ship rev-parse main origin/main` 必须相等。

`scripts/ship.sh --check` 只回答「本仓库与它推的远端一致吗」，**不回答哪台 home 读到了**。

```bash
scripts/ship.sh -m "handoff: 把 mentor 写进指引"   # 提交 → rebase 到 main → push 到 main（站在 main 或 local 上都行）
scripts/ship.sh --check                          # 两端 protocol 一致吗 + 推上去了吗
scripts/ship.sh --check --local                  # 同上，不问网络（pre-commit 用这个）
scripts/ship.sh --dry-run -m "..."               # 会做什么（不写不推）
```

- **`.gitmodules` 里 `ignore = all`**：内容仓的 commit 与本 build 无关，所以改 skill 不会在本仓库
  留下 `M ship` 这类半提交状态。别去掉它。
- 有改动时 `-m` 必填：脚本不替你编一条发布说明。发布前的 rebase 是内置的，冲突就整体撤销、
  什么都不推——自己手动解完再跑一次。
- `--check` 的退出码是契约：`0` 一致、`1` 内容说的 protocol 与本 build 读的不一致（真漂移）、`2` 用法、
  `3` **远端没应答**（"推上去没有"还没法判断）。第三种不是不一致，别当成不一致处理。
- **protocol 什么时候动**：判据是**「一个老 build 装上这份内容会怎样」**，不是「能不能解析」。
  形状变了（新增强制字段、换布局）要动；内容开始**要求一个老 build 没有的服务端行为**
  （skill 的运行时前提变了，它会写出老服务端处理不了的 transcript）同样要动——那种情况下
  「没有新字段」不等于兼容。切法是一次一档：内容仓 `ship.toml` 与本仓库 `crates/server/ship.toml`
  同时加一，老 build 沿着 first-parent 往回走、继续装它读得懂的那个 commit，新 build 才拿到
  新内容。一处 prose 修正、加一个 skill、退役一个路径都不该碰它。
- **绝不拿「先发哪个」的人工顺序当发布机制。** 顺序记不住，也不会有人去核对：上一轮就是
  这样坏的——改动被判成「没有新字段，不用切 protocol」，于是改成「先等新服务端上线」，然后
  既没切 protocol，也没把提交放进 home 读的那个 `main`，运行时读到的还是旧 skill。要拦老
  build 只有 protocol 这一种拦法：它在机器上执行，不依赖谁记得。
- **合并 ≠ 上线，两端都是。** 主仓合并只改服务端，要重启（`mbx build` + 起新进程）才跑；内容
  合进 `ship/` 的 `main` 才算发布。两边各查一次，别拿一边的状态推另一边。
- 它自己有测试：`bash scripts/ship_selftest.sh`（`--keep` 留住现场）。整条流程跑在临时仓库 +
  临时 home + 真服务端上，不碰 GitHub。改内容仓解析这件事必须跑它——`--check` 通过不代表
  装上去了。

**提交时挡的是 protocol 漂移**：`scripts/hooks/pre-commit`，只在这次提交动了 `ship` 或
`crates/server/ship.toml` 时才跑，用 `--check --local`（提交不能依赖网络）。它挡不住
`--no-verify`、没装 hook 的 clone、以及任何不是这个 git 发的推送；那些只有接收侧能挡，
靠 `gongga-ship` 的 main 禁 force-push、禁删分支。每个 clone 装一次：

```bash
git config core.hooksPath scripts/hooks
```

## 开发工作流：先 `mbx build`，再 `mbx run`

跑新代码就这两步：`mbx build`（default-members 把 server/relay/client/tui 一次编到
同一个 BUILD），再 `mbx run -p gongga-server`。别手动替换二进制，也别只重编单个
crate 就指望跑着的 server 用上。两步都走共享缓存（下节）：新 worktree 的第一次构建是
3 GB 量级（不含 `mbx bundle` 的 payload），不是十几 GB。

机制是 SPEC「Bundled binary」那条：同目录的二进制互相 detect/validate/install。server
启动时 `ensure_pair` 把自己和身旁的 relay 装进 `home/bin`，channel 用的就是**这份装好的
副本**（`relay_for_channel`）——所以跑着的 server 始终用它启动时的那一对，构建树后来被
重编也不影响它。要用新代码，就 `mbx build` + `mbx run` 起一个新进程（它装新的配对），
不是手动换二进制。

## 构建缓存（mbx）

**命令一律写成 `mbx <cargo 子命令>`**：`mbx build`、`mbx run -p gongga-server`、`mbx test`、
`mbx fmt --check`、`mbx install --git …`。mbx 把命令交给 cargo，并在编译器外面挂上共享缓存。
**不要写 `cargo`**：PATH 上的那个 `cargo` 常常是裸的（原因见下「为什么不要写 `cargo`」），
而裸构建不报错、只是悄悄不进缓存——直接写 `mbx` 即可。

缓存、托管 target、shims 都在 `%LOCALAPPDATA%\mbx`。一个 checkout 的 target 第一次经 mbx 构建
时被接管：`<checkout>/target` 变成指向 `%LOCALAPPDATA%\mbx\targets\v1\<checkout digest>` 的
符号链接。

诊断三件事，都别靠猜：

```bash
mbx doctor            # 工具、缓存、restore 方式、shim 是否在手
mbx explain --last    # 上一次构建为什么命中/未命中/被绕过
mbx gc --dry-run      # 它会删什么（托管 target、incremental、store）
```

**它买到什么**（本机实测，数字在 `.dev/verify/596a8c653f0e-mbx-*.json`）：

- 换一个 worktree 构建：210 命中 / 47 未命中，省下 7m34s 编译器工作；占盘 3.10 GiB，而同一
  依赖图的冷构建占 8.81 GiB。
- `debug/incremental` 按需生成、总量由 `gc.incremental_max_size` 兜住，不再每个 worktree 各自
  长到 6.8–11.5 GB。

**它不买什么**：本机是 NTFS，没有 reflink，恢复输出走的是**字节拷贝**（实测
`copied_output_*` 有值，`hardlinked_*` 与 `reflinked_*` 全是 0）。所以**不要指望 mbx 在
worktree 之间去重依赖**——省下的是编译时间与 incremental，不是 deps。真去重只有 ReFS
（Dev Drive）一条路，那需要单独腾出 50 GB 以上并分区。

**为什么不要写 `cargo`**：`cargo` 指向谁，只由"发起这次构建的进程自己的 PATH"决定；而 mbx 包
一次构建时，会把子进程 PATH 里指向自己的目录换成 `%TEMP%\mbx-session-<id>`，那个目录在会话
结束时被删。于是经 mbx 起的 tui / client / 服务端 / channel 继承到的是一份"含一个已消失目录"
的 PATH，`cargo` 就落回 `~/.cargo\bin\cargo.exe`。2026-11-17 实测链：terminal →
`mbx\bin\cargo.exe`(pid 14700) → mbx.exe → tui → client → server → channel，所以"tui 是经 mbx
起的"与"channel 里是裸 cargo"同时成立。写 `mbx …` 就绕开整件事。

**判据只有一条**：构建时打出 `mbx[cache]: N hits, …` 就是走了缓存；没有这一行就是裸构建。
`mbx doctor` 的 setup 行**不算**判据——它读的是**调用者**的 PATH，报 `not active` 只说明它自己
的规范目录不在第一位，说明不了这次构建有没有被包住。冷构建报 `0 hits, 0 misses, N not looked
up` 是正常态：第一次还没有可用的 dep-info，编译完仍会入 store，从第二次起才可能命中。

**用它时不许做的**：

- **不要 `rm -rf target`**：它是 mbx 的符号链接，删它绕过记账。用 `mbx clean`（连托管目录与
  learned incremental 一起）。
- **只在清一棵显式 `CARGO_TARGET_DIR` 的侧树时**才写 `env -u CARGO_TARGET_DIR cargo clean`。
  不要写 `CARGO_TARGET_DIR= cargo clean`：cargo 1.98 起把空值当错误（`exit 101`），一条都不删。
- **不要用绝对路径调 `cargo`**（`~/.cargo/bin/cargo.exe`、`.../rustup/toolchains/.../bin/cargo.exe`）：
  那条路绕过 shim，既不进缓存也不出现在 `mbx explain --last` 里，等于偷偷退回裸构建。
- **不要在同一 checkout 里并发跑两个构建**：Cargo 的目录锁仍在，mbx 只解决跨 checkout 的
  重复编译。
- **别在关键构建中途让 gc 插进来**：托管 target 属于回收范围（checkout 消失、30 天未用、
  `target.max_size` 预算）。删了能重建，但会打断正在跑的构建。

## 社区目录（`~/.agents/gongga-agents`）

社区 clone 保存机器无关的目录文件与 LSP daemon 包：主检出始终在 `local` 分支，`main` 是上游。本机的 provider、
language server、端点都写成 `local` 上的提交；上游更新是 rebase，不是每次读取再合并一层
私有文件。服务端启动时和每小时：`fetch origin` → 快进 `main` → 如果检出的是 `local`
就把它 rebase 到 `main`；冲突整体 `rebase --abort` 并报告。详见 clone 的 `LOCAL.md`。

- `providers.toml`：模型、上下文、模态、价格、端点。`quota_query.script` 的相对路径从这个
  文件所在的 clone 根算起，不需要额外的查找表。
- `language-servers.toml`：语言 → 候选 language server（按顺序）→ 启动命令。项目用 manifest
  （如 `Cargo.toml`、`pyproject.toml`）说明自己说哪种语言；项目自己的 `.agents/lsp.toml`
  可以点名其中一个 server，没点名就依次尝试。这个 per-project 的文件不向上找。
- `gongga_lsp/`：独立的系统级 LSP daemon、client、`gongga-lsp` CLI 和 IDE stdio proxy。
  daemon 每个项目+语言一个，不属于 Gongga server/session；`skills/lsp` 是 general skill，
  只提供非阻塞的 `create/close`，LSP 请求由系统 CLI/client 完成。
- `skills/`：社区技能，链接到 `~/.agents/skills/`。

**社区那份永远不带密钥**：它公开，provider 只用 `key_env` 指环境变量。改 provider 的事实
（模型、上下文、模态、价格、端点）去社区仓库改并发 PR。密钥在 `~/.agents/keys.toml` 的
`[keys]` 里，`~/.agents` 不是仓库，所以它不会被提交；`credential` 先查这个 keystore，
再查 provider 的 `key_env` 环境变量。`GONGGA_PROVIDERS_CATALOG=<path>` 仍然表示
「就这一个文件」。`GONGGA_AGENTS_DIR` / `GONGGA_AGENTS_HOME` 可以把社区根和私有根指到
临时目录，验证因此不必写真实的那一份。

## 技能
skill 是"任务相关才读"的散文 + 脚本。三个桶，**越近的越先**：

| 桶 | 在哪 | 谁的 | 怎么改 |
| --- | --- | --- | --- |
| `project` | `<会话 cwd>/.agents/skills/<name>` | 这个 checkout | 直接改，随仓库走 |
| `harness` | `$GONGGA_HOME/skills/<name>` | 内容仓库 `ship`，按 protocol 取最新 commit | 改 `ship/skills/<name>` 再发版 |
| `general` | `~/.agents/skills/<name>` | 社区 clone `gongga-agents` | 改社区仓库 |

**别全读，也别 grep 目录**：调用 `skill` 工具（不带 `name`），它返回 name / description / path /
bucket 一张表，命中才按它给的路径读正文。列表本身不写在这里——写在这里就等于每加一个
skill 都要改一次这个文件，而读的人手上已经有那张表。

其余（`handoff` / `image` / `self-control` / `subagent` + 默认 config）在内容仓库里，是这个仓库的
**submodule**（`ship/`）。改 skill 就是**在 `ship/` 里改然后发布**（`scripts/ship.sh -m`），
不产生本仓库的提交：内容仓的 commit 与本 build 无关（`ignore = all`），服务端按 protocol
自己取最新的那个。`ship/skills/<name>` 就是一层，没有 `harness/` 那一层——它原样映射成
`<home>/skills/<name>`。改 `$GONGGA_HOME/skills/` 里的已安装副本会被下一次合并判成
「读者自己写的」而不再更新。

**跑一个 skill 的脚本：从它自己的目录出发，别写桶的路径。** 正文里写入口用
`SKILL_DIR=<本 SKILL.md 所在目录>`（`@skill(...)` 展开的 `SKILL.md: <path>`、`ls_skill` 的
`path` 列都给得出它），再 `"$SKILL_DIR/<file>" …`：home 会搬、桶会变，而别的 harness 不认
`<home>/skills/...` 也不认 clone 路径——它读到的是一个不存在的命令。

**skill 只有一种形态：Python package。** 目录里有 `__init__.py`，公开函数就是 skill 调用
取的名字（`Cmd.name`，`Cmd.skill` 指名是哪个包，参数是关键字参数对象）；正文只是描述它。gongga 没有第二个门：
`gongga-cli` 只调 server cmd，所以 skill 不经 shell 运行，非 Python 的实现要么被某个函数调用，
要么写成函数本身。frontmatter 的 `metadata.entry` 已经不再被任何代码读取。
`scripts/skill_contract.sh` 拦两种走样：正文出现桶路径、`entry` 指不到文件。

收到 `Context notice` 就是**要求尽快交接**，不是询问——但也不是立刻砍断：先提交、把只存在脑子里的状态写下来、把文档和引用整理好，再交接；不要再开新活。怎么交接读 `handoff` 技能正文（`skill` 表给路径）——服务端只测量和要求。
