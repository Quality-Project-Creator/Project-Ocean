# Module: ocean-orchestrator

主智能体：把目标拆成任务，按批次与并发上限调度，为每个任务新建子智能体会话并追问到它主动上报完成，再交给独立校验智能体审核，不通过则带问题回退重试；写路径重叠自动串行化。

Status: active | Fan-in: 2 | Fan-out: 2

## Dependents (Fan-in: 2)

- `crates/ocean-cli` → `Orchestrator`、`OrchestratorConfig`、`AgentAssignment`、`RunState`、`RunSummary`
- `crates/ocean-ui` → `Orchestrator`、`OrchestratorConfig`、`AgentAssignment`、`RunSnapshot`、`RunState`、`RunSummary`

## Modification Risk

- 改 `Orchestrator::new` / `run` / `execute` 签名 → **BREAKING**：CLI 与 UI 都要改。
- 改 `RunSnapshot` / `RunSummary` / `TaskSummary` 字段 → **BREAKING**：UI 看板与 CLI 摘要都依赖。
- 改 `OrchestratorConfig` 默认值 → 行为变更：CLI 默认参数与 UI（用 `default()`）会一起变。
- 改批次/并发/依赖语义 → 行为变更：验收测试断言批次串行、并发峰值、重试耗尽。
- 改事件发射顺序或持久化时机 → 行为变更：UI 每个事件后取快照，CLI 打印依赖事件流。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 改规划提示词解析 / 回退单任务 | `src/engine.rs`（`plan`） |
| 改批次、并发、依赖调度 | `src/engine.rs`（`run_batch`、并发闸门） |
| 改完成确认循环（探测间隔/上限/探测文案） | `src/engine.rs` |
| 改校验流程、重试、verifier 进程复用 | `src/engine.rs` |
| 改写锁申请/释放与 TTL reaper | `src/engine.rs` |
| 改事件发射、落盘、取消 | `src/engine.rs` |
| 改配置项 / 角色到 agent 的映射 / 快照与摘要类型 | `src/types.rs` |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `Orchestrator::new(project, store, registry, config, assignment)` | `src/lib.rs` | 可 Clone |
| `subscribe() -> broadcast::Receiver<Event>`、`snapshot() -> RunSnapshot`、`async cancel()` | `src/lib.rs` | 观测与取消 |
| `async plan(&str) -> Vec<Task>`、`async execute(Vec<Task>) -> RunSummary`、`async run(&str) -> RunSummary` | `src/lib.rs` | 规划与执行 |
| `OrchestratorConfig { concurrency, probe_interval, max_probes, initialize_timeout, prompt_timeout, verify, lock_ttl }` | `src/types.rs` | 运行参数 |
| `AgentAssignment { orchestrator, coder, verifier }`（`single`、`for_project`、`id_for`） | `src/types.rs` | 角色 → agent id |
| `RunState`、`RunSnapshot { project_id, run, tasks, leases }`、`RunSummary { tasks, started_at, finished_at, cancelled }`、`TaskSummary { id, title, role, batch, state, attempts, started_at, finished_at, reason }` | `src/types.rs` | 观测类型 |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/lib.rs` | 167 | 对外 API、文档与不变量说明 |
| `src/engine.rs` | 969 | ⚠ 远超 300 行，建议按职责拆分（规划 / 调度 / 执行 / 校验 / 事件） |
| `src/types.rs` | 153 | 配置、分配、快照与摘要类型 |
| `tests/orchestration.rs` | 651 | 集成测试（15 个），驱动 mock 智能体 |

## Dependencies (Fan-out: 2)

- `crates/ocean-core` → `context::ProjectStore`、`domain::*`、`events::Event`、`lock::{FileLockManager, WriteLease, LeaseInfo}`、`prompts::*`、`registry::AgentRegistry`
- `crates/ocean-acp` → `spawn`、`AgentConnection`、`AgentSession`、`ClientOptions`、`PermissionPolicy`
- 外部：tokio（rt-multi-thread/process/sync/time/macros）、anyhow、uuid、chrono、serde、serde_json

## Interface Contract

- 批次按 `batch` 升序严格串行；批内并发不超过 `concurrency`；任务仅当所有 `depends_on` 为 `Completed` 才启动，依赖终态非 `Completed` 则该任务 `Failed`。
- 每个执行尝试都新建智能体进程与 ACP 会话（Project Ocean 自带身份的子智能体），首条提示注入角色提示词 + 项目上下文（`.ocean/AGENTS.md` 与写路径父目录的 `INDEX.md`）。
- 完成确认循环：每次提示后检查 `reports_completion`；未上报则等 `probe_interval` 再发探测提示，最多 `max_probes` 次，耗尽即失败并记录探测次数。探测文案不得包含 `passed` / `issues`（会被 mock 当成校验请求）。
- 校验：整个 run 共享一个 verifier 进程，每次校验开新会话；通过 → `Completed`，否则 `attempts < max_attempts` 时回队并把 issues 作为 `prior_issues` 注入下一次尝试，耗尽 → `Failed`。
- 写租约覆盖整个尝试（含校验），`LockAcquired` / `LockReleased` 必成对；`started_at` 在拿到租约后记录、`finished_at` 在释放租约前记录。
- 每次状态变更发 `TaskStateChanged` 并保存 `tasks.json`；提示、回复、校验结论追加到 `sessions/<task-id>.jsonl`；失败发 `Event::Error`。
- `plan` / `execute` 开头重置取消标志；`cancel()` 会等待收尾（释放租约、标记 `Cancelled`、关闭子进程）后才返回。
- 单个任务失败不得中止同批次其它任务；attempt 内 panic 会把同批在飞任务标为 `Failed`（无法归因到单任务）。

## Tests

- `cargo test -p ocean-orchestrator`（15 集成 + 1 doctest）：规划回退、多任务多批次不重叠、路径冲突串行化 / 无冲突并行、`complete_after=3`、探测耗尽、校验失败回退、校验耗尽标记失败、并发上限（5 任务 / `concurrency = 2`）、事件序列与落盘、取消、agent 启动失败。
- 依赖 mock 二进制 `/workspace/target/debug/ocean-mock-agent`（缺失时测试会构建它）。

## Key Decisions

- 独立成 crate 而非放进 `ocean-core`，以避免 `ocean-core` ↔ `ocean-acp` 循环依赖。
- verifier 进程按 run 复用（会话每次新建），既保留独立校验身份，又避免为每次校验重启进程。
- 规划失败回退为单任务且不声明写路径，因此不申请租约。
