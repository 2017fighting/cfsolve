# 实现 cfsolve-server：HTTP 层、并发闸、重试、错误映射

Type: task
Status: resolved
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

代码落点：`src/server/`（整棵 `#[cfg(feature = "server")]`）、`src/contract/`（`contract` feature）、
`src/bin/cfsolve-server/main.rs`（43 行 `main()`）、`docs/api/API.md` + `docs/api/openapi.yaml` +
`examples/check_api_docs.rs`。实现中的非显然决定与踩坑见 `../research/08-implementation-notes.md`（16 条）。
**Status 保持 claimed，等人审。**

### 08-A 验收

| 命令 | 结果 |
| --- | --- |
| `cargo build --all-features --bin cfsolve-server` | exit 0（`Finished dev`，20.9 s，含首次编 axum/schemars/tracing-subscriber） |
| `cargo build --no-default-features --lib` | exit 0（7.6 s）。**master 上这条本来就编不过**：`src/stage2/benchmark.rs:176` 调根 re-export `crate::deobfuscate`，那是 `internals` 门控的；改成 `crate::deobfuscate::deobfuscate`（模块本身不门控） |
| `cargo build --no-default-features --bins` | exit 0（2.3 s）。`capture-proxy` 补 `required-features = ["internals"]`（工单点名）；**`cfsolve` 主 bin（`src/main.rs`）同类问题**，也补了 `required-features = ["internals"]` |
| `cargo clippy --all-targets --all-features -- -D warnings` | exit 0。vendored `btls-sys` 的 `suspicious_runtime_symbol_definitions` 两条不算（在 `bindings.rs` 生成物里，`-D warnings` 的 flag 不传给它） |
| `cargo test --all-features` | exit 0。lib **318** + capture-proxy 3 + challenge 3 + doctest 1 = **325**（master 基线 286+3+3+1 = 293 → 新增 32） |
| `cargo fmt --check` | exit 0 |

### 08-B 验收

08-A 六条全部重跑，exit code 依次 **0 / 0 / 0 / 0 / 0 / 0**（clippy 中途抓到两处：example 的 `then(|| index)` → `then_some`、测试里的 `field_reassign_with_default`，已改）。
`cargo test --all-features`：lib 318 passed，0 failed。

启动服务（`PORT=18191 HOST=127.0.0.1 HTTP_PROXY=http://leftover:3128`，debug 构建），curl 只打服务层拒绝路径，**未打任何真实站点**：

| 请求 | 期望 | 实际 |
| --- | --- | --- |
| 启动日志 | 清 `*_PROXY` 并记一行 | `{"message":"cleared proxy environment variables","cleared":1,"names":"[\"HTTP_PROXY\"]"}`；随后 `profiles loaded and verified` ×3，`listening 127.0.0.1:18191` |
| `GET /` | 200，`IndexResponse`，带 `x-request-id` | 200；`cf_build: null`；`profiles` = `[chrome-149-linux, chrome-158-windows, safari-26-ios]` |
| `GET /health` | 200 `{"status":"ok"}` | ✓ |
| `GET /ready` | 200 `{ready,profiles_loaded,queue_depth,inflight}` | `{"ready":true,"profiles_loaded":3,"queue_depth":0,"inflight":0}` |
| `POST /turnstile` `proxy: "ftp://user:secret@x:1"`，带 `X-Request-Id: smoke-001` | 400 `invalid_proxy` | ✓ `message` 只含脱敏后的 `ftp://x:1`；`details.field: proxy`、`retry_with: none`；响应头 `x-request-id: smoke-001`（透传） |
| `POST /clearance/from-response` 缺 `set_cookies` | 400 `missing_set_cookies` | ✓ `details.field: set_cookies` |
| `POST /clearance` 缺 `proxy` | 400 `proxy_required` | ✓ |
| `GET /turnstile`（方法错） | 405 `method_not_allowed` + `Allow: POST` | ✓（JSON body，不是空 body） |
| `GET /nope` | 404 `not_found` | ✓ |
| 4 MiB+10 B 的 body | 413 `payload_too_large` | ✓ `details.field: body` |
| 第二实例 `CFSOLVE_SERVER_TOKEN=smoke-token`：无 token / 错 token / 对 token | 401 / 401 / 200 | ✓ 401 带 `www-authenticate: Bearer`；`/health` 不鉴权 200；日志里 `smoke-token` 出现 **0** 次 |
| `kill -TERM` | 优雅退出 | 进程退出（`with_graceful_shutdown` + `gate.close()`） |

### 发现的契约矛盾

> **2026-11-30 人审裁定**：#1 暂定成为正式决定（`Rejected{stage: Clearance}` → `cloudflare_rejected`，502，
> `retryable` 按 endpoint 矩阵，服务内部不重试——它是 CF 对 form 的明确拒绝，结果已知、没到源站，重发不会多提交）；
> #2 维持 `true`；#3 维持不给 `field`；#4 按 503（已同步 04a Answer）；#5 维持 `cf_build`；#6 两份原文件**保留**
> 到 06a/07b 引用迁移完再删。代理诚实冒烟（`ftp://` → `invalid_proxy`；`http://127.0.0.1:1` → `upstream_unreachable`）
> 已写进 `docs/deploy.md` 冒烟第 2 组。

1. **`Rejected { stage: Clearance }` 归哪个 code。** `errors-and-backpressure.md` §2 的 `cloudflare_rejected` 行写
   「`details.stage=clearance` 时重试价值最低」，暗示它是 `cloudflare_rejected`；§7 与 §10.1 写「`Stage::Clearance`
   及之后的**任何**失败 → `clearance_submit_unknown`」。`accept_clearance` 的三个 `Refused::new(Stage::Clearance, ..)`
   发生在 `submit_form` **之后**，两条规则对它给不同答案。
   **暂定**：明确拒绝 → `cloudflare_rejected`（502 / retryable / `stage: clearance`，服务内部不重试）；只有
   `Network`/`Unsupported` 等落在 Clearance 及之后的才报 `clearance_submit_unknown`。理由见 notes §2。留给人定。
2. **`retryable` 对 `cloudflare_rejected` + `stage=clearance` 是否该是 `true`。** 按上条暂定它是 `true`（码表列值），
   但 04b §7 的精神是「clearance 那一发之后别让调用方原样重发」。若人定 `false`，只改 `error_map.rs::map_solve` 一处。
3. **`details.field` 对 JSON 反序列化失败是否必给。** 04b §2 `invalid_request` 行说「`details.field` 指到出问题的字段」，
   但 `serde_path_to_error` 对 `#[serde(flatten)]` 的结构体（`SolveFields` 扁平进三个请求）给不出路径（`proxy: 123`
   的错误只说 `expected a string at line 1 column 40`）。暂定：反序列化失败**不给** `field`（契约允许缺席，`message`
   带 serde 原文）；`field` 只在语义校验处给。notes §6。
4. **04a §4 与 07a 的 `/ready` 状态码。** 04a 工单 Answer 第 8 条写「恒 200」，endpoints.md 定稿写「就绪 200 / 未就绪 503」，
   07a Answer 同 503。按 503 实现（`endpoints.md` 是契约正文）。
5. **`Observe` 的方法名。** 04b §10.2 叫 `api_script(build, route)`，工单 08 叫 `cf_build(&self, build: &str)`。实现为
   `cf_build(&self, build: &str, route: &str)`——route 进日志不进契约。
6. **`API.md` 与 `endpoints.md`/`errors-and-backpressure.md` 的关系。** 04a Answer 说「合并与否留给 08」；已合并成
   `API.md`（19 章，§9–17 是 E&B 的 §1–9 整体平移，交叉引用已按 +8 改）。两份原文件**保留**（它们的 `<!-- schema -->`
   标记也被校验脚本覆盖），人审后可删。

### lib 改动清单

| 文件:行 | 改了什么 |
| --- | --- |
| `Cargo.toml:9-26` | `[[bin]] cfsolve-server required-features=["server"]`；`[[bin]] capture-proxy required-features=["internals"]`；`[[bin]] cfsolve required-features=["internals"]`（同类修复，工单未点名）；`[[example]] check_api_docs required-features=["contract"]` |
| `Cargo.toml:36-37` | `server = ["contract", "dep:axum", "dep:subtle", "dep:tracing", "dep:tracing-subscriber"]`；`contract = ["dep:schemars"]`。**`server` 不带 `internals`**：实现下来服务端用不到 capture/deobfuscate 模块（research §1.5 允许） |
| `Cargo.toml:84-90` | optional：`axum 0.8.9`（`http1/json/tokio/matched-path/original-uri`）、`tracing`、`tracing-subscriber`（`fmt/json/env-filter/ansi`）、`schemars =1.2.1`（钉死：1.2.2+ 的 derive 要 syn 3，lock 已有 syn 2 与 3 并存，钉 1.2.1 少一个 proc-macro 链）、`subtle`（恒定时间比较）；`[dev-dependencies] tokio test-util`、`tower util`、`http-body-util` |
| `Cargo.lock` | +18 个 crate，全是纯 Rust 小 crate（axum/axum-core/matchit/mime/serde_path_to_error/schemars×2/serde_derive_internals/ref-cast×2/dyn-clone/tracing-subscriber/tracing-serde/sharded-slab/thread_local/matchers/nu-ansi-term/valuable），零新增 TLS/运行时 crate，`--locked` 可解析 |
| `src/lib.rs:40-41,53-54,85` | `#[cfg(feature="contract")] pub mod contract`；`#[cfg(feature="server")] pub mod server`；`pub use solver::Observe` |
| `src/solver.rs:16-27` | 新 `pub trait Observe { fn stage(&self, Stage); fn cf_build(&self, build: &str, route: &str) }` |
| `src/solver.rs:31-36` | `Options` 加 `#[non_exhaustive]` + `pub observe: Option<Arc<dyn Observe>>` |
| `src/solver.rs:200-205` | `solved()` 把 `options.observe.as_deref()` 传给 `session::native` |
| `src/error.rs:48-66` | `pub fn Error::stage(&self) -> Option<Stage>`：`Rejected` 返回自身 stage，其余走 `stage_on()` 扫链 |
| `src/error.rs:81-105` | `classify` 改走 `scan()`（穿过标记找 `Refused`/transport 错误） |
| `src/error.rs:156-232` | 新 `AtStage { stage, inner }`（`Display` 打内链、`source()=None`）+ `AtStageExt::at(stage)` + `scan()`/`stage_on()`。为什么不是 `.context(AtStage)`：notes §1 |
| `src/error.rs:277-312` | 单测 `reports_the_stage_of_the_post_that_failed`（导航失败→None；POST 失败→Some；clearance sticky 两层上下文；文本不变） |
| `src/session.rs:22` | `pub(crate) use crate::solver::Observe` |
| `src/session/channel.rs:14,101-105,114,132-137` | `Channel` 加 `observe: Option<&dyn Observe>`；`submit` 在 `sleep_until` **前**回调 `observe.stage(stage)`；`post` 两处 `?` 改 `.map_err(|e| e.at(stage))?` |
| `src/session/challenge_page.rs:27,171,210,298,304-323` | `begin` 收 `observe` 并传给 `Channel`/`fetch_loader`；`clear()` 把 `channel.submit(..Clearance)` 之后的整段抽成 `submit()`，外层 `.map_err(|e| e.at(Stage::Clearance))` → sticky 覆盖 `Form::recover`/`submit_form`/`accept_clearance` |
| `src/session/widget.rs:87-96,101-103,125,150,166-180,197,215,225,328,365` | `native`/`land`/`start_widget`/`render_page`/`begin`/`fetch_loader` 全链路加 `observe: Option<&dyn Observe>` 参数；`WidgetSession` 持 `observe`；两处 `Channel {}` 字面量补字段。`native` 加 `#[expect(clippy::too_many_arguments)]` |
| `src/session/initial.rs:11,198-206,220,235-249,278-283` | `render_page`/`fetch_loader` 收 `observe`；`fetch_loader` 在 `ApiScript::from_source` 之后回调 `observe.cf_build(&script.build, &script.variant)`（两个调用点 `:221`、`challenge_page.rs:226` 都经过它）。`fetch_loader` 加 `#[expect(clippy::too_many_arguments)]` |
| `src/browser.rs:18,172-199,484-492` | `pub fn user_agent(&self) -> &str`（research §5 原样，空串 = 继承 wreq-util 的 UA）；`pub fn platform(&self) -> Platform`；`pub fn verify(&self) -> Result<(), Error>`（`transport.client(None, None)` 建一次丢掉，让 `check_own` 在启动期跑）；`tracked_profiles_load_with_their_answers` 加断言 UA 非空 + `verify()` |
| `src/stage2/benchmark.rs:176` | `crate::deobfuscate(..)` → `crate::deobfuscate::deobfuscate(..)`（修 master 上 `--no-default-features --lib` 本来就坏的构建） |
| `src/bin/challenge/main.rs:29-33` | `Options { .. }` 字面量 → `Options::default()` + 字段赋值（`#[non_exhaustive]` 对同 crate 的 bin 也生效） |
| `examples/solver_smoke.rs:145-148` | 同上，`Options { sink, ..Default::default() }` → `default()` + 赋值 |
| `Dockerfile:7-10,72` | `ARG BIN=challenge` → `cfsolve-server`；`cargo build --release --locked` 加 `--features server`（不加则 `required-features` 让 build 报 `target requires the features: server`，notes §14）。**未动** `.dockerignore`、`docs/deploy.md`、`profiles/` |
