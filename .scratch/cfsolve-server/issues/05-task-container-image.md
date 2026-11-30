# 交付一个可部署的 cfsolve-server 容器镜像

Type: task
Status: open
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
