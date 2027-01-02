# subagent: `name` 是一段或几段 `/` 分隔的路径

用户（2027-01-02）：「让 subagent skill 的 `new_subagent` / `new_configured_subagent` 接受带 `/`
的 name（多段路径）」，理由是 super agent skill 要把 worker 命名成 `<chief>/<item>/<n>`，让事项成为
会话树的一层。接上 `2026-11-02-session-names-are-paths.md` 的「后续三」判词。

## 变化

- `ship/skills/subagent/__init__.py`：`new_subagent` 去掉「一段」的拒绝。现在首尾空白与 `/` 照旧
  削掉，按 `/` 切开后逐段削空白，**空段（`a//b`、`/`）拒绝**——服务端 `checked_path` 也拒绝空段，
  在这儿拒绝是为了引用调用者的参数而不是一个会话名。撞名逻辑不变：先 `<parent>/<name>`，
  再 `<parent>/<name>/2`、`/3`……，即补的编号接在整条路径下面，不改调用者写的那几层。
  `new_configured_subagent` 走同一个 `new_subagent`，没有单独逻辑。
- `ship/skills/subagent/SKILL.md`、`skill/schema.json`（由 `scripts/ship.sh` 从 docstring 重生成）
  同步：名字是调用者下面的一段或几段。
- `scripts/subagent_selftest.sh` 场景 C 改成断言新行为：`probe` 起 `a/b` 得到 `probe/a/b`，
  订阅模式是 `^turn_end:probe/a/b$`；随后 `del_subscription` + `del_session` 把它撤掉——K 数的是
  `probe` 的订阅（期望 2），不撤会把它顶到 3。

## protocol：不动

判据是「一个老 build 装上这份内容会怎样」。命令的 API 形状没变（`name` 一直是一个字符串参数），
老 build 的 `new_session` 本来就接受多段会话名（`probe/impl/review` 早就有）。所以 `ship.toml`
的 protocol 与 `crates/server/ship.toml` 都不 bump。

## 跟着改的

- `ship/skills/subagent/config/SKILL.md` 的那句「`name` 是名字的最后一段」同步改了
  （内容 commit `458f2e9`，`ship.sh --check` 联网 0）。
- 并行的 `polity` 过时修复落在社区仓 `6f0257a`：`cli()` 改成一条 JSON Cmd、`watch_action`
  用 `session` 并带 `{event.answer}`、`create_role` 走 `set_session(id, config)` 的
  `workspace.cwd`（远端拼 `remote://<name>/<path>`）、`draw_model` 走 `model_pool` 包。
