name: evolve
description: 替换正在运行的 server、client 或 TUI。用本 skill 目录下的 `evolve.sh`（stage / launch / swap / status / clean）；`--parts server,client,ui` 选择替换集合，`ui` 隐含 `client`。server 交接保留当前回合；client 交接保留窗口和 server；UI 交接保留终端生命周期并重启它拥有的 server。
compatibility: 需要 bash、mbx、uv 与 PowerShell，并在本仓库的 checkout 里运行
metadata:
  entry: evolve.sh
---

# 换掉自己

`evolve` 不使用 bundle。它直接构建并暂存 server / client / TUI / relay 二进制，
再按本次选择替换进程：

```bash
SKILL_DIR=<本 SKILL.md 所在目录>
S="$SKILL_DIR/evolve.sh"

$S stage --parts server
$S launch <stamp>
$S swap <stamp>

$S stage --parts client --owner <tui-pid>
$S swap <stamp>

$S stage --parts ui --owner <tui-pid>
$S swap <stamp>

$S stage --all                         # server,client,ui
$S status
$S clean --artifacts
```

- 默认 `--parts server`，保持原有行为。
- `ui` 自动包含 `client`；新 TUI 需要同目录的新 client。
- server 有 `--parent` 时，`--owner` 可省略；否则 client/UI 替换必须显式给出 TUI pid。
- client/UI 只支持本机 TUI。脚本会拒绝远程 UI 或非 `gongga-tui` owner。
- 首次安装本功能后需要重开一次 TUI，让交接代码生效；之后可热换。

## stage 做什么

1. 取 `.dev/evolve-lease/`，跑 `mbx build`；
2. 把四个二进制复制到 `.dev/evolve-<stamp>/`，用 `GONGGA_BUILD` 或 git sha/dirty 状态生成 manifest 的 build id；
3. 写 manifest：parts、build、owner、各二进制路径、旧 server argv 和 launcher。

内容 fetch 和协议检查由 server 启动时负责，evolve 不重复执行；但 server 交接必须在
`swap` 的 cancel 之前，把 home 快照到临时目录，并让 staged server 在快照上跑
`--dry-run`。快照用 SQLite backup，避免复制正在写入的 WAL。

暂存目录与运行目录分离，因此 Windows 上正在运行的 exe 不会挡住构建。`clean --artifacts`
会删除非 current、非 live 的旧暂存目录；仍被进程持有的目录会留下并报告。

## server：先等继任者，再 cancel

server 替换保持原生命周期：

```text
stage → launch（channel 中的 detached launcher）
      → 等旧 server.lock 与端口都释放
      → exec staged gongga-server <旧 argv>
swap → 确认 launcher 心跳新鲜 + 拷贝 home + staged server --dry-run 成功
      → cancel --keep_alive true
      → 新 server bind → resume pending turn
```

`launch` 只服务选了 `server` 的 stage。它把 launcher 交给活着的 channel；relay 的
程序不在本回合的 job 里，因此能活过 `cancel`。`swap` 仍必须看到
`evolve-<stamp>-launch.outside`，不能手起一个继任者就绕过守卫。

The launcher still has no total wait deadline while the old pid is alive or its port is
bound. It escalates only when `alive=1 && listening=0` stays true past the grace: the
port is gone but the old process is stuck in teardown. The log lines are
`released port ... but stayed alive` and `force-ended hung old server pid ...`. Before
that kill, the launcher verifies that the pid image is `gongga-server`; if the direct
parent is the same-image supervisor, it ends that supervisor first. Kills are pid-only
and never use `taskkill /T`, so detached relay children survive.

`--dry-run` 直接运行 staged `gongga-server`，不再经过 bundle；它在临时 home 副本上
完成 content/config/provider 校验、迁移、prompt 校验、DB open 和 model client
构造，但不 lock、不 bind、不安装二进制、不 resume。输出写文件再看退出码，不用命令
替换，避免 provider 发现脚本继承 stdout 后把等待卡住。dry-run 失败时旧 server 和
当前回合都保持原样。

## client：换进程，不换窗口和 server

client 替换通过 server 的 `request_evolve` 命令广播一个 free-form `evolve` event-log
record。wire protocol 不变；只有 owner pid 匹配的 client 会执行。

```text
旧 client 校验 staged client/TUI 的 --version
  → 新 client 继承 stdin/stdout/stderr
  → client.lock 移交给新 client
  → 旧 client 作为 supervisor 等新 client 退出
```

继任 client 保留原 `--parent`（TUI pid），并跳过 server 启动/停止初始化。因此：

- TUI pid 不变；
- server pid 不变；
- 输入、画面和 UDP 状态由新 client 重新建立；
- 旧 client 不在管道上读写，只维持 UI 等待的进程生命周期。

候选缺失、版本不符或路径不合法时，旧 client 继续运行并报告错误。

## UI：换窗口，也换它拥有的 client

UI 替换通过本地 `RenderMessage::Evolve` 控制帧触发：

```text
client 通知 TUI → TUI 停止输入并保留 alternate screen → 旧 client 正常退出
  → staged gongga-tui 附着到同一 alternate screen（同目录有 staged client）
  → 旧 TUI 作为 supervisor 等新 TUI 退出
```

草稿和光标通过环境变量交给继任 TUI；可见封面的协议与单元格测量也一起继承，避免继任者
再次查询终端时抢走第一个按键。旧 TUI 不恢复终端、不立即退出，避免 shell 缓冲区闪现或
shell/console 提前收回；新 TUI 的 client 获得新的 `--parent`。

如果旧 server 归该 TUI 所有，旧 client 会按现有 `cancel` 路径停服，pending turn
保留；新 TUI 用同一 server 二进制重新拉起并 resume。**未选 `server` 时**，旧 server
路径会逐层保留，UI 替换不会顺带换成 staged server。远程或无主 server 不被停。

## 规范：一次改动，一次换手

1. **一个改动只 `stage` 一次。** server/UI 交接会取消并重放当前回合；client-only
   不会取消回合。不要在同一个回合里反复 stage。
2. **租约挡并发。** `stage`、`launch` 和 server 继任者共用 `.dev/evolve-lease/`。
   `swap` 只认 current stamp 和当前租约。
3. **只有最新 stage 能接管。** 旧 launcher 看到 `evolve-current` 指向别人会自行退出。
4. **验证脚本用临时 home、随机端口、显式 key，并自己收尾。** 不碰 9700，不共享 home。
5. **swap 失败就停下读原因。** 不要绕过守卫手动 cancel。
6. **swap 后不要马上再 swap。** 先确认新进程真的在服务、回合真的 resume 了。

换手是交付动作，不是调试手段。调试用临时 home 和针对改动的检查。

## 为什么没有 `stage --launch`

server 继任者必须活过旧 server 的 `cancel`。`Shell::kill` 在 Windows 上用
`TerminateJobObject`，所以“不在进程树里”不等于“能活过 cancel”；必须不在那个 job 里。

`CREATE_BREAKAWAY_FROM_JOB` 还需要子进程使用自己的 NUL/文件句柄。继承 shell 管道会
让工具调用一直等子进程退出；空句柄又会让 `cmd`/`timeout` 起不来。`launch` 因此把
launcher 交给 detached relay 的 channel，而不是从当前 shell 直接起。

## 磁盘与清理

`mbx clean` 只能在旧 server 退出后、继任者 bind 前运行；Windows 会锁住正在运行的
`target/debug/gongga-server.exe`。需要时用：

```bash
$S stage --parts server --clean
```

`stage`、`swap`、`status` 都报告磁盘余量。clean 失败不会阻止交接。

## 怎么证明成功

不要只看 `server.lock` 变了。server 替换要看继任者日志里的：

```text
replaying a turn
turn start ... resumed=true
```

client/UI 替换看真实进程和锁：

- client-only：TUI/server pid 不变，`client.lock` 指向新 pid；
- UI：出现新 TUI 子进程，`client.lock` 再变，server 的 `--parent` 指向新 TUI；
- 未选 server：新 server 的 `ExecutablePath` 仍是旧 server 二进制。

本仓的真进程验证是 `scripts/client_ui_evolve_selftest.sh`：一个临时 home、一个 TUI
生命周期，连续跑 client-only 和 UI-only。

## 实测踩到的坑

- **Windows `exec` 不保留 pid。** bash launcher exec 原生 exe 后，launcher 可能消失，
  `server.lock` 的 pid 与 `launch.pid` 不同是正常的。
- **MSYS pid numbers are not Windows pids.** Use `tasklist`/CIM for Windows process
  identity and CIM for the direct `ParentProcessId`; do not infer ownership by walking an
  ancestor chain from MSYS output.
- **等待者会耗尽 MSYS fork。** launcher 前 5 秒每 200ms 检查，之后降到 1s； abandoned
  waiter 仍可能无限轮询，所以要用 `clean` 收掉。
- **cancel 期间 waker 必须停手。** 否则 pending 行被提前拾起，server 会一直退不掉。
- **Do not add a total launcher wait timeout.** A bound port can be a healthy draining
  shutdown. Force-end only the port-free/pid-alive shape after its grace, after the image
  guard, supervisor-first and with pid-only `taskkill`; `/T` would kill live relays.
- **先确认谁在服务。** `server.lock` 可能属于手动启动的 server，不一定是 evolve 暂存件。
- **client-only 不能重跑 server 启动逻辑。** 否则它会先 cancel 当前 server，再起一个新
  server，window 没换却把 server 换了。
- **client-only 必须保留原 `--parent`。** 写成旧 client pid 会让后续 UI 请求无法命中，
  也会破坏 server 所有权判断。
- **未选 server 就要保留旧 server 路径。** client-only 和 UI 交接都要把
  `GONGGA_SERVER_BIN` 传给继任者，否则同目录的 staged server 会被顺带装上。

## 什么时候不需要它

- 只改 skill 脚本、文档或其他不在二进制里的内容：不用 evolve。
- 只改 TUI：`--parts ui`，不需要 server launcher。
- 只改 client：`--parts client`，不需要重开 window。

## 代价

server 替换和 UI 替换都会取消并保留当前回合；继任 server/TUI 重放它。client-only
不取消回合。残余风险见 `DESIGN.md` §10 与 `docs/notes/client-ui-evolve.md`。
