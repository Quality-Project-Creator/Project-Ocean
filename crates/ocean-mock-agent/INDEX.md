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
- 改 verdict 文法（`VERDICT:` 行 + `- ` bullet）→ 与 `ocean_core` 的 `parse_verdict` 契约失配。
- 改 blocked / `ROLE_MISMATCH` / 最终回复门文案 → 与 `parse_blocked` / `parse_role_mismatch` 及编排器最终回复门失配。
- 改报告块行首（`OCEAN_REPORT:` / `SUMMARY:` / `QUESTION:` / `QUESTION_FOR:`）、状态集合或进展行文法 → 与 `ocean-core` 的报告 / 进展解析契约失配。
- 新增指令 → 兼容（未知指令一律忽略）。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 加/改指令、回答规则、verdict 与各类文案常量 | `src/directives.rs` |
| 改会话表、提示计数、取消、流式、写文件 | `src/server.rs` |
| 改进程入口与 stdio 绑定 | `src/main.rs` |
| 加进程内端到端用例 | `src/tests.rs` |
| 加原始 JSON-RPC 行级用例 | `tests/stdio.rs` |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `COMPLETION_MARKER`、`BLOCKED_PREFIX`、`ROLE_MISMATCH_PREFIX`、`FINAL_REPLY_MARKER`、`VERDICT_SCHEMA` | `src/directives.rs` | 完成标记、blocked / 角色不匹配前缀、最终回复指令标记、verdict 文法指令串 |
| `REPORT_PREFIX`、`SUMMARY_PREFIX`、`QUESTION_PREFIX`、`QUESTION_FOR_PREFIX`、`PROGRESS_PREFIX` | `src/directives.rs` | 结构化报告块的四类行首与校验者进展行行首 |
| `PASSING_VERDICT`、`FAILING_VERDICT`、`PARTIAL_VERDICT`、`SCHEMA_ERROR_REPLY`、`REPEATED_REPLY` | `src/directives.rs` | 三种 verdict 回答、无 verdict 行的 schema 错误回答、固定重复回复 |
| `Verdict`、`ReportState`、`Progress`、`ProgressReason`、`Directives`、`Turn` | `src/directives.rs` | verdict 枚举、报告状态枚举、进展信号与原因、指令集、单回合计划（延迟 / 写文件 / 回答文本） |
| `Directives::parse`、`Directives::is_empty`、`turn(directives, prompt, index, verdicts, finals)`、`answers_a_verdict(directives, prompt, index)`、`is_final_reply(prompt)` | `src/directives.rs` | 指令解析与回答生成 |
| `agent() -> impl ConnectTo<Client>` | `src/server.rs` | ACP 服务端实现 |

指令（提示文本中，前缀 `MOCK:`，到下一个 `MOCK:` 或行尾为止）：`complete_after=N`、`never_complete`、`delay_ms=MS`、`write=<相对路径>::<内容>`、`fail_verification`、`pass_verification`、`fail_verification_first=N`、`echo=<文本>`、`verdict=PASS|FAIL|PARTIAL`、`schema_error_first=N`、`blocked=<文本>`、`blocked_first=N`、`role_mismatch=<原因>`、`repeat_reply`、`empty_final_reply`、`empty_final_reply_first=N`、`report=progress|waiting|ready|blocked|failed|dropped`、`question=<文本>`、`question_for=<指针>`、`progress=yes|no`、`progress_reason=stalled|drifted`；提示中无已知指令时回落到 `OCEAN_MOCK_DIRECTIVES`。

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/main.rs` | 23 | `#[tokio::main(flavor = "current_thread")]`，把 `agent()` 接到 SDK `Stdio` |
| `src/directives.rs` | 1068 | 指令解析、回答规则、单元测试 |
| `src/server.rs` | 259 | ACP 服务端：会话表、提示计数、取消、逐行 update、写文件 |
| `src/tests.rs` | 643 | 进程内端到端（用 SDK client 角色驱动 `agent()`） |
| `tests/stdio.rs` | 333 | 对构建出的二进制说原始 JSON-RPC 行 |

## Dependencies (Fan-out: 0)

外部：`agent-client-protocol` 5.6.1（`stdio` feature）、tokio（workspace：`sync` / `time` / `macros` / `rt`）；dev：`serde_json`。刻意不依赖 `ocean-core`。

## Interface Contract

- 指令优先级：`echo` > 角色不匹配 > blocked > 校验 verdict > 最终回复回合 > 报告块 > 完成报告（`repeat_reply` 顶替完成报告这一档）。
- 报告块（`report=<state>`，仅 worker 回合）：首行 `OCEAN_REPORT: <state>`，次行 `SUMMARY: mock agent: answered prompt <n> of this session`；`waiting` 必带**恰好一行** `QUESTION:`（无 `question=` 时用默认问题），其余状态不带；给了 `question_for=` 才带 `QUESTION_FOR:` 行。`ready` 末行仍发完成标记，`blocked` 另带一行 `OCEAN_TASK_BLOCKED: <文本>`（沿用 `blocked=` 文本，否则用默认阻塞文案），`failed` / `dropped` / `progress` / `waiting` 不发完成标记；`dropped` 回合**不执行** `write=`。状态只认六个小写 token，未知值按未知指令忽略，绝不产生畸形报告块；`question` / `question_for` 的换行与 `\r` 会被压成空格。校验请求与最终回复回合**永不**输出报告块。
- 进展信号（`progress=yes|no` + `progress_reason=stalled|drifted`，缺省 `stalled`）：只追加到**校验回答**的 verdict 行之后（`PROGRESS: yes` / `PROGRESS: no (stalled)` / `PROGRESS: no (drifted)`）；worker 回答与 `schema_error_first` 的无 verdict 行回答都不带。`progress=` / `progress_reason=` / `report=` / `question=` / `question_for=` **不会**让提示变成校验请求。
- 校验判定（**BREAKING**，旧的 `passed` + `issues` 关键词规则已删除）：提示包含**精确**串 `VERDICT: <PASS|FAIL|PARTIAL>`，或存在显式校验指令（`verdict=`、`fail_verification`、`pass_verification`、`fail_verification_first=`、`schema_error_first=`）时回 verdict；默认 PASS。刻意不用 `verify` / `audit` / `passed` / `issues` 关键词（coder 提示词本身会提到）。
- verdict 回答形状：先理由，再**恰好一行** `VERDICT: PASS|FAIL|PARTIAL`；FAIL / PARTIAL 在 verdict 行**之上**列 `- ` bullet 缺口（固定两条，便于缺口指纹熔断测试），PASS 无缺口。`schema_error_first=N` 让本进程前 N 次校验回答完全不含 `VERDICT:` 行。verdict 解析顺序：`schema_error_first` > `verdict=` > `fail_verification` > `fail_verification_first` 门限 > 默认 PASS。
- 显式校验指令会让**任何**提示（包括 coder 提示、以及 `OCEAN_MOCK_DIRECTIVES` 兜底）变成校验请求 —— 校验类指令只能出现在校验者提示里。
- 最终回复门：提示含 `OCEAN_FINAL_REPLY` 时**不推进**会话提示计数（另记 `finals`）、不发完成标记、不执行任何 `write=`（该回合不写文件），回答一句最终摘要；`empty_final_reply` / `empty_final_reply_first=N`（按**会话**计）回答空消息（不流式任何 `session/update`）。
- blocked：`blocked=<文本>` 回单行 `OCEAN_TASK_BLOCKED: <文本>` 且无完成标记；`blocked_first=N` 只在前 N 次提示上报（无 `blocked=` 时用默认阻塞文案）。
- 角色不匹配：`role_mismatch=<原因>` 回单行 `ROLE_MISMATCH: <原因>`。
- `repeat_reply`：每回合都回同一句进度文案，永不上报完成。
- verdict 计数按**进程**（`fail_verification_first=N` / `schema_error_first=N`），final-reply 计数按**会话**。
- `write=` 只允许会话 cwd 内的相对路径；绝对路径或含 `..` 会被拒绝并写到 stderr。
- stdout 只有 JSON-RPC，诊断走 stderr；每行回答发一个 `session/update`（`split_inclusive('\n')`），拼接后等于完整回答。
- 提示轮次在独立任务里跑（`cx.spawn`），慢提示不阻塞分发与 `session/cancel`；被取消的轮次回 `StopReason::Cancelled` 且不流式、不写文件。
- 会话 id 形如 `mock-session-<n>`；未知 session 的 `session/prompt` 以 `invalid_params` 拒绝；不实现 `session/load` 等方法（`method not found`）。
- stdin 关闭后以 0 退出；畸形输入返回 `-32700` 并继续服务。

## Tests

- `cargo test -p ocean-mock-agent`（65 个：29 个指令单测 + 26 个进程内端到端 + 10 个 stdio）：指令解析与回答规则、三种 verdict 与缺口形状、schema 错误、判定规则正反例、最终回复门（无标记 / 不写文件 / 计数不动 / 空回复）、blocked、角色不匹配、重复回复、优先级、六种报告状态与块形状、问题与来源指针、进展行（yes / stalled / drifted，worker 回答不带）、畸形报告守卫、握手、流式、各旧指令行为、取消、未知 session、环境变量指令、畸形输入、未实现方法、干净退出。

- 门禁与 CI：本地与 CI 均通过 `./scripts/verify.sh` 执行（fmt → clippy → build → test → 可选 `--ui`），工作流见 `.github/workflows/ci.yml` 的 `headless` 与 `ocean-ui` 两个 job。

## Key Decisions

- 独立二进制、不依赖 `ocean-core`，以便冒充任意真实智能体。
- 指令写在提示文本里（而不是只靠环境变量），这样同一个进程的不同会话可以表现不同。
- 判定规则用"提示是否要求 verdict 语句"而不是关键词：coder 提示词合法地谈论校验。
