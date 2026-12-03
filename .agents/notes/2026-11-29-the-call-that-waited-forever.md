# 2026-11-29 — 那个跑了 200s+ 的 bash：我自己把自己锁死了

## 现象

bench 的 TUI 里一条 `bash` 的行时间一直涨到 200s+，但：

- rig 上 `machinectl list` 是 `No machines`，没有任何 nspawn/proot/容器进程；
- harness 的 `channels` 表是空的——channel 连登记都没登记；
- harness 进程 2 秒只用了 0.02s CPU（在等，不在算）；
- 数据库里 `tool_call` 行有、`call_memories` 的块也写进去了，但没有 `tool_timing`。

## 定位（四行 trace）

在「写调用行 / 登记块 / 记调用 / channel 起落」四处各打一行，跑一次：

```
TRACE call row written session=ctn/28131 tool=bash index=Some(8)
                                          ← 没有下一行
```

卡在 `attach_call_reasoning` → `register_call_memory` 里面。

## 根因

`register_call_memory` 结尾调 `self.enforce_limit(...)`，而 `enforce_limit` 要拿**同一把**
`Mutex<Connection>`；当时那把锁还在本函数手里（`tx.commit()` 之后 guard 并没有释放）：

```rust
let mut connection = connection.lock()...;     // 锁住了
let tx = connection.transaction()?;
...
tx.commit()?;                                   // 提交了，但 guard 还活着
let enforced = self.enforce_limit(...)?;        // 同一线程再锁一次 → 自己等自己
```

块是提交了的（所以 `call_memories` 有行），然后进程就静默地永远等下去——不报错、不退出、CPU 也不涨。

## 修法

把连接的作用域收在块里，提交完就放锁，再调 `enforce_limit`。

## 判据（同一台 rig，`sympy__sympy-12419`，mask 模式）

```
TRACE call row written → block registered → call recorded
TRACE channel starting → channel start returned ok=true     ← 四行都到了
```

而且这一轮真的撞过了上限并继续：

```
call blocks: 10（全是被遮住的）
memory_limit: cause=refusal  auto_masked=8  limit=10000 gen=1
memory_limit: cause=request  auto_masked=2               gen=2
usage: step=12 input=20023 cached=19997 ttft=302ms
```

`input=20023` 已经越过 `KVMASK_UNMASKED_CONTEXT=20000`，回合没有死——这正是恢复 call block 想要的结果。
