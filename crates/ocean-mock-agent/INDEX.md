# ocean-mock-agent

可脚本化的 ACP v1 测试替身，二进制名 `ocean-mock-agent`：通过 stdin/stdout 说 ACP（`initialize`、`session/new`、`session/prompt`、`session/cancel`），行为由提示里的 `MOCK:` 指令决定。`ocean run --mock`、`ocean-acp` 与 `ocean-orchestrator` 的集成测试都靠它覆盖边界情况。依赖 `agent-client-protocol` 5.6.1（`stdio` feature）与 `tokio`；`serde_json` 只在 dev-dependencies 里。

## 模块

| 文件 | 内容 |
| --- | --- |
| `src/main.rs` | `#[tokio::main(flavor = "current_thread")]`，把 `server::agent()` 接到 `agent_client_protocol::Stdio` |
| `src/directives.rs` | `Directives::parse` / `apply`、`reply`、`answers_a_verdict`、两个 verdict 常量与完成标记 |
| `src/server.rs` | ACP 服务端：会话表、提示计数、取消 watch、逐行 `session/update`、脚本写文件 |
| `src/tests.rs` | 进程内端到端测试：用 SDK 的 client 角色驱动 `server::agent()` |
| `tests/stdio.rs` | 对着构建出来的二进制说原始 JSON-RPC 行的测试 |

## 指令

前缀 `MOCK:`；一条指令到下一个 `MOCK:` 或行尾为止，前后空白被裁掉；未知指令与解析不了的值被忽略。提示里没有任何已知指令时，回落到环境变量 `OCEAN_MOCK_DIRECTIVES`。

| 指令 | 字段 | 效果 |
| --- | --- | --- |
| `MOCK:complete_after=N` | `complete_after: Option<u32>` | 从本会话第 N 次提示起上报完成 |
| `MOCK:never_complete` | `never_complete: bool` | 永不上报完成 |
| `MOCK:delay_ms=MS` | `delay_ms: Option<u64>` | 回答前睡眠（可被 `session/cancel` 打断） |
| `MOCK:write=路径::内容` | `writes: Vec<(String, String)>` | 在会话 cwd 内写文件，可重复 |
| `MOCK:fail_verification` | `fail_verification: bool` | 校验请求答失败 verdict |
| `MOCK:pass_verification` | `pass_verification: bool` | 校验请求答通过 verdict |
| `MOCK:fail_verification_first=N` | `fail_verification_first: Option<u32>` | 本进程前 N 次校验答失败，之后通过 |
| `MOCK:echo=文本` | `echo: Option<String>` | 逐字回答该文本 |

## 关键入口

```rust
// directives.rs
pub const COMPLETION_MARKER: &str = "OCEAN_TASK_COMPLETE";
pub const PASSING_VERDICT: &str = r#"{"passed": true, "issues": []}"#;
pub const FAILING_VERDICT: &str =
    r#"{"passed": false, "issues": ["mock agent: verification was scripted to fail"]}"#;

impl Directives { pub fn parse(text: &str) -> Self; pub fn is_empty(&self) -> bool }
pub fn reply(directives: &Directives, prompt: &str, index: u32, verdicts: u32) -> String;
pub fn answers_a_verdict(directives: &Directives, prompt: &str) -> bool;

// server.rs
pub fn agent() -> impl ConnectTo<Client>;
```

`reply` 的 `index` 是本会话内 1-based 的提示序号，`verdicts` 是本进程此前已回答的校验次数。

## 验证

```bash
cargo test -p ocean-mock-agent
```

`src/directives.rs` 有解析与回答规则的单元测试；`src/tests.rs` 用 SDK 的 client 角色在进程内驱动 agent（握手、流式、指令行为、取消、未知 session 被拒）；`tests/stdio.rs` 用原始 JSON-RPC 行驱动构建出的二进制（握手 + prompt、环境变量指令、畸形输入返回 `-32700` 且继续服务、未实现方法返回 `-32601`、关闭 stdin 后干净退出）。

## 坑与约束

- **指令优先级**：`echo` 最高（直接返回该文本，不看其它指令）；其次是"这一轮是否回答 verdict"；都没有才是完成报告。完成报告里 `never_complete` 优先于 `complete_after`，`complete_after` 缺省时第 1 次提示就上报完成。
- **校验判定规则**：只有 `echo` 为空、且（`fail_verification` 或 `pass_verification` 或提示同时包含 `passed` 与 `issues`，大小写不敏感）时，这一轮才回 verdict。刻意**不**用 `verify` / `audit` 关键词——Project Ocean 的 coder 提示词本身会提到 verifier 与审计，关键词匹配会把编码轮次误判成校验。默认（无 `fail_verification`）的校验答案是通过。
- verdict 计数按**进程**而不是按会话：`fail_verification_first=N` 只让本进程的前 N 次校验失败。
- 写文件只允许会话 cwd 内的相对路径：绝对路径或含 `..` 的路径会被拒绝并打印到 stderr（测试断言 `../escaped.txt` 不会被创建）。
- 每行回答发一个 `session/update`（`split_inclusive('\n')`），所以客户端能看到多个块且拼起来等于完整回答；诊断信息只写 stderr，stdout 只有 JSON-RPC。
- 提示轮次在独立任务里跑（`cx.spawn(run_turn(...))`），慢提示不会阻塞分发循环，也不会拖慢 `session/cancel`；被取消的轮次回 `StopReason::Cancelled` 且不流式任何内容。
- 会话 id 形如 `mock-session-<n>`；未知 session 的 `session/prompt` 以 `invalid_params` 拒绝。
- 它不实现 `session/load` 等其它方法（回 `method not found`），也不声明 `load_session` 能力。
