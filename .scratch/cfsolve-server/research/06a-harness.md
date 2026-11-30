# 06a 验收 harness：实测记录

日期：2026-11-30。对应工单 `../issues/06a-task-write-acceptance-harness.md`。
代码：`examples/acceptance_harness.rs`（`[[example]] required-features = ["server", "contract"]`）。
机器：12 核 / 9 GiB，直连（无 `*_PROXY`），出口 NRT。CF api.js build 全程 `b9d4778be3d9`。

本文只记实测到的事实与解读。**不改 `src/`**：发现的服务侧问题写在 §7，留给人判。

## 1. harness 是什么

一个 example，四个子命令，与 `cfsolve::contract` 的类型共用同一份定义——harness 每录到一份 2xx 响应体，先用契约类型 `serde_json::from_value` 过一遍，**且往返之后不许少键**（响应里出现契约类型没有的字段 → 直接失败），然后才从里面读结论。

```sh
H=target/release/examples/acceptance_harness   # 或 debug
$H chain    --base-url http://127.0.0.1:18191 --out DIR [--retries N]
$H canary   --base-url http://127.0.0.1:18191
$H curve    --concurrency 1,4,8 --rounds 5 --server target/release/cfsolve-server [--out F.jsonl]
            # 对已在跑的服务：--base-url URL --pid PID
$H validate --file resp.json --type TurnstileResponse
```

子命令的边界：

| 子命令 | 打谁 | 不打谁 |
| --- | --- | --- |
| `chain` | 本地 mock（第 1/2/4 步）、真实服务（第 3/5 步）、`debug.challenges.cloudflare.com`（取 sitekey）、`www.lionairthai.com`（取挑战页、第 7 步验 cookie） | **`shield.lionairthai.com`**（06b 的人工段） |
| `canary` | 真实服务 × 2（widget blank + challenge page） | — |
| `curve` | 真实服务（harness 自己 spawn，`MAX_CONCURRENCY` = 被测并发） | — |
| `validate` | 文件 | — |

### 1.1 `chain` 的 7 步怎么搭

工单的链路里第 1–4 步在 `shield.lionairthai.com`，那需要住宅代理。06a 用 mock 替掉它的**站点**部分，但**盾是真的**：

| 步 | 工单原文 | 06a 的实现 | 真的成分 |
| --- | --- | --- | --- |
| 1 | `GET /Get/ShieldToken` → `d` | mock 自己 mint 一个 `d` | — |
| 2 | `GET shield/verify?d=` → 表单页 | **mock**：`<form id=turnstileForm>` + `.cf-turnstile` 容器（**真 sitekey**）+ `__RequestVerificationToken` + `<script src=…/turnstile/v0/api.js>`，`Set-Cookie: .AspNetCore.Antiforgery=…` | sitekey 是真的 |
| 3 | `POST /turnstile`（`pageSource=html`） | **真实服务**，`page_source=html`，把第 2 步的 mock 表单页 HTML 原样喂进去，不传 `sitekey`（让服务读容器） | **CF 真解 widget** |
| 4 | 带 token 表单 POST → 429 | harness 把表单 POST 到 mock，mock 回 **429 + `cf-mitigated: challenge`** + 一份**真**挑战页 + `__cf_bm` | 挑战页是真的 |
| 5 | `POST /clearance/from-response` | **真实服务**，`url=https://www.lionairthai.com/`，`html` = 第 4 步那份，`set_cookies` = 第 4 步全部 `Set-Cookie` + 第 2 步的 antiforgery | **CF 真解 challenge page，真向源站提交 clearance form** |
| 6 | 观察 `?verify=` | 从第 5 步 `page.html` 里找 `?verify=` | — |
| 7 | 用响应的 `userAgent` + 同代理读受保护页 | harness 用响应的 `user_agent`（逐字，并断言它 = profile 的 UA）+ `cookie_header` GET `www.lionairthai.com/` | **真 cookie 验真** |

**挑战页从哪来**：每次 `chain` 运行，harness 用 `chrome-158-windows` 的 client（`Transport::read(..).client()`，与服务的 transport 一致）现 `GET https://www.lionairthai.com/`，拿到 **403** 挑战页（5 932 B），连同 jar 里的 cookie 一起交给第 4/5 步。**不缓存**：`cRay`/`cITimeS`/`md`/`mdrd` 绑时效（四次运行四组不同的值，见 §2）。

**为什么 403 页能当 429 页用**：`ChallengePage::parse(html, url)` 只看 HTML 与 URL（`src/challenge/orchestrator.rs:52-76`），research 01 §Q2 已确认 POST+429 与 GET+403 在 `clear_fetched` 整链上**无代码路径差异**；`status` 字段只在「HTML 不是挑战页」时才被读（API.md §7.1）。harness 仍把 `status` 如实传成 403（不是伪装成 429）——服务端不读它，不影响结果；06b 拿到真 429 页时这个字段自然就是 429。

**为什么 `url` 是 `www.lionairthai.com/`**：第 4 步那份挑战页是 CF 对 `GET www.lionairthai.com/` 的回答，页内 `cZone='www.lionairthai.com'`、`cUPMDTk='/?__cf_chl_tk=…'`。挑战与 zone 绑死，喂别的域 CF 会拒。这决定了 §3 的解读边界。

**脱敏**：`token` / `cf_clearance` / `cookie_header` 只留前 8 字符 + 长度（`1.vyA0yA…(773 chars)`）；mock 看到的表单 body 每个字段值同样处理。

留档（`DIR/chain-N/`）：`summary.json`（每步 status/耗时/是否 429/是否 `?verify=`）、`exchanges.json`（第 3/5 步脱敏后的请求与响应）、`step5-page.html`、`challenge.html`、`mock-served.json`。失败也留档（`failure.json`：已完成的步骤 + 服务的 `code`/`message`/`details`）。

## 2. 第 B 部分实测：chain × 3（实际跑了 5 次）

服务：`target/debug/cfsolve-server`，`PORT=18191 MAX_CONCURRENCY=4 DEFAULT_PROFILE=chrome-158-windows`。
**注意是 debug 构建**：单次 solve 24–36 s（release 是 8–14 s，§5），所以本节的耗时不可与 02 §6 比；结论性的 status / `?verify=` / cookie 有效性不受构建影响。

| 运行 | 第 3 步 `/turnstile` (html) | 第 4 步 mock | 第 5 步 `/clearance/from-response` | **第 5 步 `page.status`** | **`?verify=`** | 第 7 步 带 cookie GET |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 200，24 523 ms，attempts 1，token 773 chars | 429 + `cf-mitigated` | 200，32 974 ms，attempts 1 | **200** | **无** | **200**，3 557 B |
| 2 | 200，34 720 ms | 429 | 200，31 277 ms | **200** | **无** | **200**，3 557 B |
| 3 | **501 `unsupported_challenge`**，18 279 ms | — | — | — | — | — |
| 4 | 200，25 116 ms | 429 | 200，31 491 ms | **200** | **无** | **200**，3 557 B |
| 5 | 200，24 080 ms | 429 | 200，32 417 ms | **200** | **无** | **200**，3 557 B |

每次喂进第 5 步的挑战页都不同（证明没缓存）：

| 运行 | 挑战页 `cRay` | `cITimeS` | `cType` / `cZone` |
| --- | --- | --- | --- |
| 1 | `a627b4d52944268f` | 1796019208 | managed / www.lionairthai.com |
| 2 | `a627b80c5fe15282` | 1796019340 | 同 |
| 4 | `a627bb802a19eb90` | 1796019481 | 同 |
| 5 | `a627bf050b98fdd7` | 1796019625 | 同 |

第 5 步四次都返回：`page.url = https://www.lionairthai.com/?__cf_chl_f_tk=<与 cUPMDTk 同一个 token>`，`page.html` = 3 557 B 的 `<title>Thai Lion Air | Flight Search</title>` SPA 壳（与 03b 实测的 cleared page 同大小）。第 7 步用响应里的 `user_agent` + `cookie_header` 读 `www.lionairthai.com/` 四次全 200 → **clearance 是真的、与 IP+UA 绑定生效**。

### 运行 3 的失败（四分类样本）

```
501 unsupported_challenge
analyzing the first response's program: record token field not found
```

- 服务日志：`loader b9d4778be3d9 route g` → 18 s 后 `failed`，**没有 `stage probes` 行**（即第一个 payload 的 POST 响应回来后、进探针之前就败了），`attempts: 1`。
- 库侧：`src/stage2/analysis/envelope.rs:58`——静态分析在 **CF 第一发响应的程序**里找不到「写 probe token 的那个字段名」。
- 同一份输入（同一个 sitekey、同一类表单页）运行 1/2/4/5 都过。所以这不是 profile 过期、不是 IP 被风控（那会是 `not_a_challenge_page`），是 **CF 那一发程序的长尾形态**恰好是库的 `recover` 认不出的。按工单四分类归 **`unsupported_challenge`（Orchestrator 之前）→「profile/库需升级」**，但它是非确定性的（≈1/5），与 02 已知的「1/3 连接抖动」是**两种不同的抖动**：那种是 `upstream_unreachable`（传输层），这种是 `unsupported_challenge`（程序形态）。契约把后者定为 `retryable: false`，服务不内部重试——这个分类对不对，见 §7 第 3 条。

## 3. 第 5 步的观察与解读（工单的「唯一实测」）

**观察到的事实**：`page.status = 200`，`page.html` 是源站 SPA 壳，**没有** `window.location.replace("…?verify=…")`，全文不含 `verify`。

**这证实了什么**：

1. `POST /clearance/from-response` 对一份**真实** CF 挑战页整链跑通：解 orchestrator → widget → 完成回报 → `Form::recover/resolve` → 向源站 POST clearance form → 拿到 `cf_clearance` → **源站回了它对原始请求的响应**。`page.url` 落在 `cUPMDTk` 指向的地址、内容是 GET `/` 才有的 SPA 壳——这正是「CF 边缘在边缘完成校验后**重放了原始请求**」在 **GET 触发**场景下的直接证据。research 01 §Q3「为什么不能叫『CF 重放原始请求』」的那条保留，在 GET 场景下**可以撤销**。
2. 服务把这份响应如实交回（`page` 带 url/status/html），`cf_clearance` 可用（第 7 步）。

**这没有证实什么（能力边界，别过度读）**：

- 这里的原始请求是 **`GET /`**，不是 SL 链路的 **`POST /shield/verify`**。「CF 是否重放原始 **POST**（含 body）」在 06a 的环境里**无法测**：那需要 `shield.lionairthai.com` 的真 429 页（住宅代理，06b）。`?verify=` 是 SL 站点后端校验了原始 POST body 里的 `cf-turnstile-response` 之后才签的，**在本设置里根本不可能出现**——所以「无 `?verify=`」在这里**不构成任何否证**。这正是工单要求「观察不断言」的原因，harness 也照此把它放在 `notes` 里而非 `ensure!`。
- 第 5 步的 `url` 是 `www.lionairthai.com`，clearance 是 **www 域**的；SL 链路需要的是 `shield.lionairthai.com` 域的 clearance。cookie 的 domain 匹配（API.md §6「换子域就用不上」）在 06b 要重点看。

## 4. canary

```
{"kind":"widget","outcome":"ok","duration_ms":24008,"attempts":1,"code":"ok"}
{"kind":"challenge_page","outcome":"ok","duration_ms":36267,"attempts":1,"code":"ok"}
```

两条都过，`attempts: 1`（debug 构建，耗时不作数）。widget 走 `page_source=blank` + debug 页现取的 sitekey；challenge page 走 `POST /clearance url=www.lionairthai.com`。两条是不同 VM 程序（loader route `g` 两者相同，但 challenge 路径多一次 orchestrator + clearance form），所以 canary 两条都要跑——这与工单设计一致。

输出格式即 07b 告警的输入：每行 `kind/outcome/duration_ms/attempts/code`，任一 `outcome != ok` 退出码非 0。

## 5. 并发曲线（release 构建）

**为什么必须用 release**：debug 下单次 solve 24–36 s，4 并发时第一轮直接把 60 s 预算顶穿（实测 `solve_timeout`），p50/p95 完全不可比。release 下回到 02 §6 的量级。

**harness 的两个坑（都已修，写下来免得 06b 再踩）**：

1. `proxy: "direct"` 是**一个**串行键（API.md §14「同 proxy 串行」、§16.7 `"direct"` 自成一个键）。4 并发全用 `direct` → 服务**正确地**把它们串行化，12 发里 8 发 `queue_timeout`（30 s）。第一版 curve 就是这样测出一堆假的 `queue_timeout`。现在 harness 为每个并发槽起一个**本地 CONNECT 透传代理**（直连、同出口 IP、走真实 proxy 代码路径），`proxy: http://127.0.0.1:<port>`，键各不相同。
2. `VmHWM` 是进程生命期的峰值，不是区间峰值。所以 **harness 为每个并发档 spawn 一个新服务进程**，`MAX_CONCURRENCY` = 该档，档与档之间不共享峰值。

| 并发 | 轮 × 发 | p50 | p95 | 失败 | 峰值 RSS | 结束后 RSS | 启动基线 | 每 solve 增量（峰值−基线）/并发 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 3 | 12 845 ms | 13 825 ms | 0 | **373 MiB** | 337 MiB | 18 MiB | 355 MiB（含首轮冷启动） |
| 1 | 5 | 11 585 ms | 12 785 ms | 0 | **524 MiB** | 474 MiB | 18 MiB | —（串行 5 发后的平台期，见下） |
| 4 | 3 | 22 658 ms | 62 005 ms | `solve_timeout` 2，`upstream_unreachable` 2 | **976 MiB** | 915 MiB | 18 MiB | **239 MiB** |
| 8 | — | 未跑（见下） | | | | | | |

**与 02 §6 外推的对比**：

- **每 solve 增量 239 MiB（4 并发）** 落在 02 的 188–243 MiB 区间上沿。02 的「4 × 0.25 GiB」**外推是对的**——这一条可以放心。
- **但 02 的 1.3 GiB 预算不成立**，因为 02 假设 solve 结束后内存还回去。实测**不还**：串行 5 发后 RSS 停在 474 MiB（基线 18 MiB），4 并发 12 发后停在 915 MiB。这就是 02 §「未覆盖」里点名但没量的「长跑 RSS 平台期」——现在量到了：**平台期 ≈ 历史最坏并发峰值 × 0.95，且随运行次数缓慢爬升**（c=1：3 发 337 → 5 发 474 MiB）。原因在 02 §5 已分析：Oxc arena 随 `parse` 新建、随作用域释放，但 glibc 不把页还给内核。
- 对 05 的含义：limit 要按**平台期**定，不是按「并发 × 单次 + 尾巴」。2 GiB limit 下 `MAX_CONCURRENCY=4` 的 976 MiB 峰值装得下，但余量只有 ~1 GiB，而不是 02 算的 ~0.7 GiB 余量 + 假设会回落。**8 并发**按每 solve 239 MiB 外推峰值 ≈ 18 + 8×239 ≈ 1.93 GiB，叠加平台期与一次取消尾巴（02 §5 的 ~225 MiB）**大概率越 2 GiB**。8 并发未跑：9 GiB 机器上其他会话在用 ~4 GiB，`MAX_CONCURRENCY=8` 的 release 服务峰值 ≈ 2 GiB，有余量但用户要求留给用户决定；harness 代码已支持 `--concurrency 8`，超 2 GiB 会打 `WARNING … revisit ticket 05's memory limit`。

**4 并发的失败形态（给 07b）**：12 发里 4 发失败，**全在第一轮**（4 发同时起）：

```
06:34:13.7–13.8  四发同时 loader（同一秒）
06:34:55.3       四发在 ~1 ms 内同时报 error sending request（challenges.cloudflare.com）
                 → 两发 retrying（attempts 1→2），两发直接 upstream_unreachable
06:35:14.9       两发重试的：60 s 预算耗尽 → solve_timeout（重试只剩 ~20 s 预算，而一轮要 ~12 s + 连接抖动）
06:35:17–36:03   第二、三轮 8/8 全过，9–14 s
```

也就是 **「1/3 连接抖动」在并发下是同步的**：同一时刻四发一起断，不是独立事件。02 的 1/3 是串行测的；并发时它变成「一次抖动打掉整轮」。重试规则（API.md §15：剩余预算 ≥ 15 s 才重试）在这里是满足的（45 s 时失败，剩 15 s），但 **15 s 不够一次完整的重试**（实测 9–14 s + 可能再抖一次）。

## 6. 与 03b / usability-test 的交叉

| 项 | 03b（release，串行，`challenge` CLI） | 06a（release，经服务） |
| --- | --- | --- |
| widget | 8.1–8.7 s | p50 11.6–12.8 s（经 HTTP + 本地代理一跳） |
| challenge page | 11.4–11.7 s | 第 5 步 31–36 s（debug）；release 未单独测 canary |
| cf_clearance 交叉验证 | 带 cookie+UA → 200，换 UA → 403 | 第 7 步带 cookie+响应 UA → 200 ×4 |
| 连接抖动 | 9 次 0 失败 | 串行 ~12 发里 0 次传输层抖动，**1 次 `record token field` 形态抖动**；并发 4 第一轮 4/4 同时断 |

## 7. 发现的服务/契约问题（未修，留人判）

1. **`unsupported_challenge` 有一个非确定性子类**：`analyzing the first response's program: record token field not found`（`src/stage2/analysis/envelope.rs:58`）。同一输入 1/5 失败，CF 那一发程序的长尾形态。契约把它定为 `retryable: false`、不内部重试，对「CF 换构建 / profile 过期」是对的，但对这一子类，**原样重发大概率能过**。建议：要么库里把这类「程序分析失败、但 build 没变」与「build 变了」分开（后者才是真的 `Unsupported`），要么 07b 告警把它单列。06b 人工标注时请留意 `message` 里是 `record … field not found` 还是别的。
2. **内存平台期与 05 的 limit**：见 §5。05 的 `2Gi / MAX_CONCURRENCY=4` 要回填；02 §6 的公式 `floor((mem − 0.02) / (0.25 × 1.3))` 的 1.3 系数低估了（它是「一次取消尾巴」，没算平台期）。
3. **重试预算 15 s 下限偏紧**：API.md §15「剩余 ≥ 15 000 ms 才重试」。实测重试一轮要 9–14 s（release）+ 可能再抖一次；60 s 默认预算下，若首发在 45 s 后才失败，重试几乎必超时，调用方拿到的是 `solve_timeout` 而不是更有信息量的 `upstream_unreachable`。两个选项：把门槛提到 ~25 s（宁可不重试、如实报 `upstream_unreachable`），或把默认 `SOLVE_TIMEOUT_MS` 提到 90 s。这不是 bug，是调参。
4. **并发下连接抖动是同步的**（§5）：同一秒四发一起 `error sending request`。对部署的含义：4 副本 ≠ 4 倍可用性；一次抖动打掉整轮。07b 的 `upstream_unreachable` 告警阈值要按「轮」而不是按「发」算。
5. 契约本身：**零不一致**。所有 2xx 响应体都过了契约类型的往返校验（含 `from-response` 的 `page` 缺省字段、`cookies[].domain: null` 的 host-only 表示）；所有错误体（`missing_set_cookies`、`unsupported_challenge`、`solve_timeout`、`upstream_unreachable`、`queue_timeout`）都过了 `ErrorResponse`。`user_agent` 逐字等于 profile UA（harness 断言）。

## 8. 复现

```sh
export CARGO_TARGET_DIR=/root/clone/cfsolve/target
cargo build --release --bin cfsolve-server --features server
cargo build --release --example acceptance_harness --features server
R=/root/clone/cfsolve/target/release

# 服务（chain / canary 用）
PORT=18191 MAX_CONCURRENCY=4 DEFAULT_PROFILE=chrome-158-windows $R/cfsolve-server &

$R/examples/acceptance_harness chain  --base-url http://127.0.0.1:18191 --out /tmp/cfsolve-06a/chain --retries 2
$R/examples/acceptance_harness canary --base-url http://127.0.0.1:18191
kill %1   # curve 自己起服务

$R/examples/acceptance_harness curve --concurrency 1,4 --rounds 3 --server $R/cfsolve-server --out curve.jsonl
$R/examples/acceptance_harness curve --concurrency 8  --rounds 5 --server $R/cfsolve-server   # 留给用户
```

本次留档在 `/tmp/cfsolve-06a/`（`chain/run-{1,2,4,5}-chain-1/`、`chain/run-3-chain-1-failed/`（空，当时的 harness 失败不留档，已修）、`curve-release*.jsonl`、`server.log`、各 `cfsolve-server-curve-*.log`）。token / clearance 已脱敏，`/tmp` 不入库。
