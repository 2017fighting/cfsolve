# 03 — Chrome profile 移植：AFK 段细节（命令与输出）

日期：2026-11-30。工单：[`issues/03-task-port-chrome-profile.md`](../issues/03-task-port-chrome-profile.md)。
只做 AFK 段（第 1–4 点）；真实站点实测（第 5–7 点）与 429 整链留给人工段。

工作目录 `/root/wt/cfsolve/cfsolve-server`（分支 `cfsolve-server`，基线 `732671f`；`src/`、`Cargo.toml`、
`vendor/` 与 `master` 无差异）。未动 git。

## 1. 移入的文件

两份都按本仓库布局 `profiles/<name>.json` + `profiles/<name>/answers.json` 放，`cp` 后 **逐字节等于来源**，
JSON 里的 `answers` 引用本来就是相对 profile 文件所在目录的 `<name>/answers.json`
（`Browser::read` 用 `path.parent().join(answers)` 解析，`src/browser.rs:144-147`），所以 **没有改任何 JSON**。

| 目标 | 来源 | sha256 |
| --- | --- | --- |
| `profiles/chrome-158-windows.json` | `~/work/cloudflare_turnstile_solver/profiles/chrome-158-windows.json` | `0e53fbfa…a5eba0f3` |
| `profiles/chrome-158-windows/answers.json` | `~/work/cloudflare_turnstile_solver/profiles/chrome-158-windows/answers.json` | `befcd41b…bad1dc06` |
| `profiles/chrome-149-linux.json` | `~/clone/cfsolve-python/bindings/python/python/cfsolve/profiles/chrome-149-linux.json` | `776d10e2…c789122` |
| `profiles/chrome-149-linux/answers.json` | `~/clone/cfsolve-python/bindings/python/python/cfsolve/profiles/chrome-149-linux/answers.json` | `0a25afea…2bf8a6bf8` |

注意 fork 的 `profiles/` 顶层与 `bindings/python/python/cfsolve/profiles/` 两处的 `chrome-149-linux.json` 是
不同版本（顶层 `28242` B，bindings 那份 `24583` B）——用的是工单指定的 **bindings 那份**。
`~/work/cloudflare_turnstile_solver/profiles/chrome-149-linux.json` 是第三份（又不同），未采用。

### 顶层键

| profile | 键数 | `answers` | `challenge_page_answers` |
| --- | --- | --- | --- |
| safari-26-ios | 12 | `safari-26-ios/answers.json` | `safari-26-ios/challenge-page-answers.json`（独立文件） |
| chrome-158-windows | **11** | `chrome-158-windows/answers.json` | **无此键** → 运行时回落到 `answers`（`src/session/probes.rs:57`） |
| chrome-149-linux | 12 | `chrome-149-linux/answers.json` | `chrome-149-linux/answers.json`（与 `answers` 同一文件） |

chrome-158-windows 的 11 键 **原样保留**：`Browser::read` 里该字段是 `Option<PathBuf>`
（`src/browser.rs:135`），缺省即 `None`；按工单要求没有补键、没有借 safari 的 challenge-page-answers。

## 2. UA（逐字）

三份 profile 的 `transport.headers.User-Agent`：

```
safari-26-ios       Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6.3 Mobile/15E148 Safari/604.1
chrome-158-windows  Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36
chrome-149-linux    Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36
```

与抓包比对：抓包文档 `~/work/anyget-crawler-sl/docs/抓包/20261130-SL-两次五秒盾.md` 首段只写了
「Chrome 158 / Windows」，没有完整串。HAR 本体 `~/work/anyget-crawler-sl/20261130-SL.har` 里有：

```sh
python3 - <<'EOF'
import json, collections
h = json.load(open('/root/work/anyget-crawler-sl/20261130-SL.har'))
c = collections.Counter(hd['value'] for e in h['log']['entries']
                        for hd in e['request']['headers'] if hd['name'].lower() == 'user-agent')
for ua, n in c.most_common(): print(n, repr(ua))
print('entries', len(h['log']['entries']))
EOF
```

```
250 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36'
entries 250
```

HAR 全部 250 条请求只有一个 UA，与 chrome-158-windows 的 `User-Agent` **逐字相同**（字符串相等比较，非肉眼）。
`answers.json` 里的 `navigator.userAgent` 也是同一串。

其它一致点（profile vs 抓包首段）：`transport.platform = windows`、`sec-ch-ua-platform: "Windows"`、
`sec-ch-ua: "Chromium";v="158", "Not.A/Brand";v="24", "Google Chrome";v="158"`、`navigator.platform = "Win32"`。

**已知错位（按工单原样保留）**：`transport.profile = "chrome_149"` 而 UA 报 158。来源仓库
`docs/analysis/capture-runbook.md` §6.1 坑 2 记录：引擎 TLS 模拟最高只到 `chrome_149`，采集时用
`--allow-mismatch` 放行，widget 路径实测可用（token + siteverify `success=1`，2/2）。challenge page 路径未验。

语言差异（仅记录）：chrome-158-windows 的 `accept-language` 是 `zh-CN,zh;q=0.9`（用户机器的实况），
HAR 是否相同未核对。

## 3. `examples/profile_check.rs`

新增最小 example（不加 `[[example]]` 段，默认 features 下 auto-discovery）。对每个传入路径：读 JSON 打印
UA 与 `challenge_page_answers` 的形态，再调 `Browser::read` 打印 PASS / FAIL（`{error:#}` 带完整错误链）；
任一失败则进程非零退出。参考 `solver_smoke.rs` 的 import 风格；不需要 tokio（`Browser::read` 是同步的）。

### 构建

主 checkout `/root/clone/cfsolve/target` 已有同一份源码的 debug 产物，用 `CARGO_TARGET_DIR` 复用，
BoringSSL 不必重编：

```sh
export CARGO_TARGET_DIR=/root/clone/cfsolve/target
cargo build -j4 --example profile_check
#   Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 50s
```

### 运行

```sh
cargo run --example profile_check -- profiles/safari-26-ios.json profiles/chrome-158-windows.json profiles/chrome-149-linux.json
```

```
profiles/safari-26-ios.json
  user-agent: Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6.3 Mobile/15E148 Safari/604.1
  challenge-page answers: own file (safari-26-ios/challenge-page-answers.json)
  PASS
profiles/chrome-158-windows.json
  user-agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36
  challenge-page answers: falls back to `answers` (no `challenge_page_answers` key)
  PASS
profiles/chrome-149-linux.json
  user-agent: Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/152.0.0.0 Safari/537.36
  challenge-page answers: own file (chrome-149-linux/answers.json)
  PASS
```

退出码 0。cargo 还会重放 vendored `btls-sys` 的两条 `suspicious definition of the runtime malloc symbol`
warning，与本仓库无关。

### 反向对照（确认它真的会报失败）

```
$ cargo run -q --example profile_check -- profiles/does-not-exist.json
profiles/does-not-exist.json
  FAIL No such file or directory (os error 2)
Error: 1 of 1 profiles failed            # exit 1

$ cargo run -q --example profile_check -- <tmp>/broken.json   # 158 档，answers 指向不存在的文件
/tmp/.../broken.json
  user-agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36
  challenge-page answers: falls back to `answers` (no `challenge_page_answers` key)
  FAIL reading /tmp/.../chrome-158-windows/missing.json: No such file or directory (os error 2)
Error: 1 of 1 profiles failed            # exit 1
```

`Browser::read` 通过的含义：profile JSON 可解析、必填字段齐全（`src/browser.rs` 的 `missing_or_invalid_browser_facts_are_named`
列出的那组）、`transport.headers` / 请求头顺序自洽（`requests.headers.check_own`）、`answers`（和 safari 的
challenge-page answers）能解析且 `Answers::check()` 通过。**它不代表 Cloudflare 当前仍接受这份 answers**——那是人工段的事。

## 4. clippy

```sh
cargo clippy -j4 --all-targets --all-features -- -D warnings
#   Checking cfsolve v0.1.0 (/root/wt/cfsolve/cfsolve-server)
#   Finished `dev` profile [unoptimized + debuginfo] target(s) in 33.48s      # exit 0
```

全部输出里的 `warning:` 行只剩 vendored `btls-sys` 的两条（`malloc` / `realloc` signature）及其汇总行，
无其它 warning / error。`profile_check` 在 `--all-targets` 之内（`target/debug/examples/profile_check` 被 check）。
`rustfmt --check --edition 2024 examples/profile_check.rs` 干净（stable rustfmt，仓库的 nightly-only 选项被忽略）。

## 5. 改动清单

| 文件 | 改动 |
| --- | --- |
| `profiles/chrome-158-windows.json`、`profiles/chrome-158-windows/answers.json` | 新增，来源的逐字节拷贝 |
| `profiles/chrome-149-linux.json`、`profiles/chrome-149-linux/answers.json` | 新增，来源的逐字节拷贝 |
| `examples/profile_check.rs` | 新增 |
| `README.md` | 「Browser profiles」一节：三份 profile 表格（真实 UA + 来源）、UA 绑定提醒、chrome-158-windows 的两点说明 |
| `.scratch/cfsolve-server/issues/03-task-port-chrome-profile.md` | `## Answer` 下追加「AFK 段结果（agent）」，Status 未动 |
| `.scratch/cfsolve-server/research/03-chrome-profile-port.md` | 本文 |

`Cargo.toml` 未改（`serde_json` 已是直接依赖，examples 里已在用）。

## 6. 未做（留给人工段）

- 工单第 5 点：chrome-158-windows 对当前 CF 构建的 widget 与 **challenge page** 实测（后者是 go/no-go 的关键）。
- 工单第 5 点第三条：**429 整链**（现抓 `shield.lionairthai.com/shield/verify` 的 429 页喂 `clear_fetched`）——
  `md`/`mdrd` 绑 `cITimeS`，必须现抓，agent 不做。
- 工单第 6、7 点：失败判定与备份份的 widget 试跑。

## 7. 给人工段的观察（不阻塞）

- chrome-158-windows 的 `second.facts.media.preparation.type_support[11]` 等与 fork 份不同属正常（两台机器）。
  但它的 `second.durations` 与 `intervals`（`send: 7270`、`collect: 1978`）比 fork 份慢一个量级——
  runbook 坑 4 记录 `fill_profile` 当时「medians of 0 sessions」保留了 base 档的值，而这些值看起来是
  实测出来的；若 challenge page 路径报 `Probes` 阶段 `Unsupported`，这是一处可查的地方。
- challenge page 路径回落到 widget `answers` 意味着：widget 的 probe 答案被当作 challenge page 的答案重放。
  safari 有独立的 challenge-page-answers（与 widget answers 不同，sha 不同），说明两者的 probe 集合
  在某个 reference 下曾不相同。两份 answers 的 `reference` 都是 `4909f9e650d082e7`，与 safari 一致，
  所以当前 build 下回落是否够用，只能由人工段实测回答。
