# ocean-orchestrator

主代理：一次运行（run）的全部编排逻辑——让 orchestrator 角色 agent 拆解目标、按批次调度、每次尝试起新进程新会话、完成确认循环、独立 verifier 审计与重试、文件写租约、事件广播与 `.ocean/` 落盘。依赖 `ocean-core` 与 `ocean-acp`。

## 模块

| 文件 | 内容 |
| --- | --- |
| `src/lib.rs` | `Orchestrator`（公开 API）与运行骨架：批次排序去重、逐批 `run_batch`、reaper、`finish_run` |
| `src/types.rs` | `OrchestratorConfig`、`AgentAssignment`、`RunState`、`RunSnapshot`、`TaskSummary`、`RunSummary` |
| `src/engine.rs` | `Engine`：共享状态、事件、持久化、取消令牌、规划、调度、单次尝试的提示词/轮次/校验 |
| `tests/orchestration.rs` | 对着真实 `ocean-mock-agent` 的端到端测试（规划回退、多批次、锁、完成循环、校验重试、取消等） |

## 对外入口

```rust
pub use types::{AgentAssignment, OrchestratorConfig, RunSnapshot, RunState, RunSummary, TaskSummary};

impl Orchestrator {                       // Clone；每个克隆驱动同一次运行
    pub fn new(project: Project, store: ProjectStore, registry: AgentRegistry,
               config: OrchestratorConfig, assignment: AgentAssignment) -> Self;
    pub fn subscribe(&self) -> broadcast::Receiver<Event>;
    pub fn snapshot(&self) -> RunSnapshot;
    pub async fn plan(&self, goal: &str) -> Vec<Task>;          // 从不失败：解析不了就回退单任务
    pub async fn execute(&self, tasks: Vec<Task>) -> RunSummary;
    pub async fn run(&self, goal: &str) -> RunSummary;          // plan + execute
    pub async fn cancel(&self);                                 // 等运行离开 Planning/Running
}

pub struct OrchestratorConfig {
    pub concurrency: usize,             // 默认 4（实际下限 1）
    pub probe_interval: Duration,       // 默认 30s
    pub max_probes: u32,                // 默认 20
    pub initialize_timeout: Duration,   // 默认 30s
    pub prompt_timeout: Duration,       // 默认 900s
    pub verify: bool,                   // 默认 true
    pub lock_ttl: Option<Duration>,     // 默认 None
}

pub struct AgentAssignment { pub orchestrator: String, pub coder: String, pub verifier: String }
impl AgentAssignment {
    pub fn single(agent_id: impl Into<String>) -> Self;
    pub fn for_project(project: &Project) -> Option<Self>;   // 项目的第一个 agent；没有则 None
    pub fn id_for(&self, role: Role) -> &str;                 // Docs 也走 coder
}

pub enum RunState { Idle, Planning, Running, Cancelled, Finished }      // serde snake_case，Idle 为默认
pub struct RunSnapshot { pub project_id: Uuid, pub run: RunState,
                         pub tasks: Vec<Task>, pub leases: Vec<LeaseInfo> }
pub struct TaskSummary { pub id: Uuid, pub title: String, pub role: Role, pub batch: u32,
                         pub state: TaskState, pub attempts: u32,
                         pub started_at: Option<DateTime<Utc>>, pub finished_at: Option<DateTime<Utc>>,
                         pub reason: Option<String> }
pub struct RunSummary { pub tasks: Vec<TaskSummary>, pub started_at: DateTime<Utc>,
                        pub finished_at: DateTime<Utc>, pub cancelled: bool }
```

## 验证

```bash
cargo test -p ocean-orchestrator
```

`tests/orchestration.rs` 用 `OCEAN_MOCK_DIRECTIVES` 与提示内 `MOCK:` 指令驱动真实 mock agent，断言：规划失败回退、batch 不重叠、路径冲突串行 / 不冲突并行、完成循环发了几次探测、探测上限失败、校验失败重试并把 issues 带进第二次提示、verifier 任务只有一轮、TTL 租约被回收、状态序列与输出流、取消后无残留租约、agent 起不来只失败自己的任务、依赖失败的任务带原因失败。

## 坑与约束

- **批次严格串行**：`batch` 排序去重后逐个放行，前一批结束才进下一批；批内 `ready()` 要求依赖全部 `Completed`，`fail_blocked()` 会把被失败依赖挡住的任务直接置 `Failed`（`ready` 是按任务数二次复杂度，有 `ponytail:` 注释）。
- **一次尝试 = 一个新进程 + 一个新会话**：coder/docs/verifier 任务每次尝试都重新 `spawn` + `new_session`（cwd = 项目根目录）；**verifier 进程是例外**，整次运行只起一个（`AsyncMutex<Option<AgentConnection>>`，失败时重建），每次校验开新会话。
- **完成确认循环的边界**：`while !reports_completion(&text)`，每次先等 `probe_interval` 再发状态确认（`probe_message()` 刻意不含 `passed`/`issues`），`probes >= max_probes` 即 `Failed`。取消会打断等待。
- **校验与重试**：`verify = false` 时上报完成即 `Completed`；否则 `Verifying` → 通过 `Completed`；不通过且 `attempt < task.max_attempts` 回到 `Queued`（`Outcome::Retry`），下次提示带"先前的验证问题"；预算用尽 `Failed`。`Role::Verifier` 的任务只有一轮提示，verdict 决定成败。
- **租约在尝试之前拿、在尝试之后放**：`mark_finished` 先于 `drop(lease)`，所以后一个任务一定在前一个结束之后才启动；`LockAcquired` / `LockReleased` 事件成对发出（没拿到租约就不发）。
- **事件总线是 `tokio::sync::broadcast`，缓冲 1024**（`EVENT_BUFFER`）；订阅者落后会收到 `Lagged`。取消中的轮次最多等 2s（`CANCEL_GRACE`）就让 future 被 drop。
- **agent 查找顺序**：先项目自己的 `agents`，再注册表；都找不到报"configured neither in the project nor in the registry"。权限策略硬编码 `PermissionPolicy::AutoApprove`。
- **项目上下文** = `.ocean/AGENTS.md` + 每个写入路径**父目录**的 `INDEX.md`（只取父目录，源码有 `ponytail:` 注释）；提示词里的写路径是相对项目根目录的。
- 规划失败时回退生成的那个 coder 任务 `write_paths` 为空，因此不加任何锁（`ponytail:` 注释）。
- `lock_ttl` 的 reaper 周期是 `ttl / 2`，只回收租约并发 `Event::Error`，**不会中止**仍持有租约的尝试（`ponytail:` 注释）；reaper 在运行结束后 abort。
- 落盘：每次状态变化都重写 `tasks.json`；`sessions/<task_id>.jsonl` 记录 `prompt` / `reply` / `verification` / `error` / `cancelled` 五类条目。
