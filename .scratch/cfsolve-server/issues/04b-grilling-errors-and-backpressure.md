# API 契约（二）：错误码、背压、鉴权、重试边界

Type: grilling
Status: open
Blocked by: 01, 02

## Question

把 API 的**语义**钉死：出错时报什么、排队时怎么答、谁能调、重试到哪一步为止。与
[04a](04a-grilling-endpoint-shape.md) 配套，共同产出 `docs/api/API.md` + `openapi.yaml`。

已经定调的（不要重开）：

- HTTP 状态码 + `{"error":{"code":…,"message":…,"retryable":…}}`
- `proxy` **必填**（直连要显式哨兵）；服务不设默认代理
- 有界并发 + 排队，**同一副本内**同 proxy 串行（多副本一致性路由是部署形态问题，不在承诺内）
- 内部重试：**进入提交 clearance form 之前**的 `Network` / `Rejected` 重试 1 次（带抖动）；
  进入 `Stage::Clearance` 后 `Network` 不重试，直接回 `retryable: false`
- 不缓存 clearance

01 已给出的错误码底稿（`../research/01-clear-fetched-inputs.md` §Q6，7 变体 → 6 code，**直接采纳或改名，
别重新推导**）：

| 库错误 | 建议 `code` | `retryable` | 备注 |
| --- | --- | --- | --- |
| `Config` | `invalid_request` / `invalid_profile` | `false` | 4xx |
| `Blocked{status}` + `NotChallenged` | `not_a_challenge_page`（带 `upstream_status`） | `false` | **合并**：CF 改版导致 parse 失败也落这里 |
| `Challenged{status}` | `challenge_page_not_cleared` | **`false`** | 「可重试」的含义是换端点（去 from-response），不是重发同一请求 |
| `Rejected{stage}` | `cloudflare_rejected` + `stage` | `true` | `stage=clearance` 时重试价值最低 |
| `Network` | `upstream_unreachable` | `true` | 但进入 `Stage::Clearance` 后见下 |
| `Unsupported` | `unsupported_challenge` | `false` | 新构建；可观测信号 |
| `Sink` | `internal_storage_error` | `false` | 服务自身故障 → 5xx |

要定下来的（建议逐条给结论，不要留白）：

1. **`proxy` 的表示与缺省**：04a 已定必填；这里定**缺省/非法时的报错**——`400` + `code: proxy_required`。
   服务启动时清空 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` env（wreq 在 `proxy = None` 时会继承它们，
   `vendor/wreq/src/client.rs:484`，`cf_clearance` 绑 IP，隐藏代理会让交回的 cookie 静默失效）。
   随机代理网关（同一 host:port、每连接换 IP）在串行键下会被串行化——这是预期行为，文档注明。
2. **`profile` 的表示**：名字枚举 vs 文件路径；未知名字 → `400` + `code: unknown_profile`，响应里列出
   可用名字。
2a. **重试边界与副作用**（幂等性）：
   - 服务内部重试**只覆盖 `submit_form` 之前的阶段**；进入 `Stage::Clearance` 后的 `Network` 不重试，
     回 `retryable: false` + `code: clearance_submit_unknown`。
   - 库侧需要把 `Stage` 暴露在 `Network` 错误上（现在 `Network(anyhow::Error)` 不带 stage，`Rejected` 带）
     ——这是对 cfsolve lib 的一个小改动，记在 08 的范围里。
   - 契约写明：`/clearance/from-response` 的输入（429 页）**有时效且不可重发**，收到任何错误都应重新发起
     原始 POST 拿新的 429，而不是重发同一页。
   - `attempts` 字段要如实。
2b. **鉴权**：`Authorization: Bearer <env CFSOLVE_SERVER_TOKEN>`；未配置则不鉴权并打启动警告；配置后缺失/
   错误 → `401` + `code: unauthorized`。理由：服务是一个能把任意流量从本机 IP 发出去的 open relay
   （proxy 由调用方传），即便内网也该有最小鉴权。
3. **`maxTimeout` 超时后返回什么**：`504` + `code: solve_timeout` + `retryable: true`（但见 2a 的边界：
   若超时发生在 `Stage::Clearance`，按 `clearance_submit_unknown` 处理，不 retryable）。
4. **队列满**：立即 `429` + `code: queue_full` + `retryable: true` + `Retry-After: <估计秒>`；
   已入队但排队超 30 s（02 已定默认）→ `503` + `code: queue_timeout` + `retryable: true`。
   **同一副本内**同 proxy 串行。
5. **同 proxy 串行的可观测性**：排队中的请求，响应头 `X-Queue-Position` / `X-Queue-Wait-Ms` 要不要给？
   建议给（调用方知道自己在等同一出口的前一发）。
6. **`Error` 与 `Stage` 都是 `#[non_exhaustive]`**：服务端映射表必须留 default 分支 → `500` +
   `code: internal_error`，并打日志。
7. **版本号**：`version` = 本 crate 版本（`Cargo.toml` 0.1.0）；另给 `cfsolve_version` 与 `cf_build`
   （solve 时观测到的 api.js build）。后者是排「profile 过期」的关键字段。
8. **`Error::Sink` 的来源**：服务默认 `sink = None`（02 已定），`Sink` 变体理论上不会出现；映射仍要留，
   归 `internal_error` 并打日志。

## Answer

<!-- 解决后追加：错误码表、背压语义、鉴权、重试边界的最终结论 -->
