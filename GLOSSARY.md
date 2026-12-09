# cfsolve

在没有浏览器的前提下解 Cloudflare 的两类盾：Turnstile 组件，与 challenge page。本仓库既是
解盾库，也是围绕它的服务与工具。

## Language

### 盾与被盾挡的东西

**turnstile widget**:
页面内嵌的人机验证组件，解出后得到 **turnstile token**。它跑在跨站 iframe 里，与所在页面的
登录态无关。
_Avoid_: 验证码、captcha、盾

**challenge page**:
Cloudflare 拦截请求后返回的中间页（"Just a moment…"），解出后得到 **clearance**。GET 触发时
通常是 403，表单 POST 触发时可以是 429。
_Avoid_: 五秒盾、interstitial、盾页

**turnstile token**:
**turnstile widget** 的答案，交给站点自己的后端换取后续状态。它本身不是 **clearance**，
也不带 `cf_clearance`。
_Avoid_: 盾 token、验证 token

**clearance**:
**challenge page** 的答案，即 `cf_clearance` cookie 的值。随后的请求必须用同一出口 IP 与同一
User-Agent 发出，否则 Cloudflare 可能再次挑战。
_Avoid_: cookie、通行证、clearance cookie

**proxy**:
一次 **solve** 发出全部请求所经的代理地址。同一 proxy 上的 solve 串行执行。
_Avoid_: 出口 IP（是 proxy 的效果，不是 proxy 本身）、代理池

**token 版盾 / cookie 版盾**:
调用方对本仓库两类目标的叫法：前者是站点自有表单加 **turnstile widget**，后者是 **challenge
page**。这两个词属于调用方的术语表，本仓库的 API 用 **turnstile token** 与 **clearance** 表达。
_Avoid_: 在 API 字段里写 shield

### 解一次盾的输入

**profile**:
本仓库模仿的一款具体浏览器（引擎、传输、页面行为、时序）。一份 profile 决定了一个固定的
**User-Agent**。
_Avoid_: fingerprint（仅指它的一部分）、UA 配置

**reference**:
一款 CF 构建下，探针输出名到探针的映射表；一份 **profile** 的 `answers.json` 是照某一份 reference
录的，reference 一换，旧的 answers 全部作废。上游每次「fix for new build」就是重录一份。
_Avoid_: 版本、构建号（那是 `cf_build`）、指纹（那是 profile 的一部分）

**fetched challenge page**:
调用方自己发出的请求撞上的 **challenge page**，连同它的 url、状态、HTML 与 `Set-Cookie`
一并交给本仓库。它携带的挑战有时效，过期后需重新抓取。
_Avoid_: HAR、抓包、页面快照

**clearance form**:
**challenge page** 完成后由挑战程序下发给客户端的表单；提交它才换成 **clearance**。字段名与值
都是每次挑战现生的，不能离线构造。
_Avoid_: 答案表单、第二发 POST

**cleared page**:
提交 **clearance form** 之后源站返回的那份响应（跟随重定向后的最终文档）。它的状态码与内容
不由本仓库保证。
_Avoid_: 源站响应、重放结果、`solution.page`

**solve**:
使用一份 **profile**、从一个出口 IP，把一次 **turnstile widget** 或一次 **challenge page**
解完的一次尝试。每次 solve 自带连接与 cookie，彼此不共享状态。
_Avoid_: 任务、job、请求
