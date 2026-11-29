# 2026-11-29 — 远程会话的每一次 `bash` 都被自己拒了

## 现象

bench 的 2B 有 20 多次工具调用，**每一次 `bash` 都是同一句错误**：

```
this session's directory "/home/whting/gongga-container-probe/rootfs-py36/f-sympy__sympy-12419"
is not on this machine, so this call has nowhere to start; state a `cwd` for it
```

而 `read` 正常（它走 skill，另一条路径）。所以整个 bench 里 agent 一次命令都没跑成，只能读文件。

## 根因

`crates/server/src/tools/exec.rs` 里，未指定 `cwd` 的调用取「会话自己的机器 + 目录」：

```rust
None if !ctx.cwd.as_os_str().is_empty() => (ctx.remote.clone(), ctx.cwd.clone(), true),
...
if remote == ctx.remote && !cwd.is_dir() {          // ← 这里
```

`cwd` 是**对端**的路径，`is_dir()` 问的是**本机**的文件系统——对端路径在本机当然不存在，于是
`remote == ctx.remote`（两个都是同一个 peer）对每个远程会话的每次调用都成立、`is_dir()` 都为假，
一律拒绝。

这个检查本来只想说「这个目录在本机却没有」，所以判据应是**这次启动是不是在本机**，而不是
「机器是不是和会话的一样」。

## 修法

```rust
if remote.is_none() && !cwd.is_dir() {
```

对端有没有那个目录，由对端在 channel 起来时自己说，本机不问。

## 判据（同一台 rig、同一份 roster、`sympy__sympy-12419`）

修之前 home-19349：20 次 `bash` 全是被拒，`patch bytes: 0`。
修之后 home-20298：`bash` 真的在容器里跑了，`python3` 3.6.15 + sympy 1.0.1.dev 的输出一条条回来
（`e.is_Identity: None`、`IdentityMatrix` 未定义、`find sympy -maxdepth 4` 的目录树……），
`elapsed_seconds 184.3`。

## 顺带

同一个 home 里模型自己把路径写坏过两次（`/home-20298/ship/...`、`C:\home-20298\...`），那是
模型把提示里的路径拼接错了，不是 harness 的解析问题。
