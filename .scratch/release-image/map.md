# Map — 推送 tag 时发布 cfsolve-server 镜像到 GHCR

## Destination

推送 `v*` tag 时，GitHub Actions 用仓库根的 `Dockerfile` 构建 `cfsolve-server` 镜像并推到
`ghcr.io/2017fighting/cfsolve-server`，镜像 tag 由 git tag 推出（去 `v`、`latest` 自动），
且 tag 必须等于 `Cargo.toml` 的版本。调用方按 `docs/deployment.md` 直接 `docker pull`，
不必本地做 6 分钟的冷构建。

这条线是上一个 effort（`.scratch/cfsolve-server/`）刻意留在范围外的「上线运维」部分，
2026-12-02 由用户重开。终点是「tag 一推、镜像就在 GHCR 上」，不含 Helm / compose、
不含 harbor。

## Notes

- 构建的依据全在 `Dockerfile` 与 `docs/deploy.md`（体积分层、冷构建 381 s、cache mount 的作用）。
- 发版后的冒烟步骤在 `docs/deployment.md` «发版前冒烟»，是**人工**步骤，workflow 不做。
- `Dockerfile.centos7` 是裸机构建器，不是发布物，不进这条线。

**charting 时已锁定的约束（不必再讨论）**

| 决策 | 取值 |
| --- | --- |
| 触发 | 仅 `v*` tag；master / PR 不触发 |
| 镜像名 | `ghcr.io/2017fighting/cfsolve-server` |
| tag 规则 | 去 `v`；非预发布版打 `latest`，预发布不打（metadata-action `latest=auto` 的实际语义） |
| 版本校验 | tag 去 `v` == `Cargo.toml` version，逐字 |
| 平台 | `linux/amd64` |
| crates 源 | 上游 crates.io（`build-args` 覆盖 Dockerfile 的 rsproxy 默认，runner 在境外） |
| 缓存 | `type=gha,mode=max` |
| 门禁 | 不跑测试、不冒烟，直接构建并推 |
| 凭证 | `GITHUB_TOKEN`，`packages: write` |

## Decisions so far

- [发布镜像到 GHCR](issues/01-task-publish-to-ghcr.md): grill 两轮定了上表；`cargo build` 的
  cache mount 不进 GHA 缓存，所以每个 tag 都是「重编依赖」级别的构建，这是接受的代价。
  workflow：`.github/workflows/release.yml`。
  **已发 `v0.1.0`**（2026-12-02，run `46799197663`，~17 分钟）：`ghcr.io/2017fighting/cfsolve-server:0.1.0`
  = `:latest` = `sha256:85686829…`，匿名可拉；发版后人工冒烟六组全过，含真实解盾一次通过。
  首跑挖出 Dockerfile 的一个潜伏缺陷——`CARGO_REGISTRY_MIRROR` 指向上游时 cargo 拒绝重复定义
  `crates-io` source，已修（`4e862f5`）。**本图已到终点。**
- **同步上游 `74cab94 fix for new build`**（2026-12-03）：上游在 12-02 又推了一版对当前 CF 构建的修复，
  fork 的 23 个提交已 rebase 到它之上（`git pull --rebase upstream master`），`--force-with-lease` 推
  origin（旧 tip `c1f3cc2`）；`anyget`（harbor）按用户决定不动。
  - rebase 后 CI 红：`74cab94` 把 profile 的 `resource_timing` schema 收紧了（`navigation.load_ms`、
    `request_lead_ms` 必填），两个 Chrome profile 缺字段 → 13 个测试红（run `47028646665`）。
    补齐取值与实测在 `.scratch/cfsolve-server/research/03c-resource-timing-after-upstream-sync.md`。
  - 历史被重写带来的两处残留一并清理：tag `v0.1.0`（指向旧线 `4e862f5`）与旧线孪生分支
    `feat/no-shield-page`。`v0.1.0` 的 GHCR 镜像本身不动。
  - CI 绿后按新 master 打 **`v0.2.0`**（`Cargo.toml` 同步 bump，release workflow 逐字校验）。
    **已发**（run `47073184615`，9m15s）：`ghcr.io/2017fighting/cfsolve-server:0.2.0` = `:latest`
    = `sha256:4fea17ae…`，匿名可拉。版本 bump 的 commit 是 `3110fdd`，tag 指在它上面。
  - 冒烟（`docs/deployment.md` «发版前冒烟»，打的是 0.2.0 镜像）：`/` 报 `version 0.2.0`、
    `/health` ok、`/metrics` 9 个 `# TYPE`、代理诚实两条（`400 invalid_proxy` /
    `502 upstream_unreachable`）全过。**真解一次没过**：debug 页在 `blank` 与 `html` 两种
    `page_source` 下都是 `cloudflare_rejected`（`stage: interaction`）；同一时刻部署在
    `127.0.0.1:18080` 的 **0.1.0 也是同样失败** → 不是本次同步的回归。`/` 的 `cf_build` 已从
    03b 记录的 `b9d4778be3d9` 变成 **`ea9f21c91213`**：CF 又换了构建，要新的一次
    「对最新 build 的修复」（上游 `74cab94` 之后就这一件事），另开 effort，不在本图。
  - 逐 profile 补测（`research/03d`）：同一份 profile 目录、`cf_build ea9f21c91213` 下，
    `safari-26-ios` 在 0.2.0 上 **5/5 过**，两份 Chrome profile **0/5 与 0/3 全拒**；同一时刻旧代码 0.1.0
    连 safari 也 4/4 拒。⇒ `74cab94` 对当前构建是真修复，剩下的是两份 Chrome profile 本身。
  - **两份 Chrome profile 已重建，0.2.0 上新容器上 5/5 / 3/3 / 2/2 全过**：`chrome-149-linux` 整份换成
    cfsolve-python v0.1.3 那份；`chrome-158-windows` 2026-12-03 用真实 Windows Chrome 158 经 WSL
    `capture-proxy` + bsk 重采（5 个会话）。踩到的坑：服务只在**启动时**读 profile，改了文件不重启就是
    在测旧档（详见 `research/03d` §3）。这几份 profile 已进 master，但**镜像里的还是旧的**，要用得发下一版。
  - **已发 `v0.2.1`**（2026-12-03，tag 指 `2aa08a2`，run `47101309397`，7m25s）：
    `ghcr.io/2017fighting/cfsolve-server:0.2.1` = `:latest` = `sha256:849baa64…`，匿名可拉。
    镜像里烧的就是这两份新档（容器内 `/app/profiles` 核过：149 是 `inner_width 1280`，158 是
    `hardwareConcurrency 12`，都带 `request_lead_ms`）。发版后冒烟**不挂 volume、用镜像自带的 profile**：
    三个 profile 各 3/3 出 token（158 两次 816、一次 794 字符），`/health` ok、`/metrics` 9 个 `# TYPE`、
    代理诚实两条照旧。真实 429 链仍未验，见 `research/03d` §5。
- **同步上游 `bf03ab6 fix for new build`**（2026-12-08）：参考从 `4909f9e650d082e7` 换到
  `c9b17df3a4a35db1`（`reference.json` 重录 + `reference.rs` 134 行声明 + safari 两份 answers）。
  实测当前构建是 `api.js build 8eb8d769d22a`，新参考适路（safari widget 出 token）。
  - `chrome-149-linux`：cfsolve-python 的 answers 仍是旧参考（字段名与新参考 0 重合），不能整份放。
    新加 `examples/migrate_answers.rs` 用求解器同一套 vocabulary 把名字迁到新参考，再用
    `reference.rs` 的声明钉死 probe 2 漏掉的两个名字；设备事实未动。
  - `chrome-158-windows`：2026-12-08 用真机 Chrome 158 经 `capture-proxy` + bsk 重采 3 会话，
    `fill_profile` + `build_profile` 重建。两份 profile 的 widget 与挑战页各 1/1 过。
  - 细节与复跑命令见 `research/03e`。
  - **已发 `v0.2.2`**（2026-12-08，tag 指 `9fd5be9`，run `47979769508`，7m11s）：
    `ghcr.io/2017fighting/cfsolve-server:0.2.2` = `:latest` = `sha256:df09e9d6…`（149.3 MiB），匿名可拉。
    镜像内三份 profile 的 `answers.json` 都是新参考 `c9b17df3a4a35db1`（容器内核过）。
    发版后冒烟（不挂 volume、用镜像自带的 profile）：`/` 报 `version 0.2.2`、`/health` `/ready` 200、
    `/metrics` 9 个 `# TYPE`、代理诚实两条（`400 invalid_proxy` / `502 upstream_unreachable`）全过；
    三个 profile 各 **3/3** 出 token（158 三次 794/816/794 字符，149 与 safari 各 794×3）。
    真实 429 链仍未验，见 `research/03d` §5。
- **同步自动化与发版自动化**（2026-12-09）：本图原先只负责「推 tag → 出镜像」，同步靠人手。现在
  两者结成一条线：`.github/workflows/sync-upstream.yml` 每日 merge `upstream/master`，数据文件
  （`profiles/`、`src/stage2/reference.{json,rs}`）整份取上游并断言逐字相同，白名单外冲突就开 issue
  停手；干净且 CI 绿则推 `master` → patch 版号 +1（`Cargo.toml` 与 `Cargo.lock`）→ 推 `v*` tag →
  显式 `workflow_dispatch` 触发 `release.yml`（用 `GITHUB_TOKEN` 推的 tag 不会触发 workflow，这是
  必须显式触发的原因）。为此 `release.yml` 增加了 `workflow_dispatch`。
  同期删掉了两份本地 Chrome profile，只留上游的 `safari-26-ios`——理由与后果见
  `docs/adr/0003`。既然发版自动了，冒烟从「发布前」漂到「部署前」（钉的是具体版本，运行中的部署
  不会自己动）。

- **同步上游 `dc1d6b2 fix for new build`，发 `v0.2.3`**（2026-12-11）：daily sync 第一次遇到
  「白名单外冲突」——`README.md`（上游在同位置新增 `## Sponsor` 区块，本仓库同位置放的是文档入口表）。
  上游在这 24 小时里其实轮换了**两轮** reference：`96f0a99` 的 `ca7c928c5bfd84cc` 当时没发版，
  `dc1d6b2` 又把它换到 **`f60d35ea941bf6cb`**；本次一次追上。
  - 冲突解决：README 两段都留（文档入口表在前，赞助区块按上游逐字，`sponsor.png` 也是上游的）；
    数据文件照旧整份取上游并断言逐字相同。逐行核过：合并结果减去上游那两处 `update README` 的改动
    与本仓库原 README 逐字相同，没有丢本地内容。
  - 复跑：`cargo test --all-features --locked` **366 过**、`cargo clippy … -D warnings` 干净、
    `check_api_docs` 报 `API documents match the contract`。
  - **实测当前构建**：`api.js build` 已换到 **`9bc446e81c12`**（v0.2.2 时是 `8eb8d769d22a`）。
    合并后的 reference 在本地二进制上跑 `acceptance_harness canary`：widget 与挑战页各 **2/2**
    通过（4/4 出 token）。
  - **已发 `v0.2.3`**（2026-12-11，tag 指 `0dadc84`，run `48703592630`，8m50s）：
    `ghcr.io/2017fighting/cfsolve-server:0.2.3` = `:latest` =
    `sha256:1f0741243ebcab52675ceea02f80736a9629d620609873dba02acb31f0cc30be`，匿名可拉。
    拉镜像复跑（不挂 volume、用镜像自带 profile，`answers.json` 的 reference 是 `f60d35ea941bf6cb`）：
    `/` 报 `version 0.2.3`、`widget` 与挑战页各 **1/1** 出 token、
    `upstream_build_info{build="9bc446e81c12"}` —— 发布物本身对当前构建可解。
  - **窗户纸**：这次失败的根因不在冲突本身，而在 workflow 的「开 issue」那步：仓库当时**禁用了 Issues**，
    `gh issue create` 被 GitHub 拒绝，于是 run 以红色收尾、也没留下任何 issue。用户已启用 Issues；
    之后的自动 sync 若再冲突，会按设计开/更新那条固定标题的 issue。
  - 另发现并已修：`sync-upstream.yml` 的 release 步骤原先只 bump `Cargo.toml`/`Cargo.lock`，而手动发版
    历史（0.2.0/0.2.1/0.2.2）还同步了 6 份 docs 里的版本号。这次手动补上后，release 步骤也改成整
    token 改写这 6 份 docs（跳过 `10.2.2`、`0.2.20` 这类更长的点号数字，仍命中 `v0.2.2` 与
    `cfsolve-server:0.2.2`）。把脚本抽出来跑在发版前的树上，逐字节复现了这次 0.2.3 的手动发版；
    `actionlint` 干净（commit `8b5799d`）。
- **同步上游 `044267b performance improvement`，发 `v0.2.4`**（2026-12-16）：daily sync 停在 issue #1，
  白名单外冲突只有 `Cargo.lock`——上游新增 `mimalloc`，与本仓库新增的 `mime` 在相邻位置冲突。
  - 冲突解决：两份 `[[package]]` 都留（按名字排序 `mime` 在前、`mimalloc` 在后）；
    `cargo metadata --locked` 通过，数据文件照旧整份取上游并断言与 `upstream/master` 逐字相同
    （reference 仍是 `f60d35ea941bf6cb`）。
  - 复跑：`cargo test --all-features --locked` **369 过**、`cargo clippy --all-targets --all-features
    --locked -- -D warnings` 干净、`scripts/check.sh` 全绿（`API documents match the contract`）。
  - 合并提交 `bc9f3e4`，release 提交 `0007bb7`，tag `v0.2.4`。
  - **已发 `v0.2.4`**（2026-12-16，run `49700733678`，28s，命中 GHA 缓存）：
    `ghcr.io/2017fighting/cfsolve-server:0.2.4` = `:latest` =
    `sha256:066fae452876c1d464b8c68d19ae8f67fbe8ee4e46dc213a6d77372024406570`，匿名可拉。
    拉镜像冒烟（不挂 volume、用镜像自带 profile）：`/` 报 `version 0.2.4`、`/health` ok、
    `/ready` `profiles_loaded: 1`、`/metrics` 9 个 `# TYPE`、`answers.json` 的 reference 是
    `f60d35ea941bf6cb`；widget（blank + CF test sitekey）与挑战页（`www.lionairthai.com`，
    `direct`）各 **1/1** 出 token / cf_clearance；`upstream_build_info{build="9bc446e81c12"}`。
  - issue #1 已留言并关闭；下一次 daily sync 见 `upstream/master` 已是祖先即静默。

## Out of scope

- **arm64**：QEMU 下编 BoringSSL 太慢；要用免费的 arm64 原生 runner 分 job 跑，是另一张票。- **master 每次推送都出 `:edge`**：CI 时间翻倍，暂不需要。
- **推 harbor（`harbor.16view.com.cn`）**：部署方自己决定，`anyget` remote 仍在。
- **Helm chart / compose**：`docs/deployment.md` 的 `docker run` 与 k8s 片段已够用。
