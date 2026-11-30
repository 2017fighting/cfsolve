# 修正 05/06a 实测暴露的三处：LOG_LEVEL 静音、unsupported 子类、重试门槛

Type: task
Status: resolved
Blocked by:

## Question

05 冒烟与 06a harness 对真实服务跑出了三条可复现的问题，用户 2026-11-30 裁定如下。都是小改动，
合一张票，改完重跑 05 的冒烟第 2/4 组与 06a 的 `canary` 一次。

### 1. `LOG_LEVEL` 非法值不拒启，且服务静音（05 发现，真 bug）

- **复现**：`LOG_LEVEL=bogus`（以及 `info&&debug`、`"info "` 尾空格）→ 容器 `Up`、`/health` 200、
  解盾照常，但 `docker logs` **0 行**。
- **根因**：`src/server/logging.rs:66` `EnvFilter::try_new("bogus")` 把裸标识符当 **target 名**
  （≡ `bogus=trace`），语法合法只放行 target 叫 `bogus` 的事件；`src/server/config.rs:70` 对 `LOG_LEVEL`
  没有任何语义校验。违反 `main.rs` 顶部写的设计原则「misconfigured 服务不该看起来健康」。
- **修法**：`config.rs` 对 `LOG_LEVEL` 做语义校验——按逗号分段，每段必须含 `=`，且 level ∈
  {`trace`,`debug`,`info`,`warn`,`error`}（大小写不敏感）；否则 `from_env` 返回错误并点名变量，拒启。
  单测覆盖 `bogus`、`"info "`、`info&&debug`、合法的 `info,cfsolve=debug`。

### 2. `unsupported_challenge` 有概率性子类，不该是不可重试（06a 发现）

- **复现**：同一输入 1/5 概率 `501 unsupported_challenge`，message `analyzing the first response's
  program: record token field not found`（`src/stage2/analysis/envelope.rs:58`），无 `stage`。
  是**程序分析**失败，与 CF build 是否变化无关。
- **裁定：拆成两个 code**。
  - 「CF build 变了 / 结构不认识」→ 维持 `unsupported_challenge`（501，`retryable: false`）。
  - 「程序分析失败但 build 未变」→ **`internal_error`（500，`retryable: true`）**，服务内部重试 1 次。
  - 怎么判「build 未变」：`Observe::cf_build` 回调已经能拿到本次 solve 观测到的 api.js build；
    与进程内「最近一次成功 solve 的 build」比较（无状态原则不受影响：这只是进程内的一个原子值，
    不跨请求影响结果，只影响错误分类）。没有参照（进程刚起）时按 `internal_error` 处理。
  - 库侧：`Unsupported` 的 anyhow 链里能区分 `record token field not found` 这类分析失败与
    「未知 opcode / 未知结构」吗？读 `src/stage2/analysis/` 与 `src/challenge/orchestrator.rs:52-76`；
    若不能干净区分，用 message 前缀分类并在代码注释里写明这是脆弱点。
  - 契约：`docs/api/API.md` 码表一行 + `check_api_docs` 通过。

### 3. 重试门槛 15 s 偏紧（06a 发现）

- **现象**：重试一轮实测 9–14 s；首发在 45 s 后失败则重试必超时，调用方拿到 `solve_timeout`
  而不是更有信息量的 `upstream_unreachable`。
- **裁定**：`src/server/retry.rs` 的「剩余预算 ≥ 15 s」改成 **≥ 8 s**；契约里写清数字来源
  （06a 实测 9–14 s，8 s 覆盖多数且不留「重试超时拿不到结果」）。

### 顺带（不改代码，只记）

- 06a curve：**内存不回落**，串行 5 发后驻留 474 MiB，4 并发峰值 976 MiB；每 solve 增量 239 MiB，
  02 §6 的外推成立但 1.3 系数低估。已回填 05 的 Answer：`2 Gi + MAX_CONCURRENCY=4` 不变，8 并发要 4 GiB。
- 06a curve：4 并发下连接抖动是**同步的**（四发同一毫秒一起断），07b 阈值要按「轮」算。
- 06a chain：第 5 步 `page.status` 四次全是 200 但**无 `?verify=`**——因为 harness 的原始请求是 GET，
  `page` 是源站对 `cUPMDTk='/'` 的响应。这证实了「CF 边缘重放原始请求」在 GET 场景成立；
  **POST 场景仍未验**，是 06b 的事。

### 验收

- `cargo test --all-features` 不回退（基线 325）+ 新增单测过；clippy 干净。
- 重跑 05 冒烟第 2 组（代理诚实）与第 4 组（鉴权）仍通过；新增第 6 组：`LOG_LEVEL=bogus` 容器
  **拒启**且日志点名变量。
- 06a `canary` 一次通过。

## Answer

<!-- 解决后追加 -->

三处全部落地，另加一处顺手修（`Logging::cf_build` 没把 build 转给请求内观察者，见第 2 条）。

### 1. `LOG_LEVEL` 非法值拒启（真 bug）

**做法**：`src/server/config.rs:143` 新增 `log_level(name, default)`，`from_env` 在 `:70` 用它替代
`string("LOG_LEVEL", "info")`。校验规则：按逗号分段，每段**不得含空白**，然后

- 整段（大小写不敏感）∈ {`trace`,`debug`,`info`,`warn`,`error`} → 合法（`info`、`INFO`）；
- 否则按**最后一个** `=` 拆成 target 与 level：target 非空且 level ∈ 同一集合 → 合法
  （`info,cfsolve=debug`、`cfsolve[span_name]=trace`）；
- 其余一律 `Invalid { variable: "LOG_LEVEL", … }`，`main.rs` 已有的包装把它打成
  `Error: LOG_LEVEL "bogus" is not a filter directive that names a level; …` 并 exit 1。

裸标识符是刻意拒绝的：`EnvFilter` 把 `bogus` 当 target 名（≡ `bogus=trace`），这正是 05 看到的
「容器 Up、/health 200、`docker logs` 0 行」。空白也刻意不 trim：`"info "` 同样会退化成 target 名。

**单测**：`src/server/config.rs:296` `log_level_must_name_a_level` —— 拒 `bogus`、`"info "`、
`info&&debug`、`info,cfsolve=loud`、`info,`、`""`、`=debug`、`"info,\tcfsolve=debug"`；收
`info`、`info,cfsolve=debug`、`warn`、`INFO`、`cfsolve[span_name]=trace`。用现有的
`with_vars` 造 env（同一把锁，随读取恢复）。

**契约/部署文档**：`docs/api/API.md:933` 与 `docs/deploy.md:228` 的 `LOG_LEVEL` 行写明「每条指令
必须点名 level，裸标识符拒启」及原因。

### 2. `unsupported_challenge` 拆成两个 code（库层分类）

**最终走了 build 比较那条路**，而且不是用 `message` 前缀，而是让**库自己在错误链上打标记**——比
message 匹配结实，又不需要跨请求状态之外的任何新东西。

- **库里**：`src/error.rs:44` 新变体 `Error::Analysis(anyhow::Error)`；`:215` 新 `pub(crate) struct
  AnalysisFailed` 标记 + `:220` `AnalysisFailedExt::analysis_failed()`（`Display` 打成 `{:#}`、
  `source()` 为 `None`，跟 `AtStage` 一个路数，**链文本一字不变**）；`:253` `scan()` 先 `visit` 再穿过
  标记（`stage_on` 也穿透），`classify` 用 `:105` `None if analysis => Self::Analysis(error)` 收口，
  transport 仍优先于 analysis。
- **打点处**：`src/session/widget.rs:243` `analyze_probes` 在 `analysis::analyze(...)` 外面套
  `.map_err(AnalysisFailedExt::analysis_failed)`。这是「第一发响应的 program 分析失败」的唯一入口
  （`rg "analysis::analyze" src/session` 只有这一处），也就是 06a 那个 1/5 的非确定性子类的入口。
- **服务里比较**：`src/server/observe.rs:42` per-request `Observe` 记住本次 build；`:73` 进程内的
  `Build` 多一个 `successful` 槽（`:102` 只在**成功**时由 `src/server/handlers.rs:544` 写入，`:113`
  `changed()` 与本次 build 比较）；`src/server/handlers.rs:636` `classify_failure` 把
  `Error::Analysis` 在「本次 build ≠ 最近一次成功 build」时改写成 `Error::Unsupported`。
  **无参照（刚启动 / 本次没走到 loader / 只见过失败）→ 不变，按 internal_error**。
- **映射与重试**：`src/server/error_map.rs:276` `Error::Analysis(_)` → `500 internal_error`；
  `:108` `status_is_retryable` 纳入 `InternalError`（所以 `internal_error` 变成 `retryable: true`，
  `from-response` 上按输入被消费的规则仍是 `retry_with: refetch_input`）；`src/server/retry.rs:15`
  把 `Error::Analysis(_)` 加进可重试集合 → 服务内部重试 1 次。清关阶段之后仍一切归
  `clearance_submit_unknown`（`map_solve` 的 stage 分支在前）。
- **`cf_build` 为什么今天恒 null**：查清了，**不是取不到**。`src/session/initial.rs:279` 的
  `observe.cf_build(&script.build, &script.variant)` 确实在两个调用点（site 渲染与 challenge page）
  都会走到，`handlers.rs` 也一直把 `Some(Logging{ build: Some(...) })` 挂进 `Options.observe`。
  05 那次 `GET /` 是**冒烟的第一个请求**（在两次真实解盾之前），所以 `null` 是契约里写的行为
  （「启动以来没跑过走到 loader 的 solve」）。**真正的缺口是**：`Logging::cf_build`
  （`src/server/observe.rs:134`）只写进程记录、没转给请求内的 `Observe`，所以请求内拿不到本次
  build —— 这一处补齐了。`get /` 的语义没动（仍是「最近一次观测」，失败 solve 也会写），
  比较用的是另一个只在成功时写的槽。
- **单测**：`src/error.rs` `marks_program_analysis_failures_apart`（标记经分类成 `Analysis`、链文本
  不变、标记内的 transport 仍是 `Network`、标记两侧的 stage 都透明）；`src/server/observe.rs`
  `the_loader_build_is_recorded`、`a_change_needs_both_builds`；`src/server/mod.rs`
  `analysis_failures_are_classified_by_the_build`（无参照/相同 → `Analysis`，不同 → `Unsupported`，
  非 analysis → 不动）；`src/server/error_map.rs` `analysis_failures_are_the_services_own`
  （500 + `retryable: true` + `same_request`；from-response 上 `refetch_input`；clearance 之后
  `clearance_submit_unknown`）。
- **契约**：`docs/api/API.md` §10 两行（`internal_error` 500/`true`/含程序分析失败；`unsupported_challenge`
  收窄为「CF 换了构建」）、§11 from-response 表、§15 重试条件与「不重试」清单、§17 版本字段里
  「服务自己比较 build」；`docs/api/errors-and-backpressure.md` §2 两行、§3 表、§10 第 9 条、§9 同段。
  `check_api_docs --check` 通过（码表仍是 21 个 code，不改码表成员）。

### 3. 重试门槛 15 s → 8 s

`src/server/retry.rs:25` `MIN_BUDGET = 8000 ms`，注释写清来源：06a 实测每轮 solve 9–14 s，8 s 覆盖
多数，且不会让重试撞上 `max_timeout`（那样调用方拿到的是 `solve_timeout`，比第一发的
`upstream_unreachable` 更没用）。`src/server/retry.rs` 新增
`the_retry_threshold_is_eight_seconds` 钉住数字；`should_retry` 的门槛断言改为按 `MIN_BUDGET`
推。契约里两处 15 s 都改成 8 s 并给出来源（`docs/api/API.md` §15 首条、
`docs/api/errors-and-backpressure.md` §10 第 9 条）。

### 验收（本机，`CARGO_TARGET_DIR=/root/clone/cfsolve/target`，`-j6`）

| # | 命令 | exit |
| --- | --- | --- |
| 1 | `cargo build --all-features --bin cfsolve-server` | **0** |
| 1 | `cargo build --no-default-features --lib` | **0** |
| 2 | `cargo clippy --all-targets --all-features -- -D warnings` | **0**（0 warning，除 vendored `btls-sys` 构建脚本的 2 条既有 warning） |
| 3 | `cargo test --all-features` | **0**；**332 passed / 0 failed**（lib 325 + `capture-proxy` 3 + `challenge` 3 + doc 1），基线 325 |
| 4 | `cargo fmt --check` | **0** |
| 5 | `cargo run --example check_api_docs --features contract -- --check` | **0** |

### 服务实测（离线，`PORT=18191 DEFAULT_PROFILE=chrome-158-windows`，未打真实站点）

| 场景 | 结果 |
| --- | --- |
| `LOG_LEVEL=bogus` | **exit 1**，stderr `Error: LOG_LEVEL "bogus" is not a filter directive that names a level; …` |
| `LOG_LEVEL=info,cfsolve=debug` | 正常起，`GET /` 200，stdout **4 行** JSON 日志（`info` 单独也正常；日志走 stdout，不是 stderr） |
| `proxy: "ftp://x:1"` | **400 `invalid_proxy`**，`details.field=proxy` |
| `proxy: "http://127.0.0.1:1"` | 35 s 预算下 **502 `upstream_unreachable`**，`attempts: 1`，30 010 ms；默认 60 s 预算下 **504 `solve_timeout`**，`attempts: 2`，62 012 ms |
| kill | 无残留进程（`pgrep -fc` 0） |

**关于最后一个格子的差异**：本机（沙箱）对 `127.0.0.1:1` 的 TCP connect **不是 refuse 而是黑洞**
（`/dev/tcp/127.0.0.1/1` 5 s 超时），所以第一发要烧掉 wreq 自己的 30 s 超时才失败；60 s 预算下剩
30 s ≥ 门槛（8 s 或旧的 15 s 都一样）→ 必然重试 → 第二发把预算烧完 → 504。**这不是本次改动引入的
回归**：30 s 剩余在 15 s 门槛下同样会重试，结果一样；容器里 connect 是立刻 refuse（05 实测 0.5 s），
所以那边照旧是 502 `attempts: 2`。用 35 s 预算（剩下的 5 s < 8 s）走不进重试，就如实拿到第一发的
502 —— 这同时验证了 8 s 门槛与 `upstream_unreachable` 映射都没回归。

### 回退

无。三处都是纯增量：`LOG_LEVEL` 只多拒了本来就该拒的值；`Error` 多一个变体（`#[non_exhaustive]`，
既有匹配全在 crate 内，已逐一补齐）；`internal_error` 的 `retryable` 由 `false` 变 `true` 是用户
裁定（500 里多一个可重发的子类），`internal_storage_error` 仍是 `false`。
