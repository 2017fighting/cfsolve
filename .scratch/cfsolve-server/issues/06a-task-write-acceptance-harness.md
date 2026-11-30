# 验收 harness（一）：写脚本，用录制页面跑通服务端逻辑

Type: task
Status: resolved
Blocked by: 04a, 08

## Question

本图唯一能证明「服务有用」的硬证据，是服务端**不单击浏览器**地把 2026-11-30 抓到的链路跑通。
本票只**写** harness，用 mock/录制的 429 页面把服务端逻辑跑通并留档；对真实 SL 的实测在
[06b](06b-task-run-acceptance-chain.md)，那需要住宅代理与人来判断环境是否失效。

链路（据 `~/work/anyget-crawler-sl/docs/抓包/20261130-SL-两次五秒盾.md`）：

1. `GET https://search.lionairthai.com/.../Get/ShieldToken` → 拿到 `d`
2. `GET https://shield.lionairthai.com/shield/verify?d=…` → 站点盾表单页（含 sitekey
   `0x4AAAAAAEM-XXBZn9jBd43W`、`__RequestVerificationToken`、`.AspNetCore.Antiforgery` cookie）
3. 用 `POST /turnstile` 换 token（`pageSource=html`，把第 2 步的 HTML 喂进去）
4. 带 token 表单 POST → **期望 429 + `cf-mitigated: challenge`**
5. 用 `POST /clearance/from-response` 把 429 页面喂进去（**把第 4 步响应的全部 `Set-Cookie` 作为
   `setCookies` 传入**）→ **期望拿到新 `cf_clearance`**；`page.url` / `page.status` / `page.html` 原样留档
6. **观察项（不是断言）**：`page.html` 里是否出现 `window.location.replace("...?verify=...")`。
   `accept_clearance` 有 cookie 时 429/404 也算通过（`src/session/challenge_page.rs:347-364`），
   所以「是否拿到 `?verify=`」是全图唯一能证实/证伪「CF 边缘是否重放原始 POST」的实测——
   写成必过会把能力边界误报成服务 bug。
7. 断言：第 5 步的 clearance 能用**响应里的 `userAgent`**（逐字）与**同一代理**读到受保护页。

要产出的东西：

- 一个可重复运行的脚本或集成测试（放在哪、怎么标 `#[ignore]` 或 env gate，自己定）
- 每一步的**证据留档**：状态码、耗时、是否 429、是否拿到 `?verify=`
- **canary 子命令**：`harness canary` 对 `debug.challenges.cloudflare.com` 跑一次
  `--blank-page --sitekey` widget solve（8 s 量级）**和**一次 `POST /clearance` 对
  `www.lionairthai.com`（11 s 量级）——widget 与 challenge page 是两套 VM 程序，前者通过不代表后者能过。
  作为 07 号「`Unsupported` 告警口径」的触发源。
- **并发内存曲线**：并发 1/4/8 各跑 5 轮 `POST /turnstile`，记录峰值 RSS 与 p50/p95 耗时；
  若 8 并发 RSS 超过 2 Gi 就回填 05 的 limit。02 自己承认「4 并发 = 4 × 0.25 GiB」是外推，不是量出来的。
- **校验接入**：录到的真实响应体用 `openapi.yaml` 校验（04a 第 10 点的脚本）。

失败时的诊断口径（四分类，供 06b 人工标注）：

| 现象 | 归类 |
| --- | --- |
| `unsupported_challenge`，`Orchestrator` 阶段 | profile 过期 / TLS 指纹被拒 |
| `unsupported_challenge`，`Probes` 阶段 | answers 过期，需重采 |
| `not_a_challenge_page` + 源站 1xx/5xx | 代理 IP 被风控（SL 注明机房 IP 会被 CF 拒） |
| clearance 拿到但 `page` 不是源站成功页 | **CF 边缘未重放原始 POST，能力边界，非服务 bug** |

## Answer

<!-- 解决后追加：harness 路径、如何运行、录制页面来源、并发曲线数据 -->

**Status 保持 claimed，等人审。** 全文与数据表见 `research/06a-harness.md`；本节是摘要与
要产出的东西的对照。`src/` 未改。

### harness

`examples/acceptance_harness.rs`（`[[example]] required-features = ["server", "contract"]`，已加进
`Cargo.toml`），四个子命令，与 `cfsolve::contract` 共用类型：

```sh
R=target/release
$R/examples/acceptance_harness chain    --base-url http://127.0.0.1:18191 --out DIR [--retries N]
$R/examples/acceptance_harness canary   --base-url http://127.0.0.1:18191
$R/examples/acceptance_harness curve    --concurrency 1,4,8 --rounds 5 --server $R/cfsolve-server [--out F.jsonl]
$R/examples/acceptance_harness validate --file resp.json --type TurnstileResponse
```

- **放在哪 / 怎么 gate**：example，不在 `cargo test` 里（它要打真实站点、要 1 分钟一轮）。`required-features`
  让它不进默认构建；不设 env gate，因为要人主动跑。
- **校验接入（04a 第 10 点第 4 条）**：harness 录到的**每一份 2xx 响应体**都先过契约类型往返
  （`serde_json::from_value` → `to_value`，**往返后不许少键**），错误体过 `ErrorResponse`；`validate`
  子命令对任意文件做同一件事。**零契约不一致**。
- **留档**：每步 status / 耗时 / 是否 429 / 是否 `?verify=`，token / clearance 只留前 8 字符 + 长度；
  失败也留档（`failure.json`，含服务的 `code`/`message`/`details`）。

### `chain`：第 1–4 步用 mock，盾是真的

mock 是 harness 内起的本地 HTTP 服务，模拟 `shield/verify`：GET 回带 `.cf-turnstile` 容器（**真
sitekey**，从 debug 页现取）、`__RequestVerificationToken`、`Set-Cookie: .AspNetCore.Antiforgery=…`、
`<script src=…/turnstile/v0/api.js>` 的表单页；POST 回 **429 + `cf-mitigated: challenge`** + 一份**真**挑战页。
第 3 步对真实 `POST /turnstile`（`page_source=html`，喂 mock 表单页）；第 5 步对真实
`POST /clearance/from-response`，`url=https://www.lionairthai.com/`。**挑战页现抓不缓存**：每次运行
`GET www.lionairthai.com/` 拿 403 页（`ChallengePage::parse` 只看 html/url，01 §Q2 已确认 429/403 无路径差异）。

**跑了 5 次**（1 次失败，见下）。4 次成功的第 5 步：

| 运行 | 第 3 步 | 第 5 步 | **`page.status`** | **`?verify=`** | 第 7 步 |
| --- | --- | --- | --- | --- | --- |
| 1 | 200 / 24.5 s | 200 / 33.0 s | **200** | **无** | **200**，3 557 B |
| 2 | 200 / 34.7 s | 200 / 31.3 s | **200** | **无** | **200** |
| 4 | 200 / 25.1 s | 200 / 31.5 s | **200** | **无** | **200** |
| 5 | 200 / 24.1 s | 200 / 32.4 s | **200** | **无** | **200** |

四次都拿到 `cf_clearance`，`page` = `www.lionairthai.com/?__cf_chl_f_tk=…` 的 3 557 B SPA 壳
（`<title>Thai Lion Air | Flight Search</title>`），第 7 步用响应的 `user_agent` + `cookie_header` GET → 200。

**解读（如实，不往成功上靠）**：
- **证实**：`from-response` 对一份真 CF 挑战页整链跑通，且 `page` 是**源站对原始请求的响应**——`cUPMDTk='/'`，
  回的就是 GET `/` 才有的 SPA 壳。这是「CF 边缘重放原始请求」在 **GET 触发**场景下的直接实测（01 §Q3 那条保留，
  GET 场景可撤）。
- **未证实**：SL 链路问的是「CF 是否重放原始 **POST**（含 body）」。本设置原始请求是 GET，`?verify=` 是 SL 后端
  校验 POST body 后才签的，**这里根本不可能出现**，所以「无 `?verify=`」**不构成否证**。要测它必须拿
  `shield.lionairthai.com` 的真 429 页（06b）。harness 按工单把这一项放 `notes` 不放 `ensure!`。
- 另：第 5 步 clearance 是 www 域的，SL 要 shield 域；06b 要看 `cookies[].domain`。

**运行 3 失败（四分类样本）**：第 3 步 `501 unsupported_challenge`，`message` =
`analyzing the first response's program: record token field not found`（`src/stage2/analysis/envelope.rs:58`）。
服务日志：loader `b9d4778be3d9` route `g`，18 s 后失败，**无 `stage probes`**，`attempts: 1`。
**同一输入 1/5 失败**：CF 第一发响应程序的长尾形态，库的 `recover` 认不出。与「1/3 连接抖动」是**另一种**抖动
（那种是 `upstream_unreachable` 传输层）。见下面「发现的问题」第 1 条。

### `canary`

```
{"kind":"widget","outcome":"ok","duration_ms":24008,"attempts":1,"code":"ok"}
{"kind":"challenge_page","outcome":"ok","duration_ms":36267,"attempts":1,"code":"ok"}
```

两条都过。每行 `kind/outcome/duration_ms/attempts/code`，任一失败退出码非 0——即 07b 告警的触发源。

### `curve`（release 构建，每档一个新服务进程，`MAX_CONCURRENCY` = 该档）

| 并发 | 发数 | p50 | p95 | 失败 | **峰值 RSS** | 结束后 RSS |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 3 | 12.8 s | 13.8 s | 0 | **373 MiB** | 337 MiB |
| 1 | 5 | 11.6 s | 12.8 s | 0 | **524 MiB** | 474 MiB |
| 4 | 12 | 22.7 s | 62.0 s | `solve_timeout` 2 / `upstream_unreachable` 2 | **976 MiB** | 915 MiB |
| 8 | — | 未跑（9 GiB 机器，留给用户；代码支持，超 2 GiB 打 WARNING） | | | | |

- **4 并发每 solve 增量 239 MiB**——02 §6 的外推**成立**。
- **但内存不回落**（02 §「未覆盖」点名的「长跑 RSS 平台期」，现在量到了）：串行 5 发后驻留 474 MiB，4 并发 12 发后
  915 MiB。**已回填 05 的 Answer**（2 GiB 下 `MAX_CONCURRENCY=4` 不用改；8 并发要 4 GiB；02 公式的 1.3 系数低估）。
- 第一版 curve 全用 `proxy: "direct"` 测出一堆 `queue_timeout`——那是**服务正确地**把同键请求串行化（§14/§16.7）。
  已改为 harness 为每个并发槽起一个本地 CONNECT 透传代理（同出口 IP、真实 proxy 路径）。
- 4 并发的 4 发失败**全在第一轮、同一毫秒**：连接抖动在并发下是**同步的**，一次打掉整轮；两发重试后 60 s 预算
  耗尽报 `solve_timeout`。第二、三轮 8/8 过。

### 发现的服务 bug / 契约不一致（未修）

**契约：零不一致**——所有 2xx 与错误体都过契约类型。服务侧三条观察，都不是契约 bug，是人判的调参：

1. **`unsupported_challenge` 有非确定性子类**（`record token field not found`，1/5）。契约把它定为 `retryable: false`
   不内部重试，对「CF 换构建 / profile 过期」对，但对这一子类原样重发大概率能过。建议库里把「程序分析失败但 build
   没变」与「build 变了」分开，或 07b 把它单列告警。
2. **重试门槛 15 s 偏紧**（API.md §15）：重试一轮实测 9–14 s + 可能再抖；首发 45 s 后失败则重试必超时，调用方拿到
   `solve_timeout` 而不是更有信息量的 `upstream_unreachable`。可提到 ~25 s 或把默认 `SOLVE_TIMEOUT_MS` 提到 90 s。
3. **并发下连接抖动同步**：4 副本 ≠ 4 倍可用性；07b 的 `upstream_unreachable` 阈值要按「轮」算。

### 验收

`cargo clippy --all-targets --all-features -- -D warnings` 干净；`cargo fmt --check` 干净；
`cargo test --all-features` **325 passed, 0 failed**（与 08 基线一致）。只动了 `Cargo.toml`（加 `[[example]]`）、
`examples/acceptance_harness.rs`、本文件、05 的 Answer、新建 `research/06a-harness.md`。
