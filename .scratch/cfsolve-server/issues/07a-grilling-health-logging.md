# 可观测性：health、日志、脱敏、请求 id

Type: grilling
Status: resolved
Blocked by: 04a

## Question

08 实现时就要知道的东西：`/health` 的形状、结构化日志的字段、`X-Request-Id` 怎么透传、代理凭据
怎么脱敏。等到上线前再定会让 08 改两遍，所以这张票在 08 **之前**解。指标、告警、调试产物策略在
[07b](07b-grilling-metrics-alerts-artifacts.md)。

要定下来：

1. **存活/就绪**：`GET /health` 只回进程活着（`{"status":"ok"}`，恒 200）；`GET /ready` 就绪 200 /
   未就绪 503，body `{ready, profiles_loaded, queue_depth, inflight}`（04a 已定形状与状态码，**不要重开**）。
   两者都不鉴权、**都不做 canary**——liveness 会被 CF 拖死；canary 是离线/定时任务（06a）。
   这里只需定：`queue_depth`/`inflight` 的精确定义（已写在 endpoints.md §4）要不要加 07b 的
   `cancelled_inflight`。
2. **日志**：结构化 JSON 还是行文本？每次 solve 一行摘要：`request_id` / `kind`（turnstile|clearance|
   from_response）/ `profile` / `proxy_host`（脱敏）/ `status` / `duration_ms` / `attempts` / `code`。
   **代理凭据绝不能进日志**——tokenfive 与 FlareSolverr 都把请求体里的凭据原样打出来，别学。
   脱敏规则：`scheme://host:port`，丢掉 `user:pass@`。
3. **请求 id**：`X-Request-Id` 透传（调用方给了就用，没给就生成 UUID），进日志也回响应头，
   以便调用方日志能对上服务日志。
4. **取消尾巴的可观测性**：02 已定 `deep_stack` 是分离 OS 线程，超时返回后反混淆还会跑 ≤ 3 s、
   占 ~225 MiB。`inflight` 指标是否包含这些尾巴？建议加 `cancelled_inflight` 单独计数（07b 定指标名，
   这里只定「要能分开看」）。

## Answer

用户 2026-11-30 一轮四问定案。08 实现时按此做（`src/server/` 的 logging 中间件与 `proxy.rs`）。

1. **health / ready**：`GET /health` 恒 200 `{"status":"ok"}`；`GET /ready` 就绪 200 / 未就绪 503，
   body `{ready, profiles_loaded, queue_depth, inflight}`（04a 已定）。两者不鉴权、不做 canary。
   `queue_depth` = 在等槽位的请求数（不含在飞）；`inflight` = 持有槽位正在 solve 的数（**不含**超时后的取消尾巴，
   那是 07b 的 `cancelled_inflight`）。
2. **日志 = 结构化 JSON**：`tracing` + `tracing-subscriber` 的 JSON fmt，每行一个对象。固定字段：
   `timestamp` / `level` / `request_id` / `kind`（`turnstile`|`clearance`|`from_response`）/ `profile` /
   `proxy_host`（已脱敏）/ `status` / `duration_ms` / `queue_wait_ms` / `attempts` / `code` / `error_chain`。
   不设 `LOG_FORMAT` 开关。
3. **每 stage 一行**：`Observe::stage(Stage)` 回调里打一行 INFO（字段 `request_id` + `stage`），
   外加结束时一行摘要（全部固定字段 + 结果码）；失败时再一行 WARN/ERROR 带 `error_chain`（脱敏后的库错误链）。
   每次 solve 约 5–10 行，量大但 stage 顺序是排「卡在哪」的第一手证据。库不暴露 stage 间隔耗时，所以不打。
4. **凭据脱敏 = 统一 pure function**：`redact_proxy(&str) -> String` 去掉 `user:pass@`、保留 `scheme://host:port`；
   在 `proxy.rs` 解析处**只调用一次**，之后日志 / 响应的 `proxy_host` / `error.details` 全部只用它出来的值；
   **原始 proxy 字符串绝不进任何日志宏**。单测覆盖 http/https/socks5/socks5h + 空/怪异输入。
   另：turnstile token、`cf_clearance` 的值、页面 HTML 也不进日志（与 04b §1 的 message 规则一致）。
5. **`X-Request-Id`**：调用方传了就透传——校验可打印 ASCII 且 ≤ 128 字符，不合规就换成生成的；没传就生成
   16 字节 hex。进日志字段 `request_id`，也回响应头（成功与失败都回）。
