# 范围与流程审查 — cfsolve-server map

审查日期：2026-11-30。只读代码，未 build、未改任何已有文件。
基线：cfsolve `6739e16`；对照材料为 map.md 列出的全部文件，另读了
`~/work/anyget-crawler-sl/projects/B_SL/common/web/{api,shield_bypass}.py`（调用方现有解盾代码，用来反推业务决策）。

每条格式：**严重度** + 一句话结论 + 具体怎么改。严重度三类：
**错**（图里现有的东西不对，照着走会卡住或做错）、**缺**（没有人负责，走到一半才发现），
**建议**（不改也能到终点，但代价更高）。

---

## 一、终点是否可验收

**结论：现有 7 张票合起来不能交付 Destination。** Destination 写的是「可跑通的服务 + API 契约」，
但 7 张票里**没有一张票的产出是「`cfsolve-server` 这个 bin 本身」**：01/02 是 research（已 resolved），04/07 是 grilling（产出文档），
03 产出 profile，05 产出镜像，06 产出 harness。实现服务（HTTP 层、并发闸、重试、错误映射、env 配置）落在 05 的「Blocked by: 04」之后，
却没有人把它当作工作项——05 会在「拿什么打进镜像」这一步卡住。这是本图最大的一个洞（见 缺-1）。

### 缺-1　没有「实现 `cfsolve-server` bin」的票

- 现状：`Cargo.toml` 没有 `[[bin]]` 段（只有 `src/main.rs` 与 `src/bin/{challenge,capture-proxy}/`），
  HTTP server 依赖（axum/hyper 已在 `internals` feature 里但只为 capture-proxy 用）、
  并发闸、按 proxy 串行锁、重试循环、`Error → {code,retryable}` 映射表——全部无主。
- 改法：新增 `issues/08-task-implement-server.md`（task），`Blocked by: 04`，内容按 01/02/04 的结论逐项落：
  (a) `src/bin/cfsolve-server/`，复用 lib 的 `Browser`/`FetchedPage`/`PageSource`/`Options`；
  (b) `Semaphore(MAX_CONCURRENCY)` + 有界队列 + **proxy 键锁**（键 = 去掉凭据的 `scheme://host:port`）；
  (c) 内部重试：仅 `Network`/`Rejected`，1 次，带抖动（02 结论）；
  (d) `Options.sink = None` 默认；
  (e) 启动时 `Browser::read` 全部 profile，任一失败即拒绝启动（否则 `GET /` 列出的 profile 与实际可用的不一致）；
  (f) `tokio::time::timeout` 包住整次 solve，释放信号量前等 2 s grace（02 §5 建议 2）。
  05 改成 `Blocked by: 04, 08`。

### 缺-2　契约文档没有机器校验，而它是「终点的一半」

- Destination 把「API 契约」与「可跑通的服务」并列为交付物，但 map 把「OpenAPI + 示例校验脚本」放在 Not yet specified，
  04 的产出只写「OpenAPI（结构）」，没有验收手段。ADR 0001 已承认「没有现成消费者帮我们验证它」，
  这正是需要机器校验的理由。
- 改法：把这条从 Not yet specified 挪进 04 的必做项：`docs/api/openapi.yaml` + 一个校验脚本，
  至少做两件事——(1) 用 `openapi.yaml` 校验 06 harness 录到的真实响应体；(2) 校验 `API.md` 里的每个 `code` 都在
  openapi 的 enum 里出现。FlareSolverr 的 `tools/check_api_docs.py` 是现成模板。07 号问题不必等它。

### 缺-3　多 profile 的「可用性」没有被持续验证，而它是整个服务的单点

- 见 §六 风险-1。这里只记流程缺口：03 做的是一次性实测，之后 CF 换 build 就没人知道了。
- 改法：06 的 harness 里加一条 **canary** 子命令（`harness canary`：对 `debug.challenges.cloudflare.com`
  跑一次 `--blank-page --sitekey` widget solve，8 s 量级），作为 07 号「`Unsupported` 告警口径」的触发源；
  以及在 04 里为 `GET /health` 增加 `ready` 时**不**做 canary（否则 liveness 会被 CF 拖死）——canary 是离线/定时任务，不是请求路径。

### 错-1　Out of scope 第 2 条把「调用方接入所需的信息」也划出去了

- 「改造 `anyget-crawler-sl` 侧代码」划出去是对的；但调用方接入**需要服务提供的两样东西**没有家：
  (1) 调用方现用的 UA 是写死的 `Chrome/150 Windows`（`api.py:181-184`），
  而仓库唯一能用的 profile 是 Safari iOS——契约若不强制「调用方必须改用服务交回的 `userAgent`」，`cf_clearance` 必废；
  (2) 调用方的 `_check_resp` 对 **429 一律换代理重试**（`base/api.py:90-93`、`shield_bypass.py:145-146`），
  这正是 SL 盾的入口，接入时必须改成「429 + `cf-mitigated: challenge` → 调 `/clearance/from-response`」。
- 改法：不改 Out of scope 的范围，但在 04 里加一条产出：`docs/api/API.md` 必须有一节「**调用方接入约束**」，
  写死三条——①后续请求 UA 必须逐字等于响应里的 `userAgent`；②触发判断用 `cf-mitigated: challenge` 响应头而不是状态码
  （服务侧的 `from-response` 输入也应接受 `cfMitigated` 或至少文档说明「用头判断，不要用 429/403 判断」）；
  ③`clearance/from-response` 不重放原始 POST，交回的是 clearance form 的响应。接入改造本身仍留在 SL 侧。

### 建议-1　05 的「推送 / CI 构建」属于上线运维，不是本图的事

- Destination 明说「不是已上线」。05 第 5 点（harbor 的镜像名/tag 规则、是否进 CI）是部署期决策。
- 改法：05 只保留 1–4 与 6（镜像形状、体积基线、运行时布局、env 清单、冒烟），第 5 点缩成一句
  「Dockerfile 放仓库根，镜像名/tag 由部署方定；CI 不加 docker job」，把 harbor 推送移到 Out of scope。

### 建议-2　06 的「服务端不单击溃」目标与 02 的未覆盖项没有接上

- 02 明确说「4 并发 = 4 × 0.25 GiB 是外推，不是量出来的」，并把「4 并发 / 8 并发的驻留内存曲线」交给 06。06 的正文没写这项。
- 改法：06 加第 7 条产出：并发 1/4/8 各跑 5 轮 `POST /turnstile`，记录峰值 RSS 与 p50/p95 耗时；
  若 8 并发 RSS 超过 2 Gi 就回填 05 的 limit。

---

## 二、雾切得对不对

### Not yet specified（7 条）

| # | 条目 | 判定 | 改法 |
| --- | --- | --- | --- |
| 1 | 鉴权：内网直连 vs API key | **现在能写**，但答案不依赖 05 | 服务是一个能把任意流量从本机 IP 发出去的 open relay（proxy 由调用方传），即便内网也该有最小鉴权。在 04 加问题 13：「`Authorization: Bearer <env CFSOLVE_SERVER_TOKEN>`，未配置则不鉴权并打启动警告；返回 `401` + `code: unauthorized`」。从 Not yet specified 删除。 |
| 2 | 多副本下「同 proxy 串行」失效 | **保持雾**，但要先降级承诺 | 单副本内串行是本图能兑现的；多副本一致性路由是部署形态问题。改法：04 的契约措辞改为「**同一副本内**同 proxy 串行」，不要承诺全局；Not yet specified 保留，标注「等部署形态」。 |
| 3 | 队列满语义 | **现在能写**，02 已给默认值（排队等待超时 30 s） | 04 问题 11 已覆盖，只需把 02 的数字填进去：队列满 → 立即 `429` + `code: queue_full` + `retryable: true` + `Retry-After: <估计秒>`；已入队但排队超 30 s → `503` + `code: queue_timeout`。从 Not yet specified 删除。 |
| 4 | profile 过期的处理 | **一半现在能写**（信号），一半是运维（再造） | 信号部分进 07 问题 6：`solve_total{outcome="unsupported"}` 突破阈值即告警，`Unsupported` 的 message 原样带 `cf build`/`stage`。再造流程（人工采 profile）明确写成 Out of scope。 |
| 5 | 上游 fork 同步策略 | **是上线运维**，移到 Out of scope | 上游已声明停止维护（README「Contributions」），本图只需在 map 的 Notes 记一句「本仓库即 fork，不追上游」。 |
| 6 | 契约机器校验 | **现在能写** | 见 缺-2，并入 04。 |
| 7 | 版本号语义 | **现在能写**，一句话 | 04 问题 9 里定：`version` = 本 crate 版本（`Cargo.toml` 0.1.0），另给 `cfsolve_version` 与 `cf_build`（solve 时观测到的 api.js build，如 `b9d4778be3d9`）。后者是排「profile 过期」的关键字段，不应省。 |

结果：7 条里 **4 条现在就能写进 04/07**（1、3、6、7），**1 条降级为契约措辞**（2），**2 条移到 Out of scope**（4 的再造半边、5）。

### Out of scope（5 条）

| # | 条目 | 判定 | 改法 |
| --- | --- | --- | --- |
| 1 | 不兼容 FlareSolverr `/v1` | 正确，保持 | — |
| 2 | 改造 SL 侧代码 | 范围对，但**缺配套产出** | 见 错-1：04 必须含「调用方接入约束」一节 |
| 3 | 渲染 DOM / 截图 | 正确，保持 | — |
| 4 | 从零采集 profile | 正确，保持；但要补一句风险说明 | 03 若实测 `Unsupported`，本图**无法到达终点**（没有可用 Chrome profile → 交回的 UA 与调用方不符）。map 应写明这条依赖，而不是只在 03 的第 5 点提一句 |
| 5 | `sessions.*` / 服务端 cookie jar | 正确，保持（ADR 0002） | — |

没有一条 Out of scope 必须挪回本图。

---

## 三、票的粒度与顺序

### 缺-4　04 应拆成两张，否则 05/06/07 会被一张超长 grilling 一起阻塞

04 现有 12 个问题，横跨「端点形状」与「错误/排队/可观测性」两个关注点；05（镜像）与 06（harness）都 Blocked by 04，
但它们真正需要的只是前半（路径、字段、成功响应）。建议拆为：

- **04a `grilling-endpoint-shape.md`**：现 1–5、9、10（路径、三端点输入、成功响应字段、`GET /` 内容、`maxTimeout` 语义、版本字段）。
  `Blocked by: 01, 02, 03`。
- **04b `grilling-errors-and-backpressure.md`**：现 6–8、11、12（proxy 表示、profile 表示、错误码全集、队列满、排队可观测性）+ 新加的鉴权、幂等/重试语义（见 §四）。
  `Blocked by: 01, 02`（不依赖 03：profile 的**表示**与 profile 是否可用无关）。

然后：05 `Blocked by: 04a`；06 `Blocked by: 04a, 08`；07 `Blocked by: 04b`；08（实现）`Blocked by: 04a, 04b`。

### 错-2　03 不该阻塞契约，反而应该先于一切并且是本图的 go/no-go

- 03 是整张图唯一的真实外部依赖（Chrome profile 是否对当前 CF 构建可用）。它若失败，04 的多 profile 设计、06 的整链验收全部作废。
  现在 03 与 01/02 并列，没有标出「先做」。01/02 已 resolved，03 现在是唯一 frontier，这点没错；
- 但 04b 被 03 阻塞是错的（见 缺-4）。
- 改法：(1) 03 的 Status 改为 `ready-for-human`（见 §四），并在 map 的 Notes 加一行「**03 是 go/no-go**：实测失败则本图暂停，转为 profile 采集 effort」；
  (2) 03 第 5 点的「如实记录」要给出**明确的判定表**：`Unsupported` 在哪个 stage（`Orchestrator` 还是 `Probes`）→ 是 profile 过期还是 TLS 指纹被拒。

### 建议-3　07 应前移一半：日志脱敏与 `/health` 是实现期需求，不是「上线后」

- 07 整张 Blocked by 04，但 08 实现时就要知道：结构化日志字段、`X-Request-Id` 透传、代理凭据脱敏、`/health` 形状。
  等到 07 resolved 再回填 08 会改两遍。
- 改法：07 拆为「07a 日志/请求 id/脱敏/health 形状」（Blocked by 04a，08 之前）与「07b 指标/告警/调试产物策略」（Blocked by: 08，上线前）。
  若不想拆，至少把 07 的 `Blocked by: 04` 改为 `Blocked by: 04a`，并在 08 里写明「日志与 health 按 07 结论」。

### 建议-4　03 的实测范围不足以支撑「多 profile 内置」

- 03 只测 Chrome 一份。`safari-26-ios` 在 11-30 实测可用，但那是对 `www.lionairthai.com`（403/GET）与 debug 站；
  **从未对 `shield.lionairthai.com` 的 429/POST 场景用过 `clear_fetched`**（02 「未覆盖」也承认）。
- 改法：03 加一步：用 safari profile 对抓包里的 429 页面跑一次 `clear_fetched`（可以用 `capture-proxy` 或一个最小 Rust example），
  确认整链在 POST 触发的挑战上成立。这样即使 Chrome profile 失败，也知道是 profile 问题还是链路问题。

### 票数结论

7 张不够。建议终态 **10 张**：01✓ 02✓ 03（改 HITL） 04a 04b 05 06 07（或 07a/07b）**08 新增（实现）**。
不删任何一张。

---

## 四、任务类型是否定错

### 错-3　03 标 AFK（`open`），实际是 HITL

- 03 第 3 点要求「用当前 CF 构建实测」，第 5 点说「若失败则需人工/浏览器参与」。它要么是 AFK 可完成（实测通过），
  要么需要人开浏览器跑 `capture-proxy` 采 profile——后者不是 agent 能做的。现在的 `Status: open` 让 frontier 扫描把它当 AFK 票领走。
- 改法：Status 改 `ready-for-human`；问题正文拆成两段：「AFK 段」（1、2、4：移入、校验、UA 比对，agent 可做）
  与「人工段」（3、5：真实站点实测与失败后的采集）。或拆成 03a（task, AFK）/03b（ready-for-human，仅当 03a 实测失败才开）。

### 错-4　06 标 AFK，但依赖真实出口 IP 与住宅代理，且「期望 200 + `?verify=`」需要人判断环境是否失效

- 06 自己写了「这条链依赖真实 SL 站点与真实出口 IP，会随 CF 与站点变化而失效」，还要求 harness 能区分
  「服务 bug / profile 过期 / 代理 IP 被风控 / CF 换了构建」——这个四分类的**标注**需要人看产物。
  另外 SL 侧注明「机房 IP 即使解出 token 也会被 Cloudflare 判低分拒掉」（`api.py:150-151`），
  agent 没有住宅代理可用。
- 改法：06 拆成 06a（task, AFK：**写** harness 脚本，用 mock/录制的 429 页面跑通服务端逻辑并留档）与
  06b（ready-for-human：**跑** harness 对真实 SL，人工填四分类结论）。06a `Blocked by: 08`；06b `Blocked by: 06a`。

### 其余

- 01/02 research 已 resolved，类型正确。
- 04/07 grilling 类型正确，但 04 应拆（缺-4）。
- 05 task/AFK 正确：Dockerfile、体积、env 清单都能由 agent 完成；只有「冒烟 `POST /turnstile` 直连出 token」需要网络，仍可 AFK。

---

## 五、遗漏的业务决策（拿调用方需求反推）

以下每条在图里都**没有家**。建议全部作为 04b 的新增问题。

### 缺-5　调用方怎么知道该传哪个 profile？——没有家

- 现状：map 说「多 profile 内置，请求可选，默认由 env 指定；`GET /` 必须先能列出」。但调用方的决策逻辑没定：
  它关心的是「我随后发请求要用哪个 UA」，而不是「哪个 profile 成功率高」。
- 改法（04a 问题 9 扩充）：`GET /` 返回 `profiles: [{name, userAgent, platform, readySince}]`；
  契约写明 **profile 的选择规则 = 调用方自己后续请求能用的 UA**，服务不做「智能选择」。
  `profile` 省略 = env 默认（必须是启动时校验通过的那一个）。同时明确：**响应里的 `userAgent` 是唯一权威**，调用方不得用自己写死的 UA。

### 缺-6　超时/重试的幂等性：`from-response` 重试会不会在源站多提交一次？——没有家

- 事实链：(1) 02 建议服务内部对 `Network`/`Rejected` 重试 1 次；(2) `clear_fetched` 的最后一步是
  `POST <form.action>`（`src/session/challenge_page.rs:315`），对 SL 场景 form action = `/shield/verify?d=…`，
  与调用方原始 POST **同 URL**；(3) CF 在边缘把存下来的原始请求重放给源站（抓包「源站收到的是原始那发 POST」），
  源站据此签发 `verify`。
- 推论：若 `submit_form` 那一发已到达 CF/源站但响应在读 body 时被截断（→ `Error::Network`），
  服务内部重试会**再提交一次** form，源站可能签发第二个 `verify`、或因 antiforgery token 已消费而回 500。
  对占座/下单类 POST 这是实质副作用。
- 另外，调用方侧的 `@retry(tries=5)` 会把服务的超时/5xx 当 RetryError 重发 `/clearance/from-response`，
  而输入的 429 页面已过期（`md`/`mdrd` 绑 `cITimeS`），第二次必然 `Rejected`。
- 改法（04b 新问题 13「重试边界与副作用」）：
  (a) 服务内部重试**只覆盖 `submit_form` 之前的阶段**；进入 `Stage::Clearance` 后的 `Network` 不重试，直接回 `retryable: false` + `code: clearance_submit_unknown`——
      库侧需要把 `Stage` 暴露在 `Network` 错误上（现在 `Network(anyhow::Error)` 不带 stage；`Rejected` 带）——这是**对 cfsolve lib 的一个小改动**，应记在 08 的范围里；
  (b) 契约写明：`/clearance/from-response` 的输入（429 页）**只对一次调用有效**，调用方收到任何错误都不应重发同一页面，而应重新发起原始 POST 拿新的 429；
  (c) 响应头 `Idempotency-Replay: attempted` 之类的信号不必做（无状态），但 `attempts` 字段要如实。

### 缺-7　UA 变更时已签发的 clearance 怎么办？——没有家

- 场景：服务升级换默认 profile、或调用方换 `profile` 参数，而调用方 session 里还有旧 `cf_clearance`。
  服务无状态、不缓存，所以不会「交出旧 clearance」；但**契约没有告诉调用方「clearance 与 profile 名绑定」**。
- 改法（04a 问题 5）：成功响应里 `profile` 与 `userAgent` 必须同时出现，契约写明
  「`cfClearance` 只在 `userAgent` 逐字相同时有效；换 profile = 丢弃旧 clearance」。这是文档义务，不是代码。

### 缺-8　`proxy` 缺省时的行为与调用方的「随机代理」模型冲突——没有家

- 事实：(1) ADR 0002 说「每次请求都必须自带代理，没有 `PROXY_URL` 兜底」；
  (2) cfsolve 的 `Options.proxy = None` 会让 wreq 回落到 **系统环境代理**（`vendor/wreq/src/client.rs:484` `auto_sys_proxy = true`，
  只有设了 `proxy` 才置 false，`:1005`）——即容器里若有 `HTTP_PROXY` env，`proxy` 缺省的请求会静默走它，
  这与「无状态、每次自带」矛盾，且会让「同 proxy 串行」的键算错；
  (3) SL 用 `PPXRandomProxy` 每次换 IP（`base/proxy.py:39-96`），**`cf_clearance` 绑 IP** → 换 IP 后 clearance 作废，
  调用方必须把「解盾用的那个 proxy」固定到后续请求。
- 改法（04b 问题 6 扩充）：(a) 契约规定 `proxy` **必填**（或在 08 里明确：服务启动时清空 `HTTP_PROXY/HTTPS_PROXY/ALL_PROXY` env，
  并把 `proxy: None` 视为 `Config` 错误 `proxy_required`）；(b) 串行锁的键定义为「去凭据的 `scheme://host:port`」，
  文档注明「随机代理网关（同一 host:port、每连接换 IP）在该键下会被串行化，这是预期行为；否则 CF 会看到同 IP 并发解盾」；
  (c) 响应里回显 `proxyHost`（脱敏）供调用方核对。

### 缺-9　`setCookies` 是「建议必填」还是「必填」？——01 说建议必填，契约未定

- 01 的结论：「`set_cookies` 可缺，缺了不报错，但返回 cookie 集不含历史项」，并「建议必填」。
  SL 场景里 136 的 `GET /shield/verify` 种下 `.AspNetCore.Antiforgery`，148 的 POST 带着它；
  整链不传 `set_cookies` 时 CF 是否拒绝「源码无法证明」。
- 改法（04a 问题 3）：定为**必填**（全部 `Set-Cookie` 原文，含重定向链上的），缺失 → `400` + `code: missing_set_cookies`。
  宁可拒绝也不静默跑一条可能白跑的链（每次 11 s + 225 MiB）。

### 缺-10　响应体大小与 `page.html` 的默认包含——没有家

- 01 建议 `set_cookies` 必填、`page` 可选。但 `from-response` 的语义就是「交回源站响应」，
  调用方（`extract_verify` 正则）**必须**拿到 body 才能取 `verify`。若 `includeResponse` 默认 false，`from-response` 就没用；
  若默认 true，与「默认只回凭证」冲突。
- 改法（04a 问题 5）：`/clearance` 与 `/turnstile` 默认不回页面；`/clearance/from-response` **默认回 `page`**（这是它存在的理由），
  并给 `page.html` 设上限（如 2 MiB，超过截断并标记 `page.truncated: true`）。

---

## 六、风险

### 风险-1（错-5）　整张图是「全靠 cfsolve 能用」的单点，且**没有票负责识别它失效**

- 事实：(1) 上游作者已声明停止维护；(2) `docs/usability-test` 的发现 3：「profile 过期是主要过期风险，症状应是 `Error::Unsupported`」；
  (3) 03 若失败，本图没有可用 Chrome profile（见 Out of scope 第 4 条）；
  (4) `Unsupported` 在 `classify` 里是**兜底**（`src/error.rs:71`），任何未识别失败都落进去——
  所以它既可能是「CF 换 build」，也可能是「页面没有 widget」「form 不是 urlencoded」。
  把它当告警信号会误报。
- 改法：(a) 07 问题 6 把「`Unsupported` 告警」细化为 **按 message 前缀分类**：`classify` 保留了内层 anyhow 文本，
  服务端把 `Unsupported` 的 message 哈希成 `reason` 标签（`unsupported_reason{reason="sha256:…"}`），
  只对「新出现的 reason」告警，而不是对 `Unsupported` 总数告警；(b) 06 加 canary（缺-3）；
  (c) map 的 Notes 加「**go/no-go 条件**：03 实测通过；否则暂停本图」。

### 风险-2　无状态 + 每次请求自带 proxy 在「随机代理」下会让 `cf_clearance` 不可用——缺-8 已覆盖，此处只记后果

调用方每请求换 IP → 每次 solve 的 clearance 对下一请求无效 → 调用方被迫「每请求解一次盾」→ 4 并发 × 11 s 的吞吐（21 次/min）成为硬上限。
契约必须把「解盾与后续请求同 proxy」写成**调用方义务**，否则服务会被误判为「不好用」。

### 风险-3（建议）　`Unsupported` 的 go/no-go 依赖一次 8 s 的 widget canary，但它测不到 challenge-page 路径

widget 与 challenge page 是两套 VM 程序、两次反混淆；widget 通过不代表 `clear_fetched` 能过。
06 的 canary 应**同时**跑一次 `POST /clearance`（GET 触发，对 `www.lionairthai.com`，11 s 量级）。

---

## 七、汇总：增 / 删 / 改

| 动作 | 票 | 说明 |
| --- | --- | --- |
| **增** | `08-task-implement-server.md` | 实现服务 bin；`Blocked by: 04a, 04b`（缺-1） |
| **增** | 04b 新问题 13「重试边界与副作用」 | 内部重试不跨 `submit_form`；输入页面一次性（缺-6） |
| **增** | 04a 新问题「调用方接入约束」一节 | UA 逐字相等、用 `cf-mitigated` 判断、不重放原始 POST（错-1） |
| **增** | 06 canary + 并发内存曲线子项 | 缺-3、建议-2、风险-3 |
| **删** | 无 | 没有票该删 |
| **拆** | 04 → 04a（端点形状）/ 04b（错误、背压、鉴权、重试边界） | 缺-4 |
| **拆** | 06 → 06a（写 harness, AFK）/ 06b（跑真实链, HITL） | 错-4 |
| **改类型** | 03 → `ready-for-human`（或 03a AFK + 03b HITL） | 错-3 |
| **改阻塞** | 04b `Blocked by: 01, 02`（去掉 03）；05 `Blocked by: 04a, 08`；06a `Blocked by: 04a, 08`；07 `Blocked by: 04a` 或拆 07a/07b | 错-2、缺-4、建议-3 |
| **改内容** | 03 加一步：用 safari profile 对抓包 429 页跑 `clear_fetched` | 建议-4 |
| **改内容** | 05 第 5 点（harbor 推送/CI）移到 Out of scope | 建议-1 |
| **改 map** | Not yet specified：1、3、6、7 并入 04/07；2 降级为「同副本内」措辞；4 的再造半边与 5 移到 Out of scope | §二 |
| **改 map** | Notes 加「03 是 go/no-go」与「本仓库即 fork，不追上游」 | 错-2、风险-1 |

### 修订后的依赖图

```
01✓ 02✓
  └─► 03 (HITL, go/no-go) ─────────────────────────┐
        ┌──────────────────────────────────────────┤
        ▼                                          ▼
   04a 端点形状 ◄─────────────── 04b 错误/背压/鉴权/重试边界 ◄── 01,02
        │                                          │
        ├──► 05 容器镜像 ◄── 08 实现 bin ◄──────────┘
        │                        │
        ├──► 06a 写 harness ◄────┘
        │        └──► 06b 跑真实链 (HITL)
        └──► 07 日志/health/指标/告警
```

### 对「现有 7 张票就够用」的明确表态

**不够用。** 缺一张实现票（08）是硬伤；04 不拆会让镜像与 harness 被错误/背压的讨论无谓阻塞；
03 与 06 的类型标错会让 frontier 把需要人的票派给 agent，在真实站点实测那一步卡住。
