# Module: ocean-cli

无头入口 `ocean`：项目管理、智能体注册表查看与自定义、启动编排运行、查看任务快照。

Status: active | Fan-in: 0（终端用户）| Fan-out: 2

## Dependents (Fan-in: 0)

仓库内无调用方；使用者是终端用户与脚本。测试位于 `tests/cli.rs`。

## Modification Risk

- 改子命令名或必填参数 → **BREAKING**（对用户与脚本）；退出码约定（运行失败 1、用法错误 2）同理。
- 改 `--mock` 解析顺序或与 `--agent` 的互斥关系 → 行为变更，影响文档与测试。
- 改 `run` 的事件打印格式 → 人读输出变化；`--json` 需保持每行一个合法 JSON。
- 改默认不带 agent 的行为 → 用户体验变化（当前 `run` 不带 `--agent`/`--mock` 会直接报错）。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 加/改子命令与参数 | `src/main.rs`（clap 定义 + 分发） |
| 改 `run` 的编排参数、事件打印、取消 | `src/main.rs`（`run_goal`） |
| 改 `status` 输出 | `src/main.rs`（`status`） |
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
| `ocean run --project ROOT_OR_NAME --goal TEXT [--mock] [--agent ID] [--concurrency N] [--max-probes N] [--probe-interval-ms N] [--no-verify] [--json]` | 启动编排、实时打印事件、输出摘要 |
| `ocean status --project ROOT_OR_NAME [--json]` | 读取落盘快照并打印任务状态（不启动任何 agent） |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/main.rs` | 740 | ⚠ 远超 300 行，建议按子命令拆分模块 |
| `tests/cli.rs` | 365 | 12 个集成用例（真实调用构建出的二进制） |

## Dependencies (Fan-out: 2)

- `crates/ocean-core` → `context::ProjectStore`、`domain`、`events`、`projects`、`registry`
- `crates/ocean-orchestrator` → `AgentAssignment`、`Orchestrator`、`OrchestratorConfig`、`RunState`、`RunSummary`
- 外部：clap 4.6（derive）、tokio（rt-multi-thread/macros/signal）、anyhow、serde_json、uuid

## Interface Contract

- 退出码：运行期失败（未知项目/agent、任务失败、被取消）为 1；clap 用法错误为 2。
- `--mock` 解析顺序：`OCEAN_MOCK_AGENT` → `ocean` 同目录的 `ocean-mock-agent` → `<workspace>/target/debug/ocean-mock-agent`；都没有时报错并列出尝试过的路径。
- `--mock` 与 `--agent` 互斥；`--mock` 生成的 `AgentConfig`（id `mock`）插到项目 agents 最前并用 `AgentAssignment::single("mock")`。
- `run` 在内存里把项目根转成绝对路径（ACP 要求绝对 cwd），不改写 `project.json`。
- `status` 的失败原因来自落盘的 `verification.issues`（引擎的内存失败原因不落盘）。
- Ctrl-C / SIGINT 调用 `cancel()`，保证租约释放与子进程回收。
- stdout 忽略 EPIPE（`ocean agents list | head` 不 panic）。
- 测试必须把 `XDG_CONFIG_HOME` / `HOME` 指向临时目录，绝不写真实用户配置。

## Tests

- `cargo test -p ocean-cli`（3 单元 + 12 集成）：建项目后可见、预设 ≥ 10、`agents add` 持久化、非法 id 失败、`status` 快照、`run --mock` 端到端、`--no-verify`、未知项目 / 缺 `--goal` 退出码、`--json` 可解析。

## Key Decisions

- 真实智能体路径未在自动化测试中验证，端到端证据全部来自 mock。
- 不提供 `agents remove`（超出 MVP 范围）。
