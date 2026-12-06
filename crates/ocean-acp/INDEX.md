# Module: ocean-acp

ACP 客户端：把 `AgentConfig` 启动为子进程，通过 stdin/stdout 的 JSON-RPC 完成握手、建会话、发提示、订阅流式输出、取消与权限应答。

Status: active | Fan-in: 1 | Fan-out: 1

## Dependents (Fan-in: 1)

- `crates/ocean-orchestrator` → `spawn`、`AgentConnection`、`AgentSession`、`ClientOptions`、`PermissionPolicy`

## Modification Risk

- 改 `spawn` / `ClientOptions` 签名 → **BREAKING**：编排器是唯一调用方，需同步 `engine.rs`。
- 改 `PromptOutcome` / `SessionUpdate` 字段 → **BREAKING**：编排器依赖 `text` 与 `to_event`。
- 增删 `AcpError` 变体 → **BREAKING**：编排器按变体决定任务失败原因。
- 改权限默认策略 → 行为变更：默认 `AutoApprove` 是无人值守的前提。
- 扩展转发内容（如 tool call、thought）→ 兼容增强，但需同步编排器与 UI 的展示。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 改子进程启动、环境变量、超时 | `src/client.rs`（`spawn`、`ClientOptions`） |
| 改握手 / 会话 / 提示 / 取消 | `src/client.rs` |
| 改流式输出转发 | `src/client.rs`（`SessionUpdate`、`to_event`） |
| 改错误分类与信息 | `src/error.rs` |
| 改权限策略与记录 | `src/permission.rs` |
| 加真实智能体的集成测试 | `tests/mock_agent.rs`（换成对应命令） |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `spawn(config, cwd, options) -> Result<AgentConnection, AcpError>` | `src/client.rs` | 启动子进程并完成 `initialize` 握手 |
| `ClientOptions { initialize_timeout, prompt_timeout, permission_policy }` | `src/client.rs` | 默认 10s / 600s / `AutoApprove` |
| `AgentConnection`（`agent_id`、`new_session`、`shutdown`、`kill`、`closed`、`failure`、`permission_decisions`） | `src/client.rs` | 连接句柄，可 Clone |
| `AgentSession`（`session_id`、`subscribe`、`prompt`、`cancel`） | `src/client.rs` | 会话句柄 |
| `PromptOutcome { text, stop_reason }`、`SessionUpdate { agent_id, session_id, text }`（`to_event(task_id)`） | `src/client.rs` | 提示结果与流式块 |
| `AcpError`（Spawn / Handshake / Protocol / AgentExited / Timeout / Cancelled / Closed） | `src/error.rs` | 带 agent_id / method / session_id |
| `PermissionPolicy`（AutoApprove / Deny / Ask）、`PermissionRequest`、`PermissionDecision`、`PermissionRecord` | `src/permission.rs` | 权限策略与决策记录 |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/lib.rs` | 35 | 模块声明与 crate 意图 |
| `src/client.rs` | 635 | ⚠ 超 300 行，含连接消息循环 |
| `src/error.rs` | 55 | 错误枚举 |
| `src/permission.rs` | 133 | 权限策略与决策映射 |
| `tests/mock_agent.rs` | 372 | 对着 mock 二进制的集成测试（14 个用例） |

## Dependencies (Fan-out: 1)

- `crates/ocean-core` → `domain::AgentConfig`、`events::Event`
- 外部：`agent-client-protocol` 5.6.1（稳定 v1，不用 `agent-client-protocol-tokio`）、tokio（io-util/process/rt/sync/time/macros）、tokio-util（compat）、futures、thiserror、uuid

## Interface Contract

- 一个 `AgentConnection` 对应一个子进程；`cwd` 必须是绝对路径（编排器负责转换）。
- 必须等 `initialize` 响应后才能发其它请求（握手守卫会拒绝抢先请求）。
- 要收到流式块必须在 `prompt` 之前 `subscribe()`；订阅通道无界。
- 只转发 `agent_message_chunk` 文本；thought / tool call / plan 目前丢弃。
- 权限默认自动批准并记录每次决策；`Ask` 回调是同步的，不能阻塞消息循环。
- 子进程 stderr 直接继承；提示超时会丢弃请求并发送 `$/cancel_request`；最后一个句柄被 drop 或超时会杀掉子进程。
- 进程死亡通过 stdout EOF 变成挂起请求的错误，并归类为 `AgentExited`。

## Tests

- `cargo test -p ocean-acp`（14 个）：握手、会话 id、提示返回 `end_turn`、流式先于 prompt 返回、`complete_after=2`、`never_complete`、`write=` 落盘、提示超时、取消 `delay_ms`、进程被杀、命令不存在、权限决策映射。
- 依赖 `/workspace/target/debug/ocean-mock-agent`，缺失时测试会先 `cargo build -p ocean-mock-agent`。

## Key Decisions

- 用 `tokio::process::Command` + `tokio_util::compat` + SDK `ByteStreams`，而不是 SDK 的 `process` 特性：需要自己设置 cwd、检测进程死亡并能主动 kill。
- 握手在 `connect_with` 的 foreground 完成，之后把连接交给外部句柄。
