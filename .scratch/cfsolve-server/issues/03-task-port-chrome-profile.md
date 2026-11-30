# 把 chrome profile 移植进本仓库，并确认它对当前 CF 构建可用（go/no-go）

Type: task
Status: ready-for-human
Blocked by:

## Question

「多 profile 内置、请求可选」这个决定要落地，前提是仓库里真有不止一份可用 profile。现在只有
`profiles/safari-26-ios.json`（iPhone Safari），而 2026-11-30 的抓包是 Chrome 158 / Windows——
两侧 UA 不一致时 `cf_clearance` 交回也没用。

`~/clone/cfsolve-python/profiles/chrome-149-linux.json` 是同一份 cfsolve 的分叉产物，顶层键相同
（12 个）；其中 `browser` 与 `challenge_page_timeline` 在本仓库可缺（`src/browser.rs:131-149`）。
UA 是 `Chrome/152.0.0.0` Linux，许可证同为 MIT。

**本票是本图的 go/no-go**：实测失败则没有可用的 Chrome profile，本图暂停并转为 profile 采集
effort。

### AFK 段（agent 可做）

1. 把 `chrome-149-linux.json` 与它引用的 answers 目录一并移入 `profiles/`，命名与本仓库惯例一致。
2. 确认它能在本仓库当前代码上通过 profile 校验（`Browser::read`），不报缺字段。
3. 记下它报告的 UA；`GET /` 将对外公布的 UA 必须与它一字不差（`cf_clearance` 绑 UA）。
4. **用 safari profile 对抓包里的 429 页面跑一次 `clear_fetched`**：需要一个最小 Rust example
   或直接走库 API，把 `shield.lionairthai.com/shield/verify` 的 429 响应（url / status / html /
   `Set-Cookie`）喂进去，确认整链在 POST 触发的挑战上成立。这样即使 Chrome profile 失败，
   也能分清是 profile 问题还是链路问题。注意：429 页里的 `md`/`mdrd` 绑 `cITimeS`，必须现抓，
   不能用旧 HAR。

### 人工段（真实站点实测；失败后需人开浏览器采 profile）

5. 用当前 CF 构建实测两次，各记录结果与耗时：
   - `cargo run --release --bin challenge -- --page 'https://debug.challenges.cloudflare.com/' DIR --solve --blank-page --sitekey '<sitekey>' --fingerprint profiles/<chrome>.json`
   - `cargo run --release --bin challenge -- --page 'https://www.lionairthai.com/' DIR --solve --fingerprint profiles/<chrome>.json`
6. 若失败，按 `Unsupported` 出现的 stage 给判定：`Orchestrator` 阶段失败 → TLS 指纹或请求头被拒；
   `Probes` 阶段失败 → answers 过期，需要重采。如实记录。

## Answer

<!-- 解决后追加：哪些文件、实测结果与耗时、是否可用、429 整链是否成立 -->
