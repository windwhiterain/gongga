# 2026-12-04 — relay 以账户身份跑（logon 上移一层）

目的：把「账户」从「relay 替每个程序调 seclogon」改成「server 用 seclogon 起 relay 本身」，
账户于是成为 **relay 自己的身份**，channel 程序是普通 `std::process::Command` 的子进程。
SPEC 第二条已按此落字（main 196e47aa）："the server starts the relay as that account, and
the relay starts the program as itself with the streams, environment and directory it
was given; what that program starts inherits the account."；第三条"logon 失败即渠道失败"
在新架构下语义不变（seclogon 失败的是 server 这跳）。

## 为什么非改不可：1023 悬崖（真进程实测，2026-12-03/04）

- `CreateProcessWithLogonW` 的**命令行上限 1023 字符**：payload 931 + 调用自身的常数 92
  = 1023 能起；1024 回 `ERROR_INVALID_PARAMETER`（"参数错误"）。普通 `CreateProcessW`
  是 32767。
- pcg session 一条 1023 字符的 `powershell -Command` 被拒——这就是旧形状（relay 替程序
  logon）的天花板：程序命令行由 logon 调用携带。
- 顺带证实：MSYS bash 会抹掉自己 PEB 里的 CommandLine（WMI 读 gongga-agent 的原生 exe
  能读到完整命令行，读 MSYS bash 是 NULL）；要量命令行长度得用原生程序。

## 改动（branch `feature/relay-as-account`）

1. **server 侧**（`tools/account.rs` 新）：读 `[exec] password_file`，`CreateProcessWithLogonW`
   起 relay——命令行 ~100 字符（程序路径 + `--relay <dir> --protocol 2 --build <id>`），
   `lpApplicationName` 单独传；STARTUPINFO 给 relay.log 写句柄（stdout/stderr 同一个）+
   `\\.\NUL` 读句柄做 stdin，全部 `SetHandleInformation(INHERIT)`；`CREATE_NO_WINDOW` +
   `CREATE_UNICODE_ENVIRONMENT`；env 块 = **server 自己的环境**（UTF-16 `NAME=VALUE\0…\0\0`，
  `lpEnvironment=NULL` 会让 USERPROFILE 变 `C:\Users\Default`，实测过）。密码只走
   server→seclogon 一跳，`GONGGA_EXEC_USER` / `GONGGA_EXEC_PASSWORD_FILE` 两个变量整个删除。
2. **relay 侧**：`Wait::Account` 合并进 `Wait::Plain`，`exec.rs` 整个删除；程序由
   `std::process::Command` 起（32767 上限）；`status` 改**原地写**（改名需要删除权，
   账户没有；撕裂读解析不出 JSON，服务端 `from_slice(...).ok()` 当没有、下轮再读，自愈）。
3. **arm 走句柄**（`tools/job.rs arm_handle`）：账户进程不能被本用户按 pid `OpenProcess`
   （seclogon 子进程给调用者 logon 会话的 ACE 只有 terminate/read/query/synchronize，无
   `SET_QUOTA`），所以 join 到 kill-on-close 注册表用的是 logon 递回的 hProcess。
   relay 自己的 chair job 依旧按 std Child 的原生句柄 arm，语义不变。
4. **环境流**：server env →（seclogon env 块）→ relay 自己的 env →（relay 照旧合并
   `Words.env`）→ child，与今天等价。
5. **非 Windows**：`[exec]` 按名字拒绝（"an account is a Windows logon…"）——不再沉默
   忽略（旧 unix stub 是静默 plain）。
6. 收养/看门不变：`relay_pid`/`relay_started_at` 由 launch 直接落表；protocol 不动
  （cmd/status 形状没变，`PROTOCOL=2`）。

## 踩到的坑（记下来给下一个自己）

- **`Held::Logon` 的 ended() 写错一档**：`Some(try_wait().ok()?)` 把 `Ok(None)`（还在跑）
  翻译成 `Some(None)`（已结束无码）——编译器当时建议的"wrap in Some"恰好把语义翻过来。
  症状：每个账户渠道 25ms 即被判死、答"the relay ended without a word"，relay 其实活着，
  目录被失败路径删掉。修法：`match try_wait() { Ok(Some(code)) => Some(Some(code)), _ => None }`。
- **服务端自带 supervisor**（`supervise.rs`）：杀 supervised 子进程 = crash，父进程会
  **复活**它；干净关停走 `cancel`（exit 0 → `Next::Leave`）。selftest 的 phase-1 关停从
  taskkill 改成 cli `cancel`；cleanup 杀进程树用「镜像名 + home 路径」定向查询，`//T`。
- **wait 超时的应答按设计就是空窗口**（留给下次读）：selftest 场景 2 要在读超时后再
  `wait:0` 读一次才拿得到输出。
- **WMI 读账户进程**：CommandLine 可读（原生 exe），进程 owner 用
  `Invoke-CimMethod -MethodName GetOwner`（非管理员可行，实测
  `YANYANGTHESELEC\gongga-agent`）。

## 验证（真服务端 + 真账户，2026-12-04）

- 新 L3：`scripts/relay_account_selftest.sh`（进程生命周期类；旧
  `relay_account_kill_selftest.sh` 删除——其三场景被吸收：eof-race → 场景 3、terminate →
  场景 3、relay 之死 → 场景 5）。临时 home 在 worktree `.dev/` 下，密码**拷贝进临时 home**
  （真实文件只在拷贝时读一次，内容不落任何输出）；`[exec]` 追加到内容 checkout 自己的
  `config/config.toml`（与真实 home 的 local 改法同路径）；ship 内容优先取本地 checkout
  （`GONGGA_SHIP_URL`），`.git` 可能是 submodule 的**文件**，判断要 `-d || -f`。
  场景：1) whoami == gongga-agent（程序=relay 同账户，端到端）；2) **>1023 的
  `powershell -Command`（~2000 字符）起且答，命令行长度量自真实进程（WMI）**；
  3) eof-race + ping 两种 kill，relay 活着写真实 exit；4) status 原地写（文件完整、
  无 `status.writing`）；5) 杀 relay（按 WMI 定位 pid）→ chair job 收割程序，
  relay owner 实测为 gongga-agent。
  结果：`PASS · 34s · 0 failures · ae67bff4b2d3`，连跑两轮 0 failures（exit=0）。
- `scripts/channel_selftest.sh`（plain 路径）：27 ok / 1 FAIL——即任务预告的存量红
  "one-shot output 尾部的控制台转义"（实测 out=`done\n` + `\x1b[H\x1b[2J\x1b[3J`，
  exit=3 本身是对的）；另一条预告红（场景 7 get_messages 半截改名）本轮未出现。
  两条都与账户无关，未动。
- 结果数据：`.dev/verify/ae67bff4-relay-as-account.json`。

## 生效条件

跑着的服务端是旧二进制的话要重启才生效（它才认识新的 seclogon 路径）；home 的
`[exec]` 配置不变（user + password_file），acl 也不必动。
