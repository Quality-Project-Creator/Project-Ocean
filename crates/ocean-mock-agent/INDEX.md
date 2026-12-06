# Module: ocean-mock-agent

可脚本化的 ACP v1 假智能体 `ocean-mock-agent`：通过 stdin/stdout 说 ACP，行为由提示里的 `MOCK:` 指令决定，用来覆盖编排器的所有边界情况。

Status: active | Fan-in: 0（代码）| Fan-out: 0

## Dependents (Fan-in: 0)

代码上无依赖方；以**子进程**方式被使用：
- `crates/ocean-acp/tests/mock_agent.rs`、`crates/ocean-orchestrator/tests/orchestration.rs`、`crates/ocean-cli/tests/cli.rs`
- `ocean run --mock`（用户）

## Modification Risk

- 改指令语法或优先级 → **BREAKING**：编排器与三个 crate 的测试断言都依赖。
- 改校验请求的判定规则 → 容易把 coder 轮次误判为校验轮次（反之亦然），属高风险行为变更。
- 改完成标记文案 → 与 `ocean_core::prompts::COMPLETION_MARKER` 失配，编排器将永远等不到完成。
- 改 verdict JSON 形状 → 与 `parse_verification` 契约失配。
- 新增指令 → 兼容（未知指令一律忽略）。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 加/改指令、回答规则、verdict 常量 | `src/directives.rs` |
| 改会话表、提示计数、取消、流式、写文件 | `src/server.rs` |
| 改进程入口与 stdio 绑定 | `src/main.rs` |
| 加进程内端到端用例 | `src/tests.rs` |
| 加原始 JSON-RPC 行级用例 | `tests/stdio.rs` |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `COMPLETION_MARKER`、`PASSING_VERDICT`、`FAILING_VERDICT` | `src/directives.rs` | 完成标记与两种 verdict 文本 |
| `Directives::parse`、`Directives::is_empty`、`reply(directives, prompt, index, verdicts)`、`answers_a_verdict(directives, prompt)` | `src/directives.rs` | 指令解析与回答生成 |
| `agent() -> impl ConnectTo<Client>` | `src/server.rs` | ACP 服务端实现 |

指令（提示文本中，前缀 `MOCK:`，到下一个 `MOCK:` 或行尾为止）：`complete_after=N`、`never_complete`、`delay_ms=MS`、`write=<相对路径>::<内容>`、`fail_verification`、`pass_verification`、`fail_verification_first=N`、`echo=<文本>`；提示中无已知指令时回落到 `OCEAN_MOCK_DIRECTIVES`。

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/main.rs` | 20 | `#[tokio::main(flavor = "current_thread")]`，把 `agent()` 接到 SDK `Stdio` |
| `src/directives.rs` | 268 | 指令解析、回答规则、单元测试 |
| `src/server.rs` | 270 | ACP 服务端：会话表、提示计数、取消、逐行 update、写文件 |
| `src/tests.rs` | 310 | 进程内端到端（用 SDK client 角色驱动 `agent()`） |
| `tests/stdio.rs` | 170 | 对构建出的二进制说原始 JSON-RPC 行 |

## Dependencies (Fan-out: 0)

外部：`agent-client-protocol` 5.6.1（`stdio` feature）、tokio（rt/io-util/sync/time/macros/process）、futures；dev：`serde_json`。刻意不依赖 `ocean-core`。

## Interface Contract

- 指令优先级：`echo` > 本轮是否回答 verdict > 完成报告；完成报告中 `never_complete` 优先于 `complete_after`，`complete_after` 缺省时第 1 次提示即上报完成。
- 校验判定：仅当 `echo` 为空且（`fail_verification` 或 `pass_verification` 或提示同时包含 `passed` 与 `issues`，大小写不敏感）时回 verdict；默认通过。刻意不用 `verify` / `audit` 关键词（coder 提示词本身会提到）。
- verdict 计数按**进程**：`fail_verification_first=N` 只让本进程前 N 次校验失败。
- `write=` 只允许会话 cwd 内的相对路径；绝对路径或含 `..` 会被拒绝并写到 stderr。
- stdout 只有 JSON-RPC，诊断走 stderr；每行回答发一个 `session/update`（`split_inclusive('\n')`），拼接后等于完整回答。
- 提示轮次在独立任务里跑（`cx.spawn`），慢提示不阻塞分发与 `session/cancel`；被取消的轮次回 `StopReason::Cancelled` 且不流式、不写文件。
- 会话 id 形如 `mock-session-<n>`；未知 session 的 `session/prompt` 以 `invalid_params` 拒绝；不实现 `session/load` 等方法（`method not found`）。
- stdin 关闭后以 0 退出；畸形输入返回 `-32700` 并继续服务。

## Tests

- `cargo test -p ocean-mock-agent`（24 个）：指令解析与回答规则、握手、流式、各指令行为、取消、未知 session、环境变量指令、畸形输入、未实现方法、干净退出。

## Key Decisions

- 独立二进制、不依赖 `ocean-core`，以便冒充任意真实智能体。
- 指令写在提示文本里（而不是只靠环境变量），这样同一个进程的不同会话可以表现不同。
