# 03d — 两份 Chrome profile 对当前构建 `ea9f21c91213` 的重建与实测（2026-12-03）

承 03c。回答「两个 Chrome profile 还能不能过 Turnstile」，以及重采一次要怎么做。

## 结论

| profile | 来源 | 结果 |
| --- | --- | --- |
| `chrome-149-linux` | 从 `~/clone/cfsolve-python` v0.1.3（commit `6855524`）整份导入 | **5/5 过**（另 3/3 复验） |
| `chrome-158-windows` | 2026-12-03 从用户的**真实 Windows Chrome 158** 重采 | **5/5 过** |
| `safari-26-ios` | 上游自带，未动 | 2/2 过（对照） |

三份都在同一个 `ghcr.io/2017fighting/cfsolve-server:0.2.0` 容器、同一页、同一出口下跑。

## 1. `chrome-149-linux`：整份换血

旧那份是坏的：Linux 桌面 UA 却配 `inner 375×553`、`dpr 2`、`touch true`（iPhone 的形状）、
`worker_fetch_rejected: true`、`hardwareConcurrency: 4`。换成 cfsolve-python 那份（`1280×720`、`dpr 1`、
`touch false`、`hc 12`、有 `connection` 事实），只为新 schema 补 `navigation.load_ms: 5` /
`request_lead_ms: 2`（取值依据见 03c），`answers.json` 一并换。

## 2. `chrome-158-windows`：真采一次

装置（沿用 `~/work/cloudflare_turnstile_solver/docs/analysis/capture-runbook.md`，差别只在点击者）：

| 环节 | 做法 |
| --- | --- |
| 代理 | WSL 里 `capture-proxy --fingerprint profiles/chrome-149-linux.json --site https://debug.challenges.cloudflare.com/ --listen 0.0.0.0:8888 --ca-dir <旧 CA，复用已装的信任> --out /tmp/cfsolve-capture-158` |
| Windows 侧 | 用户把系统代理指向该 8888；**不用**改 Chrome 启动参数 |
| 驱动 | `bsk open https://debug.challenges.cloudflare.com/ --browser anyget` → widget 自己走完，**无需点击**，页面出 `alert "成功！"`；切浅色主题后又 reload 了 3 次 |
| 采样 | 5 个会话全部 `complete: true`，每个 `posts=2 payloads=2`；代理日志 `rewrote the modulus` ×5 |
| 建档 | `fill_profile <base> /tmp/cfsolve-capture-158`（中位数取自 4–5 个会话；UA 与 client hints 取自 `traffic.json`）→ `build_profile sessions/session-0002/capture.json` 出 `answers.json` |

`base` 用**换过 `transport.platform: windows` 的 `chrome-149-linux` 档**，不是旧的 158 档：旧 158 档的
`second.facts` 是 03 移植时从 safari 抄来的（`worker_fetch_rejected: true`、`hc 4`、**没有 `connection` 事实**、
`image.effective_type: ""`），而 `fill_profile` **只覆盖** headers/orders、durations、startup/pending、
benchmark_worker、media、intervals、timeline —— 这些事实会原样留下来。新档里它们是 Chrome 该有的样子
（`wfr false`、`hc 12`、`connection {1.5, 4g, 100, false}`、`effective_type 4g`）。

新 `answers.json`：`reference 4909f9e650d082e7`（与内置参考一致）、23 probes、5 navigator、34 globals，
**23 个 probe 全部与旧文件不同**（旧的是 HAR 移植的产物）。

## 3. 踩过的坑（重要）

**`cfsolve-server` 在启动时读 `PROFILES_DIR`，之后不再重读。** 我在同一个容器里改 profile 文件然后复跑，
连续 5 次 `cloudflare_rejected`，一度以为重采无效——那 5 次全部测的是**旧的内存档**。
换新容器后同一份文件 5/5 过。复验 profile 改动的唯一正确姿势：**重建/重启服务**（镜像里 profile 是烧进去的，
所以用 `-v <repo>/profiles:/app/profiles:ro` 挂进去，然后每次改完 `docker rm -f` 重启）。

## 4. 复跑方法

```sh
docker run -d --name cfsolve-smoke -p 127.0.0.1:18099:8080 \
  -v /root/clone/cfsolve/profiles:/app/profiles:ro \
  ghcr.io/2017fighting/cfsolve-server:0.2.0          # 每改一次 profile 就重建容器

# 判据：每个 profile ≥5 次 200 + token
for p in chrome-158-windows chrome-149-linux safari-26-ios; do ...; done
```

`page_source: html`（真实页面 body）+ `proxy: direct`，sitekey 从
`https://debug.challenges.cloudflare.com/` 现取。

## 5. 未验证

`chrome-158-windows` 的 `challenge_page_answers` 现在指向它自己的 `answers.json`（与 149 同构）。
本页没有 challenge page，所以真实 429 链（`shield.lionairthai.com/shield/verify`）仍需另跑一遍才算闭环。
