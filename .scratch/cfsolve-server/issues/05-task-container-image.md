# 交付一个可部署的 cfsolve-server 容器镜像

Type: task
Status: resolved
Blocked by: 04a, 08

## Question

「能部署」是终点的一部分。本仓库的构建很重：`rust-toolchain.toml` 钉了 1.98.0，并且需要
CMake、C/C++ 编译器、libclang、Git，因为要打补丁并编译 BoringSSL（`vendor/btls-sys`）。
`libclang` 只在 builder 阶段需要，运行阶段不链接。

**第 1–3 点已提前做完并实测**（见 `## Answer` 的「可提前段」）：镜像 **147.8 MiB**，冷构建 **322 s**，
cache mount 后改一行 **18.5 s**。第 4 点（env 清单对齐 04a/04b）与第 6 点（冒烟）等 08。

要确定并落地：

1. **镜像形状**：多阶段构建（builder 装 cmake/clang/git → 运行阶段只带二进制 + `profiles/`）？
   base image 选什么（`debian:bookworm-slim` vs `distroless` vs `alpine`——注意 glibc 与
   BoringSSL 的链接）？
2. **镜像体积与构建时长**：量一下 release 二进制大小；记录冷构建耗时，作为基线。
3. **运行时布局**：`profiles/` 怎么进镜像（烘焙 vs 挂载）；artifacts 目录挂载点（07 定策略，
   默认 `sink = None` 所以没有产物）；只读根文件系统是否可行。
4. **配置项清单**：env 变量全集（监听地址/端口、默认 profile、`MAX_CONCURRENCY`、`QUEUE_LIMIT`、
   单次 solve 默认超时、排队超时、日志级别、`CFSOLVE_SERVER_TOKEN`）。名字与 04a/04b 的契约一致。
   **`MAX_CONCURRENCY` 的默认值按容器 memory limit 用 02 §6 公式推导**
   （`floor((mem_limit − 0.02 GiB) / (0.25 GiB × 1.3))`，1.3 系数即取消尾巴）；两者写进同一处
   （Dockerfile ENV 或 Helm values），**不允许独立改**。
   启动时清空 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY`（wreq 会继承它们）。
5. **镜像名/tag**：Dockerfile 放仓库根；镜像名、tag 规则、是否推 harbor 由部署方定，
   **CI 不加 docker job**（上线运维，不在本图）。
6. **冒烟**：容器起来后 `GET /` 与 `GET /health` 通，`POST /turnstile` 在容器内直连能出 token
   （profile 用镜像内置的那份）。

## Answer

<!-- 解决后追加：Dockerfile 路径、体积与耗时、env 清单、冒烟结果 -->

### 可提前段（agent，2026-11-30）

对应第 1–3 点。**第 4 点（env 清单定稿、`MAX_CONCURRENCY` 与 memory limit 同处）与第 6 点（冒烟）等 04a/08**，未做。

**落地的文件**

| 文件 | 内容 |
| --- | --- |
| `Dockerfile`（仓库根） | 多阶段：`rust:1.98.0-bookworm` builder → `debian:bookworm-slim` runtime。builder 只补 apt：cmake、clang、libclang-dev（基础镜像已带 gcc/g++/make/git/python3）。crates.io 走 rsproxy sparse 镜像（`--build-arg CARGO_REGISTRY_MIRROR` 可换）。`cargo build --release --locked` 挂 BuildKit cache mount（`/app/target`）。运行阶段：非 root uid 10001、`ca-certificates` + `libstdc++6`、二进制 + `profiles/`、唯一可写点 `/data`。 |
| `.dockerignore` | `target/`、`.git`、`.cargo/`、`proxy-ca/`、`captures/`、`.scratch/`、`docs/`、`*.md`、`.github/`、`scripts/` 等。**`examples/` 必须留在 context**：`Cargo.toml` 声明了 `[[example]] solver_profile`，缺文件时 cargo 连 manifest 都不解析（第一次真实构建就撞上了）。 |
| `docs/deploy.md`（草稿） | 构建命令、体积/耗时测量方法与实测基线、运行时布局、env 占位表（注明「名字以 04a/04b 定稿为准」）、`MAX_CONCURRENCY` ← memory limit 公式（02 §6）、启动清 `*_PROXY` 的要求、冒烟步骤（标 **未测**）。 |

**bin 名字**：`cfsolve-server` 要等 08 才存在。Dockerfile 用 `ARG BIN=challenge` 预建，文件顶部 `TODO(08)` 注明：08 落地后改 `--build-arg BIN=cfsolve-server`（或改默认值）即可，其余不变。

**docker 可用且实测了**（Docker 29.10.1 / server 29.9.2，BuildKit，12 核 / 9 GiB，`/var/lib/docker` 在 NVMe）：

| 测量项 | 结果 |
| --- | --- |
| 镜像体积 | **147.8 MiB**（`docker image inspect` .Size = 154 934 840 B）。分层：base 85.3 MB + apt 9.67 MB + 二进制 19.3 MB + profiles 0.7 MB。 |
| release 二进制 | strip 后 **19 313 872 B**（18.4 MiB）；未 strip 24 043 848 B。`ldd` 在镜像内全部命中：`libstdc++.so.6`、`libgcc_s.so.1`、`libm.so.6`、`libc.so.6`，无 BoringSSL/clang 残留。 |
| 冷构建（`--no-cache`，cache mount 空） | **322 s** 墙钟，其中 `cargo build` 278 s（4m 25s）；`Compiling cfsolve` 自身占 ~160 s（`codegen-units = 1`）。 |
| 只改 `src/` 一行，**无** cache mount | 271 s（依赖全部重编） |
| 只改 `src/` 一行，**有** cache mount（Dockerfile 现状） | **18.5 s**（BuildKit 步骤 12.7 s，cargo 3–5 s） |
| 全缓存 | < 1 s |

**顺带核实的事实**（写进了 Dockerfile 注释）：`vendor/btls-sys/deps/boringssl` 是入库的 1435 个文件而非 submodule，所以构建时 `git submodule update` 不会跑、BoringSSL 源码不需要网络，但 `git init` + `git apply` 四个补丁仍需要 git；Go 只有 FIPS/测试才要；`rust:1.98.0-bookworm` 与 `debian:bookworm-slim` 同为 glibc 2.36，不需要 sysroot 技巧；`profiles/` 里现在有 3 个 profile（`chrome-149-linux`、`chrome-158-windows`、`safari-26-ios`），`Browser::read` 按 JSON 父目录找 `answers.json`，所以目录结构必须原样进镜像。

**未测 / 待定**：冒烟（第 6 点）——bin 不存在；env 名字与默认值（第 4 点）——等 04a/04b；`MAX_CONCURRENCY` 与 memory limit 「同一处」今天只是 `docs/deploy.md` 里的 deployer 清单，等 Helm/compose 落地时必须由一方推导另一方；hadolint DL3008（apt 包未钉版本）有意不钉，理由在 Dockerfile 注释。

### 第 4、6 点（agent，直连，2026-11-30）

08 落地后复测。Dockerfile 已是最终形态：`ARG BIN=cfsolve-server`、`cargo build --release --locked --features server --bin cfsolve-server`，
与 `Cargo.toml` 的 `[[bin]] name = "cfsolve-server"` / `required-features = ["server"]` 一致，核实无误。
`main.rs` 用 `env!("CARGO_MANIFEST_DIR")` 定位 `profiles/`，builder 与 runtime 的 `WORKDIR` 都是 `/app`，所以编译期的
`/app/profiles` 与运行期一致——这是镜像能工作的前提，记下来以免有人改 `WORKDIR`。

**镜像与构建**（`docker build --no-cache -t cfsolve-server:05-smoke .`，同一台机器 12 核 / 9 GiB）

| 测量项 | 上次（`challenge` CLI） | 本次（`cfsolve-server`） |
| --- | --- | --- |
| 镜像体积 | 147.8 MiB（154 934 840 B） | **149.5 MiB（156 762 030 B）**，+1.7 MiB |
| strip 后二进制 | 19 313 872 B | **20 555 360 B**，+1.24 MB（axum / tracing-subscriber / schemars / subtle） |
| 冷构建墙钟 | 322 s | **381 s**（`cargo build` 步骤 300.6 s，cargo 自报 `Finished … in 4m 47s`；apt 两步 69 + 29 s） |
| 分层 | base 85.3 + apt 9.67 + bin 19.3 + profiles 0.7 MB | base 85.3 + apt 9.67 + bin **20.6** + profiles 0.7 MB（只有二进制层变了） |

体积差完全来自二进制本身；多出来的 ~60 s 冷构建在 `cfsolve-server` 这个 crate 的 `codegen-units = 1` 上（server feature 多拉了
几个 crate 且 `src/server/` 全部编进同一个 crate）。镜像 `cfsolve-server:05-smoke`（`f86040866880`）留着。

**运行时布局核实**（镜像内 `docker run --rm --entrypoint sh`）：`/app/profiles/` 下 3 个 `*.json` + 3 个 `<name>/answers.json`
（`safari-26-ios/` 还多一个 `challenge-page-answers.json`），共 701 009 B，目录结构原样保留，`Browser::read` 的父目录查找成立。
`ldd` 命中 `libstdc++.so.6` / `libgcc_s.so.1` / `libm.so.6` / `libc.so.6`，无残留；uid 10001 下 `/app` 只读、`/data` 可写；镜像内无 `curl`、无 `*_PROXY`。

**env 对齐（第 4 点）**：`docs/deploy.md` 的表与 `src/server/config.rs` 逐一比对，**10 个变量名与默认值全部相等**：
`HOST=0.0.0.0`、`PORT=8080`、`DEFAULT_PROFILE=chrome-158-windows`、`MAX_CONCURRENCY=4`、`QUEUE_LIMIT=32`、
`QUEUE_TIMEOUT_MS=30000`、`SOLVE_TIMEOUT_MS=60000`、`LOG_LEVEL=info`、`CFSOLVE_SERVER_TOKEN=unset`、`DEBUG_ARTIFACTS_DIR` 未实现（留 07b）。
只差一点**补充**（不是错误）：`config.rs` 的合法范围 `MAX_CONCURRENCY 1–1024`、`QUEUE_LIMIT 0–100000`、`QUEUE_TIMEOUT_MS 0–3600000` 表里没写。
拒启行为实测：`DEFAULT_PROFILE=nope` / `MAX_CONCURRENCY=0` / `SOLVE_TIMEOUT_MS=1000` / `QUEUE_LIMIT=abc` 都 exit 1 并点名变量。

**冒烟（第 6 点）**：`docker run -d --name cfsolve-smoke -p 18192:8080 -e DEFAULT_PROFILE=chrome-158-windows`，从宿主机 `curl`。

| 组 | 请求 | 状态码 | body 摘要 |
| --- | --- | --- | --- |
| 1 | `GET /` | 200 | 3 个 profile（`chrome-149-linux` / `chrome-158-windows` / `safari-26-ios`），`version`、`cfsolve_version`、**`cf_build` 字段存在**（值 `null`） |
| 1 | `GET /health` | 200 | `{"status":"ok"}` |
| 1 | `GET /ready` | 200 | `{"ready":true,"profiles_loaded":3,"queue_depth":0,"inflight":0}` |
| 2 | `proxy: ftp://x:1` | **400** | `invalid_proxy`，"the scheme must be http, https, socks5, or socks5h"，`details.field=proxy` |
| 2 | `proxy: direct`（真实解盾） | **200** | token 794 B（`{{SECRET_5g2q4w1p}}…`），`proxy_host=direct`，`attempts=1`，10.9 s |
| 2 | `proxy: http://127.0.0.1:1` | **502** | `upstream_unreachable`，`attempts=2`，`proxy_host=http://127.0.0.1:1`，`retryable=true` |
| 3 | `/clearance/from-response` 空 html | 400 | `missing_set_cookies`，`details.field=set_cookies` |
| 3 | `/turnstile {}` | 400 | `invalid_request`（`missing field url`；空 body 先过 JSON 反序列化，到不了 `proxy_required`，可接受） |
| 3 | `profile: nope` | 400 | `unknown_profile`，`details.available_profiles` 列出 3 个 |
| 4 | 鉴权（另起容器，`CFSOLVE_SERVER_TOKEN` 设置） | 见下 | `/health` `/ready` 无 token 仍 200；`GET /` 无 token **401**；`POST` 无 / 错 / `Basic` / 无 `Bearer` 前缀 全 **401** `unauthorized`；正确 token → 过鉴权，`{}` 落到 400 `invalid_request` |
| 5 | 真实解盾，`direct`，显式 `profile=chrome-158-windows` | **200** | token 794 B（`{{SECRET_rwx14bwc}}…`），`attempts=1`，12.4 s，**一次通过无需重试** |

**代理诚实冒烟结论：通过，无 bug。** `ftp://` 被 400 拦在 wreq 之前；`127.0.0.1:1` 是 **502 而不是 200**（若代理被跳过，它会和 `direct` 一样 200）。

**顺带验证了启动清 `*_PROXY`**（第 4 点要求，`main.rs` 的 `clear_proxy_env`）：往容器注入 `HTTPS_PROXY=http://127.0.0.1:9` + `https_proxy`，
启动日志 `cleared=2 names=["HTTPS_PROXY","https_proxy"]`；带正确 token 的 `direct` 解盾仍 **200** 出 token（11.0 s）；对照组显式
`proxy=http://127.0.0.1:9` 立刻 502（0.5 s），证明 `:9` 确实不可达、前一次 200 只能是直连。
注意 `/proc/<pid>/environ` 仍显示旧值——那是 Linux 的初始栈快照，`remove_var` 改的是进程内存里的 `environ` 数组，`/proc` 不反映；
**行为证据才是证据**，别拿 `/proc` 当反例。

**发现 1 个 bug（在 `src/`，本次未改，归属 08）**：`LOG_LEVEL` 不合法时**不拒启，而且服务静音**。`config.rs` 顶部承诺
「Bad values refuse to start with the variable named」，`main.rs` 也用 `logging::init(...).with_context(...)` 包了，但只对
`EnvFilter::try_new` 返回 `Err` 的输入生效。而 `EnvFilter` 把裸标识符当 **target 名**（`bogus` ≡ `bogus=trace`），语法合法，
于是只放行 target 恰好叫 `bogus` 的事件——结果：容器 `Up`、`/health` `/ready` 200、解盾照常，但 **`docker logs` 0 行**
（默认 `info` 下同样的请求序列是 22 行）。一个「看起来健康」且没有任何日志的服务，正是 `config.rs` 注释里说要避免的那种事故。

| `LOG_LEVEL` | 行为 |
| --- | --- |
| `bogus`、`info&&debug`、`"info "`（尾空格）、`debug ` | **启动成功，0 行日志**（bug） |
| `INFO`、`info,zzz=debug`、`cfsolve=trace` | 启动成功，4 行启动日志（正常） |
| `=debug`、`" "` | exit 1 `LOG_LEVEL … is not a filter directive`（正确拒启） |

复现：

```sh
docker run -d --name ll -p 18194:8080 -e LOG_LEVEL=bogus cfsolve-server:05-smoke; sleep 2
curl -s -o /dev/null -w '%{http_code}\n' http://127.0.0.1:18194/health     # 200
docker logs ll | wc -l                                             # 0  ← 应当是拒启 + exit 1
docker rm -f ll
```

建议修法（二选一，在 `src/server/logging.rs` 的 `init` 或 `config.rs`）：`EnvFilter::try_new` 之后用
`EnvFilter::add_directive`/`Directive::from_str` 解析同一字符串并要求它带 level（拒绝裸 target），或者更简单——**固定一个
`warn` 兜底层**：`registry().with(json).with(EnvFilter::try_new(format!("{level},warn"))…)`，这样任何 target 过滤都不会把
`warn/error` 全吞掉。顺带：`docs/deploy.md` 的 env 表应写明 `LOG_LEVEL` 是 `RUST_LOG` 语法、裸 target 等于只看该 target。

**其它观察（非 bug）**：`GET /` 的 `cf_build` 是 `null`（字段存在，契约要求的存在性满足；值要等 07 的构建元数据）。
第 3 组的 `/turnstile {}` 返回 `invalid_request` 而非 `proxy_required`，因为 serde 反序列化先于字段校验；deploy.md 冒烟注释里已写了「or invalid_request」。

**清理**：所有冒烟容器（`cfsolve-smoke` / `-auth` / `-loglevel` / `-loglevel2` / 一个未命名的 `LOG_LEVEL` 测试容器）已 `docker rm -f`；
镜像 `cfsolve-server:05-smoke` 与上次的 `cfsolve-server:05-pre` 保留。冒烟脚本与原始输出在宿主机 `/tmp/cfsolve-smoke/`（`cold.log`、`post.sh`），不入库。


### 06a 实测回填（agent，2026-11-30）

**06a 实测：02 §6 的「4 并发 = 4 × 0.25 GiB」外推成立（4 并发每 solve 增量 239 MiB，落在 188–243 区间上沿），但 2 GiB limit 的余量比公式算的小——内存不回落。** release 服务、`MAX_CONCURRENCY=4`、12 发后峰值 RSS **976 MiB**、结束后仍驻留 **915 MiB**；串行 5 发后驻留 474 MiB（基线 18 MiB）。这就是 02 §「未覆盖」里没量的「长跑 RSS 平台期」：glibc 不把页还给内核，RSS 停在历史最坏并发峰值附近并随运行次数缓慢爬升。

- `docs/deploy.md` §「`MAX_CONCURRENCY` is derived from the memory limit」的公式 `floor((mem − 0.02) / (0.25 × 1.3))` 把 1.3 当「一次取消尾巴」，**没算平台期**；按实测应把平台期系数提到 ≈ 4（= 峰值/单次），即 2 Gi → `MAX_CONCURRENCY=4` 仍可装（976 MiB + 尾巴 225 ≈ 1.2 GiB），但公式给的「上限 6」不能再按 6 用。
- **8 并发**按每 solve 239 MiB 外推峰值 ≈ 1.93 GiB，叠平台期 + 一次尾巴**大概率越 2 Gi**；未跑（9 GiB 机器上另有会话占 ~4 GiB，留给用户决定）。harness `curve --concurrency 8` 已支持，超 2 Gi 会打 WARNING。
- 对 Dockerfile 的含义：`--memory 2g` 下 `MAX_CONCURRENCY=4` **不用改**；要上 8 并发就得 `--memory 4g`。两者仍须同处改（本工单第 4 点）。

数据与命令：`research/06a-harness.md` §5。
