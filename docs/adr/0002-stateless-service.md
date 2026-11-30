# 服务无状态：proxy 与 profile 每次请求自带

**Status**: accepted (2026-11-30)

## Context

FlareSolverr 的 `sessions.*` 存在是为了复用浏览器启动开销和 cookie jar：一个 session 钉住
一个浏览器进程、一个代理、一份 cookie。cfsolve 每次 solve 都新起 client 与 jar，没有进程可复用，
也就没有 session 可以对应。

同时调用方有自己的硬约束（`anyget-crawler-sl` 的 ADR 0001）：解盾与取单必须**同代理同 session**，
`cf_clearance` 绑 IP + UA。这个 session 由调用方拥有，服务插手只会让「谁的 cookie 生效」变模糊。

## Decision

服务不保存任何跨请求状态：不分配 session id、不持有 cookie jar、不在服务端缓存
`cf_clearance`。`proxy` 与 `profile` 在每个请求里传入，服务只保证「这一次 solve 全程用这一个
代理、这一个身份」。

## Considered Options

- **服务端 session + jar**：能复用 clearance，省掉重复解盾。放弃，因为抓包里「有效但非最新」的
  `cf_clearance` 照样被 429 挑战，缓存把陈旧凭证交出去是负收益；而且服务端再存一份 jar 会让
  调用方无法判断生效的是哪一份。
- **无状态 + 进程内按 proxy 串行**：保留，作为无状态的补充——同一出口 IP 上并发解盾有被 CF
  盯上的风险，串行锁不引入跨请求状态，只引入排队。

## Consequences

- 服务不设默认代理。`proxy` 在契约里是**必填**（直连要显式哨兵），缺失 → `400`；因为 wreq 在
  `proxy = None` 时会继承 `HTTP_PROXY` / `HTTPS_PROXY` / `ALL_PROXY` 环境变量，容器里残留的 env
  会让「无兜底」的承诺静默失效，而 `cf_clearance` 绑 IP，走了隐藏代理后交回的 cookie 对调用方无用。
  实现上服务启动时清空这些变量。
- 服务可以任意水平扩副本，代价是「同 proxy 串行」只在**同一副本内**成立；多副本下的语义留待
  `.scratch/cfsolve-server/map.md` 的 Not yet specified 处理。
