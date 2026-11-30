# API 契约（一）：端点、输入、成功响应

**状态**：定稿，由 [04a](../../.scratch/cfsolve-server/issues/04a-grilling-endpoint-shape.md) 产出。
本文档是**可以照着写代码**的契约正文：六个端点的路径、输入字段、成功响应形状、调用方接入约束、
以及机器校验的安排。错误码、背压、鉴权、重试边界、proxy 规范化在
[errors-and-backpressure.md](errors-and-backpressure.md)（下称 **E\&B**），本文不重开。

依据：`research/01` §「对 API 契约的含义」（`url`/`html`/`set_cookies` 的必需性与返回值能承诺的三项）、
`research/02` §6（超时与队列数字）、`docs/adr/0001`（自研 REST，不兼容 FlareSolverr）、
`docs/adr/0002`（无状态，`proxy` 必填）。

**命名**：JSON 字段名一律 snake_case；HTTP 头名保持惯例大小写（`X-Request-Id`、`Retry-After`、
`WWW-Authenticate`、`Authorization`）。每个 JSON 示例上方的 `<!-- schema: X -->` 标记指明它对应的
Rust 契约类型（见 §9），校验脚本会拿它去对 schema。

---

## 目录

1. 端点总览
2. 公共输入字段：`proxy`、`profile`、`max_timeout`
3. `GET /`：版本与 profile 发现
4. `GET /health` 与 `GET /ready`
5. `POST /turnstile`
6. `POST /clearance`
7. `POST /clearance/from-response`
8. 调用方接入约束
9. 机器校验

---

## 1. 端点总览

七个端点，**没有 `/v1` 前缀**（`docs/adr/0001`）。路径直接挂在根上。

| 方法与路径 | 用途 | 成功 | 鉴权 |
| --- | --- | --- | --- |
| `GET /` | 版本、`cf_build`、内置 profile 列表（含 UA） | `IndexResponse` | 是 |
| `GET /health` | liveness，常量 body | `HealthResponse` | **否**（探针豁免） |
| `GET /ready` | readiness：profile 加载数、队列深度、在飞数 | `ReadyResponse` | **否** |
| `GET /metrics` | Prometheus 文本 exposition（07b，**不是 JSON**） | 纯文本 | **否** |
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
- 错误响应一律是 E\&B §1 的 `{"error": {...}}`，本文不重复。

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

规范化、串行键、env 代理清理的完整规则在 E\&B §8。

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
| 含义 | **一次 solve 的总预算**，从**拿到槽位那一刻**起算。与排队预算（`QUEUE_WAIT_MS`，默认 30 s）**分开**，见 E\&B §6 |
| 默认 | `60000`（可被 env `SOLVE_TIMEOUT_MS` 覆盖） |
| clamp | `35000`–`180000`（下限来自每请求 30 s 硬超时，上限来自 challenge 路径 8–9 串行请求的理论值） |
| `0` / 负数 / `null` | 视同省略 → 用默认 |
| 超出范围 | **不报错**，clamp 到边界，并在响应里回显 `max_timeout_applied`（实际生效的毫秒数） |

响应里的 `max_timeout_applied` **总是出现**（含未传时 = 默认值），调用方不用自己复算 clamp。

### 2.4 `debug`（布尔，可选，默认 `false`）

只对**这一次请求**把调试产物写到服务端的 `DEBUG_ARTIFACTS_DIR/<request_id>/`（07b）。服务端没设
那个目录却传 `true` → `400 invalid_request` + `details.field: "debug"`，**不静默忽略**。
`DEBUG_ARTIFACTS_KEEP`（默认 20）按完成时间留最近 N 次。产物不经响应体返回（08 定稿于
`docs/api/API.md` §2.4）。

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
  真值，见 E\&B §10.2。在那之前排「profile 过期」只能靠 `unsupported_challenge` 告警（07b）。
- **单次 solve 的 `cf_build` 不进成功响应**：公共字段清单里没有它。E\&B §9 说的「单次 solve 的
  权威 build 应放进该次成功响应」是 04a 之前的建议，04a 定稿的公共字段不含此项；若将来要加，
  来源是同一个 `Observe` 钩子，作为**可选字段**追加，不破坏兼容。
- 默认 profile 是哪一个，`GET /` **不报**：调用方传名字就是那个，不传就是 env 的那个；想知道
  env 值请看启动日志（07a）。

---

## 4. `GET /health` 与 `GET /ready`

两个探针，**都不鉴权**（探针带不了 token），都**不做 canary**（07a：liveness 会被 CF 拖死）。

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
| `inflight` | 当前持有槽位、正在 solve 的请求数（不含超时后的取消尾巴，那是 07b 的 `cancelled_inflight`） |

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
| `attempts` | integer | 实际发起的 solve 次数，`1` 或 `2`（服务内部重试 1 次，E\&B §7） |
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

**只支持 GET 导航，不加 `method` 参数。** 库的 `clear()`/`solve()` 固定走 GET，`FetchedPage`
没有 method/body 入口。POST 触发的挑战必须走 `/clearance/from-response`。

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

`include_response: true` 时在同一形状上多一个 `page` 键（结构同 §7.3）。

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
  重发同一页（E\&B §3：本端点上事后错误一律 `retry_with: "refetch_input"`）。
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
> `cf_clearance` 就算通过，含 429/404（`src/session/challenge_page.rs:347-364`，回归测试明确列了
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
错误页再喂回 `/clearance/from-response`（E\&B §6）。

**③ `from-response` 不重放原始 POST；交回的是 clearance form 的响应；输入的 429 页有时效且不可重发。**
库没有调用方原始请求的 method/body/headers，源站收到的是**表单 POST**（body 是 CF 现生的
form 字段）。正确表述是「替调用方把 clearance form 交上去，交回源站随后的响应 +
`cf_clearance`」。`page.status` 可能是 4xx/5xx。那份 429 页绑着 `__cf_chl_*` / `cITimeS` 的
时间戳，过期就得重新发原始 POST —— **收到任何错误都应重新发起原始 POST 拿新的 429**，而不是
重发同一页。重试只认 E\&B 的 `retryable` + `details.retry_with`，不认状态类。

---

## 9. 机器校验

契约由 **Rust 类型生成 OpenAPI**（用户定）。手写 `openapi.yaml` 会与实现漂移，所以 YAML 是
**产物**不是源。

### 9.1 契约类型放哪

- 契约类型（请求/响应结构体 + derive）放 **lib 内 feature 门控模块**：`src/contract.rs` 或
  `src/contract/`，feature 名 **`contract`**。bin（`cfsolve-server`）、06a harness 与校验脚本
  **共用**同一份类型 —— 服务实现、harness 断言、文档校验三处不会漂移。
- **schemars/utoipa 不进默认依赖**：`contract` 是可选 feature（`contract = ["dep:schemars"]`
  或 `["dep:utoipa"]`），`default = ["internals"]` 不变。`cargo build --no-default-features`
  的库用户零成本；CI 的 `--all-features` 会把它编一遍。
- 这与 08 设计（`research/08-server-design.md` §1.5）里 axum 的 `server` feature 同样的处理：
  服务模块在 `src/server/`（`server` feature），契约类型在 `src/contract.rs`（`contract` feature），
  `server` feature **依赖** `contract`（`server = ["contract", "dep:axum", …]`），这样 bin 里
  `use cfsolve::contract::TurnstileRequest` 一定可用，而纯库用户两者都不拉。
- 字段的 snake_case 由 `#[serde(rename_all = "snake_case")]` 保证，schema 里的 property 名
  直接来自 derive，不手写。

### 9.2 校验脚本要做的事

一个脚本（语言不限，Rust `examples/`、Python、shell 都行；放在 `scripts/` 或 `examples/`，
08 定），**至少**做三件事：

| # | 做什么 | 怎么做 |
| --- | --- | --- |
| 1 | **从类型生成 `docs/api/openapi.yaml`** | 调 `contract` 模块的 schema 导出入口（如 `cfsolve::contract::openapi()`），写成 YAML；CI 里 `--check` 模式比对已提交的文件，漂移即失败 |
| 2 | **校验 `docs/api/*.md` 里每个 `<!-- schema: X -->` 标记的 JSON 示例能过对应 schema** | 抽出标记下方第一个 ` ```json ` 块，按 `X` 取 schema 做校验；标记的类型名不存在 → 失败 |
| 3 | **校验 E\&B 码表里每个 `code` 都在 `ErrorCode` 枚举里** | 解析 `errors-and-backpressure.md` §2 表的首列，与枚举的 schema `enum` 比对；**双向**：表里有、枚举没有 → 文档虚构；枚举有、表里没有 → 未文档化。漏掉的这一行就是 `missing_set_cookies` 这类新增码 |

`GET /metrics` **不进**第 2 条：它是 Prometheus 纯文本，不是 JSON，没有 schema 可校。它的契约由
`docs/api/API.md` §4 的表与 `src/server/metrics.rs` 的单测固定。

**强烈建议**一并做的（04a 第 10 点的原意）：

- (4) 用 `openapi.yaml` 校验 06a harness 录到的**真实响应体**（成功与错误各至少一份）——
  这是唯一能证明「文档 = 实现」的端到端证据。
- (5) 校验 `retryable` × 端点矩阵（E\&B §3）：每个 code 在每个端点上的 `retryable` 与
  `details.retry_with`，因为那张表容易在实现里写漏。

### 9.3 schemars 还是 utoipa：一句推荐

**推荐 schemars**（`schemars = { version = "1", features = ["derive"] }`，可选依赖）。
`Cargo.lock` 里**没有**任何 schema/openapi crate 的传递依赖可复用（schemars、utoipa、okapi、
aide 都不在），所以两者都是**全新依赖树**；比较下来 schemars 的 derive 面更小、与 serde 的
贴合最紧（直接从 `Serialize`/`Deserialize` 出发），utoipa 把「路径/参数/响应」都塞进 derive
宏，属性更重。YAML 序列化两者都要另加 `serde_yaml`（已归档不维护）或 `serde_yml` 分叉，或直接
用 `serde_json` 写 JSON 再由脚本转 YAML —— **不建议为此引入 YAML 库**，`openapi.yaml` 可以
由脚本把 `openapi.json` 转写得到。

---

## 附：与其它票的边界

- **04b / E\&B**：码表、`retryable` 矩阵、`details` 键、鉴权、队列、proxy 规范化、版本字段的语义。
  本文件只定路径、输入、成功形状。
- **07a**：`X-Request-Id` 的生成与透传、日志字段、`/health` 与 `/ready` 的最终形状（本文按
  04a 的决定给出，07a 可微调措辞，不改字段名）。
- **08**：实现。`server` feature 依赖 `contract` feature；`Observe` trait 用于 `cf_build`；
  `DefaultBodyLimit::max(4 << 20)`（不是 2 MiB，也不是 E\&B 旧稿的 8 MiB）。
