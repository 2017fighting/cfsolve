# 08 实现笔记：非显然决定与踩坑

日期：2026-11-30。对应工单 `../issues/08-task-implement-server.md`。读者：后来改 `src/server/`、`src/contract/`
或 lib stage 标记的人。每条都是「为什么不那样做」的答案，不是功能的复述。

## 1. lib：`AtStage` 为什么不是 `context(AtStage(..))`

04b §10.1 与 research §3.3 原文是「在 anyhow 链上挂 `AtStage(Stage)` 标记」，直觉写法是
`error.context(AtStage(stage))`。实测**不行**：anyhow 的 `.context(C)` 把 `C` 包进 `ContextError<C, E>`，
而 `ContextError::source()` 返回的是**内层 E**，`C` 本身从不作为 `&dyn Error` 出现在 `chain()` 里；
`downcast_ref::<AtStage>()` 只对**最外层**上下文成立（anyhow 的 `ErrorImpl` 只认最外层）。
于是 `clear()` 里 sticky 的那一发——`.context(AtStage(Clearance))` 之后 `Form::recover` 失败还会再套一层
`.context("reading the clearance program")`——就查不到 stage，而那正是 04b §7 要抓的两条路径之一。

改成 `error.at(stage)`（`AtStageExt`，`src/error.rs`）：`anyhow::Error::new(AtStage { stage, inner })`，
`AtStage` 的 `Display` 打 `{inner:#}`（整条内链）、`source()` 返回 `None`（否则 anyhow 的 `{:#}` 会把内链
**打两遍**），`classify` 与 `stage()` 走自定义的 `scan()`：遇到 `AtStage` 就穿到 `inner` 再继续。
效果：`format!("{error:#}")` 与没挂标记时逐字相同（`unsupported_challenge` 的 `message` 是契约字段，不能变），
stage 在任意深度都可查。单测 `reports_the_stage_of_the_post_that_failed` 固定了这三点。

**权衡**：`StdError::source()` 返回 `None` 意味着通用的 `anyhow::chain()` 看不到内层错误；今天只有
`classify`/`stage()` 遍历链，二者都走 `scan()`，所以安全。若将来有人在 lib 里用 `error.chain()` 找东西，
要改成 `scan()`。

## 2. `Rejected { stage: Clearance }` 归哪个 code（契约矛盾，暂定实现见工单 Answer）

04b §2 的 `cloudflare_rejected` 一行说 `details.stage=clearance` 是「重试价值最低」；§7 与 §10.1 说
「`Stage::Clearance` 及之后的**任何**失败 → `clearance_submit_unknown`」。`accept_clearance` 的三个 `bail!(Refused::new(Stage::Clearance, ..))`
发生 在 `submit_form` **之后**，两条规则对它给出不同答案。

暂定：`Rejected { stage: Clearance }` → `cloudflare_rejected`（502, retryable, `stage: clearance`）。
理由：它是 CF 对 form 的**明确拒绝**，结果已知，不是「不知道有没有到源站」；`clearance_submit_unknown`
的语义是 unknown，把一个已知的拒绝说成 unknown 会让调用方去「探源站现状」而其实是该换 profile。
服务内部对它**不重试**（`retry::should_retry` 只看 `stage() != Clearance`），与 §7 一致。
其余在 Clearance 及之后的失败（`Network`/`Unsupported`）仍是 `clearance_submit_unknown`。
单测 `a_refusal_at_clearance_is_a_known_refusal` + `failures_at_clearance_are_unknown_submissions` 把两半都钉住。

## 3. 超时路径的 stage：`Observe::stage` 在 `sleep_until` **之前**回调

`Channel::submit` 的顺序是 `sink.json(payload)` → `observe.stage(stage)` → `sleep_until(send_at)` → `post`。
回调放在 sleep 之前：若 solve 在等发送时间时被 `timeout` 砍掉，此时 POST 虽未发出，但契约 §7 把
「进入 `Stage::Clearance`（含）」整段划为不可重试——保守取 Clearance。这比「POST 已发出才报」更安全
（宁可少重试一次，不可让源站收两次 form）。

## 4. `url::Url` 吃掉默认端口

`Url::parse("https://h:443").port()` 是 `None`（与 scheme 默认值相同就被归一化掉）。契约 §16.4 要求
「端口必填」，所以 `https://h` 必须拒，但 `https://h:443` 是**显式**给了端口的，该收。
`proxy.rs::authority_names_a_port` 从原文的 authority 里找 `:<digits>`（最后一个 `@` 之后），再配
`port_or_known_default()`。串行键因此是 `https://h:443` 而不是 `https://h`——wreq 实际连的也是 443，键与事实一致。

## 5. 契约类型里 `proxy` 与 `set_cookies` 是 `Option`

`TurnstileRequest.proxy: String` 时，serde 对缺失字段报 `missing field`，handler 拿到的是 `invalid_request`，
而契约要的是 `proxy_required` / `missing_set_cookies`。两个专有 code 要求在类型层就是 `Option`，
由 `validate_common` / `from_response` 判空后给出专属 code。`deny_unknown_fields` 保留，拼错的字段仍被拒。

## 6. `serde_path_to_error` 对 `#[serde(flatten)]` 给不出字段路径

`SolveFields` 是 flatten 进三个请求的；`proxy: 123` 的错误文本是
`invalid type: integer 123, expected a string at line 1 column 40`，**没有路径**（flatten 的已知限制）。
原打算解析它填 `details.field`，解析不到就猜——猜错比不给更糟。现在反序列化失败一律不给 `field`
（契约允许缺席），`field` 只在语义校验（`proxy_required`/`invalid_proxy`/`unknown_profile`/`missing_set_cookies`/
`blank` 缺 `sitekey`/`html` 缺失或为空/413 的 `body`）处给出，那些地方**知道**字段名。

## 7. 405 不走 `fallback`

axum 的 `Router::fallback` 只接 404；GET 打 `/turnstile` 这种 405 由路由器自己答（空 body）。
要用契约的 JSON 形状必须再加 `.method_not_allowed_fallback(fallback)`，两个 fallback 指同一个 handler，
靠 `allowed_methods(path)` 判断是 404 还是 405 并补 `Allow` 头。

## 8. 中间件顺序：后加的先跑

`router()` 里 `.layer(DefaultBodyLimit)` → `.layer(authenticate)` → `.layer(request_id_layer)`，
执行顺序是**反的**：request_id → authenticate → body limit → handler。这样 401 与 413 也带 `X-Request-Id`，
且 body limit 在鉴权之后（契约 §12：鉴权先于体积）。`request_id_layer` 把 id 放进 `request.extensions()`，
后面的层与 handler 都从那里读，不再各自生成。

## 9. `Gate` 的锁序测试：tokio 信号量是 FIFO，不分「谁先等锁」

`a_waiter_for_a_busy_proxy_holds_no_slot` 原本断言「busy proxy 的等待者先拿到槽位」——**错了**。
`drop(running)` 后，先 `acquire_owned` 排队的是 `direct` 请求（它不等锁），信号量按 FIFO 把槽位给它；
busy 的等待者此时刚拿到锁，再去排队。这才是「先键后槽位」的真实行为：**等待者不持有任何东西**，
槽位总是给「此刻真正在等槽位」的最早者。测试改为断言：等待期间 `inflight == 1`（不占槽位），
释放后任何一方拿到槽位时另一方仍在等，两方轮流拿到，位次 `[0, 1]`。

另一个坑：`tokio::spawn` 的 `JoinHandle` 丢弃 = abort。测试里 `a`/`b` 若 `drop((running, a, b))`
会把排队中的任务直接杀掉，看起来像「queue_depth 永远是 0」。必须 `await`。
`start_paused = true` 下 `yield_now` **不会**让被 spawn 的任务跑（当前任务被重新排到它们前面），
要用 `settle(|| 条件)` 多轮 yield；而 `start_paused` 会在无任务可跑时**自动推进时钟**，
1000 次 yield 会把 30 s 的 `queue_wait` 直接推到超时。所以锁序测试用真实时钟，只有两条超时测试用 paused。

## 10. `retry_after` 的算法与 04b §6 的公式

`clamp(ceil((depth + 1) / MAX_CONCURRENCY × mean_solve_ms / 1000), 1, 60)`，`mean_solve_ms` 是指数滑动平均
（`MeanSolve`，定点 ×16，初值 12 000）。第一个样本与初值平均（不是 `max`——第一版用 `.max(INITIAL)` 当前值，
第二次 `record` 还是被 max 回初值，均值永远停在 8000；单测抓到）。

## 11. 日志：不用 axum 的 `tracing` 默认 feature

`axum` 的 `default-features = false` 且不开 `tracing`/`tower-log`（research §1 的理由：避免与 wreq 的
`tracing` 争全局 subscriber）。`tracing-subscriber` 要 `fmt` + `json` + `env-filter` + `ansi`（`ansi` 是
`fmt` 的默认依赖链上的，关掉会让 `with_ansi` 之类的 API 缺失）。RFC 3339 时间戳自己写了 `Rfc3339`
timer（`chrono::Utc::now().to_rfc3339()`），没开 `time` feature。

**每 stage 一行**（07a）：`Logging` 实现两个回调——`stage` 打 INFO `stage` 字段；`cf_build` 打 INFO 并写
`Build` 记录供 `GET /`。`Observe`（纯记录器）与 `Logging`（记录 + 打日志）分开，是让单测与 06a harness
可以不装 subscriber 就用 `Observe`。

## 12. `check_api_docs`：手写 JSON→YAML

04a §9.3 明说「不建议为此引入 YAML 库」。`json_to_yaml` 只支持 schema 文档会出现的类型
（string/number/bool/null/array/object），object 非空走 block、空走 `{}`，序列项 `- ` 后直接跟标量或换行接 map。
产物用 PyYAML 验证能 parse。`--check` 模式比对已提交文件（CI 可加 `cargo run --example check_api_docs --features contract -- --check`）。

码表校验只在「## 标题含 `错误码表`」的那一节找：E&B 文档里 `details` 明细表、版本字段表的首列也是
反引号 snake_case，不过滤会把 `request_id`/`cf_build` 当成「表里有枚举没有」。

## 13. 顺手修的两个 master 上就坏的构建

- `src/stage2/benchmark.rs:176` 调 `crate::deobfuscate(..)`，根 re-export 是 `internals` 门控的，
  `cargo build --no-default-features --lib` 在 master 上**本来就编不过**。改成 `crate::deobfuscate::deobfuscate`
  （模块本身不门控）。
- `src/main.rs`（`cfsolve` 反混淆 CLI）同样只用 `internals` API，补 `[[bin]] name = "cfsolve" required-features = ["internals"]`。
  工单只点名了 `capture-proxy`，这个是同类。
- `Options` 加 `#[non_exhaustive]` 后，**同 crate 的 bin 与 example 也是「外部」**（Rust 2024 语义）：
  `src/bin/challenge/main.rs` 与 `examples/solver_smoke.rs` 的结构体字面量都要改成字段赋值或 `..Default::default()`。

## 14. Dockerfile 的 `--features server`

工单说「只改 `ARG BIN`」。实测 `cargo build --locked --bin cfsolve-server` 报
`target requires the features: server`（`required-features` 的效果），所以 build 行加了 `--features server`。
否则 05 的镜像构建在 `cp` 时找不到二进制。

## 15. `Observe` trait 的两个方法名

07a/04b 文本里是 `api_script(build, route)`，工单写 `cf_build(&self, build: &str)`。实现取
`fn cf_build(&self, build: &str, route: &str)`（route 是 loader 的 challenge-platform 路由，日志里有用，
契约只报 build）。

## 16. 没做 / 留给下游

- 06a 的真实响应体用 `openapi.yaml` 校验（04a 第 10 点第 4 条）：example 里留了 `check_example` 的入口，接 harness 时直接调。
- `cancelled_inflight` 指标：`Server.cancelled` 计数器已有（超时后 grace 期间 +1），07b 定名字后暴露。
- `Error::stage()` 对 `Config`/`Sink` 也扫链：它们不会带 `AtStage`，扫一遍是零成本的保守。
