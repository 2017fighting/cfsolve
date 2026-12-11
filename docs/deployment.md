# 部署 cfsolve-server

面向运维。目标是「一个容器、一个端口、全部配置走环境变量」。调用方式见
[`docs/client-guide.md`](client-guide.md)，完整契约见 [`docs/api/API.md`](api/API.md)。

## 它是什么

`cfsolve-server` 是一个无状态的 HTTP 服务：收一个 URL（或调用方已经抓到的挑战页）和一个代理，
返回 Cloudflare 的 **turnstile token** 或 **cf_clearance**。它不启动浏览器，单次解盾 8–20 秒、
峰值内存 ~250 MiB，没有外部依赖（无数据库、无 Redis）。

无状态意味着：**每个请求都自带 `proxy` 与 `profile`**，服务不保存任何跨请求的东西；
可以任意水平扩副本，但「同一代理串行」只在单个副本内成立（见下）。

## 镜像

正式镜像由 GitHub Actions 在推送 `v*` tag 时构建并发布到 GHCR（`.github/workflows/release.yml`）：

```sh
docker pull ghcr.io/2017fighting/cfsolve-server:0.2.3      # 与 git tag v0.2.3 对应
docker pull ghcr.io/2017fighting/cfsolve-server:latest    # 最近一次正式版（预发布版不打 latest）
```

只发布 `linux/amd64`。发版流程：`scripts/bump_version.py <version>` 一次改好 `Cargo.toml`、
`Cargo.lock` 和 docs 里引用的版本号（同一份清单，见脚本），提交到 master，然后
`git tag v<version> && git push origin v<version>`——tag 必须与 `Cargo.toml` 的版本**逐字相等**，
否则 workflow 直接失败，不出镜像。发版后（可选）抽查镜像内 `profiles/*/answers.json` 的 `reference`
等于二进制编译进来的 `REFERENCE.digest`。

也可以本地构建：

```sh
docker build -t cfsolve-server:0.2.3 .
```

- 两阶段构建，运行阶段 `debian:bookworm-slim`，镜像 **149.5 MiB**。
- 冷构建约 **5–6 分钟**（要编译 BoringSSL）；之后有 BuildKit cache mount，改一行源码 15–20 秒。
- 境外构建加 `--build-arg CARGO_REGISTRY_MIRROR=sparse+https://index.crates.io/`
  （默认是 rsproxy 国内镜像）。
- 三份浏览器 profile 烘焙在镜像里（`/app/profiles/`），**不要挂载覆盖**：服务启动时校验它们，
  `GET /` 列出的 profile 必须与实际能加载的一致。

详细测量（体积分层、构建耗时、为什么不用 alpine/distroless）在
[`docs/deploy.md`](deploy.md)。

### 不用 Docker：CentOS 7 裸机 + supervisor

生产镜像的二进制**不能**拷出来直接跑在 CentOS 7 上（它要 glibc 2.38 / libstdc++ CXXABI 1.3.9）。
要用 `Dockerfile.centos7` 另编一份（构建方法与原因见 [`deploy.md` «CentOS 7 裸机构建»），得到
`cfsolve-server-centos7-x86_64.tar.gz`：已 strip 的二进制 + `profiles/`。

2026-11-30 在一台 CentOS 7.9 上按下面的布局部署，supervisor 托管（机器上已有宝塔的 supervisor，
配置在 `/etc/supervisord.d/*.conf`，日志在 `/home/log/`）。三个文件的副本在仓库 `deploy/` 下
（`supervisord-cfsolve.conf`、`cfsolve-run.sh`、`cfsolve.env.example`，token 已抹掉）：

```
/opt/cfsolve/
├── cfsolve-server      二进制（20 MB）
├── profiles/           profile 目录，PROFILES_DIR 指到这里
├── env                 环境变量，mode 600 —— token 在这里
└── run.sh              supervisor 的 command：. ./env && exec ./cfsolve-server
/etc/supervisord.d/cfsolve.conf
/home/log/cfsolve.stdout.log   服务自己的 JSON 日志行（stderr 合并进来）
```

`run.sh` 这一层是为了 **token 不进 supervisor 配置、不进命令行**（`ps` 里只有 `/opt/cfsolve/cfsolve-server`）：

```sh
# /opt/cfsolve/env
CFSOLVE_SERVER_TOKEN=<openssl rand -hex 24>
PROFILES_DIR=/opt/cfsolve/profiles
HOST=0.0.0.0            # 对外监听；只给本机用就改回 127.0.0.1。没有 token 的请求一律 401
PORT=8080
MAX_CONCURRENCY=4
LOG_LEVEL=info
```

```ini
; /etc/supervisord.d/cfsolve.conf
[program:cfsolve]
command=/opt/cfsolve/run.sh
directory=/opt/cfsolve
process_name=%(program_name)s_%(process_num)02d
numprocs=1
autostart=true
autorestart=true
startsecs=5
startretries=3
stopsignal=TERM         ; 服务收到 TERM 会取消在途 solve（≤3 s）再退出
stopwaitsecs=15
redirect_stderr=true
stopasgroup=true
killasgroup=true
stdout_logfile=/home/log/cfsolve.stdout.log
stdout_logfile_maxbytes=20MB
stdout_logfile_backups=5
```

```sh
supervisorctl reread && supervisorctl update cfsolve    # 首次
supervisorctl status cfsolve:                          # cfsolve:cfsolve_01  RUNNING
supervisorctl tail -f cfsolve stderr                   # 看启动日志：profiles loaded and verified → listening
curl -s localhost:8080/health                          # {"status":"ok"}；/ready 看 profiles_loaded
# 改了 /opt/cfsolve/env 之后：supervisorctl restart cfsolve:（env 只在启动时读，update 不会重启）
# 注意带冒号的 `cfsolve:` 是组、`cfsolve:cfsolve_01` 是进程；裸 `cfsolve` 在这台机器的 supervisor 3.x 上
# 被当成进程名，报 ERROR (no such process)。
```

验收时做了三件事，都过：`kill -9` 进程后 supervisor 自动拉起（新 pid）；`supervisorctl restart` 正常；
不带 token `401`、带 token `200`。

- **`PROFILES_DIR` 必须设**：二进制里写死的是编译机的 `/app/profiles`。
- 内存按 [资源与并发](#资源与并发两个数要一起定) 算：那台机器 free 可用 ~6 GiB、4 核，`MAX_CONCURRENCY` 保持默认 **4**；
  swap 已满、根分区只剩 6 GB，别开 `DEBUG_ARTIFACTS_DIR`。
- 机器上若有 `HTTP_PROXY` 之类，服务启动时会自己清掉（启动日志 `cleared proxy environment variables`）。
- 没有容器的内存保护：supervisor 本身不限内存，`MAX_CONCURRENCY` 就是唯一的闸。要硬限制就用
  systemd 而不是 supervisor（`MemoryMax=2G` + `Restart=on-failure`），或给进程加 `ulimit -v`。
- 监听在 `0.0.0.0:8080`，机器的防火墙没开（firewalld not running、iptables 无 DROP），所以这个端口对公网直接可达。
  唯一的闸是 token；不要把 `env` 里的 token 贴到任何公开的地方。
- 升级：新 tar 包解到 `/opt/cfsolve`（覆盖二进制和 `profiles/`，**不要动 `env` 和 `run.sh`**），然后
  `supervisorctl restart cfsolve:`。

## 最小启动

```sh
docker run -d --name cfsolve \
  -p 8080:8080 \
  -e CFSOLVE_SERVER_TOKEN="$(openssl rand -hex 24)" \
  cfsolve-server:0.2.3
```

起来后：

```sh
curl -s localhost:8080/health     # {"status":"ok"}           活着
curl -s localhost:8080/ready      # {"ready":true,...}        profile 加载好了
curl -s localhost:8080/           # 版本 + 可用 profile + 各自的 User-Agent
```

## 资源与并发：两个数要一起定

每次解盾**峰值 ~250 MiB**，瓶颈是内存不是 CPU（平均只吃 0.3 核）。两个参数必须匹配：

| 环境变量 | 含义 |
| --- | --- |
| `MAX_CONCURRENCY` | 同时在解的数量。默认 **4** |
| 容器 memory limit | 硬上限。默认配 **2 GiB** |

关系是 `MAX_CONCURRENCY ≤ floor((内存 GiB − 0.1) / 0.4)`：

| memory limit | `MAX_CONCURRENCY` | CPU request / limit | 吞吐（每分钟） |
| --- | --- | --- | --- |
| 1 GiB | 2 | 0.5 / 2 | ~8–12 |
| **2 GiB（默认）** | **4** | 1 / 4 | ~16–24 |
| 4 GiB | 8–10 | 2 / 8 | ~32–48 |

实测数字（06a 的并发曲线，release 构建）：

- 串行 5 发后驻留 **474 MiB** 不回落（分配器保留），4 并发峰值 **976 MiB**。
- 所以 `0.4 GiB/并发` 是**含驻留**的经验值，比纯峰值的 0.25 保守。
- 超时后反混淆还会在后台跑 1–3 秒、多占一份内存——这是 `MAX_CONCURRENCY` 不能贴着上限配的原因。

**不要**把 `MAX_CONCURRENCY` 设成内存能撑住的最大值再往上调：队列（下面）就是为削峰存在的，
多排一会儿比 OOMKill 强。

### 队列

| 环境变量 | 默认 | 含义 |
| --- | --- | --- |
| `QUEUE_LIMIT` | 32 | 最多多少个请求在排队。满了立刻回 `429 queue_full` + `Retry-After` |
| `QUEUE_TIMEOUT_MS` | 30000 | 排队超过这个时长还没拿到槽位 → `503 queue_timeout`（没开始解，重发无副作用） |

默认 4 并发 × 12 秒/次 ≈ 每分钟 20 次；队列 32 ≈ 1.5 分钟的积压缓冲。

### 同一代理串行

同一个 `proxy`（按 `scheme://host:port` 去凭据比较）上的请求**排队串行**，不同代理并行。
这是故意的：同一出口 IP 并发解盾容易被 Cloudflare 盯上。

两个后果：

- 用**随机代理网关**（同一 `host:port`、每次连接换 IP）的调用方，所有请求会被串成一条队。
  这是预期行为；要并发就给不同的网关地址。
- **多副本时串行只在副本内成立**。两个副本可能同时对同一代理解盾。要严格串行就得按代理
  做一致性路由（Ingress 按 header 分流），否则就接受这个风险。

## 全部环境变量

| 变量 | 默认 | 范围 | 说明 |
| --- | --- | --- | --- |
| `HOST` | `0.0.0.0` | — | 监听地址 |
| `PORT` | `8080` | 1–65535 | 监听端口 |
| `CFSOLVE_SERVER_TOKEN` | 未设 | — | Bearer 鉴权。**未设 = 不鉴权**（启动日志有 WARN）；设了则缺/错 token → `401`。`/health` `/ready` `/metrics` 不需要 |
| `DEFAULT_PROFILE` | `safari-26-ios` | — | 请求省略 `profile` 时用哪个。启动时校验，不合法直接拒启 |
| `MAX_CONCURRENCY` | `4` | 1–1024 | 见上 |
| `QUEUE_LIMIT` | `32` | 0–100000 | 见上。`0` = 不排队，满了立刻 429 |
| `QUEUE_TIMEOUT_MS` | `30000` | 0–3600000 | 见上 |
| `SOLVE_TIMEOUT_MS` | `60000` | 35000–180000 | 单次解盾预算（请求的 `max_timeout` 可覆盖）。下限 35 秒是因为底层每个 HTTP 请求就有 30 秒硬超时 |
| `LOG_LEVEL` | `info` | — | 日志过滤。每一段都必须带级别：`info`、`info,cfsolve=debug`。**裸标识符会拒启**（否则服务静音运行） |
| `DEBUG_ARTIFACTS_DIR` | 未设 | — | 设了才允许请求带 `debug: true` 落盘调试产物（每次 ~8 MB、41 个文件）。挂到 `/data` |
| `DEBUG_ARTIFACTS_KEEP` | `20` | 1–1000 | 环形保留最近 N 次。20 × 8 MB ≈ 160 MB 磁盘 |
| `PROFILES_DIR` | 编译机的 `/app/profiles` | — | 内置 profile 目录。**镜像里不用设**；裸机跑二进制（CentOS 7 构建见 [`deploy.md`](deploy.md)）必须设成解包后的 `profiles/`，否则启动报 `reading /app/profiles: No such file or directory` |

任何变量不合法（类型错、越界）→ **拒绝启动**，stderr 点名变量。这是故意的：错配的服务
不该看起来健康。

### 代理相关的两条硬规则

1. **服务不读 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY`**。启动时清掉它们（日志记 `cleared`），
   所以别指望用环境变量给服务配代理——代理是**每个请求**的参数。原因：`cf_clearance` 绑 IP，
   走了隐藏代理后交回的 cookie 对调用方无用。
2. **`proxy` 是必填字段**，直连也要显式写 `"direct"`。同样是让调用方明确自己的出口。

## 安全

```sh
docker run -d --name cfsolve \
  -p 127.0.0.1:8080:8080 \
  --read-only --tmpfs /tmp:noexec,nosuid,size=16m \
  --memory 2g --memory-swap 2g --cpus 4 \
  --security-opt no-new-privileges --cap-drop ALL \
  -e CFSOLVE_SERVER_TOKEN=… \
  cfsolve-server:0.2.3
```

镜像以 uid 10001 运行，根文件系统只读，唯一可写路径是 `/data`（只在开调试产物时用）。

**一定要设 `CFSOLVE_SERVER_TOKEN`**，哪怕只在内网。这个服务会**从本机 IP 发任意请求**
（代理由调用方传），没有鉴权就是一个 open relay。Kubernetes 对应：

```yaml
resources:
  requests: { cpu: 1, memory: 1Gi }
  limits:   { cpu: 4, memory: 2Gi }
securityContext:
  runAsNonRoot: true
  runAsUser: 10001
  readOnlyRootFilesystem: true
  allowPrivilegeEscalation: false
  capabilities: { drop: ["ALL"] }
readinessProbe: { httpGet: { path: /ready }, periodSeconds: 5 }
livenessProbe:  { httpGet: { path: /health }, periodSeconds: 10 }
```

探针按状态码判：`/health` 恒 200，`/ready` 就绪 200 / 未就绪 503。

## 出网要求

容器要能**直连** `challenges.cloudflare.com`（Turnstile 与挑战脚本都在那里）与目标站点——
或经由请求里传的代理。没有代理参数的请求走容器自己的出口，所以：

- 机房 IP 通常能过 managed challenge，但 **Turnstile 对 IP 信誉打分**，机房 IP 可能在
  siteverify 时被判低分。需要高成功率的 Turnstile 用住宅代理（在请求里传）。
- 代理凭据永远只在请求体里，不进日志（日志只记去凭据的 `proxy_host`）。

## 上游同步与自动发版

`.github/workflows/sync-upstream.yml` 每天 03:17 UTC 跑一次（也可 `workflow_dispatch` 手动触发）：

1. `git fetch upstream master`；`upstream/master` 已经是祖先就结束，什么都不做。
2. `git merge` 它。`profiles/`、`src/stage2/reference.json`、`src/stage2/reference.rs` 这三个路径
   **整份取上游**并断言与 `upstream/master` 逐字相同（它们本就是上游的文件，逐 hunk 合并会把旧
   reference 的值掺进新 answers，而且产物仍能解析）。
3. 这三个路径**之外**有冲突 → 停手，开一个固定标题的 issue「Upstream sync needs a human」，什么
   都不推。那种冲突意味着上游动了库的内部实现（大改动），必须人来看。
4. 干净且 `clippy` + `cargo test` 绿 → 推 `master`，用 `scripts/bump_version.py` 把 patch 版号 +1
   （`Cargo.toml`、`Cargo.lock` 和 docs 一起），推 `v*` tag，再显式触发 `release.yml`（用
   `GITHUB_TOKEN` 推的 tag 不会自动触发另一个 workflow）。镜像由此出现在 GHCR。

因为这一步是自动的，**没有哪次发版经过联网实测**。冒烟因此从「发布前」党到「部署前」：已经发出去
的镜像没人用过不要紧，`docs/deployment.md` 里钉的是具体版本，运行中的服务不会自己变。上线前把下面
这份冒烟跑一遍即可。决定与实测见
[`docs/adr/0003`](adr/0003-upstream-sync-takes-data-files-wholesale.md)。

## 发版前冒烟

换镜像（升版本）之前跑一遍，**三分钟**。完整脚本在 [`docs/deploy.md` 冒烟一节](deploy.md#smoke-test-ticket-05-6)，
关键是这四条：

```sh
H=http://127.0.0.1:8080; post() { curl -sS -w ' %{http_code}\n' -H 'Content-Type: application/json' -d "$2" "$H$1"; }

# 1. 代理诚实：未知 scheme 必须被拒，不可达代理必须失败而不是静默直连
post /turnstile '{"url":"https://debug.challenges.cloudflare.com/","sitekey":"0x4AAAAAAA","page_source":"blank","proxy":"ftp://x:1"}'
#   → 400 invalid_proxy
post /turnstile '{"url":"https://debug.challenges.cloudflare.com/","sitekey":"0x4AAAAAAA","page_source":"blank","proxy":"http://127.0.0.1:1"}'
#   → 502 upstream_unreachable。若返回 200，代理被跳过了，是 bug

# 2. 真解一次（sitekey 从 debug 页现取）
SITEKEY=$(curl -s https://debug.challenges.cloudflare.com/ | grep -o '0x4[A-Za-z0-9_-]\{20,\}' | head -1)
post /turnstile "{\"url\":\"https://debug.challenges.cloudflare.com/\",\"sitekey\":\"$SITEKEY\",\"page_source\":\"blank\",\"proxy\":\"direct\"}"
#   → 200 + token。约 1/3 概率撞连接抖动（502），重试一次即可

# 3. 指标
curl -s $H/metrics | grep -c '^# TYPE'      # → 9
```

## 可观测性

| 东西 | 哪里 |
| --- | --- |
| 存活 | `GET /health` |
| 就绪 | `GET /ready` → 200/503，body 带 `queue_depth` / `inflight` |
| 指标 | `GET /metrics`，Prometheus 文本格式，同端口不鉴权 |
| 日志 | stdout，每行一个 JSON 对象 |

**日志**字段固定：`timestamp` / `level` / `request_id` / `kind` / `profile` / `proxy_host` /
`status` / `duration_ms` / `queue_wait_ms` / `attempts` / `code` / `error_chain`。每次解盾
每个 stage 一行 + 结束一行摘要。代理凭据、token、`cf_clearance` 的值、页面 HTML **不进日志**。
调用方传的 `X-Request-Id` 透传到日志与响应头，用它把两边日志对上。

**指标**九个，三个值得单独说：

- `cancelled_inflight`：已超时但后台还在跑的解盾数。它 ≠ 0 时内存没释放，**别只看 `inflight`**。
- `upstream_build_info{build="…"}`：本副本最近见到的 Cloudflare 脚本构建号。它变了 =
  CF 换了构建，可能需要重新采 profile。
- `solve_batch_failures_total`：100 ms 内多个请求同时 `upstream_unreachable` 的次数。
  实测并发下连接抖动是同步的，告警要按「轮」算不是按「次」。

**告警口径**（两类事件该发给不同的人）：

| 信号 | 含义 | 谁处理 |
| --- | --- | --- |
| `unsupported_challenge` 出现**新的** message 指纹 | CF 换了构建，profile/库要升级 | 运维 |
| `not_a_challenge_page` + 源站 5xx | 代理 IP 被风控 | 调用方 |
| canary（见下）失败 | 主动探测到的失效 | 运维，比被动计数早 |

`unsupported_challenge` 按 message 指纹计数而不是按总量——总量会被正常的概率波动
触发误报。用 `examples/acceptance_harness canary` 定时打一次 widget + 一次 challenge page，
失败即告警：

```sh
cargo build --release --features server --example acceptance_harness
./target/release/examples/acceptance_harness canary --base-url http://cfsolve:8080
```

## 排错速查

| 现象 | 先看 |
| --- | --- |
| 启动就退，stderr 点名某变量 | 改那个变量。全部变量与范围见上表 |
| `/ready` 503 | profile 加载失败。看启动日志的 `profiles loaded and verified` 之前那行 |
| 调用方拿到的 `cf_clearance` 用不了 | ① 调用方后续请求的 UA 是否**逐字**等于响应里的 `user_agent`；② 是否从**同一出口**发出；③ 代理是不是每次换 IP 的网关 |
| 大量 `upstream_unreachable` | 代理本身。看 `proxy_host` 是不是同一个；单代理连续失败就换 |
| 大量 `solve_timeout` | `max_timeout` 给太小（低于 35 秒会被抬到 35），或并发下排队——看 `queue_wait_ms` |
| `unsupported_challenge` | 看日志里 `error_chain` 的开头：提到 `build` 或 `orchestrator` → CF 换构建；提到 `record … field not found` → 程序分析失败，服务已内部重试过，原样重发一次 |
| 内存涨到 limit 但 `inflight` 是 0 | 分配器驻留，正常；看 `cancelled_inflight` 排除尾巴。峰值在 2 倍 `MAX_CONCURRENCY` × 250 MiB 内都不用管 |
