# Module: ocean-core

领域模型、`.ocean/` 项目上下文存储、项目索引、文件写锁、ACP 智能体注册表与角色提示词；无 ACP / UI 依赖，可无头构建测试。

Status: active | Fan-in: 4 | Fan-out: 0（仅外部 crate）

## Dependents (Fan-in: 4)

- `crates/ocean-acp` → `domain::AgentConfig`、`events::Event`
- `crates/ocean-orchestrator` → `context::ProjectStore`、`domain::*`、`events::Event`、`lock::{FileLockManager, WriteLease, LeaseInfo}`、`prompts::*`、`registry::AgentRegistry`
- `crates/ocean-cli` → `context`、`domain`、`events`、`projects::{create_project, ProjectIndex}`、`registry::{AgentRegistry, default_user_config_path}`
- `crates/ocean-ui` → `context`、`domain`、`events`、`lock::LeaseInfo`、`projects`、`registry`

## Modification Risk

- 改 `domain` 字段名/类型 → **BREAKING**：影响 `.ocean/project.json`、`tasks.json` 的 serde 兼容与全部 4 个 dependents。
- 增删 `events::Event` 变体 → **BREAKING**：`ocean-ui/src/state.rs`、`ocean-cli` 的事件打印按变体分支。
- 改 `prompts` 的三份契约（完成标记、校验 JSON、计划 JSON）→ **BREAKING**：编排器的解析与 mock 智能体的判定都依赖它们。
- 改 `lock` 的重叠规则或授予语义 → 行为变更：编排器的并发假设与测试断言会随之变化。
- 新增内置预设 → 兼容：只改 `assets/agents.toml`。
- 新增 `prompts/*.md` 内容 → 兼容：注意不要让 coder 提示词同时出现 `passed` 与 `issues`（会被 mock 误判为校验请求）。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 加任务状态 / 改任务字段 | `src/domain.rs` |
| 改事件种类 | `src/events.rs`（同步 UI / CLI） |
| 改 `.ocean/` 布局或读写 | `src/context.rs` |
| 改项目索引 / 新建项目流程 | `src/projects.rs` |
| 改路径重叠规则、租约、TTL | `src/lock.rs` |
| 改角色提示词文案 | `prompts/*.md` |
| 改提示词渲染 / 解析契约 | `src/prompts.rs` |
| 加内置智能体预设 | `assets/agents.toml` |
| 改用户配置合并 / 校验 / 保存 | `src/registry.rs` |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `Role`、`TaskState`（`is_terminal`）、`Task`（`new`、`set_state`）、`TaskResult`、`VerificationResult`、`AgentConfig`（`new`）、`Project`（`new`） | `src/domain.rs` | 全部 `Serialize + Deserialize`，枚举 `snake_case` |
| `Event`（7 变体，`type` 标签） | `src/events.rs` | 编排器 → CLI/UI 的唯一事件契约 |
| `OCEAN_DIR`、`ProjectStore`（`init`/`save_project`/`load_project`/`save_tasks`/`load_tasks`/`append_session`/`read_agents_md`/`read_module_index` + 路径访问器） | `src/context.rs` | `.ocean/` 上下文读写 |
| `ProjectIndex`（`default_path`/`load`/`load_default`/`roots`/`add`/`remove`/`save`/`save_default`/`projects`）、`create_project` | `src/projects.rs` | 全局项目索引与建项目 |
| `FileLockManager`（`new`/`acquire`/`try_acquire`/`acquire_timeout`/`acquire_with_ttl`/`reap_expired`/`snapshot`/`release_task`）、`WriteLease`（`task_id`/`paths`/`release`，RAII）、`LeaseInfo` | `src/lock.rs` | 写路径租约 |
| `COMPLETION_MARKER`、`render`、`{orchestrator,coder,verifier,docs}_prompt` + 各自 `*Vars`、`reports_completion`、`extract_summary`、`parse_verification`、`parse_plan`、`PlanTask` | `src/prompts.rs` | 提示词渲染与三份解析契约 |
| `ACP_REGISTRY_URL`、`AgentRegistry`（`builtin`/`load`/`all`/`get`/`user_entries`/`upsert`/`save`/`save_to`）、`default_user_config_path` | `src/registry.rs` | 内置预设 + 用户配置合并 |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/lib.rs` | 22 | 模块声明与 crate 意图 |
| `src/domain.rs` | 137 | 领域类型 |
| `src/events.rs` | 61 | 事件枚举 |
| `src/context.rs` | 330 | ⚠ 超 300 行，可拆分 |
| `src/lock.rs` | 753 | ⚠ 超 300 行，含 15 个测试 |
| `src/projects.rs` | 257 | 项目索引 |
| `src/prompts.rs` | 667 | ⚠ 超 300 行，含 12 个测试 |
| `src/registry.rs` | 485 | ⚠ 超 300 行，含 13 个测试 |
| `prompts/coder.md` | 163 | 编程者提示词（去人工确认 + Superpowers/Ponytail + 渐进式索引规范） |
| `prompts/orchestrator.md` | 88 | 规划提示词（输出计划 JSON） |
| `prompts/verifier.md` | 53 | 校验者提示词（输出 verdict JSON） |
| `prompts/docs.md` | 61 | 文档产出提示词 |
| `assets/agents.toml` | 172 | 16 个内置 ACP 预设 |

## Dependencies (Fan-out: 0)

外部：serde、serde_json、toml 0.9、thiserror 2、anyhow、tokio（sync/time/macros/rt）、uuid（v4/serde）、chrono（serde）。

## Interface Contract

- 不得引入 ACP、进程或 UI 依赖；不得在 `domain` / `events` 上加非 serde 派生以外的隐式行为。
- 路径比较一律词法规范化 + 按 component 判定重叠（`src/foo` 与 `src/foobar` 不冲突）；租约整体原子授予，FIFO 等待；空路径报错，空切片表示不锁。
- TTL 租约不会自动过期，必须调用 `reap_expired()`。
- `project.json` / `tasks.json` / `agents.toml` / `projects.json` 均为原子写；`sessions/*.jsonl` 只追加，每行一个 JSON 对象。
- `read_agents_md` / `read_module_index` 缺失返回 `Ok(None)`；必需文件缺失或损坏返回 `Err`（含路径）。
- `reports_completion`：最后一条非空行以 `OCEAN_TASK_COMPLETE` 开头才算完成。
- `parse_verification`：解析失败一律 `passed: false`；`passed: true` 但 `issues` 非空也判失败。
- `parse_plan`：只接受 JSON 数组；拒绝未知角色、越界/自引用依赖、空数组。
- `AgentRegistry::upsert` 存入的条目一律 `builtin == false`；`save` 只写用户条目。

## Tests

- `cargo test -p ocean-core`（61 个）：领域/事件 serde 往返、上下文读写、锁（冲突串行化、无冲突并行、释放唤醒、TTL、规范化、快照）、注册表（预设数量与合法性、合并覆盖、保存往返、非法配置）、提示词（渲染、完成标记、verdict 解析、计划解析、coder 工作流与索引契约）、项目索引。

## Key Decisions

- 编排器不放进本 crate，避免与 `ocean-acp` 循环依赖。
- 写锁用纯词法路径比较，不访问文件系统，便于测试与跨平台。
- 提示词模板用 `include_str!` 内嵌，模板与解析契约同 crate 维护。
