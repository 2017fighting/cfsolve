# 单次 solve 的资源画像与取消安全性：并发上限该定多少？

Type: research
Status: resolved
Blocked by:

## Question

服务要定「有界并发 + 排队」的具体数字和超时语义。需要的不是猜，是量级：

1. 单次 solve 的**耗时**分布：widget 与 challenge page 各多少秒？（`docs/usability-test-2026-11-30.md`
   有实测：widget 8.07/8.13/8.66 s，challenge 11.68/11.37/11.35 s，但那是单发、直连。）
2. 单次 solve 的**峰值内存**与 CPU 时间：反混淆 + VM 解释器在 600 KB JS 上跑，量级是多少？
   代码里有没有可参照的分配热点（`src/deobfuscate/`、`src/vm/`、`src/js/`）？
3. **固定超时**在哪：`src/http/client.rs:116` 附近的每次 HTTP 请求超时是多少？它对
   `maxTimeout` 语义意味着什么？
4. **调试产物**：每次 solve 写出 ~9 MB（`Sink`）。全部关掉（`options.sink = None`）之后，
   求解路径还依赖产物吗？关掉省多少 IO/磁盘？
5. **取消安全性**：cfsolve 没有取消 API。用 `tokio::time::timeout` 丢弃 future 会留下什么
   ——连接、`TcpStream`、DNS 解析、`Arc` 引用、文件句柄？有没有比直接 drop 更干净的做法
   （比如超时后进程内仍有 socket 泄漏，需要进程级隔离）？
6. 结论要能直接填进这几个数：`MAX_CONCURRENCY` 默认值、单次 solve 默认超时、队列上限、
   每副本建议 CPU/内存 request-limit。

## Answer

完整调查（逐条证据、`/usr/bin/time -v` 原样输出、复现命令）：
[`../research/02-solve-resource-profile.md`](../research/02-solve-resource-profile.md)

**gist**：单次 solve 实测峰值 RSS **243 MiB**（challenge 路径）/ **189 MiB**（widget），基线进程 18.5 MiB，
即每并发 solve 增量 170–225 MiB；CPU 2.9–3.3 s / 次、平均 0.25–0.37 核、反混淆突发 1.19 核；
墙上时间 7.5–12 s 里 70–75% 是网络与 profile pacing，**瓶颈是内存不是 CPU**。

- 背压：`MAX_CONCURRENCY` 默认 **4**，队列 **32** + 排队等待超时 30 s（4 并发 ≈ 21–30 次/min）。
- 超时：默认 **60 000 ms**，clamp 35 000–180 000。cfsolve **没有**总超时，唯一固定值是
  `src/http/client.rs:116` 的**每请求 30 s**（wreq 语义：连接开始到响应体读完），
  所以 `maxTimeout` 必须由服务自己施加，且低于 35 s 等于砍合法请求。
- 资源：每副本 CPU request 1 / limit 4，内存 request 1 Gi / limit 2 Gi。
- 调试产物：**7.6 MiB / 41 文件每次 solve**（widget 6.1 MiB / 24）；`Sink` 只有写没有读
  （`src/session/sink.rs:9-14`），`options.sink = None` 走 `Discard`（`src/solver.rs:155`），
  求解路径**完全不依赖产物**，关掉只省 IO 不省内存。
- 取消：没有 socket / fd / `Arc` 泄漏（client 每次 solve 新建，`src/solver.rs:181`；
  pool 的 idle 任务持 `Weak`，`vendor/wreq/src/client/layer/client/pool.rs:383-416`），
  但 `deep_stack` 起的是**分离的普通 OS 线程**（`src/deep_stack.rs:13-26`），drop future 后仍会把
  反混淆跑完 —— 取消尾巴最多再占 ~225 MiB + 1 核 1–3 s，外加两处不可 abort 的 `spawn_blocking`
  （`src/session/interaction.rs:145`、`src/session/probes.rs:274`）。
  结论：**进程隔离不是 fd 卫生所必需**，但要么把这尾巴算进内存 limit（推荐，1.3× 系数），
  要么改用一 solve 一子进程才能真正硬性回收。
