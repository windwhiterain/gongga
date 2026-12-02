# 2026-12-02 — ttft 的三段成本，以及哪一段是我们的

`tui` 会话 ttft 10–15 秒，用户问为什么。这一轮把它拆开量了一遍。

## 结论一：主因是服务商 prefill 速度，不是代理，不是 harness

`ttft/proxy` 做了同路径对照（同一份 ~3MB 请求，nonce 强制 cache miss，量到第一个 token）：

```
qianfan  走代理   5.73s
qianfan  直连     6.58s   ← 代理没慢，反而略快，跨度 4.86–12.11s 落在噪声里
deepseek 直连     2.84s
qianfan  1KB      1.11s / 1.49s（代理/直连）
```

**我原先拿「千帆走代理」对「deepseek 直连」，那是两个服务商，归因错了。** 出口 IP
两边都是 `182.147.104.226`（Chinanet），从没出境；TLS 建链 0.12–0.25s 与直连持平。

所以 67 万 token 的请求，qianfan 就是要 5–6 秒才吐第一个字，deepseek 2.8 秒。
这是端点的 prefill 速度，不是我们这层能改的。

与公开数据吻合：400–500K 上下文 P50 1.6s 是 DeepSeek 官方前端的数；4K 输入官方
TTFT 约 300ms。

## NO_PROXY 已扩（收益是可用性，不是延迟）

15 个国内主机逐个解析 A 记录 + GeoIP 确认后加入，也逐个验过不经代理直连得通：
`qianfan.baidubce.com`、`api.stepfun.com`、`dashscope.aliyuncs.com`、`open.bigmodel.cn`、
`ark.cn-beijing.volces.com`、`api.minimax.cn`、`api.kimi.com`、`api.longcat.chat` 等。
`opencode.ai`（Cloudflare US）故意保留走代理。详见 `.dev/proxy/README.md`。
需重启 server 生效。

## 结论二：传输层的写法，最优是「整条 + 声明长度 + 一次写」

同字节、不同写法（直连 qianfan，3 MB）：

```
一次写 + Content-Length   3.12 MB/s
一次写 + chunked          1.36 MB/s
611 片 + Content-Length   0.98 MB/s
611 片 + chunked          0.50 MB/s
```

所以流式分片（每行一片 / 每逗号一片）是纯损失：6 倍慢。**分片唯一的好处是读行与上传
重叠，而读行实测只有 23ms**，不值得。

`body.rs` 因此改为：`Transcript::load()` 一次查询读整个窗口 → 预分配 buffer →
`Body` 整条交给 reqwest → `Content-Length`，无 chunked。

## 结论三：一处没解释的回归

`transcript_open_ms`（组装 body）在改动后是 617–1202 ms，改动前 6–14 ms。逐个分量实测：

```
开一条只读连接            0.04–0.64 ms
2254 行逐行 SELECT         23 ms
聚合 SUM(LENGTH(content))  11 ms（TEXT）/ 4.9 ms（BLOB）
```

**都对不上。** 剩下最可能的解释是 SQLite WAL 在三个会话并发写时阻塞读者（checkpoint），
未验证。若重启后 `transcript_open_ms` 仍是大几百毫秒，从这里查。

## 已改的东西（未验证字节一致性）

- `transcript.rs`：`measured_bytes` → `load`，一次查询读全窗口并填充 `prefetched`；
  `read_one` 变成出队。
- `body.rs`：`assemble` 走一遍队列拼进预分配 buffer，返回 `Body`。
- `llm.rs`：`open()` await 组装；发送 `request.body(body.into_vec())`。

**没验证**：线上字节是否与改前逐字节相同。`same_bytes.sh` / `wire_shape.sh` 均因测试
home 需要 ssh 克隆 ship 而没跑通。

## 试过但没成的验证路子

- 空 home 启动 → 要 `git clone git@github.com:windwhiterain/gongga-ship.git`，ssh 无权限。
- `[ship] url` 指本地 checkout → 路径写错过两次；改写环境变量后仍未验证成功。
