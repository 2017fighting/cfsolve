# Map — 把 cfsolve 封装成 HTTP 服务

## Destination

在本仓库新增一个可跑通的 `cfsolve-server`：REST 形式的无状态 HTTP 服务，被
`anyget-crawler-sl` 这类爬虫项目调用，用来解 Cloudflare 的两种盾——turnstile 组件换
token、挑战页换 `cf_clearance`——**并支持把「调用方已经抓到的 429 挑战页」整链跑完：替
调用方提交 clearance form，把源站随后的响应连同新 clearance 交回**。同时交付一份自己的 API 契约文档。

终点是「能部署 + 契约可交付」，不是「已上线」。

## Notes

**领域**：Cloudflare 的「token 版盾」与「cookie 版盾」在调用方有既定叫法，见
`~/work/anyget-crawler-sl/CONTEXT.md`；本服务的术语见本仓库 `GLOSSARY.md`。

**每个会话都应参考的材料**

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

**go/no-go**：「多 profile 内置」与「整链验收」都压在一张票上——[把 chrome profile 移植进本仓库](issues/03-task-port-chrome-profile.md)。
它实测失败（Chrome profile 对当前 CF 构建已过期）则本图暂停，转为 profile 采集 effort（Out of scope）。
本仓库即 fork，不追上游（上游作者已声明不再维护）。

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

## Not yet specified

- 多副本下「同 proxy 串行」失效——契约只承诺**同一副本内**串行；届时是按 proxy 做一致性路由，
  还是明确放弃，等部署形态定了才有答案。

## Out of scope

- **兼容 FlareSolverr `/v1`**：放弃 Prowlarr / Jackett / Sonarr 直接对接的能力（决定见
  `docs/adr/0001`）。
- **改造 `anyget-crawler-sl` 侧代码**去调用本服务：另一个 effort，本图只负责服务的形状。
- **渲染 DOM / 截图 / 真实浏览器能力**：cfsolve 不渲染、不截图、不跑页面 JS 于 DOM 上。
- **从零采集新的浏览器 profile**：本图只移植现成的 chrome profile（03）。
- **`sessions.*` 与服务端 cookie jar**：服务无状态（决定见 `docs/adr/0002`）。
- **推送镜像到 harbor / CI 加 docker job**：上线运维。Dockerfile 放仓库根，镜像名与 tag 由部署方定。
- **profile 过期后的重新采集**：人工开浏览器跑 `capture-proxy`，是另一个 effort。本图只负责把
  `Unsupported` 变成可观测信号（07）。
- **同步上游 cfsolve**：上游作者已声明不再维护，本仓库即 fork。
- **代发任意请求（`method`/`body`/`headers`）**：tokenfive 的 `send_py` 那种能力。cfsolve 的 `FetchedPage`
  没有 method/body 入口，且它把服务变成 open relay。POST 触发的挑战让调用方自己发、把页面交过来。
