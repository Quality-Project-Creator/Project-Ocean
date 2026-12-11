# Module: ocean-acp

ACP 客户端：把 `AgentConfig` 启动为子进程，通过 stdin/stdout 的 JSON-RPC 完成握手、建会话、发提示、订阅流式输出、取消与权限应答（含按角色的工具天花板）。

Status: active | Fan-in: 1 | Fan-out: 1

## Dependents (Fan-in: 1)

- `crates/ocean-orchestrator` → `spawn`、`AcpError`（`is_transient` / `kind`）、`AgentConnection`、`AgentSession`、`ClientOptions`、`PermissionDecision`、`PermissionPolicy`、`PermissionRecord`（含 `reason`）、`PromptOutcome`

## Modification Risk

- 改 `spawn` / `ClientOptions` 签名 → **BREAKING**：编排器是唯一调用方，需同步 `engine.rs`。
- 改 `PromptOutcome` / `SessionUpdate` 字段 → **BREAKING**：编排器依赖 `text` 与 `to_event`。
- 增删 `AcpError` 变体 → **BREAKING**：编排器按变体决定任务失败原因。
- 改权限默认策略 → 行为变更：默认 `AutoApprove` 是无人值守的前提；编排器目前对每个连接都显式传 `Ceiling(role)`。
- 给 `AcpError` 加方法（`is_transient` / `kind`）或加自由函数 `is_transient_error` → 兼容增强：编排器按它们决定退避重试与"同类问题连续 3 次"计数；改 `TRANSIENT_MARKERS` 关键词表 → 行为变更（是否重试随之改变）。
- 给 `PermissionPolicy` 加变体或给 `PermissionRecord` 加字段 → 兼容增强：编排器只读 `permission_decisions()`，不构造这两个类型。
- 改 `kind_hint` 的取值优先级 → 行为变更：角色天花板的判定结果会变（tool call kind 优先于 tool name，SDK 默认的 `ToolKind::Other` 视为无信号）。
- 扩展转发内容（如 tool call、thought）→ 兼容增强，但需同步编排器与 UI 的展示。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 改子进程启动、环境变量、超时 | `src/client.rs`（`spawn`、`ClientOptions`） |
| 改握手 / 会话 / 提示 / 取消 | `src/client.rs` |
| 改流式输出转发 | `src/client.rs`（`SessionUpdate`、`to_event`） |
| 改错误分类与信息 | `src/error.rs` |
| 改权限策略、角色天花板接线、决策记录 | `src/permission.rs`（分类规则本身在 `ocean-core/src/ceiling.rs`） |
| 加真实智能体的集成测试 | `tests/mock_agent.rs`（换成对应命令） |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `spawn(config, cwd, options) -> Result<AgentConnection, AcpError>` | `src/client.rs` | 启动子进程并完成 `initialize` 握手 |
| `ClientOptions { initialize_timeout, prompt_timeout, permission_policy }` | `src/client.rs` | 默认 10s / 600s / `AutoApprove` |
| `AgentConnection`（`agent_id`、`new_session`、`shutdown`、`kill`、`closed`、`failure`、`permission_decisions`） | `src/client.rs` | 连接句柄，可 Clone |
| `AgentSession`（`session_id`、`subscribe`、`prompt`、`cancel`） | `src/client.rs` | 会话句柄 |
| `PromptOutcome { text, stop_reason }`、`SessionUpdate { agent_id, session_id, text }`（`to_event(task_id)`）、`StopReason`（SDK 类型再导出） | `src/client.rs` | 提示结果与流式块 |
| `AcpError`（Spawn / Handshake / Protocol / AgentExited / Timeout / Cancelled / Closed；`is_transient()`、`kind()`） | `src/error.rs` | 带 agent_id / method / session_id；`is_transient` 区分瞬时故障（Timeout 恒为真、Spawn / Cancelled 恒为假、其余按携带的上下文与关键词表判定），`kind` 给出稳定的种类标识 |
| `is_transient_error(&AcpError) -> bool` | `src/error.rs` | `AcpError::is_transient` 的自由函数形式，便于 `downcast_ref` 后直接传入 |
| `PermissionPolicy`（AutoApprove / Deny / Ask / Ceiling(Role)）、`PermissionRequest`、`PermissionDecision`、`PermissionRecord`（含 `reason`）、`PermissionOption` / `PermissionOptionKind`（SDK 类型再导出） | `src/permission.rs` | 权限策略与决策记录；`Ceiling` 按 `ocean_core::ceiling` 的角色工具天花板放行或拒绝，拒绝理由经 `_meta` 回传 |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/lib.rs` | 20 | 模块声明与再导出 |
| `src/client.rs` | 634 | ⚠ 超 300 行，含连接消息循环 |
| `src/error.rs` | 271 | 错误枚举、瞬时故障判定与种类标识，含 6 个测试 |
| `src/permission.rs` | 422 | ⚠ 超 300 行，权限策略、角色天花板接线与决策映射，含 10 个测试 |
| `tests/mock_agent.rs` | 277 | 对着 mock 二进制的集成测试（10 个用例） |

## Dependencies (Fan-out: 1)

- `crates/ocean-core` → `domain::{AgentConfig, Role}`、`events::Event`、`ceiling::{classify_request, role_allows, RequestKind}`
- 外部：`agent-client-protocol` 5.6.1（稳定 v1，不用 `agent-client-protocol-tokio`）、tokio（workspace `sync` / `time` / `macros` / `rt` + `io-util`、`process`）、tokio-util 0.7（compat）、thiserror、uuid

## Interface Contract

- 一个 `AgentConnection` 对应一个子进程；`cwd` 必须是绝对路径（编排器负责转换）。
- 必须等 `initialize` 响应后才能发其它请求（握手守卫会拒绝抢先请求）。
- 要收到流式块必须在 `prompt` 之前 `subscribe()`；订阅通道无界。
- 只转发 `agent_message_chunk` 文本；thought / tool call / plan 目前丢弃。
- 权限默认自动批准并记录每次决策；`Ask` 回调是同步的，不能阻塞消息循环。
- `Ceiling(role)`：把请求分类成 `RequestKind`（优先 tool call kind，其次 tool name，再次 title，最后 tool call id；SDK 默认的 `ToolKind::Other` 视为无信号）后交给 `role_allows`，允许即按 `AutoApprove` 选最窄的允许项，拒绝即选 reject 项并在 `PermissionRecord::reason` 写下角色、种类与原始 hint；无法分类的请求归 `Other`（放行）。其它三种策略的 `reason` 恒为 `None`。
- 拒绝理由同时回传给智能体：记录里有 `reason` 时，响应带 `_meta["ocean.permission.reason"]`（ACP v1 的权限响应没有理由字段，`_meta` 是唯一的扩展位）；没有 `reason` 时响应不带 `_meta`。
- 瞬时故障判定（`AcpError::is_transient`）：`Timeout` 恒为真；`Spawn`（启动失败不自动重试）与 `Cancelled` 恒为假；`Handshake` / `Closed` 看 `reason`、`AgentExited` 看 `status`、`Protocol` 看 SDK 错误的 code 与消息（含 `data`），命中关键词表（`408` / `429` / `500` / `502` / `503` / `504` / `reset` / `refused` / `timed out` / `timeout` / `temporarily` / `rate limit` / `overloaded`，大小写不敏感）或 JSON-RPC internal error（`-32603`）即为瞬时。`AcpError::kind()` 返回 `spawn` / `handshake` / `protocol` / `agent_exited` / `timeout` / `cancelled` / `closed`。
- agent 没给匹配选项时回 `cancelled`（`selected` 为 `None`）。
- 子进程 stderr 直接继承；提示超时会丢弃请求并发送 `$/cancel_request`；最后一个句柄被 drop 或超时会杀掉子进程。
- 进程死亡通过 stdout EOF 变成挂起请求的错误，并归类为 `AgentExited`。

## Tests

- `cargo test -p ocean-acp`（26 个：16 个单测 + 10 个集成）。权限单测覆盖自动批准 / 拒绝 / 回调选 id / 未知 id 取消 / 无匹配选项、角色天花板全矩阵、拒绝原因文本、kind 优先于 name、无法分类归 `Other`、其它策略不带 `reason`、拒绝理由经 `_meta` 回传；错误单测覆盖每个变体的 `kind` 与 `is_transient`、瞬时与非瞬时的 `Protocol` / `AgentExited` / `Closed` / `Handshake` 上下文、大小写不敏感与整张关键词表、Spawn / Cancelled 恒不瞬时、自由函数与方法一致；集成覆盖握手与会话 id、普通提示返回 `end_turn`、流式先于 prompt 返回、`complete_after=2`、`never_complete`、`write=` 落盘、提示超时、取消、进程被杀、命令不存在。
- 依赖 `target/<profile>/ocean-mock-agent`，缺失时测试会先 `cargo build -p ocean-mock-agent`。

- 门禁与 CI：本地与 CI 均通过 `./scripts/verify.sh` 执行（fmt → clippy → build → test → 可选 `--ui`），工作流见 `.github/workflows/ci.yml` 的 `headless` 与 `ocean-ui` 两个 job。

## Key Decisions

- 用 `tokio::process::Command` + `tokio_util::compat` + SDK `ByteStreams`，而不是 SDK 的 `process` 特性：需要自己设置 cwd、检测进程死亡并能主动 kill。
- 握手在 `connect_with` 的 foreground 完成，之后把连接交给外部句柄。
- 角色天花板本身是 `ocean-core` 的纯函数，本 crate 只负责把 ACP 请求分类后调用它，避免两处各写一份"校验者不能写"。
