# 可观测性：指标、告警口径、调试产物策略

Type: grilling
Status: open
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

<!-- 解决后追加 -->
