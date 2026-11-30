# cfsolve-server 技术选型：框架、并发原语、stage、取消尾巴、UA、测试落点

对应工单：`../issues/08-task-implement-server.md`（实现 cfsolve-server）
调查日期：2026-11-30
Commit：工作区 `6739e16` 之后（含 03 移植的 chrome profile、04b 产出的 `docs/api/errors-and-backpressure.md`，均未提交）
约束：本轮**不构建**（另一会话在首编 BoringSSL）；所有断言来自读源码、`Cargo.lock`、crates.io 索引与已下载到
`~/.cargo/registry` 的依赖源码。只有 `cargo metadata`（不取构建锁）跑过一次。

术语按 `GLOSSARY.md`。四个可执行结论在每节的「推荐」里；末尾是「08 实现清单」表。

---

## 0. 先读：调查中发现的三件会改票的事

| # | 发现 | 影响 |
| --- | --- | --- |
| A | **04b 已 resolve，且它的契约（`docs/api/errors-and-backpressure.md` §10.1）已经替本票的第 3 问选了方案**：`anyhow` 链上挂 `AtStage(Stage)` 标记 + `Error::stage()` 访问器，并明确写「不要用解析 `progress` 文案」取契约字段（§10.2 对 `cfBuild` 说的，同理适用 stage）。本轮逐行核对后**同意**，并补出 §10.1 没写到的两个漏洞（见 §3.4）。 | 08 (c) 的「把 `Stage` 暴露在 `Network` 错误上」要改成「暴露在**所有**错误上，且 sticky」。 |
| B | **`capture-proxy` bin 没有 `required-features`**（`Cargo.toml` 无 `[[bin]]` 段，auto-discovery；它用 `cfsolve::capture`，而那是 `#[cfg(feature = "internals")]` 模块，`src/lib.rs:54-56`）。`cargo metadata --no-default-features` 仍把它列为可构建目标 → `cargo build --no-default-features --bins` 必编译失败。 | 新 bin 不能照抄这个模式，见 §1.5 / §6。08 (a) 的「`Cargo.toml` 不需要 `[[bin]]` 段」**不成立**。 |
| C | **body 上限是两个数，不是一个**：入站请求体 `payload_too_large` 定稿 **4 MiB**（04a；04b 草稿写 8 MiB 已被覆盖）；出站 `page.html` 截断 **2 MiB**（04a 第 5 点）。派活时写的「读 body 上限 2 MiB」把两者混了。 | §1.3 的 `DefaultBodyLimit::max` 写 `4 << 20`（04a 定稿），不是 2 也不是 8。 |

另一处需要 04a 知道的：`page.html` 截断发生在**库外**（`Clearance.page.html` 是 `String`，`src/session/widget.rs:41-47`），
服务端 `String` 按 `char_indices` 边界截，不能按字节硬切（UTF-8 会切出半个字符）。

---

## 1. HTTP 框架选型

### 推荐

**axum 0.8.9，`default-features = false`，只要 `http1`、`json`、`tokio`、`matched-path`、`original-uri`；
通过新 feature `server` 挂成 lib 的可选依赖；bin 用 `required-features = ["server"]`。**

`Cargo.toml` 的确切改动（三处）：

```toml
[features]
default = ["internals"]
# cfsolve-server 的 HTTP 层：五个路由、JSON 出入、鉴权中间件。
server = ["dep:axum", "internals"]
internals = [ ...原样不动... ]

[dependencies]
# 只给 cfsolve-server。`json` 自带 `serde_path_to_error`，`tokio` 自带 hyper-util 的 server/tokio。
# 不要 `form`/`query`/`tokio` 以外的默认项：`tower-log`/`tracing` 会把 wreq 的 `tracing` 拉成全局 subscriber 竞争。
axum = { version = "0.8.9", default-features = false, features = ["http1", "json", "tokio", "matched-path", "original-uri"], optional = true }

[[bin]]
name = "cfsolve-server"
path = "src/bin/cfsolve-server/main.rs"
required-features = ["server"]
```

### 证据与理由

**1.1 与已 vendor 的依赖零冲突。** `Cargo.lock` 里已经有整套 hyper 栈，且版本都满足 axum 的要求：

| crate | `Cargo.lock` | axum 0.8.9 要求 | 谁已经拉进来 |
| --- | --- | --- | --- |
| `hyper` | 1.12.0 | `^1.1.0`（`Cargo.toml:180-183`） | cfsolve 的 `internals`（capture-proxy） |
| `hyper-util` | 0.1.21 | `^0.1.3` + `tokio,server,service` | 同上 |
| `http` | 1.5.0 | `^1.0.0` | wreq / http2 / tower-http |
| `http-body` / `http-body-util` | 1.1.0 / 0.1.5 | `^1.0.0` / `^0.1.0` | wreq、cfsolve `internals` |
| `tower` | 0.5.3 | `^0.5.2` + `util` | **wreq 自己**（`vendor/wreq/Cargo.toml:250-258`，`features=["timeout","util","retry"]`） |
| `tower-layer` / `tower-service` | 0.3.3 | `^0.3.2` / `^0.3` | tower / tower-http |
| `bytes` | 1.12.1 | `^1.0` | 已是 cfsolve 的 optional dep |

axum 是 hyper 之上的薄封装，自己只新增 `axum-core 0.5.6`、`matchit =0.8.4`、`itoa`、`memchr`、`mime`、`serde_path_to_error`、
`serde_core`、`sync_wrapper`、`percent-encoding`、`pin-project-lite`（`axum-0.8.9/Cargo.toml:162-311`）。其中 `itoa`/`memchr`/
`percent-encoding`/`pin-project-lite`/`sync_wrapper` 已在 lock 里；`mime`/`serde_core`/`serde_path_to_error`/`matchit`/`axum-core`
是新增的纯 Rust 小 crate，**没有任何 TLS / 异步运行时 / HTTP 解析器**，所以碰不到 `[patch.crates-io]` 的 `btls-sys`/`wreq`/`http2`。
`tower 0.5.3` 在 crates.io 上就是最新稳定版（本轮查索引：`0.5.0–0.5.3`），与 wreq 的 `^0.5.3` 不会分叉出第二个 tower。

**1.2 与 hyper 直写比：少写的是「框架该管的那部分」。** capture-proxy 已经示范了 hyper 直写（`src/capture/proxy.rs:266-290`）：
`service_fn` + `http1::Builder::serve_connection` + `TokioExecutor`，路由靠 `request.uri().path()` 手工比对（`:281-283`）。
本服务需要：5 条路由 × 方法匹配 → 404/405 要是 JSON（04b §1：「没有 HTML 错误页，包括 404/405 与框架自己产生的拒绝」）、
`Content-Type` 校验 → JSON 反序列化 → 400 `invalid_request`、body 上限 → 413、一个鉴权中间件、响应头注入、优雅退出。
hyper 直写这些每一条都要手写且 404/405 的 JSON 形状要自己对齐；axum 用 `Router` + `Json` + `JsonRejection` 自定义 +
`middleware::from_fn` + `with_graceful_shutdown` 各一行。实测样本：`capture-proxy` 的 hyper 直写为了一个 GET 就写了 60 行。

**1.3 axum 自带的东西正对本服务的三条硬需求。**

- **读请求头 / 设响应头**：handler 取 `HeaderMap`，返回 `(HeaderMap, Json<T>)` 或 `impl IntoResponse`。
- **body 上限**：`axum-core` 的 `DEFAULT_LIMIT = 2_097_152`（`axum-core-0.5.6/src/ext_traits/request.rs:319`），
  这是**入站**默认；契约要 4 MiB（04a 定稿）→ `Router::layer(DefaultBodyLimit::max(4 << 20))`。超限抛 `LengthLimitError`，
  axum 已把它映射为 `413 PAYLOAD_TOO_LARGE`（`axum-core-0.5.6/src/extract/rejection.rs:33-47`），服务只需把它的 body
  换成契约 JSON。注意 `DefaultBodyLimit` 只对「走 `Bytes` 提取器」的提取器生效，`Json` 走 `Bytes::from_request`
  （`axum-0.8.9/src/json.rs:104-112`），所以有效。
- **JSON 错误是结构化的**：`JsonRejection` 是 `#[non_exhaustive]` enum（`JsonDataError` / `JsonSyntaxError` /
  `MissingJsonContentType` / `BytesRejection`…），axum 提供 `WithRejection` 把它原样转给 handler，或更简单：
  handler 收 `Request`，自己 `Json::<T>::from_request` 后 `map_err` 成 `invalid_request` + `details.field`
  （`serde_path_to_error` 已被 `json` feature 拉进来，能给出 JSON path 作为 `field`）。这比 04b §4「拒绝顺序固定：
  路由 → 鉴权 → 体积 → schema」更容易做对：axum 的 layer 顺序天然就是请求进来的顺序。
- **Rust 1.98**：axum 0.8.9 `rust-version = "1.80"`，hyper 1.12 `1.63`，hyper-util 0.1.21 `1.85`，都低于 `rust-toolchain.toml` 的 1.98.0。
- **版本现状**（crates.io 索引，2026-11-30）：axum 最新稳定 `0.8.9`；hyper 有 `1.13.0` 但 lock 已在 `1.12.0`，
  **不要**在 08 里 `cargo update`，CI 用 `--locked`（`.github/workflows/ci.yml`）。

**1.4 与 actix-web 比：一个否决理由就够。** actix-web 4.20.0 依赖 `actix-http ^3.21`，而 actix-http 3.22.1 **硬依赖 `http ^0.2.7`**
（索引里的 `normal dep http ^0.2.7 opt=False`）与 `h2 ^0.3`。本仓库整条栈（wreq、hyper、tower-http、vendored http2 0.5.20）
都在 `http 1.x` / `h2 0.4` 上。引入 actix 等于在依赖图里并存两代 `http` crate：类型不互通（`wreq::StatusCode` 与
`actix_web::http::StatusCode` 是不同类型，而 `Error::Blocked { status: wreq::StatusCode }` 正好要把这个值序列化进响应）、
编译时间翻倍、`cookie 0.16`（actix 可选）与 lock 里的 `cookie 0.18.2`（wreq）并存。此外 actix 自带 `actix-rt`
单线程 runtime 与 tokio `current_thread` 的混用在这个项目里没有任何收益。**不选。**

**1.5 feature 结构：为什么是 optional dep + `server` feature，而不是直接写进 `[dependencies]`。**

现状（`Cargo.toml:13-28`）：`default = ["internals"]`；`internals` 是 7 个 optional dep 的集合，Capture proxy 用的
hyper/rustls/rcgen 都在里面。README 承诺「Without default features, the library is the solver alone」。

| 方案 | 对 `default-features = false` 的库用户 | 对 `cargo test --all-features` | 结论 |
| --- | --- | --- | --- |
| axum 直接进 `[dependencies]` | 被迫编译 axum + matchit + mime 等 ~6 个 crate，违背 README 承诺 | 能跑到 | 否 |
| axum 进 `[dependencies]` + 把 `hyper`/`hyper-util` 也变成非 optional | 同上，且丢掉 `internals` 的隔离意义 | 能跑到 | 否 |
| **optional dep + 新 feature `server = ["dep:axum", "internals"]`** | 零影响：不启用 `server` 就不解析 axum | `--all-features` 启用 `server` → lib 的 `server` 模块与 bin 一起编 | **是** |

`server` 包含 `internals` 的原因：服务端映射 `Error::Blocked { status }` 时要 `status.as_u16()`（wreq 的 `StatusCode`，
lib 已 re-export，不需要 internals）；但 §3 的 lib 改动与 §5 的 `Browser::user_agent()` 不需要 internals。若 08 实现时发现
服务端确实用不到 `capture`/`deobfuscate` 等模块，可以去掉这个传递，让 `server` 只带 `dep:axum`——
但 `cargo test --all-features` 下二者都开，测试覆盖不受影响。**建议保留**，因为 `cf_build` 的观测（04b §10.2）若走
`Observe` trait，回调点在 `EmbeddingPage::new`（`src/session/initial.rs:172-192`），属于 lib 核心，与 internals 无关；
而 `challenge`/`stage2` 模块（`#[doc(hidden)] pub`，不受 feature 门控）里的单测若想复用 `server` 模块的测试夹具，
有 `internals` 更顺手。

**`[[bin]]` 段是必须的**（发现 B）：没有它就无法写 `required-features`，而 auto-discovery 会把 `src/bin/cfsolve-server/main.rs`
当成「任何 feature 组合下都要能编译」的目标。它引用 `cfsolve::server`（`#[cfg(feature = "server")]` 模块）→ `cargo build --no-default-features`
直接编译失败。现有的 `[[example]] name = "solver_profile" required-features = ["internals"]`（`Cargo.toml:10-11`）就是这个用法。

---

## 2. 并发原语：全局信号量 + 按 proxy 键串行，且键锁不泄漏

### 推荐

**键锁用 `std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>` + `Weak` 清理，不引入 `dashmap`/`arc-swap`。**
理由在证据里：现有依赖图引入 dashmap 要多拉一个 `hashbrown 0.14`（与 lock 里的 `0.17.1` 并存），而键锁的争用极低
（4 并发 × 32 排队，临界区只是「查表 + Arc clone」），分片锁没有收益；`Weak` 升级 + 读完即删天然解决「锁对象永不回收」。

04b §6 定的锁序「**先 proxy 锁、后并发槽位**」决定了 acquire 的顺序，下面的骨架按这个顺序写。

### 最小骨架（放在 `src/server/gate.rs`，`#[cfg(feature = "server")]`）

```rust
use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::{OwnedMutexGuard, Semaphore, TryAcquireError};

/// 入队到拿到槽位的实测等待，回 `X-Queue-Wait-Ms`。
pub struct Waited { pub position: usize, pub ms: u64 }

pub struct Gate {
    slots: Arc<Semaphore>,
    /// 在等（未开始）的请求数，上限 QUEUE_DEPTH。先于 slots 检查，满则 429。
    queued: Arc<AtomicUsize>,
    /// 串行键 → 锁。值是 `Weak`：最后一个持有者放锁后条目即被回收。
    keys: StdMutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>,
    pub queue_wait: Duration,
}

impl Gate {
    /// 同键串行、跨键并行。调用方**持着**返回的 guard 直到 solve（含内部重试）结束。
    pub async fn acquire(&self, key: &str) -> Result<(Waited, OwnedMutexGuard<()>, OwnedSemaphorePermit), Reject> {
        if self.queued.fetch_add(1, Ordering::SeqCst) >= self.depth() {
            self.queued.fetch_sub(1, Ordering::SeqCst);
            return Err(Reject::QueueFull);
        }
        let started = Instant::now();
        let position = self.queued.load(Ordering::SeqCst) - 1;
        let waited = tokio::time::timeout(self.queue_wait, async {
            // (1) proxy 键锁先于槽位（04b §6）
            let lock = self.key_lock(key).lock_owned().await;
            // (2) 再拿并发槽位
            let permit = Arc::clone(&self.slots).acquire_owned().await?;
            Ok::<_, TryAcquireError>((lock, permit))
        }).await;
        self.queued.fetch_sub(1, Ordering::SeqCst);
        let (lock, permit) = waited.map_err(|_| Reject::QueueTimeout)??;
        Ok((Waited { position, ms: started.elapsed().as_millis() as u64 }, lock, permit))
    }

    /// 查表拿键锁；表里没有或已被回收就新建。临界区内只做 `Weak::upgrade` 与插入。
    fn key_lock(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut keys = self.keys.lock().expect("the proxy-key table");
        if let Some(lock) = keys.get(key).and_then(Weak::upgrade) {
            return lock;
        }
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        keys.insert(key.to_owned(), Arc::downgrade(&lock));
        lock
    }
}
```

`Reject` 是服务自己的枚举（`QueueFull` / `QueueTimeout`），映射到 04b 的 `queue_full`/`queue_timeout`。

### 证据：为什么这样就不会泄漏，以及为什么不用现成 crate

- **泄漏路径与堵法**：若表里存 `Arc<Mutex<()>>`，每个新 proxy（爬虫项目每请求换代理时是无限多个）都会留一个条目。
  存 `Weak` 后，条目的存活只取决于「此刻是否有 waiter 或 holder 持有 `Arc`」——`acquire` 返回的 `OwnedMutexGuard`
  持有 `Arc`，最后一个 guard drop 时 `Arc` 归零、`Weak::upgrade` 此后返回 `None`、下一次同键请求在 `key_lock` 里
  覆盖插入。**表本身不会自动缩短**（死 `Weak` 的条目还在），所以要补一个定期 `retain`：每次 `key_lock` 命中失败时
  顺手 `keys.retain(|_, w| w.strong_count() > 0)`，或按 04b 的 `tracing` 中间件周期性做。实测规模：4 并发 × 32 排队
  = 最多 36 个活键，`HashMap` 每次 retain 是 O(n)，可忽略。
- **不用 dashmap**：dashmap 6.2.1 依赖 `hashbrown ^0.14.5` + `lock_api ^0.4.13` + `parking_lot_core ^0.9.11` +
  `crossbeam-utils ^0.8` + `cfg-if`（索引）。lock 里已有 `hashbrown 0.17.1`、`lock_api 0.4.14`、`parking_lot_core 0.9.12`、
  `cfg-if 1.0.4`、`once_cell 1.21.3`，但 **`hashbrown 0.14` 不在**，且 dashmap 全版本都要求 `^0.14`（查了 5.5.3–6.2.1）→
  会并存两个 hashbrown。再加 `crossbeam-utils` 这个新 crate。收益只是「分片锁」，而本场景写路径仅限插入。
  dashmap 文档自己也警告「持 guard 时再碰同一 shard 会死锁」（`dashmap-6.2.1/src/lib.rs` 头注），对「持锁期间还要
  查表」的键锁模式是陷阱。
- **不用 arc-swap**：它解决的是「读多写少的整表替换」，键表是逐键增删，不匹配。
- **不用 `parking_lot` 做键本体**：键锁必须跨 `.await` 持有（整个 solve 8–12 s），要 `Send` 的 guard，`parking_lot::MutexGuard`
  不 `Send`；`tokio::sync::Mutex::lock_owned` 返回的 `OwnedMutexGuard` 可以放进 `async` 块与返回值
  （`tokio-1.53.1/src/sync/mutex.rs:618`）。`parking_lot` 只用于保护**不跨 await** 的那张表（`StdMutex` 即可，
  `std` 的就行；lock 里已有 `parking_lot 0.12.5`，但 `std::sync::Mutex` 足够，少一个 import）。
- **`Semaphore::acquire_owned`**（`tokio-1.53.1/src/sync/semaphore.rs:796`）返回 `OwnedSemaphorePermit`，可放进返回值
  随请求生命周期走；`acquire()` 借 `&self` 的 `SemaphorePermit<'_>` 不行。
- **队列深度用一个 `AtomicUsize`** 而不是另一个 `Semaphore`：04b 要 `X-Queue-Position`（入队位次）与
  `details.queueDepth`，信号量只给 `available_permits()`，位次要自己数。`fetch_add` 的返回值恰好是「入队前深度」= 位次。

### 04b §10.16 要求的测试怎么落

「同 proxy 3 并发 → 串行」：`Gate::acquire("k")` 三次并发，用一个 `tokio::sync::Notify` 在第一个 guard 上卡住，
断言第二、三个 `acquire` 在第一个 drop 前不返回。`#[tokio::test(start_paused = true)]` 可以让 `queue_wait` 的超时
测试瞬间完成（需要 tokio 的 `test-util` feature——`Cargo.toml:43` 的 tokio features 里**没有**，`[dev-dependencies]`
要加 `tokio = { version = "1", features = ["test-util", "macros"] }`；这不影响库用户，dev-dep 只在测试构建里解析）。

---

## 3. `Stage` 挂到错误上：lib 公开 API 改还是服务端旁路

### 推荐

**(c) 采纳 04b §10.1 的方案：不改 `Error` 的变体形状，在 `anyhow` 链上挂 crate 内部标记 `AtStage(Stage)`，
公开 `impl Error { pub fn stage(&self) -> Option<Stage> }`。** 它既不是派活时说的 (a)（把 `Network` 改成带字段的结构体变体），
也不是 (b)（服务端用 `Sink` 旁路）。理由三条，然后是本轮补出的两个 §10.1 没写到的漏洞。

### 证据

**3.1 (a) 为什么不好：它解决不了问题，还破坏匹配。** `Error` 是 `#[non_exhaustive]`（`src/error.rs:13`），但
`non_exhaustive` 只约束**外部 crate 的穷举匹配与变体构造**，不阻止把 tuple variant 改成 struct variant——
可是改了以后下游写 `Error::Network(e) => ..`（按位置解构）就编译失败。`Error::Rejected { stage, .. }` 能用 `..` 留余地，
`Error::Network(_)` 不行。更要紧的是它**不够**：04b §7 要求「进入 `Stage::Clearance`（含）之后的**任何**失败 →
不重试 → `clearance_submit_unknown`」，而 clearance 那一发之后有两条路径**根本不是 `Network`**：
`Form::recover` 失败（`src/session/challenge_page.rs:302`，落 `Unsupported`）与 `accept_clearance` 的
`bail!("the clearance form set no cf_clearance cookie")`（`:362`，落 `Unsupported`，因为不是 `Refused` 也不是传输错误）。
只给 `Network` 加字段，这两条仍是 `Unsupported` → 501 `unsupported_challenge` → `retryWith: none`，调用方会当成
「该升级 profile」而换 profile 重跑——但这一发对源站可能已经有副作用（04b §7）。所以 stage 必须挂在**错误链**上，
对**所有**变体可查。

**3.2 (b) 为什么不行：`Sink` 收不到「确定的、早于 `submit_form` 的」信号。** 逐个看 `OrchestratorSession::clear`
（`src/session/challenge_page.rs:256-336`）的 sink 调用顺序：

| 行 | 调用 | 类型 | 与 `submit_form` 的关系 |
| --- | --- | --- | --- |
| `:300` | `channel.submit(&submission, Stage::Clearance)` → `Channel::submit` 先 `sink.json("orchestrator-second-payload.json")`（`channel.rs:110`） | artifact | **在 clearance POST 之前**，也在 `sleep_until(send_at)` 之前 |
| `channel.rs:140-158` | `{name}.json` / `-network.json` / `.bin` / progress / `.decoded.txt` | artifact+progress | POST 响应的各段 |
| `:308` | `sink.json("clearance-form.json", ..)` | artifact | 在 `Form::recover`/`resolve` **成功之后**、`submit_form` 之前 |
| `:316` | `sink.save("cleared.html", ..)` | artifact | `submit_form` **之后** |

看起来 `orchestrator-second-payload.json` 是个「进入 Clearance 的确定信号」，而且确实在 form POST 之前。但：

1. **它早于 clearance 那一发 POST**。若把「见到这个 artifact」当作「已进入 sticky 区」，那么 clearance POST 自己的
   `Network` 失败（还没碰源站）也会被映射成 `clearance_submit_unknown` / `retryable: false`。04b §7 明确把
   「进入 `Stage::Clearance`（含）之后」都划为不重试，所以这**恰好**符合契约——但它依赖的是 04b 这一句的措辞，
   而 08 (c) 原文说的是「`submit_form` 之后」。两者差一发 POST，服务端若靠 artifact 名猜，等于把契约语义
   钉在一个调试文件名上（`stage.prefix()` 返回的 `"orchestrator-second-"`，`channel.rs:59-67`）。
2. **`Sink` 默认是 `None`**（02 §4、08 (e)）。服务端为了拿 stage 必须**总是**挂一个 sink，这与「默认不落产物」不矛盾
   （可以写一个只看名字不写盘的 sink），但 04b §10.2 已经为 `cfBuild` 否决了「把契约字段绑在调试通道上」，同一理由。
3. **`widget.rs` 路径（turnstile 端点）没有 `OrchestratorSession`**，`Stage::Initial/Probes/Interaction` 的 POST 走
   `WidgetSession::channel().submit(..)`（`widget.rs:388`、`:421`），同样先写 `payload.json`。逻辑要对两个会话类型各写一遍。
4. **超时场景 sink 帮不上**：`tokio::time::timeout` 丢弃 future 后，服务端手里没有任何 `Error`，只有一个 `Elapsed`。
   04b §3 要求解时也要报 `details.stage`（「最后一次已知 stage」）。sink 方案下这个「最后阶段」要从 sink 侧状态读，
   而库方案下……也没有——**这是两种方案共同的缺口，见 3.4 漏洞 ②**。

**3.3 为什么 `AtStage` 标记是对的：它与 `classify` 正交。** `Error::classify`（`src/error.rs:55-72`）沿 `error.chain()`
由外向内找**第一个** `Refused` 或传输错误来决定变体。`AtStage` 不实现任何这些类型，`classify` 对它不可见；
反过来 `Error::stage()` 对已分类的变体再扫一次链找 `AtStage`。两者互不干扰，且 `Error::Rejected { stage }` 直接返回
自己的字段、不依赖链。链上挂 marker 的手法在仓库里已有先例：`SinkFailed`（`src/session/sink.rs:22-36`）与 `Refused`
（`src/error.rs:112-133`）都是「只存在于链上、用于分类」的零数据类型。

要改的确切位置：

| 文件:行 | 改什么 |
| --- | --- |
| `src/error.rs:104-133` 之后 | 新增 `pub(crate) struct AtStage(pub(crate) Stage)`，`Display` 写 `"at stage {stage:?}"`，`StdError` 空实现 |
| `src/error.rs:54-72` `impl Error` | 加 `pub fn stage(&self) -> Option<Stage>`：`Rejected { stage, .. } => Some(*stage)`；`Config/Network/Sink/Unsupported` 的 `error.chain().find_map(\|c\| c.downcast_ref::<AtStage\>()).map(\|a\| a.0)`；`Blocked/Challenged/NotChallenged => None` |
| `src/session/channel.rs:118-120` `Channel::post` | 两个 `http::post_*` 调用的 `?` 之后加 `.context(AtStage(stage))`——即 `.await.context(AtStage(stage))?`。这让「发送 clearance POST」的 `Network` 也带 stage |
| `src/session/challenge_page.rs:300-334` `OrchestratorSession::clear` | 把 `channel.submit(..Stage::Clearance)` 之后的整段包进一个内部 `async fn clear_after_post(&self, ..) -> Result<Clearance>`，外层 `.await.context(AtStage(Stage::Clearance))?`。这样 `Form::recover`、`submit_form`、`accept_clearance` 三处的失败全部 sticky |
| `src/session/widget.rs:388`、`:421`（`Probes`/`Interaction`） | 同 `channel.rs` 的改法，`Channel::submit` 内部转发到 `post`，所以只需改 `post` 一处就覆盖了 Initial/Probes/Interaction/Orchestrator/Clearance 五发的「发送 + 读响应」 |
| `src/solver.rs:155/167/182` | 不动。`.map_err(Error::classify)` 保留 |
| `src/error.rs` `mod tests` | 加 04b §10.14 的四个用例 |

### 3.4 本轮补出的、04b §10.1 没写到的两个漏洞

**① 只改 `Channel::post` 会漏掉 `Stage::Probes` 期间的非 POST 网络失败。** `WidgetSession::solve`
（`widget.rs:385-393`）的顺序是 `probes::prepare(..)` **先于** `submit(.., Stage::Probes)`。`probes::prepare` →
`observe` → `run_probes` → `request()` 会发真实请求：`http::fetch_image`（`probes.rs:431`，`.context("loading a challenge image")`
在 `requests.rs:299`）、`http::fetch_from_worker`（`probes.rs:364`/`:421`）。其中 `fetch_image` 的失败是 `?` 直接抛出
→ `Network`。此刻**还没有任何 POST 发生**，`Error::stage()` 返回 `None`。按 04b §7「stage 缺席」仍属于可重试集合，
所以**结论正确**（导航/探针期失败重跑无害），`details.stage` 缺席也是契约允许的（「从未进入任何 stage 时缺席」）。
所以这**不是 bug，但要写成测试**固定下来：探针期 `fetch_image` 失败 → `stage() == None`。
若将来想让 `details.stage` 更精确，可以在 `probes::prepare` 外包 `AtStage(Stage::Probes)`——但这会改变重试判定吗？
不会，`Probes` 在可重试集合里。**建议不加**，保持「stage = 已发出的 POST 阶段」这一清晰语义。

**② 超时（`Elapsed`）路径下两种方案都拿不到 stage。** `tokio::time::timeout` 返回 `Err(Elapsed)` 时 future 已被丢弃，
`Error` 根本没产生。04b §3/§10.8 要求 `solve_timeout` 的 `details.stage` 给「最后一次已知 stage」并在 Clearance 及之后
改报 `clearance_submit_unknown`。**库方案要补一个观测口**，与 04b §10.2 为 `cfBuild` 提的 `Options.observe: Option<Arc<dyn Observe>>`
是**同一个口**：`trait Observe { fn api_script(&self, build, route); fn stage(&self, stage: Stage); }`，在
`Channel::submit` 开头（`channel.rs:108`，紧挨现有 `sink.json(payload.json)`）回调一次。服务端用 `Arc<Mutex<Option<Stage>>>`
记录，超时时读它决定 code。这不违背「不要绑在调试通道上」——`Observe` 是结构化回调，不是散文。
**这是 08 必须做的**，否则 `/clearance` 在 Clearance 那一发上超时会误报 `solve_timeout` + `retryable: true`，
调用方原样重发 → 源站收到第二次 form POST。

把两个漏点合起来，`Observe` 的 `stage` 回调点恰好与 `AtStage` 的挂载点一一对应（`Channel::submit` 开头回调，
`Channel::post` 失败时挂标记），实现时放在一起写。

---

## 4. 取消与 grace

### 推荐

**`tokio::time::timeout` 包整次 solve；超时后不立刻放信号量，先 `tokio::time::sleep(GRACE)`（2 s）再 drop permit。**
`deep_stack` **不做可取消改造**（02 §5 已建议「不属于本 effort」，本轮读全文后同意），但指出一个**零成本的半可取消**：
oneshot 的 `Receiver` 被 drop 时 `Sender::send` 会返回 `Err`——只是现在没人看它。

### 证据：`deep_stack.rs` 用了什么 channel

全文 27 行（`src/deep_stack.rs`）。`tokio::sync::oneshot::channel()`，`thread::Builder::new().stack_size(8 << 20).spawn(move || { let _ = sender.send(work()); })`，
然后 `receiver.await`。三个事实：

1. **`JoinHandle` 被丢弃** → 线程分离，Rust 没有安全手段中断它（02 §5）。
2. **`receiver` 被 drop**（调用方 future 被 timeout 丢弃）→ `oneshot::Receiver::drop` 调 `inner.close()`
   （`tokio-1.53.1/src/sync/oneshot.rs:1244-1249`）→ 之后线程里 `sender.send(work())` 返回 `Err(SendError<T>)`，
   **连同 `T` 一起把值还回来**（`SendError.0`）。现在的 `let _ =` 把它扔了。
3. `work()` 是 `call_stack::deobfuscate_with_cases(javascript)`（`initial.rs:311-313`），它内部 `deobfuscate_capturing`
   （`pipeline.rs:260-282`）先 `parse`、`clone_in_with_semantic_ids`、`analyze`、`settle`（最多 `MAX_ROUNDS = 10` 轮，`:52`）、
   `rewrite`、`hygiene`、print。没有轮询任何取消标志的循环；`settle` 的 `for _ in 0..MAX_ROUNDS`（`:204`）是唯一
   天然检查点，但要往下穿 `pipeline` → `call_stack` 两层签名。

**能否可取消？** 技术上可以：给 `deobfuscate_capturing` 加一个 `&AtomicBool`，在 `settle` 每轮开头检查并 `bail!`。
但这改的是上游已声明不维护的核心反混淆管线（README「Contributions」一节），收益是「超时后尾巴从 ≤3 s 缩到 <1 轮」，
而 02 §2 实测 rewrite 阶段合计只有 **0.309 s**，大头是 parse/print/semantic（2 s），那些不可中断。
**即 `AtomicBool` 最多省 ~0.3 s 的 CPU，内存要等整棵树 drop**。不值得改 lib。02 的结论成立。

**但第 2 点给出一个免费的改进**（可选，不在 08 必做里）：把 `let _ = sender.send(work())` 改成

```rust
if sender.send(work()).is_err() {
    // 调用方已停止等待；`work()` 的结果随 Err 一起返回并在此 drop。
}
```

——其实等价，因为 `SendError<T>` drop 时 `T` 就 drop 了。真正能省内存的是把 `work()` 拆成「算完立刻 send，不等后续」，
但 `deobfuscate_with_cases` 是一个整体。**结论：不改。** 写在这里是为了让 08 不必再问。

### grace 的写法与一个坑

```rust
let permit = gate.acquire(&key).await?;           // OwnedSemaphorePermit
let (lock, permit) = (permit.1, permit.2);
let solve = tokio::time::timeout(budget, run_once(browser, input, &options));
let outcome = match solve.await {
    Ok(result) => result,
    Err(_elapsed) => {
        // 02 §5：deep_stack 的分离线程还会跑 1–3 s，期间持有 170–225 MiB。
        // 不放槽位，让它先收尾，避免 4 槽位 × 尾巴 叠到内存 limit 之上。
        cancelled_inflight.fetch_add(1, Ordering::Relaxed);   // 07a 第 4 点要的单独计数
        tokio::time::sleep(GRACE).await;
        cancelled_inflight.fetch_sub(1, Ordering::Relaxed);
        Err(SolveError::Timeout { stage: observed_stage() })
    }
};
drop((lock, permit));   // 显式写出来，别靠作用域——重试分支里 permit 必须仍然存活
```

**坑：`drop` 的时机与重试。** 04b §7：「重试期间继续持有 proxy 锁」。上面 `lock`/`permit` 在 `acquire` 后立刻解构出来，
`run_once` 只借用 `&options`，所以重试循环（`for attempt in 1..=2 { .. }`）天然持有两者；grace 在循环**外**做
（只有整个 budget 耗尽才超时），内部重试不触发 grace。`GRACE` 取 2 s 的依据是 02 §5 的「1–3 s」实测下界取整；
它让最坏情况的内存曲线从「4 并发 + 4 尾巴」变成「4 − 1 并发 + 1 尾巴 + 3 新请求」——仍然可能叠加，
所以 07b 的 `cancelled_inflight` 指标才是运维真正的依据，grace 只是降低概率。

**shutdown 时的尾巴**：`axum::serve(..).with_graceful_shutdown(signal)` 等的是连接，不等 `deep_stack` 的 OS 线程。
进程退出时这些线程被直接杀死（它们是 detached，`JoinHandle` 已丢），**没有泄漏问题**——线程栈由 OS 回收。
不需要像 `capture-proxy` 那样 `runtime.shutdown_background()`（`src/bin/capture-proxy/main.rs:53`），
但沿用这个写法无害，且避免 `Runtime` drop 时等待已排队的 `spawn_blocking`（`tokio-1.53.1/src/task/blocking.rs:106-117`：
`spawn_blocking` 不可 abort，`runtime shutdown 会无限等它`——proof 搜索是自旋到 `budget_ms`，通常 <1 s，但显式
`shutdown_background` 更稳妥）。04b §2 的 `shutting_down` code **只有真做了 drain 才允许出现**；
`with_graceful_shutdown` + 停止 accept 就是 drain，所以可以做：SIGTERM 后 `gate.slots.close()`（`semaphore.rs:992`），
之后 `acquire` 立即 `Err(AcquireError)` → 503 `shutting_down`。

---

## 5. profile 的 UA 怎么读

### 推荐

**(b) 给 lib 加 `Browser::user_agent(&self) -> &str`。** 一行方法，放在 `src/browser.rs`，`impl Browser` 块内、
`try_new` 之后。确切代码：

```rust
impl Browser {
    // ...read / try_new 不动...

    /// The `User-Agent` every request of a solve sends. A clearance is only valid for
    /// requests that send this exact value from the same IP address.
    #[must_use]
    pub fn user_agent(&self) -> &str {
        self.transport
            .headers
            .get(USER_AGENT)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }
}
```

`USER_AGENT` 已在该文件 import（`src/browser.rs:17`）。`Transport.headers` 是 `HeaderMap`（`src/fingerprint.rs:43`），
`Browser` 的 `transport` 字段是 `pub(crate)`（`src/browser.rs:35`）。

### 证据：(a) 为什么不行

(a) 「服务启动时自己解析 profile JSON 的 `transport.headers.user-agent`」看起来简单——`profiles/*.json` 里确实有：

```
profiles/chrome-149-linux.json   headers: { "User-Agent": "Mozilla/5.0 (X11; Linux x86_64) ... Chrome/152.0.0.0 Safari/537.36", "sec-ch-ua", ... }
profiles/chrome-158-windows.json headers: { "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) ... Chrome/158.0.0.0 Safari/537.36", ... }
profiles/safari-26-ios.json      headers: { "User-Agent": "Mozilla/5.0 (iPhone; ...) ... Version/26.6.3 Mobile/15E148 Safari/604.1" }
```

但有四个问题，每一个都会让 `GET /` 列出的 UA 与 solve 实际发出的 UA 不一致——而这正是 04a 第 7 点说「必须先能发现
哪些 UA 可用」要保证的：

1. **键名大小写**。三个 profile 用的是 `"User-Agent"`（首字母大写），`src/browser.rs:203` 读的是 `wreq::header::USER_AGENT`
   经 `HeaderMap::get`（大小写不敏感）。服务端若用 `serde_json::pointer("/transport/headers/user-agent")`
   （04b §10.2 的写法倾向小写）→ 三个 profile 全部返回 `null`。用 `BTreeMap<String,String>` 迭代再 `eq_ignore_ascii_case`
   能绕过，但这是重复 `HeaderMap` 已经做对的事。
2. **`transport.headers` 是「覆盖」而非「定义」**。`BrowserClient::try_new`（`src/http/client.rs:93-106`）：
   `let mut own = emulation.headers.clone(); for (name, value) in &headers { own.insert(name, value.clone()); }`——
   profile 的 headers 覆盖 wreq-util 模拟 profile 的默认头。今天三个 profile 都带 `User-Agent`，但**契约上**（
   `fingerprint.rs:27-29` 的注释「Headers that replace the emulated profile's headers」）它是可选的：缺省时 UA 来自
   `wreq_util::Emulation`（`wreq-util-0.2.0/src/emulate/macros.rs:107` `$headers.insert(USER_AGENT, ..)`）。
   (a) 在那种 profile 上会返回 `None`/空串，而 solve 实际发的是 wreq-util 的 UA。`configure` 里 `navigator()` 对
   UA 缺失的处理也是「有则覆盖、无则保留 stored」（`browser.rs:229-238`）——说明 UA 可缺席是设计内的。
   (b) 的 `unwrap_or_default()` 在这种 profile 上也返回空串，**但至少是在同一个地方读同一个 `HeaderMap`**；
   要完全正确需要 `Browser` 在 `configure` 时就把最终 UA 算出来存成 `String`。08 可以选择做成这样（多一个字段
   `user_agent: String`，`configure` 里 `transport.headers.get(USER_AGENT)` 为 `None` 时从 `Transport` 拿不到——
   wreq-util 的 UA 在 `Emulation` 里，`Transport::client` 才 build `Emulation`，所以 `configure` 阶段拿不到）。
   **结论**：三个内置 profile 都显式带 UA，(b) 的简单版足够；在 `user_agent()` 的 doc 里写明「empty when the
   profile inherits the emulated profile's agent」，启动校验（08 (d)）里断言非空即可把这种 profile 挡在启动期。
3. **(a) 要再读一遍文件**。`Browser::read(path)`（`browser.rs:140-151`）读完就丢掉 `Value`；服务端要 `fs::read` +
   `serde_json::from_str` 再 `pointer`，与 `fingerprint::read`（`fingerprint.rs:17-22`）重复，且 `fingerprint` 模块是
   `#[doc(hidden)] pub`（`lib.rs:59-60`）——服务端**可以**用 `cfsolve::fingerprint::Transport::read(path)?.headers.get(USER_AGENT)`，
   这比裸解析 JSON 好（复用了大小写不敏感的 `HeaderMap`），但仍要 (i) 读两遍文件、(ii) 依赖一个 `doc(hidden)` 模块的
   `pub headers` 字段（`fingerprint.rs:43`）——`doc(hidden)` 的语义就是「工具用，不是 API」。
4. **`GET /` 的 `profiles[].platform`**。04a 第 7 点要 `platform`。`Transport.platform` 是 `wreq_util::Platform` 枚举
   （`fingerprint.rs:41`），serde 序列化名是 `"linux"`/`"windows"`/`"ios"`（profile JSON 里的字面值）。同样应该从
   `Browser` 暴露而不是服务端再解析。建议一并加 `pub fn platform(&self) -> Platform`（需要 lib re-export `wreq_util::Platform`
   ，或在 lib 里定义一个三值的 `Platform` 枚举——后者更稳，wreq-util 不是本仓库的 API）。

**要改的确切位置**：`src/browser.rs` 的 `impl Browser` 块（`:138` 起）里，`try_new`（`:155-169`）之后、`fn configure`（`:171`）之前
插入上面 8 行；`src/lib.rs:72` 的 `pub use browser::Browser` 不需要动（返回 `&str`）。测试加在
`tracked_profiles_load_with_their_answers`（`:440`，已遍历全部 profile）：`assert!(!browser.user_agent().is_empty(), "{}", path.display())`。

---

## 6. 测试策略与服务端代码的落点

### 推荐

**服务端逻辑放 lib 的 `src/server/` 模块，`#[cfg(feature = "server")]`，bin 只剩 `main()`。**
目录：

```
src/server/                 ← 新增，整棵 #[cfg(feature = "server")]（lib.rs: mod server; 处门控）
  mod.rs        // pub struct Server / pub async fn serve(config) ：装配 Router、bind、graceful shutdown
  config.rs     // env 读取：LISTEN_ADDR / MAX_CONCURRENCY / QUEUE_DEPTH / QUEUE_WAIT_MS / SOLVE_TIMEOUT_MS / CFSOLVE_SERVER_TOKEN / CFSOLVE_DEFAULT_PROFILE；清 proxy env；每个字段的 parse → ConfigError
  profiles.rs  // 启动时 Browser::read 全部 profiles/*.json（include_str! 或 CFSOLVE_PROFILES_DIR）；name → Browser；GET / 的 profiles 列表
  proxy.rs     // §8 规范化：parse → scheme/host/port 校验 → 去凭据的串行键；纯函数，单测最密集
  gate.rs      // §2 的 Gate
  retry.rs     // §7 重试：判断 (code, stage, 剩余预算) → 是否重试；抖动 sleep
  error_map.rs // 04b §2 码表：Error + endpoint + attempts → (http status, code, retryable, retryWith, details)；含 non_exhaustive default 分支
  handlers.rs  // 5 个 handler：参数提取、调 lib、组装响应；handler 内不写业务判断
  observe.rs   // §3.4 的 Observe 实现：Arc<Mutex<Option<Stage>>> + Arc<Mutex<Option<String>>> (cfBuild)
src/bin/cfsolve-server/
  main.rs       // 读 env → config → profiles → tokio runtime → cfsolve::server::serve(config)；~30 行
```

### 证据：为什么要进 lib 而不是 bin 内 `#[cfg(test)]`

`Cargo.toml:8` `autotests = false`，没有 `tests/`；现有测试全是模块内 `#[cfg(test)] mod tests`（`src/session.rs:31-35`、
`src/capture/proxy/tests.rs` 等）。bin 内写 `#[cfg(test)]` **能跑**（`cargo test --all-features` 会以 test harness 编译每个 bin，
`src/bin/capture-proxy/io.rs:52-70` 就有先例），但有三处不便：

1. **`cargo test --all-features` 对 bin 的测试目标名是 `cfsolve-server`，对 lib 是 `cfsolve`**；CI 的 `cargo test --all-features --locked`
   （`.github/workflows/ci.yml`）两者都跑，所以都满足「能跑到」。但 `cargo test --lib` 这种常见过滤会漏掉 bin 的测试。
2. **bin 之间不共享代码**。`src/bin/challenge/cli.rs` 与 `src/bin/capture-proxy/cli.rs` 各写各的。若 `gate.rs`/`error_map.rs`
   在 bin 里，06a 的 harness（`issues/06a`）要复用 `proxy.rs` 的规范化函数做对照测试时无法 `use cfsolve::server::proxy`。
3. **`--no-default-features` 的库用户**：`src/server/` 整棵 `#[cfg(feature = "server")]`，不启用就为零代码；
   `cargo doc --no-default-features` 也不出现。与 `capture` 模块（`lib.rs:54-56`）同样的处理。

**`required-features = ["server"]` 让 bin 在 `default-features = false` 下不参与编译**（发现 B 的反面），
所以 bin 里可以放心 `use cfsolve::server::..`。`cargo clippy --all-targets --all-features`（CI）会把它编一遍。

**测试落点与 08 (f) 列的几项的对应**：

| 08 (f) 的测试 | 放哪 | 怎么写 |
| --- | --- | --- |
| 错误码映射表（含 `non_exhaustive` default） | `src/server/error_map.rs` `mod tests` | 纯函数，构造 `Error::*` 与假 endpoint；default 分支用一个 `#[cfg(test)]` 的「不可能变体」无法构造（`non_exhaustive` 在同 crate 内可以穷举）——所以在 `error_map` 里把 match 写成 `match error { .., #[allow(unreachable_patterns)] _ => .. }`，加 `// 04b §10.4` 注释；测试只能覆盖已有变体 + 用 `Stage::_ =>` 的 `non_exhaustive` 分支测 `details.stage` 的字符串化 |
| proxy 键归一化 | `src/server/proxy.rs` | 04b §10.15 的 7 条 |
| `setCookies` 必填 | `src/server/handlers.rs` | 用 `axum::Router::oneshot`（`axum-0.8.9/src/test_helpers/test_client.rs` 提供，需 axum 的 `__private_docs`？不——`tower::ServiceExt::oneshot` 即可，tower 已在依赖图） |
| `page.html` 截断 | `src/server/handlers.rs` | UTF-8 边界：构造 2 MiB + 一个多字节字符的 `String` |
| 鉴权开关 | `src/server/mod.rs` | 三态：未设 / 设 / 空串；`/health` 豁免 |
| `Error::stage()` 四用例 | `src/error.rs` `mod tests` | 04b §10.14 |
| `src/browser.rs` | `Browser::user_agent() -> &str`；可选 `platform()`；`Browser::verify()` | 04b §10.3；本文件 §5 |
| `Browser::user_agent()` 单测 | `src/browser.rs` `mod tests` | `tracked_profiles_load_with_their_answers`（`browser.rs:440-455`）已遍历全部 profile，加一行 `assert!(!browser.user_agent().is_empty())` |
| 队列/串行/超时 | `src/server/gate.rs` | `#[tokio::test(start_paused = true)]`，需 `[dev-dependencies] tokio = { version = "1", features = ["test-util"] }` |

**集成测试（06a harness）不在这里**：06a 要对真实 CF 跑，是独立 effort。`src/server/` 的测试全部离线、不起网络
（handler 测试用 `Router::oneshot`，不起 listener）。

---

## 7. 08 实现清单

| 文件 | 做什么 | 依赖哪张票的结论 |
| --- | --- | --- |
| `Cargo.toml` | 加 `[features] server`、optional `axum`、`[[bin]] cfsolve-server required-features`、`[dev-dependencies] tokio test-util`；顺手给 `capture-proxy` 补 `[[bin]] required-features = ["internals"]`（发现 B） | 本文件 §1；04b §1（JSON 错误体） |
| `src/lib.rs` | `mod server;` 带 `#[cfg(feature = "server")]`；若加 `Platform` 枚举则 `pub use` | 本文件 §5、§6 |
| `src/error.rs` | `AtStage(Stage)` 标记；`Error::stage()`；四个单测 | 04b §10.1、§10.14；本文件 §3.3 |
| `src/session/channel.rs` | `Channel::post` 两处 `.context(AtStage(stage))`；`Channel::submit` 开头调 `options.observe.stage(stage)`（需 `Channel` 持 `&dyn Observe` 或经 `sink` 同路径传入） | 04b §10.1；本文件 §3.4 ② |
| `src/session/challenge_page.rs` | `OrchestratorSession::clear` 把 `:300` 之后整段包 `AtStage(Stage::Clearance)` | 04b §7、§10.1 |
| `src/solver.rs` | `Options` 加 `pub observe: Option<Arc<dyn Observe>>`（已有调用方都用 `..Default::default()`，兼容）；新 `pub trait Observe { fn stage(&self, Stage); fn api_script(&self, build, route) }` 并 `pub use` | 04b §10.2（`Observe`/`cfBuild`）；本文件 §3.4 ②、§4 |
| `src/session/initial.rs`、`challenge_page.rs` | `EmbeddingPage::new` 里回调 `observe.api_script(script.build, script.variant)`（两个调用点 `:221`、`:226` 都经过它） | 04b §10.2 |
| `src/browser.rs` | `Browser::user_agent() -> &str`（插在 `:155` 的 `try_new` 之后、`:171` 的 `configure` 之前）；可选 `platform()`；`Browser::verify()`（build 一次 client 丢掉，让 `check_own` 在启动期跑） | 04b §10.3；本文件 §5 |
| `src/server/proxy.rs` | 04b §8 的 9 条规则 → `(raw: String, key: String, host: String)` 或 `invalid_proxy` | 04b §8、§10.15 |
| `src/server/gate.rs` | §2 骨架 + `retain` 清理 + 三个测试 | 04b §6、§10.16；本文件 §2 |
| `src/server/error_map.rs` | 20 条码表 + `retryable(code, endpoint)` + `retryWith` + `#[non_exhaustive]` default | 04b §2、§3、§10.4-6 |
| `src/server/retry.rs` | `(code, stage, remaining ≥ 15 s)` → 重试与否；250–750 ms 抖动；重试期间持锁 | 04b §7、§10.9 |
| `src/server/observe.rs` | `Observe` 实现：`Arc<Mutex<Option<Stage>>>` + `Arc<Mutex<Option<String>>>` | 04b §9（`cfBuild`）；本文件 §3.4 ② |
| `src/server/handlers.rs` | 5 个 handler；`DefaultBodyLimit::max(4 MiB)`（04a 定稿）；`page.html` 按 `char_indices` 截 2 MiB + `truncated` 标记 | 04a（路径、字段、成功体）；04a（4 MiB 定稿）；发现 C |
| `src/server/config.rs` | env → `Config`；清 `HTTP_PROXY/HTTPS_PROXY/ALL_PROXY`（大小写都清）并记「cleared N」；`CFSOLVE_SERVER_TOKEN` 三态 | 04b §5、§8.8、§10.11-12 |
| `src/server/profiles.rs` | 启动时 `Browser::read` + `verify()` 全部内置 profile，任一失败拒绝启动；`GET /` 的 `profiles[]` | 08 (d)；04b §10.3；04a 第 7 点 |
| `src/server/mod.rs` | 装配 `Router`（鉴权中间件、body limit、`X-Request-Id`、`X-Queue-*`）、bind、`with_graceful_shutdown` + `slots.close()` → `shutting_down` | 04b §6、§4（拒绝顺序）；07a（日志、request id） |
| `src/bin/cfsolve-server/main.rs` | `main()`：config → profiles → runtime → `serve` | — |
| `docs/api/API.md` + `openapi.yaml` + 校验脚本 | 把 04a + `docs/api/errors-and-backpressure.md` §1-9 合并；脚本做 04a 第 10 点的两件事 | 04a、04b、06a（录到的真实响应） |

**未在本文件定、要 04a 定稿后才能写的**：`GET /` 的 `cfBuild` 字段名与可空性已由 04b §9 定
（`cfBuild`、可为 `null`）；`page.truncated` 标记的确切位置、`/ready` 是否存在（07a）、路径前缀（04a 第 1 点）。

**对 04a/04b 的三条反馈**（不阻塞 08，但应在定稿时改掉）：

1. 04b §10.1 的 `AtStage` 方案本轮同意，但要补：超时路径拿不到 `Error`，`Observe::stage` 回调是必需的（§3.4 ②），
   建议把它并入 §10.2 的 `Observe` trait 而不是另开口子。
2. 04b §10.2 建议 `Options.observe`：本轮核对了全部 `Options` 字面量构造点——`README.md:198-201`、`examples/solver_smoke.rs:145-148`
   用 `..Default::default()` / `..Options::default()`，加字段兼容；**但 `src/bin/challenge/main.rs:29-33` 是全字段字面量**
   （`proxy`/`trusted_root`/`sink` 三项写全），加字段后它编译失败——同 crate 内顺手补一行即可，但这正说明 `Options`
   **没有 `#[non_exhaustive]`**：外部库用户若也写了全字段字面量，同样会破。0.1.0 版本可接受；建议 08 加字段时
   **同时**给 `Options` 加 `#[non_exhaustive]`，把以后的可能性关掉（同 crate 内的 `challenge` main 不受影响，
   `#[non_exhaustive]` 只约束外部 crate）。
3. 08 (a) 的「`Cargo.toml` 不需要 `[[bin]]` 段」与发现 B 冲突，建议改票的这一句。
