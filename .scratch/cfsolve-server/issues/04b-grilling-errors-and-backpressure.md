# API 契约（二）：错误码、背压、鉴权、重试边界

Type: grilling
Status: resolved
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
3. **`max_timeout` 超时后返回什么**：`504` + `code: solve_timeout` + `retryable: true`（但见 2a 的边界：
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

契约正文落在 **`docs/api/errors-and-backpressure.md`**（第 1–9 节直接并入 `docs/api/API.md` 的
「错误响应 / 错误码 / 背压 / 鉴权 / 重试边界 / proxy 规范化 / 版本字段」几章；§10 是给 08 的
验收清单，§11 是与 04a/07a/07b 的边界）。逐条结论：

1. **`proxy` 的表示与缺省** → 必填字符串；直连哨兵是逐字的 `"direct"`（不收 `direct://`、`none`、
   空串）；缺失/null/空串 → `400 proxy_required`，格式不合规 → `400 invalid_proxy`。
   **校验必须服务自己做**：wreq 对不认识的 scheme 是静默忽略并退回直连（`vendor/wreq/src/proxy/matcher.rs:324-339`
   返回 `None`，`:297-299` 就没有 proxy 规则），`Proxy::all("ftp://…")` 会成功建 client 然后直连，
   靠库报错等不到。端口四个 scheme 都必填（wreq 只给 socks 补 1080，`:341-345`）。串行键 =
   去掉凭据的 `scheme://host:port`（小写），`direct` 自成键并与自身串行；随机代理网关被串行化是
   预期行为，写进契约。启动时清空 `HTTP_PROXY/HTTPS_PROXY/ALL_PROXY` 并记日志（wreq
   `auto_sys_proxy` 默认真：`vendor/wreq/src/client.rs:199/286/484`，只有 `.proxy(..)` 关掉它 `:1003-1005`）。
2. **`profile` 的表示** → 只收**名字**，不收文件路径（服务不打开调用方指定的任意资源）；名字集 =
   启动时成功加载的内置 profile 集合；未知名字 → `400 unknown_profile` + `details.available_profiles`。
   研究表里的 `invalid_profile` **删掉**：名字错有 `unknown_profile`，profile 本身坏是启动期失败，
   请求期的 `Config` 一律 500。
2a. **重试边界与幂等性** → 内部重试只对 `{upstream_unreachable, cloudflare_rejected}`、仅当
   `stage ∈ {无, initial, probes, interaction, orchestrator}`、且剩余预算 ≥ 15 s；进入
   `Stage::Clearance`（含那一发）之后**一律不重试**，映射成 `clearance_submit_unknown`
   （502 / `retryable: false`）。sticky 范围要覆盖 clearance 那一发之后的**整段**（form 解析、
   `submit_form`、`accept_clearance`），不只是 `submit_form`。`/clearance/from-response` 的输入
   一次性 → 该端点上事后错误一律 `retryable: false` + `details.retry_with: "refetch_input"`；
   为此新增 `retry_with`（`same_request`/`refetch_input`/`none`），因为调用方现有代码按 5xx 重试，
   单靠布尔值必然误重发。`attempts` 如实（1 或 2，未开始 solve 的错误不带这个键）。
2b. **鉴权** → `Authorization: Bearer $CFSOLVE_SERVER_TOKEN`；未设则开放 + 启动 WARN；设了则
   缺失/错误 → `401 unauthorized` + `WWW-Authenticate: Bearer`；空串按未设处理并 WARN；
   `/health`、`/ready` 豁免（探针带不了 token）。
3. **`max_timeout` 超时** → 504 `solve_timeout` / `retryable: true`；**但**若超时落在
   `Stage::Clearance` 及之后，改报 502 `clearance_submit_unknown` / `retryable: false`。
   `max_timeout` 从**拿到槽位**起算，与排队预算分开（否则两个超时竞态、code 不确定）。
4. **队列满** → 429 `queue_full` + `retryable: true` + `Retry-After`（整数秒，按
   `clamp(ceil((depth+1)/MAX_CONCURRENCY × mean_solve_ms/1000), 1, 60)`，初值 12 000 ms）；
   排队超 30 s → 503 `queue_timeout`。**锁序固定为「先 proxy 锁、后并发槽位」**：反过来会让槽位
   被「都在等同一个忙 proxy」的请求占满而内存空转。本服务 429 永远只表示 `queue_full`（带 JSON
   `code`、不带 `cf-mitigated`），必须在 API.md 里显式警告——调用方现状是「429 = 撞盾」。
5. **排队可观测性** → 给，且成功与失败响应都给：`X-Queue-Position`（入队位次，0 = 直接进）与
   `X-Queue-Wait-Ms`（入队到拿到槽位的实测毫秒，含等 proxy 锁，是权威值）。入队即拒的 429 没有
   这两个头，只有 `Retry-After` 与 `details.queue_depth`。`X-Request-Id` 归 07a，不在这里定。
6. **`#[non_exhaustive]` 的兜底** → `_ => internal_error`（500），并打 error 日志带 `request_id` 与
   原始错误链；code 是闭集，运行时不得发明。另外拒绝顺序固定（路由 → 鉴权 → 体积 → schema →
   字段语义 → 入队 → 等待 → solve），避免「队列满」掩盖「token 错」。
7. **版本号** → `version` = crate 版本（今天 0.1.0）；`cfsolve_version` 单独一个字段（今天相等，将来
   拆包不用改契约）；`cf_build` = **本副本最近一次**观测到的 api.js build，可为 `null`。拼写**初稿**
   统一 camelCase，**后被 04a 改为 snake_case**（见文末「命名对齐」）。**`cf_build` 现在库根本不暴露**：
   `ApiScript.build` 是 `pub(crate)`、`Clearance` 只有三字段、`Outcome::Token(String)` 是裸字符串 →
   08 要加 `Options.observe` + `Observe` trait（在 `EmbeddingPage::new` 回调），否则该字段恒 null。
8. **`Error::Sink`** → 默认 `sink = None` 使其理论不可达，映射仍保留：`internal_storage_error`
   （500 / `retryable: false`）+ error 日志；请求期 `Config` 同理归 `internal_error` 而不是 400。

### 顺带定下的（工单没列，但 08 必须有答案）

- 完整码表 **22 条**（含框架层的 `not_found`/`method_not_allowed`、`payload_too_large`、
  `clearance_submit_unknown`、`missing_set_cookies`；初稿写「21 条」是数漏了最后这个，见文末「命名对齐」），每条给 code / HTTP / retryable / 含义 / 调用方动作 / 出现端点。
- `shutting_down`（503）只在 08 真做优雅 drain 时才允许出现。
- `details` 的键集：`request_id` / `retry_with` / `attempts` / `stage` / `upstream_status` / `field` /
  `available_profiles` / `proxy_host` / `queue_depth` / `waited_ms`。

### 工单没预见到的（都写进契约或 08 清单了，值得下游看一眼）

1. **wreq 对不认识的 proxy scheme 静默退回直连**，不报错 → `invalid_proxy` 只能服务自己判。
2. **socks 缺端口被静默补 1080、http/https 不补** → 端口必须必填，否则串行键不唯一。
3. **clearance 之后有两条失败路径落进 `Unsupported` 而不是 `Rejected`**：
   `Form::recover` 失败（`src/session/challenge_page.rs:302`）与
   `accept_clearance` 的 `bail!("…set no cf_clearance cookie")`（`:362`）——它们发生在副作用之后，
   若只按「stage 挂在 POST 上」实现会漏掉，必须 sticky。
4. **`Challenged` 只可能来自 `Expect::Widget`**（`src/session/widget.rs:164`），所以
   `challenge_page_not_cleared` 是 `/turnstile` 专属码，`/clearance*` 上永远不该出现。
5. **启动期 `Browser::read` 抓不到坏 header 序**：`check_own` 在 `BrowserClient::try_new`
   （`src/http/client.rs:109`）里，不在 `Browser::read` 链路 → 08 现在写的启动校验不足，需要
   `Browser::verify()` 之类的钩子，否则请求期 `Config` 只能是 500。
6. **`cf_build` 在库里不可达**（见第 7 条），08 (d) 的 `GET /` 字段按现状是永远 null。
7. **`version` 与 `cfsolve_version` 会塌成同一个值**（server 与 lib 同 crate），必须保留两个字段。
8. **锁序没人定过**：先槽位后 proxy 锁会让内存空转，契约里钉成先 proxy 锁。
9. **重试可能不划算**：`max_timeout` clamp 下限 35 s 而上限 180 s，一次尝试 8–12 s，重试要
   预算检查（≥15 s），否则第二次注定被超时砍掉。
10. **调用方按 5xx 重试**（`@retry(tries=5)`，`reviews/scope.md` 缺-6）与「清除后不可重发」直接
    冲突 → `retryable` 必须按 `(code, endpoint)` 算，并新增 `retry_with`；`unsupported_challenge`
    特意留在 501 而不是 422，是为了让运维语义（该升级 profile）和调用方语义（别改输入）分开。

### 需要下游票接收的

- **08**：§10 的 18 条（3 处 lib 改动 + 错误映射 + 队列/超时/重试 + 鉴权/版本 + 测试清单）。
- **04a**：`openapi.yaml` 的 code enum 要含这 22 条；`retry_with` 进 enum；成功响应若要带单次
  `cf_build`，字段来源是同一个 `Observe` 钩子。
- **07b**：`unsupported_challenge` 与 `not_a_challenge_page` **都会**因 CF 改版上升，只告警前者会
  漏掉一半；`details.stage` 用来区分 `stage=clearance` 的低重试价值。
- **05**：镜像冒烟必须验「带 proxy 的请求确实从代理 IP 出去」——这是 `Proxy::all` 静默降级的
  唯一端到端防线。

### 命名对齐（2026-11-30）

04a 第三轮定下「JSON 字段名一律 snake_case」，与本文件初稿的 camelCase 相反。已把
`docs/api/errors-and-backpressure.md` 全文对齐（15 个标识符，74 处）：`maxTimeout`→`max_timeout`、
`upstreamStatus`→`upstream_status`、`retryWith`→`retry_with`、`requestId`→`request_id`、
`queueDepth`→`queue_depth`、`proxyHost`→`proxy_host`、`waitedMs`→`waited_ms`、`setCookies`→`set_cookies`、
`pageSource`→`page_source`、`cfsolveVersion`→`cfsolve_version`、`availableProfiles`→`available_profiles`、
`cfClearance`→`cf_clearance`、`cfBuild`→`cf_build`、`apiVersion`→`api_version`；§1 规则列表末尾加了
「JSON 字段名一律 snake_case；HTTP 头名保持惯例大小写。由 04a 定。」，§9 的「拼写统一 camelCase」
一句改写为 snake_case。本工单 `## Answer` 正文里的同一批标识符也已同步改掉（它们指的是 JSON 键）。

**顺带改的两个数**：

- `payload_too_large` 的 body 上限 **8 MiB → 4 MiB**（04a 定；`research/08-server-design.md` §1.3/§7
  仍写 `8 << 20`，08 实现时改成 `4 << 20`）。
- 码表条数 **21 → 22**：表里本来就有 `missing_set_cookies`（04a 定它必填），初稿数漏了。
  `missing_set_cookies` **不是** 04a 新增的 code，04a 只是确认了它；表里无需补行。

**自检**：`grep -n -E '\b[a-z]+[A-Z][A-Za-z]+\b' docs/api/errors-and-backpressure.md` 改后只剩 **1** 个命中：

| 行 | 命中 | 为何不改 |
| --- | --- | --- |
| 106 | `cITimeS` | Cloudflare 自己写在挑战页里的时间戳变量名（与 `__cf_chl_*` 并列），不是本服务的 JSON 字段 |

改前的命中里，以下几类**本来就不是 JSON 字段**，grep 现在也匹配不到它们（不含小写+大写相邻的模式），
列出以便复核：HTTP 头名 `X-Request-Id`、`X-Queue-Wait-Ms`、`X-Queue-Position`、`Retry-After`、
`WWW-Authenticate`、`Authorization`、`Content-Type`、`Set-Cookie`、`Cookie`、`Allow`、`Referer`（连字符
分隔，正则不命中，保持原样）；Rust 标识符 `Stage::Clearance`、`Error::Network`、`Error::Rejected{stage}`、
`Error::Challenged{status}`、`Blocked{status}`、`NotChallenged`、`Expect::Widget`、`Form::recover`、
`accept_clearance`、`submit_form`、`ApiScript.build`、`EmbeddingPage::new`、`#[non_exhaustive]`、
`tracing::error!`、`Browser::read`、`BrowserClient::try_new`、`HeaderOrder::check_own`、`Proxy::all`、
`PageDocument`、`AtStage`、`Options.observe`（冒号/点号分隔的路径、下划线命名，正则不命中或属 Rust）；
CF/浏览器自己的名字 `cf_chl_opt`、`cUPMDTk`、`cf-mitigated`、`api.js`；env 名 `CFSOLVE_SERVER_TOKEN`、
`MAX_CONCURRENCY` 等全大写；文件名与路径 `errors-and-backpressure.md`、`vendor/wreq/src/proxy/matcher.rs`。
