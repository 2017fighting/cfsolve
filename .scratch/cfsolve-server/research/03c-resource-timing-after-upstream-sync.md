# 03c — 上游 `74cab94` 之后的 profile `resource_timing` 段（两处新字段的实测依据）

日期：2026-12-03。承 [`03-chrome-profile-port.md`](03-chrome-profile-port.md)（Chrome profile 移植）
与 [`03b-chrome-158-windows-live-check.md`](03b-chrome-158-windows-live-check.md)（live 实测）。

## 1. 出了什么

我们的 fork 被 rebase 到上游 `74cab94 fix for new build`（2026-12-02）之上后，CI 立刻红：

- run `47028646665`（origin，push `9ba2253`）：`Tests` job 失败，13 个测试红，全部是同一句

  ```
  Profile { path: ".../profiles/chrome-149-linux.json", source: Config(reading fingerprint JSON ...
      missing field `load_ms` at line 264 column 5) }
  ```

  本地 `cargo test --all-features --locked` 复现 13 红 / 343 绿。`Clippy` job 是绿的——
  `cargo check` 不看运行期 JSON，所以 rebase 后「能编过」并不能说明 profile 还能读。

- 根因：`74cab94` 收紧了 `src/resource_timing.rs` 的 schema（`git diff 3d2f67e 74cab94 -- src/resource_timing.rs`）：

  | 字段 | 变更前 | 变更后 |
  | --- | --- | --- |
  | `navigation` | `Phases { request, response }` | `NavigationReporting { #[serde(flatten)] phases, load_ms }`，**必填** |
  | `request_lead_ms` | 无 | **必填**，`f64` |
  | `Reporting.sizes_exposed` | 有 | 不变 |

  `load_ms`：文档最后一个字节到它 load 事件结束，即 navigation entry 的 `duration` 比 `responseEnd` 多出来的那段。
  `request_lead_ms`：一次测量到的 fetch 从开始到浏览器报 `requestStart` 的间隔，`clamp` 到「response 之前的实测时间」以内。

- 上游只给了自己的 profile（`profiles/safari-26-ios.json`：`navigation.response 1`、`load_ms 46`、`request_lead_ms 1`），
  没有 Chrome 的取值。我们这两个 Chrome profile 是 03 移植的，schema 一改就要自己补证据。

## 2. 取值与依据

| profile | `navigation.load_ms` | `request_lead_ms` | 其余 |
| --- | --- | --- | --- |
| `chrome-149-linux.json` | **5** | **2** | `phases` / `navigation.request` / `navigation.response` / `sizes_exposed` 一个字没动 |
| `chrome-158-windows.json` | **5** | **2** | 同上 |

**`load_ms = 5`**：直接用本机的 Chromium 实测 iframe 文档导航的「`duration` − `responseEnd`」尾巴。
12 次采样（每次全新导航）中位 **5.2 ms**，样本
`5.2 3.5 5.2 4.3 4.6 9.2 4.8 5.8 5.0 5.4 7.9 5.6` → 取整 5。
同一次测量里 iframe 导航：`requestStart−startTime` 中位 7.4、`responseStart−startTime` 8.1、
`responseEnd−startTime` 8.4、`duration−startTime` 13.6（ms）。

测量条件（可重跑）：

| 项 | 值 |
| --- | --- |
| 日期 | 2026-12-03 11:5x CST |
| 浏览器 | `~/.cache/ms-playwright/chromium-1248/chrome-linux64/chrome`，`Chrome/156.0.8078.4`，`--headless=new` |
| 页面 | `file://` 改为 `python3 -m http.server 8765`：`iframe.html` 内嵌一个无子资源的 `bare.html` |
| 取样 | CDP（`Page.navigate` + `Runtime.evaluate`）读 **iframe** 的 `performance.getEntriesByType('navigation')[0]`，12 次 |
| 局限 | 本机 156，不是 profile 标称的 149/158；本机回环、无网络延迟，尾巴只反映解析 + load 事件本身 |

**`request_lead_ms = 2`**：用调用方 11-30 的抓包 `~/work/anyget-crawler-sl/20261130-SL.har`（Chrome 150 Windows，
250 条 entry，234 条带 `_blocked_queueing`）的排队时间：中位 **1.92 ms**，p10 0.91，p90 18.63 → 取整 2。
上游 Safari 取 1、代码里的测试默认也是 1.0；Chrome 的排队比 Safari 长，2 是有出处的取整而不是拍脑袋。

## 3. 没有动、但值得记一笔

- `navigation` 的 `{ request: 0, response: 0.9 }` 是 03 移植时的估值，**本次没有改**（`74cab94` 只要求补 `load_ms`）。
  按 11-30 抓包里 shield 文档 entry 的实况（`wait 253.65 / receive 1.13`，即约 99.6% 在等 TTFB），
  0.9 的「九成时间在收包」对 Chrome 是偏的；上游给 Safari 的 `response: 1` 也不是 Chrome 的形状。
  这次一并改会把「11-30 live 链跑通的那套数字」换掉，属于行为变更，留作单独一次带 live 复验的改动。
- 上游在 `74cab94` 之后没有新提交；`profiles/` 的 schema 若再变，同样先跑一遍本文第 2 节的测量。
