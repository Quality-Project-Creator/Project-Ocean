# ocean-acp

ACP（Agent Client Protocol，stdio 上的 JSON-RPC）客户端：把 `AgentConfig` 变成一个活着的子进程连接，并在其上开会话、发提示、流式收输出、取消与关闭。依赖 `ocean-core`（领域类型与 `Event`）、`agent-client-protocol` 5.6.1、`tokio`（`io-util` / `process`）、`tokio-util`（`compat`）。

## 模块

| 文件 | 内容 |
| --- | --- |
| `src/lib.rs` | 声明 `client` / `error` / `permission` 三个私有模块并 `pub use` 其公开项 |
| `src/client.rs` | `spawn`、`ClientOptions`、`AgentConnection`、`AgentSession`、`SessionUpdate`、`PromptOutcome`、子进程监视与错误分类 |
| `src/error.rs` | `AcpError`：七种带类型的失败 |
| `src/permission.rs` | `PermissionPolicy` / `PermissionDecision` / `PermissionRequest` / `PermissionRecord` 与 `decide` |
| `tests/mock_agent.rs` | 对着真实 `ocean-mock-agent` 二进制的集成测试（握手、流式、超时、取消、kill、spawn 失败） |

## 对外入口

```rust
pub use client::{AgentConnection, AgentSession, ClientOptions, PromptOutcome, SessionUpdate, StopReason, spawn};
pub use error::AcpError;
pub use permission::{PermissionDecision, PermissionOption, PermissionOptionKind,
                     PermissionPolicy, PermissionRecord, PermissionRequest};

pub async fn spawn(config: &AgentConfig, cwd: &Path, options: ClientOptions)
    -> Result<AgentConnection, AcpError>;

pub struct ClientOptions {
    pub initialize_timeout: Duration,   // 默认 10s，用于 initialize 与 session/new
    pub prompt_timeout: Duration,       // 默认 600s，用于一轮 session/prompt
    pub permission_policy: PermissionPolicy, // 默认 AutoApprove
}

pub struct SessionUpdate { pub agent_id: String, pub session_id: String, pub text: String }
impl SessionUpdate { pub fn to_event(&self, task_id: Uuid) -> Event }   // -> Event::AgentOutput

pub struct PromptOutcome { pub text: String, pub stop_reason: StopReason }

impl AgentConnection {           // Clone
    pub fn agent_id(&self) -> &str;
    pub async fn new_session(&self, cwd: &Path) -> Result<AgentSession, AcpError>;  // cwd 必须绝对
    pub async fn shutdown(&self);        // 优雅关闭：先给 2s 让 agent 自己退出，再 kill
    pub fn kill(&self);                  // 立即杀进程，在飞请求以 AcpError::AgentExited 失败
    pub async fn closed(&self) -> Option<AcpError>;   // 连接结束后解析；干净结束为 None
    pub fn failure(&self) -> Option<AcpError>;        // 已经结束时的失败原因
    pub fn permission_decisions(&self) -> Vec<PermissionRecord>;
}

impl AgentSession {              // Clone
    pub fn session_id(&self) -> &str;
    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<SessionUpdate>;  // 只收到订阅之后的块
    pub async fn prompt(&self, text: &str) -> Result<PromptOutcome, AcpError>;
    pub async fn cancel(&self) -> Result<(), AcpError>;                 // session/cancel
}

pub enum PermissionPolicy { AutoApprove, Deny,
    Ask(Arc<dyn Fn(&PermissionRequest) -> PermissionDecision + Send + Sync>) }
pub enum PermissionDecision { Allow, Deny, Select(String) }
pub struct PermissionRequest { pub agent_id: String, pub session_id: String,
                               pub tool_call: String, pub options: Vec<PermissionOption> }
pub struct PermissionRecord  { pub request: PermissionRequest, pub decision: PermissionDecision,
                               pub selected: Option<String> }

#[non_exhaustive]
pub enum AcpError { Spawn{..}, Handshake{..}, Protocol{..}, AgentExited{..},
                    Timeout{..}, Cancelled{..}, Closed{..} }   // 每个变体都带 agent_id
```

`StopReason` 直接复用 `agent_client_protocol::v1::schema::StopReason`，`PermissionOption` / `PermissionOptionKind` 同理。

## 验证

```bash
cargo test -p ocean-acp
```

`src/permission.rs` 里是策略选择的单元测试；`tests/mock_agent.rs` 会 spawn 真实的 `ocean-mock-agent`（二进制不存在时自己 `cargo build -p ocean-mock-agent`），覆盖握手、流式先于 prompt 返回、`complete_after`、`never_complete`、脚本写文件、prompt 超时、取消、进程被杀、命令不存在。

## 坑与约束

- **一个连接一个子进程**：`spawn` 用 `Command` 起进程，stdin/stdout 管道接 `ByteStreams`，**stderr 继承**（agent 诊断直接进 Ocean 的 stderr），并设 `kill_on_drop(true)`；最后一个句柄被 drop 也会杀掉子进程。
- **只转发 `agent_message_chunk`**：`Router::on_update` 里非 `AgentMessageChunk` 的 `session/update`（思考、工具调用、计划等）与非文本 `ContentBlock` 一律丢弃——源码有 `ponytail:` 注释，UI 需要时在 `on_update` 里加分支。
- 每个会话保留**全部**文本块（`SessionState::chunks`），`prompt` 用调用时的块数作为起点拼出本轮文本；订阅者掉线会被自动剔除。
- 权限请求在连接的消息循环上同步应答：`AutoApprove` 优先 `allow_once` 再 `allow_always`，`Deny` 优先 `reject_once` 再 `reject_always`，`Select` 给了 agent 没提供的 id 或没有匹配选项时回 `cancelled`；`Ask` 回调**不能阻塞或 await**。
- 错误分类靠 SDK 的 `is_incoming_transport_closed` / `is_connection_terminated`：先等 1s（`EXIT_WAIT`）看子进程退出状态，决定是 `AgentExited` 还是 `Closed`；`REQUEST_CANCELLED` 归为 `Cancelled`。
- `initialize` 完成后才把 `AgentConnection` 交出去；超时或握手失败会主动停服并回收子进程。`shutdown` 是"停止服务 + 关 stdin + 确认进程消失"，优雅等待 2s（`SHUTDOWN_GRACE`）。
