# 06b：真实两层链的实测（住宅代理）

2026-11-30，出口经 decodo（`country-cn`，落地 IP `27.99.x.x`，HKG colo），
服务 `cfsolve-server`（`DEFAULT_PROFILE=chrome-158-windows`，`MAX_CONCURRENCY=4`，`DEBUG_ARTIFACTS_DIR` 开启）。

## 结论

**整链成立，CF 确实把原始 POST 重放给源站。** `page.status=200`、6,602 / 6,616 字节、
HTML 里含 `verify=<20+ 字符>`，标题是站点自己的 `Verifying your request… | ThaiLionair`。
这正是抓包 #162 的形状，**复现 2/2**（第三发因代理抖动没走到第 5 步）。

## 链路与实测

| 步 | 动作 | 结果 | 抓包对照 |
| --- | --- | --- | --- |
| 1 | `GET search…/Get/ShieldToken`（签名头） | 200，`d=ti8sQtUe…` | #133 |
| 2 | `POST /clearance` on `shield/verify?d=…` | 17–21 s，`cf_clearance` 438 字符 + 8,051–8,071 字节表单页（`.cf-turnstile`、`d`、`RVT` 155 字符） | #136 |
| 3 | `POST /turnstile`（`page_source=html` = 表单页） | 13–19 s，token **773 字节** | #142–147 |
| 4 | 带 token 发表单（带 cf_clearance） | **429 + `cf-mitigated: challenge`**，8,915–8,921 字节 | #148 **完全一致** |
| 5 | `POST /clearance/from-response` | 21 s，新 `cf_clearance` 438 字符，`page.status=200` + `verify=` | #162 **一致** |

第 2 步同时就是**盾 A**（第一层 cookie 盾）：不带 clearance 时 `shield/verify` 的 GET 是
403 + 7,273 字节、无 `.cf-turnstile`。抓包 #136 是 200，因为当时有旧 clearance。

## 两个决定成败的细节

### 1. `set_cookies` 必须给（本条的决定性证据）

`from-response` 的 `set_cookies` 传空数组时，cfsolve 的 jar 从空开始，提交 clearance form 时
**不带第一层的 `cf_clearance` / `__cf_bm` / antiforgery**，CF 回 **400、0 字节**——两次都是，
确定性。把 `/clearance` 返回的 `cookies`（name/value/path/domain/secure/http_only）转成
`Set-Cookie` 行一并传入后，同一构造拿到 200。

这实证了 04a 把 `set_cookies` 定为**必填**（缺 → `400 missing_set_cookies`）而不是「建议」。
契约那条注释（「宁可拒绝也不静默跑一条 11 s + 250 MiB 可能白跑的链」）是对的。

### 2. clearance form 的 action 要剥掉 `__cf_chl*_tk`（浏览器行为）

修复前 cfsolve 解析出的 action 是
`…/shield/verify?d=…&__cf_chl_f_tk=crUgwjYk…`，而抓包文档写明浏览器用 `history.replaceState`
把它抹掉后 #162 的 query「与 148 完全一致，只有 d」。已在
`src/stage2/challenge_page.rs` 的 `Form::resolve` 里剥掉（`without_challenge_token`）。

**诚实边界**：这个剥离**没有被单独证实为必要**——空 jar 那两次的 400 在剥离前后都一样，
而有 cookie 的成功只跑过剥离后的版本。保留它是因为它更忠实于浏览器行为（有单元测试覆盖三种形态）。
要单独验证得重建一次不打补丁的版本做 A/B。

## 没验的那一步

`verify` token 是否被 `AuthFlights` 接受（要带加密 body 与 `x-hash` 签名）没有验。
链路交付到「站点签发了 verify」为止；再往下是调用方的活。

## 复现

`/tmp/sl06b.sh`（未入库：内含代理占位与调用细节）。代理连接会间歇 `CONNECT aborted`，
脚本对每个代理请求重试 5 次；整链失败时重跑一次即可。

## 顺带验证到的

- `debug: true` + `DEBUG_ARTIFACTS_DIR` 在真实链上工作（41 个产物，含 `clearance-form.json`、
  `stage2.json`、`response.decoded.txt` 1.6 MB），环形保留按完成时间生效。
- 错误契约在真实失败上表现正确：代理抖动时 `upstream_unreachable` + `retry_with: refetch_input`，
  且服务内部**没有**重试（`attempts: 2` 是 `from-response` 自己的两跳，不是重发）。
