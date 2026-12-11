# Module: ocean-ui

GPUI 桌面界面 `ocean-ui`：左栏项目列表与新建项目，中栏任务看板（顶部"需要你"区域、任务卡片含 verdict 标签、父任务报告、可展开的 steps 列表、权限决策、输出流、文件锁、错误），右栏智能体列表与配置表单。

Status: active（**从未渲染验证**）| Fan-in: 0（终端用户）| Fan-out: 2

## Dependents (Fan-in: 0)

仓库内无调用方；使用者是桌面用户。

## Modification Risk

- 改 `Bridge` 的 `Command` / `Update` / `Message` → **BREAKING**：`app.rs` 与 `bridge.rs` 内部契约。
- 改 `Board` 的事件折叠、报告缓存、Attention / steps / 权限缓存或快照字段 → 行为变更：看板展示与测试断言随之变化。
- 改 `state.rs` 的 `needs_you` / `healthy_groups` / `reason_label` / `state_label` → 行为变更：顶部区域的排序与折叠、终态原因的中文标签随之变化。
- 改 `permission_rows` 的 JSON 字段读取 → 行为变更：权限行的工具名、决策与拒绝理由可能读不到。
- 改 `state.rs` 的 `verdict_text` / `report_lines` / `report_reason` → 行为变更：卡片文案与测试断言（尤其"截断报告仍保留免责行"）随之变化。
- 改 `forms.rs` 的解析规则（args 按空白、env 按逗号切分）→ 用户输入语义变化。
- 改 `text_field.rs`（改写自 gpui `examples/input.rs`）→ 升级 gpui 时需重新对齐。
- 改用 `OrchestratorConfig::default()` / `AgentAssignment::single` 的固定用法 → 行为变更：UI 目前不暴露并发、探测与四个熔断/阻塞阈值，也不暴露 `attention_policy`（恒为默认 `Wait`）。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 改布局、按钮、任务卡片、锁列表 | `src/app.rs` |
| 改"需要你"区域、回答输入、steps 折叠、权限列表 | `src/app.rs`（`needs_you_area`、`answer_question`、`steps_block`、`permission_list`） |
| 改看板状态折叠、输出缓冲、报告缓存、steps / 权限 / Attention 缓存、标签文案 | `src/state.rs` |
| 改建项目 / 选 agent / agent 表单解析 | `src/forms.rs` |
| 改 tokio ↔ gpui 桥接、取消与回答 | `src/bridge.rs` |
| 改文本框输入、IME、光标 | `src/text_field.rs` |
| 改窗口与按键绑定 | `src/main.rs` |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `Command { Run{project, registry, agent_id, goal}, Answer{project, registry, agent_id, task_id, answer}, Cancel }`、`Update { Event, Snapshot, Finished, Answered(Uuid), Failed }`、`Message { project_id, update }`、`Bridge::spawn/start/cancel/answer` | `src/bridge.rs` | 跨线程通道，含 2 个无窗口测试（冒烟 + 持久化回答） |
| `Board`（`new`、`load_persisted`、`apply_snapshot`、`apply_event`、`output`、`report`、`attention`、`steps`、`permissions`、`set_permissions`、`errors`、`is_running`、`task_title`）、`OutputLog`（`push`、`tail`）、`Step { verb, detail, repeat }`、`PermissionRow { tool_call, decision, selected, reason }`、`needs_you`、`healthy_groups`、`permission_rows`、`MAX_OUTPUT_LINES`/`MAX_ERRORS`/`OUTPUT_TAIL`/`REPORT_LINES`/`MAX_STEPS`/`STEP_CHARS`、`state_label`/`role_label`/`run_label`/`verdict_label`/`verdict_text`/`reason_label`/`report_lines`/`report_reason` | `src/state.rs` | 不含 gpui 的看板视图模型；verdict 类型来自 `ocean_core::verdict::Verdict`，Attention 来自 `ocean_core::domain::Attention` |
| `create_project_in_index`、`project_agent`、`set_project_agent`、`AgentForm`（`from_agent`、`to_config`） | `src/forms.rs` | 不含 gpui 的表单逻辑 |
| `bind_keys`、`TextField`（`new`、`content`、`set_content`） | `src/text_field.rs` | 单行文本框 |
| `OceanApp::new` | `src/app.rs` | 根视图（其余方法私有） |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/main.rs` | 26 | 窗口与按键绑定 |
| `src/app.rs` | 1078 | ⚠ 远超 300 行，建议按面板拆分 |
| `src/bridge.rs` | 374 | ⚠ 超 300 行，桥接线程与消息通道，含 2 个无窗口测试 |
| `src/state.rs` | 1052 | ⚠ 远超 300 行，看板视图模型、steps / 权限 / Attention 与标签，含 22 个测试 |
| `src/forms.rs` | 288 | 表单逻辑，含 8 个测试 |
| `src/text_field.rs` | 547 | ⚠ 超 300 行，改写自 gpui 示例 |

## Dependencies (Fan-out: 2)

- `crates/ocean-core` → `context::ProjectStore`、`domain::{Attention, Role, Task, TaskState, VerificationResult}`、`events`、`lock::LeaseInfo`、`projects`、`registry`、`verdict::Verdict`
- `crates/ocean-orchestrator` → `Orchestrator`、`OrchestratorConfig`、`AgentAssignment`、`RunSnapshot`、`RunState`、`RunSummary`（测试里另用 `FILE_CHANGE_LIMITATIONS`）
- 外部：`gpui` 0.2.2、anyhow、chrono、tokio（workspace：`sync` / `time` / `macros` / `rt`）、uuid

## Interface Contract

- `state.rs` 与 `forms.rs` 不得引入 gpui 类型，保证无窗口可测；本 crate 没有 `tests/` 目录，测试在 `src/state.rs`、`src/forms.rs` 与 `src/bridge.rs` 内。
- 桥接：专用线程上的 current-thread tokio runtime + `LocalSet`（`spawn_local` 避开 `Send` 约束）；UI 侧用 `cx.spawn` 等待通道并在 gpui 执行器上 `WeakEntity::update` + `notify()`，渲染循环不被阻塞。
- 同一时间只允许一次运行：桥接线程的 `busy` 原子标志 + UI 侧 `board.is_running()` 双重保护。
- 每个事件后紧跟一次 `snapshot()`（会克隆全部任务）；事件流 `Lagged` 时回 `Update::Failed`。
- `Message.project_id` 用于丢弃不属于当前选中项目的更新。
- **"需要你"区域**：`needs_you` 取 `AwaitingHuman` 与 `Failed` 两类任务，等待回答的排在前面；每个等待回答的任务显示问题、来源指针与一个回答输入框，提交后走 `Bridge::answer` → `Orchestrator::answer`，回 `Update::Answered(task_id)`；健康任务按 `healthy_groups` 折叠成紧凑的计数行。
- **steps 列表**：由事件流派生、**不持久化**——状态变化、输出首行、写租约获取 / 释放、校验结论、Attention 问题各占一行，连续相同的行折叠成 `repeat` 计数，超过 `MAX_STEPS` 丢弃最旧的；默认折叠，点开才显示。
- **权限行**：`permission_rows` 从会话日志的 `kind: "permission"` 条目读出工具调用标题、决策（`allow` / `deny` / `select`）、选中的选项 id 与拒绝理由，按任务缓存，任务消失即丢弃。
- `Event::Verification` 只带 `passed` / `issues`，因此卡片的 verdict 与 gaps 取自随后快照里的任务；`Event::TaskReport` 折进 `reports`（同一任务后到覆盖先到）；`apply_snapshot` 会丢弃已消失任务的输出、报告、Attention、steps 与权限。
- `verdict_text` 按 verdict 分支：PASS 只显示标签（即使带 bullet），其余把 gaps 用 `；` 拼在标签后；`report_lines` 截到 `REPORT_LINES` 行，但必定保留 `file_change_limitations:` 那一行。
- `reason_label` 给已知终态原因（`paused(no_substantive_progress)`、`paused(no_progress_after_completion_claim)`、`paused(no_progress)`、`drifted_from_objective`、`blocked:`、`role_mismatch:`、`dropped:`）中文标签，不认识的原样显示。
- 用户 agent 配置读取失败不阻止窗口打开：退化为只加载内置预设并在状态栏提示。
- 取消只是 `bridge.cancel()` → `orchestrator.cancel()`，不等待；完成数由 `Update::Finished` 回报。

## Tests

- `cargo test -p ocean-ui`（32 个：state 22 + forms 8 + bridge 2）：看板事件折叠、锁事件、输出缓冲、报告缓存与截断、verdict 文案、标签（含 `等待你的回答`）、终态原因标签、Attention 事件与回答后清除、steps 列表（派生、折叠计数、只保留最后几行、不持久化）、`needs_you` / `healthy_groups` 的排序与分组、权限行读取与按任务缓存、表单解析、桥接冒烟（真实驱动编排器校验事件与摘要回传）、持久化停放任务的回答（无活跃 run 时回答后该任务完成，其余未完成任务保持原状）。
- `cargo check -p ocean-ui` 必须通过（GPUI 需要系统库 xkbcommon / wayland / vulkan / udev / dbus，链接还需 `libxkbcommon-x11-dev`；CI 的安装清单见 `.github/workflows/ci.yml`）。

## Key Decisions

- 注册表里没有与 gpui 0.2.2 兼容的组件库，全部用 gpui 自身的 `div()`/flex 构建。
- 界面**从未在本环境渲染**（无 DISPLAY / WAYLAND_DISPLAY）：布局、滚动、文本框与 IME、实时刷新均未经人眼验证。
- 不暴露 mock 智能体与并发/探测/熔断等可调项，这些只在 CLI 提供。
- 权限行只展示工具调用标题、决策与拒绝理由，不展示原始参数——ACP 层记录的就是标题（没有标题时退回到调用 id），原始参数既不在 `PermissionRecord` 里也不进会话日志（`ponytail:`，等 `PermissionRecord` 带上参数后再扩）。
- verdict 类型与报告格式都直接复用 `ocean-core` / `ocean-orchestrator` 的定义，UI 不再自带一份 `Verdict` 枚举或 `Board::verdict()`。
