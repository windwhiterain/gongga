# markdown 引用块的裸 `>` 行：`>` 原样打印，没有并进 │ 栏

Session: `markdown render reference`

## 用户问

markdown 渲染里的引用块（reference block）空行，`>` 被原样保留，没有合进 `│` 栏。

## 根因

`crates/client/src/document.rs` 的 `block()` 只认 `text.strip_prefix("> ")`（`>` 加空格）。
`parse()` 先对每行 `trim_end()`，所以引用块里的空行 `>` 到了 `block` 时已经没有尾随空格，
匹配不上，掉到末尾的 `inline(text)`，`>` 当普通文字画出来：

````text
[│ first]
[>]        <- 空行，原样
[│ after]
````

同一个前提还漏掉紧写的 `>`（`>text`、`>> nested`）：它们也匹配不上 `"> "`，整行当普通文字。
`>` 是引用块的 mark，不是正文；一个引用块被它的空行切断、第二个 `>` 又成为文字，才算错。

## 修

`block()` 在行首剥掉连续的 `>`，每个 mark 后面的一个可选空格一并吃掉，按层数各输出一个
`│ ` marker，剩下的词照常 `inline()`。不变式写进 `block` 的 rustdoc：

- 每条引用行都以竖线开头，一层的 `>` 一条线；
- 裸 `>` 是引用块的空行——一条竖线，没有词，不是打在块中间的一个 `>`；
- mark 后的可选空格不属于正文。

## 验证（worktree，`crates/client/examples/render_probe.rs` 临时探针，未提交）

输入：

````text
> first
>
> after
>
> > nested
>> tight
>tight
plain > sign

```
> kept
>
```

- item
  > deep
````

修前：`[│ first] [>] [│ after] [>] [>> nested] [>> tight] [>tight] …`
修后：

````text
[│ first]
[│]
[│ after]
[│]
[│ │ nested]
[│ │ tight]
[│ tight]
[plain > sign]
[]
[```]
[> kept]
[>]
[```]
[]
[• item]
[  │ deep]
````

代码围栏里的 `>` 不变（围栏在 `block()` 之前处理），列表缩进的引用是 `step` + `│`。

## gates（worktree，`fix/markdown-quote-blank-line`）

- `cargo build`：0
- `cargo build -p gongga-server`：0（server 不依赖 client，mtime 比较需要它重新链接）
- `cargo fmt --check`：0
- `comments-check --config comments-check.toml`：0
- `test-layout-check --config test-layout.toml`：0（13 packages，0 violations）
- `cargo test -p gongga-client`：0
- `bash scripts/git_check.sh`：0
- `bash scripts/submodule_clean_check.sh`：0
- `bash scripts/skill_contract.sh`：0（14 skills）
- `bash scripts/python_check.sh`：0（4 projects；Git Bash 需要 `PATH=/usr/bin:$PATH`，否则
  命中 Windows 的 `find` / `sort`，`-print0`/`-z` 报错）
- `bash scripts/server_dry_run_selftest.sh`：0 `PASS · server-dry-run · 9522d9fd`
- `bash scripts/migrate_chain_check.sh`：0（VERSION 未动）
- `handoff_selftest`：未动 schema/handoff，不跑
- `ship.sh --check`：未动内容仓，不跑
