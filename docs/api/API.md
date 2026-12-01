# cfsolve-server API 契约

**状态**：定稿（[04a](../../.scratch/cfsolve-server/issues/04a-grilling-endpoint-shape.md) 与
[04b](../../.scratch/cfsolve-server/issues/04b-grilling-errors-and-backpressure.md) 产出，08 合并）。
本文档是**可以照着写代码**的契约：六个端点、输入输出、错误模型、背压、鉴权、重试边界，以及调用方接入约束。
结构定义由 `src/contract/` 的 Rust 类型生成到 [`openapi.yaml`](openapi.yaml)（`cargo run --example check_api_docs --features contract`），
同一脚本校验本文每个 `<!-- schema: X -->` 示例能过对应类型、§10 码表的每个 `code` 都在 `ErrorCode` 枚举里。

依据：`research/01` §「对 API 契约的含义」、`research/02` §6（超时与队列数字）、
`docs/adr/0001`（自研 REST，不兼容 FlareSolverr）、`docs/adr/0002`（无状态，`proxy` 必填）。

**命名**：JSON 字段名一律 snake_case；HTTP 头名保持惯例大小写（`X-Request-Id`、`Retry-After`、
`WWW-Authenticate`、`Authorization`）。每个 JSON 示例上方的 `<!-- schema: X -->` 标记指明它对应的
Rust 契约类型，校验脚本会拿它去对 schema。

---

## 目录

1. 端点总览
2. 公共输入字段：`proxy`、`profile`、`max_timeout`、`debug`
3. `GET /`：版本与 profile 发现
4. `GET /health`、`GET /ready` 与 `GET /metrics`
5. `POST /turnstile`
6. `POST /clearance`
7. `POST /clearance/from-response`
8. 调用方接入约束
9. 错误响应的形状
10. 错误码表
11. `retryable` 与 `retry_with`：一次请求被消费了没有
12. 拒绝的优先级
13. 鉴权
14. 队列与背压
15. 重试边界与幂等性
16. proxy 的规范化规则
17. 版本字段
18. 机器校验
19. 配置（环境变量）

---

## 1. 端点总览

七个端点，**没有 `/v1` 前缀**（`docs/adr/0001`）。路径直接挂在根上。

| 方法与路径 | 用途 | 成功 | 鉴权 |
| --- | --- | --- | --- |
| `GET /` | 版本、`cf_build`、内置 profile 列表（含 UA） | `IndexResponse` | 是 |
| `GET /health` | liveness，常量 body | `HealthResponse` | **否**（探针豁免） |
| `GET /ready` | readiness：profile 加载数、队列深度、在飞数 | `ReadyResponse` | **否** |
| `GET /metrics` | Prometheus 文本 exposition（§4），**不是 JSON** | 纯文本 | **否**（抓取器豁免） |
| `POST /turnstile` | 解 **turnstile widget**，换 **turnstile token** | `TurnstileResponse` | 是 |
| `POST /clearance` | GET 导航到 `url`，解 **challenge page**，换 **clearance** | `ClearanceResponse` | 是 |
| `POST /clearance/from-response` | 把调用方已抓到的 **fetched challenge page** 整链跑完 | `FromResponseResponse` | 是 |

规则：

- **没有 `GET /profiles`**：profile 列表只在 `GET /`。它是「发现」的一部分，不是独立资源。
- **没有任何「代发请求」端点**：不接受 `method`/`body`/`headers`（`map.md` Out of scope）。
  cfsolve 的 `FetchedPage` 没有 method/body 入口，服务也不做 open relay。
- 成功响应的 HTTP 状态码：三个 POST 恒 `200`。`GET /ready` 就绪 `200`、未就绪 **`503`**，body 形状不变
  （K8s / Docker / LB 的 readiness 探针按状态码判，这是它们能用的唯一信号；`/health` 恒 200 管「活着」）。
- 三个 POST 的成功响应共享 §5 的那组**公共字段**（`profile`/`user_agent`/`proxy_host`/
  `attempts`/`started_at`/…/`duration_ms`/`queue_wait_ms`），再各自加凭证字段。
- 错误响应一律是 §9 的 `{"error": {...}}`，本文不重复。

---

## 2. 公共输入字段

三个 POST 都收 `proxy`、`profile`、`max_timeout`、`debug`；语义在这里定一次。

### 2.1 `proxy`（字符串，必填）

| 项 | 规则 |
| --- | --- |
| 类型 | JSON 字符串 |
| 形态 | `scheme://[user:pass@]host:port`，`scheme ∈ {http, https, socks5, socks5h}`，**端口必填**，不带 path/query/fragment |
| 直连 | 逐字 `"direct"`。不收 `direct://`、`none`、空串、`null` |
| 缺失 / `null` / 空串 | `400 proxy_required` |
| 格式不合规 | `400 invalid_proxy`（scheme 由服务自己校验：wreq 对不认识的 scheme 静默退回直连） |
| 响应回显 | `proxy_host` = 去凭据的 `scheme://host:port`（小写）。**凭据永不出现**在任何响应、日志、错误 `details` 里 |

规范化、串行键、env 代理清理的完整规则在 §16。

### 2.2 `profile`（字符串，可选）

- 只收**名字**，不收文件路径（服务不打开调用方指定的任意资源）。可用名字 = 本副本**启动时
  成功加载**的内置 profile 集合，`GET /` 的 `profiles[].name` 逐一列出。
- **省略 = env 默认**（启动时校验通过的那一个）。
- 未知名字 → `400 unknown_profile` + `details.available_profiles`。
- **选择规则 = 调用方自己后续请求能用的 UA**。服务不做「智能选择」：每份 profile 钉死一个
  User-Agent，而 `cf_clearance` 与 turnstile token 的站点侧校验都绑 UA，适配责任在调用方。
  先 `GET /` 看 `profiles[].user_agent`，挑一个你能逐字发出去的。

### 2.3 `max_timeout`（整数毫秒，可选）

| 项 | 值 |
| --- | --- |
| 含义 | **一次 solve 的总预算**，从**拿到槽位那一刻**起算。与排队预算（`QUEUE_WAIT_MS`，默认 30 s）**分开**，见 §14 |
| 默认 | `60000`（可被 env `SOLVE_TIMEOUT_MS` 覆盖） |
| clamp | `35000`–`180000`（下限来自每请求 30 s 硬超时，上限来自 challenge 路径 8–9 串行请求的理论值） |
| `0` / 负数 / `null` | 视同省略 → 用默认 |
| 超出范围 | **不报错**，clamp 到边界，并在响应里回显 `max_timeout_applied`（实际生效的毫秒数） |

响应里的 `max_timeout_applied` **总是出现**（含未传时 = 默认值），调用方不用自己复算 clamp。

### 2.4 `debug`（布尔，可选，默认 `false`）

| 项 | 规则 |
| --- | --- |
| 含义 | 只对**这一次请求**把调试产物（页面、payload、程序、中间响应，约 7.6–9 MiB）写到服务端的 `DEBUG_ARTIFACTS_DIR/<request_id>/` |
| 默认 | `false`：不落盘。`Options.sink = None`，省 7.6 MiB/次，也少一种失败模式 |
| 服务端没设 `DEBUG_ARTIFACTS_DIR` 却传 `true` | `400 invalid_request` + `details.field: "debug"`。**不静默忽略**：要了产物却什么也没写，调用方会去调试错的东西 |
| 产物内容 | **不脱敏**（token、`cf_clearance` 都在里面），这就是它的用途。但**日志**里仍然不出现（§9 的规则不变） |
| 保留 | `DEBUG_ARTIFACTS_KEEP`（默认 20）按**完成时间**留最近 N 次，超出删最旧的；正在写的目录永远不在删除集里 |
| 不做的 | 产物**不经 HTTP 响应体返回**（单文件 `response.bin` 就 2 MiB，与「不透传 9 MB」矛盾）；没有「全开落盘」模式 |

`<request_id>` 就是响应头 `X-Request-Id` 的值；调用方自己传的 id 里非 `[A-Za-z0-9._-]` 的字符在目录名里换成 `_`。

### 2.5 请求体积

- **请求 body 上限 4 MiB**（`html` 是主要体积来源）。超过 → `413 payload_too_large`，不读 body。
- `html` 为空串 → `400 invalid_request`（`details.field: "html"`）。

---

## 3. `GET /`

发现端点。`profiles` 是硬需求：cfsolve 的 UA 由 profile 钉死，调用方必须先能发现「哪些 UA 可用」。

<!-- schema: IndexResponse -->
```json
{
  "version": "0.1.0",
  "cfsolve_version": "0.1.0",
  "cf_build": "b9d4778be3d9",
  "profiles": [
    {
      "name": "chrome-158-windows",
      "user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36",
      "platform": "windows"
    },
    {
      "name": "chrome-149-linux",
      "user_agent": "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36",
      "platform": "linux"
    },
    {
      "name": "safari-26-ios",
      "user_agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6.3 Mobile/15E148 Safari/604.1",
      "platform": "ios"
    }
  ]
}
```

| 字段 | 类型 | 含义 |
| --- | --- | --- |
| `version` | string | 服务本体的构建版本（`CARGO_PKG_VERSION`） |
| `cfsolve_version` | string | 解盾库的版本。今天与 `version` 相等（同 crate 的一个 bin）；将来拆包时契约不用改。**必须保留两个字段** |
| `cf_build` | string \| `null` | 本副本**最近一次**观测到的 api.js build（如 `b9d4778be3d9`）。`null` = 启动以来没有 solve 走到 loader。副本本地值，不跨副本比较 |
| `profiles` | `Profile[]` | 启动时加载成功的内置 profile，顺序稳定（按名字排序） |
| `profiles[].name` | string | 传给 `profile` 字段用的名字 |
| `profiles[].user_agent` | string | 这份 profile 每次 solve 发出的 `User-Agent`，**逐字**。调用方后续请求必须发同一个值 |
| `profiles[].platform` | string | `windows` / `linux` / `macos` / `android` / `ios` 之一（wreq-util 的 `Platform` 枚举名） |

规则：

- **`cf_build` 未实现前恒为 `null`**：库现在不暴露 api.js build（`ApiScript.build` 是 `pub(crate)`，
  `Clearance` 与 `Outcome::Token` 都不带它）。08 要给库加 `Observe` trait（`Options.observe`）才有
  真值，见 §18。在那之前排「profile 过期」只能靠 `unsupported_challenge` 告警（07b）。
- **单次 solve 的 `cf_build` 不进成功响应**：公共字段清单里没有它。§17 说的「单次 solve 的
  权威 build 应放进该次成功响应」是 04a 之前的建议，04a 定稿的公共字段不含此项；若将来要加，
  来源是同一个 `Observe` 钩子，作为**可选字段**追加，不破坏兼容。
- 默认 profile 是哪一个，`GET /` **不报**：调用方传名字就是那个，不传就是 env 的那个；想知道
  env 值请看启动日志（07a）。

---

## 4. `GET /health`、`GET /ready` 与 `GET /metrics`

两个探针**都不鉴权**（探针带不了 token），都**不做 canary**（07a：liveness 会被 CF 拖死）。

### `GET /health` — liveness

常量 body，进程活着就回 200：

<!-- schema: HealthResponse -->
```json
{"status": "ok"}
```

### `GET /ready` — readiness

进程活着 **且** profile 已加载。就绪回 `200`，未就绪（`profiles_loaded == 0`）回 **`503`**，body 形状相同：

<!-- schema: ReadyResponse -->
```json
{"ready": true, "profiles_loaded": 3, "queue_depth": 0, "inflight": 0}
```

| 字段 | 含义 |
| --- | --- |
| `ready` | `profiles_loaded > 0` 即 `true`；为 `false` 时状态码是 `503`。**不反映** CF 是否可解、队列是否满 |
| `profiles_loaded` | 启动时成功加载的内置 profile 数 |
| `queue_depth` | 当前在等槽位的请求数（不含在飞的） |
| `inflight` | 当前持有槽位、正在 solve 的请求数（不含超时后的取消尾巴，那是 `/metrics` 的 `cancelled_inflight`） |

### `GET /metrics` — Prometheus 文本 exposition

同端口、**不鉴权**（抓取器带不了 token）、`Content-Type: text/plain; version=0.0.4; charset=utf-8`。
**不是 JSON**，所以不受 §18 的 `<!-- schema -->` 校验，格式由 exposition 规范与本节的表定义。

九个指标，全部从进程内原子量取（`src/server/metrics.rs`）：

| 指标 | 类型 | 标签 | 含义 |
| --- | --- | --- | --- |
| `solve_total` | counter | `kind` ∈ `turnstile`/`clearance`/`from_response`；`outcome` ∈ `ok`/`error` | 每跑一次 solve 记一次（校验与入队被拒**不算** solve，它们只在 `error_total` 里） |
| `solve_duration_seconds` | histogram | `kind` | 从拿到槽位到给出答案。桶边界 `[1,2,4,8,16,32,64,128,180]` 秒 |
| `queue_depth` | gauge | — | 在等槽位的请求数，**与 `/ready` 的 `queue_depth` 同源**（同一个原子量） |
| `inflight` | gauge | — | 持有槽位正在 solve 的数，同源于 `/ready` |
| `cancelled_inflight` | gauge | — | 已超时、但反混淆尾巴仍在跑而占着槽位的数（02 的取消尾巴） |
| `retry_total` | counter | `reason` ∈ `upstream_unreachable`/`cloudflare_rejected`/`internal_error` | 服务内部重试次数。`internal_error` 是 09 把「分析失败但 build 没变」变成可重试后才出现的第三种 |
| `error_total` | counter | `code` = §10 码表的全部 21 个值 | 所有**已答复**的错误。取值域**等于** `ErrorCode` 枚举（枚举里的每个 code 都有一行，零也输出） |
| `upstream_build_info` | gauge（恒 `1`） | `build` | 本副本最近一次观测到的 api.js build。**没观测到时这个指标缺席**（不输出空 label 的行），不是 0 |
| `solve_batch_failures_total` | counter | — | 100 ms 窗口内有两个以上 solve 都答 `upstream_unreachable` 的「轮」数（06a 实测的同毫秒同步抖动） |

**稳定性承诺**：指标名、类型、桶边界、label 名与 label 取值域都是**契约**，改它们算不兼容变更；
新增一个指标或新增一个 label 值（如新的 `ErrorCode`）不算。

`queue_depth` / `inflight` / `cancelled_inflight` 不是另存的副本：exposition 生成的那一刻从 `Gate`
与取消计数读，`/ready` 走同一个函数，两边不会各说一套。`solve_batch_failures_total` 是唯一跨请求的
状态，它**只影响这个指标**，不参与任何响应、重试或准入决定（`docs/adr/0002` 的边界）。

---

## 5. `POST /turnstile`

解页面里的 **turnstile widget**，回 **turnstile token**。token 交给站点自己的后端，它本身不是
clearance，也不带 `cf_clearance`。

### 请求

<!-- schema: TurnstileRequest -->
```json
{
  "url": "https://shield.lionairthai.com/shield/verify?d=…",
  "page_source": "html",
  "html": "<!DOCTYPE html>…<div class=\"cf-turnstile\" data-sitekey=\"…\"></div>…",
  "proxy": "http://user:pass@proxy.example.com:8080",
  "profile": "chrome-158-windows",
  "max_timeout": 90000
}
```

| 字段 | 类型 | 必需 | 含义 |
| --- | --- | --- | --- |
| `url` | string | **是** | widget 所在页面的地址。作为相对地址的解析基址与上报给 CF 的页面地址，必须与调用方实际请求的最终地址逐字节一致 |
| `proxy` | string | **是** | §2.1 |
| `profile` | string | 否 | §2.2 |
| `max_timeout` | integer | 否 | §2.3 |
| `debug` | boolean | 否（默认 `false`） | §2.4 |
| `page_source` | `"navigate"` \| `"html"` \| `"blank"` | 否（默认 `"navigate"`） | 页面从哪来，见下表 |
| `html` | string | `page_source=html` 时**必需** | 页面的**响应原始 body**（不 trim、不二次编码、不解 base64） |
| `sitekey` | string | `page_source=blank` 时**必需**；其余可选 | 不给就解页面里**第一个** `.cf-turnstile` 容器 |
| `action` | string | 否 | Turnstile `action`。不给则沿用容器上的 `data-action`（`navigate`/`html`）；`blank` 下没有容器可继承 |
| `cdata` | string | 否 | Turnstile `cdata`，规则同 `action` |
| `referrer_policy` | string | 否 | 仅 `page_source=html`。原响应的 `Referrer-Policy` 头；缺 = 浏览器默认（`strict-origin-when-cross-origin`）再被页面 `<meta name="referrer">` 覆盖。只影响 loader/iframe 请求的 `Referer`，不影响 payload |

`page_source` 三态：

| 取值 | 页面来自 | cookie jar | 起始 status | 撞到 challenge page |
| --- | --- | --- | --- | --- |
| `navigate` | 服务自己 **GET** `url` | 导航真实种下的 | 真实响应 status | `422 challenge_page_not_cleared` → 换 `/clearance` |
| `html` | 调用方传的 `html` | **空** | 硬写 200 | 同上 |
| `blank` | 常量空文档 | 空 | 硬写 200 | 不适用；**`sitekey` 必填**，缺 → `400 invalid_request`（`details.field: "sitekey"`） |

关于 `sitekey`/`action`/`cdata` 的「不给就解第一个容器」：库只认 `.cf-turnstile` 容器上的
`data-sitekey`/`data-action`/`data-cdata`；若页面是用 JS `turnstile.render(...)` 渲染的 widget
（HTML 里没有 `data-*`），`sitekey` 与 `action`/`cdata` **必须由调用方给**，否则 token 里的
action 与站点配置不一致，到站点 siteverify 时才失败。

**`action`/`cdata` 是否生效取决于有没有同时给 `sitekey`**（`src/server/handlers.rs:191-208`）：

| `page_source` | `sitekey` | `action` / `cdata` 怎么定 |
| --- | --- | --- |
| `blank` | 必填 | 用请求里的；缺则为空 |
| `html` / `navigate` | 给了 | 用请求里的 |
| `html` / `navigate` | 没给 | 读页面**第一个**容器的 `data-action` / `data-cdata`；**请求里的 `action` / `cdata` 被忽略** |

要覆盖容器上的值，就要把 `sitekey` 一起给。`cdata` 是站点放进 `data-cdata` 的原始字符串，
不编码；它与 `action` 一起绑进 token，站点 siteverify 时比对。

`navigate` 模式下服务自己发 GET，撞到 **challenge page**（403/429 + `cf-mitigated: challenge`）
就报 `challenge_page_not_cleared`，调用方应改走 `/clearance` 或 `/clearance/from-response`。

### 成功响应

**只回 `token` + 公共字段。没有 cookies、没有 page、没有 `include_response`。**

<!-- schema: TurnstileResponse -->
```json
{
  "token": "0.DyB…（794 字节，单行）",
  "profile": "chrome-158-windows",
  "user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36",
  "proxy_host": "http://proxy.example.com:8080",
  "attempts": 1,
  "started_at": 1764486012345,
  "finished_at": 1764486023456,
  "duration_ms": 11111,
  "queue_wait_ms": 0,
  "max_timeout_applied": 90000
}
```

| 字段 | 类型 | 含义 |
| --- | --- | --- |
| `token` | string | **turnstile token**。实测 794 字节、`1.` 开头、单行（`research/03b`）；原样交给站点的 siteverify，不要 trim |
| `profile` | string | 实际使用的 profile 名 |
| `user_agent` | string | 这次 solve 发出的 `User-Agent`，**逐字**。后续请求必须发同一个值 |
| `proxy_host` | string | 去凭据的 `scheme://host:port` |
| `attempts` | integer | 实际发起的 solve 次数，`1` 或 `2`（服务内部重试 1 次，§15） |
| `started_at` | integer | 拿到槽位的时刻，**毫秒 epoch** |
| `finished_at` | integer | solve 结束的时刻，毫秒 epoch |
| `duration_ms` | integer | `finished_at − started_at` |
| `queue_wait_ms` | integer | 从入队到拿到槽位的毫秒数，含等 proxy 锁。与响应头 `X-Queue-Wait-Ms` 同值 |
| `max_timeout_applied` | integer | 实际生效的 solve 预算（clamp 之后），§2.3 |

**`profile` 与 `user_agent` 必须同时出现**：turnstile token 与 clearance 一样绑 UA（站点
siteverify 会比对），换 profile = 丢弃旧 token。

---

## 6. `POST /clearance`

服务自己 **GET 导航**到 `url`，解 **challenge page**，回 **clearance**。

### 请求

**只支持 GET 导航，不加 `method` 参数，也不收 `html`。** 库的 `clear()`/`solve()` 固定走 GET，
`FetchedPage` 没有 method/body 入口。手里已经有挑战页 HTML 的（GET 或 POST 触发的都行）走
`/clearance/from-response`，它收 `html`；POST 触发的挑战**必须**走它。

<!-- schema: ClearanceRequest -->
```json
{
  "url": "https://www.lionairthai.com/",
  "proxy": "direct",
  "include_response": false
}
```

| 字段 | 类型 | 必需 | 含义 |
| --- | --- | --- | --- |
| `url` | string | **是** | 要访问的页面地址 |
| `proxy` | string | **是** | §2.1 |
| `profile` | string | 否 | §2.2 |
| `max_timeout` | integer | 否 | §2.3 |
| `debug` | boolean | 否（默认 `false`） | §2.4 |
| `include_response` | boolean | 否（默认 `false`） | `true` 才在响应里带 `page`（cleared page，见 §7.3 的 `Page`） |

### 成功响应

默认不回 `page`：

<!-- schema: ClearanceResponse -->
```json
{
  "cf_clearance": "kP9m…xQ2",
  "cookies": [
    {
      "name": "cf_clearance",
      "value": "kP9m…xQ2",
      "domain": null,
      "path": "/",
      "expires": 1765090812,
      "http_only": true,
      "secure": true
    },
    {
      "name": "__cf_bm",
      "value": "a1b2c3…",
      "domain": "lionairthai.com",
      "path": "/",
      "expires": 1764486912,
      "http_only": true,
      "secure": true
    }
  ],
  "cookie_header": "cf_clearance=kP9m…xQ2; __cf_bm=a1b2c3…",
  "profile": "chrome-158-windows",
  "user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36",
  "proxy_host": "direct",
  "attempts": 1,
  "started_at": 1764486012345,
  "finished_at": 1764486026789,
  "duration_ms": 14444,
  "queue_wait_ms": 1200,
  "max_timeout_applied": 60000
}
```

`include_response: true` 时在同一形状上多一个 `page` 键（结构同 §7.3）。同一个开关也作用于
**错误路径**：`not_a_challenge_page` 时（§9）`details.page` 就是服务手里那份页面；其余错误码不带这个键。

| 字段 | 类型 | 含义 |
| --- | --- | --- |
| `cf_clearance` | string | **clearance**，即 `cf_clearance` cookie 的值。保证同时出现在 `cookies` 里（两者同源，不会互相矛盾） |
| `cookies` | `Cookie[]` | 结构化 cookie 列表，见下表 |
| `cookie_header` | string | 现成可塞进 `Cookie:` 头的一行：`name=value; name=value`，顺序与 `cookies` 一致 |
| `page` | `Page` | 仅 `include_response: true` 时出现 |
| 其余 | — | 同 §5 的公共字段 |

<!-- schema: Cookie -->
```json
{
  "name": "cf_clearance",
  "value": "kP9m…xQ2",
  "domain": null,
  "path": "/",
  "expires": 1765090812,
  "http_only": true,
  "secure": true
}
```

| 字段 | 类型 | 含义 |
| --- | --- | --- |
| `name` / `value` | string | cookie 名与值 |
| `domain` | string \| `null` | cookie 的 `Domain` 属性原值（**无前导点**，库会剥掉）。**host-only cookie（没有 `Domain` 属性）为 `null`** —— 这时它只对精确的那个 host 有效。调用方把它写进自己的 jar 时，`null` 要按 host-only 处理，不要自己补父域 |
| `path` | string \| `null` | `Path` 属性；`null` = 浏览器默认路径推导（RFC 6265 §5.1.4），即「不含 `/` 时取目录」 |
| `expires` | integer \| `null` | 过期时刻，**毫秒 epoch**；会话 cookie 为 `null` |
| `http_only` / `secure` | boolean | 对应 `HttpOnly` / `Secure` 属性 |

**`cookies` 的范围**（`research/01` §Q4）：以 cleared page 的 URL 为主体做 RFC 6265 选择 ——
**同 host + 路径匹配 + 未过期**；子域 cookie 只有带 `Domain` 覆盖时才出现；跨域一条不给
（`challenges.cloudflare.com` 下的绝不在里面）。`cf_clearance` 通常是 host-only（`domain: null`）+
`path: "/"`，**换子域就用不上**。若 cleared page 被重定向到别的域，返回的就是那个域的 cookie。

**不做扁平 dict**：04a 工单问「结构化列表 + 扁平 dict 两种都给？」，定稿只给结构化列表 +
`cookie_header`。扁平 dict 丢掉 domain/path/expires，调用方会误以为可以跨域用。

---

## 7. `POST /clearance/from-response`

把调用方**自己发出的请求撞到的 challenge page**（连 url、状态、HTML、`Set-Cookie`）交给服务，
整链跑完：替调用方提交 **clearance form**，交回源站随后的响应与新 clearance。

GET 触发（403）还是 POST 触发（429）都收——端点不在乎你是用什么动词撞到的，只看 `html` 是不是
挑战页。与 `/clearance` 的分工：那个是「服务自己 GET」，只收 `url`；这个是「页面我已经有了」，
收 `html`。

### 7.1 请求

<!-- schema: FromResponseRequest -->
```json
{
  "url": "https://shield.lionairthai.com/shield/verify?d=…&__cf_chl_f_tk=…",
  "html": "<!DOCTYPE html><html><head><title>Just a moment…</title>…",
  "status": 429,
  "set_cookies": [
    "__cf_bm=…; path=/; expires=Wed, 09 Dec 2026 12:00:00 GMT; domain=.lionairthai.com; HttpOnly; Secure",
    ".AspNetCore.Antiforgery.=…; path=/; secure; samesite=strict; httponly"
  ],
  "referrer_policy": "strict-origin-when-cross-origin",
  "proxy": "http://user:pass@proxy.example.com:8080",
  "profile": "chrome-158-windows"
}
```

| 字段 | 类型 | 必需 | 含义 |
| --- | --- | --- | --- |
| `url` | string | **是** | 调用方那次请求的**最终**地址（含 query、含 `__cf_chl_*`）。它决定 cookie 落到哪个域、clearance form 的 `action` 以什么为基址、上报给 CF 的页面地址 |
| `html` | string | **是** | 429/403 响应的**原始 body**（不 trim、不解压后重压、不解 base64、不是 HAR） |
| `set_cookies` | string[] | **是** | 那次导航收到的**全部** `Set-Cookie` 头**原样**（含重定向链上一路下来的），每条一个数组元素。缺 → `400 missing_set_cookies` |
| `status` | integer | 否（默认 `403`） | 原响应状态码。**挑战页分支不读它**；只在 HTML 不是挑战页时用来区分「源站挡住了」与「根本没被挑战」 |
| `referrer_policy` | string | 否 | 原响应的 `Referrer-Policy` 头；缺 = 浏览器默认，见 §5 |
| `proxy` | string | **是** | §2.1 |
| `profile` | string | 否 | §2.2 |
| `max_timeout` | integer | 否 | §2.3 |
| `debug` | boolean | 否（默认 `false`） | §2.4 |
| `include_response` | boolean | 否（默认 **`true`**） | `false` 可以关掉 `page` |

规则：

- **`set_cookies` 必填**（本端点新增的 `missing_set_cookies` 是这个契约里唯一因「宁可拒绝也不
  静默跑一条可能白跑的 11 s + 225 MiB 链」而设的必填项）。缺了，库仍能跑，但 jar 从空开始、
  返回的 cookie 集会缺历史项，服务无法声称「返回完整 cookie 集」。数组可以为空 `[]`
  （那次导航确实没种 cookie），但**键必须出现**。
- **不接受** `method`、请求 `body`、任意请求头、调用方自己的 UA：库没有这些入口，UA 由 profile 决定。
- 输入的 429 页**有时效且不可重发**：上面所有错误都应重新发起原始 POST 拿新的 429，而不是
  重发同一页（§11：本端点上事后错误一律 `retry_with: "refetch_input"`）。
- `status` 的默认值 `403` 只为省字段：它只在非挑战页时参与判断，给错最多让 `details.upstream_status`
  失真，不影响能否解出。

### 7.2 成功响应

**默认回 `page`** —— 这是本端点存在的理由：调用方要的是「过了盾之后源站回了什么」。

**抓包里的理想情况**（06a 第 6 步的观察项）：

<!-- schema: FromResponseResponse -->
```json
{
  "cf_clearance": "kP9m…xQ2",
  "cookies": [
    {
      "name": "cf_clearance",
      "value": "kP9m…xQ2",
      "domain": null,
      "path": "/",
      "expires": 1765090812,
      "http_only": true,
      "secure": true
    },
    {
      "name": "__cf_bm",
      "value": "a1b2c3…",
      "domain": "lionairthai.com",
      "path": "/",
      "expires": 1764486912,
      "http_only": true,
      "secure": true
    },
    {
      "name": ".AspNetCore.Antiforgery.",
      "value": "…",
      "domain": null,
      "path": "/",
      "expires": null,
      "http_only": true,
      "secure": true
    }
  ],
  "cookie_header": "cf_clearance=kP9m…xQ2; __cf_bm=a1b2c3…; .AspNetCore.Antiforgery.=…",
  "page": {
    "url": "https://shield.lionairthai.com/shield/verify?d=…&verify=…",
    "status": 200,
    "html": "<!DOCTYPE html><html>…<script>window.location.replace(\"https://search.lionairthai.com/…/Get/ShieldToken?verify=…\");</script>…",
    "truncated": false,
    "html_bytes": 3557
  },
  "profile": "chrome-158-windows",
  "user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36",
  "proxy_host": "http://proxy.example.com:8080",
  "attempts": 1,
  "started_at": 1764486012345,
  "finished_at": 1764486026789,
  "duration_ms": 14444,
  "queue_wait_ms": 0,
  "max_timeout_applied": 60000
}
```

> **`page.status` 可能是 4xx/5xx，`html` 里是否出现 `window.location.replace(...?verify=...)` 是
> 观察项不是断言。** `page` 是源站对 **clearance form 那次 POST** 的响应（跟随重定向后的终点，
> 301/302/303 后改 GET），它的状态码与内容**不由本服务保证**：`accept_clearance` 只要拿到
> `cf_clearance` 就算通过，含 429/404（`src/session/challenge_page.rs` 的 `accept_clearance`，回归测试明确列了
> `TOO_MANY_REQUESTS`）。POST 触发的场景下源站收到的是**表单 POST** 而不是调用方原始的 body，
> 回 405/错误页/排队页都是可能的。上面的 200 + `?verify=` 是 2026-11-30 抓包里的理想情况，
> 06a/06b 要**记录**它是否出现，但 harness **不能**把它写成必过 —— 否则会把能力边界误报成服务 bug。
> **成功 = `cf_clearance` 非空**；`page` 是附赠的证据，不是承诺。

**`page.truncated: true` 的例子**（源站回了超大页面）：

<!-- schema: FromResponseResponse -->
```json
{
  "cf_clearance": "kP9m…xQ2",
  "cookies": [
    {
      "name": "cf_clearance",
      "value": "kP9m…xQ2",
      "domain": null,
      "path": "/",
      "expires": 1765090812,
      "http_only": true,
      "secure": true
    }
  ],
  "cookie_header": "cf_clearance=kP9m…xQ2",
  "page": {
    "url": "https://www.example.com/big",
    "status": 200,
    "html": "…前 2 MiB 的字符…",
    "truncated": true,
    "html_bytes": 31457280
  },
  "profile": "safari-26-ios",
  "user_agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6.3 Mobile/15E148 Safari/604.1",
  "proxy_host": "direct",
  "attempts": 2,
  "started_at": 1764486012345,
  "finished_at": 1764486045678,
  "duration_ms": 33333,
  "queue_wait_ms": 400,
  "max_timeout_applied": 60000
}
```

### 7.3 `Page`

<!-- schema: Page -->
```json
{
  "url": "https://www.lionairthai.com/",
  "status": 200,
  "html": "<!DOCTYPE html>…",
  "truncated": false,
  "html_bytes": 3557
}
```

| 字段 | 类型 | 含义 |
| --- | --- | --- |
| `url` | string | clearance form POST **跟随重定向后**的最终地址 |
| `status` | integer | 源站对那次 POST 的状态码。**可能是 4xx/5xx** |
| `html` | string | 那份响应的 HTML。**按字符数**上限 2 MiB（`2_097_152` 个 `char`），超则截断到最近的字符边界 |
| `truncated` | boolean | 仅在截断时出现且为 `true`；未截断时**缺席** |
| `html_bytes` | integer | 仅在截断时出现：**原始** HTML 的字节大小（截断前的 `html.len()`） |

规则：

- **`html` 上限 2 MiB 按字符数**，不按字节：在 UTF-8 的字符边界截，不切出半个字符。
  截断发生在**服务层**（库交回的 `Clearance.page.html` 是完整 `String`）。
- **`page` 不带响应头**：库的 `PageDocument` 不存 header map（`src/http/requests.rs:51-57`），
  `cf-mitigated`、`Set-Cookie` 原文、`content-type` 都没有。契约不许愿。
- **`page` 不是「原始请求的重放」**：它是 clearance form 的响应。见 §8 第 ③ 条。

---

## 8. 调用方接入约束

三条**写死**，接入本服务的调用方必须遵守；违反任何一条，交回的凭证都会静默失效。

**① 后续请求的 `User-Agent` 必须逐字等于响应里的 `user_agent`。**
`cf_clearance` 与 turnstile token 都绑 **出口 IP + UA**（实测：带 cookie 换 UA → 403，
`research/03b`）。响应里 `profile` 与 `user_agent` **总是同时出现**；**换 profile = 丢弃旧
clearance/token**。调用方写死的 UA（如 `Chrome/150 Windows`）必须改掉，改用服务交回的值。
同理，后续请求必须走**与 `proxy` 相同的出口**（`proxy_host` 供核对）。

**② 触发判断用 `cf-mitigated: challenge` 响应头或页面特征，不要用状态码。**
GET 触发的 challenge page 通常是 403，表单 POST 触发的可以是 429；反过来 403/429 也可能是
站点自己的应用层拒绝。**不要**把「429 = 撞盾」当触发表则。另外**本服务的 429 永远是
`queue_full`**（body 里有 `code`，不带 `cf-mitigated`）—— 把它当成 CF 的盾会把我们的 JSON
错误页再喂回 `/clearance/from-response`（§14）。

**③ `from-response` 不重放原始 POST；交回的是 clearance form 的响应；输入的 429 页有时效且不可重发。**
库没有调用方原始请求的 method/body/headers，源站收到的是**表单 POST**（body 是 CF 现生的
form 字段）。正确表述是「替调用方把 clearance form 交上去，交回源站随后的响应 +
`cf_clearance`」。`page.status` 可能是 4xx/5xx。那份 429 页绑着 `__cf_chl_*` / `cITimeS` 的
时间戳，过期就得重新发原始 POST —— **收到任何错误都应重新发起原始 POST 拿新的 429**，而不是
重发同一页。重试只认 本文件 的 `retryable` + `details.retry_with`，不认状态类。

---

---

## 9. 错误响应的形状

所有非 2xx 响应，以及本服务自己产生的 4xx/5xx，**只有一个 body 形状**：

```json
{
  "error": {
    "code": "not_a_challenge_page",
    "message": "the page answered HTTP 200 without a challenge page",
    "retryable": false,
    "details": {
      "upstream_status": 200,
      "retry_with": "none",
      "request_id": "8f3c2a1b9d4e5f60"
    }
  }
}
```

规则：

- `code` 是**闭集**：只能取 §10 表里的值。服务端不得在运行时发明新 code；`#[non_exhaustive]`
  的错误映射落到 default 分支时用 `internal_error`，并把原始错误写日志（§10、§18）。
- `message` 是**给人看的**，不含机器可解析信息；**永不含**：proxy 凭据、turnstile token、
  `cf_clearance` 的值、页面 HTML。服务端自己拼 message（模板 + 脱敏后的库错误链），
  例外见 §10 的 `unsupported_challenge`。
- `retryable` 是**严格语义**：「把这一次请求**原样重发**有可能成功」。
  它不等于「这个错误是临时的」。尤其 `/clearance/from-response` 有特殊规则（§11）。
- `details` 可以缺席，但字段名一旦出现就按 §10 的明细表解释。它承载结构化信息（上游状态码、
  失败 stage、可用 profile、等待毫秒数），避免调用方正则解析 `message`。
- **唯一的例外是 `details.page`**：`not_a_challenge_page` 且请求带了 `include_response: true`
  时，服务把手里的那份页面原样放进 `details.page`（形状同 §7.3 的 `Page`，含 2 MiB 截断规则）。
  `POST /clearance` 上它是服务自己 GET 到的那一页：调用方若只是想要页面源码，不必再发一次
  请求——而那次重发的出口与 UA 都可能与刚才不同。`POST /clearance/from-response` 上它是
  **你刚传进来的 `html`**（该端点默认就开着 `include_response`，用 `false` 可以省下这次回显），
  对你没有新信息。不带 `include_response` 时这个键不出现，`message` 仍然不含页面内容。
- `Content-Type: application/json; charset=utf-8`。**没有 HTML 错误页**，包括 404/405 与
  框架自己产生的拒绝（body 超限、JSON 语法错）。
- `request_id` 与 07a 的 `X-Request-Id` 同值，便于把响应和日志对上。
- 成功响应的 HTTP 状态码恒为 2xx；**上游/源站的状态码只出现在 body 里**（`from-response`
  的 `page.status`，或本文件 `details.upstream_status`），绝不用它决定本服务的状态码
  （依据 `research/01` §Q3：clearance form 的响应可能是 4xx/5xx）。
- **JSON 字段名一律 snake_case；HTTP 头名保持惯例大小写。由 04a 定。**

---

## 10. 错误码表

`retryable` 一列给的是 `/turnstile` 与 `/clearance` 上的取值；`/clearance/from-response`
的差异见 §11。「出现端点」一列让调用方知道某个 code 根本不该从某个端点出现。

| `code` | HTTP | `retryable` | 含义 | 调用方该怎么做 | 出现端点 |
| --- | --- | --- | --- | --- | --- |
| `invalid_request` | 400 | `false` | 请求不能被解释：缺字段、类型错、JSON 语法错、`page_source=blank` 却没给 `sitekey`、`html` 为空串。`details.field` 指到出问题的字段 | 改请求。重发同样的请求不会有别的结果 | 全部 |
| `proxy_required` | 400 | `false` | `proxy` 缺席、为 `null`、为空串。服务不设默认代理，直连必须显式写 `"direct"`（`docs/adr/0002`） | 传 `proxy`。这是契约里唯一不接受「省略即默认」的字段 | 全部 |
| `invalid_proxy` | 400 | `false` | `proxy` 有值但不符合 §16 的规范化规则：scheme 不在四个之内、缺端口、带 path/query、非法字符 | 修 proxy 字符串。**不要**指望服务"猜"你的意思 | 全部 |
| `unknown_profile` | 400 | `false` | `profile` 的名字不在本副本内置的 profile 里。`details.available_profiles` 列出可用名字 | 从 `GET /` 或 `details` 里挑一个名字。**不接受文件路径**：服务不打开调用方指定的任意资源（理由同 §16） | 全部 |
| `missing_set_cookies` | 400 | `false` | `/clearance/from-response` 缺 `set_cookies`。缺了就无法承诺返回完整 cookie 集（`research/01` §Q1） | 把那次导航的全部 `Set-Cookie`（含重定向链上的）原样带上 | `from-response` |
| `unauthorized` | 401 | `false` | 服务配置了 `CFSOLVE_SERVER_TOKEN`，而请求没带或带错 `Authorization: Bearer`（§13） | 加 token。响应带 `WWW-Authenticate: Bearer` | 全部（`/health`、`/ready` 除外） |
| `not_found` | 404 | `false` | 路径不存在（框架层） | 检查路径；路径前缀由 04a 定 | 全部 |
| `method_not_allowed` | 405 | `false` | 路径存在但方法不对（框架层）。`Allow` 头给出允许的方法 | 换方法 | 全部 |
| `payload_too_large` | 413 | `false` | 请求 body 超过上限（默认 4 MiB；`html` 是主要体积来源） | 先确认你给的是响应原始 body，不是编码后的 base64 或 HAR | 全部 |
| `not_a_challenge_page` | 422 | `false` | 输入不是 CF 的 challenge page：`Blocked{status}`（非 2xx 且不像挑战页）与 `NotChallenged`（2xx 且不像挑战页）**合并**成这一个 code。请求带 `include_response: true` 时，`details.page` 带回服务手里的那份页面（§9）：`/clearance` 上是服务自己 GET 到的，`/clearance/from-response` 上是传入的 `html`，`/turnstile` 没有这个开关。`details.upstream_status` 是源站状态码（2xx 即 `NotChallenged`）。CF 改版导致页面里再也找不到那一条 orchestrator 路径时也落这里（`src/challenge/orchestrator.rs:52-76` 的 `Ok(None)` 分支） | 别重发。① 你抓的可能是应用自己的 403/429（`details.upstream_status` 会露馅）；② 若确实是 CF 页面，就是本仓库跟不上这次改版 —— 报给运维，别重试 | `clearance`、`from-response`、`/turnstile`（仅非 2xx 的 `Blocked`） |
| `challenge_page_not_cleared` | 422 | `false` | `/turnstile` 撞到了 challenge page（`Error::Challenged{status}`，`src/session/widget.rs:176`，只可能由 `Expect::Widget` 产生）。`details.upstream_status` 是那次 403/429 | **换成 `POST /clearance`**（GET 触发）或 `POST /clearance/from-response`（POST 触发），并把 `details.upstream_status` 那一次的 `Set-Cookie` 一并带上。重发 `/turnstile` 不会变好 —— 这就是 `retryable: false` 的含义 | 只有 `/turnstile` |
| `queue_full` | 429 | `true` | 有界队列已满（默认 32 个在等），请求被立即拒绝，**没有开始 solve** | 按 `Retry-After` 退避，或换 proxy / 换副本。`details.queue_depth` 给当前队列深度 | 全部 |
| `internal_error` | 500 | `true` | 服务自身故障、未识别的错误变体（§18 的 default 分支），或**库的程序分析失败但 `cf_build` 没变**（`Error::Analysis`：程序到了、也解析了，但它要的字段不在里面，见 §17） | 原样重发 1 次 —— 服务内部已经重试过 1 次（§15）。仍失败就带着 `request_id` 报运维 | 全部 |
| `internal_storage_error` | 500 | `false` | 调试产物落盘失败（`Error::Sink`）。只在按需开启产物时可能出现（07b） | 同上；这是服务端故障，不是你的输入问题 | 全部 |
| `unsupported_challenge` | 501 | `false` | **CF 换了构建，这个挑战本仓库不认识**：脚本解析失败、`Form::recover/resolve` 失败（新构建、表单不再是 urlencoded）、页面没有 widget 容器/loader。`src/error.rs` 的兜底（`Error::Unsupported`），以及程序分析失败**但本次 solve 观测到的 build 与最近一次成功 solve 的 build 不同**时的归类（见 §17）。build 没变的那种归 `internal_error` | 别重发，别换 proxy。**这是「该升级 profile / 该升级库」的信号**，报给运维。`message` 是**库的原始错误链**（只脱敏凭据），供 07b 做「新出现的 reason」告警 | 全部 |
| `upstream_unreachable` | 502 | `true` | 传输层失败：连接、超时、截断的响应体（`Error::Network`，`src/error.rs`）。实测约 1/3 的 `challenges.cloudflare.com` 连接会以 `unexpected EOF` 失败（`docs/usability-test-2026-11-30.md:130-140`） | 原样重发（服务内部已经重试过 1 次，见 §15）。连续多次就要怀疑 proxy 本身 | 全部 |
| `cloudflare_rejected` | 502 | `true` | CF 拒绝了提交的回答（`Error::Rejected{stage}`）。`details.stage` ∈ `initial`/`probes`/`interaction`/`orchestrator`/`clearance`；`stage=clearance` 时答案已被拒，重试价值最低 | 原样重发 1 次；`stage=clearance` 时更应该换 profile 或换 proxy | 全部 |
| `clearance_submit_unknown` | 502 | `false` | **已经把 clearance form 提交出去，但不知道源站有没有收到/接受**：`Stage::Clearance` 之后任一失败（form POST 的传输错误、form 解析不出、`cf_clearance` 没下发）。`details.stage = "clearance"` | **绝不原样重发**。这一发对源站可能已有副作用（是签到/下单类 POST 时尤其如此）。要么当作失败处理，要么先自己用现有 cookie 探一下源站现状再决定 | `clearance`、`from-response` |
| `queue_timeout` | 503 | `true` | 已入队，但排队超过上限（默认 30 s）仍未拿到槽位，请求被放弃，**没有开始 solve**。`details.waited_ms` | 按 `Retry-After` 退避或换 proxy/副本。排队 90 s 后才告诉你失败对谁都没好处，所以这里提前放弃（`research/02` §6） | 全部 |
| `shutting_down` | 503 | `true` | 进程正在优雅退出（收到 SIGTERM），不再接新请求 | 按 `Retry-After` 退避，别挑剔 | 全部 |
| `solve_timeout` | 504 | `true` | 超时（`max_timeout`）在**提交 clearance form 之前**触发。`details.stage` 给最后一次已知 stage；`details.attempts` | 原样重发。注意响应返回时进程内可能仍有反混淆在跑 ≤ 3 s、占 ~225 MiB（`research/02` §5），**不要**据此认为服务已空闲 | 全部 |

`shutting_down` 只有在 08 实现了优雅 drain 时才允许出现；不做 drain 就不要定义这个 code
（宁可让连接直接断，也不要给出错误的状态码）。

### `details` 明细

| 键 | 出现在 | 含义 |
| --- | --- | --- |
| `request_id` | 全部 | 与 `X-Request-Id` 同值（07a） |
| `retry_with` | 全部 | `same_request` / `refetch_input` / `none`，见 §11。**唯一需要机器读的重试指示** |
| `attempts` | 任何开始过 solve 的错误 | 本次请求实际发起的 solve 次数，`1` 或 `2`。排队/鉴权/校验类错误**不带**这个键（没开始过） |
| `stage` | `cloudflare_rejected`、`clearance_submit_unknown`、`solve_timeout`、`upstream_unreachable` | 失败时已进入的 stage；从未进入任何 stage（导航期失败）时**缺席** |
| `upstream_status` | `not_a_challenge_page`、`challenge_page_not_cleared` | 源站/CF 那次响应的状态码 |
| `field` | `invalid_request`、`missing_set_cookies`、`payload_too_large` | 出问题的请求字段名 |
| `available_profiles` | `unknown_profile` | 本副本可用 profile 名字的数组 |
| `proxy_host` | 任何通过 proxy 校验后发生的错误 | 脱敏后的 `scheme://host:port`，便于核对「是不是这个出口」 |
| `queue_depth` / `waited_ms` | `queue_full` / `queue_timeout` | 队列深度 / 实际等待毫秒 |
| `page` | `not_a_challenge_page`（仅请求带 `include_response: true`） | 服务停下时手里的那份页面（§7.3 的 `Page`，同样受 2 MiB 字符截断）：`/clearance` 上是服务自己 GET 到的，`/clearance/from-response` 上是传入的 `html`。前者用它就不必自己再 GET 一次 |

---

## 11. `retryable` 与 `retry_with`：一次请求被消费了没有

同一张码表，在 `/clearance/from-response` 上要读成另一个意思，原因是**它的输入是一次性的**：
那份 429 挑战页绑着 `__cf_chl_*` / `cITimeS` 之类的时间戳，过期就得重新发原始 POST 才拿得到新的
（`research/01` §Q1、`reviews/scope.md` 缺-6）。而它的最后一步是替调用方 `POST` 一份
clearance form 到源站（`src/session/challenge_page.rs:315`），重发一次就可能让源站再签一次
`verify`。所以：

| 情形 | `retryable` | `retry_with` | 调用方动作 |
| --- | --- | --- | --- |
| 请求**未被消费**就失败（`queue_full`、`queue_timeout`、`unauthorized`、`invalid_*`、`proxy_required`、`unknown_profile`、`missing_set_cookies`、`payload_too_large`、`not_found`、`method_not_allowed`、`shutting_down`） | `true`/`false` 按码表 | `same_request`（当 `retryable`）/ `none` | 原样重发或改请求 |
| `/turnstile` 或 `/clearance`，solve 已开始后失败（`upstream_unreachable`、`cloudflare_rejected`、`solve_timeout`） | `true` | `same_request` | 原样重发；这两个端点没有上游副作用 |
| `/clearance/from-response`，solve 已开始后失败（`upstream_unreachable`、`cloudflare_rejected`、`solve_timeout`、`not_a_challenge_page`、程序分析失败的 `internal_error`） | **`false`** | **`refetch_input`** | **不要**重发这一份 429 页。重新发起你原始那次 POST、拿到新的挑战页，再调一次。`not_a_challenge_page` 也走这条路：你大概抓到的是应用自己的 429/403，等它真的开始挑战再抓 |
| `/clearance/from-response`，`clearance_submit_unknown` | `false` | `none` | 见该 code：先探源站现状，别重发 |
| `internal_storage_error`、`unsupported_challenge` | `false` | `none` | 报运维。`unsupported_challenge` 在 `from-response` 上也是 `none` 不是 `refetch_input`：换一份新页面还是同一个 CF 构建，结果一样 |

**给 08 的硬性要求**：`retryable` 是 `(code, endpoint)` 的函数，不是 `code` 的函数；
`retry_with` 必须与 `retryable` 一起算出来，别让调用方去查表猜。校验脚本（04a 第 10 点）
要把「每个 code 在每个端点上的 `retryable`」纳入检查，因为这张表容易在实现里写漏。

### 5xx 与「按状态码重试」的调用方

调用方现有代码对 5xx 做 `@retry(tries=5)`（`reviews/scope.md` 缺-6）。本契约因此明说一句，
`API.md` 的「调用方接入约束」一节也要抄一遍：

> **重试只认 `retryable`，不认 HTTP 状态类。** 501/502 里既有该重发的（`upstream_unreachable`、
> `cloudflare_rejected`），也有绝不能原样重发的（`clearance_submit_unknown`）。按 5xx 重试会
> 触发 `clearance_submit_unknown` 场景下的重复提交。

---

## 12. 拒绝的优先级（同一请求命中多条规则时报哪个）

检查顺序固定，避免「队列满」掩盖「token 错」这类不可调试的结果：

1. 路由 → `not_found` / `method_not_allowed`
2. 鉴权 → `unauthorized`
3. body 体积 → `payload_too_large`
4. JSON/字段 schema → `invalid_request`
5. 字段语义 → `proxy_required` → `invalid_proxy` → `unknown_profile` → `missing_set_cookies`
   （`max_timeout` 越界不报错，按 04a 的 clamp 35 000–180 000 处理）
   → `debug: true` 但服务端没配 `DEBUG_ARTIFACTS_DIR` → `invalid_request`（`details.field: "debug"`）
6. 入队 → `queue_full`
7. 等待 → `queue_timeout`
8. solve
9. 退出中 → `shutting_down`（可在第 1 步之后任何时刻短路，已入队的请求正常跑完）

---

## 13. 鉴权

- `Authorization: Bearer <CFSOLVE_SERVER_TOKEN>`。
- 环境变量**未设置**：不鉴权，启动时打一条 WARN（一行：`CFSOLVE_SERVER_TOKEN unset; the API is open`）。
- 环境变量**已设置**：缺失或错误 → `401` + `code: unauthorized` + `WWW-Authenticate: Bearer`。
  比较用恒定时间比较；token 本身不进日志、不回显、不接受 query 参数形式。
- `/health`、`/ready` 与 `/metrics`**不鉴权**：探针和抓取器没法带 token，且它们不含任何 solve 能力。
- 空字符串的 `CFSOLVE_SERVER_TOKEN` 等同未设置，但要打 WARN 说明「配置为空，按未配置处理」——
  静默把鉴权关掉是最差的默认。

理由（`reviews/scope.md` §二 第 1 条）：服务是一个能把任意流量从**本机 IP** 发出的 open relay
（proxy 由调用方传），即便只在内网，最小鉴权也比没有强。

---

## 14. 队列与背压

### 数字（`research/02` §6）

| 配置（env） | 默认 | 含义 |
| --- | --- | --- |
| `MAX_CONCURRENCY` | `4` | 同时在跑的 solve 上限；瓶颈是内存（每次 170–225 MiB），不是 CPU |
| `QUEUE_DEPTH` | `32` | 在等（未开始）的请求上限，不含在飞的 4 个 |
| `QUEUE_WAIT_MS` | `30000` | 单个请求花在「等待」上的总预算 |
| `SOLVE_TIMEOUT_MS` | `60000` | `max_timeout` 的默认值；请求级参数可覆盖，clamp 35 000–180 000 |

### 语义

- **两个预算分开**：`QUEUE_WAIT_MS` 只管等待，`max_timeout` 只管 solve。`max_timeout` 从
  **拿到槽位那一刻**开始计时。这样任何一个失败都有唯一的 code（排队超时 = `queue_timeout`，
  solve 超时 = `solve_timeout`），不会出现两个超时竞态导致 code 不确定。
  最坏总延迟 = 30 s 排队 + 180 s solve。
- **同一副本内同 proxy 串行**，键见 §16。跨 proxy 并行，跨副本不保证（`map.md` 的
  Not yet specified）。
- **锁序：先 proxy 锁，后并发槽位。** 反过来会让 4 个槽位被「都在等同一个忙 proxy」的请求
  占满，而内存在空转；先拿 proxy 锁的代价只是让同键请求按到达顺序排队，这正是串行想要的。
  08 必须按这个顺序实现，并在测试里覆盖「同一 proxy 并发 3 个请求 → 墙上时间 ≈ 3 次 solve」。
- **队列满**：立即 `429` + `code: queue_full` + `retryable: true` + `Retry-After`。
  `Retry-After` 是**整数秒**，`clamp(ceil((queue_depth + 1) / MAX_CONCURRENCY × mean_solve_ms / 1000), 1, 60)`；
  `mean_solve_ms` 用指数滑窗，初值 12 000（`research/02` 实测 8–12 s 的上界）。
- **排队超时**：`503` + `code: queue_timeout` + `retryable: true` + `Retry-After`（同上式）。
  已入队的请求不必等满 30 s —— 那个数字是上限，不是承诺。
- **排队可观测性**：成功与失败响应都带
  - `X-Queue-Position`：入队时的位次，`0` = 直接拿到槽位；
  - `X-Queue-Wait-Ms`：从入队到拿到槽位的实际毫秒数（含等 proxy 锁的时间，所以它才是权威值；
    `X-Queue-Position: 0` 不保证「马上开始」，可能还在等同一 proxy 上的前一发）。
  入队时就被拒（`queue_full`）的请求没有这两个头，只有 `Retry-After` 与 `details.queue_depth`。
- **429 不歧义**：本服务的 429 **永远是 `queue_full`**（body 里有 `code`，且不带
  `cf-mitigated` 头），绝不是上游挑战页。调用方把「429 = 撞盾」当触发表则（`reviews/scope.md` 错-1
  描述的现状）在本服务上会把自己的过载当成 CF 的盾，把我们的 JSON 错误页再喂回
  `/clearance/from-response`。这一条必须在 `API.md` 里显式警告。

---

## 15. 重试边界与幂等性

### 服务内部重试（对调用方不可见，只影响 `attempts` 与耗时）

- 触发条件：`code ∈ {upstream_unreachable, cloudflare_rejected}`，或「库的程序分析失败」（映射为
  `internal_error`，见 §17），**且** `details.stage` 缺席或属于
  `{initial, probes, interaction, orchestrator}` **且** 剩余 `max_timeout` 预算 ≥ 8 000 ms。
  8 s 的来源：06a 实测每轮 solve 9–14 s（`research/06a-harness.md`），8 s 覆盖多数，又不至于让
  重试撞上 `max_timeout` —— 那样调用方拿到的是 `solve_timeout`，比第一发那个有信息量的错误更没用。
- 次数：**1 次**。间隔 250–750 ms 均匀抖动。
- 不重试：`Config`（`invalid_proxy`/`invalid_request`）、`Unsupported`、`Sink`、
  `internal_storage_error`，以及没有程序分析失败那一类的其它 `internal_error` —— 改参数才有用
  （`research/02` §6）。
- 重试**从头开始**：新 client、新 cookie jar、重新导航。cfsolve 没有「从断点续跑」的入口。
- 重试期间**继续持有 proxy 锁**：否则同一出口上会插进别人的 solve，撞上 CF 的并发策略。
- 预算不够（例如调用方给了 `max_timeout: 35000`，第一次尝试已经花了 25 s）就**不要**重试，
  直接把第一次的错误如实返回，`attempts: 1`。

### 重试**不**跨越的门槛：进入 `Stage::Clearance`

`Stage::Clearance` 是「报告 widget 完成、换回 clearance form」的那一发
（`src/session/channel.rs:53-54`、`src/session/challenge_page.rs:300`），它之前的每一步都还在
CF 的挑战流程里，重跑无害；它之后紧接着就是替调用方 `POST` 到**源站**的 clearance form
（`src/session/challenge_page.rs:315`），那一发在源站侧**有副作用**（签到、下单、`verify` 签发）。

因此：

- 进入 `Stage::Clearance`（含）之后的任何失败 → **不内部重试**，映射为
  `clearance_submit_unknown`（`retryable: false`），把「未知」如实说清楚。
- 这要求库把 stage 暴露在**所有**错误上，而不是只有 `Rejected`。现在
  `Error::Network(anyhow::Error)` 不带 stage（`src/error.rs:15-19`），而 `submit_form` 的失败
  只是 `.context("submitting the form")`（`src/http/requests.rs:205-209`），分类成 `Network`
  后无从判断它是不是「已经提交了」。库已实现：stage 挂在错误链上（`Error::stage()`），超时由 `Observe::stage` 回调报告。
- `Stage` 的 sticky 范围要覆盖 **`Stage::Clearance` 那一发之后的整段**
  （`src/session/challenge_page.rs:300-334`：form 解析、`submit_form`、`accept_clearance`），
  不只是 `submit_form` 本身。因为 `Form::recover` 失败（`:302`）与 `accept_clearance` 的
  `bail!("the clearance form set no cf_clearance cookie")`（`:362`）现在都会落进 `Unsupported`，
  而它们发生在副作用之后，绝不能允许调用方按「换个 profile 再试」处理。

### 调用方侧的三条义务（写进 `API.md` 的接入约束）

1. 重试只认 `retryable`，不认状态类（§11）。
2. `/clearance/from-response` 的输入是**一次性的**：收到任何错误都重新发起原始 POST 拿新的
   429 页，而不是重发同一份（`reviews/scope.md` 缺-6）。
3. 解盾用的 proxy 必须与后续取单用的 proxy 相同 —— `cf_clearance` 绑 IP + UA。服务无状态，
   不会（也不能）替调用方保管这个对应关系。

---

## 16. proxy 的规范化规则

契约层（04a 定字段类型；这里定**校验与规范化**）：

1. `proxy` **必填**。缺席 / `null` / 空串 → `400 proxy_required`。没有默认代理
   （`docs/adr/0002`）。
2. 直连哨兵：字符串 `"direct"`（小写 ASCII，逐字比较）。不要支持 `direct://`、`none`、
   `""` 之类的别名 —— 一个哨兵就够，多一个就多一种调用方猜错的形态。
3. 其余必须是 `scheme://[<user>:<pass>@]host[:port]`（无认证时省略 `user:pass@`），`scheme ∈ {http, https, socks5, socks5h}`。
   其它一切（`ftp://`、`ws://`、`socks4://`、`socks4a://`、拼错的 scheme）→ `400 invalid_proxy`。
   **这条校验必须由服务自己做**：wreq 对不认识的 scheme 是「静默忽略、退回直连」而不是报错
   （`vendor/wreq/src/proxy/matcher.rs:324-339` 返回 `None`，`:297-299` 于是就没有 proxy 规则），
   也就是说 `Proxy::all("ftp://…")` 会**成功建出 client 然后直连**。靠 wreq 报错是等不到的。
4. **端口必填**，四个 scheme 都一样，不接受隐式端口。原因：wreq 只给 socks 补 1080
   （`vendor/wreq/src/proxy/matcher.rs:341-345`），http/https 不补，行为不对称；而且端口缺省会让
   串行键（第 7 条）失去唯一性。
5. 不允许 path / query / fragment → `400 invalid_proxy`。
6. 凭据（`user:pass@`）允许，百分号编码交给 wreq 解码。凭据**永不**出现在：日志、
   `details.proxy_host`、串行键、任何回显字段。
7. **串行键** = 去掉凭据的 `scheme://host:port`（scheme 与 host 小写化）。`"direct"` 自成一个键。
   - 凭据不同但 `host:port` 相同的两个请求**共键**：出口 IP 相同，且同一个代理账号的并发额度
     也相同，串行是对的。
   - 随机代理网关（同一 `host:port`、每连接换 IP）在这个键下会被**串行化**。这是**预期行为**，
     必须在 `API.md` 里写明：想要每请求换 IP 的调用方，在本服务上拿不到「同一次 solve 内
     IP 稳定」的保证；而且 `cf_clearance` 绑 IP，换 IP 的 clearance 本来也没用。
   - `"direct"` 的请求互相串行：它们共用服务自己的出口 IP。
8. **不偷用环境代理**：服务启动时（在创建任何 client 之前）清空 `HTTP_PROXY` / `HTTPS_PROXY` /
   `ALL_PROXY`（大小写都清）。wreq 的 `auto_sys_proxy` 默认为真（`vendor/wreq/src/client.rs:199`、
   `:286`、`:484`），只有显式 `.proxy(...)` 才会关掉它（`:1003-1005`），所以 `"direct"` 的请求
   若不清理 env，会静默走容器里残留的代理，把 `cf_clearance` 绑到一个调用方不知道的 IP 上。
   启动日志要记一行「cleared N proxy env vars」，N=0 也要记 —— 让运维看得出这条防线生效了。
9. proxy 原样交给库（`Options.proxy`），服务**不重写**（不做凭据重拼、不做 scheme 替换）。
   要规范化的是串行键与回显，不是要发给 wreq 的字符串。

---

## 17. 版本字段

`GET /` 的 body 形状由 04a 定；这里定**三个字段各是什么**，这样「profile 过期」才有得排。

| 字段 | 值 | 语义 |
| --- | --- | --- |
| `version` | `CARGO_PKG_VERSION`，今天 `0.1.0` | **服务本体的构建版本**。行为（码表、队列语义）可能随它变 |
| `cfsolve_version` | 库版本，今天 `0.1.0` | **解盾库的版本**。今天与 `version` 相等，因为 server 是同 crate 的一个 bin（`Cargo.toml` 无独立包）；仍然分两个字段报，将来拆包时契约不用改 |
| `cf_build` | 例如 `"b9d4778be3d9"`，或 `null` | **本副本最近一次观测到的 api.js build**（`src/session/initial.rs:181` 那行进度文案里的值，来源 `src/embedding_page/extra_params.rs:104`）。`null` = 本副本自启动以来还没跑过任何走到 loader 的 solve。**不是**全局值：不要拿两个副本的 `cf_build` 做比较来判定版本 |

规则：

- `cf_build` 是**副本本地、最近一次**的观测值，天然滞旧；单次 solve 的权威 build 应放进该次
  成功响应（04a 的字段），`GET /` 的值只用于「这台机器上次见到的是哪个构建」。
- **不要**把契约版本塞进 `version`。若 04a 决定加契约版本，另开一个整数字段（例如 `api_version: 1`），
  不要重载 `version`。
- 字段拼写一律 snake_case（由 04a 定；`cf_clearance`、`max_timeout`、`set_cookies`、
  `cfsolve_version`、`cf_build` 同理）。HTTP 头名保持惯例大小写（`X-Request-Id`、`Retry-After`）。
- 排「profile 过期」时三个字段一起看：`cf_build` 变了而 `unsupported_challenge` 开始出现 →
  CF 换了构建；`cf_build` 没变而程序分析失败（`internal_error`）出现 → 先怀疑页面形态（不同站点、
  不同 embed 方式）或这一发响应的长尾形态，别急着怪 profile。
- **服务自己已经做这一步比较**：每次成功的 solve 记下它观测到的 build（进程内一个值，不跨请求影响
  结果，`docs/adr/0002` 仍成立），程序分析失败时拿本次 solve 观测到的 build 与它比 —— 不同则
  `unsupported_challenge`，相同或没有参照（刚启动、本次没走到 loader）则 `internal_error`。所以
  `unsupported_challenge` 已经不必靠人看 `cf_build` 才敢判「构建变了」。

---

---

## 18. 机器校验

契约由 **Rust 类型生成 OpenAPI**。手写 `openapi.yaml` 会与实现漂移，所以 YAML 是**产物**不是源。

- 契约类型在 `src/contract/`（feature `contract`），服务、harness 与校验脚本**共用**同一份类型；
  `server` feature 依赖 `contract`。schemars 不进默认依赖，`cargo build --no-default-features` 的库用户零成本。
- `examples/check_api_docs.rs`（`cargo run --example check_api_docs --features contract`）做三件事：
  1. 从 `cfsolve::contract::openapi()` 生成 `docs/api/openapi.yaml`；`--check` 模式比对已提交文件，漂移即失败（CI 可加）；
  2. 校验 `docs/api/*.md` 里每个 `<!-- schema: X -->` 标记下方的 JSON 示例能 `serde_json::from_value` 成对应类型 `X`，类型名不存在即失败；
  3. 校验 §10 码表首列的每个 `code` 都在 `ErrorCode` 枚举里，**双向**：表里有、枚举没有 → 文档虚构；枚举有、表里没有 → 未文档化。
- `retryable` × 端点矩阵由 `src/server/error_map.rs` 的单测 `the_retryable_matrix_follows_the_table` 与
  `from_response_errors_ask_for_new_input` 固定，矩阵的每一行都对应 §11 的一格。
- `GET /metrics` 是**纯文本**，不受上面第 2 条校验（它不是 JSON）。它的契约由 §4 的表与
  `src/server/metrics.rs` 的单测固定：`every_error_code_is_in_the_domain`（`error_total` 的取值域等于
  `ErrorCode` 枚举）、`the_exposition_parses_and_carries_the_gauges`（HELP/TYPE 行、名字、转义、
  `_bucket`/`_sum`/`_count` 组完整）。
- 06a harness 录到的真实响应体可用 `openapi.yaml` 校验（04a 第 10 点第 (4) 条），留待 06a 接入。

## 19. 配置（环境变量）

服务没有命令行参数，所有开关都是环境变量（`docs/deploy.md` 有部署视角的说明）。坏值**拒绝启动**并点名变量。

| 变量 | 默认 | 含义 |
| --- | --- | --- |
| `HOST` | `0.0.0.0` | 监听地址（IP） |
| `PORT` | `8080` | 监听端口 |
| `DEFAULT_PROFILE` | `chrome-158-windows` | 请求省略 `profile` 时用的名字；必须是启动时加载成功的内置 profile |
| `MAX_CONCURRENCY` | `4` | 同时在跑的 solve 上限（§14） |
| `QUEUE_LIMIT` | `32` | 在等槽位的请求上限（§14） |
| `QUEUE_TIMEOUT_MS` | `30000` | 排队预算（§14），clamp 0–3 600 000 |
| `SOLVE_TIMEOUT_MS` | `60000` | `max_timeout` 的默认值（§2.3），clamp 35 000–180 000 |
| `LOG_LEVEL` | `info` | 结构化 JSON 日志的 `RUST_LOG` 风格过滤；没有格式开关。每条指令必须点名 level（`info`、`info,cfsolve=debug`），裸标识符**拒启**：`EnvFilter` 会把 `bogus` 当 target 名，服务于是看起来健康却一行日志都不写 |
| `CFSOLVE_SERVER_TOKEN` | 未设 | Bearer token（§13）。未设 = 不鉴权 + 启动 WARN；设成空串 = 按未设处理并 WARN |
| `DEBUG_ARTIFACTS_DIR` | 未设 | 请求带 `debug: true` 时的产物目录（§2.4）。未设 = 该请求 `400 invalid_request`；设成空串 = 按未设处理 |
| `DEBUG_ARTIFACTS_KEEP` | `20` | 环形保留最近 N 次调试产物（按完成时间），范围 1–1000，越界**拒启** |

启动时服务清空 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY`（大小写都清），并记一行日志 `cleared proxy environment variables`
（N=0 也记）。全部内置 profile 在启动时 `Browser::read` + `verify`，任一失败拒绝启动。

## 附：版本

| 字段 | 值 |
| --- | --- |
| `openapi.info.version` | `1`（契约版本，不兼容变更时才升） |
| `GET /` 的 `version` / `cfsolve_version` | 构建版本（`CARGO_PKG_VERSION`），今天相等 |
