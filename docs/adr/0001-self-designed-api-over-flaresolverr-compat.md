# 服务自研 REST 契约，不兼容 FlareSolverr 的 `/v1`

**Status**: accepted (2026-11-30)

## Context

把 cfsolve 包成 HTTP 服务时，仓库旁边正好有一份 FlareSolverr 3.5.2 的完整行为契约
（`~/clone/FlareSolverr/docs/api/`），包括 `/v1` 的五个命令、envelope、错误catalogue，以及
一份逐条列出「cfsolve 当后端能覆盖什么」的 parity 说明（`~/clone/FlareSolverr/docs/impl/cfsolve-parity.md`
矩阵 #4–5）。

一开始的方向是沿用它的形状。但那份契约的价值恰恰在于它的缺陷也被冻结：`solution.status`
恒为 200、`solution.headers` 恒为 `{}`、所有失败一律 500、`request.post` 只能拼表单因此
表达不了原始 body 与请求头、`sessions.*` 依赖一个 cfsolve 没有的浏览器进程概念。

## Decision

服务重新设计 API：REST 资源式（`POST /turnstile`、`POST /clearance`、
`POST /clearance/from-response` 之类），HTTP 状态码 + 结构化错误 `code` + `retryable`，
无状态，无 `cmd` 字符串，无 FlareSolverr envelope。`docs/api/` 与本仓库的关系降级为
**需求清单与参考素材**，不再是契约。

## Considered Options

- **逐字节兼容 3.5.2（含缺陷）**：Prowlarr / Jackett / Sonarr 可以无改动直接指过来。放弃，
  因为唯一调用方是自家的 `anyget-crawler-sl`，而它需要的「传入 429 挑战页并整链跑完」在
  那套契约里没有位置。
- **形状兼容 + 允许超集**：保留 envelope 与五个命令，新能力以新增 cmd 出现。放弃，因为
  cfsolve 覆盖不了的三个命令（`sessions.*`、渲染后的 `solution.response`、截图）必须一直
  挂着假语义，代价比一次干净的自研更高。

## Consequences

- 与 FlareSolverr 生态的兼容性是一次性放弃的；要再拿回来只能靠一个转换层。
- API 的形状（路径、字段、错误码）必须在 `docs/api/` 里自己立起来，且没有现成消费者帮我们
  验证它——验收要靠 `.scratch/cfsolve-server/issues/06-task-acceptance-harness.md`。
