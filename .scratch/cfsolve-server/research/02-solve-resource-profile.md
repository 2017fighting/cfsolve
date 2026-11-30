# 单次 solve 的资源画像与取消安全性 — 实测调查

对应工单：`issues/02-research-solve-resource-profile.md`
调查日期：2026-11-30
Commit：`6739e16`（工作区干净，未改动代码）
结论用途：给 `cfsolve-server` 定 `MAX_CONCURRENCY`、单次 solve 超时、队列上限、每副本 CPU/内存。

## 直接可填的四个数（推导见 §6）

| 配置项 | 建议值 | 一句话依据 |
| --- | --- | --- |
| `MAX_CONCURRENCY` 默认值 | **4** | 单次 solve 峰值 RSS 实测 243 MiB（challenge 路径）；4 × 0.24 GiB + 取消尾巴 ≈ 1.2 GiB，装进 2 GiB limit |
| 单次 solve 默认超时 | **60 000 ms**（下限 clamp 35 000，上限 180 000） | 实测 7.5–12 s；已知 1/3 连接失败要重试 → 双次 ≤ 25 s；库内单请求硬超时 30 s，超时值不能低于它 |
| 队列上限 | **32**（另加排队等待超时 30 000 ms） | 4 并发 × 单次 11 s ≈ 20 次/min 吞吐；32 排队 ≈ 90 s 积压，量级与一次 solve 超时匹配 |
| 每副本 CPU request/limit | **1 / 4** | 单次 solve 平均 0.25–0.37 核，突发（反混淆）实测 119% 单核 |
| 每副本内存 request/limit | **1 Gi / 2 Gi** | request 装 3 并发峰值；limit 装 4 并发 + 一次取消尾巴 + 分配器滞留 |

MAX_CONCURRENCY 的瓶颈是**内存**，不是 CPU：一次 solve 的墙上时间里有 70–75% 在等网络和 profile 规定的 pacing 睡眠。

## 实测数字

全部来自本机直连（12 核 / 9.3 GiB / 无 proxy env），二进制 `target/release/challenge`
（24,043,848 B，2026-11-27 构建，`ls -l` 可验），profile `profiles/safari-26-ios.json`，
CF api.js build `b9d4778be3d9`。每条命令的输出都在本节末的原样摘录里。

| # | 场景 | wall (s) | user (s) | sys (s) | 平均占用核 | **MaxRSS (kB)** | ≙ MiB | 调试产物 | 文件数 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| A | widget `--blank-page --sitekey` #1 | 8.89 | 2.37 | 0.08 | 0.28 | **193 140** | 188.6 | 6 392 899 B | 24 |
| B | 同上 #2（`CFSOLVE_PROFILE=1`） | 7.45 | 2.64 | 0.13 | 0.37 | **198 112** | 193.5 | 6 551 363 B | 24 |
| C | 同上，**只建 payload 不复探针**（`--sitekey`，无 `--solve`） | 9.51 | 2.25 | 0.10 | 0.25 | **195 444** | 190.9 | 6 391 578 B | 24 |
| D | challenge page `www.lionairthai.com` #1 | 11.77 | 2.83 | 0.11 | 0.25 | **249 196** | 243.4 | 7 991 658 B | 41 |
| E | 同上 #2 | 10.87 | 3.13 | 0.17 | 0.30 | **247 484** | 241.7 | 7 946 749 B | 41 |
| F | 同上 #3（50 ms 采样 CPU） | ~11.6 | — | — | 峰值 **1.19 核** | — | — | 8 028 845 B | 41 |
| G | **基线**：只导航+解析 HTML，失败于 `page has no .cf-turnstile container`（不反混淆） | 1.89 | 0.01 | 0.00 | — | **18 944** | 18.5 | 138 610 B | 2 |

推论：

- **每 solve 增量内存 = 峰值 − 基线**：widget **≈ 170 MiB**，challenge **≈ 225 MiB**。
  基线 18.5 MiB 是进程 + 24 MB 代码 + html5ever 解析，与反混淆无关。
- 峰值在**进入探针阶段之前就已经达到**（C 行只发第一个 payload，未见探针，RSS 已 190.9 MiB ≈ A 行的 188.6）。
  也就是说内存画像由「反混淆 + payload 构建」决定，与探针数量关系不大。
- challenge 比 widget 高约 55 MiB：它要做**两次**反混淆（orchestrator 635 381 B + iframe 593 478 B），
  且两份 `Arc<ParsedScript>` 在整次 solve 期间常驻（见 §2）。
- 已有实测（`docs/usability-test-2026-11-30.md` §B/§C，同一台机器、同一 build）
  与本轮吻合：widget 8.07/8.13/8.66 s，challenge 11.68/11.37/11.35 s。**两批独立测量的耗时没有漂移。**

### 原样输出摘录

A（widget #1）：

```
	User time (seconds): 2.37
	System time (seconds): 0.08
	Percent of CPU this job got: 27%
	Elapsed (wall clock) time (h:mm:ss or m:ss): 0:08.89
	Maximum resident set size (kbytes): 193140
	Minor (reclaiming a frame) page faults: 54284
	Voluntary context switches: 482
	Involuntary context switches: 9
	File system inputs: 0
	File system outputs: 0
	Exit status: 0
```

B（widget #2，`CFSOLVE_PROFILE=1`，反混淆 rewrite 阶段耗时合计 0.309 s，见 §2）：

```
	User time (seconds): 2.64
	System time (seconds): 0.13
	Percent of CPU this job got: 37%
	Elapsed (wall clock) time (h:mm:ss or m:ss): 0:07.45
	Maximum resident set size (kbytes): 198112
```

C（只建 payload）：

```
	User time (seconds): 2.25
	System time (seconds): 0.10
	Elapsed (wall clock) time (h:mm:ss or m:ss): 0:09.51
	Maximum resident set size (kbytes): 195444
```

D（challenge #1，含 token / clearance 的 stderr 全文见 §1）：

```
	User time (seconds): 2.83
	System time (seconds): 0.11
	Percent of CPU this job got: 24%
	Elapsed (wall clock) time (h:mm:ss or m:ss): 0:11.77
	Maximum resident set size (kbytes): 249196
	Minor (reclaiming a frame) page faults: 69957
	Voluntary context switches: 604
	Involuntary context switches: 7
```

E（challenge #2）：

```
	User time (seconds): 3.13
	System time (seconds): 0.17
	Percent of CPU this job got: 30%
	Elapsed (wall clock) time (h:mm:ss or m:ss): 0:10.87
	Maximum resident set size (kbytes): 247484
```

F（CPU 采样，读 `/proc/<pid>/stat` 的 utime+stime，50 ms 间隔，共 233 个样本）：

```
exit 0
peak_cpu_percent_of_one_core=119
samples>50%: 61 of 233
top5: [119, 119, 119, 119, 119]
```

即：单次 challenge solve 里有约 61 × 50 ms ≈ **3 s 处于 >50% 单核**，其余 8.5 s 基本在等网络与 pacing 睡眠；
峰值 1.19 核 = 反混淆线程（`deep_stack`）+ 主 runtime 线程同时在跑，与 §2 的两个 CPU 逃逸点一致。

G（基线）：

```
	User time (seconds): 0.01
	Elapsed (wall clock) time (h:mm:ss or m:ss): 0:01.89
	Maximum resident set size (kbytes): 18944
Error: page has no .cf-turnstile container
exit=1
```

## 1. 耗时：widget vs challenge page

| 形态 | 实测（本轮） | 已有实测（`docs/usability-test-2026-11-30.md`） | 差异来源 |
| --- | --- | --- | --- |
| widget（`--blank-page --sitekey`） | 8.89 / 7.45 s | 8.07 / 8.13 / 8.66 s（§B 表） | 3 次 POST，1 次 iframe 取回 |
| challenge page（`--solve`） | 11.77 / 10.87 s | 11.68 / 11.37 / 11.35 s（§C） | 4 次 POST + orchestrator 反混淆 + 末尾取回已清页面 |

challenge 比 widget 多 **~3 s**，结构上也多两次 POST 和一次反混淆。D 行 stderr 顺序（
`/root/clone/cfsolve` 下运行，完整命令见文末）：

```
https://www.lionairthai.com/ answered HTTP 403 Forbidden with a challenge page; running its orchestrator
Fetched the 635381-byte orchestrator; deobfuscating it with the page's options
POST returned HTTP 200 OK; saved 234952 bytes
Embedding page https://www.lionairthai.com/ renders widget dg6jz for sitekey <sitekey> with api.js build b9d4778be3d9 on route h/g
Fetched 628793 bytes of HTML; deobfuscating 593478 bytes of JavaScript
Merged 25 embedding page parameters into the session options; 0 option(s) remain unset: 
Built a 49-field payload for this session
Saved fresh iframe and JavaScript
POST returned HTTP 200 OK; saved 2129040 bytes
Recovered 39 ordered probes; 39 have native collection implementations
POST returned HTTP 200 OK; saved 10140 bytes
Second response: complete, token <token>…
POST returned HTTP 200 OK; saved 12608 bytes
Cleared the challenge: https://www.lionairthai.com/?__cf_chl_f_tk=… answered HTTP 200 OK with the page (3557 bytes)
```

**关键点：墙上时间不是 CPU 时间。** 平均占用 0.25–0.37 核（见上表「平均占用核」列），
其余是网络往返 + profile 里固定的浏览器节奏睡眠：

- 探针按 `timing::sleep_until(timeline.next_start)` **串行**推进，
  `src/session/probes.rs:311-343`（`for` 循环，逐探针 `sleep_until`）；
- payload 发送同样被 `timing::sleep_until(submission.send_at)` 卡着，
  `src/session/channel.rs:107-113`；
- 交互阶段还有 `timing::sleep_until(launch_ms)`，`src/session/interaction.rs:138`。

这意味着**并发上限不能按 CPU 拍**：4 并发平均只吃 ~1.2 核，但每个请求仍要占住一个「在飞」的
槽位 8–12 s。容量按内存和「槽位 × 时长」算。

## 2. 峰值内存与 CPU 时间

### 内存

峰值 188.6 MiB（widget）/ 243.4 MiB（challenge），减去 18.5 MiB 基线 ⇒ **每并发 solve 约 170–225 MiB 增量**。

代码侧的分配热点，与实测相符：

1. **反混淆是内存主峰，且有 3 份树同时在世。**
   `src/deobfuscate/pipeline.rs:260-282` 的 `deobfuscate_capturing`：
   `parse` 出 `program` 及其 `analysis`，再 `program.clone_in_with_semantic_ids(owned)` 得到 `decoded`
   并给它单独 `analyze`（`pipeline.rs:270-272`）。600 KB 的挑战 JS 在 Oxc arena 里对应几十 MB 的
   AST，3 份（program + program.analysis + decoded + decoded.analysis）就是
   「170 MiB 一夜之间冒出来」的来源。C 行（未进探针阶段就 190.9 MiB）正是这个阶段的证据。
2. **反混淆结束后仍有一份树常驻。** `src/stage2/call_stack.rs:54-73` 把 `decoded`
   塞进 `CaseOpcodes.decoded: Option<Arc<ParsedScript>>`（字段定义 `call_stack.rs:44-51`），
   之后探针阶段按需复用（`call_stack.rs:302-306`，源相同就直接用，不再重新反混淆）。
   所以**峰值不是瞬时尖峰，而是整次 solve 的地板**——这对取消安全性直接相关（§5）。
3. 进程级共享、不计入每 solve 的部分：`src/stage2/reference.json`（142 653 B 内嵌 JSON，
   由 `REFERENCE: LazyLock` 解析一次，`src/stage2/reference.rs:22-27`）、24 MB 代码段。
4. `MAX_ROUNDS = 10`（`src/deobfuscate/pipeline.rs:52`）是反混淆轮数上限，也就是内存峰值的上界来源：
   轮数不会无限增长，但每轮都可能复制树。

### CPU

- 单次 solve 总 CPU = user + sys：widget **2.45 / 2.77 s**，challenge **2.94 / 3.30 s**。
- 反混淆的 rewrite 阶段（30+ 个 pass，被 `CFSOLVE_PROFILE=1` 逐项计时）合计仅 **0.309 s**
  （B 行，`grep -E "^deobfuscation:" | perl …` 求和）。剩下的 ~2 s 花在
  **Oxc 的 parse/print、semantic 分析、以及 payload/探针构建的 VM 执行**上——不是某个 pass 的锅。
- 突发占用：1.19 核（F 行）。两个 CPU 逃逸点：
  - `src/deep_stack.rs:13-26`：反混淆跑在**独立的 8 MiB 栈 OS 线程**上（`STACK_SIZE = 8 << 20`，`deep_stack.rs:9`），
    与主 runtime 线程并行；
  - `src/stage2/proof.rs:80-115` + `proof.rs:126-133`：proof 搜索在 `spawn_blocking` 里
    用 `thread::scope` 开 `workers(hardware_concurrency)` 个自旋线程（本 profile 的
    `hardwareConcurrency = 4.0`，见 `src/browser.rs:433` 的断言 ⇒ 3 个 worker），
    `worker_timing::spin_until` 是真自旋。
  这两个阶段的短时突发叠加，给出实测的 1.19 核。

> 注意 `File system outputs: 0`（A 行）不代表没写盘：`Artifacts` 用 `std::fs::write`
> 写 page cache，进程退出前未回写，所以 `time -v` 的 IO 计数为 0。真实写入量看 §4 的字节数。

## 3. 固定超时在哪，数值多少，对 `maxTimeout` 语义的影响

**唯一一处固定超时**：`src/http/client.rs:111-116`

```rust
let mut builder = Client::builder()
    .emulation(emulation)
    .default_headers(headers)
    .cookie_provider(Arc::clone(&jar))      // client.rs:114
    .redirect(Policy::limited(5))           // client.rs:115
    .timeout(Duration::from_secs(30));      // client.rs:116  ← 30 s
```

`grep -rn "timeout" --include=*.rs src/` 的结果里，求解路径上只有这一处是网络超时；
其余是局部常量：`REACHABILITY_TIMEOUT = 5 s`（`src/session/probes.rs:35`）、
WebSocket echo `TIMEOUT_MS = 500`（`src/stage2/probes/websocket_echo.rs:23`）——
都是探针内部的单次测量上限。`src/http/requests.rs:413` 的 `set_read_timeout` 在 `#[cfg(test)]`
的 mock server 里（`requests.rs:362` 起是 `mod tests`），不参与生产路径。

语义由 wreq 定义，`vendor/wreq/src/client.rs:1024-1035`：

> Enables a request timeout. The timeout is applied from when the request starts connecting
> until the response body has finished. Default is no timeout.

即 **30 s 是「每个 HTTP 请求」的总预算（含连接、握手、响应体读完），不是整次 solve 的预算**。
cfsolve 里没有第二处总超时：`grep -rn "maxTimeout\|max_timeout"` 在 `src/` 下**零命中**
（只有 `.scratch/` 的工单提到它）。对 `maxTimeout` 的四个含义：

1. **cfsolve 不认 `maxTimeout`，它必须由服务自己施加**（`tokio::time::timeout` /
   tower 超时中间件）。库保证的只有「单请求 ≤ 30 s」。
2. **一次 solve 的最坏情形是串行多个请求 × 30 s。** challenge 路径实测有 8–9 个串行 HTTP 往返
   （D 行：4 次 POST + 页面 GET / orchestrator GET / iframe GET / 清盾后 GET），
   理论上界 ≈ 4 min。所以「服务承诺的总超时」必须显著小于这个数才有意义，
   而这个上界说明了为什么不能把 `maxTimeout` 定得远大于 60–90 s：等下去也不会更快。
3. **`maxTimeout < 30 s` 无法兑现**。服务把 future 丢掉时，cfsolve 认为这个请求还合法
   （它自己的 30 s 还没到），于是被砍掉的是「本来会成功」的请求。下限应 clamp 在 35 s 左右。
4. **单请求超时会被归类为可重试错误**：wreq 的超时是 `wreq::Error`，被
   `src/error.rs:67`（`cause.is::<wreq::Error>() || cause.is::<io::Error>()` → `Self::Network`）
   归成 `Error::Network`，语义是「重试可能成功」（`src/error.rs:14-15`）。
   所以 §6 的 retry 策略对超时同样生效。

另外还有**不受 30 s 覆盖的时间**：profile 规定的 pacing 睡眠（§1 三处 `sleep_until`）
与 `Interaction` 的时间轴——它们已经在实测的 8–12 s 里，但没有单独的超时保护。

## 4. 调试产物：每次 solve 写多少，`sink = None` 后是否还依赖产物

### 写多少（实测 `du -sb`）

| 场景 | 字节 | MiB | 文件数 | 最大单文件 |
| --- | --- | --- | --- | --- |
| widget | 6 392 899 | 6.10 | 24 | `response.bin` 2 080 140 |
| widget #2 | 6 551 363 | 6.25 | 24 | — |
| challenge #1 | 7 991 658 | 7.62 | 41 | `response.bin` 2 129 040 |
| challenge #2 | 7 946 749 | 7.58 | 41 | — |
| 基线（未反混淆） | 138 610 | 0.13 | 2 | — |

**7.6 MiB / 41 文件**是上界（challenge 路径）。构成：
`response.bin`（2.03 MiB）+ `response.decoded.txt`（1.52 MiB）+ `*response.json` / `*-network.json`，
共 4 份/请求（`src/session/channel.rs:117-150`：`{name}.json`、`{name}-network.json`、`{name}.bin`、
`{name}.decoded.txt`）；再加上两份 JS（原文 + 反混淆后，各 ~0.35–0.63 MB）、`stage2.json`（0.5 MB）、
`encoder.json`（0.44 MB）。

写盘方式：`src/bin/challenge/io.rs:37-40` 的 `std::fs::write`（无 fsync、无 File 句柄跨 await）。
sys 时间只有 0.08–0.17 s，说明成本主要在 page cache 的脏页，不在同步 IO。

### `options.sink = None` 后还依赖产物吗——**不依赖，可以整条路径关掉**

- `Sink` trait 只有两个方法：`artifact(&self, name, contents) -> Result<()>` 与
  `progress(&self, message)`（`src/session/sink.rs:9-14`）。**没有读取方法**，
  结构上就不可能「先写产物、再从产物读回来」。
- 缺省 sink 是 `Discard`：两个方法都直接返回 `Ok(())` / 空操作（`src/session/sink.rs:16-24`），
  由 `options.sink.as_deref().unwrap_or(&Discard)` 取用（`src/solver.rs:155`、`167`、`182`）。
- 库内**除 Sink 之外没有任何写盘**：`grep -rn "std::fs\|fs::write" src/` 在生产路径上只剩
  读 profile（`src/browser.rs:244`、`src/fingerprint.rs:19`），那是服务启动时一次性的。
- 唯一的行为差异：`sink.save(...)?` 失败会中断 solve 并归为 `Error::Sink`
  （`src/session/sink.rs:33-38`、`src/error.rs:60-62`）。`Discard` 永不失败，所以关掉产物
  **只减少失败模式**，不会引入新的失败。
- 内存不变：产物是「手上已有的字节」的副本，`deobfuscated.text` 等本来就在内存里；
  `sink = None` 省的是 IO，不是 RSS。

结论：服务默认应设 `Options.sink = None`，省下 **7.6 MiB / 41 files 每秒 solve** 的写盘
（4 并发 ≈ 30 MiB/s 的脏页生成量）。要排障时再按请求开启（见 07 号工单）。

## 5. 取消安全性：`tokio::time::timeout` 丢掉 future 之后留下什么

逐项读代码的结论：**没有 socket / fd / `Arc` 泄漏，但有「不可取消的 CPU+内存尾巴」**。

### 会被正确清理的（随 future drop 一起消失）

| 资源 | 证据 |
| --- | --- |
| HTTP 连接池、socket | `BrowserClient` **每次 solve 新建**：`src/solver.rs:181` → `src/fingerprint.rs:83-98` → `src/http/client.rs:66+`。未来一 drop，client 连同 `Client` 内部的 pool 一起 drop，连接关闭 |
| 连接池的 idle 巡检任务 | `vendor/wreq/src/client/layer/client/pool.rs:383-416` 的 `IdleTask` 只持有 `Weak` 池引用 + drop notifier，client 一 drop 任务即结束（默认 `pool_idle_timeout = 90 s`，`vendor/wreq/src/client.rs:270`；cfsolve 未覆盖该项，因为 `client.rs:111-116` 只设了 5 项） |
| cookie jar | `Arc<Jar>` 仅由 client 持有（`src/http/client.rs:107-114`），无外部克隆 |
| 文件句柄 | `Artifacts` 用 `std::fs::write`（`src/bin/challenge/io.rs:39`），在 await 点之间不留句柄 |
| `Options.sink: Arc<dyn Sink>` | 只是一个 `Arc` 克隆（`src/solver.rs:26`），drop 即减引用 |
| 共享的 `Browser` | 所有 solve 入口都是 `&self`（`src/solver.rs:96-200`），`browser.rs`/`fingerprint.rs` 内无 `Mutex`/`RwLock`/`Cell`（grep 零命中），取消不会留下半改状态 |

### 不会被取消的（drop 之后仍在跑）

1. **反混淆线程（最大的一笔）**：`src/deep_stack.rs:13-26` 用
   `thread::Builder::new().stack_size(8 << 20).spawn(...)` 起**普通 OS 线程**，把结果用 oneshot 送回来。
   调用方 drop 掉 `receiver` 之后，`let _ = sender.send(work())`（`deep_stack.rs:22`）只是发送失败，
   **`work()` 依然跑到底**——`thread::JoinHandle` 被丢弃，线程是分离的。
   于是「在反混淆阶段超时」的真实代价是：多跑完一次 600 KB JS 的反混淆
   （~0.3 s rewrite + parse/print，占单次 solve user 时间的**大半**），
   期间继续持有被 move 进去的 `javascript: String` 与 3 份 AST ⇒ **峰值内存 170–225 MiB 不会立刻还给系统**，
   外加 8 MiB 的栈映射，直到线程结束。
2. **两处 `spawn_blocking`**：`src/session/interaction.rs:145`（proof 搜索，自旋到 `budget_ms` 用完）与
   `src/session/probes.rs:274`（栈恢复）。tokio 的 `spawn_blocking` **不可 abort**，
   丢 `JoinHandle` 只是丢结果，闭包继续跑完。好在两者都不新分配大内存：
   栈恢复通过 `cases.decoded` 复用已有的 `Arc<ParsedScript>`（`src/stage2/call_stack.rs:302-306`），
   只是拿了一个 Arc 克隆。
3. **DNS（`getaddrinfo`）**：默认解析器是 `GaiResolver`（`vendor/wreq/src/client.rs:493`），
   内部走阻塞查询，取消同样只能等它自己返回。量级是毫秒到秒，可忽略但存在。

### 结论：需不需要进程级隔离

- **为了「不漏 fd / 不漏 socket / 不腐化共享状态」——不需要。** 那部分 cfsolve 的结构已经足够干净：
  每次 solve 自带 client（`src/solver.rs:181`），`Browser` 只读。
- **为了「超时后立刻归还内存和 CPU」——需要，或者必须把尾巴算进预算。**
  一个被取消的 solve 最多还能占 ~225 MiB + 1 核约 1–3 s。
  单个进程内的处理办法（推荐按顺序）：
  1. **把取消尾巴算进内存 limit**（§6 里那 1.3× 系数就是它），这是零改动方案；
  2. 释放信号量时加一个短 grace（例如 2 s），让反混淆线程先收尾，避免槽位计数与真实内存脱节；
  3. 如果将来要求「硬墙钟 + 硬资源上限」（例如按客户计费），再考虑**一 solve 一子进程**：
     `kill` 子进程是唯一能立刻停掉 `deep_stack` 普通线程的手段。
- **不建议**在库内加取消 API 来「修」这一点：3 个逃逸点里最难办的是 `thread::Builder` 起的线程
  （Rust 没有安全的手段中断它），改成可取消需要整套反混淆在轮次间检查取消标志（`pipeline.rs:196-227`
  的 `settle` 循环是天然的检查点）。这属于上游改造，不在本 effort 范围。

## 6. 部署配置建议

### `MAX_CONCURRENCY` = 4

推导（全部来自实测）：

- 单次 solve 峰值 RSS 上界 **243 MiB ≈ 0.25 GiB**（D/E 行，challenge 路径）；widget 188–194 MiB。
- 4 × 0.25 GiB = **1.0 GiB**，加基线 0.02 GiB + 一次取消尾巴 0.25 GiB ≈ **1.3 GiB** < 2 GiB limit。
- CPU 不是瓶颈：4 并发平均 **~1.2 核**（0.25–0.37 核 × 4），
  反混淆突发最多 4 × 1.19 ≈ 4.8 核（且只在四次反混淆恰好重叠时）。
- 上限公式，便于按内存改：
  `MAX_CONCURRENCY ≈ floor((memory_limit − 0.02 GiB) / (0.25 GiB × 1.3))`
  ⇒ 2 GiB → 6（偏紧）；4 GiB → 12。**注意 6 以上需要 soak 测试**：见「未覆盖」中的 RSS 平台期问题。
- 4 并发的吞吐 ≈ 4 / 11 s ≈ **21 次/min**（challenge 路径）或 ≈ 30 次/min（widget 路径）。
  再往上加并发不会提高吞吐，只会把同时反混淆的次数堆高——而反混淆是唯一真正吃内存/CPU 的阶段。

### 单次 solve 默认超时 = 60 000 ms

| 参数 | 值 | 依据 |
| --- | --- | --- |
| 默认 | 60 000 | 实测 7.5–12 s；叠加已知 1/3 连接失败率（`docs/usability-test-2026-11-30.md`「The one defect」）后两次尝试 ≤ 25 s；60 s 容纳一次「慢但没超时」的 30 s 请求加其余步骤 |
| 下限 clamp | 35 000 | 库内单请求硬超时 30 s（`src/http/client.rs:116`），低于它就是在砍合法请求（§3 第 3 点） |
| 上限 clamp | 180 000 | challenge 路径 8–9 串行请求 × 30 s ≈ 4 min 是理论上界；给到 180 s 已是「明显异常」的量级 |
| 超时后的行为 | 404/503 + `code: "timeout"`, `retryable: true` | 取消后仍可能有尾巴（§5），别把它当成「资源已释放」 |
| 内部重试 | 1 次，仅 `Error::Network` / `Error::Rejected`，带抖动 | `src/error.rs:14-15`（Network：重试可能成功）、`src/error.rs:25-30`（Rejected：新一次 solve 可能成功）；`Config`/`Unsupported`/`Sink` 不重试 |

### 队列上限 = 32（+ 排队等待超时 30 000 ms）

- 吞吐 ≈ 21–30 次/min ≈ 0.35–0.5 次/s。
- 32 个排队 ≈ 4 个槽位 × 8 个在候 ⇒ 满负载下积压 ≈ 32 / (4/11 s) ≈ **88 s**，
  与一次 solve 的默认超时（60 s）同量级：调用方等到的总延迟不会超过「排队 ~90 s + solve ~60 s」。
- 排队等待超时 30 s 单独设，是因为「排队 90 s 后才被拒绝」对爬虫调用方毫无价值：
  它宁可立刻拿到 `retryable: true` 去换 proxy/换时机。这个数留给 04 号工单（契约）定语义，
  这里只给默认值。
- 队列**不存**在飞请求的任何东西（无状态，见 `docs/adr/0002`），所以 32 只是计数字。

### 每副本 CPU / 内存

```yaml
resources:
  requests:
    cpu: 1          # 稳态：4 并发 × 0.25–0.37 核 ≈ 1.0–1.5 核
    memory: 1Gi     # 装 3 个并发峰值（3 × 0.25 GiB）+ 基线 + 碎片
  limits:
    cpu: 4          # 允许 3 个反混淆同时突发（3 × 1.19 ≈ 3.6 核）
    memory: 2Gi     # 4 × 0.25 GiB + 取消尾巴 0.25 + 基线 + 分配器滞留
```

- **CPU limit 给 4 而不是 8**：即便 4 次反混淆重叠，超出的部分只会被 CFS 节流，结果是墙钟变长
  而不是失败——60 s 超时留了 5 倍余量。节流比让 pod 抢满整机调度更可控。
- **内存 request 1 Gi 而不是 2 Gi**：request 影响调度密度，2 Gi × 每副本会让节点装不下几份；
  limit 2 Gi 才是硬约束，OOM 只会发生在「4 并发 + 尾巴同时顶到 + 分配器滞留」的极端组合。
- 小规格副本（例如只想跑 2 并发）：`MAX_CONCURRENCY=2`，`request 512Mi / limit 1Gi`，
  `cpu request 0.5 / limit 2`。按上面的公式缩放即可。

## 未覆盖 / 已知风险

- **单进程内并发 solve 的实测没做**。仓库 `autotests = false` 且没有 `tests/` 目录
  （`docs/usability-test-2026-11-30.md` 第 1 条发现），`target/release/` 里也只有 `challenge`
  一个二进制（无 `cfsolve`），不能 cargo build（本轮约束）。
  所以「4 并发 = 4 × 0.25 GiB」是**按单次实测外推**，不是量出来的；第一个可跑的验收
  （06 号工单）应先做 4 并发 / 8 并发的驻留内存曲线。
- **长跑 RSS 平台期**：反混淆的 arena 分配器（Oxc `Allocator`）每次 `parse` 新建、随作用域释放，
  但 glibc/mimalloc 未必把页还给内核。一个跑几万次 solve 的进程 RSS 可能停在「历史最坏并发峰值」
  而非降回平均值。这决定了 limit 应该按平台期而不是均值来定，需要 soak 测试确认。
- **本轮没测 proxy 路径**（`--proxy`）与 429 整链（`clear_fetched`）：它们不改变反混淆的
  内存画像，但 proxy 会拉长网络段耗时，可能把默认 60 s 超时撑紧。
- **widget 侧用的是 `debug.challenges.cloudflare.com` 的固定 sitekey**（永远通过），
  与真实站点的交互阶段时序可能不同；耗时差异预期在 ±1 s 内。
- **CF 换 build / profile 过期**会同时改变耗时与内存（JS 体积变了）。本文件所有数字绑定
  api.js build `b9d4778be3d9` 与 `profiles/safari-26-ios.json`。

## 复现命令

```sh
cd /root/clone/cfsolve
DIR=$(mktemp -d)   # 必须是新目录

# A/B widget（B 额外加 CFSOLVE_PROFILE=1）
/usr/bin/time -v ./target/release/challenge --page 'https://debug.challenges.cloudflare.com/' "$DIR" \
  --solve --blank-page --sitekey '<页面 HTML 里的 TURNSTILE_SITE_KEY>' \
  --fingerprint profiles/safari-26-ios.json

# C 只建 payload
/usr/bin/time -v ./target/release/challenge --page 'https://debug.challenges.cloudflare.com/' "$DIR" \
  --sitekey '<同上>' --fingerprint profiles/safari-26-ios.json

# D/E/F challenge page
/usr/bin/time -v ./target/release/challenge --page 'https://www.lionairthai.com/' "$DIR" \
  --solve --fingerprint profiles/safari-26-ios.json

# G 基线（不反混淆，预期 exit 1）
/usr/bin/time -v ./target/release/challenge --page 'https://debug.challenges.cloudflare.com/' "$DIR" \
  --solve --fingerprint profiles/safari-26-ios.json

# 产物体积
du -sb "$DIR"; ls "$DIR" | wc -l
rm -rf "$DIR"
```

sitekey 取法：`curl -s 'https://debug.challenges.cloudflare.com/' | grep -o 'TURNSTILE_SITE_KEY *= *"[^"]*"'`。
已知约 1/3 的连接会以 `unexpected EOF`（`Error::Network`）失败，重试即可；本轮 6 次运行全部一次成功。
所有临时目录已删除，未提交任何 token / `cf_clearance`。
