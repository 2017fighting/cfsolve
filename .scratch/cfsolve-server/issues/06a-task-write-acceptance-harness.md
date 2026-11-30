# 验收 harness（一）：写脚本，用录制页面跑通服务端逻辑

Type: task
Status: open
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
