# 可观测性：指标、告警口径、调试产物策略

Type: grilling
Status: resolved
Blocked by: 07a, 08

## Question

上线前要定的：Prometheus 指标集、`Unsupported` 怎么告警才不误报、调试产物按需怎么开。
07a 已定 health / 日志 / 脱敏 / 请求 id；08 已定服务的实际结构。

要定下来：

1. **指标**：要不要 Prometheus `/metrics`，端口与 API 端口分开（FlareSolverr 的做法）还是同一个。
   至少：`solve_total{kind,outcome}`、`solve_duration_seconds`（histogram）、`queue_depth`、
   `inflight`、`cancelled_inflight`、`retry_total{reason}`、`error_total{code}`。
   `outcome` 用 `Error` 变体名还是 04b 的 `code`——定稿后对齐即可。
2. **`Unsupported` 告警口径**：`Unsupported` 在 `classify` 里是**兜底**（`src/error.rs:71`），「CF 换 build」
   「页面无 widget」「form 非 urlencoded」全落进去，按总数告警必误报。做法：服务端把 `Unsupported`
   的 message 哈希成 `reason` 标签（`unsupported_reason{reason="sha256:…"}`），**只对「新出现的 reason」
   告警**。触发源是 06a 的 canary，不是请求路径。
3. **调试产物**：02 已定默认 `sink = None`（完全安全，省 7.6 MiB/次，`Discard` 永不失败所以还**减少**
   一种失败模式 `Error::Sink`）。这里只定**按需开启**的触发方式与保留策略。
   - 排除「全开落盘」（引入 `Error::Sink`）与「打包进 HTTP 响应」（单文件 `response.bin` 就 2 MiB，
     与「不透传 9 MB」矛盾）。
   - 候选：请求带 `debug: true` 时落盘到可配置目录，环形保留最近 N 次；或只在失败时保留。
4. **告警二分**：profile 过期（`Unsupported`，运维事件）与代理 IP 被封（`not_a_challenge_page`
   + 源站 5xx，调用方事件）要能分开报，否则两边都以为是对方的问题。

## Answer

用户 2026-11-30 一轮四问定案。08/09 之后由一张新实现票落地（指标与产物都不是 08 的验收项）。

### 1. 指标端点

`GET /metrics`，**与 API 同端口**，Prometheus 文本 exposition 格式，**不鉴权**（与 `/health`、`/ready` 一致：
抓取器带不了 token）。**不引入 prometheus crate**——十来个指标手写 exposition 比拉一个依赖便宜，
且只要一个 `format!` 就能对。不另开 `METRICS_PORT`：一个容器一个端口。

### 2. 指标集

| 指标 | 类型 | 标签 | 说明 |
| --- | --- | --- | --- |
| `solve_total` | counter | `kind`（turnstile/clearance/from_response）、`outcome`（ok/error） | 每次 solve 一次 |
| `solve_duration_seconds` | histogram | `kind` | 桶按 8–12 s 实测取 `[1,2,4,8,16,32,64,128,180]` |
| `queue_depth` | gauge | — | 在等槽位的请求数（与 `/ready` 同源） |
| `inflight` | gauge | — | 持有槽位正在 solve 的数 |
| `cancelled_inflight` | gauge | — | 已超时但反混淆尾巴还在跑的数（02 的「取消尾巴」，与 `inflight` 分开看） |
| `retry_total` | counter | `reason`（upstream_unreachable/cloudflare_rejected） | 内部重试次数 |
| `error_total` | counter | `code`（`ErrorCode` 的 snake_case 值） | 与契约码表一一对应 |
| `upstream_build_info` | gauge（恒 1） | `build` | 本副本最近观测到的 api.js build（`cf_build`），变了就看得到 |
| `solve_batch_failures_total` | counter | — | 同一轮内多请求**同一毫秒**一起 `upstream_unreachable` 的次数（06a curve 实测的同步抖动） |

`queue_depth` / `inflight` / `cancelled_inflight` 从同一处原子量取，`/ready` 的 body 也读它们，不重复实现。

### 3. 告警口径（双路）

- **被动**：`unsupported_challenge` 的 `message` 取前 80 字符的 sha256 作指纹，以
  `unsupported_reason{reason="sha256:…"}` 计数；**只对「新出现的 reason」告警**，不对总量告警
  （04b 已指出总量必然误报：CF 改版会让 `not_a_challenge_page` 的 `Ok(None)` 分支同样上升）。
- **主动**：06a 的 `acceptance_harness canary`（widget + challenge page 两条）定时跑，失败即告警。
  它比被动计数早发现，因为它不等真实流量。
- **二分**：`unsupported_challenge` = profile 过期 / CF 改版（**运维事件**）；`not_a_challenge_page`
  带源站 5xx = 代理 IP 被封（**调用方事件**）。两者的告警要发给不同的人。
- 09 落地后 `unsupported_challenge` 的「分析失败但 build 未变」子类已归 `internal_error`，
  所以这个 reason 指纹只覆盖真正的「build 变了」。

### 4. 调试产物

- 默认 `sink = None`，不落盘（08 已如此）。
- **新增请求字段 `debug: true`**（三个 POST 都收，可选，默认 false）：只对**这一次请求**落盘到
  `DEBUG_ARTIFACTS_DIR/<request_id>/`。
- `DEBUG_ARTIFACTS_KEEP`（env，默认 20）：环形保留最近 N 次，超过自动删最旧的；磁盘上限粗算
  20 × 8 MB = 160 MB。
- `DEBUG_ARTIFACTS_DIR` 未设时 `debug: true` → `400 invalid_request`（`details.field: "debug"`），
  不静默忽略。
- **排除**：不经 HTTP 响应体打包返回（单文件 `response.bin` 就 2 MiB，与「不透传 9 MB」矛盾）；
  不设「全开落盘」模式（引入 `Error::Sink` 失败模式）。
- 契约要补：`docs/api/API.md` 的公共输入字段表加 `debug`，`docs/api/endpoints.md` 同步；
  `docs/deploy.md` 的 env 表加 `DEBUG_ARTIFACTS_KEEP`。

### 附带（06a 实测回填）

- 内存不回落：串行 5 发后驻留 474 MiB、4 并发峰值 976 MiB → `inflight` 会归零但 RSS 不会，
  所以 `inflight` 不能当作「内存占用」的代理指标，两者都要有。
- 4 并发下连接抖动是同步的（同一毫秒一起断）→ 这就是 `solve_batch_failures_total` 的存在理由；
  告警阈值要按「轮」算，不按「次」。
