# 03d — 三个 profile 对当前构建 `ea9f21c91213` 的逐 profile 实测（2026-12-03）

票：无（回答「两个 Chrome profile 还能不能过 Turnstile」）。承 03c 与 `release-image` 的 v0.2.0 冒烟。

## 结论

**`chrome-158-windows` 与 `chrome-149-linux` 现在都过不了**；上游自带的 `safari-26-ios` 能过。
同一批 profile 目录、几乎同一时刻，**旧代码 0.1.0 连 safari 也过不了**，说明上游 `74cab94` 对当前构建是真修复，
而我们移植的两份 Chrome profile 是新的短板。

## 环境

| 项 | 值 |
| --- | --- |
| 日期 | 2026-12-03 17:45–18:05 CST |
| `cf_build` | **`ea9f21c91213`**（两台服务器的 `/` 都这么报；11-30 记录是 `b9d4778be3d9`） |
| 新代码 | 镜像 `ghcr.io/2017fighting/cfsolve-server:0.2.0`（= tag `v0.2.0` = `3110fdd`，含 `74cab94`），容器映射 `127.0.0.1:18099` |
| 旧代码 | 主机上的 `./target/release/cfsolve-server`（pid 955728，二进制 mtime **2026-11-30 17:06**，`74cab94` 之前），监听 `127.0.0.1:18080` |
| 关键控制 | 旧代码那台的 `PROFILES_DIR=/root/clone/cfsolve/profiles`——**与仓库同一份 profile 文件**，所以两台之间唯一的变量是二进制 |
| 页面 | `https://debug.challenges.cloudflare.com/` 的**真实响应 body**（`page_source: html`，138,483 B），sitekey 从页面现取 |
| 代理 | `direct`。出口未变（HKG colo） |
| 每格次数 | 5 次上下（下表合并了此前 `blank` 模式的同向结果） |

## 结果

| 代码 | profile | 结果 |
| --- | --- | --- |
| 0.2.0（含 `74cab94`） | `safari-26-ios` | **200 + token，5/5**（token 794 字符，两次不相同） |
| 0.2.0 | `chrome-158-windows` | `502 cloudflare_rejected`，`stage: interaction`，**5/5** |
| 0.2.0 | `chrome-149-linux` | `502 cloudflare_rejected` **3/3**，另 1 次 `upstream_unreachable`（网络抖动，非判定失败） |
| 0.1.0（`74cab94` 之前） | `safari-26-ios` | `502 cloudflare_rejected`，`stage: interaction`，**4/4** |
| 0.1.0 | `chrome-158-windows`（默认） | `502 cloudflare_rejected`，2/2 |

`page_source` 的三种取值不影响上面的结论：`blank` 与 `html` 对 Chrome 都是同一种拒绝。

## 机制线索（debug 产物）

用 `debug: true` + `DEBUG_ARTIFACTS_DIR` 各留一份（`/tmp/cfsolve-art/<request_id>/`）：

| 产物 | Chrome 158（失败） | Safari（成功） |
| --- | --- | --- |
| `third-*`（第三轮） | **有**（`interaction-plan/measurement`、`third-payload`、`third-response` 全在） | **没有** |
| `second-response.decoded.txt` | 207,652 B | 6,292 B |
| `second-response.bin` | 276,872 B | 8,392 B |

即：Safari 的第二轮就换到了 token，Chrome 的答案把 CF 引到了**第三轮**，然后被 `interaction` 阶段拒掉。
这与「`answers.json` 是 11-30 老构建（`b9d4778be3d9`）的探针结果」一致——`74cab94` 同时也更新了
`profiles/safari-26-ios/answers.json` 与 `challenge-page-answers.json`（`3d2f67e` 那次改了 1,865 + 2,020 行）。

## 下一步（尚未做）

1. 用当前构建重采两份 Chrome profile 的 `answers.json`（仓库侧 `capture-*` / `examples/build_profile.rs`、
   `examples/fill_profile.rs`；用户在 `~/work/cloudflare_turnstile_solver` 有可复现管线）。这是主线。
2. 顺带复查 03c 里留的那条：`navigation` 的 `{ request: 0, response: 0.9 }` 对 Chrome 的形状可疑，
   重采时一并按实测校正。
3. 重采后按本文的表复跑，判据：两份 Chrome profile 各 ≥5 次 200。
