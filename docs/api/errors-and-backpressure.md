# API 契约（二）：错误、背压、鉴权、重试边界

**状态**：草稿（命名已对齐 04a 的 snake_case 决定），由 [04b](../../.scratch/cfsolve-server/issues/04b-grilling-errors-and-backpressure.md) 产出。
并入 `docs/api/API.md` 时，本文件第 1–9 节依次成为 API.md 的「错误响应」「错误码」「背压」
「鉴权」「重试边界」「proxy 规范化」「版本字段」几章。端点的**路径、输入字段、成功响应形状**
由 [04a](../../.scratch/cfsolve-server/issues/04a-grilling-endpoint-shape.md) 定，本文件不重开；
`/health`、日志、`X-Request-Id` 的形状由 [07a](../../.scratch/cfsolve-server/issues/07a-grilling-health-logging.md) 定。

依据：`research/01` §Q6（错误码底稿）、`research/02` §6（容量与重试数字）、
`reviews/scope.md` §四（幂等性、proxy 缺省）、`docs/adr/0002`（无状态、proxy 必填）。
凡写「源码」的断言都指到本仓库 `6739e16` 之后的代码。

---

## 1. 错误响应的形状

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

- `code` 是**闭集**：只能取 §2 表里的值。服务端不得在运行时发明新 code；`#[non_exhaustive]`
  的错误映射落到 default 分支时用 `internal_error`，并把原始错误写日志（§2、§10）。
- `message` 是**给人看的**，不含机器可解析信息；**永不含**：proxy 凭据、turnstile token、
  `cf_clearance` 的值、页面 HTML。服务端自己拼 message（模板 + 脱敏后的库错误链），
  例外见 §2 的 `unsupported_challenge`。
- `retryable` 是**严格语义**：「把这一次请求**原样重发**有可能成功」。
  它不等于「这个错误是临时的」。尤其 `/clearance/from-response` 有特殊规则（§3）。
- `details` 可以缺席，但字段名一旦出现就按 §2 的明细表解释。它承载结构化信息（上游状态码、
  失败 stage、可用 profile、等待毫秒数），避免调用方正则解析 `message`。
- `Content-Type: application/json; charset=utf-8`。**没有 HTML 错误页**，包括 404/405 与
  框架自己产生的拒绝（body 超限、JSON 语法错）。
- `request_id` 与 07a 的 `X-Request-Id` 同值，便于把响应和日志对上。
- 成功响应的 HTTP 状态码恒为 2xx；**上游/源站的状态码只出现在 body 里**（`from-response`
  的 `page.status`，或本文件 `details.upstream_status`），绝不用它决定本服务的状态码
  （依据 `research/01` §Q3：clearance form 的响应可能是 4xx/5xx）。
- **JSON 字段名一律 snake_case；HTTP 头名保持惯例大小写。由 04a 定。**

---

## 2. 错误码表

`retryable` 一列给的是 `/turnstile` 与 `/clearance` 上的取值；`/clearance/from-response`
的差异见 §3。「出现端点」一列让调用方知道某个 code 根本不该从某个端点出现。

| `code` | HTTP | `retryable` | 含义 | 调用方该怎么做 | 出现端点 |
| --- | --- | --- | --- | --- | --- |
| `invalid_request` | 400 | `false` | 请求不能被解释：缺字段、类型错、JSON 语法错、`page_source=blank` 却没给 `sitekey`、`html` 为空串。`details.field` 指到出问题的字段 | 改请求。重发同样的请求不会有别的结果 | 全部 |
| `proxy_required` | 400 | `false` | `proxy` 缺席、为 `null`、为空串。服务不设默认代理，直连必须显式写 `"direct"`（`docs/adr/0002`） | 传 `proxy`。这是契约里唯一不接受「省略即默认」的字段 | 全部 |
| `invalid_proxy` | 400 | `false` | `proxy` 有值但不符合 §8 的规范化规则：scheme 不在四个之内、缺端口、带 path/query、非法字符 | 修 proxy 字符串。**不要**指望服务"猜"你的意思 | 全部 |
| `unknown_profile` | 400 | `false` | `profile` 的名字不在本副本内置的 profile 里。`details.available_profiles` 列出可用名字 | 从 `GET /` 或 `details` 里挑一个名字。**不接受文件路径**：服务不打开调用方指定的任意资源（理由同 §8） | 全部 |
| `missing_set_cookies` | 400 | `false` | `/clearance/from-response` 缺 `set_cookies`。缺了就无法承诺返回完整 cookie 集（`research/01` §Q1） | 把那次导航的全部 `Set-Cookie`（含重定向链上的）原样带上 | `from-response` |
| `unauthorized` | 401 | `false` | 服务配置了 `CFSOLVE_SERVER_TOKEN`，而请求没带或带错 `Authorization: Bearer`（§5） | 加 token。响应带 `WWW-Authenticate: Bearer` | 全部（`/health`、`/ready` 除外） |
| `not_found` | 404 | `false` | 路径不存在（框架层） | 检查路径；路径前缀由 04a 定 | 全部 |
| `method_not_allowed` | 405 | `false` | 路径存在但方法不对（框架层）。`Allow` 头给出允许的方法 | 换方法 | 全部 |
| `payload_too_large` | 413 | `false` | 请求 body 超过上限（默认 4 MiB；`html` 是主要体积来源） | 先确认你给的是响应原始 body，不是编码后的 base64 或 HAR | 全部 |
| `not_a_challenge_page` | 422 | `false` | 输入不是 CF 的 challenge page：`Blocked{status}`（非 2xx 且不像挑战页）与 `NotChallenged`（2xx 且不像挑战页）**合并**成这一个 code。`details.upstream_status` 是源站状态码（2xx 即 `NotChallenged`）。CF 改版导致页面里再也找不到那一条 orchestrator 路径时也落这里（`src/challenge/orchestrator.rs:52-76` 的 `Ok(None)` 分支） | 别重发。① 你抓的可能是应用自己的 403/429（`details.upstream_status` 会露馅）；② 若确实是 CF 页面，就是本仓库跟不上这次改版 —— 报给运维，别重试 | `clearance`、`from-response` |
| `challenge_page_not_cleared` | 422 | `false` | `/turnstile` 撞到了 challenge page（`Error::Challenged{status}`，`src/session/widget.rs:176`，只可能由 `Expect::Widget` 产生）。`details.upstream_status` 是那次 403/429 | **换成 `POST /clearance`**（GET 触发）或 `POST /clearance/from-response`（POST 触发），并把 `details.upstream_status` 那一次的 `Set-Cookie` 一并带上。重发 `/turnstile` 不会变好 —— 这就是 `retryable: false` 的含义 | 只有 `/turnstile` |
| `queue_full` | 429 | `true` | 有界队列已满（默认 32 个在等），请求被立即拒绝，**没有开始 solve** | 按 `Retry-After` 退避，或换 proxy / 换副本。`details.queue_depth` 给当前队列深度 | 全部 |
| `internal_error` | 500 | `true` | 服务自身故障、未识别的错误变体（§10 的 default 分支），或**库的程序分析失败但 `cf_build` 没变**（`Error::Analysis`：程序到了、也解析了，但它要的字段不在里面，见 §9） | 原样重发 1 次 —— 服务内部已经重试过 1 次。仍失败就带着 `request_id` 报运维 | 全部 |
| `internal_storage_error` | 500 | `false` | 调试产物落盘失败（`Error::Sink`）。只在按需开启产物时可能出现（07b） | 同上；这是服务端故障，不是你的输入问题 | 全部 |
| `unsupported_challenge` | 501 | `false` | **CF 换了构建，这个挑战本仓库不认识**：脚本解析失败、`Form::recover/resolve` 失败（新构建、表单不再是 urlencoded）、页面没有 widget 容器/loader。`src/error.rs` 的兜底（`Error::Unsupported`），以及程序分析失败**但本次 solve 观测到的 build 与最近一次成功 solve 的 build 不同**时的归类（见 §17）。build 没变的那种归 `internal_error` | 别重发，别换 proxy。**这是「该升级 profile / 该升级库」的信号**，报给运维。`message` 是**库的原始错误链**（只脱敏凭据），供 07b 做「新出现的 reason」告警 | 全部 |
| `upstream_unreachable` | 502 | `true` | 传输层失败：连接、超时、截断的响应体（`Error::Network`，`src/error.rs:67`）。实测约 1/3 的 `challenges.cloudflare.com` 连接会以 `unexpected EOF` 失败（`docs/usability-test-2026-11-30.md:130-140`） | 原样重发（服务内部已经重试过 1 次，见 §7）。连续多次就要怀疑 proxy 本身 | 全部 |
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
| `retry_with` | 全部 | `same_request` / `refetch_input` / `none`，见 §3。**唯一需要机器读的重试指示** |
| `attempts` | 任何开始过 solve 的错误 | 本次请求实际发起的 solve 次数，`1` 或 `2`。排队/鉴权/校验类错误**不带**这个键（没开始过） |
| `stage` | `cloudflare_rejected`、`clearance_submit_unknown`、`solve_timeout`、`upstream_unreachable` | 失败时已进入的 stage；从未进入任何 stage（导航期失败）时**缺席** |
| `upstream_status` | `not_a_challenge_page`、`challenge_page_not_cleared` | 源站/CF 那次响应的状态码 |
| `field` | `invalid_request`、`missing_set_cookies`、`payload_too_large` | 出问题的请求字段名 |
| `available_profiles` | `unknown_profile` | 本副本可用 profile 名字的数组 |
| `proxy_host` | 任何通过 proxy 校验后发生的错误 | 脱敏后的 `scheme://host:port`，便于核对「是不是这个出口」 |
| `queue_depth` / `waited_ms` | `queue_full` / `queue_timeout` | 队列深度 / 实际等待毫秒 |

---

## 3. `retryable` 与 `retry_with`：一次请求被消费了没有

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

## 4. 拒绝的优先级（同一请求命中多条规则时报哪个）

检查顺序固定，避免「队列满」掩盖「token 错」这类不可调试的结果：

1. 路由 → `not_found` / `method_not_allowed`
2. 鉴权 → `unauthorized`
3. body 体积 → `payload_too_large`
4. JSON/字段 schema → `invalid_request`
5. 字段语义 → `proxy_required` → `invalid_proxy` → `unknown_profile` → `missing_set_cookies`
   （`max_timeout` 越界不报错，按 04a 的 clamp 35 000–180 000 处理）
6. 入队 → `queue_full`
7. 等待 → `queue_timeout`
8. solve
9. 退出中 → `shutting_down`（可在第 1 步之后任何时刻短路，已入队的请求正常跑完）

---

## 5. 鉴权

- `Authorization: Bearer <CFSOLVE_SERVER_TOKEN>`。
- 环境变量**未设置**：不鉴权，启动时打一条 WARN（一行：`CFSOLVE_SERVER_TOKEN unset; the API is open`）。
- 环境变量**已设置**：缺失或错误 → `401` + `code: unauthorized` + `WWW-Authenticate: Bearer`。
  比较用恒定时间比较；token 本身不进日志、不回显、不接受 query 参数形式。
- `/health` 与 `/ready`（形状见 07a）**不鉴权**：探针没法带 token，且它们不含任何 solve 能力。
- 空字符串的 `CFSOLVE_SERVER_TOKEN` 等同未设置，但要打 WARN 说明「配置为空，按未配置处理」——
  静默把鉴权关掉是最差的默认。

理由（`reviews/scope.md` §二 第 1 条）：服务是一个能把任意流量从**本机 IP** 发出的 open relay
（proxy 由调用方传），即便只在内网，最小鉴权也比没有强。

---

## 6. 队列与背压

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
- **同一副本内同 proxy 串行**，键见 §8。跨 proxy 并行，跨副本不保证（`map.md` 的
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

## 7. 重试边界与幂等性

### 服务内部重试（对调用方不可见，只影响 `attempts` 与耗时）

- 触发条件：`code ∈ {upstream_unreachable, cloudflare_rejected}` **且** `details.stage` 缺席或
  属于 `{initial, probes, interaction, orchestrator}` **且** 剩余 `max_timeout` 预算 ≥ 15 000 ms。
- 次数：**1 次**。间隔 250–750 ms 均匀抖动。
- 不重试：`Config`（`invalid_proxy`/`invalid_request`）、`Unsupported`、`Sink` ——
  改参数才有用（`research/02` §6）。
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
  后无从判断它是不是「已经提交了」。库改动见 §10。
- `Stage` 的 sticky 范围要覆盖 **`Stage::Clearance` 那一发之后的整段**
  （`src/session/challenge_page.rs:300-334`：form 解析、`submit_form`、`accept_clearance`），
  不只是 `submit_form` 本身。因为 `Form::recover` 失败（`:302`）与 `accept_clearance` 的
  `bail!("the clearance form set no cf_clearance cookie")`（`:362`）现在都会落进 `Unsupported`，
  而它们发生在副作用之后，绝不能允许调用方按「换个 profile 再试」处理。

### 调用方侧的三条义务（写进 `API.md` 的接入约束）

1. 重试只认 `retryable`，不认状态类（§3）。
2. `/clearance/from-response` 的输入是**一次性的**：收到任何错误都重新发起原始 POST 拿新的
   429 页，而不是重发同一份（`reviews/scope.md` 缺-6）。
3. 解盾用的 proxy 必须与后续取单用的 proxy 相同 —— `cf_clearance` 绑 IP + UA。服务无状态，
   不会（也不能）替调用方保管这个对应关系。

---

## 8. proxy 的规范化规则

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

## 9. 版本字段

`GET /` 的 body 形状由 04a 定；这里定**三个字段各是什么**，这样「profile 过期」才有得排。

| 字段 | 值 | 语义 |
| --- | --- | --- |
| `version` | `CARGO_PKG_VERSION`，今天 `0.2.0` | **服务本体的构建版本**。行为（码表、队列语义）可能随它变 |
| `cfsolve_version` | 库版本，今天 `0.2.0` | **解盾库的版本**。今天与 `version` 相等，因为 server 是同 crate 的一个 bin（`Cargo.toml` 无独立包）；仍然分两个字段报，将来拆包时契约不用改 |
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

## 10. 对 08 的要求（可逐条验收）

### 库改动（都在 08 范围内）

1. **stage 上错误**。让 `Error` 能回答「失败时到了哪一步」：
   - 新增 crate 内部标记 `struct AtStage(Stage)`（实现了 `Display`，只为挂在 `anyhow` 链上）；
   - 在 `Channel::post`（`src/session/channel.rs:118-170`）挂当前 stage；
   - 在 `OrchestratorSession::clear` 里把 `Stage::Clearance` 那一发之后的整段
     （`src/session/challenge_page.rs:300-334`）包成「sticky `AtStage(Stage::Clearance)`」；
   - 公开 `impl Error { pub fn stage(&self) -> Option<Stage> }`：`Rejected` 直接返回，
     其余变体扫 `anyhow` 链找 `AtStage`；
   - 单测：导航失败 → `None`；`submit_form` 传输失败 → `Some(Clearance)`；
     `Form::recover` 失败 → `Some(Clearance)`；`accept_clearance` 无 cookie → `Some(Clearance)`。
2. **`cf_build` 的观测口**。现在库**没有任何**公开途径拿到 `api.js` build：
   `ApiScript.build` 是 `pub(crate)`（`src/embedding_page/extra_params.rs:43-58`），
   `Clearance` 只有三个字段（`src/session/widget.rs:41-48`），`Outcome::Token(String)` 是个裸
   `String`（`:31-36`），`Sink` 只有 `artifact`/`progress`（`src/session/sink.rs:9-14`）。
   最小改动：`Options` 加 `pub observe: Option<Arc<dyn Observe>>`，
   `pub trait Observe: Send + Sync { fn api_script(&self, build: &str, route: &str); }`，
   在 `EmbeddingPage::new`（`src/session/initial.rs:171-190`，两个调用点 `:221` 与
   `src/session/challenge_page.rs:226` 都经过它）回调一次。
   - 不要用「解析 `progress` 文案」取 build：那是给人看的散文，不是契约。
   - 不要把 build 塞进 `Sink`：`research/02` §4 已定服务默认 `sink = None`，把契约字段绑在
     调试通道上会让那条决定自相矛盾。
   - 若 08 决定不做，则 `cf_build` 恒为 `null`，必须在 `API.md` 里写明「本字段暂不可用」，
     并接受「profile 过期只能靠 `unsupported_challenge` 告警」这个更弱的信号。
3. **启动期 profile 校验要真的覆盖 `check_own`**。`Browser::read` 不调用
   `HeaderOrder::check_own`（它只在 `BrowserClient::try_new` 里，`src/http/client.rs:109`），
   所以 08 现在写的「启动时 `Browser::read` 全部 profile，任一失败即拒绝启动」**抓不到**坏
   header 序。要么加一个不联网的 `Browser::verify(&self) -> Result<(), Error>`（内部 build 一次
   client 后丢掉），要么接受「请求期 `Config` → `500 internal_error`」。

### 错误映射

4. 一张 `match` 覆盖 §2 全部 code + `#[non_exhaustive]` 的 `_ => internal_error` 分支
   （`Error` 与 `Stage` 都是 `#[non_exhaustive]`：`src/error.rs:14`、`src/session/channel.rs:42`），
   default 分支必须 `tracing::error!` 带 `request_id` 与原始错误链。
5. `Config` 在请求期的处理：先由服务自己完成 §8 的 proxy 校验，使 `Proxy::all` 不会失败；
   于是请求期再出现 `Config` 只能是 profile/header 缺陷 → `500 internal_error`（不是 400）。
   `page_source=blank` 且没给 `sitekey` 必须在 schema 校验阶段就被拦成 `invalid_request`，
   不能让库的 `Error::Config`（`src/solver.rs:99-103`）走到映射表。
6. `details.retry_with` 按 §3 的 `(code, endpoint)` 计算。

### 队列 / 超时 / 重试

7. `Semaphore(MAX_CONCURRENCY)` + 有界队列 + **proxy 键锁先于槽位**（§6）。
8. `QUEUE_WAIT_MS` 与 `max_timeout` 两套计时（§6），各自的 code 不许混。
9. 内部重试的条件里包含「剩余预算 ≥ 8 s」（06a 实测每轮 solve 9–14 s，`research/06a-harness.md`），
   且重试期间持有 proxy 锁（§7）。
10. `X-Queue-Position` / `X-Queue-Wait-Ms` 在成功与失败响应上都出现；`queue_full` 带
    `Retry-After`。

### 鉴权 / 版本

11. `CFSOLVE_SERVER_TOKEN` 三态（未设 / 设了 / 设成空串），`/health`、`/ready` 豁免，
    401 带 `WWW-Authenticate: Bearer`（§5）。
12. 启动清空 proxy env 并记日志（§8.8）；`GET /` 报 §9 三个字段。

### 测试（08 已经列了一些，这里是补全后的清单）

13. 错误码映射表逐条（含 default 分支）；`retryable` 的 `(code, endpoint)` 矩阵。
14. `Error::stage()` 的四个用例（§10.1）。
15. proxy 规范化：`direct`、`socks5://h:1080`、`ftp://h:1` → 400、缺端口 → 400、
    带 path → 400、`user:pass@` 在串行键与 `proxy_host` 里被剥掉、`direct` 与
    `socks5://h:1` 不同键、`http://H:1` 与 `http://h:1` 同键。
16. 队列：满 → 429+`Retry-After`；排队超时 → 503；同 proxy 3 并发 → 串行；
    `X-Queue-Wait-Ms` 单调非减地覆盖整个等待。
17. 幂等性：`/clearance/from-response` 上 `upstream_unreachable` 的 `retryable=false` 且
    `retry_with=refetch_input`；`Stage::Clearance` 之后的失败**不重试**（`attempts == 1`）。
18. 鉴权三态 + `/health` 豁免。

---

## 11. 与其它票的边界

- **04a**：路径、输入字段、成功响应、`page.html` 上限、`max_timeout` 的 clamp、`openapi.yaml`
  与校验脚本。本文件只提供码表、`retryable` 矩阵、状态码与 `details` 键。
- **07a**：`/health`、`/ready`、日志字段、`X-Request-Id` 的生成与透传、凭据脱敏的具体实现。
  本文件只规定「错误 body 里有 `request_id`」「凭据不得出现在日志」。
- **07b**：指标名与告警口径。本文件为它提供可用的信号面：`details.stage`（区分 `clearance`
  重试价值）、`details.upstream_status`（区分「代理 IP 被封」与「CF 改版」）、
  `unsupported_challenge` 的 `message` 原文（哈希成 reason 标签）。
  **注意**：`unsupported_challenge` 与 `not_a_challenge_page` 都会因 CF 改版而上升 ——
  前者是「页面像挑战页但读不懂」，后者是「页面已经不像挑战页了」（`src/challenge/orchestrator.rs:52-76`
  的 `Ok(None)`）。只对前者告警会漏掉一半改版。
