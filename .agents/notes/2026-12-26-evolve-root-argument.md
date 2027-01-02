# evolve 的 checkout 由 `root` 参数点名

Session: `markdown_link`

## 为什么要它

`evolve stage` 要 `cargo build` 的 checkout 原来是从调用 session 的 `cwd` 往上找
`Cargo.toml` 推出来的（`checkout_of`）。一台 server 服务很多个 session，各自的
worktree 不同：从主 checkout 的会话调 stage 就会在主 checkout 的 `target/debug`
上 build —— AGENTS 禁止，且撞窗口在跑的 exe 锁。上一轮只能另起一个 cwd 在
worktree 的临时 session 才绕过去。

用户裁定：**必须传参数**。

## 改了什么

- `crates/server/src/evolve.rs::checkout_of(args)`：只读 `args.word("root")`（一个
  目录，向上走最近的 `Cargo.toml` 就是 checkout 根）；不给 → 拒绝
  `needs root: the checkout directory to build and stage from`，不再看
  `origin.session().cwd()`，也不退 `std::env::current_dir()`。
- `evolve stage` / `evolve swap` / `evolve status` / `evolve clean` 都把 `args` 传给
  `checkout_of(args)`；错误句保留各自的 `evolve <verb>: …` 前缀。
- `.agents/skills/evolve/SKILL.md`：`root` 写进参数表与四个示例（顺带把示例的
  `parts` 改成真正的数组形状 `["server","client","ui"]`）。
- `docs/notes/server-evolve.md`：说明 `root` 必填、不读 session cwd。
- `scripts/evolve_selftest.sh`：所有 evolve 调用加 `"root":"$win_root"`（`cygpath -m`）。

## 调用

```json
{"name": "evolve", "args": {"verb": "stage", "root": "C:/resource/gongga/.worktrees/x", "parts": ["client"]}}
```
