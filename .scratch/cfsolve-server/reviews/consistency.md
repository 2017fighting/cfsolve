# 一致性审查：cfsolve-server 路径图

审查日期：2026-11-30 · 基线 commit `6739e16`（工作区 `.scratch/`、`GLOSSARY.md`、`docs/adr/` 为未跟踪新文件）
审查范围：`map.md`、`issues/01–07`、`research/01–02`、`GLOSSARY.md`、`docs/adr/0001–0002`
方法：只读源码对账，未 build、未运行。每条给出 `文件:行号`。

严重度：**错** = 与代码/事实不符或两处产物互相矛盾；**缺** = 该写没写、会让下游票走偏；
**建议** = 可执行但不改也不出错。

---

## 一、事实错（与代码不符）

### F1 【错】Destination 仍写「把源站随后的响应交回」，与研究 01 的核心结论相抵

- 证据：`map.md:11-12`「把源站随后的响应连同新 clearance 交回」、`map.md:33` 约束表「交回源站随后的响应」。
  但 `research/01-clear-fetched-inputs.md` §Q3 与「不能承诺」第 1 条已写明：`Clearance.page` 是
  `POST <form.action>` 的响应，**不是原始请求的重放**，POST 触发下可能是 405/错误页。
  `GLOSSARY.md` **cleared page** 条也写「它不是调用方那次原始请求的响应」。
- 三处产物对同一个东西给了两种承诺。Destination 是整张图的目标陈述，留着它，04 的契约作者会按
  「交回源站响应」去写成功语义。
- 改：`map.md:11-12` 与 `:33` 的措辞改成与 glossary 一致——「替调用方提交 clearance form，交回
  **cleared page**（源站对这次 form POST 的响应，status 可为 4xx/5xx）+ clearance」。`map.md:60-63`
  Decisions-so-far 第 1 条已经写对了，照抄即可。

### F2 【错】票 06 的验收断言要求「第 5 步拿到一个 200 页面，含 `window.location.replace`」，与 01 结论矛盾

- 证据：`issues/06-task-acceptance-harness.md:21-22`「期望拿到新 `cf_clearance` + 一个 200 的页面」。
  `src/session/challenge_page.rs:347-364`（`accept_clearance`）与回归测试
  `src/session/tests/challenge_page.rs:95-113` 明确：有 `cf_clearance` 时 **429/404 也算通过**。
  research/01 §Q3「为什么不能叫重放」与「返回值能承诺什么」第 3 条已划掉「2xx」承诺。
- 抓包文档（`~/work/anyget-crawler-sl/docs/抓包/20261130-SL-两次五秒盾.md` §「源站收到的是原始那发 POST」）
  的 HAR #162 确实是 200 + `?verify=`，但那是**真实浏览器**里 CF 边缘重放原始请求的结果。
  cfsolve 的 `submit_form`（`src/http/requests.rs:185-210`）发出去的 body 是 form 字段
  （`md`/`mdrd`/第三项），不是原始表单 body；源站拿到这发 POST 后会不会重放、回什么，**cfsolve 侧
  没有实测**。
- 改：06 第 5 步改成「期望拿到新 `cf_clearance`；`page.status` 与 `page.html` 原样留档」，
  把「是否拿到 `?verify=`」从**断言**降级为**观察项**，并在「失败时的诊断口径」里加第四类：
  「clearance 拿到但 page 不是源站成功页 → CF 边缘未重放原始 POST，属能力边界，非服务 bug」。
  这正好是 06 唯一能证伪/证实 01 结论的实测，不要把它写成必过。

### F3 【错】票 03 说 cfsolve-python 的 profile「字段结构与我们的完全一致」，但 `challenge_page_timeline` 在本仓库是可选字段，`browser` 有默认值

- 证据：`src/browser.rs:131-149`（`Fingerprint`）：`browser: Layout` 带 `#[serde(default)]`，
  `challenge_page_timeline: Option<Timeline>`。模块文档 `src/browser.rs:1-7` 也写「challenge-page
  timeline is optional」「browser page layout section uses defaults when absent」。
  票 03 第 1 点列的键集合本身没错（chrome-149-linux.json 确实 12 个键都有，已核对），但
  「完全一致」会误导 03 执行者以为缺一个就校验失败。
- 同一段还说 UA 是 `Chrome/152.0.0.0` Linux——已核对属实
  （`~/clone/cfsolve-python/profiles/chrome-149-linux.json` → `transport.headers.User-Agent`）。
- 改：`issues/03:9-11` 把「字段结构与我们的 profile 完全一致」改成「顶层键相同（12 个）；
  其中 `browser` 与 `challenge_page_timeline` 在本仓库可缺（`src/browser.rs:131-149`）」。

### F4 【缺】`submit_form` 跟随 301/302/303 时 wreq 会把 POST 改写成 GET 并丢 body——研究 01 没写，04 承诺 `page` 语义时需要

- 证据：`vendor/wreq/src/client/layer/redirect/future.rs:109-125`：301/302 且 method==POST → 改 GET、
  清空 body、丢 payload 头；303 → 改 GET（HEAD 除外）。cfsolve 的 `submit_form`
  （`src/http/requests.rs:185-210`）用默认 `Policy::limited(5)`（`src/http/client.rs:115`），没有覆盖。
- research/01 §Q3 第 6 点只说「跟随重定向……拿到的是重定向链终点的文档」，没说方法会变。
  对契约的影响：`Clearance.page.url`/`status`/`html` 是**终点 GET** 的结果；若源站对 form POST
  回 302 → 浏览器跳转到一个 GET 地址，返回的就是那个 GET 页。这与浏览器行为一致，没问题，
  但契约文档写「提交 clearance form 后源站的响应」时应该补一句「跟随最多 5 次重定向
  （301/302/303 后改 GET）」，否则调用方会把 `page.html` 当成 POST 的直接响应去解析。
- 改：research/01 §Q3 第 6 点补上述行号与结论；04 第 5 点 `page` 字段说明加「跟随重定向后的终点」。
  06 第 5 步留档时把 `page.url` 也记下来（它是终点地址，可能 ≠ form action）。

### F5 【错】票 05 第 4 点的 env 清单与 02 的结论对不上：02 明确说 `MAX_CONCURRENCY` 的瓶颈是内存，应随内存 limit 缩放，但 05 没把它写成「按 limit 推导」

- 证据：`research/02-solve-resource-profile.md` §6 给了公式
  `MAX_CONCURRENCY ≈ floor((memory_limit − 0.02 GiB) / (0.25 GiB × 1.3))`，并说 2 Gi → 6（偏紧）、
  4 Gi → 12；`issues/02:45` 也建议「每副本内存 request 1 Gi / limit 2 Gi」。
  05 第 4 点把 `MAX_CONCURRENCY` 列成独立 env，没说它与容器 memory limit 的绑定关系。
- 后果：运维把 limit 调到 4 Gi 却忘改 `MAX_CONCURRENCY`，白占内存；或者反过来 OOM。
- 改：05 第 4 点在 `MAX_CONCURRENCY` 后加「默认值按容器 memory limit 用 02 §6 公式推导；
  两者写进同一处（Dockerfile ENV 或 Helm values），不允许独立改」。

### F6 【错】地图 Notes 引用的 `docs/usability-test-2026-11-30.md` 说「~9 MB 调试产物」，但 02 实测是 7.6 MiB/41 文件；两个数在 map 里并存

- 证据：`map.md:25`「~9 MB 调试产物」；`map.md:62`「省 7.6 MiB/次产物」；`docs/usability-test-2026-11-30.md:115`
  「46 debug artefacts, ~9 MB」vs `research/02:265` 「7.6 MiB / 41 文件」。
  差异来源：usability-test 跑的是 11-30 早些时候的构建（commit `3d2f67e`），02 跑的是 `6739e16`
  + 不同的 CF 响应体积。两个数都是真的，但同一张 map 里出现两个值没有说明。
- 改：`map.md:25` 把「~9 MB」改成「7.6–9 MB（两次实测，取决于 CF 响应体积）」，或直接引用 02 的
  7.6 MiB 并注明 usability-test 的 9 MB 是旧样本。票 07 第 4 点（`:20`、`:24`）同样改成「~8 MB」。

### F7 【错】GLOSSARY「clearance」定义写「换一个出口或换一个 UA 就作废」，但仓库证据只支持「会被再次挑战」

- 证据：`src/session/widget.rs:38-39` 文档写的是「Requests that use its cookies **need** the browser's
  IP address and user agent」（要求，不是保证后果）；抓包文档 §时序 显示旧 `cf_clearance` 在 #136
  GET 上「可用」，#148 POST 带着它照样被挑战——这是「不保证有效」，不是「作废」。
- 严重度低（这是行业常识），但 glossary 是契约用词来源，04 会照抄到 API 文档。
- 改：GLOSSARY「clearance」第二句改成「随后的请求必须用同一出口 IP 与同一 User-Agent 发出，
  否则 Cloudflare 可能再次挑战」。`map.md:40`「差一个字符就废」同理放宽为「可能失效」。

---

## 二、内部矛盾（产物之间互相打架）

### C1 【错】票 04 第 3 点把 `referrerPolicy`/`setCookies` 当「等 01 落定」的待定项，但 01 已给出明确结论；第 8 点同理

- 证据：`issues/04:28`「（等 01 的答案落定）」、`:36`「（等 01 的第 6 问落定）」。
  但 01 已 `Status: resolved`，research/01 的「对 API 契约的含义」§ 已直接给出：必填 `url`/`html`/`status`、
  建议必填 `set_cookies`、可选 `referrer_policy`；错误码表也逐条给了 `code`/`retryable`。
- 后果：04 执行者可能把这几条当「还没答案」重新推导一遍，或者留白。
- 改：`issues/04:28` 改成「（01 已答：`url`/`html`/`status` 必填，`setCookies` 建议必填，
  `referrerPolicy` 可选；见 research/01 §对 API 契约的含义）」，`:36` 改成「（01 已给出建议表，
  直接采纳或改名，别重新推导）」。同时把 research/01 的两张表（输入必需性、错误码）**复制进 04 的
  Body**，别让 04 执行者跨文件找。

### C2 【错】票 04 第 5 点列的成功响应字段 `timings`、`attempts` 在 `Clearance`/`solve_turnstile` 里都不存在，研究 01 已说「没有会话元信息」

- 证据：`issues/04:33`「`page`（`includeResponse` 时）、`timings`、`attempts`」；
  research/01 §Q4「缺」第 3 条：「实际耗时、POST 阶段、cookie 来源……都不在返回值里」；
  `src/session/widget.rs:38-48` `Clearance` 只有 `clearance`/`cookies`/`page`，
  `src/solver.rs:87-121` `solve_turnstile` 只返回 `String`。
- `timings` 与 `attempts` **可以**由服务自己记（服务层知道起止时间、内部重试了几次），
  但 04 第 5 点没说这是服务层自己产生的，与库无关。
- 改：04 第 5 点把 `timings`/`attempts` 标注「服务层自产，非库字段」，并明确「只记服务侧
  起止与重试次数，不含 per-stage 耗时（库不暴露）」。

### C3 【错】地图「Not yet specified」第 3 条「队列满时……立即报错还是最长排队 N 秒」与 02 已给的默认值重复，且 02 把语义推给 04

- 证据：`map.md:71-72`；`research/02:371-374`「排队等待超时 30 s 单独设……这个数留给 04 号工单定语义，
  这里只给默认值」；`issues/04:41` 第 11 点「队列满：返回哪个码」。
- 三处都说「没定」，但 02 已经定了「默认 30 s」。Not yet specified 里留着它，04 的 grilling 会重问。
- 改：`map.md:71-72` 删掉这一条，或在 Decisions-so-far 第 2 条末尾加「排队等待超时默认 30 s，
  HTTP 码与 `code` 由 04 定」。同时 04 第 11 点改成「排队超时（默认 30 s，02 已定）返回哪个码」。

### C4 【缺】票 04 第 2 点「挑战由 GET 触发 vs 服务需要自己发别的动词时怎么办」——01 已答「只有 `clear_fetched` 能覆盖 POST」，但 04 没接住

- 证据：`issues/04:26`；research/01 §Q2「只有 `clear_fetched` 能处理 POST 触发的挑战，
  `clear()`/`solve()` 都从 `Start::Navigate` 起，导航固定 GET（`src/solver.rs:123-126`、`:137-142`，
  `src/http/requests.rs:86-99`）」。
- 04 第 2 点的问题措辞「服务需要自己发别的动词」暗示可能在 `POST /clearance` 里加 `method`
  参数，但 01 已说「不能接受的输入：`method`、请求 `body`」（`FetchedPage` 没有这些字段，
  `src/solver.rs:66-77`）。
- 改：04 第 2 点改成「`POST /clearance` 只支持 GET 导航（库限制）；POST 触发的挑战必须走
  from-response。契约文档写明，不加 `method` 参数」。

### C5 【缺】GLOSSARY「solve」定义说「经由一个代理」，但 `Options.proxy` 是 `Option`，无代理是合法路径

- 证据：`GLOSSARY.md`「**solve**: 使用一份 profile、经由一个代理……」；`src/solver.rs:19-27`
  `pub proxy: Option<String>`；README.md:180「Set a proxy per operation through `Options`」（可选）。
  `docs/adr/0002` Consequences 说「每次请求都必须自带代理，没有 `PROXY_URL` 兜底」——这是**服务层
  的决定**，不是库的事实。
- 后果：glossary 把服务层的策略写成了领域定义。按 domain-modeling 规则「glossary 不得写实现细节」，
  这句应该只说「经由一个出口 IP」。
- 改：「**solve**: 使用一份 **profile**、从一个出口 IP，把一次……解完的一次尝试」。
  代理是出口 IP 的一种实现方式，留在 ADR-0002 即可。

### C6 【错】ADR-0002 Consequences 说「每次请求都必须自带代理」，但 map 约束表与 04 都允许 proxy 缺省；且 wreq 在 proxy 缺省时会继承环境代理

- 证据：`docs/adr/0002:31-32`「每次请求都必须自带代理，没有 `PROXY_URL` 这类兜底」；
  `map.md:32`「proxy 与 profile 每次请求自带」；`issues/04` 第 2–4 点 proxy 列为输入但没说必填；
  `src/solver.rs:19-27` `proxy: Option<String>`；wreq 默认 `auto_sys_proxy: true`
  （`vendor/wreq/src/client.rs:199,286,484`），只有调用 `.proxy(...)` 才关掉（`:1005`）。
- 这是一个真实的坑：服务若不显式传 `proxy`，wreq 会读 `HTTPS_PROXY`/`ALL_PROXY` 等环境变量，
  **容器里残留的 env proxy 会让「无状态、无兜底」的承诺失效**，而且 `cf_clearance` 绑 IP，
  走了隐藏代理后交回的 cookie 对调用方无用。
- 改：ADR-0002 Consequences 第一句改成「每次请求都**可以**自带代理；服务不设默认代理，
  且必须在 `proxy = None` 时确保 wreq 不读环境代理（否则容器 env 会变成隐藏兜底）」。
  04 第 6 点加一条「`proxy` 缺省时的行为：拒绝、还是允许直连；若允许直连，服务启动时清空
  `*_PROXY` env 或给 wreq 传 `no_proxy`」。这一条需要 04 **决策**，不是我能定的。

---

## 三、阻塞图

### B1 【错】04 被过度阻塞：12 个待定问题里只有第 7、9 两条真依赖 03，其余不依赖 01/02/03 或依赖已 resolved

逐条对账 `issues/04` Body：

| # | 问题 | 真实依赖 | 说明 |
| --- | --- | --- | --- |
| 1 | 路径与语义 | **无** | `map.md:27-37` 已锁 REST + 每类操作一个路径 |
| 2 | `POST /clearance` 输入 | **无** | 01 只是说明为何不支持 POST 触发 |
| 3 | from-response 输入 | 01 | 已 resolved |
| 4 | `POST /turnstile` 输入 | **无** | |
| 5 | 成功响应字段 | 01 | 已 resolved |
| 6 | proxy 表示 | **无** | 库事实：`http/https/socks5/socks5h`，凭据在 URL（`src/bin/challenge/cli.rs:184-192`） |
| 7 | profile 表示 | **03** | 要有 >1 个 profile 才谈「枚举」 |
| 8 | 错误码全集 | 01 | 已 resolved |
| 9 | `GET /` 内容 | **03** | 要列 profile + UA |
| 10 | `maxTimeout` 语义 | 02 | 已 resolved |
| 11 | 队列满 | 02 | 已 resolved，默认 30 s 已给 |
| 12 | 同 proxy 串行可观测性 | **无** | 纯服务层设计 |

- 01、02 都已 `resolved`，按 `docs/agents/issue-tracker.md`「A ticket is unblocked when every file
  it lists is `resolved`」，04 **当前实际已 unblocked**。但 `Blocked by: 01, 02, 03` 的写法会让
  自动 frontier 扫描在 03 完成前把 04 整体压住，而 03 是唯一需要人工/浏览器参与的票（profile
  可能过期），可能拖很久。
- 改：把 04 **拆成两张**：
  - `04-grilling-api-contract.md`：第 1–6、8、10–12 条，`Blocked by:` 留空，立即可 claim。
  - `08-grilling-profile-discovery.md`：第 7、9 条（profile 的名字枚举 + `GET /` 列 profile/UA），
    `Blocked by: 03`。
  若不想拆，至少把 `Blocked by:` 改成空，并在 Body 顶部写明「第 7、9 条等 03，其余现在答」。

### B2 【缺】07（可观测性）不依赖 04 的字段名，却被 04 整体阻塞

- 证据：`issues/07` `Blocked by: 04`；Body 六问：health/ready 分合、指标集、日志格式、调试产物策略、
  request id、告警口径。
  - 第 1 问（`/health` vs `/ready`）：04 第 1 点已列 `GET /health`，04 只需确认路径存在，不决定内容。
  - 第 2 问（指标集）：指标名 `solve_total{kind,outcome}` 等与 API 字段无关；`outcome` 标签用
    `Error` 变体名即可（`src/error.rs:12-45`），不需要 04 的 `code`。
  - 第 3 问（日志）：与 04 无关。
  - 第 4 问（调试产物策略）：**依赖 02**（已 resolved，`sink = None` 安全）。
  - 第 5 问（request id）：与 04 无关。
  - 第 6 问（告警口径）：用 `Error::Unsupported` vs `Error::Blocked` 区分，是库事实，不需要 04。
- 唯一合理的耦合：第 2 问的 `error_total{code}` 若想直接用 04 定的 `code` 字符串做标签，
  就得等 04。但这可以在 07 里写「`code` 标签取 04 定义的值，04 未定前用 `Error` 变体名」。
- 改：`issues/07` 的 `Blocked by:` 改成 `02`（或留空），Body 第 2 问加一句「`code` 标签在 04 定稿前
  用 `Error` 变体名，定稿后对齐」。

### B3 【缺】05（容器镜像）第 4 点「env 名字与 04 一致」是真依赖，但第 1–3、5 点不是

- 证据：`issues/05` `Blocked by: 04`；第 1（镜像形状）、2（体积/构建时长）、3（运行时布局）、
  5（推送）都与 API 契约无关，只有第 4（env 清单）和第 6（冒烟要打 `GET /` 与 `POST /turnstile`）需要 04。
- 但 05 是 task 不是 grilling，拆开意义不大。
- 改：保留 `Blocked by: 04`，但在 Body 顶部加一句「第 1–3、5 点可提前做（Dockerfile 骨架、构建
  耗时基线），第 4、6 点等 04」。这样 AFK 执行者不会干等。

### B4 【缺】06（验收 harness）第 1–2 步依赖的是 03（Chrome profile），不是只有 04

- 证据：`issues/06:12-13` 链路是 Chrome 158 / Windows 的抓包；06 第 6 行断言「第 5 步的 clearance
  能用同一 UA 同一代理读到受保护页」。若 03 失败（Chrome profile 过期），06 整条链在
  「UA 不一致」上就跑不通，与 04 的契约无关。06 `Blocked by: 04` 但没列 03。
- 改：`issues/06` 的 `Blocked by:` 改成 `03, 04`。

### B5 【建议】03 没有任何阻塞，可以立即 claim；05 的构建基线也可以

- 证据：`issues/03:21-23` 的 `cargo run --release --bin challenge` 命令与 `Cargo.toml:6`
  `default-run = "cfsolve"` + auto-discovery 的 bin 结构一致（`src/main.rs`、`src/bin/challenge/main.rs`、
  `src/bin/capture-proxy/main.rs`）。新增 `cfsolve-server` bin 后 `default-run` 仍是 `cfsolve`，
  `cargo run --bin cfsolve-server` 不受影响。
- 无需改，只是确认。

---

## 四、研究结论是否被正确吸收

### R1 【缺】02 的「分离 OS 线程使取消有尾巴」落进了 map Decisions-so-far，但**没落进任何一张票**

- 证据：`map.md:60-62` 写了「`deep_stack` 的分离线程会让解除尾巴多占 ~225 MiB，需算进 limit」；
  `research/02` §5 给了三条处理办法（算进 limit / 信号量 grace 2 s / 一 solve 一子进程）。
  但 `issues/05`（容器）没提 memory limit 要含尾巴；`issues/07`（可观测性）没提「取消尾巴期间
  `inflight` 指标与真实内存脱节」；`issues/04` 第 10 点（`maxTimeout` 超时后返回什么码）
  没提「超时返回 ≠ 资源已释放」。
- 代码事实：`src/deep_stack.rs:17-24` `thread::Builder::spawn` 后丢弃 `JoinHandle`，
  `let _ = sender.send(work())` 在 receiver 被 drop 后 `work()` 仍跑完；
  `src/session/interaction.rs:145`、`src/session/probes.rs:274` 两处 `spawn_blocking` 不可 abort。
- 改：
  - `issues/05` 第 4 点加「memory limit = `MAX_CONCURRENCY × 0.25 Gi × 1.3`，1.3 系数即取消尾巴
    （02 §5）」。
  - `issues/04` 第 10 点加「超时响应里要明示：返回 timeout 时槽位已释放但进程内可能仍有
    反混淆在跑 ≤ 3 s；调用方不应据此判断服务空闲」。
  - `issues/07` 第 2 问加「`inflight` 是否包含已超时未回收的尾巴；建议加 `cancelled_inflight`
    单独计数」。

### R2 【缺】02 的「`sink = None` 完全安全」落进了 map，但 07 第 4 点仍在问「全关 / 按请求开 / 失败保留 / 全开」

- 证据：`map.md:62`「`Options.sink = None` 完全安全」；`research/02` §4「求解路径完全不依赖产物，
  关掉只省 IO 不省内存……唯一的行为差异：`sink.save(...)?` 失败会中断 solve 并归为 `Error::Sink`
  （`src/session/sink.rs:33-38`、`src/error.rs:60-62`）。`Discard` 永不失败，所以关掉产物**只减少
  失败模式**」。
  07 第 4 点列的四个选项里「全开但落盘」已经被 02 否掉（增加 `Error::Sink` 失败模式）。
- 改：07 第 4 点把「全开但落盘到可配置目录」删掉，并在选项前加「02 已定：默认 `sink = None`，
  这里只定**按需开启**的触发方式与保留策略」。另外 07 第 4 点「`debug: true` 时把产物打包返回」
  要注意 `response.bin` 单文件 2 MiB（02 §4），7.6 MiB 打进 HTTP 响应体与 07 自己第 6 行
  「不透传 9 MB」矛盾——应在 07 里明确「打包返回」选项被排除。

### R3 【缺】01 的「`Blocked` 与 `NotChallenged` 应合并成 `not_a_challenge_page`」落进了 map，但 04 第 8 点仍写「与 `Error` 变体一一对应」

- 证据：`map.md:59-60`「`Blocked` 与 `NotChallenged` 应合并成 `not_a_challenge_page`」；
  `issues/04:36`「错误码全集：与 `Error` 变体一一对应」。两句直接矛盾。
  research/01 §Q6 表已给出 7 变体 → 6 个 code（`Blocked`/`NotChallenged` 合并，用 `upstream_status` 区分）。
- 改：04 第 8 点改成「错误码全集：以 01 §Q6 的表为底稿（7 变体 → 6 code，`Blocked`/`NotChallenged`
  合并），只需确认 HTTP 状态与是否接受 `upstream_status` 字段」。

### R4 【缺】01 把 `Challenged` 标为 `retryable: true`，但它的「可重试」是「换端点」不是「重发」；04 若照抄会让爬虫对同一 `POST /turnstile` 原地重试

- 证据：research/01 §Q6 表 `Challenged{status}` → `retryable: true`；`src/error.rs:26-30` 文档
  「Use `Browser::clear` to clear it」；README.md:199「Yes, after clearing it」。
  这个「可重试」的含义是「换端点」，不是「重发同一请求」。
- 改：04 第 8 点加一行注：「`Challenged` 的 `retryable` 应为 `false`（对同一端点重发无意义），
  另给 `code: challenge_page_not_cleared` + 文档指向 `POST /clearance/from-response`」。
  这需要 04 决策，但 map/01 现在的写法会把它带偏。

### R5 【建议】01 说「`set_cookies` 建议必填」，但地图约束表没体现；06 的链路描述里也没写第 2 步的 `.AspNetCore.Antiforgery` cookie 要不要传进 from-response

- 证据：research/01 §Q1 小结论表 `set_cookies`「建议必填（全部 Set-Cookie）」；
  `map.md:57-60` Decisions-so-far 写了「`set_cookies`/`referrer_policy` 强烈建议给」；
  `issues/06:14` 提到 `.AspNetCore.Antiforgery` cookie，但第 5 步没说要把它作为 `setCookies` 传给
  from-response。
- 改：06 第 5 步加「把第 4 步 429 响应的全部 `Set-Cookie` 作为 `setCookies` 传入」，
  并在断言里加一条「不传 `setCookies` 时是否仍能通过——这是 01 §Q1 留白的实测点」。

### R6 【建议】研究 01 末尾「附：对下游（02 契约文档）的影响」——下游是 04，不是 02

- 证据：`research/01:最后一段`「本条工单对下游（02 契约文档）的直接影响」；实际契约票是 04。
- 改：改成「对 04 的直接影响」。

---

## 五、glossary / ADR 是否合格

### G1 【错】GLOSSARY「cleared page」定义写「本仓库只能交出 clearance form 这次 POST 的结果，无法控制 CF 在边缘重放什么」——后半句是推测，且属于实现细节

- 证据：抓包文档 §「源站收到的是原始那发 POST」用三条证据论证 CF 边缘会把原始请求重放给源站，
  #162 拿到的是站点成功页。cfsolve 侧**没有**任何实测证明或证伪这一点（research/01 也只说「可能」）。
  glossary 把「无法控制」写成了事实，但「无法控制」本身是同义反复——库当然控制不了 CF。
- 更重要的是这句是**实现细节**（CF 边缘怎么处理），按 domain-modeling 规则
  「GLOSSARY.md should be totally devoid of implementation details」不该进 glossary。
- 改：「**cleared page**: 提交 **clearance form** 之后源站返回的那份响应（跟随重定向后的最终
  文档）。它的状态码与内容不由本仓库保证。」删掉「它不是调用方那次原始请求的响应……」整句——
  这句话属于 04 的契约文档（research/01 已写），不属于 glossary。

### G2 【缺】GLOSSARY 缺「proxy」/「出口 IP」这个核心概念，却在三处定义里隐式使用

- 证据：「**clearance**」绑 IP、「**solve**」经由一个代理、ADR-0002 标题「proxy 与 profile 每次请求
  自带」。`map.md:40` 硬约束「`cf_clearance` 绑 IP + UA」。但没有条目定义「proxy」与「出口 IP」
  的关系（一个 proxy URL = 一个出口 IP？SOCKS5 代理池呢？）。
- 04 第 6 点（proxy 表示）与地图「同 proxy 串行」的「proxy」到底按什么键串行——URL 字符串
  （含凭据）还是 host:port——glossary 没给词汇，04 会自己发明。
- 改：加条目「**proxy**: solve 发出全部请求所经的代理地址。同一 proxy 上的 solve 串行执行。
  _Avoid_: 出口 IP（是 proxy 的效果，不是 proxy 本身）」。若「同 proxy 串行」按 host:port 而非
  完整 URL，在这里写明。

### G3 【建议】GLOSSARY「fetched challenge page」定义「它携带的挑战只对一次请求有效」——代码里没有「一次性」的保证，只有「Clear the page before it expires」

- 证据：`src/solver.rs:63-65`「The request must use the solve's IP address and browser user agent.
  Clear the page before it expires.」——是**时效**，不是**一次性**。抓包文档 §对爬虫的结论 第 3 点
  「`md`/`mdrd`/第三个值都与该次挑战的 `cITimeS` 绑定，凑不到就重来」——说的是绑定，不是一次性。
- 改：「它携带的挑战有时效，过期后需重新抓取」。

### G4 【建议】ADR-0001 Context 段把 FlareSolverr 的四个缺陷（`solution.status` 恒 200 等）写成了「它的缺陷也被冻结」，但没给证据来源

- 证据：`docs/adr/0001:5-8`；这些事实来自 `~/clone/FlareSolverr/docs/api/API.md` 与
  `docs/impl/cfsolve-parity.md:39-56`。ADR 里没引用。
- 改：`docs/adr/0001:5` 句末加「（见 `~/clone/FlareSolverr/docs/impl/cfsolve-parity.md` 矩阵 #4–5）」。

### G5 【错】ADR-0002 的 Decision 段与 Consequences 段互相矛盾（见 C6）

- 已在 C6 展开。Decision 说「`proxy` 与 `profile` 在每个请求里传入」（描述），Consequences 说
  「每次请求**必须**自带代理」（强制）。两者取一。
- 改：见 C6。

### G6 【建议】两张 ADR 都通过三条门槛（难逆转 / 无上下文会惊讶 / 真实权衡），无发现

- ADR-0001：放弃生态兼容、未来读者会问「为什么不直接用 /v1」、有「形状兼容 + 超集」的真实备选。
- ADR-0002：放弃 session 复用、有「服务端 session + jar」的真实备选。
- 格式上两张都用了 Status/Context/Decision/Considered Options/Consequences，符合 ADR-FORMAT。

---

## 六、其他核对过、无发现的项

- `Options` 三个字段（`proxy`/`trusted_root`/`sink`）与研究 02/票 01 Context 一致（`src/solver.rs:17-27`）。
- `FetchedPage` 五个字段与 research/01 §Q1 一致（`src/solver.rs:66-77`）。
- `Clearance` 三个字段与 research/01 §Q4 一致（`src/session/widget.rs:38-48`）。
- `Error` 八个变体（`Config`/`Network`/`Blocked`/`Challenged`/`NotChallenged`/`Rejected`/`Sink`/`Unsupported`）
  与 research/01 §Q6 一致；`#[non_exhaustive]`（`src/error.rs:13`）已被 01 提到。
- `classify` 优先级（`Error` 直传 → `Sink` → `Refused` → `wreq::Error`/`io::Error` → `Unsupported`）
  与 research/01 一致（`src/error.rs:55-72`）。
- `Stage` 五个取值与 research/01 一致（`src/session/channel.rs:40-54`）。
- 每请求 30 s 超时（`src/http/client.rs:116`）、`Policy::limited(5)`（`:115`）与 research/02 §3 一致。
- wreq timeout 语义「from when the request starts connecting until the response body has finished」
  与 research/02 引用一致（`vendor/wreq/src/client.rs:1024-1031`）。
- `deep_stack` 分离线程（`src/deep_stack.rs:17-24`）、两处 `spawn_blocking`
  （`src/session/interaction.rs:145`、`src/session/probes.rs:274`）与 research/02 §5 一致。
- `Sink` 只有两个方法且 `Discard` 永不失败（`src/session/sink.rs:9-24`）与 research/02 §4 一致。
- profile 文件顶层 12 键与 `Fingerprint` 结构体字段一一对应（`src/browser.rs:131-149`）；
  `Browser::read` 在 `src/browser.rs:140`。
- `rust-toolchain.toml` 钉 1.98.0、`[patch.crates-io]` 三项、`.github/workflows/ci.yml` 只跑
  clippy + test（无 docker job）——与票 05 的前提一致。
- 票 05 第 1 点的构建依赖清单（CMake、C/C++ 编译器、Git）与 `vendor/btls-sys/build/main.rs:139`
  （git）、`:211-264`（cmake + C/CXX 编译器）一致；`bindgen 0.72`（`Cargo.lock:142`）默认需要
  `libclang`，README.md:25-26 也这么写——libclang 只在 builder 阶段需要，运行阶段不链接。
- `git remote` 里确有 `anyget → harbor.16view.com.cn/liuyuzhao/cfsolve.git`，票 05 第 5 点属实。
- README.md:137-139 关于 `action`/`cdata` 的引述与 research/01 §Q5 一致。
- `cf_clearance` 在 `accept_clearance` 中「有 cookie 则任何 status 算通过」与回归测试
  `src/session/tests/challenge_page.rs:95-113` 一致。
- `docs/agents/issue-tracker.md` 的 wayfinding 约定（`Type:`/`Status:`/`Blocked by:`/`## Answer`）
  在 7 张票里都遵守；01、02 已 `resolved` 且在 map 的 Decisions-so-far 有 context pointer。
- 地图引用的外部材料都存在：`~/clone/FlareSolverr/docs/api/`、`docs/impl/cfsolve-parity.md`、
  `tools/check_api_docs.py`、`~/clone/cfsolve-python/README.md`、
  `~/work/anyget-crawler-sl/docs/抓包/20261130-SL-两次五秒盾.md`、`~/work/anyget-crawler-sl/CONTEXT.md`、
  `~/work/anyget-crawler-sl/docs/adr/0001-order-verify-via-mmb.md`（「同代理同 session」 出处属实）。
