# Module: ocean-orchestrator

主智能体：把目标拆成任务，按批次与并发上限调度，为每个任务新建子智能体会话并追问到它主动上报完成，再过最终回复门，交给独立校验智能体按 `VERDICT:` 严格文法审核，不通过则带着缺口回退重试；两个无进展熔断、blocked 协议、角色不匹配早退、角色工具天花板与结构化父任务报告都在这里。

Status: active | Fan-in: 2 | Fan-out: 2

## Dependents (Fan-in: 2)

- `crates/ocean-cli` → `AgentAssignment`、`Orchestrator`、`OrchestratorConfig`、`RunState`、`RunSummary`、`TaskSummary`
- `crates/ocean-ui` → `AgentAssignment`、`Orchestrator`、`OrchestratorConfig`、`RunSnapshot`、`RunState`、`RunSummary`（测试里另用 `FILE_CHANGE_LIMITATIONS`）

## Modification Risk

- 改 `Orchestrator::new` / `run` / `execute` 签名 → **BREAKING**：CLI 与 UI 都要改。
- 改 `RunSnapshot` / `RunSummary` / `TaskSummary` / `TaskReport` 字段 → **BREAKING**：UI 看板与 CLI 摘要都依赖；`TaskSummary` 已带 `verdict` 与 `report`。
- 增删 `OrchestratorConfig` 字段或改默认值 → 行为变更：CLI 只覆盖 `concurrency` / `probe_interval` / `max_probes` / `verify`，其余走 `default()`；UI 全部走 `default()`，所以改默认值会同时改 UI 行为。
- 改 `repeated_not_met_limit` / `repeated_reply_limit` / `blocked_turn_limit` 语义 → 行为变更：三个熔断/阻塞阈值的测试断言直接依赖。
- 改批次/并发/依赖语义 → 行为变更：验收测试断言批次串行、并发峰值、重试耗尽。
- 改事件发射顺序或持久化时机 → 行为变更：UI 每个事件后取快照，CLI 打印依赖事件流。
- 改追问/最终回复/schema 重试文案 → 必须同步 `ocean_core::prompts` 的常量与措辞契约，否则 mock 智能体会误判回合类型。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 改规划提示词解析 / 回退单任务 | `src/engine.rs`（`plan`、`fallback`） |
| 改批次、并发、依赖调度 | `src/engine.rs`（`run_batch`、`ready`、`fail_blocked`） |
| 改完成确认循环（探测间隔/上限/追问分层/nudge） | `src/engine.rs`（`drive`、`probe_message`） |
| 改 blocked 审计与阈值 | `src/engine.rs`（`drive`）+ `src/types.rs`（`blocked_turn_limit`） |
| 改最终回复门 | `src/engine.rs`（`drive`） |
| 改校验流程、schema 重试、`ROLE_MISMATCH`、verifier 进程复用 | `src/engine.rs`（`verify`、`read_verdict`、`verifier`） |
| 改缺口回灌与两个熔断 | `src/engine.rs`（`after_verdict`、`drive`）+ `src/types.rs` |
| 改校验输入（有界证据索引） | `src/engine.rs`（`verification_prompt`、`session_messages`） |
| 改八要素 briefing 组装 | `src/engine.rs`（`briefing`） |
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
| `OrchestratorConfig { concurrency, probe_interval, max_probes, initialize_timeout, prompt_timeout, verify, lock_ttl, repeated_not_met_limit, repeated_reply_limit, blocked_turn_limit }` | `src/types.rs` | 运行参数；默认 4 / 30s / 20 / 30s / 900s / `true` / `None` / 5 / 3 / 3 |
| `AgentAssignment { orchestrator, coder, verifier }`（`single`、`for_project`、`id_for`） | `src/types.rs` | 角色 → agent id |
| `RunState`、`RunSnapshot { project_id, run, tasks, leases }`、`RunSummary { tasks, started_at, finished_at, cancelled }`、`TaskSummary { id, title, role, batch, state, attempts, started_at, finished_at, reason, verdict, report }` | `src/types.rs` | 观测类型 |
| `TaskReport { run_status, requested_role, resolved_role, model_verdict, file_change, final_text, error_message }`（`format()`）、`FILE_CHANGE_LIMITATIONS` | `src/types.rs` | 结构化父任务报告（`key: value` 行）与文件变更免责说明 |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/lib.rs` | 153 | 对外 API、文档与不变量说明（含 1 个 doctest） |
| `src/engine.rs` | 1538 | ⚠ 远超 300 行，建议按职责拆分（规划 / 调度 / 执行 / 校验 / 证据 / 观测 / 事件） |
| `src/types.rs` | 268 | 配置、分配、快照、摘要与父任务报告类型，含 2 个测试 |
| `tests/orchestration.rs` | 1330 | ⚠ 远超 300 行，集成测试（32 个），驱动 mock 智能体与权限示例 agent |
| `examples/permission_agent.rs` | 88 | 每回合请求一次写权限的脚本化 ACP agent（只用 `std`，仅被集成测试使用） |

## Dependencies (Fan-out: 2)

- `crates/ocean-core` → `brief`、`briefing`、`context::ProjectStore`、`domain::*`、`events::Event`、`fingerprint`、`lock::{FileLockManager, WriteLease, LeaseInfo}`、`prompts::*`、`registry::AgentRegistry`、`verdict`
- `crates/ocean-acp` → `spawn`、`AgentConnection`、`AgentSession`、`ClientOptions`、`PermissionDecision`、`PermissionPolicy`、`PermissionRecord`
- 外部：tokio（workspace `sync` / `time` / `macros` / `rt` + `rt-multi-thread`、`process`）、anyhow、thiserror、uuid、chrono、serde、serde_json

## Interface Contract

- 批次按 `batch` 升序严格串行；批内并发不超过 `concurrency`（下限 1）；任务仅当所有 `depends_on` 为 `Completed` 才启动，依赖终态非 `Completed` 则该任务 `Failed`。
- 每个执行尝试都新建智能体进程与 ACP 会话（Project Ocean 自带身份的子智能体）；连接按角色装配 `PermissionPolicy::Ceiling(role)`，校验会话拿不到写类权限；首条提示注入角色提示词 + 八要素 briefing + 项目上下文（`.ocean/AGENTS.md` 与写路径父目录的 `INDEX.md`）。
- 追问分层：kickoff 带全量契约，后续追问只有 `CONTINUATION_HINT`，重复回复追加 `REPEATED_REPLY_NUDGE`，未达阈值的阻塞追加 `BLOCKED_NUDGE`；追问消息永不含 verdict schema 与 final-reply marker。
- 完成确认循环：先做 blocked 审计（安全/策略拒绝立即 `Failed`；同一阻塞指纹连续 `blocked_turn_limit` 轮才 `Failed`），再看 `reports_completion`；回复指纹连续 `repeated_reply_limit` 次相同 → `paused(no_progress_after_completion_claim)`；探测耗尽 → `Failed`。
- 最终回复门：接受完成提案后发 `FINAL_REPLY_INSTRUCTION`（不得再调工具、不得自称已验证），空回复只重试一次；仍为空时 `final_text` 回落到完成那条消息，随后才进入校验。
- 校验：整个 run 共享一个 verifier 进程（进程失效才重启），每次校验开新会话；先看 `ROLE_MISMATCH`（立即 `Failed`，不重试同一角色、不重跑 coder）；verdict 解析失败用 `SCHEMA_RETRY_INSTRUCTION` 只重试一次，两次都失败 → `Failed`（**不重跑 coder**）。
- 缺口回灌：`FAIL` / `PARTIAL` 的 gaps 渲染进下一次 coder 尝试（`prior_issues` 与 briefing 的"已排除路径"），任务保持同一任务重试；缺口指纹连续 `repeated_not_met_limit` 次相同 → `paused(no_progress)`；`attempt >= max_attempts` → `Failed`。`role = verifier` 的任务只有一轮提示，verdict 就是它的结论。
- 校验输入是有界证据索引：`objective_digest` / `claim` / `changed_files` / `commands`（当前恒空，并在 `coverage.omitted_content` 声明客户端只转发消息块）/ `baseline_ref`（当前为 `None`）/ 当前尝试最近 5 条回复 / `coverage`；brief 上限 14,000 字符、整份提示上限 16,000 字符，超限任务失败。
- 父任务报告：任务进入终态时发 `Event::TaskReport` 并追加 `kind: "task_report"`；报告只陈述观测，不比较 verdict 与文件变更，不给第二个状态；文件变更行必须带 `FILE_CHANGE_LIMITATIONS`。
- 写租约覆盖整个尝试（含校验），`LockAcquired` / `LockReleased` 必成对；`started_at` 在拿到租约后记录、`finished_at` 在释放租约前记录。
- 每次状态变更发 `TaskStateChanged` 并保存 `tasks.json`；`prompt` / `reply` / `final_reply` / `verification` / `permission` / `task_report` / `error` / `cancelled` 追加到 `sessions/<task-id>.jsonl`；失败发 `Event::Error`。
- `plan` / `execute` 开头重置取消标志；`cancel()` 会等待收尾（释放租约、标记 `Cancelled`、关闭子进程）后才返回。
- 单个任务失败不得中止同批次其它任务；attempt 内 panic 会把同批在飞任务标为 `Failed`（无法归因到单任务）。

## Tests

- `cargo test -p ocean-orchestrator`（37 个：4 单元 + 32 集成 + 1 doctest）。单元覆盖连击计数与追问文案；集成覆盖规划回退、多批次不重叠、路径冲突串行 / 无冲突并行、并发上限、完成确认轮询、探测耗尽、最终回复门（含空回复重试一次）、verdict 通过 / FAIL 回灌 / PARTIAL 标签、schema 重试一次成功、两次 schema 错误不重跑 coder、缺口指纹熔断、重复回复熔断、blocked 阈值与安全例外、`ROLE_MISMATCH`、brief coverage 与超限失败、verifier 工具天花板拒绝写权限、父任务报告内容与免责、依赖失败、租约 TTL、取消、agent 启动失败。
- 依赖 mock 二进制 `target/<profile>/ocean-mock-agent` 与 `target/<profile>/examples/permission_agent`；缺失时测试会先 `cargo build` 它们。

- 门禁与 CI：本地与 CI 均通过 `./scripts/verify.sh` 执行（fmt → clippy → build → test → 可选 `--ui`），工作流见 `.github/workflows/ci.yml` 的 `headless` 与 `ocean-ui` 两个 job。

## Key Decisions

- 独立成 crate 而非放进 `ocean-core`，以避免 `ocean-core` ↔ `ocean-acp` 循环依赖。
- verifier 进程按 run 复用（会话每次新建），既保留独立校验身份，又避免为每次校验重启进程。
- 规划失败回退为单任务且不声明写路径，因此不申请租约。
- schema 错误只重试校验者：重跑 coder 修不了校验者的格式问题。
- 三个阈值都按"连击"计数（指纹一变就归零），而不是累计次数，避免偶发重复误熔断。
- 父任务报告只陈述观测，结论留给父代理；文件变更观测是尽力而为（大小 + mtime + 8 MiB 以内的内容哈希），不是沙箱。
