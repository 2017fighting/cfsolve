# 把 chrome-158-windows profile 移植进本仓库，并确认它对当前 CF 构建可用（go/no-go）

Type: task
Status: resolved
Blocked by:

## Question

「多 profile 内置、请求可选」要落地，前提是仓库里真有不止一份可用 profile，而且**其中一份的 UA
要与调用方匹配**。调用方 `anyget-crawler-sl` 现在写死 `Chrome/150 Windows`（`api.py:181`），
2026-11-30 的抓包是 Chrome 158 / Windows。仓库只有 `safari-26-ios.json`（iPhone Safari）——
两侧 UA 不一致时 `cf_clearance` 交回也没用。

**本票是本图的 go/no-go**：实测失败则没有与调用方匹配的 Chrome profile，本图暂停并转为
profile 采集 effort。

### 来源（按优先级）

| 候选 | 路径 | UA | 采集日 | 已验证 | 问题 |
| --- | --- | --- | --- | --- | --- |
| **主：自录 chrome-158-windows** | `~/work/cloudflare_turnstile_solver/profiles/chrome-158-windows{.json,/answers.json}` | `Chrome/158.0.0.0` **Windows** | 11-28 | token + siteverify `success=1`，2/2 | 11 键，无 `challenge_page_answers`（库会回落到 `answers`，`src/session/probes.rs:57`）；cf_clearance 路径从未验靶（那边的 `issues/028`）；`transport.profile=chrome_149` 与 UA 158 是 `--allow-mismatch` 出来的 |
| 备：fork chrome-149-linux | `~/clone/cfsolve-python/bindings/python/python/cfsolve/profiles/chrome-149-linux{.json,/answers.json}` | `Chrome/152.0.0.0` Linux | 11-24 | fork 自称 verified | Linux UA，调用方要伪装成 Linux；11-30 是否仍可用未验 |

两份都移进来。**主份决定 go/no-go**；备份多一个身份可选，不作判据。

### AFK 段（agent 可做）

1. 把两份 profile 连同各自的 `answers.json` 移入 `profiles/`，路径引用按本仓库布局写。
   `README.md` 的「Browser profiles」一节加一句来源说明（自录 / fork，各自的真实 UA）。
2. 写最小 example `examples/profile_check.rs`：对传入的每个 profile 调 `Browser::read`，打印
   通过/失败、UA、`challenge_page_answers` 是否回落。两份都要通过。
3. 把 chrome-158-windows 的 UA 逐字抄下来，与抓包的 UA 比对（`20261130-SL-两次五秒盾.md` 首段）。
4. `cargo clippy --all-targets --all-features -- -D warnings` 干净。

### 人工段（真实站点实测；需要住宅代理）

5. 用 **chrome-158-windows** 对当前 CF 构建实测，各记结果与耗时：
   - widget：`cargo run --release --bin challenge -- --page 'https://debug.challenges.cloudflare.com/' DIR --solve --blank-page --sitekey '<sitekey>' --fingerprint profiles/chrome-158-windows.json`
   - **challenge page（这条是关键，你的 028 票一直没靶）**：
     `cargo run --release --bin challenge -- --page 'https://www.lionairthai.com/' DIR --solve --fingerprint profiles/chrome-158-windows.json`
     期望 `cf_clearance=...`；然后用同一代理 + 该 UA 带 cookie GET 首页，期望 200。
   - **429 整链**：现抓 `shield.lionairthai.com/shield/verify` 的 429 页（`md`/`mdrd` 绑 `cITimeS`，不能用旧 HAR），
     喂给 `clear_fetched`（需要最小 example 或直接走 06a 的 harness），确认 `Clearance.page` 拿到、
     并记录 `page.status` 与 `page.html` 是否含 `?verify=`（观察项，不是断言）。
6. 若失败，按 `Unsupported` 出现的 stage 判定：`Orchestrator` → TLS 指纹/请求头被拒（怀疑
   `chrome_149` transport 与 158 UA 的错位）；`Probes` → answers 过期。如实记录。
7. 备份份（chrome-149-linux）只跑 widget 一次，记录是否仍可用。

## Answer

### AFK 段结果（agent，2026-11-30）

细节与完整命令输出：[`research/03-chrome-profile-port.md`](../research/03-chrome-profile-port.md)。
Status 未动；第 5–7 点（人工段）未做。

**移入的文件**（`cp` 后逐字节等于来源，JSON 未改：两份的 `answers` 引用本来就是 `<name>/answers.json`
相对路径，与本仓库布局一致）：

- `profiles/chrome-158-windows.json` + `profiles/chrome-158-windows/answers.json` ← `~/work/cloudflare_turnstile_solver/profiles/`。
  **11 键原样保留**，无 `challenge_page_answers`，未补键、未借 safari 的 challenge-page-answers。
- `profiles/chrome-149-linux.json` + `profiles/chrome-149-linux/answers.json` ← fork 的
  `bindings/python/python/cfsolve/profiles/`（按工单，不是 fork 顶层那份）。12 键，`challenge_page_answers` 与 `answers` 同一文件。
- 新增 `examples/profile_check.rs`；`README.md`「Browser profiles」一节改为三份 profile 的表格（真实 UA + 来源）
  并注明 chrome-158-windows 的 transport 是 `chrome_149`、无独立 challenge-page answers。`Cargo.toml` 未改。

**`Browser::read`：三份全部通过。**

```
$ cargo run --example profile_check -- profiles/safari-26-ios.json profiles/chrome-158-windows.json profiles/chrome-149-linux.json
profiles/safari-26-ios.json
  user-agent: Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6.3 Mobile/15E148 Safari/604.1
  challenge-page answers: own file (safari-26-ios/challenge-page-answers.json)
  PASS
profiles/chrome-158-windows.json
  user-agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36
  challenge-page answers: falls back to `answers` (no `challenge_page_answers` key)
  PASS
profiles/chrome-149-linux.json
  user-agent: Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36
  challenge-page answers: own file (chrome-149-linux/answers.json)
  PASS
```

反向对照（不存在的路径；answers 指向缺失文件）都报 `FAIL` 且非零退出。通过的含义只是：JSON 可解析、必填字段齐、
请求头顺序自洽、answers 过 `Answers::check()`（`reference` 均为 `4909f9e650d082e7`）。
**不代表当前 CF 构建仍接受这份 answers**，那是人工段。

**UA 对比**：chrome-158-windows 的 `transport.headers.User-Agent` 是
`Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36`。
抓包文档首段只有「Chrome 158 / Windows」的文字；HAR 本体（`~/work/anyget-crawler-sl/20261130-SL.har`）250 条请求
只有一个 UA，与它**逐字相同**（程序比较）。`GET /` 公布的 UA 应取这一串。

**clippy**：`cargo clippy --all-targets --all-features -- -D warnings` 干净（exit 0，只剩 vendored `btls-sys` 的两条
`malloc`/`realloc` warning）。构建复用了 `/root/clone/cfsolve/target`（`CARGO_TARGET_DIR`），example 1m50s、clippy 33s。

**未做，留给人工段**：第 5 点（chrome-158-windows 对当前 CF 构建的 widget 与 challenge page 实测）、
**429 整链**（需现抓 `md`/`mdrd`，喂 `clear_fetched`）、第 6–7 点。

**给人工段的两条观察**（详见 research 笔记 §7，不是结论）：

1. safari 的 widget answers 与 challenge-page-answers 是**不同的两份**（23 条 probe 记录里 22 条不同，probe 编号与 `reference`
   相同）。chrome-158-windows 回落后是把 widget 场景的测量值当 challenge page 的重放——challenge page 路径若报
   `Probes` 阶段 `Unsupported`，先怀疑这里，而不是 transport。
2. chrome-158-windows 的 `intervals`（`send: 7270`）与 `second.durations` 比 fork 份慢一个量级（来源 runbook 坑 4：
   `fill_profile` 当时「medians of 0 sessions」）。同上，`Probes` 阶段失败时是一处可查的地方。

### 人工段结果（agent 代跑，直连）

2026-11-30 11:56–12:01 CST，出口 `85.149.218.212`（NRT），无代理；只跑既有 release 二进制
（2026-11-27 编，profile 运行时读文件，所以能验新 profile）。CF `api.js` build 仍为 `b9d4778be3d9`，
与早上 safari 实测一致。完整表、cookie 交叉验证与边界见
[`research/03b-chrome-158-windows-live-check.md`](../research/03b-chrome-158-windows-live-check.md)。

| 链 | profile | 运行 | exit | wall | MaxRSS | 结果 |
| --- | --- | --- | --- | --- | --- | --- |
| 1 widget | chrome-158-windows | 3 | 0/0/0 | 12.11 / 10.66 / 13.03 s | 198.6 / 197.7 / 199.8 MB | token 794 B × 3 |
| **2 challenge page** | **chrome-158-windows** | 3 | 0/0/0 | 13.47 / 16.84 / 16.18 s | 247.8 / 238.7 / 233.1 MB | `cf_clearance` 438 字符 × 3，两两不同 |
| 3 widget | chrome-149-linux（备） | 2 | 0/0 | 11.71 / 12.84 s | 196.3 / 198.3 MB | token 794 B × 2 |
| 对照 challenge page | safari-26-ios | 1 | 0 | 18.35 s | 235.3 MB | `cf_clearance` 454 字符 |

链 2 交叉验证（curl，同一出口，UA 取自 profile 逐字）：带 `cf_clearance` + profile UA → **200 / 3,557 B**
（三次都是，`<title>Thai Lion Air | Flight Search</title>`）；无 cookie → 403 / 5,591 B `cf-mitigated: challenge`；
带 cookie 但换 curl 默认 UA → 403 / 5,377 B（印证绑 UA）。

9 次运行 0 失败，没有 `Error::Network … unexpected EOF`，没有 `Rejected` / `Unsupported`。
对上面两条观察的回答：challenge page 路径回落到 widget answers **没有**在 `Probes` 阶段被拒
（38–40 个 probe 全 native，三枚 clearance 全部有效）；`chrome_149` transport × UA 158 的错位也**没有**
在 `Orchestrator` 阶段被拒。两条都是一致性债，不是今天的功能缺陷。

**判定：GO。** widget 路径通过，cf_clearance 路径通过（首次实测），备选仍可用。
04a 的 profile 枚举可包含 `chrome-158-windows`（UA 逐字公布）与 `chrome-149-linux`（标注 Linux UA）；
06b 可用它做验收链。

未跑：第 5 点第三条 **429 整链**（`clear_fetched`，需编译 example/harness，本次禁止编译）；
研究票 01 已确认 POST+429 与 GET+403 无代码路径差异，留给 06a/06b 实测。

所有临时目录（含 token / cf_clearance）已删除。
