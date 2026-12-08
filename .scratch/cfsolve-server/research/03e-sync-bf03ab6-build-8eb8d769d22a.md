# 03e — 同步上游 `bf03ab6`、两份 profile 落到构建 `8eb8d769d22a`（2026-12-08）

承 03d。上游 `bf03ab6 fix for new build`（2026-12-04）把参考从 `4909f9e650d082e7` 换成
`c9b17df3a4a35db1`：`src/stage2/reference.json` 整份重录（随机名、短名、RSA 串全换），
`src/stage2/reference.rs` 的 134 行声明随之全换，safari 两份 answers 重录。
本次把这份改动同步进 fork，并把两份 Chrome profile 落到新参考上。

## 结论

| profile | 来源 | 实测 |
| --- | --- | --- |
| `safari-26-ios` | 上游 `bf03ab6` 自带 | widget 1/1 过（对照） |
| `chrome-149-linux` | cfsolve-python 的 answers，按新参考改名 | widget 1/1、挑战页 1/1 过 |
| `chrome-158-windows` | 2026-12-08 从用户真机 Chrome 158 重采（3 会话） | widget 1/1、挑战页 1/1 过 |

实测 `api.js build 8eb8d769d22a`（debug 页与挑战页一致）。上游新 `reference.json` 的 `build` 字段是
`unknown`（`rebase_reference` 在它的采集里没找到 `/turnstile/v0/g/` 标记），所以「参考 == 当前构建」
是**实测**确认的，不是从 build 号对出来的。

## 1. 参考与 safari

`git checkout bf03ab6 -- src/stage2/reference.rs src/stage2/reference.json
profiles/safari-26-ios/answers.json profiles/safari-26-ios/challenge-page-answers.json`。
`reference.rs` 与 HEAD 的差异只有那 134 行声明，没有逻辑改动。safari 用新档在 debug 页拿 token 即为适路。

旧档（`4909f9e6`）对同一构建其实也能走到 probe 之后，只是 safari 的旧 answers 已不匹配，停在
`interaction`；所以「旧参考还能认出 probe」不能当作适路的证据。

## 2. `chrome-149-linux`：cfsolve-python 那份是**旧参考**，不能直接放

- cfsolve-python 的 `src/stage2/reference.json` 仍是 `4909f9e650d082e7`（其 `answers.json` 的
  `reference` 也是它），字段名与新参考 0 重合。`Answers::check()` 是硬 `ensure!`，放进来连 profile
  都加载不了。
- 但 device facts（canvas/fonts/WebGL/audio…）与 CF 构建无关，变的只是随机名。于是加
  `examples/migrate_answers.rs`：把**旧参考的 probe 串**当成「session」，用求解器同一套
  `Vocabulary::infer` 对新参考做对齐，逐字段改名（键、字符串值里的嵌入名、`late`、`globals`）。
  probe 2 的串长度 109→110，对齐会漏掉 `ENVIRONMENT_AUDIT_GROUPS` / `VALUES` 两个名字，所以再用两份
  `reference.rs` 的**声明**按常量名钉死这些名字。
- 结果：149 个名，0 个残留旧名，0 个落到别的 probe。widget 与 `lionairthai` 挑战页都过。
- 只换了 `answers.json`；profile json 保持 03d 那份（cfsolve-python v0.1.3 + 新 schema 的
  `load_ms: 5` / `request_lead_ms: 2` / `sizes_exposed: false`），python 当前那份反而缺这两个必填字段。

## 3. `chrome-158-windows`：真机重采（步骤与读数）

| 环节 | 做法 |
| --- | --- |
| base | `chrome-149-linux.json` 改 `transport.platform: windows`（facts 用 Chrome 该有的那份，见 03d §2） |
| 代理 | `capture-proxy --fingerprint profiles/chrome-149-linux.json --site https://debug.challenges.cloudflare.com/ --listen 0.0.0.0:8888 --ca-dir /root/work/cloudflare_turnstile_solver/.artifacts/capture/proxy-ca --out /tmp/cfsolve-capture-158b`（复用 12-03 已装信任的 CA） |
| Windows 侧 | 用户把**系统代理**指向 `localhost:8888`，不改 Chrome 参数；CA 已信任，没有证书错误 |
| 驱动 | `bsk open https://debug.challenges.cloudflare.com/ --browser anyget`，widget 自己走完（`ALL CLEAR`、`alert 成功！`、`No automation detected`）；`bsk sync` 取新 observation 后再 `bsk open` 重载 2 次，共 3 个会话 |
| 采样 | 3 个会话全部 `complete: true`，各 `posts=2 payloads=2`，代理日志 `rewrote the modulus` ×3（`brunhild…` NXDOMAIN 非致命） |
| 建档 | `fill_profile`（UA/`sec-ch-ua`/header order 取自 `traffic.json`，durations 等取 3 会话中位数）→ `build_profile sessions/session-0002/capture.json` |

新 `answers.json`：`reference c9b17df3a4a35db1`、23 probes、5 navigator、34 globals、stylesheets 0。
新 profile 与 03d 那份的差异只有实测数值，以及 `answers` / `challenge_page_answers` 指回
`chrome-158-windows/answers.json`。

## 4. 复跑

```sh
cargo build --release --bin challenge --bin capture-proxy \
  --example fill_profile --example build_profile --example migrate_answers

# 迁移 cfsolve-python 的 149 answers（换构建时）
./target/release/examples/migrate_answers \
  /root/clone/cfsolve-python/src/stage2/reference.json \
  /root/clone/cfsolve-python/profiles/chrome-149-linux/answers.json \
  <old reference.rs> src/stage2/reference.rs > profiles/chrome-149-linux/answers.json

# 两条链
./target/release/challenge --page 'https://debug.challenges.cloudflare.com/' "$D" --solve \
  --blank-page --sitekey "$(curl -s https://debug.challenges.cloudflare.com/ | grep -o -E '0x4[A-Za-z0-9_-]{20,}' | sort -u)" \
  --fingerprint profiles/chrome-158-windows.json
./target/release/challenge --page 'https://www.lionairthai.com/' "$D2" --solve \
  --fingerprint profiles/chrome-158-windows.json
```
