# 交付一个可部署的 cfsolve-server 容器镜像

Type: task
Status: open
Blocked by: 04a, 08

## Question

「能部署」是终点的一部分。本仓库的构建很重：`rust-toolchain.toml` 钉了 1.98.0，并且需要
CMake、C/C++ 编译器、libclang、Git，因为要打补丁并编译 BoringSSL（`vendor/btls-sys`）。
`libclang` 只在 builder 阶段需要，运行阶段不链接。

**第 1–3 点可以提前做**（Dockerfile 骨架、构建耗时基线），不必等 04a/08；第 4、6 点等。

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
