# 发布镜像到 GHCR：推送 `v*` tag 时构建 `cfsolve-server` 并推到 ghcr.io

Type: task
Status: resolved
Blocked by:

## Question

上一个 effort（`.scratch/cfsolve-server/`）把「CI 加 docker job / 推镜像」划在范围外（ticket 05 §5、
map 的 *Out of scope*）。用户 2026-12-02 重开这条线：**每次推送 tag 时，用仓库根的 `Dockerfile`
构建镜像并发布到 GHCR**。要确定的是触发条件、镜像名与 tag 规则、平台、缓存、门禁与凭证。

## Answer

<!-- 解决后追加：workflow 路径、首次发版的实际耗时与结果 -->

### 结果（agent，2026-12-02）

**`v0.1.0` 已发布**：`ghcr.io/2017fighting/cfsolve-server:0.1.0` 与 `:latest` 同指
`sha256:856868291c31…`，匿名可拉（public），manifest list = `linux/amd64` 本体 + 一个 `unknown/unknown`
（provenance attestation）。首次成功 run `46799197663`，从触发到完成 **约 17 分钟**（4 vCPU runner，
含拉 2.2 GB 的 `rust:1.98.0-bookworm`）。

**发版后冒烟（人工，按 `docs/deployment.md`，镜像 `156 540 287` B = 149.3 MiB）全过**：

| 组 | 结果 |
| --- | --- |
| 1 存活/就绪/发现 | `/health` 200、`/ready` 200 `profiles_loaded=3`、`GET /` 报 **`version: "0.1.0"`**（与镜像 tag 一致——版本校验要保证的正是这个）、无 token 401 |
| 2 代理诚实 | `ftp://` → 400 `invalid_proxy`；`http://127.0.0.1:1` → **502**（不是 200，代理没被跳过） |
| 3 输入校验 | `missing_set_cookies` / `unknown_profile` / `debug` 未配目录 → `invalid_request` |
| 5 指标 | `text/plain; version=0.0.4`，9 个 TYPE 全在 |
| 6 真实解盾 | `direct` + `chrome-158-windows` **一次通过** 200，token 827 B，`upstream_build_info{build="b9d4778be3d9"}` 有真值 |

**顺带的事实**：master 的 `ci.yml` 首次真实运行也绿了（`46798441228`），与本地在钉死的 1.98.0 上
跑的 clippy + 360 测试一致。注意本机 `RUSTUP_TOOLCHAIN=1.100.0` 环境变量会**覆盖** `rust-toolchain.toml`，
本地验证 CI 前必须 `unset` 它，否则测的是错的工具链。

### 首次发版实测（agent，2026-12-02）

第一次推 `v0.1.0`，workflow 的前 6 步（版本校验、metadata-action、buildx、GHCR 登录）全过，**死在 `cargo build` 的 config 上**：

```
error: source `mirror` defines source registry `crates-io`, but that source is already defined by `crates-io`
```

根因不在 workflow，在 **Dockerfile 的一个潜在缺陷**：它无条件写 `[source.mirror]` + `replace-with`，
只有当镜像地址 ≠ crates.io 时才合法。默认的 rsproxy 能工作只是因为它地址不同；
`--build-arg CARGO_REGISTRY_MIRROR=sparse+https://index.crates.io/`（`docs/deploy.md` 一直写着的
「境外用它换上游」）**从没被实测过**，而 GitHub runner 恰好需要它。

修法：Dockerfile 里 `case` 判断，地址含 `index.crates.io` 时只写 `[net]`，其它地址才写替换段。
验证方式是把 Dockerfile 里那段 `RUN` 的 shell **原样**放进 `rust:1.98.0-bookworm` 跑，两种地址写出的
config 都 `cargo metadata` exit 0。两次失败的探针（`--target builder` 要跑完编译；`sed`/`awk` 拼临时
Dockerfile）都不影响结论，但记下来：验证 Dockerfile 的某一步，直接在基础镜像里跑那一步的 shell 最省。

| 决策 | 取值 | 理由 |
| --- | --- | --- |
| 触发 | 仅 `push` 到 `v*` tag。master / PR 不触发，现有 `ci.yml` 不改 | tag = 发版，一个 tag 对应一个镜像；低频事件 |
| 镜像名 | `ghcr.io/2017fighting/cfsolve-server` | 与二进制名、`Dockerfile` 注释、`docs/deployment.md` 示例一致；仓库里还有 CLI `cfsolve`、`capture-proxy`，短名会把「仓库」与「镜像」绑死 |
| 镜像 tag | `v1.2.3` → `1.2.3` + `latest`；预发布 `v0.1.0-rc.1` → `0.1.0-rc.1`，**不打 `latest`** | docker/metadata-action 的 semver 规则 + `flavor: latest=auto`。读了 `src/meta.ts` 的 `procSemver`：`latest` 的判据是**「不是预发布版」**（`semver.prerelease()` 为空），不是「最高版本」；tag 是人工发版动作，这个语义够用 |
| 版本校验 | tag 去 `v` 必须与 `Cargo.toml` 的 `version` **逐字相等**，否则 fail | 一个版本号来源；`GET /` 自报的 version 与镜像 tag 永远一致。**它也是畸形 tag 的唯一闸门**：`node-semver` 宽松地接受 `vv0.1.0` 与 `v0.1.0-`（实测产出 `0.1.0` / `0.1.0--`），`v1.2` 这种 metadata-action 只发 warning 不出 tag、`build-push-action` 仍会推一个无 tag 的镜像——三种都过不了「逐字等于 Cargo version」 |
| tag 格式 | 接受 `vX.Y.Z` 与预发布 `vX.Y.Z-rc.N`；其它一律 fail | 现在就能出 rc，不用改 workflow |
| 平台 | `linux/amd64` | runner 原生；arm64 要 QEMU 编 BoringSSL + bindgen（预计 20–40 分钟），以后要加改 `platforms` 一行 |
| crates 源 | `build-args: CARGO_REGISTRY_MIRROR=sparse+https://index.crates.io/` | GitHub 托管 runner 在境外，按 `docs/deploy.md` «Build» 对境外构建的要求覆盖 Dockerfile 的 rsproxy 默认；Dockerfile 的同名 `ARG` 就是为此留的（agent 补，2026-12-02） |
| 缓存 | `type=gha,mode=max` | 省掉 apt / 基础镜像层；Dockerfile 的 cache mount（`/app/target`）**不**被 gha 后端保存，每个 tag 仍重编依赖 |
| 预检 | **不**跑测试，直接构建 | 打 tag 前 master 的 CI 应当已经绿；省一半时间 |
| 冒烟 | **不**起容器，`push: true` 直接推 | 同上；发版后按 `docs/deployment.md` «发版前冒烟» 手跑 |
| provenance | 默认生成（SLSA attestation） | `build-push-action` 默认；`docker pull` 不受影响 |
| 凭证 | `GITHUB_TOKEN` + `permissions: packages: write, contents: read` | 不建 PAT；仓库是 public，首次推送后 package 继承公开可见性 |
