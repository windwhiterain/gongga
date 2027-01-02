# superagent skill：一个 chief，一堆事项，一层活

用户（2027-01-02）：「我想给 gongga-harness 设计一套 super agent skill」，参考 DeepSeek
`dsh-superagent-prototype` 与 MiniMax Bunny（`minimax-code`）。之后定下两条：**没有账本**
（chief 自己的 transcript 就是账本）；**同一个 skill 要同时支持内部会话与外部 harness（minimax-code /
Bunny 作例子）当 chief**。

## 最后落下的形状（`ship/skills/superagent/`，内容 commit `a68f56c`）

- 事项就是会话树的一层：`<chief>/<事项>/<序号>`。`subagent` 的 `name` 现在可以带 `/`（内容
  `427d162`），`dispatch` 内部因此走 `new_subagent`（内部 chief）或 `new_session`（外部 chief）。
- 没有账本、没有 `submit`/`decide`/`gate`、没有 fold：事实就是 transcript 与事件日志，
  与 `persist_command` 的「state 命令本就写进 trajectory」同一条原则。
- 四个函数：`dispatch`（挑号 → 建会话 → 发 brief，`words` 原样）、`inbox`（拉积压）、
  `wait`（阻塞拉到下一条；`GONGGA_SESSION` 在场就拒绝——那是有 `wait` 工具与会话订阅的一方）、
  `ls`（花名册）。两条子 prose：`superagent`（chief）与 `superagent/worker`（worker 的契约）。
- **内部 chief**：`dispatch` 走 `subagent` 的订阅，`turn_end` 的通知以 `send_message` 落到它的会话，
  `{event.answer}` 就是 worker 最后说的话。
- **外部 chief**（minimax-code / Bunny）：`gongga-cli '{"name":"…","skill":"superagent","args":{…}}'`
  —— `gongga_cli.py` 会对 sync 的 skill 函数就地解析并运行；通知靠 `inbox`/`wait` 读事件日志，
  游标是事件行 id，`since` 省略从「现在」开始（`_now()` 只读 `gongga.db` 的 `max(id)`）。

## 已验证

- `skill_contract.sh` PASS 16 skill(s)；`ship.sh --check --local` in agreement；
  `ship.sh -m` 推上 `a68f56c`，`update_ship` 之后活着的服务端已能答 `ls`（经 `gongga-cli` 实测）。
- `subagent_selftest.sh` 在 worktree 里 PASS（`c550f031`，71s），场景 C 新行为通过。
- polity 过时点已修：社区仓 `6f0257a`，`update_agents` 已快进到它。

## 还没做

- 没有 `scripts/superagent_selftest.sh`（L3）：真服务端 + 临时 home 里跑
  `dispatch`（内部 chief 与外部 chief 两条路）、`inbox`/`wait` 的游标。还得先要用户许可。
- 外部 harness 未真接：minimax-code 开源版的安装与「四条命令当工具」的插件还没试。
- `dispatch` 的 `cwd` 省略时是进程 cwd（外部 chief 的 cwd 就是它的项目目录）。
