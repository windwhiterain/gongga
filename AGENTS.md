
**WRITING NEW RUST TEST IS NOT ALLOWED**
**CODE THAT WILL PANIC IS NOT ALLOWED**
**Compatibility Fallback IS NOT ALLOWED**
**ALL Invariants Must Be Written In Comments**

- @file(SPEC.md) is the only source of truth (agents should not edit without user's permission).
- @skill(whiting-dev) must be followed.
- when designing new feature, search any existing wheels.
- setting any limit/budget is forbidden.
- 构建一律写成 `mbx <cargo 子命令>`：`mbx build` / `mbx run` / `mbx test` / `mbx fmt` / `mbx install …`。不要写 `cargo`。
- session turn end should kill all process it spawns, so the user never holds a process tied to a session.
- a test's server home lives in its own worktree; never share one, never write in someone else's.
- before running anything that writes a home, confirm `--home` / `GONGGA_HOME` is yours: pointing at a live home asks its server to `cancel` (see `docs/notes/bundle-main.md`).
- **不许直接修改任何 home 的安装副本作为开发或修复手段，包括 live home、测试 home 和 `$GONGGA_HOME/skills`、`$GONGGA_HOME/ship`、`$GONGGA_HOME/bin`；也不许直接修改 `~/.agents/gongga-agents` 或 `~/.agents/skills` 的安装副本。** 内容只在源仓 `ship/` 修改、提交并发布，社区内容只在社区源仓修改并同步，二进制只在源码构建后由安装流程放置；这些安装目录仅可用于读取诊断，或由明确归属于本会话的测试按既有协议写入。
- track WIP under `.agents/notes/`.
- 主仓上游是 `gongga.git`，绝不是 `gongga-ship`。设错就 `git remote set-url origin https://github.com/windwhiterain/gongga.git`，**然后 `git fetch --prune origin`**（worktree 共享主仓 config，一处设错处处错）。pre-commit 拦 origin 指向 `gongga-ship` 的提交。
- 删掉一个 feature 时，顺手删掉它写在盘上的产物（grep 它用过的路径）。

## Worktree

- 每个 session 在自己的 worktree 里干活，默认 `./.worktrees`；一件 feature 一个分支。
- 每个检查点把 feature 分支合回 main；最终合并后删掉 feature 分支，子 session 的 worktree 由 parent 删。
- **不许在主 checkout 里 build。** 主 checkout 的 `target/debug` 正是用户窗口正在跑的二进制：在那里 `mbx build` 既会和别的 session 抢同一个 target，也会撞上运行中 exe 的文件锁（`failed to remove file … (os error 5)`）。要构建就在自己的 worktree 里 build，每个 checkout 有自己的 target。
- **不许把锁住的 exe 改名让位**（`gongga-tui.exe.old-locked*`）。镜像文件名一变，`evolve` 的 owner 校验（按镜像名认 `gongga-tui[.exe]`）就拒绝这个窗口，`parts: ["ui"]` 从此换不了它，还留下一个半掉的树。锁是信号：这个二进制该由 `evolve` 换，不是由 build 换。
- **正在跑的 server / client / TUI 只由 `evolve` 换**：用 `evolve stage`（`parts` 默认 `server`；换窗口加 `parts: ["ui"]`，`ui` 隐含 `client`）点名一个 worktree 的 `root` → 等结果 notice → `evolve swap <stamp>`（同一个 `root`）。`root` 必填、**不从 session 的 cwd 推**；stage 在这个 root 里 `mbx build`，所以 root 必须是 worktree（主 checkout 的 `target/debug` 是正在跑的二进制，不能 build）。staged 副本在 `<root>/.dev/evolve-<stamp>/`，与 `target/debug` 里正在跑的 exe 不冲突；继任者一直跑在那份副本上，所以这个 checkout 要留到下一次 `evolve`（`clean --artifacts` 才清旧 stamp）。`parts: ["ui"]` 由窗口自己交接重启，不用手动关窗，也不用你手动跑新二进制。

## Verification

**每一道门都要有一个真实的执行，证据是退出码。**

- **不许关 hook**：不用 `--no-verify`、不用 `git -c core.hooksPath= commit`、不删 `scripts/hooks/`。每个 clone 装一次 `git config core.hooksPath scripts/hooks`。
- 报"做完了"之前跑完本轮每一道门：
  ```
  mbx build
  mbx fmt --check
  comments-check --config comments-check.toml        # 对着基线比
  test-layout-check --config test-layout.toml
   bash scripts/submodule_clean_check.sh              # 已安装 ship / gongga-agents 无未提交改动；未安装则跳过
   bash scripts/git_check.sh                           # 只查源码仓；不要求子仓库初始化
   bash scripts/server_dry_run_selftest.sh              # evolve 的 home 快照 + dry-run
  bash scripts/skill_contract.sh
  bash scripts/python_check.sh                      # 所有 Python pyproject：lock + ty
  bash scripts/handoff_selftest.sh                   # 动了 schema 或 handoff 时必跑
  bash scripts/ship.sh --check                       # 动了内容时必跑
  bash scripts/migrate_chain_check.sh                # VERSION 上升时每一步 migrator 已在 ship HEAD 提交；无 bump 直接通过
  ```
  装这两个检查器：
  ```
  mbx install --git https://github.com/windwhiterain/test-layout.git test-layout-check --locked
  mbx install --git https://github.com/windwhiterain/comments-test comments-check --locked
  ```
  没跑就说没跑，跑红了就说红了。
- 结论要有可复现的观测：真帧、真进程、真 sqlite 行、`exit=N`、`sha`。代码看起来对不算。
- 真进程 e2e 只在别的手段看不见的地方用（信号/进程生命周期、真实 `.db` 迁移、跨进程握手、窗口里的行）。该省的是轮数，不是不该跑。

### L3 写成脚本

参考 `scripts/handoff_selftest.sh`、`scripts/ship_selftest.sh`、`scripts/prompt_selftest.sh`：自带临时 home、自己收尾、一行 verdict（`PASS/FAIL · 耗时 · build sha`）。

- pid 从 greeting 或 `server.lock` 读，永远不要 `$!`。
- 就绪用 dial 判断，不要 `sleep` + 探端口。
- 临时 `GONGGA_HOME` + 内核分配端口，名字带 session/worktree 门牌。
- key 显式传（`GONGGA_KEY` 起的服务端不写 `server.key`）。
- 起服务端时 scrub：`env -u GONGGA_MODEL -u GONGGA_PROVIDER -u GONGGA_BASE_URL -u GONGGA_API_KEY -u GONGGA_API_KEY_ENV`。
- `trap` 里 kill + `rm`，否则下次删不掉 `gongga.db`（busy）。
- 一个服务端生命周期跑完 N 个场景：`scenario | args | expected` 表；进程生命周期类另开脚本。

### target 与磁盘

- 每个 checkout 用自己的 target，由 mbx 托管；不要手写 `CARGO_TARGET_DIR`（只在需要独立侧树时，且放在 worktree 内）。
- 不在 `.dev/` 里构建 Rust；`.dev/` 只放临时 home、日志、脚本产物，用完清。

### 杀进程只认 pid

```
测试服务端     该测试 home 的 server.lock
它的 watchdog  Get-CimInstance Win32_Process -Filter 'ProcessId=<上面的 pid>' 的 ParentProcessId
测试用 `uv run --no-project python` 让它自己写 pid 文件
```

- 判"是不是我的"用 home / 端口：确认 `CommandLine` 里是**你的**临时 home。
- 不按镜像名、不按命令行子串、不按"其余全部"杀。
- 匹配模式先断言非空（`$null` / `''` 匹配一切）；kill 脚本先"只打印不杀"跑一遍。
- `taskkill /T` 会带走整棵树，先想清楚树里有没有用户的 detached job。
- 宁可留一个测试进程，也不扫一片。
- `rm` 报 `Device or resource busy` 是信号：还有进程握着 home，去杀进程，不要 `rm -f`。

### 结果落成数据

`.dev/verify/<sha>-<area>.json`：build、命令、场景、结果、耗时、失效条件。下一个 agent 先读；sha 或场景变了才重测。

## 发布（改过 `ship/` 内容之后）

**内容没有 pin。** 到达一台机器的是那台 home 的 `[ship] url`（本机是 `C:/resource/gongga/ship`）；home 启动时 fetch 一次，此后每次 `update_ship` 再 fetch（无周期 fetch，SPEC `## Filesystem Refresh`），把检出的 `main` 快进到上游那个 `main`。提交落到那个 `main` 就算发布。

**不许在 `<home>/ship` 里修内容。** 那是运行副本，不是开发位置；直接修改会留下未提交改动、挡住自动 rebase，并造成源仓与运行内容不一致。发现 home 安装副本有异常时，只记录并回源仓修复，除非用户明确要求恢复该 home。

**源码仓只用 `main` 或 feature 分支。**

1. 在源仓 `ship/` 里改并**在源仓 `ship/` 里提交**（`scripts/ship.sh -m`）；
2. 让提交落到内容仓的 `main`；
3. home 下一次 fetch 把它的 `main` 快进到它；
4. 判据：`git -C <home>/ship log --oneline -1` 是你的提交，且 `git -C <home>/ship show HEAD:skills/<name>/__init__.py` 已是新内容。

home checkout 的 `main` 是镜子，只由 fetch 快进（`git -C <home>/ship rev-parse main origin/main` 必须相等）。

```bash
scripts/ship.sh -m "..."          # 提交 → rebase 到 main → push
scripts/ship.sh --check           # 两端 protocol 一致吗 + 推上去了吗
scripts/ship.sh --check --local   # 不问网络（pre-commit 用这个）
scripts/ship.sh --dry-run -m "..."  # 只说要做什么
bash scripts/ship_selftest.sh     # 改内容仓解析时必跑（--keep 留住现场）
```

- `.gitmodules` 的 `ignore = all` 别去掉。
- 有改动 `-m` 必填；rebase 冲突整体撤销，手动解完再跑。
- `--check` 退出码：`0` 一致、`1` 真漂移、`2` 用法、`3` 远端没应答（不是不一致）。
- **protocol 什么时候动**：判据是「一个老 build 装上这份内容会怎样」。形状变了，或内容开始要求老 build 没有的行为（skill 自己写库、写老服务端读不了的行）都要动。切法一次一档：内容 `ship.toml` 与本仓库 `crates/server/ship.toml` 同时加一。
- 不用"先发哪个"的人工顺序当机制；合并 ≠ 上线，两边各查一次。

## 开发与构建

```bash
mbx build                      # default-members：server/relay/client/tui 一次编完
mbx run -p gongga-server       # 用新代码要起新进程
```

同目录二进制互相 detect/validate/install；服务端启动时把自己和 relay 装进 `<home>/bin`，channel 用这份副本。别手动替换二进制。

### mbx 缓存

```bash
mbx doctor          # 工具、缓存、托管方式、shim
mbx explain --last  # 上一次为什么命中/未命中/被绕过
mbx gc --dry-run    # 会删什么
```

- 构建打出 `mbx[cache]: N hits, …` 才算走了缓存；`mbx doctor` 的 setup 行不算判据。
- 不要 `rm -rf target`（它是 mbx 的链接），用 `mbx clean`。
- 不要用绝对路径调 `cargo`（绕过 shim，不进缓存）。
- 同一 checkout 不并发跑两个构建。
- 关键构建中途别让 `gc` 插进来。
- 清显式 `CARGO_TARGET_DIR` 的侧树用 `env -u CARGO_TARGET_DIR cargo clean`（空值从 cargo 1.98 起是错误）。

## 社区目录（`~/.agents/gongga-agents`）

**不许直接修改 `~/.agents/gongga-agents` 或 `~/.agents/skills` 作为开发或修复手段。** 它们是安装/同步副本；社区内容只在社区源仓修改并提交，再通过正常同步流程更新。发现安装副本异常时只记录并回源仓修复，除非用户明确要求恢复该目录。

主检出在 `main`；上游更新是快进。服务端启动时和每次 `update_agents`：`fetch origin` → 快进 `main`（快进不了整体 abort 并报告）。

- `providers.toml`：模型、上下文、模态、价格、端点；`quota_query.script` 的相对路径从 clone 根算。
- `language-servers.toml`：语言 → 候选 server（按序）→ 启动命令；项目 `.agents/lsp.toml` 可点名一个，不向上找。
- `gongga_lsp/`：系统级 LSP daemon/client/CLI/IDE proxy，不属于 server/session；`skills/lsp` 只提供 `create/close`。
- `skills/`：链接到 `~/.agents/skills/`。

**社区仓永远不带密钥**：provider 用 `key_env`；密钥在 `~/.agents/keys.toml` 的 `[keys]`（`~/.agents` 不是仓库）。`GONGGA_PROVIDERS_CATALOG` 表示"就这一个文件"；`GONGGA_AGENTS_DIR` / `GONGGA_AGENTS_HOME` 可指到临时目录。

## 技能

| 桶 | 在哪 | 谁的 | 怎么改 |
| --- | --- | --- | --- |
| `project` | `<会话 cwd>/.agents/skills/<name>` | 这个 checkout | 直接改，随仓库走 |
| `harness` | `$GONGGA_HOME/skills/<name>` | 内容仓 `ship` | 改 `ship/skills/<name>` 再发版 |
| `general` | `~/.agents/skills/<name>` | 社区 clone | 改社区仓库 |

- 列技能用 `skill` 工具（不带 `name`），不要 grep 目录；命中才按它给的路径读正文。
- `ship/skills/<name>` 原样映射成 `<home>/skills/<name>`；改已安装的副本会被下一次合并判成"读者自己写的"。
- 正文里跑自己的脚本，入口写 `SKILL_DIR=<本 SKILL.md 所在目录>` + `"$SKILL_DIR/<file>"`，不要写桶路径。
- **skill 只有一种形态：Python package**（`__init__.py`，公开函数就是被调用的名字）。`metadata.entry` 已不被读取；`scripts/skill_contract.sh` 拦正文桶路径与指空的 entry。
- 收到 `Context notice` = 要求尽快交接：先提交、写下只存在脑子里的状态、整理文档和引用，再交接，不再开新活。做法读 `handoff` 技能正文。
