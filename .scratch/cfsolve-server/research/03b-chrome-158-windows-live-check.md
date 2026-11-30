# 03b — `chrome-158-windows` 对当前 CF 构建的实测（直连，agent 代跑）

- 票：[`issues/03-task-port-chrome-profile.md`](../issues/03-task-port-chrome-profile.md) 人工段第 5–7 点
- 性质：go/no-go 判定的实测依据。一次快照，CF 换构建或 profile 过期后需重跑
- 结论先行：**GO**。三条链全部通过，本次 9 次运行 0 次失败，连 11-30 文档里那个 1/3 的
  `unexpected EOF` 都没碰到

## 环境

| 项 | 值 |
| --- | --- |
| 日期 | 2026-11-30 11:56–12:01 CST（03:56–04:01 UTC） |
| 二进制 | `/root/clone/cfsolve/target/release/challenge`，mtime **2026-11-27 14:15**，24,043,848 B |
| 二进制对应 commit | `/root/clone/cfsolve` 当时 HEAD `6739e16`（二进制本身编于 11-27，早于该 commit；代码自 `3d2f67e fix for new build` 起未动求解路径，且 **profile 是运行时读文件**，二进制不含 profile） |
| 工作树 | `/root/wt/cfsolve/cfsolve-server`，分支 `cfsolve-server`，HEAD `732671f` |
| 出口 IP | `85.149.218.212`（`api.ipify.org` 与 `cloudflare.com/cdn-cgi/trace` 一致），colo **NRT**，loc JP |
| 代理 | 无。环境里无 `*_PROXY`；未传 `--proxy`。用户本地透明代理在路径上，出口即上面这个 |
| CF `api.js` build | **`b9d4778be3d9`**（三条链、每次运行都一致，与 11-30 早上 safari 实测相同 ⇒ **CF 未换构建**） |
| 构建/运行方式 | 只跑既有 release 二进制。**未** `cargo build` / `cargo run`（另一个 agent 占着 `/root/clone/cfsolve/target`） |
| 每次运行 | 全新 `mktemp -d`；跑完 `du -sh`；所有目录与 stdout 文件在写本文前已删除 |

被测 profile：

| profile | UA | `transport.profile` | `challenge_page_answers` |
| --- | --- | --- | --- |
| `chrome-158-windows.json` | `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36` | `chrome_149` | 无此键 → 回落 `answers`（`chrome-158-windows/answers.json`） |
| `chrome-149-linux.json`（备选） | `Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36` | `chrome_149` | 指向 `chrome-149-linux/answers.json` |
| `safari-26-ios.json`（对照） | `Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6.3 Mobile/15E148 Safari/604.1` | `safari_ios_26.2` | 自带 `challenge-page-answers.json` |

## 结果表

每条链的命令即工单人工段第 5–7 点的原样（`cargo run --release -- bin challenge --` 换成直接跑二进制）。
sitekey 每次从页面现取：`curl -s https://debug.challenges.cloudflare.com/ | grep -o -E '0x4[A-Za-z0-9_-]{20,}' | sort -u`。

### 链 1 — widget（token 路径），`chrome-158-windows`

```
challenge --page 'https://debug.challenges.cloudflare.com/' "$D" --solve --blank-page \
  --sitekey '<page sitekey>' --fingerprint profiles/chrome-158-windows.json
```

| 运行 | exit | wall | MaxRSS | 结果 | 产物 |
| --- | --- | --- | --- | --- | --- |
| r1 | 0 | 12.11 s | 198,592 kB | token **794** 字节，`1.` 开头，stdout 仅此一行 | 6.4 MB，24 文件 |
| r2 | 0 | 10.66 s | 197,748 kB | token **794** 字节 | 6.4 MB，24 文件 |
| r3 | 0 | 13.03 s | 199,804 kB | token **794** 字节 | 7.0 MB，31 文件 |

3/3。r1、r2 走「第二响应 complete」直达；r3 走了 `interaction required; checkbox and proof worker returned`
→ 第三响应 complete，同样拿到 token。46-field payload，38–39 个 probe **全部有 native collector**，
25 个 embedding-page 参数合入、0 个未设。token 全文未记录。

### 链 2 — challenge page（`cf_clearance` 路径），`chrome-158-windows` ← **本票关键**

```
challenge --page 'https://www.lionairthai.com/' "$D" --solve --fingerprint profiles/chrome-158-windows.json
```

| 运行 | exit | wall | MaxRSS | 结果 | 产物 |
| --- | --- | --- | --- | --- | --- |
| r1 | 0 | 13.47 s | 247,828 kB | `cf_clearance=` + **438** 字符值（整行 451） | 7.8 MB，41 文件 |
| r2 | 0 | 16.84 s | 238,704 kB | `cf_clearance=` + **438** 字符值 | 8.0 MB，41 文件 |
| r3 | 0 | 16.18 s | 233,140 kB | `cf_clearance=` + **438** 字符值 | 7.9 MB，41 文件 |

3/3，三枚 clearance 两两不同。流程：首页 403 challenge → orchestrator 650 KB 反混淆 → POST 200 →
embedding page 渲染 widget（sitekey `0x4AAAAAAADnPIDROrmt1Wwj`）→ 49-field payload → POST 200 →
38–40 个 probe 全 native → POST 200 → `Second response: complete` → 提交 **clearance form** POST 200 →
`Cleared the challenge: …?__cf_chl_f_tk=… answered HTTP 200 OK with the page (3557 bytes)`。
没有走 interaction 分支，也没有任何 `Unsupported`。

**注意**：`Orchestrator` 阶段对 `chrome_149` transport + UA 158 的错位**没有被 CF 拒**——工单里怀疑的
那条（「`Orchestrator` → TLS 指纹/请求头被拒」）没有发生。

### 链 2 的 cookie 交叉验证

UA 取自 `profiles/chrome-158-windows.json` 的 `transport.headers.User-Agent`，逐字。curl 不走代理，
与 solve 同一出口。

| 运行 | 请求 | 状态码 | 字节 | 备注 |
| --- | --- | --- | --- | --- |
| r1 | `cf_clearance` + profile UA | **200** | 3,557 | `<title>Thai Lion Air \| Flight Search</title>`；再请求一次仍 200/3,557 |
| r1 | 无 cookie + profile UA | 403 | 5,591 | `cf-mitigated: challenge` |
| r1 | `cf_clearance` + **curl 默认 UA** | 403 | 5,377 | `cf-mitigated: challenge` ⇒ 印证 clearance 绑 UA |
| r2 | `cf_clearance` + profile UA | **200** | 3,557 | |
| r2 | 无 cookie + profile UA | 403 | 5,591 | `cf-mitigated: challenge` |
| r3 | `cf_clearance` + profile UA | **200** | 3,557 | |
| r3 | 无 cookie + profile UA | 403 | 5,591 | `cf-mitigated: challenge` |

r1 的 curl GET 与工具保存的 `cleared.html` 同为 3,557 B，`diff` 只差第 57 行：CF 注入的
`/cdn-cgi/challenge-platform/scripts/jsd/main.js` 探测脚本里的 ray ID 与 `t:'MTc5…'` 时间戳，这是每次响应
都变的，正文一致。即 clearance 解锁的是真实 SPA shell，不是又一页 challenge。

### 链 3 — 备选 `chrome-149-linux`，widget

| 运行 | exit | wall | MaxRSS | 结果 | 产物 |
| --- | --- | --- | --- | --- | --- |
| r1 | 0 | 11.71 s | 196,288 kB | token **794** 字节 | 6.4 MB，24 文件 |
| r2 | 0 | 12.84 s | 198,312 kB | token **794** 字节 | 6.4 MB，24 文件 |

2/2（工单只要求一次，多跑一次以区分抖动）。**11-30 仍可用**。

### 对照 — `safari-26-ios`，链 2 一次

| 运行 | exit | wall | MaxRSS | 结果 | 交叉验证 |
| --- | --- | --- | --- | --- | --- |
| r1 | 0 | 18.35 s | 235,252 kB | `cf_clearance=` + **454** 字符值 | 带 cookie 200/3,557；无 cookie 403/5,676 |

与 11-30 早上的 3/3（11.4–11.7 s）一致，慢了几秒在正常抖动范围。api.js build 同为 `b9d4778be3d9`。

### 失败记录

**无。** 9 次运行（3 + 3 + 2 + 1）全部 exit 0，没有一条 `Error:` / `Caused by:`，没有
`Error::Network … unexpected EOF`，没有 `Rejected` / `Unsupported`。因此工单第 6 点的
stage 诊断口径本次用不上；保留在下面以备复跑时使用。

## go/no-go 判定

| 问题 | 判定 | 依据 |
| --- | --- | --- |
| `chrome-158-windows` 对当前 CF 构建可用？ | **是** | 两条路径 6/6，0 失败 |
| widget（token）路径 | **通过** | 3/3，10.7–13.0 s，token 794 B，含一次 interaction 分支 |
| challenge page（`cf_clearance`）路径 | **通过** | 3/3，13.5–16.8 s；三枚 clearance 全部在 curl 下换到 200，且换 UA 即 403 |
| 备选 `chrome-149-linux` | **通过**（widget 2/2） | 11-30 仍可用；UA 是 Linux，调用方要伪装成 Linux 才能用 |
| CF 今天换构建了吗 | **没有** | 所有运行 api.js 都是 `b9d4778be3d9`，与早上 safari 实测一致 |

**这是 GO。** 本图不必暂停、不必转 profile 采集 effort。

几点如实的边界：

- 样本是 3 + 3 + 2 + 1 = 9 次，全在一个出口、一个小时内。它说明「能用」，不给出失败率的紧区间。
- 11-30 早上那个 33% 的 `unexpected EOF`（对 `challenges.cloudflare.com`）本次 0/5 次出现。
  它仍然是真实的（15 次里 5 次），只是没在我这组样本里再现；**调用方仍必须对 `Error::Network` 重试**。
- 只验了 GET 触发的 403 managed challenge（lionairthai 首页）。**429 整链**（工单第 5 点第三条，
  `shield.lionairthai.com/shield/verify` 的 POST+429 → `clear_fetched`）本次**没跑**：它需要写 example
  或走 06a 的 harness，而本次限制是不能编译。研究票 01 已确认 POST+429 与 GET+403 在整链上无代码路径
  差异，所以风险低，但它仍是未实测项，留给 06a/06b。
- `transport.profile=chrome_149` 与 UA 158 的错位在 CF 侧**没有**造成拒绝（两条路径都过）。
  它是一个一致性债（服务 `GET /` 对外公布的是 158，TLS 却是 149 的），不是功能缺陷。

## 对下游票的影响

cf_clearance 路径通过，按工单预设的分叉走「通过」一支：

| 票 | 影响 |
| --- | --- |
| **04a**（endpoint shape，profile 枚举） | 可以包含 `chrome-158-windows`。对外公布的 UA 必须是上面那串逐字（`GET /` 列出、每次响应回传）。`chrome-149-linux` 也可列为可选项，但要标注真实 UA 是 Linux。三份都能过 `Browser::read` 且都实测可用 ⇒ 「多 profile 内置，`GET /` 能列出」成立 |
| **06b**（run acceptance chain） | 可以用 `chrome-158-windows` 做验收链的 profile，与调用方 `anyget-crawler-sl` 抓包的 UA 一致。验收判据可以写成「带 clearance + profile UA GET 首页 → 200」，本次已证明这个判据可达 |
| **08**（server） | 无额外阻塞。注意 06b 若要覆盖 429 整链，仍需先补 `clear_fetched` 的实测（见上） |
| **07b**（`Unsupported` 可观测） | 本次没有 `Unsupported` 样本。stage 文本口径（`orchestrator` vs `probe`/`interaction`/`payload`）只能从代码推，没有实测错误文本可对；06a 造 harness 时可顺手录一份 |
| 06a（harness） | 建议把本文三条链的命令原样作为 harness 的冒烟用例，期望值：token 长度 794、clearance 值长度 438（chrome-158）/ 454（safari-26-ios）。长度是弱判据（CF 可变），主判据仍是 exit 0 + 交叉验证 200 |

## 复跑

```sh
# 在仓库根，DIR 必须为空；对 Error::Network / unexpected EOF 重试
SITEKEY=$(curl -s https://debug.challenges.cloudflare.com/ | grep -o -E '0x4[A-Za-z0-9_-]{20,}' | sort -u)

D=$(mktemp -d); /usr/bin/time -f 'wall=%e s maxrss=%M kB' ./target/release/challenge \
  --page 'https://debug.challenges.cloudflare.com/' "$D" --solve --blank-page \
  --sitekey "$SITEKEY" --fingerprint profiles/chrome-158-windows.json; echo exit=$?; du -sh "$D"; rm -rf "$D"

D=$(mktemp -d); /usr/bin/time -f 'wall=%e s maxrss=%M kB' ./target/release/challenge \
  --page 'https://www.lionairthai.com/' "$D" --solve \
  --fingerprint profiles/chrome-158-windows.json > /tmp/clearance.txt; echo exit=$?; du -sh "$D"

UA=$(python3 -c "import json;print(json.load(open('profiles/chrome-158-windows.json'))['transport']['headers']['User-Agent'])")
VAL=$(sed 's/^cf_clearance=//' /tmp/clearance.txt)
curl -s --max-time 30 -o /dev/null -w 'with-cookie http=%{http_code} bytes=%{size_download}\n' \
  -H "User-Agent: $UA" -H "Cookie: cf_clearance=$VAL" https://www.lionairthai.com/
curl -s --max-time 30 -o /dev/null -w 'no-cookie    http=%{http_code} bytes=%{size_download}\n' \
  -H "User-Agent: $UA" https://www.lionairthai.com/
rm -rf "$D" /tmp/clearance.txt   # 里面有 token / cf_clearance，不要留
```

## 失败时的诊断口径（本次未触发，备复跑）

- stderr 里有 `Error:` 与 `Caused by:` 链，原样摘录最后 3 行。
- 看失败发生在哪个 stage：提到 `orchestrator` ⇒ `Orchestrator` 阶段（TLS 指纹/请求头被拒；怀疑
  `transport.profile=chrome_149` 与 UA 158 的错位）；提到 `probe` / `interaction` / `payload` ⇒
  `Probes` 阶段（answers 过期）。`Error::Unsupported` 的 anyhow 文本里通常带具体原因。
- `Error::Network … unexpected EOF` ⇒ 连接抖动，重试；连续 3 次都这样才算失败。
- `Error::Rejected` ⇒ CF 拒了答案。
- 区分「profile 问题」与「CF/出口问题」：同时跑 `safari-26-ios` 链 2。safari 过而 chrome-158 不过
  ⇒ profile；两者都不过 ⇒ CF 换了构建（看 stderr 的 `api.js build` 是否仍为 `b9d4778be3d9`）或出口被限。
