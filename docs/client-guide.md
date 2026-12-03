# 调用 cfsolve-server

面向爬虫开发者。服务解决两件事：**turnstile widget → token**，**challenge page → `cf_clearance`**。
完整契约见 [`docs/api/API.md`](api/API.md)，这份只讲「怎么用对」。

## 三条铁律

先说这三条，因为违反任何一条拿到的凭证都是废的：

1. **`proxy` 必填，直连写 `"direct"`。** 服务不设默认代理，也不读环境里的代理。
   你随后的请求必须**从同一出口**发出——`cf_clearance` 绑 IP。
2. **后续请求的 `User-Agent` 必须逐字等于响应里的 `user_agent`。** 绑 UA。不要用你自己
   写死的 UA，哪怕版本号只差一位。
3. **解盾与后续请求用同一代理、同一 UA、同一 cookie jar。** 不要「服务解盾用代理 A、
   自己请求用代理 B」，也不要用每次换 IP 的网关——解出来的凭证对下一个请求无效。

token 版盾的 token 不绑 IP（站点的 siteverify 校验的是 token 本身），但**解它的过程**绑：
同一代理走完。

## 发现：先问服务能扮演谁

```sh
curl -s $SVC/ | jq .
```

```json
{
  "version": "0.2.0",
  "cfsolve_version": "0.2.0",
  "cf_build": "b9d4778be3d9",
  "profiles": [
    {"name": "chrome-158-windows", "user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) … Chrome/158.0.0.0 Safari/537.36", "platform": "windows"},
    {"name": "safari-26-ios",      "user_agent": "…iPhone…Version/26.6.3…Safari/604.1", "platform": "ios"},
    {"name": "chrome-149-linux",   "user_agent": "…X11; Linux x86_64…Chrome/152.0.0.0…", "platform": "linux"}
  ]
}
```

选 profile 的规则只有一条：**你随后的请求能用哪个 UA，就选哪个**。服务不做「哪个成功率高」
的智能选择。默认（省略 `profile`）是 `chrome-158-windows`。

`cf_build` 是服务最近一次见到的 Cloudflare 脚本构建号；它从 `null` 变成有值是正常的
（进程刚起还没解过）。`GET /metrics` 的 `upstream_build_info` 是同一个数。

## 公共参数

三个 POST 都收这几个：

| 字段 | 必需 | 说明 |
| --- | --- | --- |
| `proxy` | **是** | `http://user:pass@host:port`，scheme ∈ `http`/`https`/`socks5`/`socks5h`，端口必填。直连逐字 `"direct"` |
| `url` | **是** | 目标页的**最终**地址（跟完重定向、含 query） |
| `profile` | 否 | 名字，见上 |
| `max_timeout` | 否 | 毫秒，默认 60000，范围 35000–180000 |
| `debug` | 否 | `true` 时把这次解盾的调试产物落盘到服务端（要运维开了目录），**不会**放进响应 |

## 场景一：页面里有 turnstile 组件，要 token

```sh
curl -s $SVC/turnstile -H 'Content-Type: application/json' -d '{
  "url": "https://example.com/login",
  "page_source": "html",
  "html": "<!DOCTYPE html>…<div class=\"cf-turnstile\" data-sitekey=\"0x4AAA…\"></div>…",
  "proxy": "http://user:pass@residential:8080",
  "profile": "chrome-158-windows"
}'
```

```json
{"token": "0.DyB…794 字节…", "profile": "chrome-158-windows",
 "user_agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) …", "proxy_host": "http://residential:8080",
 "attempts": 1, "duration_ms": 12345, "queue_wait_ms": 0, "max_timeout_applied": 60000}
```

`page_source` 三种：

| 值 | 页面从哪来 | 什么时候用 |
| --- | --- | --- |
| `"html"` | 你传 `html`（响应原始 body） | **推荐**。你已经拿到页面了（登录后、或刚过完 cookie 盾），把它原样喂进去 |
| `"navigate"` | 服务自己 GET `url` | 页面无需登录、无 cookie 盾时省一步 |
| `"blank"` | 空白页 + 你给的 `sitekey` | 只有 sitekey 时（页面是 JS 渲染的组件、HTML 里没有 `data-sitekey`） |

`sitekey`/`action`/`cdata` 是三个顶层字段，直接传：

```sh
curl -s $SVC/turnstile -H 'Content-Type: application/json' -d '{
  "url": "https://example.com/login", "page_source": "blank",
  "sitekey": "0x4AAAAAAA…", "action": "login", "cdata": "eyJ1c2VyIjoiMTIzIn0",
  "proxy": "direct"}'
```

| `page_source` | `sitekey` | `action` / `cdata` 怎么定 |
| --- | --- | --- |
| `blank` | **必填** | 你给就用；不给就是空（空白页没有容器可继承） |
| `html` / `navigate` | **给了** | 用你传的 `action` / `cdata` |
| `html` / `navigate` | 没给 | 从页面**第一个** `.cf-turnstile` 容器的 `data-action` / `data-cdata` 读；你传的 `action` / `cdata` **被忽略** |

最后一条容易踩：**想覆盖容器上的值，必须同时给 `sitekey`**——服务用「有没有 `sitekey`」判断你是
要定位某个容器，还是让库挑第一个（`src/server/handlers.rs:191-208`）。

若组件是 `turnstile.render()` 画的（HTML 里没 `data-*`），`sitekey` 与 `action`/`cdata` **都必须给**，
否则 token 里的 action 与站点配置对不上，到 siteverify 时才失败。`cdata` 就是站点放进 `data-cdata`
的原始字符串，不用编码；action/cdata 与 token 绑定，给错了在站点那边失败，服务这边看不出来。

**token 有效期约 5 分钟、单次使用**，拿到就立刻交给站点后端。把响应里的 `user_agent` 记下来，
发后续请求用它。

## 场景二：GET 一个页面撞到 cookie 盾（403 + "Just a moment…")

```sh
curl -s $SVC/clearance -H 'Content-Type: application/json' -d '{
  "url": "https://www.example.com/",
  "proxy": "http://user:pass@residential:8080"
}'
```

```json
{"cf_clearance": "Cq__rPZ…438 字符…",
 "cookies": [{"name": "cf_clearance", "value": "…", "domain": null, "path": "/", "expires": 1796088000, "http_only": true, "secure": true}, …],
 "cookie_header": "__cf_bm=…; cf_clearance=…",
 "profile": "chrome-158-windows", "user_agent": "…", "proxy_host": "http://residential:8080",
 "attempts": 1, "duration_ms": 18750, …}
```

拿到后，**同一代理、同一 UA**，带上 cookie 访问受保护页：

```sh
curl -x "$PROXY" -A "$UA" -H "Cookie: $COOKIE_HEADER" https://www.example.com/   # → 200
```

- `cookie_header` 是现成的一行，直接塞 `Cookie:` 头。
- `cookies[]` 是结构化的，往自己的 jar 里写时注意 **`domain: null` 表示 host-only**，
  不要自己补父域。
- 默认不回页面（`include_response: true` 才回）。你本来就要自己再请求一次。
- **`include_response: true` 也会跟着 `not_a_challenge_page` 回来**：那页没有盾时，服务已经替你 GET 过了，
  `details.page.html` 就是源站页面（2xx 时直接当交付物用，省一次请求；非 2xx 时是源站的错误页，
  `details.upstream_status` 告诉你是哪个）。`/clearance/from-response` 上它是你传进去的 `html`
  （该端点默认开着，用 `include_response: false` 关掉），对你没有新信息。

**`/clearance` 不收 `html`**：它是「服务自己 GET 导航」，给 `url` 就行。手里已经有挑战页 HTML 的情况
——哪怕你的原始请求是 GET——用下一个端点 `/clearance/from-response`，它收 `html`：

| 你的情况 | 端点 |
| --- | --- |
| 只有 URL，让服务自己抓 + 解 | `POST /clearance`，传 `url` |
| 已经抓到了 403/429 的挑战页 | `POST /clearance/from-response`，传 `url` + `html` + `set_cookies`（+ `status`） |

**不要缓存 `cf_clearance` 跨任务复用**。抓包实证「有效但非最新」的 clearance 照样被再次挑战。

## 场景三：POST 撞到 cookie 盾（429 + `cf-mitigated: challenge`）

这是最常见也最容易被漏掉的：**表单 POST 也会被挑战，状态码是 429 不是 403**。
判断用响应头 `cf-mitigated: challenge`，**不要用状态码**——你现有的「429 = 限流，换代理重试」
逻辑会在这里死循环。

流程：你发 POST → 收到 429 挑战页 → 把那一页交给服务 → 服务替你把 clearance form 提交掉
→ **交回的就是源站对你那次 POST 的响应**。

```sh
# 你自己的请求（同一代理、同一 UA）
curl -x "$PROXY" -A "$UA" -b jar.txt -c jar.txt -D post.hdr -o chall.html \
  --data 'field=value&…' 'https://example.com/submit'          # → 429

# 把 429 页交给服务
jq -n --arg url 'https://example.com/submit' \
       --rawfile html chall.html \
       --arg proxy "$PROXY" \
       --argjson cookies "$(grep -i '^set-cookie:' post.hdr | sed 's/^[Ss]et-[Cc]ookie: //' | jq -R . | jq -s .)" \
  '{url:$url, html:$html, status:429, set_cookies:$cookies, proxy:$proxy, profile:"chrome-158-windows"}' \
| curl -s $SVC/clearance/from-response -H 'Content-Type: application/json' -d @-
```

```json
{"cf_clearance": "…", "cookies": […], "cookie_header": "…",
 "page": {"url": "https://example.com/submit", "status": 200, "html": "<!DOCTYPE html>…源站对那次 POST 的响应…"},
 "profile": "chrome-158-windows", "user_agent": "…", …}
```

四条规则：

- **GET 触发的挑战页也能喂进来**：`status` 给 403（默认就是 403，可以省）。端点名叫 `from-response`
  而不是 `from-429`，它不在乎你是用什么动词撞到的。
- **`set_cookies` 必填**——那次导航收到的全部 `Set-Cookie` **原样**（含重定向链上的）。
  这是功能性的：少了它服务提交 form 时 jar 是空的，Cloudflare 回 400。实测确定性的。
  没种任何 cookie 就传 `[]`，但键必须出现。
- **`page.status` 可能不是 200。** 它是源站对 clearance form 那次 POST 的响应；有
  `cf_clearance` 就算通过。把 `page.html` 当交付物解析（真实站上它含站点签发的跳转），
  但不要假设一定是 200。
- **这一页一次性、有时效。** 任何失败（包括超时）都**不要重发同一页**，重新发你的原始 POST
  拿新的 429。错误响应里 `retry_with` 会告诉你：`"refetch_input"` = 重新拿输入，
  `"same_request"` = 原样重发，`"none"` = 别重试。

### 真实例子：Thai Lion Air 的两层盾

一个 POST 同时撞两层——站点自己的 turnstile 表单 + Cloudflare managed challenge。
用服务走完的完整链（2026-11-30 实测，2/2 通过）：

| 步 | 动作 | 服务调用 |
| --- | --- | --- |
| 1 | `GET /flightrr_api/api/Get/ShieldToken`（签名）→ `redirectUrl` | — |
| 2 | `redirectUrl` 的 GET 是 403 cookie 盾 | **`POST /clearance`** on `redirectUrl` → `cf_clearance` + 表单页 |
| 3 | 表单页里有 `.cf-turnstile` 容器 | **`POST /turnstile`**（`page_source=html`，html = 第 2 步的 `page.html`）→ token |
| 4 | 带 token POST 表单（带第 2 步的 cookie） | — → **429 + `cf-mitigated: challenge`** |
| 5 | 第二层 cookie 盾 | **`POST /clearance/from-response`**（`set_cookies` = 第 2 步的 cookies + 第 4 步响应的 Set-Cookie） |
| 6 | `page.html` 里 `window.location.replace("…?verify=…")` | 解析出 `verify`，交给业务接口 |

第 2 步拿到的 cookie 在第 5 步必须一起传——少了就是上面的 400。

## 错误怎么处理

错误一律 `{"error": {"code": …, "message": …, "retryable": …, "details": {...}}}`，
HTTP 状态码与 `code` 对应。**按 `details.retry_with` 分流**，不要只看 HTTP 5xx：

| `retry_with` | 含义 | 动作 |
| --- | --- | --- |
| `"same_request"` | 原样重发可能成功（连接抖动、CF 拒了答案、排队满/超时） | 退避后重发；服务内部已重试过一次 |
| `"refetch_input"` | 输入已失效（from-response 的 429 页是一次性的） | **重新发你的原始请求**拿新输入 |
| `"none"` | 请求本身有错或能力边界 | 改请求，或报运维 |

常见 `code`：

| code | HTTP | 你该做什么 |
| --- | --- | --- |
| `proxy_required` / `invalid_proxy` | 400 | `proxy` 缺了或格式不对。**wreq 对不认识的 scheme 会静默直连**，所以服务自己拒绝——修字符串 |
| `unknown_profile` | 400 | `details.available_profiles` 里有可用的 |
| `challenge_page_not_cleared` | 422 | 你调的是 `/turnstile` 但那页是 cookie 盾。换 `/clearance` 或 `/clearance/from-response` |
| `not_a_challenge_page` | 422 | 你给的 HTML 不是 CF 挑战页。`details.upstream_status` 露馅：若是 5xx，可能是你的代理 IP 被源站挡了 |
| `upstream_unreachable` | 502 | 连接抖动（实测约 1/3 的连接会这样）或代理坏了。重发；连续失败换代理 |
| `cloudflare_rejected` | 502 | CF 拒了答案。重发一次；`details.stage == "clearance"` 时换 profile 或代理 |
| `clearance_submit_unknown` | 502 | **绝不重发**。clearance form 可能已到源站，重发会重复提交。当作失败，或自己探一下源站现状 |
| `solve_timeout` | 504 | 重发。若常发生，加 `max_timeout` |
| `queue_full` / `queue_timeout` | 429 / 503 | 服务忙。按 `Retry-After` 退避，或换代理（不同代理不互相排队） |
| `unsupported_challenge` | 501 | **CF 换了构建**，不是你的问题。别重发别换代理，报运维 |

注意本服务的 **429 永远是 `queue_full`**，不带 `cf-mitigated` 头——别把它和目标站的 429 挑战混了。

## 重试的边界

服务内部只重试一次，且**只对提交 clearance form 之前**的失败——过了那一步，任何失败都报
`clearance_submit_unknown`，因为重发可能让源站收到两次 POST。你这边同理：

- `/turnstile`、`/clearance`：`retryable: true` 的错误可以原样重发。
- `/clearance/from-response`：**永远不要原样重发**，重新拿 429 页。

## Python 接入示例

替换 `shield_bypass.py` 里 tokenfive + hl98 那条路所需的最小代码：

```python
import re, time, requests

SVC = "http://cfsolve:8080"

class CfSolve:
    def __init__(self, proxy: str, profile: str = "chrome-158-windows"):
        self.proxy, self.profile = proxy, profile

    def _post(self, path: str, **body):
        body.setdefault("proxy", self.proxy)
        body.setdefault("profile", self.profile)
        r = requests.post(f"{SVC}{path}", json=body, timeout=200)
        out = r.json()
        if "error" in out:
            e = out["error"]
            retry_with = e.get("details", {}).get("retry_with", "none")
            raise SolveError(e["code"], retry_with, e["message"])
        return out

    def turnstile(self, url: str, html: str | None, sitekey: str | None = None) -> tuple[str, str]:
        """→ (token, user_agent). 后续请求必须用这个 user_agent."""
        body = {"url": url, "page_source": "html" if html else "blank", "html": html, "sitekey": sitekey}
        out = self._post("/turnstile", **body)
        return out["token"], out["user_agent"]

    def clearance(self, url: str) -> dict:
        """GET 触发的 cookie 盾 → {cf_clearance, cookie_header, cookies, user_agent, page?}"""
        return self._post("/clearance", url=url)

    def from_response(self, url: str, status: int, html: str, set_cookies: list[str]) -> dict:
        """POST 触发的 cookie 盾（429）。set_cookies 是那次响应的全部 Set-Cookie 原样。
        返回的 page.html 是源站对那次 POST 的响应。"""
        return self._post("/clearance/from-response", url=url, status=status, html=html,
                          set_cookies=set_cookies)

class SolveError(Exception):
    def __init__(self, code: str, retry_with: str, message: str):
        super().__init__(f"{code}: {message}")
        self.code, self.retry_with = code, retry_with


def solve_two_layer_shield(session: requests.Session, proxy: str) -> str:
    """Thai Lion Air 的两层盾，返回 verify token。全程同一代理、同一 UA。"""
    cf = CfSolve(proxy)
    # 1. 拿 redirectUrl（调用方自己的签名逻辑，略）
    redirect = get_shield_redirect(session)
    # 2. 第一层：cookie 盾 → cf_clearance + 表单页
    first = cf.clearance(redirect)
    session.headers["User-Agent"] = first["user_agent"]            # 铁律 2
    session.cookies.update({c["name"]: c["value"] for c in first["cookies"]})
    form_html = first["page"]["html"]
    d, rvt = parse_turnstile_form(form_html)                       # 现有函数
    # 3. 第二层的 turnstile
    token, ua = cf.turnstile(redirect, form_html)
    # 4. 发表单 → 期望 429
    r = session.post(redirect, data={"d": d, "localhost": "false",
                                     "cf-turnstile-response": token, "__RequestVerificationToken": rvt},
                     allow_redirects=False)
    if not (r.status_code == 429 and r.headers.get("cf-mitigated") == "challenge"):
        return extract_verify(r)                                   # 没撞第二层，直接成功
    # 5. 第二层的 cookie 盾：把 429 页 + cookie 交给服务。
    #    set_cookies 要那次导航收到的 Set-Cookie **原样**：第 2 步的（从服务响应还原）
    #    加第 4 步的。curl_cffi 的 r.headers 保留原始 Set-Cookie 行；requests 会吃进 jar。
    set_cookies = [f"{c['name']}={c['value']}; path={c['path'] or '/'}"
                   + (f"; domain={c['domain']}" if c.get('domain') else "")
                   + ("; secure" if c.get('secure') else "")
                   + ("; httponly" if c.get('http_only') else "")
                   for c in first["cookies"]]
    set_cookies += list(r.headers.get_list("set-cookie")) \
        if hasattr(r.headers, "get_list") else [f"{c.name}={c.value}" for c in session.cookies]
    second = cf.from_response(redirect, 429, r.text, set_cookies)
    session.cookies.update({c["name"]: c["value"] for c in second["cookies"]})
    return extract_verify_from_html(second["page"]["html"])       # window.location.replace(...?verify=)
```

`set_cookies` 从 `requests` 的 jar 还原有点别扭——`requests` 不保留原始 `Set-Cookie` 行。
调用方现在用的 `curl_cffi` 会保留（`r.headers.get_list("set-cookie")`），优先用那个；
只有 `requests` 才需要从 jar 拼（够用，服务只要 name/value/domain/path）。

## 性能预期

| 场景 | 耗时 | 内存 |
| --- | --- | --- |
| turnstile（blank / html） | 8–15 s | ~200 MiB |
| challenge page（clearance / from-response） | 15–25 s | ~250 MiB |
| 两层链（上面那个例子） | 50–70 s，三次调用 | — |

单副本 4 并发约 **每分钟 20 次**。排队时响应头有 `X-Queue-Wait-Ms`；同一代理的请求会串行，
要并发就分散到多个代理。

## 调试

请求带 `"debug": true`，服务端把这次解盾的全部中间产物（~8 MB，41 个文件：挑战页、反混淆后的
脚本、payload、clearance form）落到它的 `DEBUG_ARTIFACTS_DIR/<request_id>/`。找运维要。
`X-Request-Id` 透传：你传一个，日志与响应头里就是它，方便对两边日志。

响应里没有你要的东西？看 `docs/api/API.md` 对应端点的「成功响应」表；错误码全集在它的 §10。
