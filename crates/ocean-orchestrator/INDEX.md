# Module: ocean-orchestrator

主智能体：把目标拆成任务（只路由），按批次与并发上限调度，为每个任务新建子智能体会话，按它的结构化报告追问到上报完成，再过最终回复门，交给独立校验智能体按 `VERDICT:` 严格文法审核并读取实质进展信号，不通过则带着缺口回退重试；报告状态机、Attention 队列与回答恢复、四个熔断、blocked 协议、角色不匹配早退、瞬时故障退避重试、角色工具天花板与结构化父任务报告都在这里。

Status: active | Fan-in: 2 | Fan-out: 2

## Dependents (Fan-in: 2)

- `crates/ocean-cli` → `AgentAssignment`、`AttentionPolicy`、`Orchestrator`、`OrchestratorConfig`、`RunState`、`RunSummary`、`TaskSummary`
- `crates/ocean-ui` → `AgentAssignment`、`Orchestrator`、`OrchestratorConfig`、`RunSnapshot`、`RunState`、`RunSummary`（测试里另用 `FILE_CHANGE_LIMITATIONS`）

## Modification Risk

- 改 `Orchestrator::new` / `run` / `execute` / `answer` 签名 → **BREAKING**：CLI 与 UI 都要改。
- 改 `RunSnapshot` / `RunSummary` / `TaskSummary` / `TaskReport` 字段 → **BREAKING**：UI 看板与 CLI 摘要都依赖；`TaskSummary` 已带 `verdict` / `report` / `awaiting_human` / `question`。
- 增删 `OrchestratorConfig` 字段或改默认值 → 行为变更：CLI 只覆盖 `concurrency` / `probe_interval` / `max_probes` / `verify` / `attention_policy`，其余走 `default()`；UI 全部走 `default()`，所以改默认值会同时改 UI 行为。
- 改 `repeated_not_met_limit` / `repeated_reply_limit` / `blocked_turn_limit` / `no_progress_limit` 语义 → 行为变更：四个熔断/阻塞阈值的测试断言直接依赖。
- 改 `AttentionPolicy` 的三个策略语义 → 行为变更：等待人的任务在无人值守时是停放、失败还是继续追问随之改变。
- 改报告状态机的分支（`read_turn`）或"报告块优先于旧标记"的优先级 → 行为变更：六种状态的集成测试逐条断言。
- 改 `answer` 的持久化播种（`seed`）与单任务恢复（`resume`）→ 行为变更：全新进程回答被停放任务的路径依赖它。
- 改瞬时重试的次数、退避或"同类问题连续 3 次"计数 → 行为变更：重试测试断言最多 3 次、启动失败不重试。
- 改批次/并发/依赖语义 → 行为变更：验收测试断言批次串行、并发峰值、重试耗尽。
- 改事件发射顺序或持久化时机 → 行为变更：UI 每个事件后取快照，CLI 打印依赖事件流。
- 改追问/最终回复/schema 重试文案 → 必须同步 `ocean_core::prompts` 的常量与措辞契约，否则 mock 智能体会误判回合类型。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 改规划提示词解析 / 回退单任务 | `src/engine.rs`（`plan`、`fallback`） |
| 改批次、并发、依赖调度 | `src/engine.rs`（`run_batch`、`ready`、`fail_blocked`） |
| 改报告状态机（报告块 → `Turn`） | `src/engine.rs`（`read_turn`、`drive`） |
| 改 Attention 停放、回答与恢复 | `src/engine.rs`（`park`、`answer`、`resume`、`seed`、`is_active`）+ `src/types.rs`（`AttentionPolicy`） |
| 改完成确认循环（探测间隔/上限/追问分层/nudge） | `src/engine.rs`（`drive`、`probe_message`） |
| 改 blocked 审计与阈值 | `src/engine.rs`（`drive`）+ `src/types.rs`（`blocked_turn_limit`） |
| 改最终回复门 | `src/engine.rs`（`drive`） |
| 改校验流程、schema 重试、`ROLE_MISMATCH`、verifier 进程复用 | `src/engine.rs`（`verify`、`read_verdict`、`verifier`） |
| 改进展信号判定与两个新终态 | `src/engine.rs`（`after_verdict`、`no_progress`）+ `src/types.rs`（`no_progress_limit`） |
| 改缺口回灌与两个旧熔断 | `src/engine.rs`（`after_verdict`、`drive`）+ `src/types.rs` |
| 改瞬时故障重试与系统问题上报 | `src/engine.rs`（`retry`、`retryable`、`turn`、`note_failure`、`note_success`） |
| 改校验输入（有界证据索引） | `src/engine.rs`（`verification_prompt`、`session_messages`） |
| 改八要素 briefing 组装（含人的回答与注入预算） | `src/engine.rs`（`briefing`、`first_prompt`） |
| 改角色工具天花板接线 / 权限日志 | `src/engine.rs`（`client_options`、`log_permissions`） |
| 改父任务报告与事件 | `src/engine.rs`（`report`、`emit_report`）+ `src/types.rs`（`TaskReport`） |
| 改写锁申请/释放与 TTL reaper | `src/engine.rs`（`acquire`、`spawn_reaper`） |
| 改文件变更观测 | `src/engine.rs`（`file_snapshot`、`walk`、`observe`） |
| 改配置项 / 角色到 agent 的映射 / 快照与摘要类型 | `src/types.rs` |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `Orchestrator::new(project, store, registry, config, assignment)` | `src/lib.rs` | 可 Clone |
| `subscribe() -> broadcast::Receiver<Event>`、`snapshot() -> RunSnapshot`、`async cancel()` | `src/lib.rs` | 观测与取消 |
| `async plan(&str) -> Vec<Task>`、`async execute(Vec<Task>) -> RunSummary`、`async run(&str) -> RunSummary` | `src/lib.rs` | 规划与执行 |
| `async answer(task_id, &str) -> Result<()>` | `src/lib.rs` | 回答被停放在 Attention 队列的任务：写入会话、回到 `Queued`；无活跃 run 时先从 `.ocean/tasks.json` 播种并只单独执行这一个任务 |
| `OrchestratorConfig { concurrency, probe_interval, max_probes, initialize_timeout, prompt_timeout, verify, lock_ttl, repeated_not_met_limit, repeated_reply_limit, blocked_turn_limit, no_progress_limit, attention_policy }` | `src/types.rs` | 运行参数；默认 4 / 30s / 20 / 30s / 900s / `true` / `None` / 5 / 3 / 3 / 2 / `Wait` |
| `AttentionPolicy`（`Wait` 默认 / `Fail` / `Continue`） | `src/types.rs` | 子智能体报告 `waiting` 时的处置 |
| `AgentAssignment { orchestrator, coder, verifier }`（`single`、`for_project`、`id_for`） | `src/types.rs` | 角色 → agent id |
| `RunState`、`RunSnapshot { project_id, run, tasks, leases }`、`RunSummary { tasks, started_at, finished_at, cancelled }`、`TaskSummary { id, title, role, batch, state, attempts, started_at, finished_at, reason, verdict, report, awaiting_human, question }` | `src/types.rs` | 观测类型；`awaiting_human` / `question` 描述任务是否停在 Attention 队列 |
| `TaskReport { run_status, requested_role, resolved_role, model_verdict, file_change, final_text, error_message }`（`format()`）、`FILE_CHANGE_LIMITATIONS` | `src/types.rs` | 结构化父任务报告（`key: value` 行）与文件变更免责说明 |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/lib.rs` | 175 | 对外 API、文档与不变量说明（含 1 个 doctest） |
| `src/engine.rs` | 1931 | ⚠ 远超 300 行，建议按职责拆分（规划 / 调度 / 报告状态机 / 校验 / 证据 / 观测 / 事件），含 3 个测试 |
| `src/types.rs` | 292 | 配置、Attention 策略、分配、快照、摘要与父任务报告类型，含 2 个测试 |
| `tests/orchestration.rs` | 1841 | ⚠ 远超 300 行，集成测试（50 个），驱动 mock 智能体与权限示例 agent |
| `examples/permission_agent.rs` | 88 | 每回合请求一次写权限的脚本化 ACP agent（只用 `std`，仅被集成测试使用） |

## Dependencies (Fan-out: 2)

- `crates/ocean-core` → `brief`、`briefing`、`context::ProjectStore`、`domain::{AgentConfig, Attention, Project, Role, Task, TaskResult, TaskState, VerificationResult}`、`events::Event`、`fingerprint`、`lock::{FileLockManager, WriteLease, LeaseInfo}`、`prompts::*`、`registry::AgentRegistry`、`report::{parse_report, ReportState}`、`verdict`（含 `parse_progress`、`ProgressReason`、`ProgressSignal`）
- `crates/ocean-acp` → `spawn`、`AcpError`、`AgentConnection`、`AgentSession`、`ClientOptions`、`PermissionDecision`、`PermissionPolicy`、`PermissionRecord`、`PromptOutcome`
- 外部：tokio（workspace `sync` / `time` / `macros` / `rt` + `rt-multi-thread`、`process`）、anyhow、thiserror、uuid、chrono、serde、serde_json

## Interface Contract

- 批次按 `batch` 升序严格串行；批内并发不超过 `concurrency`（下限 1）；任务仅当所有 `depends_on` 为 `Completed` 才启动，依赖终态非 `Completed` 则该任务 `Failed`。
- 每个执行尝试都新建智能体进程与 ACP 会话（Project Ocean 自带身份的子智能体）；连接按角色装配 `PermissionPolicy::Ceiling(role)`，校验会话拿不到写类权限；首条提示注入角色提示词 + 八要素 briefing + 项目上下文（`.ocean/AGENTS.md` 与写路径父目录的 `INDEX.md`）。
- **报告状态机**：每条 worker 回复先经 `read_turn` 读报告块——`ready` → 进入最终回复门与校验；`progress` → 继续追问（计探测次数）；`blocked` → 走既有阻塞审计；`waiting` → 按 `attention_policy` 处置；`failed` → `failed: <摘要>` 失败；`dropped` → 静默结束（`Cancelled`，reason `dropped: <摘要>`，不发 `Event::Error`、不重试、不告警）；块读不懂 → 记 `kind: "error"` 并当 `progress` 继续追问。**报告块存在时旧标记一律不读**；没有报告块才走 `parse_blocked` / `reports_completion`。
- **Attention**：`waiting` 报告把任务停到 `TaskState::AwaitingHuman`（非终态，不参与调度、不发父任务报告），问题与来源写进 `kind: "attention"` 并广播 `Event::Attention`。`attention_policy`：`Wait`（默认）停放等待；`Fail` 立即 `blocked: <问题>` 失败；`Continue` 当作 `progress` 继续追问。
- **回答与恢复**：`answer(task_id, text)` 只接受 `AwaitingHuman` 的任务且答案不能为空；答案追加 `kind: "answer"`，任务回到 `Queued`。活跃 run 中由调度器接手；没有活跃 run 时先 `seed()`（引擎自身没有任务时才从 `.ocean/tasks.json` 载入），然后 `resume()` 只单独执行这一个任务，其余任务既不运行也不被改写，结束后落盘 `tasks.json`。答案进入下一次 briefing 的"相关事实"（`人的回答（针对你先前的提问，必须据此推进）：…`）。
- **进展判定**：verdict 与进展信号读自同一条校验回复（schema 重试后重新解析两者）。`drifted` 无论 verdict 是什么都立即 `drifted_from_objective` 失败且不重试；`FAIL` / `PARTIAL` 时 `PROGRESS: no` 累计连击，达到 `no_progress_limit`（默认 2）→ `paused(no_substantive_progress)`；`yes` 清零；缺失或读不懂的信号既不计数也不清零。
- 追问分层：kickoff 带全量契约，后续追问只有 `CONTINUATION_HINT`，重复回复追加 `REPEATED_REPLY_NUDGE`，未达阈值的阻塞追加 `BLOCKED_NUDGE`；追问消息永不含 verdict schema、final-reply marker 与报告标记。
- 完成确认循环：先做 blocked 审计（安全/策略拒绝立即 `Failed`；同一阻塞指纹连续 `blocked_turn_limit` 轮才 `Failed`），再按 `Turn` 分支；回复指纹连续 `repeated_reply_limit` 次相同 → `paused(no_progress_after_completion_claim)`；探测耗尽 → `Failed`。
- 最终回复门：接受完成提案后发 `FINAL_REPLY_INSTRUCTION`（不得再调工具、不得自称已验证、不得再写报告块），空回复只重试一次；仍为空时 `final_text` 回落到完成那条消息，随后才进入校验。
- 校验：整个 run 共享一个 verifier 进程（进程失效才重启），每次校验开新会话；先看 `ROLE_MISMATCH`（立即 `Failed`，不重试同一角色、不重跑 coder）；verdict 解析失败用 `SCHEMA_RETRY_INSTRUCTION` 只重试一次，两次都失败 → `Failed`（**不重跑 coder**）。
- 缺口回灌：`FAIL` / `PARTIAL` 的 gaps 渲染进下一次 coder 尝试（`prior_issues` 与 briefing 的"已排除路径"），任务保持同一任务重试；缺口指纹连续 `repeated_not_met_limit` 次相同 → `paused(no_progress)`；`attempt >= max_attempts` → `Failed`。`role = verifier` 的任务只有一轮提示，verdict 就是它的结论。
- **瞬时故障**：`open` / `session` / `turn` 都走退避重试（`TRANSIENT_ATTEMPTS = 3`、退避 `100ms × 第几次`）；`retryable` 要求 `is_transient()` 且 `kind() != "spawn"`；每次失败计入 `note_failure`，同类连续 `SYSTEM_PROBLEM_LIMIT = 3` 次才发 `Event::Error` 上报 `system problem: …`，一次成功即清零。失败的那一轮会先 `session.cancel()`。
- 校验输入是有界证据索引：`objective_digest` / `claim` / `changed_files` / `commands`（当前恒空，并在 `coverage.omitted_content` 声明客户端只转发消息块）/ `baseline_ref`（当前为 `None`）/ 当前尝试最近 5 条回复 / `coverage`；brief 上限 14,000 字符、整份提示上限 16,000 字符，超限任务失败。
- 注入预算在 `ocean_core::prompts` 渲染时生效：briefing 1,500 字符、项目上下文块 4,000 字符，超限截断并附读指针（briefing 的读指针是该任务的会话记录路径）。
- 父任务报告：任务进入终态时发 `Event::TaskReport` 并追加 `kind: "task_report"`；报告只陈述观测，不比较 verdict 与文件变更，不给第二个状态；文件变更行必须带 `FILE_CHANGE_LIMITATIONS`。
- 写租约覆盖整个尝试（含校验），`LockAcquired` / `LockReleased` 必成对；`started_at` 在拿到租约后记录、`finished_at` 在释放租约前记录。
- 每次状态变更发 `TaskStateChanged` 并保存 `tasks.json`；`prompt` / `reply` / `final_reply` / `verification` / `permission` / `attention` / `answer` / `task_report` / `error` / `cancelled` 追加到 `sessions/<task-id>.jsonl`；失败发 `Event::Error`。
- `plan` / `execute` 开头重置取消标志；`cancel()` 会等待收尾（释放租约、标记 `Cancelled`、关闭子进程）后才返回；`Cancelled` 不会覆盖已完成、已停放与已 drop 的任务。
- 单个任务失败不得中止同批次其它任务；attempt 内 panic 会把同批在飞任务标为 `Failed`（无法归因到单任务）。

## Tests

- `cargo test -p ocean-orchestrator`（56 个：5 单元 + 50 集成 + 1 doctest）。单元覆盖连击计数、追问文案与追问消息的措辞契约；集成覆盖规划回退、多批次不重叠、路径冲突串行 / 无冲突并行、并发上限、完成确认轮询、探测耗尽、最终回复门（含空回复重试一次）、verdict 通过 / FAIL 回灌 / PARTIAL 标签、schema 重试一次成功、两次 schema 错误不重跑 coder、缺口指纹熔断、重复回复熔断、blocked 阈值与安全例外、`ROLE_MISMATCH`、brief coverage 与超限失败、verifier 工具天花板拒绝写权限、父任务报告内容与免责、依赖失败、租约 TTL、取消、agent 启动失败，以及本轮新增的六种报告状态（progress / ready / blocked / failed / dropped / 畸形块）、`waiting` 停放与 Attention 事件、回答后恢复（活跃 run 内、跨进程持久化播种、其它任务不受影响、非等待人任务拒答）、三种 `attention_policy`、无进展熔断、偏离目标、缺失进展行不算信号、瞬时故障重试三次、无报告块时仍走旧标记。
- 依赖 mock 二进制 `target/<profile>/ocean-mock-agent` 与 `target/<profile>/examples/permission_agent`；缺失时测试会先 `cargo build` 它们。

- 门禁与 CI：本地与 CI 均通过 `./scripts/verify.sh` 执行（fmt → clippy → build → test → 可选 `--ui`），工作流见 `.github/workflows/ci.yml` 的 `headless` 与 `ocean-ui` 两个 job。

## Key Decisions

- 独立成 crate 而非放进 `ocean-core`，以避免 `ocean-core` ↔ `ocean-acp` 循环依赖。
- verifier 进程按 run 复用（会话每次新建），既保留独立校验身份，又避免为每次校验重启进程。
- 规划失败回退为单任务且不声明写路径，因此不申请租约。
- schema 错误只重试校验者：重跑 coder 修不了校验者的格式问题。
- 报告块优先于旧标记而不是替换它们：无报告块的回复仍按旧标记走，旧子智能体与旧会话记录继续可用。
- 回答走编排器的 `answer()` 而不是 CLI / UI 自己重放快照：播种与单任务恢复只有一处实现，两个前端共用。
- 四个阈值都按"连击"计数（指纹或信号一变就归零），而不是累计次数，避免偶发重复误熔断。
- 父任务报告只陈述观测，结论留给父代理；文件变更观测是尽力而为（大小 + mtime + 8 MiB 以内的内容哈希），不是沙箱。
