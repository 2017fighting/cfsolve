# 落地 07b：/metrics 端点与按请求 debug 产物

Type: task
Status: resolved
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

### 产出文件

**任务 A（`/metrics`）**

| 文件 | 内容 |
| --- | --- |
| `src/server/metrics.rs`（新，845 行） | 九个指标本身。`BUCKETS`（`metrics.rs:34`）、`RETRY_REASONS`（:46）、`BATCH_WINDOW`（:54）、`Metrics`（:118）、`upstream_unreachable_at`（:171）、`Metrics::render`（:195）/`exposition`（:202）、`gauges`（:349）、`escape`（:365）、`reason_of`（:389） |
| `src/server/mod.rs` | `mod metrics`（:15）、`Server.metrics: Arc<Metrics>`（:100）、`GET /metrics` 路由（:131）、`allowed_methods` 加 `/metrics`（:298）、鉴权豁免（:222-224）、`ApiError::into_counted`（:326，**所有**错误响应的唯一出口）、`fallback` 提取 `State`（:262）、模块头「五路由」改「七路由」 |
| `src/server/handlers.rs` | `METRICS_CONTENT_TYPE`（:44）、`handlers::metrics`（:153）、`handlers::ready` 改走 `metrics::gauges`（:129）、`retry_total` 记账（:606）、`solve_total`/histogram 记账（:627）、`error_total` 记账（每个 `into_counted` 调用点） |
| `src/contract/error_code.rs` | `ErrorCode::index()`（:94）：在 `ALL` 里查下标，`error_total` 的列数 = `ALL.len()`，取值域**结构上**等于枚举 |
| `docs/api/API.md` | §1 端点表 + `/metrics` 行（六个 → 七个端点）、§2 公共输入字段加 `debug`、§2.4 `debug`、§2.5 请求体积、§4 改成「探针与指标」并新增 `### GET /metrics`（九个指标表 + 稳定性承诺）、§12 优先级、§13 鉴权豁免、§18 机器校验说明、§19 env |
| `docs/api/endpoints.md` | 同上的端点表/公共字段/§2.4/§9.2「`/metrics` 不进 schema 校验」 |
| `docs/deploy.md` | env 表 `DEBUG_ARTIFACTS_DIR` 重写 + 新增 `DEBUG_ARTIFACTS_KEEP`；冒烟从五组扩到七组（新增第 5 组 metrics、第 7 组 debug 产物） |

**任务 B（`debug: true`）**

| 文件 | 内容 |
| --- | --- |
| `src/contract/mod.rs` | `SolveFields.debug: bool`（:241），`#[serde(default, skip_serializing_if = "Not::not")]`；三个 POST 共享（flatten） |
| `src/server/config.rs` | `debug_artifacts_dir: Option<PathBuf>`（:29）、`debug_artifacts_keep: usize`（:32）、`from_env` 读两者（:79-80）、`artifacts_dir()`（:204，空串 = 未设）、`DEBUG_ARTIFACTS_KEEP` 走 `number(.., 20, 1, 1_000)` 所以 1–1000 之外**拒启** |
| `src/server/artifacts.rs`（新，328 行） | `Artifacts`（:37）：`Sink` 实现写到 `<dir>/<request_id>/`；`finish`（:67）写完成标记并剪枝；`prune`（:82）；`impl Drop`（:132）；`directory_name`（:150）净化 request id；`file_name`（:171）拍平产物名 |
| `src/server/handlers.rs` | `debug` 检查（:473，在 `validate_common` 之后、入队之前）→ `400 invalid_request` + `details.field: "debug"`；sink 组装（:506，入队成功之后才建，落盘仍是惰性的） |
| `src/contract/openapi.rs` | 见下「顺手修」 |
| `docs/api/openapi.yaml` | 重新生成，三个请求 schema 各有 `debug` |
| 测试 | `metrics.rs` 9 个、`artifacts.rs` 7 个、`server::mod` 3 个、`config.rs` 1 个，共 **+20** |

### 九个指标的实现要点

- **计数**：`solve_total{kind,outcome}` 是 `[AtomicU64; 3*2]`，`solve_duration_seconds{kind}` 是三个
  `Histogram`（各 9 个非累积桶 + `_sum` + `_count`，桶在渲染时累加）。时长存**微秒**：`AtomicU64::fetch_add`
  只能整数加，浮点 `_sum` 要 CAS 循环；桶边界都是整秒，微秒精度远超需要，渲染时 `/1e6`。
- **`error_total{code}`**（非常规之一）：列数固定为 `ErrorCode::ALL.len()`，下标用新增的
  `ErrorCode::index()`（在 `ALL` 里查位置）。exposition **恒输出全部 21 行**（含 0），所以标签值域与枚举
  可肉眼对账；`every_error_code_is_in_the_domain` 遍历 `ALL`，逐个断言「有行、值为 1、标签 = serde 序列化
  出的 snake_case」。
- **三 个 gauge（`queue_depth`/`inflight`/`cancelled_inflight`，非常规之二）**：**不存**。`metrics::gauges(&server)`
  每次都从 `Gate::queue_depth()` / `Gate::inflight()`（即 `gate.rs:99` 的 `queued` 与 `gate.rs:96` 的 `held`）
  与 `Server.cancelled`（`mod.rs:97`）现读；`handlers::ready` 改成调用**同一个** `gauges()`，所以
  `/ready` 与 scrape 不可能各说一套。实测验证：一次 solve 进行中 `/ready` 与 `/metrics` 同时报 `inflight 1`。
- **`upstream_build_info{build}`（非常规之三）**：scrape 时从 `Server.build.latest()` 取；`None` 时只输出
  `# HELP`/`# TYPE`、**不输出样本行**（不是 `build=""` 的空标签）。09 之后这个值真的有了：实测出现
  `upstream_build_info{build="b9d4778be3d9"} 1`。
- **`solve_batch_failures_total`（非常规之三之二）**：`Mutex<Option<Window>>`，`Window { start: Instant,
  count: u32 }`，窗口宽 `BATCH_WINDOW = 100 ms`。判据：**每个被答复的 `upstream_unreachable`**
  （`error_total` 那条路径，因此一次请求最多贡献 1）进来时，若距窗口起点 ≤ 100 ms 则 `count += 1`，只有
  `count` **恰好到 2** 时计数器 +1（第三、第四个不再加）；否则开新窗口、`count = 1`。所以「一轮」= 两个
  不同 solve 在 100 ms 内一起答 `upstream_unreachable`。注释写明它只喂这个计数器，任何响应、重试、准入
  都不读它（ADR-0002 的边界）：`metrics.rs:5-17`。
- **`retry_total{reason}`**：07b 的两个值 + 09 之后出现的 `internal_error`（`Analysis` 失败在 build 未变时
  可重试）。`reason_of` 与 `retry::should_retry` 的一致性由 `every_retried_failure_has_a_reason` 固定：
  策略接受的每一种失败都必须有标签，否则就有盲区。
- **exposition 格式**：每个指标先 `# HELP`/`# TYPE`；label 值只对规范要求的三个字符转义（`\\`、`\"`、`\n`）；
  测试里写了一个**严格解析器**（`parse`）逐行验证名字合法、TYPE 在前、LABEL 引号闭合、值能解析，并把
  `_bucket`/`_sum`/`_count` 归到 `solve_duration_seconds` 的 TYPE 下。
- `GET /metrics` 返回 `Content-Type: text/plain; version=0.0.4; charset=utf-8`，**不鉴权**，GET-only
  （`POST /metrics` → 405 + `Allow: GET`）。

### 保留策略与并发安全

- 每个请求一个目录 `<DEBUG_ARTIFACTS_DIR>/<request_id>/`；request id 里的非 `[A-Za-z0-9._-]` 字符换成 `_`，
  `.`/`..` 补 `_`（调用方传的 id 是 printable ASCII，含 `/`，不净化就能写到根外面去）。
- `Drop for Artifacts`（`artifacts.rs:132`）在**请求结束、最后一个 `Arc` 释放**时执行父 `finish()`：写
  `.done`（内容 = 完成时刻的毫秒数）→ `prune()`。
- `prune()` **只数带 `.done` 的目录**，所以还在写的请求根本不在保留集里，不可能被别的请求删掉；排序键是
  `.done` 里的**完成时间**（不是 mtime、不是创建时间），超出 `keep` 的从最旧开始 `remove_dir_all`。同一
  毫秒完成的两个按目录名定序，至少是确定性的。
- 写产物是惰性的（第一次 `artifact()` 才 `create_dir_all`），所以「入队被拒」「校验失败」的 debug 请求
  不留空目录。
- 产物内容**不脱敏**（token、`cf_clearance` 都在里面，这是本地的调试材料）；`Sink::progress` 的文本
  直接丢弃，不写日志——07a 的「日志里不出现凭据」不回退。

### 顺手修（`src/contract/openapi.rs`）

重新生成 `openapi.yaml` 时发现 08 留下的两个生成器缺陷，导致**所有**文档类型在 YAML 里只剩
`$ref: "#/$defs/X"`：定义没被输出（`subschema_for` 返回的是引用，却覆盖了已收集的定义），且引用前缀
`#/$defs/` 与实际的 `#/components/schemas/` 不符。两处都修了（`:64` 保留已收集的定义、`:162`
`rewrite_refs` 重写前缀），YAML 从 269 行/8.7 KB 变成 686 行/23.7 KB，17 个 `$ref` 全部能解析（脚本校验
过），`debug` 因此真的进了三个请求 schema。`check_api_docs --check` 仍为 0。

### 验收

| # | 命令 | exit |
| --- | --- | --- |
| 1a | `cargo build --all-features --bin cfsolve-server` | **0** |
| 1b | `cargo build --no-default-features --lib` | **0** |
| 2 | `cargo clippy --all-targets --all-features -- -D warnings` | **0**（只剩 vendored `btls-sys` 两条 `suspicious_runtime_symbol_definitions`） |
| 3 | `cargo test --all-features` | **0**，lib **345 passed / 0 failed**（09 的基线：lib 325、跨 target 合计 332；现在跨 target 合计 **352**） |
| 4 | `cargo fmt --all -- --check` | **0** |
| 5 | `cargo run --example check_api_docs --features contract -- --check` | **0** |
| 6 | 服务实测（见下） | 全部符合预期 |

新增测试 20 个：exposition 解析/九个名字/转义/`_bucket` 组完整、`error_total` 取值域 = `ErrorCode`、
`retry_total` 与重试策略一致、批量失败窗口（同窗口第三个不加、跨窗口重新计）、gauge 是读不是存、build
缺席时无样本行、产物落盘与 `.done`、环形保留（按完成时间、keep=1）、并发写不被剪、request id 不能
逃出根目录、`debug` 的 400 与「配了目录就放行」、`/metrics` 200 + text/plain + 不吃鉴权 + 九个名字、
`error_total` 随路由错误/401 增长、`DEBUG_ARTIFACTS_KEEP` 越界拒启。

### 第 6 条实测（`PORT=18191`、`DEFAULT_PROFILE=chrome-158-windows`、直连、sitekey 现取 `0x4AAAAAABFlBOxeiHIxst8q`）

**a. `GET /metrics` 200，`content-type: text/plain; version=0.0.4; charset=utf-8`**，九个 `# TYPE` 全部在场：

```
# HELP solve_total Solves run, by endpoint and outcome.
# TYPE solve_total counter
solve_total{kind="turnstile",outcome="ok"} 0
solve_total{kind="turnstile",outcome="error"} 0
solve_total{kind="clearance",outcome="ok"} 0
solve_total{kind="clearance",outcome="error"} 0
solve_total{kind="from_response",outcome="ok"} 0
solve_total{kind="from_response",outcome="error"} 0
# HELP solve_duration_seconds How long a solve took, from the slot to the answer.
# TYPE solve_duration_seconds histogram
solve_duration_seconds_bucket{kind="turnstile",le="1"} 0
... （le 到 180 与 +Inf，三个 kind 各一组）
queue_depth 0
inflight 0
cancelled_inflight 0
retry_total{reason="upstream_unreachable"} 0
retry_total{reason="cloudflare_rejected"} 0
retry_total{reason="internal_error"} 0
error_total{code="…"} × 21 行（全 0）
（upstream_build_info 只有 HELP/TYPE，无样本行——没观测到 build）
solve_batch_failures_total 0
```

**b. 真跑 `POST /turnstile`**：第一发撞上实测的 1/3 连接抖动（`502 upstream_unreachable`，`attempts: 2`，
10.36 s）；接下来三发 **200**，token 794 字节（`attempts: 1`，25.2 / 26.4 / 25.4 s）。之后 scrape：

```
solve_total{kind="turnstile",outcome="ok"} 3
solve_total{kind="turnstile",outcome="error"} 1
solve_duration_seconds_bucket{kind="turnstile",le="16"} 1
solve_duration_seconds_bucket{kind="turnstile",le="32"} 4
solve_duration_seconds_count{kind="turnstile"} 4
retry_total{reason="upstream_unreachable"} 1
error_total{code="upstream_unreachable"} 1
error_total{code="invalid_request"} 1
upstream_build_info{build="b9d4778be3d9"} 1
```

（失败那发 10.36 s 落在 `le="16"`，三发 ~25 s 落在 `le="32"`，累计 4；内部重试 1 次 = `retry_total` 1。）

**c. `debug: true` 且 `DEBUG_ARTIFACTS_DIR` 未设** → `400`：

```json
{"error":{"code":"invalid_request","message":"`debug: true` needs this server's `DEBUG_ARTIFACTS_DIR`; none is configured","retryable":false,"details":{"request_id":"135a0a66919719682e3c53477b978404","retry_with":"none","field":"debug"}}}
```

**d. `DEBUG_ARTIFACTS_DIR=/tmp/cfsolve-art DEBUG_ARTIFACTS_KEEP=1`，两次 `debug: true`**：
第 1 发 `502 upstream_unreachable`（10.5 s，仍然落盘了，产物路径与失败无关）→ 目录 1 个
`df1ee07a840acd6c751b60d5584e6ec4`；第 2 发 `200`（27.0 s）→ 目录仍只剩 1 个
`7fdac7a41096c9e99ce6f1cdf4851f08`，`df1ee07…` 已被保留策略删掉。该目录 **31 个产物 + `.done`**、
共 7.1 MB（`page.html`、`payload.json`、`stage2.json`、`response.bin`、`iframe.deobfuscated.js`、
`completion.json` 等），`.done` 内容 `1796024017498`。

**e. 不回归**：`LOG_LEVEL=bogus` → `exit 1`（`Error: LOG_LEVEL "bogus" is not a filter directive that
names a level; …`）；`ftp://x:1` → `400 invalid_proxy`（`error_total{code="invalid_proxy"} 1`）。

**f. 同源抽查**：一次 solve 进行中同时取 `/ready` 与 `/metrics`：
`{"ready":true,"profiles_loaded":3,"queue_depth":0,"inflight":1}` 与 `queue_depth 0 inflight 1
cancelled_inflight 0`。

**收尾**：进程已 kill（`ps` 无 `cfsolve-server`），`/tmp/cfsolve-art` 已删除。

### 留下的边界

- `/metrics` 不鉴权、同端口（07b 定：抓取器带不了 token）；若将来要保护，加在反代上，不改这里的路由。
- `solve_batch_failures_total` 的窗口是 100 ms 的**观测**窗口，不跨副本、不做持久化；重启后归零。
- 环形保留以「`.done` 完成时间」为准；主机时钟回拨会让顺序短暂失真（本地调试目录，不做补偿）。
- `docs/deploy.md` 的第七组冒烟要 `DEBUG_ARTIFACTS_DIR` 挂载，未挂载时按第 3 组的 400 断言跑。
