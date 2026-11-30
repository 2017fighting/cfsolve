# 验收 harness（二）：对真实 SL 跑完整链路并标注四分类

Type: task
Status: ready-for-human
Blocked by: 03, 06a, 09

## Question

拿着 06a 写好的 harness，对真实 `shield.lionairthai.com` 跑一遍完整链路，并对每一步的结果做
**人工判断**。这是本图的最终验收：服务能替调用方过 token 版盾 + 429 触发的 cookie 版盾。

为什么是人：链路依赖**住宅代理**（SL 注明「机房 IP 即使解出 token 也会被 Cloudflare 判低分拒掉」，
`shield_bypass.py` 的 `_solve_shield_with_captcha` 注释），agent 没有可用代理；且四分类
（服务 bug / profile 过期 / 代理 IP 被风控 / CF 换了构建）需要人看产物。

前置：03 已 resolved（有与调用方 UA 匹配的 profile），06a 已 resolved（harness 与 canary 可运行），
09 已 resolved（`unsupported_challenge` 的子类区分与重试门槛修正到位——否则 06b 的四分类会把
06a 碰到的那个 1/5 概率失败错归成「profile 过期」）。

**已知的两个坑（06a 踩过，别重踩）**：

- `harness curve` 用 `proxy: "direct"` 会让服务把同键请求串行化，测出来的全是
dummy `queue_timeout`。并发压测**必须**给每个并发槽一个不同的本地 CONNECT 透传代理
  （或不同的代理 URL）。
- 06a 的 chain 四条都是 `page.status=200` 但**无 `?verify=`**，因为它的原始请求是 GET。
  要测「CF 是否重放原始 **POST**」必须用 `shield.lionairthai.com/shield/verify` 的**真 429 页**
  （现抓，`md`/`mdrd` 绑 `cITimeS`，不能缓存），并且 harness 的 mock 要对得上那个域的 `cUPMDTk`。
  如果 harness 现在只能跑 GET 场景，就在 06b 里先扩展它——那是本票的一部分。

要做的事：

1. 用**一个住宅代理**跑 `harness chain`，从头到尾不换出口 IP（cf_clearance 与 Turnstile siteverify 都绑 IP）。
2. 每一步留档：状态码、耗时、`cf-mitigated` 头、`page.url` / `page.status` / `page.html` 片段。
3. 若第 5 步拿到 clearance 且 `page.html` 含 `?verify=`：记录「CF 边缘重放原始 POST 在 cfsolve 的
   `submit_form` 下成立」——这是对 01 结论的实测补充，回填到 `research/01` 的「不能承诺」一节。
4. 若拿到 clearance 但 `page` 不是源站成功页：记录「能力边界」，回填 04a 的 `page` 字段说明。
5. 若第 4 步没有触发 429（例如带着新鲜 clearance 的 POST 直接过了）：记录下来——这说明
   「先在同一出口上过 managed challenge 再发 POST」也行，与抓包里「有效但非最新的 clearance 没躲过」不矛盾。
6. 跑 `harness canary`，把 widget 与 challenge 两条的结果作为 07 告警阈值的基线。

## Answer

<!-- 解决后追加：每一步的实际结果、四分类结论、回填了哪些票 -->
