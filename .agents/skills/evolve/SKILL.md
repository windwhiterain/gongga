---
name: evolve
description: 替换正在运行的 server、client 或 TUI。原生服务端命令 `evolve`（verb：stage / swap / status / clean）；`parts` 选择替换集合，`ui` 隐含 `client`。server 交接保留当前回合；client 交接保留窗口和 server；UI 交接保留终端生命周期并重启它拥有的 server。
---

# 换掉自己

`evolve` 是服务端命令（cmd），不是命令行。用工具路由或 `gongga_cli` 传一个 Cmd：

```json
{"name": "evolve", "args": {"verb": "stage", "root": "C:/work/gongga", "parts": ["server", "client", "ui"], "owner": 1234, "clean": true}}
{"name": "evolve", "args": {"verb": "swap", "root": "C:/work/gongga", "stamp": "20261225-114319"}}
{"name": "evolve", "args": {"verb": "status", "root": "C:/work/gongga"}}
{"name": "evolve", "args": {"verb": "clean", "root": "C:/work/gongga", "artifacts": true}}
```

- `root` 必填（stage / swap / status / clean）：checkout 目录（任意一层，向上找最近的 `Cargo.toml` 定为根）。stage 在这个 checkout 里 `mbx build`；status/clean 读这个 checkout 的 `.dev`。不从调用 session 的 cwd 推——一台 server 服务很多 session，各自的 worktree 不一样。
- staged 二进制与 manifest 留在 `<root>/.dev/evolve-<stamp>/`，继任者就在那份副本上跑，所以这个 checkout 要留到下一次 evolve（旧 stamp 由 `clean --artifacts` 清）。`root` 用 worktree，不能是主 checkout：`target/debug` 里是正在跑的二进制。
- 参数：`verb`（stage / swap / status / clean）；`stamp`（swap）；`parts`（默认 `server`，`ui` 自动包含 `client`）；`owner`（TUI pid）；`clean`（stage：继任者接管前跑 `mbx clean`）；`artifacts`（clean：删旧 stamp 的文件）。
- client/UI 只支持本机 TUI：`owner` 省略时取本 server 的 `--parent`，也可显式给窗口 TUI 链上任一层活着的 `gongga-tui` pid；server 会把外层 console supervisor 沿直接 TUI 子进程解析到当前活跃的叶子 TUI（同层多于一个活 TUI 子进程则拒绝猜测）。
- **没有 `launch`**：继任者由 `swap` 自己以 detached 方式拉起（server 本身不在任何 channel job 里），不需要借道 relay channel。
- 一个改动只 `verb: "stage"` 一次；`verb: "swap"` 只认 current stamp 与当前租约。

## swap 做什么（顺序就是安全）

1. 校验 stamp 是 `evolve-current`、租约属于它；
2. 总是先跑 staged `gongga-server --protocol-version` 核对 wire protocol：非 server 的 `client`/`ui` 交换跨协议一律拒绝（server 不换，新 client 永远说不上话）；只换 server 而跨协议也拒绝（会留下读不懂新 server 的旧 client）；`server` 带 `client`/`ui` 才允许跨协议。然后把 dry-run 真正读取的东西快照到 `.dev/evolve-<stamp>-check-home`（只拷 `ship/`、`blobs/`、`version` 文件，加 `gongga.db` 的一步 SQLite backup；不拷 `.ptc-venvs`、`skill-set`、`archive.db`、`pictures`、`outputs`、日志和锁），staged server 在快照上跑 `--dry-run`；失败则释放租约、旧 server 与当前回合原样保留；
3. 以 detached、无 job 的方式拉起继任者：staged `gongga-server --evolve-wait <manifest>`，等它写出 pid 与心跳（要么 beating，要么子进程退出即拒绝，没有总时限）；
4. client/UI 部分：走原生 `request_evolve`（event-log record，wire protocol 不变，owner 已解析为叶子 TUI，并带 `.dev/evolve-<stamp>-receipt.json` 回执路径和 `.dev/evolve-<stamp>-phase.json` phase 路径）。**receipt 无条件表示“继任者就绪”**：活 pid、持有 `client.lock`、runtime 已起、说的是 staged 协议——同协议和跨协议一个含义，不要求已连接，连接发生在新 server 起来之后。swap 等这个 `ok` 回执（无总时限；每轮重解析 active leaf TUI，不钉死第一个 leaf；owner 退出或 `ok:false` 即失败，绝不 cancel server）；
5. client-only（未选 server）：拿到 `ok:true` 且回执 pid 活着即释放租约并通知成功，旧 server 不动。UI-only 且旧 server 属于窗口：旧 client 退出时停掉它，swap worker 随之而死，所以这条通知改由继任 server 在 bind 时发——它把 phase 写 `settled`、放掉仍写着本 stamp 的租约、通知 swap 记下的会话。选了 server：回执确认后再验继任者活着且心跳新鲜，向 phase 文件写 `committed`，notice 调用会话（`continue_turn: false`），然后 `cancel`（`keep_alive: true`）：本回合取消并保留，继任者 bind 后 resume；继任 server 启动时把 phase 写到 `settled` 并向会话发一条 settled 通知。

## 继任者（waiter）

staged server 二进制的一个模式：无 runtime、无 lock、无 bind、无 supervisor。
它等旧 pid 消失 **且** 端口空出来（探针 bind 证明），读 `evolve-current` 发现被取代就自行退出；
唯一升级的 hung 形状是「端口已释放但旧 pid 还活着」持续一个 grace（默认 60s，
`GONGGA_EVOLVE_HUNG_GRACE` 只为自测存在）：先验镜像是 `gongga-server[.exe]`，
同镜像 supervisor 先杀，再杀 worker，全部 pid-only，绝不 `/T`。
接管时落在 `server.cwd` 记录的目录，抄旧 argv（含 `--parent` 指向外层 console supervisor TUI，
并把 `--parent-protocol` 改成继任者自己的协议号），不继承
`GONGGA_SUPERVISED/SUPERVISOR/LAST_EXIT`；Windows spawn 后退出，unix exec。
参与 phase 的交接里，waiter 拿 home 前必须复查 owning window 的 `--parent` 仍活着且 phase 已到
`committed`，否则撤回（不拿 home，记 `failed`）；没有 phase 文件的旧式交接以 `ok` 回执（活 pid）
证明旧 swap 已提交，补写 `ready`/`committed` 再继续。拿到后写 `served`，并让继任者经
`GONGGA_EVOLVE_PHASE` 读到 phase 路径。

## 规范

1. **租约挡并发**：`.dev/evolve-lease/` 一次只容一个交接；`stage` 或未取消旧 server 的 `swap` 失败都自动释放租约。staged 未 swap 的租约守交接窗口直到被 `swap` 或 `evolve clean` 处理；`clean` 会释放已有 manifest 且没有活 waiter 持有的租约，不再因为 lease 里记的是活着的 server pid 而永远保留。
2. **只有最新 stage 能接管**：旧 waiter 看到 `evolve-current` 指向别人就退出。
3. **swap 失败就停下读原因**，不要绕过守卫手动 cancel。
4. **swap 后不要马上再 swap**：先确认新进程真的在服务、回合真的 resume 了。
5. 换手是交付动作，不是调试手段；调试用临时 home 和针对改动的检查。

## 怎么证明成功

不要只看 `server.lock` 变了。server 替换看 `<home>/server.log`（交接前是旧 server 的日志，继任者接着往同一个文件写）：

```text
resuming turns left pending by the last run resumed=N
turn start session=<name> ...
```

resume 是静默的，不会另给被恢复的会话发消息；换手后新进程的 `ExecutablePath` 应是 `<root>/.dev/evolve-<stamp>/gongga-server.exe`，`server.lock` 的 pid 是它。

client/UI 替换看真实进程和锁：

- client-only：TUI/server pid 不变，`client.lock` 指向新 pid；
- UI-only：出现新 TUI 子进程，`client.lock` 再变，旧 client 停掉自有 server 后由继任 client 重启同一 server 二进制，server 的 `--parent` 指向新 TUI；开关是继任 TUI 传给继任 client 的 `--evolve-spawn-server`，phase 以 `GONGGA_EVOLVE_PHASE` 交给新 server，`settled`、租约释放和通知都由它写；
- `server` + `client`/`ui`：先出“就绪”`ok:true` 回执（跨协议同含义，不含连接）→ phase `committed` → 旧 server cancel → waiter 写 `served` → 新 server 写 `settled`；新 server 的 `--parent` 仍是外层 supervisor TUI（活着即跟随）；
- 未选 server：新 server 的 `ExecutablePath` 仍是旧 server 二进制；跨协议的非 server swap 会被拒绝。

本仓的真进程验证是 `scripts/evolve_selftest.sh`（clean 的保命形状、waiter 的
hung 升级、一次真实 stage+swap 交接）与 `scripts/client_ui_evolve_selftest.sh`
（一个临时 home、一个 TUI 生命周期，连续 client-only 和 UI-only）。

## 实测踩到的坑（仍然有效）

- **Windows exec 不保留 pid**：waiter spawn 继任者后退出，`server.lock` 的 pid 与 waiter pid 不同是正常的。
- **不要给等待加总时限**：bound port 可能是健康的 draining shutdown；只升级 port-free/pid-alive 形状。
- **先确认谁在服务**：`server.lock` 可能属于手动启动的 server。
- **client-only 不能重跑 server 启动逻辑**，且必须保留原 `--parent`。
- **未选 server 就要保留旧 server 路径**：client/UI 交接把 `GONGGA_SERVER_BIN` 传给继任者。
- `clean` 杀 superseded waiter 只认 pid，绝不杀 server 或它挂着的父进程。
- target/debug 的产物是 mbx 的硬链接，靠它“窗口开着也能替换”。不要对 target/debug 里的 exe 做 `mv`/`cp`——会折断链接，之后窗口开着 `mbx build` 就报 `failed to remove target/debug/gongga-tui.exe — 拒绝访问`（stage 因此失败）。恢复：把正在跑的 exe 移进 `target/debug/.stale-*/`（文件名不变，owner 校验靠它），再 `mbx build`。
- `request_evolve` 拒绝死掉的 owner、非 `gongga-tui` 的 owner、有多个活 TUI 子进程的歧义 owner，
  以及已存在的 `--receipt` 路径；`evolve` 记录不带 session，
  `events` 的隐式调用者过滤仍会显示它们（显式 `--session` 仍排除）。
- client-only 交接失败（继任者启动失败、锁移交失败等）不再杀掉旧 client：写 `ok:false` 回执和 phase `failed`、回收 `client.lock`、保留旧 client 和原 link。
- client 在 greeting 解码前先读 `Hello.protocol`：协议不匹配是 `ProtocolMismatch`。预期交接等待（`--evolve-wait-server`）只显示一条稳定 waiting 状态并静默重试；普通不匹配通知也按消息类合并，不再每 250ms 一条 Error。窗口仍可 Ctrl+Q、草稿不丢。

## 什么时候不需要它

- 只改 skill 脚本、文档或其他不在二进制里的内容：不用 evolve。
- 只改 TUI：`parts=ui`；只改 client：`parts=client`，不需要重开 window。

## 代价

server 替换和 UI 替换都会取消并保留当前回合；继任 server/TUI 重放它。client-only
不取消回合。残余风险见 `DESIGN.md` §10 与 `docs/notes/client-ui-evolve.md`。