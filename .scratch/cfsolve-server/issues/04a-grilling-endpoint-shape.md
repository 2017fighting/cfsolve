# API 契约（一）：端点形状、输入、成功响应

Type: grilling
Status: open
Blocked by: 01, 02, 03

## Question

把 API 的**形状**从骨架决定钉到可以照着写代码的程度。产出 `docs/api/API.md`（行为）+
`docs/api/openapi.yaml`（结构）。错误码、排队、鉴权、重试边界在 [04b](04b-grilling-errors-and-backpressure.md)，
不要在这里重开。

已经定调的（不要重开）：

- REST 资源式；无 `cmd` 字符串，无 FlareSolverr envelope
- 默认只回凭证，页面要显式要
- 无状态；`proxy` 必填（直连要显式哨兵）、`profile` 可选
- 多 profile 内置，`GET /` 先能列出

01 已回答、直接采纳的事实（细节见 `../research/01-clear-fetched-inputs.md` §「对 API 契约的含义」）：

| 端点 | 必需 | 建议/可选 |
| --- | --- | --- |
| `POST /clearance/from-response` | `url`、`html` | `status`（非挑战页时才读）、`setCookies`（缺则返回集不含历史项）、`referrerPolicy`（缺 = 浏览器默认） |
| `POST /turnstile` | `url` | `sitekey`/`action`/`cdata`/`pageSource`/`html` |

返回值能承诺的只有三项：`clearance` ∈ `cookies`（RFC 6265 同 host 视图，子域仅 `Domain` 覆盖时出现，
跨域一条不给）；`page` = `{url, status, html}`（**clearance form 那次 POST 的响应，跟随重定向后的终点，
301/302/303 后改 GET，状态可能是 4xx/5xx**）；`page` 不带响应头（库不存）。**不能承诺重放原始请求。**

要定下来的（建议逐条给结论，不要留白）：

1. **路径与语义**：`GET /`、`GET /health`、`POST /turnstile`、`POST /clearance`、
   `POST /clearance/from-response` 是否就是全部？要不要 `GET /profiles`？`/v1` 前缀要不要？
2. **`POST /clearance` 的输入**：`url`、`proxy`、`profile`、`maxTimeout`。
   **只支持 GET 导航**（库限制：`clear()`/`solve()` 固定走 GET，`FetchedPage` 没有 method/body 入口）；
   POST 触发的挑战必须走 from-response。契约文档写明，**不加 `method` 参数**。
3. **`POST /clearance/from-response` 的输入**：`url`、`status`、`html`、`referrerPolicy`、`setCookies`、
   `proxy`、`profile`、`maxTimeout`。**`setCookies` 定必填还是可选**——建议必填（宁可拒绝也不静默跑一条
   可能白跑的 11 s + 225 MiB 的链；缺 → `400` + `code: missing_set_cookies`）。
4. **`POST /turnstile` 的输入**：`url`、`sitekey`、`action`、`cdata`、`pageSource`（navigate / html / blank）、
   `html`、`referrerPolicy`、`proxy`、`profile`。`widget: None` 时解页面第一个 `.cf-turnstile` 容器；
   `blank` 必须给 `sitekey`。
5. **成功响应的确切字段**：`cookies`（结构化列表 + 扁平 dict 两种都给？）、`cfClearance`、`userAgent`、
   `profile`（**与 `userAgent` 必须同时出现**，契约写明「`cfClearance` 只在后续请求 UA 逐字相同时有效；
   换 profile = 丢弃旧 clearance」）、`page`（`/clearance` 与 `/turnstile` 默认不回；
   **`/clearance/from-response` 默认回**——这是它存在的理由；`page.html` 设上限如 2 MiB，超则截断并
   标 `page.truncated: true`）、`timings`/`attempts`（**服务层自产**，只记服务侧起止与重试次数，
   库不暴露 per-stage 耗时）。
6. **`proxy` 的表示**：URL 字符串（含 `user:pass@`，支持 `http`/`https`/`socks5`/`socks5h`）还是结构化对象？
   直连哨兵怎么写？响应里回显脱敏后的 `proxyHost` 供调用方核对。串行键 = 去凭据的 `scheme://host:port`。
7. **`GET /` 的内容**：`version`（= crate 版本）、`cfsolve_version`、`cf_build`（solve 时观测到的 api.js build，
   如 `b9d4778be3d9`，排「profile 过期」的关键字段）、`profiles: [{name, userAgent, platform}]`。
   **这是硬需求不是锦上添花**：tokenfive 那种外包服务让调用方传 `ua`、服务端用浏览器池去匹配；
   cfsolve 的 UA 由 profile 钉死，适配责任只能在调用方，所以它必须先能发现「哪些 UA 可用」。
   **profile 的选择规则 = 调用方自己后续请求能用的 UA**，服务不做「智能选择」；`profile` 省略 = env 默认
   （必须是启动时校验通过的那一个）。
8. **`maxTimeout` 的语义**：覆盖整次 solve（含排队？）；默认 60 000 ms，clamp 35 000–180 000（下限来自
   每请求 30 s 硬超时）。超时响应里明示：返回 timeout 时槽位已释放，但进程内可能仍有反混淆在跑 ≤ 3 s，
   调用方不应据此判断服务空闲。
9. **调用方接入约束**（`docs/api/API.md` 必须有这一节，三条写死）：
   ① 后续请求 UA 必须逐字等于响应里的 `userAgent`；② 触发判断用 `cf-mitigated: challenge` 响应头，
   不要用状态码（429/403 都可能）；③ `from-response` 不重放原始 POST，交回的是 clearance form 的响应。
   **输入的 429 页面有时效且不可重发**：收到任何错误都应重新发起原始 POST 拿新的 429，而不是重发同一页。
10. **契约机器校验**（并入本票，不是雾）：`openapi.yaml` + 一个校验脚本，至少做两件事——
    (1) 用 `openapi.yaml` 校验 06a harness 录到的真实响应体；(2) 校验 `API.md` 里的每个 `code` 都在
    openapi 的 enum 里出现。FlareSolverr 的 `tools/check_api_docs.py` 是现成模板。

## Answer

<!-- 解决后追加：指向 docs/api/API.md 与 openapi.yaml，并 gist 关键结论 -->
