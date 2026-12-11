# Module: ocean-cli

无头入口 `ocean`：项目管理、智能体注册表查看与自定义、启动编排运行、查看任务快照（含 verdict、终态原因与父任务报告）、回答停在 Attention 队列里的任务；默认输出按"需要人处理"裁剪。

Status: active | Fan-in: 0（终端用户）| Fan-out: 2

## Dependents (Fan-in: 0)

仓库内无调用方；使用者是终端用户与脚本。测试位于 `tests/cli.rs`。

## Modification Risk

- 改子命令名或必填参数 → **BREAKING**（对用户与脚本）；退出码约定（运行失败 1、用法错误 2）同理。
- 改 `--mock` 解析顺序或与 `--agent` 的互斥关系 → 行为变更，影响文档与测试。
- 改默认视图的筛选规则（`needs_a_person` / `shows_by_default` / `counts_line`）→ 人读输出变化；`--verbose` 与 `--json` 必须保持"不过滤"。
- 改 `run` 的事件打印格式 → 人读输出变化；`--json` 需保持每行一个合法 JSON。
- 改 verdict 标签（`PASS` / `FAIL` / `PARTIAL` / `schema error`）或 `status` 的 reason / report 取法 → 人读输出变化，测试按标签与报告行断言。
- 改 `answer` 的前置校验（任务 id 不存在、任务不在 `AwaitingHuman`、空答案）→ 行为变更：报错文案与退出码被集成测试断言。
- 改默认不带 agent 的行为 → 用户体验变化（当前 `run` 不带 `--agent`/`--mock` 会直接报错）。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 加/改子命令与参数 | `src/main.rs`（clap 定义 + 分发） |
| 改 `run` 的编排参数、事件打印、取消 | `src/main.rs`（`run_goal`、`print_event`、`print_summary`） |
| 改默认视图的筛选与折叠计数 | `src/main.rs`（`Output`、`needs_a_person`、`needs_you`、`shows_by_default`、`counts_line`） |
| 改 `status` 输出（verdict / reason / report / 问题） | `src/main.rs`（`status`、`Detail`、`reason_of`、`persisted_report`、`report_reason`、`persisted_question`、`verdict_label`） |
| 改 `answer` 子命令 | `src/main.rs`（`answer_question`） |
| 改 mock 智能体定位 | `src/main.rs`（`--mock` 解析） |
| 加端到端用例 | `tests/cli.rs` |

## Public API

命令行面（二进制 `ocean`）：

| 命令 | 作用 |
| --- | --- |
| `ocean project create <NAME> [--root DIR] [--agent ID]...` | 建项目、初始化 `.ocean/`、写入项目索引（默认不挂 agent） |
| `ocean project list [--json]` | 列出索引中的项目，损坏的根标记为 broken |
| `ocean agents list [--json]` | 列出内置 + 用户智能体 |
| `ocean agents add --id --name --command [--arg]... [--env K=V]... [--description] [--cwd]` | 校验、写入用户配置并保存 |
| `ocean run --project ROOT_OR_NAME --goal TEXT [--mock] [--agent ID] [--concurrency N] [--max-probes N] [--probe-interval-ms N] [--no-verify] [--attention wait\|fail\|continue] [--json] [--verbose]` | 启动编排、打印事件（含 Attention 与父任务报告）、输出摘要 |
| `ocean status --project ROOT_OR_NAME [--json] [--verbose]` | 读取落盘快照并打印任务状态、verdict、终态原因、待回答的问题与父任务报告（不启动任何 agent） |
| `ocean answer --project ROOT_OR_NAME <TASK_ID> <TEXT> [--mock] [--agent ID]` | 回答停在 Attention 队列的任务并让它单独跑完（`Orchestrator::answer`） |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/main.rs` | 1340 | ⚠ 远超 300 行，建议按子命令拆分模块，含 11 个单元测试 |
| `tests/cli.rs` | 979 | ⚠ 超 300 行，22 个集成用例（真实调用构建出的二进制） |

## Dependencies (Fan-out: 2)

- `crates/ocean-core` → `context::ProjectStore`、`domain`、`events`、`projects`、`registry`、`verdict::Verdict`
- `crates/ocean-orchestrator` → `AgentAssignment`、`AttentionPolicy`、`Orchestrator`、`OrchestratorConfig`、`RunState`、`RunSummary`、`TaskSummary`
- 外部：clap 4（derive；`Cargo.lock` 锁 4.6.10）、tokio（workspace `sync` / `time` / `macros` / `rt` + `rt-multi-thread`、`signal`、`process`）、anyhow、chrono、serde、serde_json

## Interface Contract

- 退出码：运行期失败（未知项目/agent、任务失败、被取消）为 1；clap 用法错误为 2。
- `--mock` 解析顺序：`OCEAN_MOCK_AGENT` → `ocean` 同目录的 `ocean-mock-agent` → `<workspace>/target/debug/ocean-mock-agent`；都没有时报错并列出尝试过的路径。
- `--mock` 与 `--agent` 互斥；`--mock` 生成的 `AgentConfig`（id `mock`）插到项目 agents 最前并用 `AgentAssignment::single("mock")`。
- `run` 在内存里把项目根转成绝对路径（ACP 要求绝对 cwd），不改写 `project.json`。
- **注意力优先的输出**：`Output::of(json, verbose)` 决定三档——`--json` 逐行 JSON 且永不过滤；`--verbose` 打印全部事件与任务行；默认（`NeedsYou`）只打印需要人决策的项：`Event::Attention`、`Event::Error`、任务变为 `Failed`、未完成任务（`run_status` 不是 `completed`）的父任务报告，以及摘要里的等待人 / 失败 / `dropped: …` 任务行，其余折叠成一行 `12 running, 5 completed, 1 needs you`。
- Attention 事件打印完整任务 id（`ocean answer` 要用它）、问题、来源指针与回答命令提示；`status` 的行同样打印完整 id。
- `answer`：答案不能为空；任务 id 必须属于该项目且状态为 `AwaitingHuman`，否则报错退出 1；打印它正在回答的问题（从会话日志读回，没有则提示问题已不在日志里），随后调用 `Orchestrator::answer`，事件按默认视图打印，结束时打印任务最终状态，未 `Completed` 则退出 1。
- verdict 标签固定为 `PASS` / `FAIL` / `PARTIAL` / `schema error`；`schema error` 是宿主自己对"没有可解析 `VERDICT:` 语句"的判定，永不显示成通过。
- `status` 的 reason 优先取会话日志里最后一条 `kind: "task_report"` 的 `error_message:` 行（因此 `paused(no_progress)` / `paused(no_substantive_progress)` / `drifted_from_objective` / `dropped: …` / `blocked: …` / `role_mismatch: …` 能落盘后重现），否则按 verdict 从 `gaps`（FAIL / PARTIAL）或 `issues`（schema error）推导；PASS 不给原因，即使它带 bullet。
- `status` 的 report 打印会话日志里最后一条 `task_report` 的 `key: value` 全文；问题取会话日志里最后一条 `kind: "attention"`（其后若出现 `kind: "answer"` 则视为已回答）；`--json` 在每个任务对象上附加 `reason`、`report`、`question` 与 `question_for`。
- `report_reason` 只读报告里 `error_message:` 那一行（`ponytail:` 跨行原因只显示第一行，报告全文仍在下方）。
- Ctrl-C / SIGINT 调用 `cancel()`，保证租约释放与子进程回收。
- stdout 忽略 EPIPE（`ocean agents list | head` 不 panic）。
- 测试必须把 `XDG_CONFIG_HOME` / `HOME` 指向临时目录，绝不写真实用户配置。

## Tests

- `cargo test -p ocean-cli`（33 个：11 单元 + 22 集成）：slug / 短 id / snake 渲染、每个 verdict 的标签、按 verdict 而非 gaps 推导原因、从报告取终态原因、默认视图只显示需要人处理与已 drop 的任务、`--attention` 默认 `wait` 且三个取值映射到 `AttentionPolicy`、帮助里出现 `--attention` 与 `answer`；集成覆盖建项目后可见、broken 根、`agents list` 预设 ≥ 10、`agents add` 持久化与非法 id、未知项目 / 缺 `--goal` 退出码、`status` 快照与每个 verdict 标签、`status` 打印落盘报告与终态原因、`run --mock` 端到端、`--no-verify`、任务失败非零退出、`run` 打印父任务报告、`--json` 每行可解析，以及 `ocean answer` 在存在其它未完成任务时可用。

- 门禁与 CI：本地与 CI 均通过 `./scripts/verify.sh` 执行（fmt → clippy → build → test → 可选 `--ui`），工作流见 `.github/workflows/ci.yml` 的 `headless` 与 `ocean-ui` 两个 job。

## Key Decisions

- 真实智能体路径未在自动化测试中验证，端到端证据全部来自 mock。
- 不提供 `agents remove`（超出 MVP 范围）。
- 终态原因与父任务报告不写进 `tasks.json`，而是 `status` 从会话 JSONL 里读回，因此不需要活的编排器也能重现。
- 回答走 `Orchestrator::answer()` 而不是自己重放持久化快照：播种与单任务恢复只在编排器里实现一次。
