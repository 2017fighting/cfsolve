# API 契约（一）：端点形状、输入、成功响应

Type: grilling
Status: resolved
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

契约正文落在 **`docs/api/endpoints.md`**（端点总览 / 公共输入字段 / `GET /` / 探针 / 三个 POST /
调用方接入约束 / 机器校验；每个 JSON 示例上方有 `<!-- schema: RustTypeName -->` 标记）。错误、背压、
鉴权、重试边界在 [04b](04b-grilling-errors-and-backpressure.md) 的 `docs/api/errors-and-backpressure.md`
（已同步改成 snake_case）。`openapi.yaml` 不手写：由 Rust 契约类型**生成**（见第 10 条）。
工单里写的 `docs/api/API.md` 不再是单独文件 —— 两份文档并列就是 API.md 的全部内容，合并与否留给 08。

逐条结论（含用户三轮回答里定下的、与工单建议不同的地方）：

1. **路径与语义** → 就是这六个，**无 `/v1`**：`GET /`、`GET /health`、`GET /ready`、`POST /turnstile`、
   `POST /clearance`、`POST /clearance/from-response`。**不要 `GET /profiles`**：profile 列表只在 `GET /`
   （它是「发现」的一部分，不是独立资源）。
2. **`POST /clearance` 的输入** → `url` + 公共字段（`proxy`/`profile`/`max_timeout`）+ `include_response`。
   **只支持 GET 导航，不加 `method`**；默认不回 `page`，`include_response: true` 才回。
3. **`/clearance/from-response` 的输入** → `url`、`html`、**`set_cookies` 必填**（采纳工单建议：缺 →
   `400 missing_set_cookies`，`[]` 合法但键必须在）；`status`（可选，默认 403）、`referrer_policy`
   （可选）；**默认回 `page`**（这是它存在的理由），`include_response: false` 可关。
4. **`/turnstile` 的输入** → `url` + `page_source` 三态：`navigate`（默认，服务自己 GET）/ `html`
   （传 `html` + 可选 `referrer_policy`）/ `blank`（**`sitekey` 必填**，缺 → `invalid_request`）；
   `sitekey` 在 navigate/html 下可选，不给就解页面第一个 `.cf-turnstile` 容器；`action`/`cdata` 可选，
   不给则沿用容器上的 `data-*`。**成功只回 `token` + 公共字段，没有 cookies、没有 page、没有
   `include_response`**（与工单「`/turnstile` 默认不回 page」相比更严：连开关都不给）。
5. **成功响应的确切字段** → 公共字段（三个 POST 都有）：`profile`、`user_agent`、`proxy_host`、
   `attempts`、`started_at`、`finished_at`（毫秒 epoch）、`duration_ms`、`queue_wait_ms`、
   `max_timeout_applied`。凭证：cookie 盾回 `cf_clearance` + `cookies[]`（**结构化**：`name`/`value`/
   `domain`/`path`/`expires`/`http_only`/`secure`）+ `cookie_header`（现成一行）；**不做扁平 dict**
   （丢 domain/path，调用方会误以为可跨域）。turnstile 只回 `token`。`page` = `{url, status, html,
   truncated?, html_bytes?}`，**`html` 上限 2 MiB 按字符数**，超则截断并标 `truncated: true` +
   `html_bytes`（原始大小）。**请求 body 上限 4 MiB** → `413 payload_too_large`（04b 旧稿写的 8 MiB
   已改）。`profile` 与 `user_agent` 必须同时出现。`timings` 不单设：`attempts` + 起止 + 时长已够，
   库不暴露 per-stage 耗时。
6. **`proxy` 的表示** → **字符串**（不是结构化对象）：`http/https/socks5/socks5h` + `user:pass@host:port`，
   端口必填；直连哨兵逐字 `"direct"`；响应回显 `proxy_host`（去凭据）。串行键 = 去凭据的
   `scheme://host:port`（04b §8）。
7. **`GET /` 的内容** → `version`（crate 版本）、`cfsolve_version`、`cf_build`（本副本最近一次观测到的
   api.js build，可为 `null`）、`profiles: [{name, user_agent, platform}]`。**`cf_build` 未实现前恒
   `null`**（库不暴露，08 要加 `Observe` trait，04b §10.2）。**profile 选择规则 = 调用方后续请求能用
   的 UA**，服务不做智能选择；`profile` 省略 = env 默认。**单次 solve 的 `cf_build` 不进成功响应**
   （公共字段清单不含它；将来要加，作为可选字段从同一个 `Observe` 钩子来）。`platform` 取 wreq-util
   的枚举名：`windows`/`linux`/`macos`/`android`/`ios`。
8. **`max_timeout` 的语义** → 毫秒整数，默认 60000，clamp 35000–180000，**从拿到槽位起算**，与排队
   预算 30 s 分开（04b）。`0`/负数/`null` 用默认；超范围不报错而是 clamp，并在响应里回显
   `max_timeout_applied`（总是出现）。超时后的「尾巴」说明在 04b 码表 `solve_timeout` 一行。
   `GET /health` 常量 `{"status": "ok"}`；`GET /ready` 回 `{ready, profiles_loaded, queue_depth,
   inflight}`，**不做 canary**（07a）。
9. **调用方接入约束** → 三条写死在 endpoints.md §8：① 后续请求 UA 必须逐字等于响应里的 `user_agent`
   （且同 proxy 出口）；② 触发判断用 `cf-mitigated: challenge` 响应头或页面特征，不要用状态码，
   且本服务的 429 永远是 `queue_full`；③ `from-response` 不重放原始 POST，交回的是 clearance form
   的响应，`page.status` 可能 4xx/5xx，输入的 429 页有时效且不可重发。`from-response` 的响应示例
   用「200 + `window.location.replace(...?verify=...)`」作抓包里的理想情况，并紧挨着说明这是观察项
   不是断言；另给一个 `page.truncated: true` 的例子。
10. **契约机器校验** → **与工单建议不同（用户定）：Rust 类型生成 openapi，不手写 YAML**。契约类型
    （请求/响应结构体 + derive）放 **lib 内 feature 门控模块** `src/contract.rs`（或 `src/contract/`），
    feature 名 **`contract`**；bin、06a harness、校验脚本共用同一份类型；**schemars/utoipa 不进默认
    依赖**（`server` feature 依赖 `contract`）。校验脚本做三件事：(1) 从类型生成
    `docs/api/openapi.yaml`；(2) 校验 `docs/api/*.md` 里每个 `<!-- schema: X -->` 标记的 JSON 示例能过
    对应 schema；(3) 校验 04b 码表里每个 `code` 都在 `ErrorCode` 枚举里（双向）。建议一并做：(4) 用
    openapi 校验 06a harness 录到的真实响应体；(5) `retryable` × 端点矩阵。
    **schemars vs utoipa**：`Cargo.lock` 里没有任何 schema/openapi crate 的传递依赖可复用，两者都是
    全新依赖树；**推荐 schemars**（derive 面小、贴 serde；utoipa 把路径/参数都塞进 derive，属性更重）。
    不为此引入 YAML 库，`openapi.yaml` 由脚本从 JSON 转写。

### 命名

**JSON 字段名一律 snake_case**（用户第三轮定；与 04b 初稿的 camelCase 相反，04b 文档已全文对齐）。
HTTP 头名保持惯例大小写。由 Rust 类型生成 schema 时，`#[serde(rename_all = "snake_case")]` 是单一
事实来源，文档手写的字段名靠校验脚本第 (2) 步兜住。

### 用户三轮回答里的自相矛盾处（如实记录，按「后一轮覆盖前一轮」取值）

- **body 上限**：04b（第二轮之前）定了 8 MiB，第三轮回答给的是 **4 MiB**。取 4 MiB；04b 文档已改，
  但 `research/08-server-design.md` §1.3/§7 仍写 `DefaultBodyLimit::max(8 << 20)`，**08 实现时要改成
  `4 << 20`**。
- **`cf_build` 在单次响应里**：04b §9 说「单次 solve 的权威 build 应放进该次成功响应」，而公共字段
  清单里没有它。取「不进」，文档注明将来可作为可选字段追加。
- **`/ready` 的状态码**：04b/07a 没定；endpoints.md 写「恒 200，就绪与否看 body」，07a 可改。
