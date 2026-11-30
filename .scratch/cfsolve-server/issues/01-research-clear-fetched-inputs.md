# 传入挑战页整链跑完，cfsolve 到底要求哪些输入、又保证返回什么？

Type: research
Status: resolved
Blocked by:

## Question

服务要提供「调用方已抓到挑战页 → 服务跑完整条链 → 交回源站响应」这个端点，契约字段必须
照着库的真实要求与真实保证来写。读本仓库源码回答：

1. `FetchedPage` 的五个字段（`url` / `status` / `html` / `referrer_policy` / `set_cookies`）
   各自是否必需？缺 `set_cookies`、缺 `referrer_policy` 分别会怎样（看 `src/solver.rs`
   的 `open()` 与 `src/session/`）？`status` 参与判断吗？
2. 挑战由 **POST** 触发、页面状态是 **429** 而非 403 时，代码路径有差异吗？
   （`accept_clearance`、`ChallengePage::parse(...).is_some()` 的判定）
3. `Clearance.page` 是不是「clearance form 的响应」？读 `src/session/challenge_page.rs`
   的 `Form::recover` / `Form::resolve` / `http::submit_form` 与 `accept_clearance`，
   说清 form 的 action 从哪来、referer 用的是什么、响应是不是 CF 对原始请求的重放。
4. `Clearance` 缺什么？`cookies` 的过滤范围是什么（`client.cookies(&cleared.url)` 只给
   清盾 URL 的域？子域呢？跨域呢？）？有没有 `Set-Cookie` 全集、有没有响应头？
5. `turnstile.solve` 一侧：`PageSource::Navigate` / `Html` / `Blank` 三者的等价能力与限制，
   `widget: None` 的默认行为，`--action` / `--cdata` 什么时候必须给。
6. `Error::classify` 的映射规则，逐条列出（用来设计服务的 error `code` 与 `retryable`）。

## Context

- `src/solver.rs`（`Options` / `Turnstile` / `FetchedPage` / `PageSource` / `clear_fetched` / `open`）
- `src/session/challenge_page.rs`（整链、`Form::recover/resolve`、`submit_form`、`accept_clearance`）
- `src/error.rs`（`Error` 变体与 `classify`）
- `src/stage2/`（返回程序的解析：`setAttribute` 的 action/method/fields）
- 交叉参考：`~/work/anyget-crawler-sl/docs/抓包/20261130-SL-两次五秒盾.md` 的 #162 一节

## Answer

结论：[研究笔记](../research/01-clear-fetched-inputs.md)（`research/01-clear-fetched-inputs.md`）逐条回答并附 `文件:行号` 证据，要点如下。

- **输入**：`url` 与 `html` 实质必需（`url` 同时是 clearance form action 的 join 基址、cookie
  存储域和上报给 CF 的页面地址，`src/solver.rs:232-248`）；`status` 只在「HTML 不是挑战页」时
  参与判定（`src/session/widget.rs:150-158`）；`referrer_policy` 可缺（缺 = 浏览器默认策略
  `strict-origin-when-cross-origin`，只影响 loader/iframe 的 `Referer` 头）；`set_cookies` 可缺，
  缺了不报错，但后续请求少发 `Cookie`、返回的 cookie 集也不含这些历史项。
- **POST + 429**：与 403 没有任何代码路径差异 —— `ChallengePage::parse` 只吃 `html`/`url`，
  挑战页分支不读 status；但只有 `clear_fetched` 能覆盖 POST 触发的挑战（`clear`/`solve` 固定 GET
  导航）。若 429 的 body 不是挑战页 → `Error::Blocked{429}`（在本场景里应读作「不是挑战页」）。
- **`Clearance.page` 的性质**：是**库自己发出的一次 `POST <form.action>`（跟随重定向）的最终
  响应**，即 clearance form 的响应；**不是**调用方原始请求的重放 —— `FetchedPage` 根本没有
  method/body，源站收到的是表单字段而非原始 body。form 的 `action`/`method`/`enctype`/字段来自
  CF 第二个 POST 返回的程序（`Form::recover`，`src/stage2/challenge_page.rs:442-520`），`action`
  以 `FetchedPage.url` 为基址解析，`referer` 用页面 `cUPMDTk`（挑战后恢复地址）否则挑战页 URL。
- **返回值缺口**：`Clearance` 没有响应头（`PageDocument` 只存 `url/status/html/referrer_policy`，
  后者还是 `pub(crate)`）、没有 form 的 action/fields；`cookies` 是 `jar.matches(cleared.url)` 的
  RFC 6265 视图 —— 同 host + 路径匹配 + 未过期，子域只有 `Domain` 属性覆盖时才有，跨域一条不给。
  `cf_clearance` 必有且恒在 `cookies` 里；`page.status` 可能是 4xx/5xx 仍算成功。
- **错误码**：`classify` 的优先级是 `Error` 直传 → `Sink` → 链上第一个 `Refused`→`Rejected{stage}`
  或 `wreq::Error`/`io::Error`→`Network` → 兜底 `Unsupported`；`Config`/`Challenged`/`NotChallenged`
  /`Blocked` 只在固定几处直接构造（`src/error.rs:55-72`）。可重试：`Network`、`Rejected`、
  `Challenged`；不可重试：`Config`、`Blocked`、`NotChallenged`、`Sink`、`Unsupported`。

对契约影响最大的一条：from-response 端点不能承诺「交回调用方原始 POST 的响应」，只能承诺
「提交 clearance form 后源站的响应 + `cf_clearance`」，且该响应的 status 允许非 2xx。

<!-- 解决后追加 -->
