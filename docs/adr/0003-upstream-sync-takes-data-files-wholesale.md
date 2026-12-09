# 上游同步：merge，数据文件整份取上游，本地不维护 profile

**Status**: accepted (2026-12-09)

## Context

cfsolve 的上游只在 Cloudflare 换构建时发一版「fix for new build」，内容是重录 **reference** 和
随它绑定的 `answers`（`src/stage2/reference.json` + `reference.rs` 的 134 个声明 + safari 的两份
answers）。`Answers::check`（`src/stage2/replay.rs`）拿 `answers.reference` 与编译进去的
`REFERENCE.digest` 逐字比，所以**reference 一换，所有旧 answers 全部作废**。

本仓库为了加服务改过库（`Observe` 钩子、`Error::stage`、`Browser::{user_agent, platform, verify}`），
不能退化成「上游当依赖」，只能 fork。而在 fork 里自己养 profile 意味着每轮轮换都要把两份录好的
answers 重录或手迁一次——这是「同步很麻烦」的全部成本，`examples/migrate_answers.rs` 就是那笔成本
的化石。

## Decision

1. **同步用 `git merge upstream/master`**，不用 rebase：rebase 要重写已推到 origin 的历史并
   `--force-with-lease`，而自动化的前提是「推上去就是结果」。
2. **`profiles/`、`src/stage2/reference.json`、`src/stage2/reference.rs` 整份取上游**
   （`git checkout upstream/master -- <这些路径>`），并在提交前断言它们与 `upstream/master` 逐字相同。
   这之外的一切冲突都停下来交给人。
3. **本地不维护任何 profile**：删掉 `chrome-149-linux` 与 `chrome-158-windows`，只留上游自己的
   `safari-26-ios`。契约不变（`profile` 仍是可选请求字段，`GET /` 仍列），但 `DEFAULT_PROFILE` 的
   默认值改成 `safari-26-ios`。
4. `.github/workflows/sync-upstream.yml` 每日跑一遍上面这套；干净且 CI 绿就推 `master` 并发一个
   patch 版镜像，否则开一个固定标题的 issue。

## Considered Options

- **继续本地维护两份 Chrome profile**：保真度更高（`chrome-158-windows` 的 UA 曾与调用方抓包逐字
  相同），代价是每轮轮换一次真机重采或一次手迁。放弃——两件事都要求人在场，而那正是要消灭的东西。
- **`git merge -X theirs`**：实测不可用。它逐 hunk 合并，会把 `bf03ab6` 的旧值掺进 96f0a99 的新
  answers（`duration: 5` vs `7`、像素 `252` vs `255`），产物仍是能解析的 JSON，靠人工看不出来。
  整份 checkout 才是对的，`git diff --quiet upstream/master -- <scope>` 那条断言就是为此。
- **rebase 到上游之上**：历史线性好看，但已发布的 commit 与 tag 都要重写（2026-12-02 做过一次，
  还得清理指向旧线的 `v0.1.0` tag 与孪生分支）。放弃。
- **把上游当 git 依赖、服务单独成 crate**：不可行，服务依赖的库改动（`Observe`、`Error::stage`）
  必须落在上游的文件里，等价于长期维护一份 patch series。
- **同步只开 PR、等人合**：多一道人工闸，但 CI 本来就证明不了「对线上构建能解」，这道闸挡不住
  真正会坏的那类改动，只会把麻烦换个姿势。放弃。
- **自动发版**：接受。代价是镜像发出来时没人联网验过；收益是`docs/deployment.md` 钉的是具体版本，
  `:latest` 跟着动但**运行中的部署不会自己变**，所以真正的门是「部署前冒烟」，不是「发布前」。
  有风险的同步会在白名单外冲突处停下，根本走不到发版。

## Consequences

- **只有一个 profile**，调用方必须用 `safari-26-ios`。`anyget-crawler-sl` 的
  `cfsolve_client.py` 硬编码了 `chrome-158-windows` 且按名字在 `GET /profiles` 里查，不设
  `CFSOLVE_PROFILE=safari-26-ios` 就会全线 `unknown_profile`。
- **上游换 reference 而本仓库没跟**的那段时间里，服务只能报 `unsupported_challenge`；这是这套
  设计的固有窗口，靠 `/metrics` 的 `upstream_build_info{build}` 与 07b 的告警指出来。
- **大改动停得住**：74cab94 那种碰 20 个库文件的提交会在 `src/session/*`、`src/solver.rs` 之类
  与本地改动重叠的地方冲突，workflow 立刻停手并开 issue，不会发布。
- **`safari` 能不能单独扛住挑战页路径仍未实证**。2026-12-09 想跑这条链时，当前构建
  `2ce35964cc79` 连上游自己的 96f0a99 都解不开（`answering probe 14 (stack): no stored answer for
  probe 14 (stack); its strongest candidate is reference probe 28 (0.50)`，用上游原树 + 它自带的
  `challenge` CLI 复现），所以那次实测给不出结论。已有的证据只有 03d/03e：reference 对得上的时候
  safari 在 widget 与挑战页两条路径上都过过。等上游下一次能解当前构建时，用
  `examples/acceptance_harness.rs` 补跑一次即可。
