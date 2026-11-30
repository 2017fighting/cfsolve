# 可观测性：health、日志、脱敏、请求 id

Type: grilling
Status: open
Blocked by: 04a

## Question

08 实现时就要知道的东西：`/health` 的形状、结构化日志的字段、`X-Request-Id` 怎么透传、代理凭据
怎么脱敏。等到上线前再定会让 08 改两遍，所以这张票在 08 **之前**解。指标、告警、调试产物策略在
[07b](07b-grilling-metrics-alerts-artifacts.md)。

要定下来：

1. **存活/就绪**：`GET /health` 只回进程活着（`{"status":"ok"}`），还是也反映队列深度？
   要不要分开 `/health`（liveness）与 `/ready`（readiness）？**`/ready` 不做 canary**——liveness
   会被 CF 拖死；canary 是离线/定时任务（06a）。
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

<!-- 解决后追加 -->
