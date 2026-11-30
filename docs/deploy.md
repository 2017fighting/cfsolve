# 构建测量与镜像内部

这是 ticket 05 的**构建笔记**：镜像怎么分层、体积与耗时的测量方法、运行时布局的依据。
**部署请看 [`deployment.md`](deployment.md)，调用请看 [`client-guide.md`](client-guide.md)。**
本文的数字是 2026-11-30 在下文「Build baseline」描述的那台机器上量的；标 **measured** 的是跑过的，
标 **未测** 的没跑。

## Summary

| Item | Value | Source |
| --- | --- | --- |
| Dockerfile | `Dockerfile` at the repository root, two stages (`builder` → `runtime`); `Dockerfile.centos7` is the bare-metal CentOS 7 variant (builder only, see «CentOS 7 裸机构建») | measured |
| Build context exclusions | `.dockerignore` | measured |
| Image (runtime stage) | `debian:bookworm-slim` + `ca-certificates` + `libstdc++6` + binary + `profiles/` | measured |
| Image size | **149.5 MiB** with `cfsolve-server` (156 762 030 B); the earlier `challenge`-CLI build was 147.8 MiB | measured |
| Release binary, stripped | **20.6 MB** (`cfsolve-server`); the CLI was 19.3 MB | measured |
| `profiles/` in image | 701 009 B, 3 profiles (`chrome-149-linux`, `chrome-158-windows`, `safari-26-ios`) | measured |
| Cold build (no cache at all) | **381 s** wall for `cfsolve-server` (322 s for the CLI build) | measured |
| Incremental build, one line in `src/` changed | **~13–19 s** with the BuildKit cache mount; **271 s** without it | measured |
| Fully cached rebuild (nothing changed) | < 1 s | measured |
| Binary in image | `cfsolve-server` (`ARG BIN`, `--features server`) | measured |

## Image shape

```
┌─ builder  rust:1.98.0-bookworm ──────────────────────────────────────────────┐
│ apt: cmake, clang, libclang-dev (gcc, g++, make, git, python3 already in)    │
│ ~/.cargo/config.toml → crates.io mirror (rsproxy sparse)                     │
│ cargo build --release --locked --bin challenge     ← cache mount /app/target │
│ strip → /cfsolve-server ; profiles/ → /out/profiles                           │
└──────────────────────────────────────────────────────────────────────────────┘
                       │ COPY --from=builder (two files trees only)
┌─ runtime  debian:bookworm-slim ─────────────────────────────────────────────┐
│ apt: ca-certificates, libstdc++6       (91 packages total)                   │
│ /usr/local/bin/cfsolve-server   19.3 MB  root:root 0755                      │
│ /app/profiles/                  0.7 MB   root:root  read-only                │
│ /data                           empty, owned by uid 10001 (artifacts mount)  │
│ USER 10001 · EXPOSE 8080 · ENTRYPOINT /usr/local/bin/cfsolve-server          │
└──────────────────────────────────────────────────────────────────────────────┘
```

Why these choices (ticket 05 §1):

- **`debian:bookworm-slim` over distroless/alpine.** The binary is glibc-linked
  (`ldd`: `libstdc++.so.6`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`). Alpine would need
  musl and a full cross toolchain for BoringSSL; distroless would work but buys ~20 MB at the
  cost of no shell for debugging. Both builder and runtime are Debian 12 / **glibc 2.36**
  (`2.36-9+deb12u14`), so no sysroot or older-glibc trick is needed.
- **BoringSSL is static.** `btls-sys` emits `cargo:rustc-link-lib=static=crypto` / `ssl`
  (`vendor/btls-sys/build/main.rs:731-732`). Nothing crypto-related is installed at runtime.
- **libclang is build-time only.** bindgen 0.72 dlopens `libclang.so` while generating
  bindings; it is not linked into the ELF. Verified: `clang` / `cmake` / `gcc` / `python3` /
  `git` / `cargo` are all absent from the runtime image.
- **`profiles/` is baked, not mounted.** `Browser::read` resolves `answers.json` relative to
  the profile JSON's parent directory (`src/browser.rs:144`), so `profiles/<name>.json` and
  `profiles/<name>/` must travel together; the image keeps that layout under `/app/profiles/`.
  The server reads every built-in profile at startup and refuses to start if any fails,
  which only makes sense if the set is fixed by the image. Mounting would re-introduce
  "listed in `GET /` but not actually loadable".
- **Read-only root filesystem is viable.** Nothing writes at runtime by default: `Options.sink`
  is `None` (`Discard` never writes, `src/session/sink.rs:16-24`), and the only `fs` calls on
  the solve path are the one-time profile reads. Verified in the image: as uid 10001 only
  `/data` is writable. Mount `DEBUG_ARTIFACTS_DIR` (ticket 07b) at `/data` when capture is on.

## Build

Requirements on the build host: Docker ≥ 23 (BuildKit; the `# syntax=docker/dockerfile:1.7`
directive and `--mount=type=cache` need it). Nothing else: the toolchain, cmake and clang live
in the builder stage. The build needs network access for the rsproxy mirror (~300 crates,
first build only) and for `apt`; **not** for BoringSSL sources (vendored in-tree, 1435 tracked
files, not a submodule).

```sh
# Production image (ARG BIN defaults to cfsolve-server)
docker build -t cfsolve-server:0.1.0 .

# Override the registry mirror (default: rsproxy, sparse). Use the upstream index outside
# mainland China:
docker build --build-arg CARGO_REGISTRY_MIRROR=sparse+https://index.crates.io/ -t cfsolve-server:dev .

# Multi-arch (the base images publish linux/amd64 and linux/arm64):
docker buildx build --platform linux/amd64,linux/arm64 -t cfsolve-server:dev --push .
```

`.dockerignore` keeps the context to what the build needs (`Cargo.toml`, `Cargo.lock`,
`rust-toolchain.toml`, `src/`, `vendor/`, `examples/`, `profiles/`). `examples/` must stay:
`Cargo.toml` declares `[[example]] name = "solver_profile"`, and cargo refuses to parse the
manifest unless `examples/solver_profile.rs` exists, even for `cargo build --bin` (found by
the first real build).

### Build baseline

How the numbers in the Summary were produced, so they can be re-measured on the same terms:

```sh
# Cold: no layer cache, empty cache mount. WALL_SECONDS is the number to record.
/usr/bin/time -f 'WALL_SECONDS=%e MAX_RSS_KB=%M' \
  docker build --progress=plain --no-cache -t cfsolve-server:cold . 2>&1 | tee cold.log

# Per-step timing (cargo's own figure, e.g. "Finished `release` profile ... in 4m 25s"):
grep -E 'Finished|DONE [0-9]+\.[0-9]s' cold.log | grep -v 'DONE 0\.'

# Incremental: change one line under src/ (anything), build again without --no-cache.
/usr/bin/time -f 'WALL_SECONDS=%e' docker build --progress=plain -t cfsolve-server:incr . 2>&1 | tee incr.log

# Sizes:
docker image inspect cfsolve-server:cold --format '{{.Size}}'          # bytes
docker history cfsolve-server:cold --format '{{.Size}}\t{{.CreatedBy}}' # per layer
docker run --rm --entrypoint sh cfsolve-server:cold -c 'ls -l /usr/local/bin/cfsolve-server'
```

Host for the measured run: 12 cores, 9 GiB RAM, Docker 29.10.1 (server 29.9.2, overlayfs,
BuildKit), `/var/lib/docker` on NVMe. Layer breakdown of the 147.8 MiB: base 85.3 MB, apt
9.67 MB, binary 19.3 MB, profiles 0.7 MB.

| Scenario | Wall | cargo step | Notes |
| --- | --- | --- | --- |
| Cold, no cache mount | 322 s | 278 s (4m 25s) | apt 37 s, rustup downloads `clippy`+`rustfmt` because `rust-toolchain.toml` lists them |
| Cold, cache mount, empty volume | 324 s | 268 s (4m 17s) | identical within noise |
| `src/lib.rs` +1 blank line, **no** cache mount | 271 s | ~265 s | every dependency recompiled: the `RUN cargo build` layer sits after `COPY src` |
| `src/lib.rs` +1 blank line, **with** cache mount | **18.5 s** (`/usr/bin/time`) / 12.7 s (BuildKit step) | 3.2–4.9 s | the only recompiled crate is `cfsolve` |
| Nothing changed | < 1 s | — | all layers `CACHED` |

So the cache mount is what makes iteration on 08 bearable; it does not change the cold cost.
The cold cost itself is dominated by `cfsolve`'s own `codegen-units = 1` release build
(~160 s of the 278 s: `Compiling cfsolve` starts at 115 s, finishes at 278 s) and by BoringSSL +
bindgen (~35 s → 110 s). **未测**: a `cargo-chef`-style dependency pre-build layer, which
would cut the "changed Cargo.toml" case but not the two cases above.

## Runtime layout

| Path | Owner | Mode | Purpose |
| --- | --- | --- | --- |
| `/usr/local/bin/cfsolve-server` | root | 0755 | the ELF (ENTRYPOINT) |
| `/app/profiles/*.json`, `/app/profiles/*/` | root | 0644/0755 | baked profiles, read once at startup |
| `/data` | uid 10001 | 0755 | only writable path; mount point for `DEBUG_ARTIFACTS_DIR` |
| uid | 10001 (`cfsolve`, no shell) | — | satisfies `runAsNonRoot` |

Minimal `docker run` (see `deployment.md` for the full set of knobs):

```sh
docker run --rm \
  --name cfsolve-server \
  -p 8080:8080 \
  --read-only \
  --tmpfs /tmp:noexec,nosuid,size=16m \
  --memory 2g --memory-swap 2g --cpus 4 \
  --security-opt no-new-privileges \
  --cap-drop ALL \
  -e HOST=0.0.0.0 -e PORT=8080 \
  -e MAX_CONCURRENCY=4 \
  -e DEFAULT_PROFILE=chrome-158-windows \
  cfsolve-server:dev
```

Kubernetes-equivalent resources (02 §6):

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
```

### `MAX_CONCURRENCY` is derived from the memory limit

From 02 §6. Per-solve peak RSS is 243 MiB ≈ 0.25 GiB (challenge path); the 1.3 factor is the
cancellation tail (`deep_stack` is a detached OS thread that keeps running ≤ 3 s and holds up
to one more solve's memory); 0.02 GiB is the process baseline.

```
MAX_CONCURRENCY = floor((mem_limit_GiB − 0.02) / (0.25 × 1.3))
                = floor((mem_limit_GiB − 0.02) / 0.325)
```

| memory limit | formula | `MAX_CONCURRENCY` | request | cpu request / limit |
| --- | --- | --- | --- | --- |
| 1 Gi | floor(0.98 / 0.325) = 3 | 3 | 512Mi | 0.5 / 2 |
| **2 Gi (default)** | floor(1.98 / 0.325) = 6 → **4** | **4** | 1Gi | 1 / 4 |
| 4 Gi | floor(3.98 / 0.325) = 12 | 12 † | 2Gi | 2 / 8 |

† 02 §6 flags that anything above 6 needs a soak test first (long-run RSS plateau unknown).

At 2 Gi the formula's ceiling is 6; the default is the conservative **4** from 02 §6 so that
one cancellation tail plus allocator retention never meets the limit. Ticket 05 §4 requires the
two to be set **in one place**: today that one place is the deployer's manifest (the
`--memory` / `resources.limits.memory` and `MAX_CONCURRENCY` above). The Dockerfile sets
**neither** on purpose, so they cannot drift independently inside the image. When a Helm chart
or compose file is added it should compute one from the other, not accept both as inputs.

### Proxy environment variables must be cleared at startup

wreq inherits `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` (and lowercase) when `proxy = None`
(`vendor/wreq/src/proxy/matcher.rs:184-186`). In a container that inherits them from the
orchestrator, a direct-connect solve would silently leave through a hidden proxy and the
`cf_clearance` it returns (bound to IP + UA) would be useless to the caller. Therefore:

- Ticket 08 clears them in `main()` before the first solve (`std::env::remove_var` for both
  cases of each of the six names).
- The Dockerfile does **not** set `ENV HTTP_PROXY=…` or similar, and deployers must not inject
  them via `envFrom` from a shared ConfigMap. If a platform injects them anyway, the
  startup-time clear is the backstop.
- `NO_PROXY` is harmless and left alone.

## Environment variables

Names and defaults match `src/server/config.rs` (tickets 08, 10).

| Variable | Default | Unit | Meaning | Where decided |
| --- | --- | --- | --- | --- |
| `HOST` | `0.0.0.0` | — | Listen address | 05 §4 |
| `PORT` | `8080` | — | Listen port (matches `EXPOSE`) | 05 §4 |
| `DEFAULT_PROFILE` | `chrome-158-windows` | — | Profile used when a request omits `profile`; must pass `Browser::read` + `verify` at startup, else the server refuses to start | 04a item 7, 08 (d) |
| `MAX_CONCURRENCY` | `4` | solves | In-flight solves per replica; **derive from memory limit**, see above | 02 §6, 05 §4 |
| `QUEUE_LIMIT` | `32` | requests | Bounded wait queue; beyond it → `429 queue_full` + `Retry-After` | 02 §6, 04b item 4 |
| `SOLVE_TIMEOUT_MS` | `60000` | ms | Default per-solve timeout (request `max_timeout` overrides); clamped 35 000–180 000 | 02 §6, 04a item 8 |
| `QUEUE_TIMEOUT_MS` | `30000` | ms | Max time a request may wait in the queue → `503 queue_timeout` | 02 §6, 04b item 4 |
| `LOG_LEVEL` | `info` | — | `RUST_LOG`-style filter for the JSON logs. Every directive must name a level (`info`, `info,cfsolve=debug`); a bare identifier refuses to start, since `EnvFilter` reads it as a target name and the service would run silent | 07a |
| `CFSOLVE_SERVER_TOKEN` | 未设（unset）| — | Bearer token. Unset = no auth + startup warning; set = missing/wrong `Authorization` → `401 unauthorized`. `/health`, `/ready`, `/metrics` are exempt | 04b item 2b |
| `DEBUG_ARTIFACTS_DIR` | 未设 | 路径 | 设了 = 请求带 `debug: true` 时把这次 solve 的产物（≈ 7.6 MiB / 41 个文件，challenge 路径）写到这里。挂 `/data`。未设 = 不落盘（`sink = None`），且带 `debug: true` 的请求回 `400 invalid_request`（`details.field: "debug"`），不静默忽略 | 02 §4, 07b, 10 |
| `DEBUG_ARTIFACTS_KEEP` | `20` | 次 | 环形保留最近 N 次调试产物，按**完成时间**排序，超出删最旧的。范围 1–1000，越界拒启。20 × 8 MB ≈ 160 MB 磁盘 | 07b, 10 |
| `PROFILES_DIR` | 编译时源码树的 `profiles/`（镜像里 = `/app/profiles`） | 路径 | 内置 profile 的目录。镜像不用设；裸机部署（见下「CentOS 7 裸机构建」）必须设，否则二进制去找编译机的 `/app/profiles`。空白 = 未设 | 05 §1, CentOS 7 build |

Not configurable (deliberately): the BoringSSL per-request timeout (30 s, `src/http/client.rs:116`),
the internal retry count (1, `Network`/`Rejected` only, 04b 2a). The profile directory is baked
into the image as `/app/profiles`; `PROFILES_DIR` exists for binaries that run outside it.

## CentOS 7 裸机构建（`Dockerfile.centos7`）

生产镜像的二进制链到 Debian 12 的 glibc 2.36，要求 `GLIBC_2.38` 与 `CXXABI_1.3.9`，在 CentOS 7
（glibc 2.17、libstdc++ 4.8.5）上直接拒跑。`Dockerfile.centos7` 在同一个 Rust 工具链下换掉
**链接**所见的 libc，产出一个 glibc 2.16 / CXXABI_1.3 封顶的二进制；2026-11-30 在 `centos:7`
容器里实测启动、加载三份 profile、`/health` 200。

```sh
# 1. 构建器镜像（~3 分钟；下 CentOS 7 vault RPM + AlmaLinux 8 的 gcc-toolset-12）
docker build -f Dockerfile.centos7 -t cfsolve-builder:centos7 .

# 2. 编译 + 自检（冷 ~5 分钟；命名卷缓存 target/ 后只重编 cfsolve，~3 分钟）
docker volume create cfsolve-target-centos7
docker run --rm -v "$PWD:/app" -v cfsolve-target-centos7:/app/target \
  cfsolve-builder:centos7 build.sh
# 末尾必须打印：OK: runs on glibc >= 2.16 (ceiling GLIBC_2.17) with libstdc++ 4.8.5 (CXXABI_1.3)

# 3. 取出：二进制（已 strip，20 MB）+ profiles/，打成一个包
docker run --rm -v cfsolve-target-centos7:/t cfsolve-builder:centos7 bash -c \
  'cd /t/centos7 && strip cfsolve-server && tar -czf /t/cfsolve-server-centos7-x86_64.tar.gz .'
```

目标机上（`~/cfsolve/`，与 `profiles/` 同级）：

```sh
tar -xzf cfsolve-server-centos7-x86_64.tar.gz -C ~/cfsolve
PROFILES_DIR=~/cfsolve/profiles PORT=8080 ~/cfsolve/cfsolve-server
```

**为什么不是 musl / 不是在目标机上编**：BoringSSL 的 cmake 构建和 bindgen 要 CMake ≥ 3.22 + clang，
CentOS 7 自带的 gcc 4.8.5 编不了它的 C++17 源码；musl 则要整套交叉工具链。这里是保留
rust:1.98 的 Debian 工具链，只把 C/C++ 编译器和链接器换成 Red Hat 的 gcc-toolset-12（RHEL 8
出品，ABI 对准 glibc 2.17），并对着一个从 vault RPM 解出来的 CentOS 7 sysroot 编译和链接。

哪些东西把版本号顶上去、这里怎么压下来的（都是 measured，在生产二进制上用 `objdump -T` 读的）：

| 生产二进制要求 | 来源 | 这个构建里 |
| --- | --- | --- |
| `GLIBC_2.18`–`2.38`（`statx`、`getrandom`、`gettid`、`pthread_*`、`log2`、`__isoc23_strtoull`） | 链接器给每个导入的 glibc 符号记**宿主 libc 导出的默认版本**。Debian 12 是 2.36 | 对着 2.17 的 `libc.so` 链接，天花板变成 **2.16**；`statx`/`getrandom`/`gettid` 变成弱引用（Rust std 自带旧 syscall 回退） |
| `CXXABI_1.3.9`（`operator delete(void*, size_t)`） | BoringSSL 的 C++ 代码，btls-sys 链 `stdc++` | gcc 加 `-fno-sized-deallocation`，改调无尺寸的 `operator delete(void*)`（`CXXABI_1.3`，4.8.5 有） |
| `GLIBCXX_*` | libstdc++ 头文件 | 二进制只导出 `__gxx_personality_v0`、`operator delete` 和两个 `type_info` vtable，全部是 `CXXABI_1.3` / `GLIBCXX_3.4` |

细节（踩过的坑）：

- `rustc` 默认用自带的 `rust-lld`，它把 gcc 树里 `libgcc_s.so` 链接脚本的**绝对路径**
  `/lib64/libgcc_s.so.1` 原样拿去用，不吃 `--sysroot`，也不认 `-static-libgcc`。改用
  `-C linker=<toolset gcc> -C link-arg=-fuse-ld=bfd`，并把那几个 `INPUT(...)` 脚本重写成
  指向 sysroot 的副本。
- gcc-toolset-12 **不上 PATH**：它的 binutils 会盖掉 Debian 的，而它们要 `libdebuginfod.so.1`。
  编译器一律绝对路径（`CC_x86_64_unknown_linux_gnu`、`CMAKE_*_COMPILER`、`-C linker=`）。
- cc1/cc1plus 还要 RHEL 8 的 `libmpfr.so.4`（3.1）和 `libmpc.so.3`，Debian 12 没有：单独解到
  `/opt/rh-libs`，用 `ld.so.conf.d` 条目挂上，不污染 `/usr/lib`。
- sysroot 里 glibc 的 `usr/lib64/libc.so` 是链接脚本 `GROUP ( /lib64/libc.so.6 /usr/lib64/libc_nonshared.a )`，
  `*_nonshared.a` / `libgcc_eh.a` 必须留；只删 4.8.5 的 `libstdc++.a` / `libsupc++.a` 和 C++ 头文件
  （编译用 gcc 12 自己的 C++17 头文件，链接对 4.8.5 的 `.so.6`）。
- `vault.centos.org` 和 `repo.almalinux.org` 从这里握手约 1/3 会 EOF：所有下载都
  `--retry 10 --retry-all-errors`。
- `verify`（镜像内 `/opt/verify.sh`）是闸门：glibc 天花板 ≤ 2.17、CXXABI ≤ 1.3、146 个强引用
  全部能在 sysroot 的 `.so` 里找到。弱引用（`OPENSSL_memory_*`、`ZSTD_trace_*`、`_ITM_*`、
  `getrandom`/`statx`/`gettid`）按契约可缺，不算。

## Smoke test (ticket 05 §6)

Run before publishing an image. Six groups: liveness, **proxy honesty** (the one that catches
a silent fallback), input validation (including `debug` without a capture directory), one real
solve, **`/metrics`** (07b/10), and the debug artifacts when a directory is mounted. Steps 1–4
need no network beyond the container itself; step 6 needs direct egress to
`challenges.cloudflare.com` and no `*_PROXY` in the environment.

```sh
docker run -d --name cfsolve-smoke -p 8080:8080 cfsolve-server:dev
H=http://127.0.0.1:8080
post() { curl -sS -o /tmp/body -w '%{http_code}\n' -H 'Content-Type: application/json' -d "$2" "$H$1"; echo '  ' "$(head -c 160 /tmp/body)"; }

docker exec cfsolve-smoke sh -c 'env | grep -i _proxy'   # expect: no output

# 1. Discovery, liveness, readiness — all 200
curl -sS $H/ | head -c 300                                   # version / cfsolve_version / cf_build / profiles[3]
curl -sS $H/health                                           # {"status":"ok"}
curl -sS $H/ready                                            # {"ready":true,"profiles_loaded":3,…}

# 2. Proxy honesty — wreq silently ignores schemes it does not know and connects direct.
#    The service must reject them before they reach wreq. A 200 here means the proxy was skipped.
post /turnstile '{"url":"https://debug.challenges.cloudflare.com/","sitekey":"0x4AAAAAAAA","page_source":"blank","proxy":"ftp://x:1"}'
#   expect 400 invalid_proxy
post /turnstile '{"url":"https://debug.challenges.cloudflare.com/","sitekey":"0x4AAAAAAAA","page_source":"blank","proxy":"direct"}'
#   expect 200 with a token (proves "direct" really is direct — this is the baseline for the next line)
post /turnstile '{"url":"https://debug.challenges.cloudflare.com/","sitekey":"0x4AAAAAAAA","page_source":"blank","proxy":"http://127.0.0.1:1"}'
#   expect 502 upstream_unreachable (nothing listens on port 1). If this returns 200, the proxy was bypassed.

# 3. Input validation
post /clearance/from-response '{"url":"https://example.com/","html":"<html></html>","proxy":"direct"}'   # expect 400 missing_set_cookies
post /turnstile '{}'                                                                                     # expect 400 proxy_required (or invalid_request)
post /turnstile '{"url":"https://example.com/","proxy":"direct","profile":"nope"}'                        # expect 400 unknown_profile + details.available_profiles
#   debug wants a capture directory: without DEBUG_ARTIFACTS_DIR this is a 400 whose
#   details.field is "debug" — not a silently ignored flag.
post /turnstile '{"url":"https://example.com/","proxy":"direct","page_source":"blank","sitekey":"0x4AAAAAAAA","debug":true}'
#   expect 400 invalid_request, details.field == "debug"

# 4. Auth (only if CFSOLVE_SERVER_TOKEN is set): 401 without, 200 with. /health, /ready and
#    /metrics stay 200 without.

# 5. Metrics: text, not JSON, all nine names, and it needs no token.
curl -sS -D /tmp/headers $H/metrics | head -40
grep -i '^content-type: text/plain; version=0.0.4; charset=utf-8' /tmp/headers   # expect one line
curl -sS $H/metrics | grep -c '^solve_total'                                     # expect 6 (3 kinds x 2 outcomes)
for m in solve_total solve_duration_seconds queue_depth inflight cancelled_inflight retry_total error_total upstream_build_info solve_batch_failures_total; do curl -sS $H/metrics | grep -q "^# TYPE $m " || echo "missing $m"; done

# 6. Real solve, direct, baked-in profile (retry once on upstream_unreachable: ~1/3 of connects
#    to that origin end in unexpected EOF, see docs/usability-test-2026-11-30.md).
SITEKEY=$(curl -sS https://debug.challenges.cloudflare.com/ | grep -o '0x4[A-Za-z0-9_-]\{20,\}' | head -1)
post /turnstile "{\"url\":\"https://debug.challenges.cloudflare.com/\",\"sitekey\":\"$SITEKEY\",\"page_source\":\"blank\",\"proxy\":\"direct\",\"profile\":\"chrome-158-windows\"}"
#   expect 200; token ~795 bytes starting with "1."
#   then the solve is visible in the scrape:
curl -sS $H/metrics | grep -E '^solve_total\{kind="turnstile",outcome="ok"\}|^solve_duration_seconds_count\{kind="turnstile"\}'
#   expect the first ≥ 1 and the second ≥ 1; upstream_build_info{build="…"} 1 now exists too

# 7. Debug artifacts (only with DEBUG_ARTIFACTS_DIR set; skip the 400 check above in that case).
#    Run the same turnstile POST with '"debug":true' twice, then count directories:
docker exec cfsolve-smoke sh -c 'ls -1 /data | wc -l'          # expect 1 per kept request, and the
#   second run leaves at most DEBUG_ARTIFACTS_KEEP of them (default 20; set it to 1 to see one)
docker exec cfsolve-smoke sh -c 'ls -1 /data/*/ | head -20'     # expect page.html, payload.json, …

docker rm -f cfsolve-smoke
```

`curl` is not in the runtime image; run every call from the host against the published port, or
`docker cp` a static `curl` in. Field names are snake_case (`page_source`, `cf_clearance`,
`max_timeout`); see `docs/api/API.md`.
