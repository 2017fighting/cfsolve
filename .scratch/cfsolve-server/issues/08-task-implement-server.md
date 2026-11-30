# 实现 cfsolve-server：HTTP 层、并发闸、重试、错误映射

Type: task
Status: claimed
Blocked by: 04a, 04b

## Question

整张图唯一产出 **`cfsolve-server` 这个 bin 本身**的票。05（镜像）等它，06a（harness）等它。

输入：`../research/08-server-design.md`（选型调研，560 行，每条结论带文件:行号）、
`docs/api/endpoints.md`（04a）、`docs/api/errors-and-backpressure.md`（04b）、`research/01`、`research/02`。

**(a) 位置与复用**
- **服务端逻辑全放 lib 的 `src/server/`**（`config` / `profiles` / `proxy` / `gate` / `retry` / `error_map` /
  `observe` / `handlers`），整棵 `#[cfg(feature = "server")]`；bin `src/bin/cfsolve-server/main.rs`
  只剩 ~30 行 `main()`。`cargo test --all-features` 作为 lib 测试跑到，`default-features = false` 下零代码。
- 复用 lib 的 `Browser` / `FetchedPage` / `PageSource` / `Options` / `Turnstile` / `Widget` / `Error`。
- **HTTP 框架：axum 0.8.9**（`default-features = false`，只要 `http1/json/tokio/matched-path/original-uri`）。
  hyper 1.12 / hyper-util 0.1.21 / http 1.5 / tower 0.5.3 已在 `Cargo.lock`，零新增 TLS/运行时 crate，
  碰不到 `[patch.crates-io]`。actix-web 否决：硬依赖 `http 0.2`，两代类型并存。
- **feature：`server = ["dep:axum", "internals"]`**（`cf_build` 观测与 `Browser::verify()` 在 lib 核心，
  capture 单测夹具可复用）。bin 必须有 **`[[bin]] name = "cfsolve-server" required-features = ["server"]`**，
  auto-discovery 不够。
- **契约类型**（请求/响应结构体 + openapi derive）放 `src/contract/`，feature `contract`；bin / harness /
  校验脚本共用；schemars/utoipa 不进默认依赖（04a 定：Rust 类型生成 openapi）。
- **顺手修两个现存 lib 缺陷**（不修 08 自己编不过）：
  (1) `capture-proxy` bin 补 `[[bin]] required-features = ["internals"]`——它用 `internals` 门控的
      `cfsolve::capture`（`lib.rs:54-56`），今天 `cargo build --no-default-features --bins` 就编不过；
  (2) `Options` 加 `#[non_exhaustive]`，`src/bin/challenge/main.rs:29-33` 的全字段字面量补
      `..Default::default()`——加 `observe` 字段后它才会编译。

**(b) 并发与排队**
- `Semaphore(MAX_CONCURRENCY)` + 有界队列；**proxy 键锁**：键 = 去凭据的 `scheme://host:port`（小写），
  `direct` 自成键，同键串行，跨键并行。键锁对象不能永久泄漏（weak 引用或定时清理）。
- 队列满 → `429 queue_full` + `Retry-After`；排队超 30 s → `503 queue_timeout`（04b 定稿）。
- **锁序固定「先 proxy 锁、后并发槽位」**（04b）：反过来会让槽位被「都在等同一个忙 proxy」的请求占满而内存空转。
- **proxy 校验必须服务自己做**：wreq 对不认识的 scheme 静默忽略并直连（`vendor/wreq/src/proxy/matcher.rs:324-339`），
  `Proxy::all("ftp://…")` 会成功建 client 然后直连——靠库报错等不到。端口四个 scheme 都必填。
- **body 上限是两个数**：入站 `payload_too_large` **4 MiB**（04a 定稿，覆盖 04b 草稿的 8 MiB），出站 `page.html` 截断 **2 MiB**（04a）。

**(c) 重试边界与 stage 观测**
- 内部重试：仅 `Network` / `Rejected`，1 次，带抖动，且剩余预算 ≥ 15 s；**进入 `Stage::Clearance` 后不重试**。
- **stage 怎么拿**：`Error::Network` 加 stage 字段够不着 clearance 之后落进 `Unsupported` 的两条路径
  （`Form::recover`、`accept_clearance` 无 cookie，`src/session/challenge_page.rs:302/362`）；用 `Sink` 信号
  则是调试文件名、不可靠。采纳 **anyhow 链上挂 `AtStage(Stage)` 标记 + `Error::stage()` 访问器**，
  stage **sticky** 覆盖 clearance 那一发之后的整段。
- **超时路径没有 Error 可查 stage**：`tokio::time::timeout` 丢 future 后拿不到 anyhow 链，但 04b 要求
  clearance 那一发超时改报 `clearance_submit_unknown`——否则调用方把 `retryable: true` 当真，源站收到第二次
  form POST。解法：结构化回调 **`Observe::stage(Stage)`**，与 `cf_build` 观测（`Options.observe`）**合并成一个 trait**。
- 这些是对 cfsolve lib 的改动，属于本票范围，改完补单元测试。

**(d) profile 与发现**
- 启动时 `Browser::read` 全部内置 profile（现为三份：`safari-26-ios` / `chrome-158-windows` / `chrome-149-linux`），
  任一失败即拒绝启动。**但 `Browser::read` 抓不到坏 header 序**——`check_own` 只在 `BrowserClient::try_new`
  （`src/http/client.rs:109`），需要 `Browser::verify()` 之类钩子在启动期跑一遍，否则请求期 `Config` 只能 500。
- 启动时清空 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` env 并记日志；`proxy` 缺失/非法 →
  `400 proxy_required` / `invalid_proxy`。
- `GET /` 返回 `version` / `cfsolve_version` / `cf_build` / `profiles: [{name, user_agent, platform}]`；
  `cf_build` 库不暴露（`ApiScript.build` 是 `pub(crate)`），用 `Observe` trait 回调，未实现前恒 `null`。
- `GET /health`、`GET /ready` 形状按 07a。

**(e) 超时与取消尾巴**
- `tokio::time::timeout` 包住整次 solve（默认 60 s，clamp 35–180 s，**从拿到槽位起算**）；释放信号量前等 2 s grace
  （02 §5：`deep_stack` 是分离 OS 线程，丢 future 后反混淆照跑完，尾巴 ≤ ~225 MiB + 1 核 1–3 s）。
- `max_timeout` 下限 35 s、一次尝试 8–12 s：重试的「剩余预算 ≥ 15 s」检查就是为此。
- `Options.sink = None` 为默认；07b 定按需开启的策略。

**(f) 产出**
- `docs/api/API.md`（把 `docs/api/endpoints.md` 与 `errors-and-backpressure.md` 合并定稿）+ 从 `src/contract/`
  类型生成的 `docs/api/openapi.yaml` + 校验脚本（04a 第 10 点）。
- 单元测试：错误码映射表（含 `#[non_exhaustive]` 的 default 分支）、proxy 键归一化与 scheme 校验
  （含 `ftp://` 必须被拒）、`set_cookies` 必填校验、`page.html` 截断、鉴权开关、`AtStage` sticky、
  「先 proxy 锁后槽位」锁序、超时落在 clearance 的归类。
- `cargo clippy --all-targets --all-features -- -D warnings` 干净；`cargo test --all-features` 通过；
  **`cargo build --no-default-features --lib` 仍能过**（确认 `server` / `contract` 没漏进门控）。
- Dockerfile 顶部的 `ARG BIN=challenge` 改成 `cfsolve-server`，05 的冒烟随之能跑。

## Answer

<!-- 解决后追加：代码落点、lib 改动、测试、契约文档路径 -->
