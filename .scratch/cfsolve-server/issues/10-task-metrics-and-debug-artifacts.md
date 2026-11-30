# 落地 07b：/metrics 端点与按请求 debug 产物

Type: task
Status: claimed
Blocked by: 09

## Question

07b 定下了两件 08 没做的事。它们都动 `src/server/`，所以排在 09 之后（避免同文件并行冲突）。

### 1. `GET /metrics`（手写 Prometheus exposition）

九个指标，全部从进程内原子量取，**不引入 prometheus crate**（十来个指标手写 `format!` 比拉依赖便宜）：

| 指标 | 类型 | 标签 |
| --- | --- | --- |
| `solve_total` | counter | `kind`、`outcome` |
| `solve_duration_seconds` | histogram | `kind`，桶 `[1,2,4,8,16,32,64,128,180]` |
| `queue_depth` | gauge | — |
| `inflight` | gauge | — |
| `cancelled_inflight` | gauge | — |
| `retry_total` | counter | `reason` |
| `error_total` | counter | `code`（`ErrorCode` 的 snake_case 值） |
| `upstream_build_info` | gauge（恒 1） | `build` |
| `solve_batch_failures_total` | counter | — |

要点：

- **同端口、不鉴权**（与 `/health`、`/ready` 一致）。要加进路由表与 04a 的端点总览。
- `queue_depth` / `inflight` / `cancelled_inflight` 与 `/ready` 的 body **同源**，不重复实现。
- `error_total{code}` 的取值域必须与 `ErrorCode` 枚举一致——写一个测试遍历枚举，确保每个 code 都能被计数
  （不要求每个都出现过）。
- `upstream_build_info{build}` 依赖 09 对 `cf_build` 的修（05 冒烟发现它恒 null，09 在查）。**若 09 之后
  仍拿不到 build，这个指标允许缺席**，但要在文档里写明。
- `solve_batch_failures_total`：同一轮内多请求在同一毫秒一起 `upstream_unreachable` 才 +1（06a curve
  实测的同步抖动）。实现可以是「最近 100 ms 内的 `upstream_unreachable` 计数 ≥ 2 时 +1」，
  具体判据自己定并写进注释——不要为此引入跨请求的业务状态（那违反 ADR-0002；一个用于观测的
  时间窗计数器是可接受的，要写清它只影响指标不影响结果）。
- exposition 要能被 `promtool check metrics` 或一个简单的解析测试接受（转义、`# HELP`/`# TYPE` 行、
  label 值转义）。

### 2. 按请求 `debug: true`

- 三个 POST 都收 `debug: bool`（可选，默认 false）。
- `debug: true` 时这次请求的产物落盘到 `DEBUG_ARTIFACTS_DIR/<request_id>/`，用现有的 `Sink` 实现。
- `DEBUG_ARTIFACTS_KEEP`（新 env，默认 20）：环形保留最近 N 次，超过删最旧（按目录 mtime）。
- `DEBUG_ARTIFACTS_DIR` 未设而请求带 `debug: true` → `400 invalid_request` + `details.field: "debug"`，
  **不静默忽略**。
- 并发安全：两个请求同时落盘不能互相删对方正在写的目录（用「写完才计入保留集」的判据，例如按完成时间排序）。
- **不做**：不经 HTTP 响应体返回产物；没有「全开」模式。

### 契约与文档

- `docs/api/API.md`：端点总览加 `GET /metrics`；公共输入字段加 `debug`；§9 的机器校验要能覆盖新端点
  （`/metrics` 不是 JSON，**不**受 `<!-- schema -->` 校验，但要有一段说明其格式与稳定性承诺：
  指标名是契约，桶边界是契约，label 值域是契约）。
- `docs/api/endpoints.md`、`docs/deploy.md` 的 env 表（加 `DEBUG_ARTIFACTS_KEEP`）同步。
- `docs/deploy.md` 的冒烟加一组：`curl /metrics | grep -c '^solve_total'`，
  以及 `debug: true` 且 `DEBUG_ARTIFACTS_DIR` 未设时返回 400。

### 验收

1. `cargo clippy --all-targets --all-features -- -D warnings`：0
2. `cargo test --all-features`：不少于 09 的基线，0 failed（新增：exposition 格式、code 覆盖、
   保留集环形删除、`debug` 的 400 路径）
3. `cargo fmt --check`：0
4. `cargo run --example check_api_docs --features contract -- --check`：0
5. 起服务实测（离线）：`GET /metrics` 200 且含九个指标名；跑一次 `POST /turnstile` 后
   `solve_total{kind="turnstile",outcome="ok"}` ≥ 1；`debug: true` 无目录时 400；
   设了目录时产物落盘且第二次请求后仍保留。

## Answer

<!-- 解决后追加 -->
