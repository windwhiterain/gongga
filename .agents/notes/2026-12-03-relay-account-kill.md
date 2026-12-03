# 2026-12-03 — relay 在账户路径收到 `kill` 会自杀（exit:null 僵尸 channel）

任务来源：三个 channel 证据目录（19:44–19:49，`cmd` 是 `bash --norc --noprofile`，
`in` 恰好 `kill\n`，`relay.log` = `gongga-relay: 拒绝访问。 (os error 5)`，
`status` 停在 `exit:null`）。**证据目录已被 sweep 清掉**，复现要自己造。

## 结论先行（全部真进程实测，无一条凭记忆）

死因**不是**"账户 child 的 handle 缺 `PROCESS_TERMINATE`"——那是第一印象，实测推翻：

1. `kill` 分支先 `close_stdin()`。非交互 bash（`--norc --noprofile`）从 stdin 读命令，
   EOF 即自行退出（exit 0），只要几微秒。
2. 随后的 `TerminateProcess(handle)` 打在一个**已经结束**的进程上 → 返回 0，
   GetLastError=5。**"拒绝访问"在这里的意思是"已经死了"**——
   `TerminateProcess` 文档 Remarks 末句原文：*"After a process has terminated, calls to
   TerminateProcess with open handles to the process fails with ERROR_ACCESS_DENIED (5)"*。
   探针复现：`waited_for_own_exit=signaled, own_exit_code=0, terminate_after_exit=err=5`。
3. `drain` 的 `child.kill()?` 把 err5 一直打穿 `run()` → relay 退出码 1 →
   `status` 永远 `exit:null` → `del_channel`/`stop_every` 白等 20 秒 deadline。
4. "只有账户路径才这样"是**假象**：std 的 `Child::kill`（plain 路径）恰好在 1.100.1
   源码里做了同一个 guard（err5 后再 try_wait，已结束就不报错），所以 plain 路径
   从不出这个错；手写的 `exec::Child::kill` 没有 guard，就成了账户专属事故。
   同样的 EOF 竞争在 plain 路径同样存在（探针：`terminate=err=5, wait0=signaled,
   exit_code=0`），只是 std 把它吞了。

## 探针事实（handle 到底有什么权限）

| 事实 | 值 |
| --- | --- |
| `CreateProcessWithLogonW` 返回的 hProcess | 有 `TERMINATE`、有 `SET_QUOTA`（DuplicateHandle 缩权法测得），对 live 的 MSYS2 bash 也能 terminate 成功 |
| cmd 子进程的进程 DACL | `账户:F`、`SY:F`、**调用者 logon 会话 SID `S-1-5-0-x`: `0x121411`**（TERMINATE\|VM_READ\|QUERY\|QUERY_LIMITED\|READ_CONTROL\|SYNCHRONIZE）——没有 SET_QUOTA |
| MSYS2 bash 子进程的 DACL | 启动 30ms 内被 cygwin 改写成只剩 `账户:F / BA:F / SY:F`，logon 会话 ACE 被剥掉 |
| relay(17124) `OpenProcess(SET_QUOTA|TERMINATE)` | 对 cmd、对 bash 都是 err=5 |
| relay(17124) `OpenProcess(TERMINATE)` | 对 cmd ok（logon ACE），对 bash err=5（ACE 被剥） |
| `AssignProcessToJobObject(job, 返回的 handle)` | bash、cmd 都 ok（handle 权限在创建时定死，不看当前 DACL） |
| `TerminateJobObject` 杀账户成员 | ok，成员 exit=1 |
| seclogon 的 job 继承 | **不继承**（调用者先入 job，再 CreateProcessWithLogonW，ActiveProcesses 不变 1） |

推论：旧代码 `chair.assign(pid)`（`OpenProcess(SET_QUOTA|TERMINATE, pid)`）对账户
child **从来都是静默失败**——"Armed so kill takes what the program started" 这条
invariant 在账户路径从未成立过。修法：用 spawn 已经拿到的 handle 入 job。

## 修了什么

- `exec.rs Child::kill`：先 try_wait，已结束即 Ok；terminate 被拒且错误是 5 时再读一次，
  已结束也 Ok——与 std 同形。
- `relay.rs drain` 的 kill 分支：失败改为 `eprintln` 进 relay.log 并**继续循环**，
  不再 `?` 打穿 run。剩余竞争窗口（bash 正在死、handle 还没 signaled）只留一行日志，
  循环下一轮写出真实 exit。
- `relay.rs run()` 的 chair：`assign(pid)` → `assign_handle(child.handle())`，
  两条路径同一条入 job 的路；`job.rs` 加 `assign_handle`（borrow，不 close）。
- `Child` 实现 `AsRawHandle`，`Program::handle()` 两种 Wait 同一形状。

## 验证

- `scripts/relay_account_kill_selftest.sh`（新，L3，真 relay + 真 `kill\n`，自带收尾）：
  账户模式 5 连 PASS、`GONGGA_EXEC_USER=`（plain）模式 2 连 PASS。三个场景：
  EOF 竞争 kill、不读 stdin 的 kill（exit==1）、relay 自死带走账户 child（arming）。
- 结果数据：`.dev/verify/6edf15101320-relay-account-kill.json`。

## 顺带发现（不归本分支管，报告给 parent）

- `~/.gongga/exec/password` 的 ACL 实际是 `gongga-agent:(I)(RX,W)`——继承来的，
  **账户读得到密码文件**。`2026-12-03-restricted-agent-account.md` 说"agent 读不到"
  与现实不符（可能 `.gongga` 那次 `/inheritance:r` 没真关掉继承，或者 password 文件
  是之后在别的目录里建的）。要堵需要对该文件单独立 DACL。
- 本机 live home 的 `[exec]` 机制下，每条 channel 的 bash 一旦 relay 因任何原因死亡，
  修复前是"僵尸 status + bash 靠 EOF 自杀"；修复后 status 必有 exit。
- `scripts/channel_selftest.sh` 在 main（≥`a6ac57a3`，2026-12-01 "session config:
  remove flat setting aliases"）就红了：`set_session is missing required argument(s):
  config`，committed 脚本还在用旧的扁平参数。与本分支无关，谁改的 schema 谁补脚本。
