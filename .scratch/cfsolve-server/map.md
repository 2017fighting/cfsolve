# Map — 把 cfsolve 封装成 HTTP 服务

## Destination

在本仓库新增一个可跑通的 `cfsolve-server`：REST 形式的无状态 HTTP 服务，被
`anyget-crawler-sl` 这类爬虫项目调用，用来解 Cloudflare 的两种盾——turnstile 组件换
token、挑战页换 `cf_clearance`——**并支持把「调用方已经抓到的 429 挑战页」整链跑完：替
调用方提交 clearance form，把源站随后的响应连同新 clearance 交回**。同时交付一份自己的 API 契约文档。

终点是「能部署 + 契约可交付」，不是「已上线」。

**当前状态（2026-11-30）**：12 张票已闭。服务已实现（`cfsolve-server`，352 测试、clippy 干净、
镜像 149.5 MiB），契约已定稿（`docs/api/API.md` + 由类型生成的 `openapi.yaml`），harness 可跑
（`examples/acceptance_harness.rs`），指标与告警口径已定并实现。
**06b 已闭（2/2）**：真实两层链在住宅代理上跑通，「CF 是否重放原始 POST」有答案是 **是**——
`page.status=200` 且 HTML 含站点签发的 `?verify=`，与抓包 #162 同形。**本图已到终点。**

## Notes

**领域**：Cloudflare 的「token 版盾」与「cookie 版盾」在调用方有既定叫法，见
`~/work/anyget-crawler-sl/CONTEXT.md`；本服务的术语见本仓库 `GLOSSARY.md`。

**每个会话都应参考的材料**

- 本 effort 自己的研究与审查：`.scratch/cfsolve-server/research/`（01 输入要求、02 资源画像、03 profile 移植、
  03b 实测、**08 选型调研**——框架/proxy 键锁/`Stage` 方案/目录结构/测试策略，每条带文件:行号）与
  `reviews/`（一致性、范围）。
- `docs/api/endpoints.md`（04a）与 `docs/api/errors-and-backpressure.md`（04b）：**契约草稿**，08 定稿为 `docs/api/API.md`。
- `docs/deploy.md` + `Dockerfile`（05 提前段，已实测：147.8 MiB / 冷构建 322 s / cache 后 18.5 s）。

- `docs/api/` 与 `docs/impl/cfsolve-parity.md`（在 `~/clone/FlareSolverr`）——**不是契约，是需求清单**：
  它逐条列出 cfsolve 作为后端能覆盖与不能覆盖的行为，以及四个包不住的缺口。读它比重新推导快。
- `~/clone/cfsolve-python/README.md`——同源分叉的 Python 封装：多 profile 枚举、`cookie_dict()`、
  lazy solve 工作流（先自己抓、撞盾再 `clear_fetched`）、错误分类表。
- `~/work/anyget-crawler-sl/docs/抓包/20261130-SL-两次五秒盾.md`——本服务要覆盖的真实链路，
  POST 触发的 cookie 盾返回 **429** 而不是 403。
- `~/work/anyget-crawler-sl/projects/B_SL/common/tokenfive/api.py` 与同目录上一级的 `web/shield_bypass.py`——
  调用方**现用的外包解盾服务**及其接入方式。它的 `bypass_cf` 输入 `{url, proxy, ua, html}` 与我们的
  from-response 同构，验证了这条路径；但它的 `send_py` 代发请求是 open relay（IP 与 token 硬编码），
  重试叠重试（外层 5 次 × 内层 3 次），`proxy` 格式被拆散重拼三次——都是要避的。
- `docs/usability-test-2026-11-30.md`——本仓库实测数据：每次 solve 8–12 s、7.6–9 MB 调试产物
  （两次实测，取决于 CF 响应体积）、约 1/3 的 `challenges.cloudflare.com` 连接会 `Network` 失败。
  03b 的 9 次直连实测 0 次连接失败——抖动是真实存在但不是每次都遇到，调用方对 `Error::Network` 的重试不能省。

**charting 时已锁定的约束（不必再讨论）**

| 决策 | 取值 |
| --- | --- |
| 交付物 | 可跑通的服务 + API 契约，不是「已上线」 |
| 与 FlareSolverr 的关系 | **不兼容**。自研 API，`docs/api/` 只作参考 |
| API 形状 | REST 资源式，每类操作一个路径 |
| 错误模型 | HTTP 状态码 + 结构化 `code` + `retryable` |
| 成功响应 | 默认只回凭证（cookies / `cf_clearance` / UA / profile）；页面要显式要 |
| 状态 | 无状态。proxy 与 profile 每次请求自带，服务不存跨请求状态 |
| 失败重试 | 服务内部重试（带抖动）；**绝不缓存 `cf_clearance`** |
| 429 职责 | 整链：替调用方提交 clearance form，交回源站随后的响应（可能非 2xx，见 01） |
| profile / UA | 多 profile 内置，请求可选，默认由 env 指定；`GET /` 必须先能列出 |
| 并发 | 有界并发 + 排队，队列满回错误；**同一 proxy 串行** |
| 代码落点 | 本仓库新增 bin，与现有 `challenge` / `capture-proxy` 平级 |

**硬约束（来自调用方，别设计成违反它）**

- `cf_clearance` 绑 **IP + UA**：交回的 UA 必须是调用方随后发请求时用的那个。
- 调用方要求「解盾与取单同代理同 session」：服务不接管这个 session，只交回凭证。
- 抓包里「有效但非最新」的 clearance 照样被 429 挑战 —— 这是不缓存的决定性证据。

**go/no-go**：[把 chrome-158-windows profile 移植进本仓库](issues/03-task-port-chrome-profile.md) 已 **GO**（2026-11-30）。
`chrome-158-windows` 是用户 11-28 自录的，UA 与 SL 抓包逐字相同；widget 与 cf_clearance 两条路径都实测通过。
它的 cf_clearance 路径用的是 widget answers 的回落，目前可用；若将来 CF 收紧，补录 challenge-page answers
是第一修复手段（用户在 `~/work/cloudflare_turnstile_solver` 有可复现的采集管线）。本仓库即 fork，不追上游。

## Decisions so far

- [传入挑战页整链跑完，cfsolve 到底要求哪些输入、又保证返回什么？](issues/01-research-clear-fetched-inputs.md):
  必需 `url` + `html`（+ 非挑战页时读 `status`），`set_cookies`/`referrer_policy` 强烈建议给；
  POST+429 与 GET+403 在整链上**无代码路径差异**，但只有 `clear_fetched` 能覆盖 POST 触发的挑战；
  返回值是 clearance form 那次 POST 的响应（跟重定向后），**不承诺重放原始请求、不带响应头、
  状态码可能是 4xx/5xx**；`cookies` 是 RFC 6265 过滤后的同 host 视图；`Blocked` 与 `NotChallenged`
  应合并成 `not_a_challenge_page`。
- [单次 solve 的资源画像与取消安全性](issues/02-research-solve-resource-profile.md):
  实测每次 solve **188–243 MiB** 峰值 RSS（反混淆即达峰）、0.25–0.37 核、8–12 s；瓶颈是内存不是 CPU。
  建议 `MAX_CONCURRENCY=4`、单次超时 60 s（clamp 35–180 s，下限来自每请求 30 s 硬超时）、
  队列 32、每副本 CPU 1/4、内存 1 Gi/2 Gi。取消不泄漏 fd，但 `deep_stack` 的分离线程会让
  解除尾巴多占 ~225 MiB，需算进 limit。`Options.sink = None` 完全安全，省 7.6 MiB/次产物但不省内存。
- [把 chrome-158-windows profile 移植进本仓库，并确认它对当前 CF 构建可用](issues/03-task-port-chrome-profile.md):
  **GO**。三份 profile 入仓（`safari-26-ios` / **`chrome-158-windows`（自录，UA = SL 抓包）** / `chrome-149-linux`），
  `Browser::read` 全过。直连实测 9 次 0 失败：chrome-158-windows widget 3/3、**cf_clearance 3/3（首次实测）**，
  交叉验证带 cookie+UA → 200、换 UA → 403。它的 11 键无 `challenge_page_answers`，回落到 `answers`
  在 challenge page 路径上没被拒；`chrome_149` transport × UA 158 的错位也没被拒——两条都是一致性债。
  未跑 429 整链（留给 06a/06b）。新工具 `examples/profile_check.rs`。
- [API 契约（二）：错误码、背压、鉴权、重试边界](issues/04b-grilling-errors-and-backpressure.md):
  契约正文在 `docs/api/errors-and-backpressure.md`（错误响应形状 + **22 条**码表闭集 + 鉴权 + 队列 +
  重试边界 + proxy 规范化 + 版本字段）。`proxy` 必填、直连哨兵 `"direct"`、格式必须服务自己验
  （wreq 对未知 scheme 静默退回直连）；`profile` 只收名字；`retryable` 按 `(code, endpoint)` 算，
  `retry_with` 区分「原样重发」与「重新拿输入」，from-response 的事后错误一律 `retry_with: refetch_input`；
  重试只到 `Stage::Clearance` 之前，其后一切失败报 `clearance_submit_unknown` 且不重试；排队预算与
  `max_timeout` 分开计时，锁序为「先 proxy 锁后槽位」；`Retry-After = clamp(ceil((depth+1)/MAX_CONCURRENCY
  × mean_solve_ms/1000), 1, 60)`；鉴权 Bearer 可选 + 探针豁免；`cf_build` 需要库新增 `Observe` 钩子
  才能报出来。命名已随 04a 改为 snake_case；body 上限 8→4 MiB。
- [API 契约（一）：端点形状、输入、成功响应](issues/04a-grilling-endpoint-shape.md):
  契约正文在 `docs/api/endpoints.md`。六个端点无 `/v1`：`GET /`、`GET /health`、`GET /ready`、
  `POST /turnstile`、`POST /clearance`、`POST /clearance/from-response`；profile 列表只在 `GET /`
  （含逐字 `user_agent`，选择规则 = 调用方后续请求能用的 UA）。`proxy` 是字符串 + `"direct"` 哨兵，
  回显 `proxy_host`；`profile` 只收名字，省略 = env 默认；`max_timeout` 默认 60 s、clamp 35–180 s、
  从拿到槽位起算、回显 `max_timeout_applied`。`/turnstile` 的 `page_source` 三态且**只回 `token`**；
  `/clearance` 只支持 GET 导航、默认不回 `page`；`/clearance/from-response` 的 `set_cookies` **必填**
  （`400 missing_set_cookies`）且**默认回 `page`**（clearance form 的响应，status 可能 4xx/5xx）。
  成功响应公共字段 `profile`/`user_agent`/`proxy_host`/`attempts`/`started_at`/`finished_at`/
  `duration_ms`/`queue_wait_ms`；cookie 盾回 `cf_clearance` + 结构化 `cookies[]` + `cookie_header`。
  `page.html` 上限 2 MiB 按字符截断，请求 body 上限 4 MiB。**JSON 字段一律 snake_case**（用户定，
  推翻 04b 初稿的 camelCase）；**openapi 由 Rust 类型生成**，契约类型放 lib 的 `contract` feature 模块，
  schemars/utoipa 不进默认依赖（推荐 schemars）。`GET /ready` 就绪 200 / 未就绪 503，不做 canary。
- [可观测性：health、日志、脱敏、请求 id](issues/07a-grilling-health-logging.md):
  结构化 JSON 日志（tracing JSON fmt，固定字段 `request_id`/`kind`/`profile`/`proxy_host`/`status`/
  `duration_ms`/`queue_wait_ms`/`attempts`/`code`/`error_chain`）；**每 stage 一行**（走 `Observe::stage` 回调）
  + 结束一行摘要 + 失败一行详情；凭据脱敏用统一 pure function `redact_proxy`（去 `user:pass@`），
  原始 proxy 字符串绝不进日志宏；`X-Request-Id` 透传（校验可打印 ASCII ≤ 128）或生成 16 字节 hex，
  进日志也回响应头。
- [实现 cfsolve-server：HTTP 层、并发闸、重试、错误映射](issues/08-task-implement-server.md):
  **已实现，325 测试全过**。`src/server/` 十个文件整棵 `server` feature（**不带 `internals`**，实现下来用不到）；
  `src/contract/` 类型 + schemars 生成 `docs/api/openapi.yaml`；axum 0.8.9 零新增运行时 crate。
  lib 改动：`Observe { stage, cf_build }` trait 挂进 `Options`（`#[non_exhaustive]`）、`Error::stage()` +
  anyhow 链上的 `AtStage` 标记（sticky 覆盖 clearance 之后整段，`scan()` 穿透 marker 且链文本不变）、
  `Browser::{user_agent, platform, verify}`。顺手修了 master 上三处 `--no-default-features` 编不过的地方
  （`benchmark.rs` 调门控 re-export、`capture-proxy` 与 `cfsolve` 主 bin 缺 `required-features`）。
  裁定：`Rejected{stage: Clearance}` → `cloudflare_rejected`（明确拒绝，重发不会多提交）；超时/断连落在
  Clearance 之后 → `clearance_submit_unknown`。`docs/api/API.md` 19 章合并定稿；`check_api_docs` 校验示例与码表。

- [对真实 SL 跑完整链路（06b）](issues/06b-task-run-acceptance-chain.md):
  **整链成立 2/2**（decodo 住宅代理，落地 `27.99.x.x`）。盾 A（`shield/verify` 的 403 cookie 盾）
  由 `POST /clearance` 17–21 s 过掉并拿到表单页；`POST /turnstile` 出 773 字节 token；带 token 发表单
  得 **429 + `cf-mitigated: challenge`**（与抓包 #148 一致）；`POST /clearance/from-response` 得
  `page.status=200` + 站点自己的 `Verifying your request…` 页 + **`?verify=`**（与 #162 一致）。
  **「CF 重放原始 POST」= 是。**
  两个决定成败的细节：① `set_cookies` 传空时 jar 为空 → CF **400、0 字节**（两次确定性），
  传第一层的 cookies 即 200——**04a 把它定为必填是对的**；② clearance form 的 action 必须剥掉
  `__cf_chl*_tk`（浏览器用 `history.replaceState` 抹掉），已加 `without_challenge_token` + 单测，
  但**未做 A/B 证明单独必要**，保留理由是忠实于浏览器。
  未验：`verify` 是否被 `AuthFlights` 接受（要加密 body 与 `x-hash`），那是调用方的下一步。- [容器镜像与冒烟](issues/05-task-container-image.md):
  镜像 **149.5 MiB**、冷构建 381 s（比 challenge CLI 版多 1.7 MiB，全是 axum/tracing/schemars）；
  冒烟五组全过——**代理诚实通过**（`ftp://`→`400 invalid_proxy`、`http://127.0.0.1:1`→`502`
  而不是静默直连、`direct` 真解盾 200），鉴权组 401/200 正确，env 10 项与 `config.rs` 全等。
  挖出 `LOG_LEVEL=bogus` 静音 bug → 09。
- [验收 harness（写）](issues/06a-task-write-acceptance-harness.md):
  `examples/acceptance_harness.rs` 四子命令（chain/canary/curve/validate）。**每 solve 239 MiB**
  （02 外推成立），但**内存不回落**：串行 5 发驻留 474 MiB、4 并发峰值 976 MiB，`2 GiB + 4 并发`
  不变、8 并发要 4 GiB。chain 四次 `page.status=200` 但 GET 场景下无 `?verify=`——证实 CF 重放原始
  GET，**POST 场景仍未验**（06b）。4 并发连接抖动是同步的（同一毫秒一起断）。挖出
  `unsupported_challenge` 的 1/5 概率子类与重试门槛偏紧 → 09。
- [可观测性：指标、告警、调试产物](issues/07b-grilling-metrics-alerts-artifacts.md):
  `GET /metrics` 同端口不鉴权、手写 exposition、九个指标（含 `cancelled_inflight`、
  `upstream_build_info{build}`、`solve_batch_failures_total`）；告警双路 = `unsupported_reason` 指纹
  （只对新 reason 告警）+ 06a 的 canary；产物默认关，新增请求字段 `debug: true` + `DEBUG_ARTIFACTS_DIR`
  + 环形保留 `DEBUG_ARTIFACTS_KEEP=20`，不打包进响应。落地见 10。
- [修正 05/06a 暴露的三处](issues/09-task-fix-smoke-findings.md): `LOG_LEVEL` 按 `RUST_LOG` 语法做
  语义校验——裸标识符拒启（`bogus` 被 `EnvFilter` 当 target 名，服务「健康但静音」）；把
  `unsupported_challenge` 拆成「CF 换了构建」（501 `unsupported_challenge`）与「程序分析失败但 build
  没变」（500 `internal_error`，`retryable: true`，服务内部再试 1 次）——库里加 `Error::Analysis` +
  错误链上的 `AnalysisFailed` 标记（不靠 message 前缀），服务里拿本次观测到的 build 与「最近一次
  成功 solve 的 build」比，无参照按 `internal_error`；重试门槛 15 s → 8 s（06a 实测每轮 9–14 s）。
  落地：`cf_build` 冷启动为 `null` 是**契约行为**（本副本某次 solve 走到 loader 才有值），真缺口是
  09 之前没把 loader 的 build 转给请求内的 `Observe`，修好后 `/metrics` 的
  `upstream_build_info{build}` 与 `GET /` 的 `cf_build` 一起有了真值。
- **2026-12-09：两份 Chrome profile 删除，只留上游的 `safari-26-ios`。** 每次上游「fix for new
  build」都换 `reference`，而 `Answers::check`（`src/stage2/replay.rs`）拿 `reference` 与编译进去的
  `REFERENCE.digest` 逐字比，所以本地维护的 profile 每轮都要重录或手迁一次 `answers`——那正是
  「同步很麻烦」的全部来源。落地的改动：删 `profiles/chrome-149-linux*`、`profiles/chrome-158-windows*`
  与 `examples/migrate_answers.rs`；`DEFAULT_PROFILE` 代码默认值改 `safari-26-ios`；
  `docs/` 与 `README.md` 里所有 profile 示例跟着改。契约没动（`profile` 仍是可选字段，
  `GET /profiles` 仍列）。调用方要把 `CFSOLVE_PROFILE` 设成 `safari-26-ios`，否则
  `cfsolve_client.py` 会按旧名字查不到而报 `unknown_profile`。理由与整套同步策略见
  `docs/adr/0003-upstream-sync-takes-data-files-wholesale.md`。
- [落地 07b：/metrics 端点与按请求 debug 产物](issues/10-task-metrics-and-debug-artifacts.md):
  `GET /metrics`（`src/server/metrics.rs`）同端口、不鉴权、手写 exposition、`text/plain; version=0.0.4`；
  九个指标里三个是**读**不是**存**——`queue_depth`/`inflight`/`cancelled_inflight` 与 `/ready` 走同一个
  `metrics::gauges(&server)`（`Gate` 的 `queued`/`held` 原子量 + `Server.cancelled`），所以 scrape 与探针
  不可能不一致（实测并发时两边都报 `inflight 1`）；`upstream_build_info{build}` 没观测到 build 时**只留
  HELP/TYPE、不出样本行**；`solve_batch_failures_total` 用 100 ms 窗口（`Mutex<Option<Window>>`），只在
  「第二个**被答复的** `upstream_unreachable` 落进同一窗口」时 +1，注释写明它只喂计数器、不参与任何
  响应/重试/准入（ADR-0002 的边界）。`error_total{code}` 的列数 = `ErrorCode::ALL.len()`、下标走新增的
  `ErrorCode::index()`，测试遍历枚举保证标签值域 = 枚举。`debug: true` 是 `SolveFields` 上的新公共字段，
  配了 `DEBUG_ARTIFACTS_DIR` 才落盘（`src/server/artifacts.rs`，`Sink` 实现，token/clearance 不脱敏但日志
  仍不出现），没配则 `400 invalid_request` + `details.field: "debug"`；环形保留按 `.done` 里的**完成时间**、
  只数**已标记**的目录，所以还在写的请求不在保留集里、不会被删（`DEBUG_ARTIFACTS_KEEP` 默认 20、
  1–1000 越界拒启）。顺手修了 `src/contract/openapi.rs` 的两个生成器缺陷（定义被 `$ref` 覆盖、`#/$defs/`
  前缀不匹配 `#/components/schemas/`），`openapi.yaml` 才真的带上请求字段。

## Not yet specified

- 多副本下「同 proxy 串行」失效——契约只承诺**同一副本内**串行；届时是按 proxy 做一致性路由，
  还是明确放弃，等部署形态定了才有答案。
- ~~06b 的结论会带进什么~~ **已回答 (a)**：CF 确实重放原始 POST，`page` 是可用交付物，契约不用改。

## Out of scope

- **兼容 FlareSolverr `/v1`**：放弃 Prowlarr / Jackett / Sonarr 直接对接的能力（决定见
  `docs/adr/0001`）。
- **改造 `anyget-crawler-sl` 侧代码**去调用本服务：另一个 effort，本图只负责服务的形状。
- **渲染 DOM / 截图 / 真实浏览器能力**：cfsolve 不渲染、不截图、不跑页面 JS 于 DOM 上。
- **从零采集新的浏览器 profile**：本图只移植现成的 chrome profile（03）。**2026-12-09 已作废**：
  两份 Chrome profile 已删除，服务只带上游的 `safari-26-ios`，不再本地维护 profile。
- **`sessions.*` 与服务端 cookie jar**：服务无状态（决定见 `docs/adr/0002`）。
- **推送镜像到 harbor / CI 加 docker job**：上线运维。Dockerfile 放仓库根，镜像名与 tag 由部署方定。
  （2026-12-02 另开 effort 处理了「推 `v*` tag → GHCR」这一半，见 `.scratch/release-image/`；harbor 仍不在范围内。）
- **profile 过期后的重新采集**：**2026-12-09 已作废**——不再有本地 profile 会过期；上游每轮
  自带重录好的 `safari-26-ios`，由自动同步吸收。人工采集管线（`~/work/cloudflare_turnstile_solver`）
  只在将来想重新引入第二个 profile 时才用得上。
- **同步上游 cfsolve**：上游作者已声明不再维护，本仓库即 fork。（2026-12-02 又提交了
  `74cab94 fix for new build`；同步这件事由 `.scratch/release-image/` 接手，仍然不在本图。）
- **代发任意请求（`method`/`body`/`headers`）**：tokenfive 的 `send_py` 那种能力。cfsolve 的 `FetchedPage`
  没有 method/body 入口，且它把服务变成 open relay。POST 触发的挑战让调用方自己发、把页面交过来。
