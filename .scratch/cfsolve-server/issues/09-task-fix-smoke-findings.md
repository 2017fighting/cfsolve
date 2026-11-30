# 修正 05/06a 实测暴露的三处：LOG_LEVEL 静音、unsupported 子类、重试门槛

Type: task
Status: claimed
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
