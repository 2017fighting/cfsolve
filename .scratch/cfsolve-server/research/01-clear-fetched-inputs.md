# 传入挑战页整链：cfsolve 要求哪些输入，又保证返回什么

对应工单：`../issues/01-research-clear-fetched-inputs.md`

## 方法与证据口径

- **静态证据**：本仓库源码，`git rev-parse --short HEAD` = `6739e16`，`Cargo.toml` version `0.1.0`。
  所有结论都指到 `文件:行号`，不做推断性补全。未运行 `cargo build`/`cargo test`（工单禁止），
  也没有联网跑一次真实挑战；运行证据取自本仓库已有实测记录
  `docs/usability-test-2026-11-30.md`。
- **占位符说明**：源码里的 `{{...}}` 是仓库自带的占位符（如
  `src/challenge/orchestrator.rs:28` 的 loading token），引用时原样保留。
- 术语按 `GLOSSARY.md`：**challenge page** / **clearance form** / **clearance**。

链路总览（`clear_fetched` 一次调用）：

```
FetchedPage --open()--> PageDocument --land()--> ChallengePage::parse
   --begin()--> orchestrator 1st POST (Stage::Orchestrator) --渲染 widget-->
   widget 会话 (Initial/Probes/Interaction) --2nd POST(Stage::Clearance)-->
   Form::recover/resolve --submit_form--> cleared PageDocument --accept_clearance--> Clearance
```

---

## Q1 `FetchedPage` 五个字段：哪些必需，缺了什么会怎样

定义：`src/solver.rs:66-77`。入口：`clear_fetched` → `clear_from` → `solved` → `open()`
（`src/solver.rs:128-135`、`175-195`、`220-250`）。

`open()` 里对五个字段的全部处理只有三件事（`src/solver.rs:220-250`）：

| 行 | 做什么 |
| --- | --- |
| `232-234` | `for set_cookie in &page.set_cookies { client.add_cookie(set_cookie, &page.url) }` |
| `235-242` | 用 `page.url` / `page.html.len()` 伪造一个 300 ms 的导航计时 |
| `243-248` | `PageDocument::new(page.url, page.status, page.html, page.referrer_policy)` |

签名上 `url` / `status` / `html` 是非 `Option`（结构必需），`referrer_policy` /
`set_cookies` 可缺（`src/solver.rs:68-76`）。逐字段：

### `url` — 必需，且必须与调用方原始请求的最终地址逐字节一致

被用在四处，每一处都影响成败：

1. **cookie 存储的默认域与默认路径**：`add_cookie(set_cookie, &page.url)`
   （`src/solver.rs:232-234`）。没有 `Domain` 属性的 `Set-Cookie` 用这个 URL 的 host 作
   host-only 域、用其路径推默认 path（`vendor/wreq/src/cookie/jar.rs:195-203`）。
2. **挑战页内相对地址的解析基址**：`url.join(orchestrator)` / `url.join(loading)` /
   `url.join(answered)`（`src/challenge/orchestrator.rs:77-83`）；clearance form 的
   `action` 也以它为基址 join（`src/session/challenge_page.rs:303` →
   `src/stage2/challenge_page.rs:535`）。
3. **报给 Cloudflare 的页面地址**：`extraParams` 的 `url` 字段就是它
   （`src/embedding_page/extra_params.rs:396`；页面摘要里的 `location` 同源，
   `src/embedding_page/page.rs:411`）。
4. 注意：最终的 cookie 过滤用的是 **form 响应的** URL，不是它
   （`src/session/challenge_page.rs:318`）。

缺/错会怎样：不会立刻抛错（`Url` 一定有值），但 (1) 决定 cookie 落到哪个域、(3) 决定
CF 看到的地址是否与它自己记录的请求一致、(2) 决定相对 `action` 解析到哪。契约上属于
「给了错值也能跑，但会静默错域或错 URL」——**必须原样回填**。

### `status` — 结构必需，但只在「HTML 不是挑战页」时才参与判断

唯一的实质读取点：`src/session/widget.rs:150-158`

```rust
let status = document.status;
let Some(challenge) = ChallengePage::parse(&document.html, &document.url)? else {
    if !status.is_success() { bail!(Error::Blocked { status }); }   // 152-153
    ...   Expect::ChallengePage => bail!(Error::NotChallenged),      // 157
```

- 挑战页分支**完全不读 status**：只有一条进度文案带它
  （`src/session/widget.rs:166-169`）。
- 所以 `403`、`429`、甚至 `200` 对挑战页解析与整链没有任何差别（`ChallengePage::parse`
  只收 `html` 与 `url`，见 `src/challenge/orchestrator.rs:52-90`）。
- 它只在「parse 返回 `None`」时决定错误是 `Blocked{status}` 还是 `NotChallenged`。
- `status` 另有一次间接使用：`document.status` 存进 `PageDocument` 后，只有
  `accept_clearance(cleared.status, …)` 用的是 **form 响应**的 status
  （`src/session/challenge_page.rs:323`、`347-364`），与输入无关。

### `html` — 必需，整链的唯一输入源

`ChallengePage::parse(html, url)`（`src/challenge/orchestrator.rs:52-90`）要求：

- `<script>` inline 部分可被抽出（`source::inline_javascript`，失败 → `Ok(None)`，
  `:52-54`）且可被解析（`ParsedScript::parse`，失败 → `Err` → `Unsupported`，`:55`）；
- 脚本字面量里恰好有一个 `/cdn-cgi/challenge-platform/.../orchestrate/`
  （`:58-66`，`at_most_one_distinct` 冲突即 `Err`）；
- 恰好有一个含占位符 `{{...SECRET...}}` 的 loading 地址（`:67-71`）。

任一「不像挑战页」→ `Ok(None)` → 上层走 `Blocked`/`NotChallenged`。

### `referrer_policy` — 可选；缺了只改变 `Referer` 头，不改变 payload

- `PageDocument::new` 里 `ReferrerPolicy::of_document(header, html)`
  （`src/http/requests.rs:65-69`、`src/solver.rs:243-248`）：`None` → 默认
  `StrictOriginWhenCrossOrigin`（`src/http/referrer.rs:16-18`），随后被页面内
  `<meta name="referrer">` 覆盖（`src/http/referrer.rs:52-64`）。即「缺」= 真实浏览器在
  没有该响应头时的默认行为，**不是错误**。
- 唯一影响面是 HTTP `Referer` 头：
  loader 请求 `policy.referrer(page, &url)`（`src/session/initial.rs:241`，实现
  `src/http/referrer.rs:71-92`）与 widget iframe 请求
  （`src/session/widget.rs:193-196`）。跨站目标在默认策略下只给 origin。
- 它**不**影响 payload 里报告的 `pg.ref`（document.referrer）：那个值来自
  `Layout.referrer`（`src/embedding_page/page.rs:453-462` → `:219`），而所有 profile 的
  `browser` 段都没有 `referrer` 键（`profiles/safari-26-ios.json`，`Layout` 默认空串
  `src/embedding_page/page.rs:48-54`）——即无论页面怎么写，上报的 referrer 恒为空串。

### `set_cookies` — 可选；缺了不报错，但返回的 cookie 集会缺这些历史 cookie

- 唯一用途：`open()` 里逐条塞进**本次 solve 独占**的 cookie jar
  （`src/solver.rs:232-234`；jar 归属见模块注释 `src/solver.rs:2-4`、客户端装配
  `src/http/client.rs:108-116`）。
- 之后所有同域请求由 wreq 的 `cookie_provider` 自动附带（`src/http/client.rs:110-116`），
  库代码不再显式读写 jar，只在最后过滤一次（`src/session/challenge_page.rs:318`）。
- 因此「缺 `set_cookies`」的后果分两层：
  1. 运行期：jar 从空开始，后续请求少发这些 `Cookie`。库没有兜底、也不校验；CF 会不会
     因此拒绝，源码无法证明（工单要求的「不猜」范围内，只能说到这一步）。
  2. 返回值：`Clearance.cookies` 是 jar 的过滤视图，所以**调用方传进来的 `Set-Cookie`
     会回到返回值里**（若匹配 cleared URL）。缺了它，服务就无法声称「返回完整 cookie 集」。

### 小结论

| 字段 | 结构 | 实质必需? | 缺/错的后果 | 契约建议 |
| --- | --- | --- | --- | --- |
| `url` | 必需 | **必需** | cookie 落错域、form action 解析错、上报 URL 与 CF 记录不一致 | request 必填，原样 |
| `html` | 必需 | **必需** | parse 出 `None` → `Blocked`/`NotChallenged`；不可解析 → `Unsupported` | 必填，原样（不解压后重压、不 trim） |
| `status` | 必需 | 弱（仅非挑战页判定） | 挑战页分支无影响 | 必填，但只需如实 |
| `referrer_policy` | 可选 | 否 | 跨站 `Referer` 由 origin 降级/缺失，指纹略偏 | 有则给 |
| `set_cookies` | 可选 | 否（但决定返回值完整性） | jar 从空开始；返回 cookies 少历史项 | 建议必填（全部 `Set-Cookie`） |

---

## Q2 POST 触发、状态 429：代码路径有差异吗

**结论：没有差异。** 429 与 403 在整链上走的是同一段代码；差异只出现在「HTML 不是挑战页」
的兜底分支里。

证据：

1. `land()` 先 parse、后看 status（`src/session/widget.rs:150-158`）。parse 的入参只有
   `html` 与 `url`（`src/challenge/orchestrator.rs:52-90`），签名里没有 status。
2. 挑战页分支只多一句进度文案（`src/session/widget.rs:166-169`），随后
   `challenge_page::begin(...)`（`:170-176`），与状态码无关。
3. 请求方法也不参与：整链只用 HTML 里的信息重建请求
   （orchestrator/loader/iframe/POST 的地址都来自页面与程序），
   `FetchedPage` 根本没有 method/body 字段（`src/solver.rs:66-77`）。
4. `accept_clearance` 里的 429 判据说的是 **form 响应**的 status，与「触发挑战的 429」是
   两回事：带 `cf_clearance` 时任何 status 都算通过（含 429/404）
   （`src/session/challenge_page.rs:336-346`、`347-364`；回归测试
   `src/session/tests/challenge_page.rs:95-113` 明确列了 `TOO_MANY_REQUESTS`）。

真正有差异的地方（对契约有意义）：

- **只有 `clear_fetched` 能处理 POST 触发的挑战。** `clear()`（`src/solver.rs:123-126`）与
  `solve()`（`:137-142`）都从 `Start::Navigate` 起，而导航固定是 GET
  （`src/http/requests.rs:86-99`，`client.http.get`）。用 GET 去取一个「POST 才触发」的
  页面，拿不到挑战页，只会拿到源站对 GET 的答案。
- **429 但 body 不是挑战页**（应用自己的 429 / JSON / 空 body）→ `Error::Blocked{status:429}`
  （`src/session/widget.rs:151-153`）。这个变体的文档语义是「页面用错误状态挡住了导航」，
  对 from-response 端点来说更像「你给的不是挑战页」。
- `solve_turnstile` 拿到挑战页（不论 403/429）→ `Error::Challenged{status}`
  （`src/session/widget.rs:164`）。

---

## Q3 `Clearance.page` 是「clearance form 的响应」吗（关键问题）

**结论：是。** 它就是库自己发出的一次
`POST <form.action>`（`application/x-www-form-urlencoded`，跟随重定向）的**最终响应文档**。
但它**不是**「CF 重放调用方原始请求」——只有「原始请求是 GET，且 form action 恰好等于
原 URL」时两者才重合。

### 证据链（按执行顺序）

1. **表单来自 CF 返回的程序。** 第二个 POST（`Stage::Clearance`，报文标签
   `orchestrator-second-`，`src/session/channel.rs:53`、`59-67`）的响应被 base64 解码成
   VM 程序（`src/session/channel.rs:157-165`），再反汇编并 `Form::recover`
   （`src/session/challenge_page.rs:300-302`）。
2. **`Form::recover` 只认 CF 的 `setAttribute` 调用**：按程序顺序取 `action`、`method`、
   `enctype`，再按 `name`/`value` 配对出字段（`src/stage2/challenge_page.rs:442-520`；
   结构 `:434-440`）。即 **form action 的来源是 CF 那段 JS，而不是调用方的请求**。
3. **`action` 是表达式，需按当前 options/window 求值**，再 `page.join(...)` 解析成绝对 URL
   （`src/stage2/challenge_page.rs:522-546`）；这里的 `page` 是 `self.challenge.url`
   （`src/session/challenge_page.rs:303`）——**输入 `FetchedPage.url` 是 action 的基址**。
   同时强制 `method == post` 且 `enctype == application/x-www-form-urlencoded`，否则
   `Unsupported`（`src/stage2/challenge_page.rs:541-545`）。
4. **referer 取「挑战后恢复的页面地址」**：优先页面 inline option `cUPMDTk`
   （`ANSWERED`，`src/challenge/orchestrator.rs:31-33`、`72-76`），
   否则退回 `challenge.url`（`src/session/challenge_page.rs:310-314`）。
5. **提交**：`http::submit_form(client, referer, &form.action, &form.fields)`
   （`src/session/challenge_page.rs:315`）；实现是 urlencoded body + 补
   `content-length` / `origin` / `sec-fetch-site` / `referer`，走 profile 的 `Form` 头序
   （`src/http/requests.rs:185-210`）。
6. **跟随重定向**：客户端默认 `Policy::limited(5)`（`src/http/client.rs:115`），
   `submit_form` 没有覆盖它（对照 `encoded_post` 显式 `Policy::none()`，
   `src/http/requests.rs:151`），所以 `PageDocument::read` 拿到的是**重定向链终点**的文档
   （`src/http/requests.rs:71-82`、`199-210`）。`PageDocument` 只保留四处信息：
   `url`（最终地址）、`status`、`html`、`referrer_policy`（`src/http/requests.rs:51-57`）。
7. **判定与产出**：`ChallengePage::parse(&cleared.html, &cleared.url)?.is_some()` 判「还是挑战页」
   → `accept_clearance` 判通过/拒绝（`src/session/challenge_page.rs:317-323`、`347-364`），
   通过则 `Ok(Clearance { clearance, cookies, page: cleared })`（`:330-334`）。

### 为什么不能叫「CF 重放原始请求」

- 库根本没有原始请求：`FetchedPage` 只有 `url/status/html/referrer_policy/set_cookies`
  （`src/solver.rs:66-77`），没有 method、没有 body、没有请求头。想重放也重放不出来。
- 源站在 form action 上收到的是 **表单 POST**，body 是 form 的字段
  （`src/session/challenge_page.rs:315`、`src/http/requests.rs:191`）。GET 页面场景下 form
  action 通常就是原地址，于是「看起来像重放」，本仓库的实测也如此：
  `docs/usability-test-2026-11-30.md:120-131` 记录 cleared page 与「带 `cf_clearance` 重新
  GET」得到的 3,557 B SPA shell **逐字节相同**（该案例是 GET 触发的 managed challenge，
  见同文件 `:91-101`）。
- POST 触发（本服务要覆盖的 429 场景）下：源站收到的是同一地址上的表单 POST，
  **不是**调用方原始 POST 的 body。若该地址只接受特定 body，源站可能回 405/错误页；
  而 `accept_clearance` 只要有 `cf_clearance` 就算成功（`src/session/challenge_page.rs:360-361`），
  于是 `Clearance.page` 完全可能是「非 2xx 的源站错误页 / 等待室页面」。
  `accept_clearance` 的注释把这个情形写明了（`:336-346`，例子就是排队中的 429）。

---

## Q4 `Clearance` 缺什么，`cookies` 的过滤范围

结构：`src/session/widget.rs:38-48`

```rust
pub struct Clearance {
    pub clearance: String,            // cf_clearance 的值
    pub cookies: Vec<Cookie<'static>>,// 「浏览器会发给该页面的全部 cookie」
    pub page: PageDocument,           // { url, status, html, referrer_policy(pub(crate)) }
}
```

### 缺

1. **没有任何响应头。** `PageDocument` 只有 4 个字段，且 `referrer_policy` 是
   `pub(crate)`（`src/http/requests.rs:51-57`），对外不可见。`submit_form` 也不保留
   header map（`src/http/requests.rs:199-210`）——`cf-mitigated`、
   `server-timing`、`content-type`、原始 `Set-Cookie` 文本全部丢失。
2. **没有 form 的 `action`/`fields`**：只写进 sink 的 `clearance-form.json`
   （`src/session/challenge_page.rs:304-308`），不随 `Clearance` 返回。
3. **没有会话元信息**：实际耗时、POST 阶段、cookie 来源（哪些是调用方给的、哪些是 CF 新设的）
   都不在返回值里。
4. `cookies` 里 `cf_clearance` 是重复信息：`clearance` 就是从同一列表里按 `name` 挑出来的
   （`src/session/challenge_page.rs:319-322`），所以恒有 `clearance ∈ cookies`。

### `client.cookies(&cleared.url)` 的过滤范围

`cookies()` = `jar.matches(url)`（`src/http/client.rs:140-142`），规则即 RFC 6265 §5.4 的请求
选择（`vendor/wreq/src/cookie/store.rs:235-256`）：

- 只对 `http`/`https` 生效；
- **域**：host-only cookie 要求 host 完全相等；只有带 `Domain` 属性才做后缀匹配
  （`store.rs:242-248`、`265-280`）→ 父域 cookie 会发给子域；子域设的 host-only cookie
  不会发给父域或兄弟子域；
- **路径**前缀匹配（`store.rs:283-289`）；`Secure` 在 http 上不发；过期不发。

对着这个服务要回答的三个问题：

- **只给清盾 URL 的域？** 不是「只给它」，而是「以 `cleared.url` 为主体做 RFC 6265 选择」。
  最终 URL 若被重定向到别的域，返回的就是那个域的 cookie。
- **子域呢？** 只有 `Domain` 属性覆盖到才给。`cf_clearance` 通常是 host-only + `path=/`，
  所以只对精确 host 有效——这点必须写进契约（调用方换子域就用不上）。
- **跨域呢？** 一条都不给。`challenges.cloudflare.com`（widget iframe / loader 的源）下的
  cookie 绝不会出现在 `cookies` 里，因为域不匹配。

---

## Q5 `PageSource::Navigate` / `Html` / `Blank`

定义与文档：`src/solver.rs:45-61`；`solve_turnstile` 的分支：`src/solver.rs:93-121`。

| | `Navigate` | `Html { html, referrer_policy }` | `Blank` |
| --- | --- | --- | --- |
| 取页方式 | GET 导航（`src/http/requests.rs:86-99`） | 调用方给的 HTML | 常量空文档 `<!DOCTYPE html>…`（`src/solver.rs:83`） |
| 起始 status | 真实响应 status | **硬写成 `StatusCode::OK`**（`src/solver.rs:110`） | 同左 |
| 起始 cookie jar | 导航真实种下的 | **空**（`set_cookies: Vec::new()`，`:113`） | 空 |
| 导航计时 | 实测 | **伪造 300 ms**（`ESTIMATED_NAVIGATION_MS`，`:79-80`、`235-242`） | 伪造 300 ms |
| 撞到挑战页 | `Expect::Widget` → `Challenged{status}`（`src/session/widget.rs:164`） | 同左（会走同一 `land()`） | 不适用（空文档） |
| `widget: None` | 页面第一个 `.cf-turnstile` 容器 | 同左 | **`Config` 错误**（`src/solver.rs:99-103`） |
| loader 从哪来 | 页面 `<script src>`；没有 loader 且没给 `widget` → `Unsupported` | 同左 | 默认 `https://challenges.cloudflare.com/turnstile/v0/api.js`（`src/session/initial.rs:29`、`206-210`） |

### `widget: None` 的默认行为

容器选择在 `RenderedPage::render`（`src/embedding_page/page.rs:306-338`）：

- 遍历 `.cf-turnstile`，`widget.is_none_or(...)` 为真时取**第一个**（`:313-318`）；
- 没有任何容器时才要求 `widget`：`widget.with_context(|| "page has no .cf-turnstile container")`
  （`:320-322`）→ 该错误经 `classify` 落成 **`Unsupported`**（不是 `Config`）；
- 没有容器但给了 `widget` → `render_explicit(..., "body", params)`，即模拟页面脚本
  `turnstile.render(body, …)`（`:329`、`:342-360`）；
- 容器存在但 `sitekey` 不匹配任何容器时，同样落到 `render_explicit("body")`
  （`:313-329`）——「按 sitekey 选容器，选不到就自己渲染一个」。

`Blank` 与 `Html` 在这一点上唯一区别：`Blank` 没有 HTML 可提供容器，所以必须给 `widget`，
且 `solve_turnstile` 里就对 `Blank + widget: None` 提前报 `Config`（`src/solver.rs:99-103`）。

### `--action` / `--cdata` 何时必须给

- 容器上的 `data-action` / `data-cdata` 会被读进 `Params`（`src/embedding_page/page.rs:144-157`）；
  调用方给了 `Widget` 时，`Widget.action/cdata` **优先**，`None` 时保留容器值
  （`:331-335`：`params.action = widget.action.clone().or(params.action)`）。
- 两者最终进 `extraParams` 的 `action` / `cdata` 字段
  （`src/embedding_page/extra_params.rs:369`、`375`），由 CF 用它算进 token。
- 于是「必须给」的场合只有两种：
  1. `PageSource::Blank`（没有 HTML，没有容器可继承）；
  2. 页面的 widget 是 JS `turnstile.render(...)` 渲染的（HTML 里没有 `data-action`），
     而站点确实配置了 action —— 这时只能由调用方补。
- 给错/该给不给**不会**让库报错：它只是让 token 里的 action 与站点配置不一致，站点
  siteverify 时才发现。README 也用文字确认（`README.md:137-139`：「Set `action` and `cdata`
  to the values the site uses, or `None` when the site doesn't set them」）。

---

## Q6 `Error::classify` 的完整映射

`classify` 本体：`src/error.rs:55-72`，按**固定优先级**判定：

1. 错误本身就是 `Error` → **原样返回**（`:56-59`）。
2. 链上出现 `SinkFailed` → `Error::Sink`（`:60-62`）。
3. 沿 `error.chain()` **由外向内**取第一个命中：
   - `Refused { stage, .. }` → `Error::Rejected { stage }`（`:63-66`）；
   - `wreq::Error` **或** `io::Error` → `Error::Network`（`:67-69`）。
4. 都不命中 → `Error::Unsupported`（`:71`）。

（注意顺序：先 `Refused` 再 transport，所以「POST 非 2xx」被判成 `Rejected` 而不是
`Network`——虽然它也是 HTTP 错误。）

逐条表：

| 变体 | 触发条件（产生点） | 含义 | 可重试 |
| --- | --- | --- | --- |
| `Config` | profile 读取/解析失败（`src/browser.rs:150`、`168`）；`Blank` 未给 `widget`（`src/solver.rs:99-103`）；建 client 失败，即 proxy 非法或 CA 读不了（`src/solver.rs:206-211`） | 参数/环境不合法，网络尚未发生 | 否（改参数才有效） |
| `Network` | 链上任意 `wreq::Error`（连接/超时/HTTP2/重定向）或 `io::Error`（读 body 时截断等，见 `src/error.rs:48-53` 文档与 `:166-175` 测试） | 传输层失败 | **是** |
| `Blocked { status }` | 唯一产生点 `src/session/widget.rs:151-153`：起始文档 **不是**挑战页且 status 非 2xx | 「站点用错误页挡住了」 | 否（对 from-response 而言是输入不对） |
| `Challenged { status }` | 唯一产生点 `src/session/widget.rs:164`：解析出挑战页但期望是 widget（`Expect::Widget`，即 `solve_turnstile` / 带 widget 的 `send_first_payload`） | 该用 clear 而不是 solve | 是（换 `clear`/`clear_fetched`） |
| `NotChallenged` | 唯一产生点 `src/session/widget.rs:157`：期望挑战页（`Expect::ChallengePage`，即 `clear`/`clear_fetched`）但 parse 出 `None` 且 status 2xx | 没有挑战可解 | 否 |
| `Rejected { stage, error }` | 所有 `Refused::new` 处：POST 非 2xx（`src/session/channel.rs:151-156`）；`accept_clearance` 的三个 bail（`src/session/challenge_page.rs:352-357`、`361-362`）；探测阶段没完成（`src/session/widget.rs:400-403`）；交互阶段没完成（`:427-430`） | CF 拒绝了提交的答案 | **是**（`Rejected` 的文档就是「A new solve may succeed」） |
| `Sink` | `sink.save` 包装失败（`src/session/sink.rs:29-37`、`42-48`） | 服务的产物落盘失败，主动中止 | 否（是服务自身故障） |
| `Unsupported` | 兜底：挑战页 HTML 解析 `Err`、`Form::recover/resolve` 失败（新构建/非 urlencoded POST 表单）、页面无容器、页面无 loader（`src/session/initial.rs:210`）等一切未识别失败 | 新构建或不支持的结构 | 否 |

`Stage` 取值（`src/session/channel.rs:40-54`，`#[non_exhaustive]` 见 `:42`）：
`Initial` / `Probes` / `Interaction` / `Orchestrator` / `Clearance`。
`Error` 本身也是 `#[non_exhaustive]`（`src/error.rs:13`），服务端映射必须留 default 分支。

---

## 对 API 契约的含义

### from-response 端点（`POST /v1/clearance/from-response` 之类）的输入

**必需**：

| 字段 | 理由（行号见上） |
| --- | --- |
| `url` | form action 的 join 基址、cookie 存储域、上报给 CF 的 `url`；必须 = 调用方那次请求**最终**的地址（含 query、含 `__cf_chl_*`） |
| `html` | 整链唯一输入；必须是响应原始 body（不 trim、不二次编码） |
| `status` | 原样；挑战页分支不读，但非挑战页时要靠它区分 `Blocked` 与 `NotChallenged` |

**建议必填（否则无法承诺返回完整凭证）**：

| 字段 | 理由 |
| --- | --- |
| `set_cookies` | 全部 `Set-Cookie`（含重定向链上一路下来的）。它们既参与后续请求，也会回到 `Clearance.cookies` 里；缺了就少发 `Cookie`，返回集也不完整 |
| `referrer_policy` | 只在响应确实带该头时给。缺 = 浏览器默认（`strict-origin-when-cross-origin`）+ 页面 `<meta>`，只会让 loader/iframe 的 `Referer` 略有差异 |

**不能接受的输入**（库没有这些入口）：`method`、请求 `body`、任意请求头、调用方的 UA
（UA 与其它头由 profile 决定，`src/http/client.rs:104-116`）。

### 返回值能承诺什么

1. `clearance`：`cf_clearance` 的值，保证同时出现在 `cookies` 里
   （`src/session/challenge_page.rs:319-322`）。
2. `cookies`：以 cleared URL 为主体做完 RFC 6265 选择的完整列表（`:318`）——
   **同 host + 路径匹配 + 未过期**；子域只有在 `Domain` 属性覆盖时才出现；跨域一条不给。
3. `page`：`{ url, status, html }`（`referrer_policy` 对外不可见），其中
   - `url` 是 form POST **跟随重定向后**的最终地址；
   - `status`/`html` 是**源站对 clearance form 那次 POST** 的响应，**可能是 4xx/5xx**
     （排队 429 是文档化用例，`src/session/challenge_page.rs:336-346`）。

### 不能承诺（必须在契约里划掉）

1. **不能承诺「交回调用方原始请求的响应」。** 返回的是 clearance form POST 的响应；
   对 POST 触发 429 的场景，源站看到的是同地址上的**表单 POST**，原始 body 不重放
   （`src/solver.rs:66-77` 没有 method/body；`src/session/challenge_page.rs:315`）。
   正确表述：**「替调用方把 clearance form 交上去，交回源站随后的响应 + `cf_clearance`」**。
2. **不能返回响应头**（没有 header map，`src/http/requests.rs:51-57`），也不能返回原始
   `Set-Cookie` 文本、form 的 action/fields（只进 sink，`src/session/challenge_page.rs:304-308`）。
3. **不能承诺 `page.status` 是 2xx**，也不能承诺 `page.html` 是调用方想看的那份内容。
4. `clearance` 绑 IP + UA（`src/session/widget.rs:38-39` 的文档要求；实测
   `docs/usability-test-2026-11-30.md:120-131`）：服务必须把这次 solve 用的 profile/UA
   一起交回，否则 cookie 不可用。

### 错误码设计（`code` / `retryable`）

| 库错误 | 建议 `code` | `retryable` | 备注 |
| --- | --- | --- | --- |
| `Config` | `invalid_request` / `invalid_profile` | `false` | 4xx |
| `Blocked{status}` | `not_a_challenge_page`（带上 `upstream_status=status`） | `false` | ⚠️ 名字别叫 `blocked`：这个变体在这里的实质是「HTML 不像 CF 挑战页」。CF 改版导致 parse 出 `None` 也会落到这里（`src/challenge/orchestrator.rs:52-76`），与 `NotChallenged` 同因 |
| `NotChallenged` | `not_a_challenge_page` | `false` | 与上者合并，用 `upstream_status` 区分 |
| `Challenged{status}` | `challenge_page_not_cleared` / `wrong_endpoint` | `true` | from-response 端点不会出现（`Expect::ChallengePage`） |
| `Rejected{stage}` | `cloudflare_rejected` + `stage` | `true` | `stage=clearance` 时重试价值最低（答案被拒），仍可重试 |
| `Network` | `upstream_unreachable` | `true` | 服务内部可重试（带抖动）；实测约 1/3 的 `challenges.cloudflare.com` 连接会失败，见 `docs/usability-test-2026-11-30.md` |
| `Unsupported` | `unsupported_challenge` | `false` | 新构建/结构不支持；应作为「需要更新 profile/库」的可观测信号 |
| `Sink` | `internal_storage_error` | `false` | 服务自身故障 → 5xx，不该让调用方重试同一输入 |

---

## 附：本条工单对下游（04a/04b 契约票）的直接影响

1. from-response 端点的响应体必须能表达「成功 + 非 2xx 的源站页面」，不能用 HTTP 状态码
   直接映射源站 status。
2. `clearance` 与 `cookies` 是同源数据（`clearance ∈ cookies`），契约里别让它们互相矛盾。
3. `page` 只能给 `url`/`status`/`html` 三项；要响应头就得改库（`PageDocument` 目前不存），
   不要在契约里许愿。
4. 语义描述统一写成「提交 clearance form 后源站返回的响应」，不要写「重放原始请求」。
