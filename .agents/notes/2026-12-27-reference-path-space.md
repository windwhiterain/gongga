# 引用路径显示成 session 的 device 路径空间；去掉 peer 自动附 remote skill

2026-12-27, session `agent-animation/benchmark/refpath`, worktree
`.worktrees/reference-path-space`, branch `fix/reference-path-space`.

## 用户的判定

1. 给站在远端 peer 上的 session 渲染 `@skill(...)` / `@file(...)` 的绝对路径，要显示成那个
   session 统一 device 路径空间下的写法，而不是 server 本机的 Windows 绝对路径：
   - 站本机的 session：保持本机绝对路径（裸的 `C:/...`）；
   - 站远端 peer 的 session：server 本机的文件写成 `remote://local/<该机绝对路径>`；
   - 属于该 session 所在机器的路径按其规则（`remote://<peer>/<peer 绝对路径>`）。
2. 删掉「session 站在 peer 上就自动附加 `remote` skill」的机制（`meta::roots` 的种子和
   `REMOTE_SKILL` 常量）。
3. 文档纪律：`SKILL.md` 等文档里的 `@skill(...)` / `@file(...)` 是 meta 引用，会触发
   reference 递归展开进 plan；只有强依赖（该文档离开它就读不懂/无法工作）才允许写；
   弱引用写普通文字（反引号里的名字，不加 `@`）。

## 现象

受测 session 在 `remote://whiting_main//workspace`，prompt 里 `@skill(handoff)` 的展开后缀是
`remote://local/C:\Users\17124\.gongga\ship\skills/handoff/SKILL.md` —— 反斜杠混着斜杠，模型把它
读成 server 本机 Windows 路径（受测 session 自己写："消息里给的 skill 路径是 `C:\...` 的 local
路径"），于是以为 skill 在 server 上跑。同时远端 session 的 plan 被自动塞了 `@skill(remote)`，
它的正文又写 `@skill(skill)`，顺着 walk 把 skill 的整份正文也拖了进来。

## 改了什么（server）

- `space.rs`：
  - `landed(machine, path)` 仍是「机器必写」的存储形（`remote://local/…`），但路径尾现在统一
    正斜杠（`slashed`：去掉 `\\?\`，`\` → `/`），SPEC 写的是 `C:/x`。
  - 新增 `shown(reader, holder, path)`：给 session 看的唯一拼法。本机文件：reader 站本机 →
    裸路径，reader 站 peer → `remote://local/…`；peer 的文件永远写 `remote://<peer>/…`。
- `tools/skill.rs`：`Found.path` / `Found.dir` 改用 `shown(reader, holder, …)`；`installed_in`、
  `find` 多一个 `reader`（拼给谁看）与 `machine`（在哪台机器 walk）分开；`imported` 也接收
  reader。`spelled` 保留为存储形（`import_skill` 的行）。
- `meta.rs`：`expand` 的 `@skill(...)` 后缀、`content`/`skill_body` 的 imports 都按 reader 拼；
  删除 `REMOTE_SKILL` 常量和 `roots()` 里的 peer 种子；`skill_body` 的读文件机器用 `machine`
  而不是被 shadow 的变量。
- `commands.rs`：`ls_skill` / `list_skills` 的 `imported` 传 reader；`import_skill` 的答案按
  session 的拼法显示（存储行仍是 `landed`）。
- `tools/skill_env.rs`：`session_skills` 的 `imported` 传 reader。

## 改了什么（ship 内容，`ship/`，已发布）

内容仓提交 `cb7af67`（rebase 后 origin/main `1c648c2`），按「强依赖才写引用」逐个判定：

改掉的弱引用：

| 文件 | 原引用 | 改成 | 理由 |
| --- | --- | --- | --- |
| `skills/remote/SKILL.md:34` | `@skill(skill)` | the `skill` skill's | 指路，不是依赖；原来会把 skill 正文拖进每个远端 plan |
| `skills/dreamer/SKILL.md` ×4 | `@skill(handoff)` | `handoff` 技能 | 指路（用 handoff 技能），dreamer 不需要它的正文 |
| `skills/gongga/SKILL.md` | `@skill(skill\|subagent\|evolve\|handoff\|providers\|remote)` | 反引号名字 | 手册索引/指路 |
| `skills/handoff/SKILL.md` | `@skill(skill)`、`@skill(prefix-cache)` ×2 | 反引号名字 | 指路 |
| `skills/prefix-cache/SKILL.md` | `@skill(subagent)`、`@skill(gongga)\|@skill(foo)\|@skill(bar)`、`@file(plan.md)` 等具体例子 | 反引号名字 / `<path>` `<name>` 占位 | 例子不是依赖；具体名字会解析到真 skill/文件 |
| `skills/subagent/SKILL.md` | `@skill(skill)`、`@skill(subagent/config)` ×2、`@skill(whiting-dev)`、`@skill(prefix-cache)`、`@file(docs/notes/plan.md)`、probe 例子里的真名字 | 反引号名字 / 占位 | 指路与例子 |
| `skills/subagent/config/SKILL.md:37` | `@file(docs/notes/plan.md)` | `@file(<path>)` | 例子 |

保留的引用及理由：

- `@file(...)` / `@skill(...)` / `@multimodal(...)` / `@file(<path>)` / `@skill(<name>)` 这种
  **语法占位**：没有真实目标（`...`、`<path>`、`<name>` 解析不到任何文件/skill），而且这些文档
  的正文就是讲引用拼法的，去掉 `@` 就读不懂（强依赖）。
- `skills/reviewer/SKILL.md:3` 的 `@skill(reviewer)`：描述 reviewer 会话首条消息的机制，且是
  自引用（root 已是 `@skill(reviewer)`，walk 的 `seen` 去重，不会增项）。
- `skills/multimodal/SKILL.md` 的 `@multimodal(...)` 示例：`@multimodal` 在 plan walk 里
  `content` 返回 `None`，不进 plan；且是本 skill 的语法本身。
- `skills/gongga/SKILL.md:144`、`skills/handoff/SKILL.md:25,84,164` 的 `@file(...)`/`@skill(...)`：
  同语法占位。

没有改 `ship/config/config.toml` 的 prompt 里的 `@skill(handoff)` / `@skill(dreamer)` /
`@skill(providers)` / `@skill(prefix-cache)`：那些是发给模型的 prompt 文本（keepalive notice、
context notice、compact prompt），不是进 plan 的文档；它们本身就是要模型去用那个技能。

## 验证

- `cargo build`：exit 0（见下方门禁清单）。
- 真实进程 e2e（临时 home、fake provider、真 peer `whiting_main`）：
  - 本地 session：`ls_skill handoff` → `path = C:/.../ship/skills/handoff/SKILL.md`（裸路径）；
    `@skill(handoff)` 展开为 `(C:/.../SKILL.md)`，不含 `remote://`。
  - 远端 session（`remote://whiting_main//home/whting`）：`ls_skill handoff` →
    `remote://local/C:/.../SKILL.md`（正斜杠）；存储行 `@skill(handoff) (remote://local/C:/.../SKILL.md)`，
    无任何反斜杠。
  - 远端 session 的 plan：不含 `@skill(remote)`（种子已删）；点名 `@skill(handoff)` 时有它。
  - 远端 session 不点名任何引用：无 plan。
  - 脚本 `.dev/refpath-probe/run.sh` → `PASS · 16s · 9522d9fd`，内容发布后重跑同样 PASS。
- 内容仓：`scripts/ship.sh -m "skills: name other skills in plain text, not as references"`
  → committed `cb7af67`、pushed `main` → `1c648c2`、in agreement and published。
- 其余门禁见本次提交前的输出记录（`.dev/verify/`）。
