# Module: ocean-ui

GPUI 桌面界面 `ocean-ui`：左栏项目列表与新建项目，中栏任务看板（运行状态、任务卡片、输出流、文件锁、错误），右栏智能体列表与配置表单。

Status: active（**从未渲染验证**）| Fan-in: 0（终端用户）| Fan-out: 2

## Dependents (Fan-in: 0)

仓库内无调用方；使用者是桌面用户。

## Modification Risk

- 改 `Bridge` 的 `Command` / `Update` / `Message` → **BREAKING**：`app.rs` 与 `bridge.rs` 内部契约。
- 改 `Board` 的事件折叠或快照字段 → 行为变更：看板展示与测试断言随之变化。
- 改 `forms.rs` 的解析规则（args 按空白、env 按逗号切分）→ 用户输入语义变化。
- 改 `text_field.rs`（改写自 gpui `examples/input.rs`）→ 升级 gpui 时需重新对齐。
- 改用 `OrchestratorConfig::default()` / `AgentAssignment::single` 的固定用法 → 行为变更：UI 目前不暴露并发与探测参数。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 改布局、按钮、任务卡片、锁列表 | `src/app.rs` |
| 改看板状态折叠、输出缓冲、标签文案 | `src/state.rs` |
| 改建项目 / 选 agent / agent 表单解析 | `src/forms.rs` |
| 改 tokio ↔ gpui 桥接与取消 | `src/bridge.rs` |
| 改文本框输入、IME、光标 | `src/text_field.rs` |
| 改窗口与按键绑定 | `src/main.rs` |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `Command { Run{project, registry, agent_id, goal}, Cancel }`、`Update { Event, Snapshot, Finished, Failed }`、`Message { project_id, update }`、`Bridge::spawn/start/cancel` | `src/bridge.rs` | 跨线程通道 |
| `Board`（`new`、`load_persisted`、`apply_snapshot`、`apply_event`、`output`、`verdict`、`errors`、`is_running`、`task_title`）、`OutputLog`（`push`、`tail`）、`Verdict`、`MAX_OUTPUT_LINES`/`MAX_ERRORS`/`OUTPUT_TAIL`、`state_label`/`role_label`/`run_label` | `src/state.rs` | 不含 gpui 的看板视图模型 |
| `create_project_in_index`、`project_agent`、`set_project_agent`、`AgentForm`（`from_agent`、`to_config`） | `src/forms.rs` | 不含 gpui 的表单逻辑 |
| `bind_keys`、`TextField`（`new`、`content`、`set_content`） | `src/text_field.rs` | 单行文本框 |
| `OceanApp::new` | `src/app.rs` | 根视图（其余方法私有） |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/main.rs` | 51 | 窗口与按键绑定 |
| `src/app.rs` | 759 | ⚠ 远超 300 行，建议按面板拆分 |
| `src/bridge.rs` | 339 | ⚠ 略超 300 行，含 1 个无窗口冒烟测试 |
| `src/state.rs` | 456 | ⚠ 超 300 行，含单元测试 |
| `src/forms.rs` | 195 | 表单逻辑与测试 |
| `src/text_field.rs` | 540 | ⚠ 超 300 行，改写自 gpui 示例 |
| `tests/smoke.rs` | 74 | 无窗口冒烟：真实驱动编排器校验事件与摘要回传 |

## Dependencies (Fan-out: 2)

- `crates/ocean-core` → `context::ProjectStore`、`domain`、`events`、`lock::LeaseInfo`、`projects`、`registry`
- `crates/ocean-orchestrator` → `Orchestrator`、`OrchestratorConfig`、`AgentAssignment`、`RunSnapshot`、`RunState`
- 外部：`gpui` 0.2.2、tokio（rt/sync）、futures、uuid、anyhow

## Interface Contract

- `state.rs` 与 `forms.rs` 不得引入 gpui 类型，保证无窗口可测。
- 桥接：专用线程上的 current-thread tokio runtime + `LocalSet`（`spawn_local` 避开 `Send` 约束）；UI 侧用 `cx.spawn` 等待通道并在 gpui 执行器上 `WeakEntity::update` + `notify()`，渲染循环不被阻塞。
- 同一时间只允许一次运行：桥接线程的 `busy` 原子标志 + UI 侧 `board.is_running()` 双重保护。
- 每个事件后紧跟一次 `snapshot()`（会克隆全部任务）；事件流 `Lagged` 时回 `Update::Failed`。
- `Message.project_id` 用于丢弃不属于当前选中项目的更新。
- 用户 agent 配置读取失败不阻止窗口打开：退化为只加载内置预设并在状态栏提示。
- 取消只是 `bridge.cancel()` → `orchestrator.cancel()`，不等待；完成数由 `Update::Finished` 回报。

## Tests

- `cargo test -p ocean-ui`（20 个）：看板事件折叠、锁事件、输出缓冲、标签、表单解析、桥接冒烟。
- `cargo check -p ocean-ui` 必须通过（GPUI 需要系统库 xkbcommon / wayland / vulkan / udev / dbus，链接还需 `libxkbcommon-x11-dev`）。

## Key Decisions

- 注册表里没有与 gpui 0.2.2 兼容的组件库，全部用 gpui 自身的 `div()`/flex 构建。
- 界面**从未在本环境渲染**（无 DISPLAY / WAYLAND_DISPLAY）：布局、滚动、文本框与 IME、实时刷新均未经人眼验证。
- 不暴露 mock 智能体与并发/探测等可调项，这些只在 CLI 提供。
