# 实现 cfsolve-server：HTTP 层、并发闸、重试、错误映射

Type: task
Status: open
Blocked by: 04a, 04b

## Question

整张图唯一产出 **`cfsolve-server` 这个 bin 本身**的票。05（镜像）等它，06a（harness）等它。

按 01/02/04a/04b 的结论逐项落地：

**(a) 位置与复用**
- `src/bin/cfsolve-server/`，与现有 `challenge` / `capture-proxy` 平级；复用 lib 的
  `Browser` / `FetchedPage` / `PageSource` / `Options` / `Turnstile` / `Widget` / `Error`。
- `Cargo.toml` 不需要 `[[bin]]` 段（auto-discovery），`default-run = "cfsolve"` 不变。
- HTTP 框架选型在本票内定（hyper 已在 `internals` feature 里；axum 是它的薄封装，自己权衡）。

**(b) 并发与排队**
- `Semaphore(MAX_CONCURRENCY)` + 有界队列；**proxy 键锁**：键 = 去凭据的 `scheme://host:port`，
  同键串行，跨键并行。
- 队列满 → `429 queue_full` + `Retry-After`；排队超 30 s → `503 queue_timeout`（04b 定稿）。

**(c) 重试边界**
- 内部重试：仅 `Network` / `Rejected`，1 次，带抖动；**进入 `Stage::Clearance` 后不重试**。
- 需要改 lib：把 `Stage` 暴露在 `Network` 错误上（现在 `Network(anyhow::Error)` 不带 stage，
  `Rejected` 带；`src/error.rs`、`src/session/channel.rs`）。这是对 cfsolve 的一个小改动，
  属于本票范围，改完补单元测试。

**(d) profile 与发现**
- 启动时 `Browser::read` 全部内置 profile，任一失败即拒绝启动（否则 `GET /` 列出的 profile 与实际
  可用的不一致）。
- 启动时清空 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` env；`proxy` 缺失/非法 → `400 proxy_required`。
- `GET /` 返回 `version` / `cfsolve_version` / `cf_build` / `profiles: [{name, userAgent, platform}]`；
  `GET /health` 形状按 07。

**(e) 超时与取消尾巴**
- `tokio::time::timeout` 包住整次 solve（默认 60 s，clamp 35–180 s）；释放信号量前等 2 s grace
  （02 §5：`deep_stack` 是分离 OS 线程，丢 future 后反混淆照跑完，尾巴 ≤ ~225 MiB + 1 核 1–3 s）。
- `Options.sink = None` 为默认；07 定按需开启的策略。

**(f) 产出**
- `docs/api/API.md` + `openapi.yaml` 的最终版（把 04a/04b 的结论落进去）+ 校验脚本（04a 第 10 点）。
- 单元测试：错误码映射表（含 `#[non_exhaustive]` 的 default 分支）、proxy 键归一化、
  `setCookies` 必填校验、`page.html` 截断、鉴权开关。
- `cargo clippy --all-targets --all-features -- -D warnings` 干净；`cargo test --all-features` 通过。

## Answer

<!-- 解决后追加：代码落点、lib 改动、测试、契约文档路径 -->
