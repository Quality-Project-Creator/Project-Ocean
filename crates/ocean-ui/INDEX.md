# ocean-ui

GPUI 桌面界面，二进制名 `ocean-ui`：左侧项目列表与新建项目，中间是任务看板（运行状态、任务卡片、输出流、文件锁、错误），右侧是 agent 列表与配置表单。依赖 `gpui` 0.2.2、`ocean-core`、`ocean-orchestrator`、`tokio`（`rt`）。它**不在** workspace 的 `default-members` 里，必须显式 `-p ocean-ui`。

## 模块

| 文件 | 内容 |
| --- | --- |
| `src/main.rs` | `Application::new().run`：`text_field::bind_keys`、1280×800 居中窗口、`OceanApp::new` |
| `src/app.rs` | `OceanApp` 根视图与全部 gpui 元素：`sidebar` / `board_area` / `agent_panel` / `task_card` / `lease_list` / `error_list`，以及动作方法 |
| `src/bridge.rs` | tokio 运行时线程 ↔ gpui 执行器的桥：`Command` / `Update` / `Message` / `Bridge` |
| `src/state.rs` | 不含 gpui 的看板视图模型：`Board`、`OutputLog`、`Verdict` 与三个中文标签函数 |
| `src/forms.rs` | 不含 gpui 的表单逻辑：建项目、选 agent、`AgentForm` 解析 |
| `src/text_field.rs` | 单行文本框（gpui 0.2 不自带输入框，改自 gpui 的 `examples/input.rs`）：输入/IME、光标、删除、粘贴、鼠标定位 |

## 关键入口

```rust
// bridge.rs —— 跨线程通道
pub enum Command { Run { project: Project, registry: AgentRegistry, agent_id: String, goal: String }, Cancel }
pub enum Update { Event(Event), Snapshot(RunSnapshot), Finished(RunSummary), Failed(String) }
pub struct Message { pub project_id: Uuid, pub update: Update }
impl Bridge {
    pub fn spawn() -> (Self, UnboundedReceiver<Message>);
    pub fn start(&self, project: Project, registry: AgentRegistry, agent_id: String, goal: String);
    pub fn cancel(&self);
}

// state.rs —— 纯视图模型
pub const MAX_OUTPUT_LINES: usize = 200;  pub const MAX_ERRORS: usize = 20;  pub const OUTPUT_TAIL: usize = 8;
impl OutputLog { pub fn push(&mut self, chunk: &str); pub fn tail(&self, n: usize) -> Vec<&str> }
pub struct Verdict { pub passed: bool, pub issues: Vec<String> }
impl Board {
    pub fn new() -> Self;
    pub fn load_persisted(&mut self, tasks: Vec<Task>);   // 读 .ocean/tasks.json，会清掉上一次运行
    pub fn apply_snapshot(&mut self, snapshot: RunSnapshot);
    pub fn apply_event(&mut self, event: Event);
    pub fn output(&self, task_id: Uuid) -> Option<&OutputLog>;
    pub fn verdict(&self, task_id: Uuid) -> Option<&Verdict>;
    pub fn errors(&self) -> &[String];
    pub fn is_running(&self) -> bool;                     // Planning | Running
    pub fn task_title(&self, task_id: Uuid) -> String;    // 找不到时返回 "未知任务"
}
pub fn state_label(state: TaskState) -> &'static str;   // 待调度/排队中/执行中/等待完成确认/验证中/已完成/失败/已取消
pub fn role_label(role: Role) -> &'static str;         // 主代理/编码/验证/文档
pub fn run_label(run: RunState) -> &'static str;       // 空闲/规划中/运行中/已取消/已结束

// forms.rs —— 纯逻辑
pub fn create_project_in_index(index: &mut ProjectIndex, name: &str, root: &Path,
                               agents: Vec<AgentConfig>) -> Result<Project>;  // 调用方负责 save_default
pub fn project_agent(project: &Project) -> Option<&AgentConfig>;             // 项目的第一个 agent
pub fn set_project_agent(project: &mut Project, registry: &AgentRegistry, agent_id: &str) -> Result<()>;
pub struct AgentForm { pub id: String, pub name: String, pub command: String,
                       pub args: String, pub env: String, pub description: String }
impl AgentForm { pub fn from_agent(agent: &AgentConfig) -> Self; pub fn to_config(&self) -> Result<AgentConfig> }

// text_field.rs
pub fn bind_keys(cx: &mut App);
impl TextField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self;
    pub fn content(&self) -> &str;
    pub fn set_content(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>);
}

// app.rs
impl OceanApp { pub fn new(cx: &mut Context<Self>) -> Self }   // 其余方法私有
```

## 验证

```bash
cargo check -p ocean-ui     # 类型检查
cargo test -p ocean-ui      # state / forms / bridge 的单元测试
```

`state.rs` 与 `forms.rs` 完全不含 gpui 类型，因此可以在没有窗口的情况下测试；`bridge.rs` 的测试 `a_run_forwards_its_events_and_its_summary` 用一个**起不来的** agent 驱动整条管线，断言事件被转发、运行以回退的单任务结束。

## 坑与约束

- **从未被渲染过**：本环境没有显示器。窗口、布局、滚动、鼠标与文本框（含 IME）都没有人眼验证；只有 `cargo check` 与 `cargo test` 通过。
- **桥接方式**：`Bridge::spawn` 起一个专用线程，线程内是 current-thread tokio runtime + `LocalSet`（用 `spawn_local` 避开 `Send` 约束）；编排器事件经 `UnboundedSender<Message>` 送回，UI 在 gpui 执行器上 `await` 接收，`Render` 循环不被阻塞。
- **同一时间只能有一次运行**：`run_thread` 里的 `busy` 标志在已有运行时直接回 `Update::Failed("已有运行在进行中")`；UI 侧 `start_run` 也会先检查 `board.is_running()`。
- **每个事件后面跟一个快照**：`forward` 每收到一个事件就再发一个 `Update::Snapshot`（会克隆全部任务，源码有 `ponytail:` 注释说明上限与批量化升级路径）；事件流 `Lagged` 时回 `Update::Failed`。
- `Message.project_id` 用来丢弃不属于当前选中项目的更新（`on_message` 里比较 `self.selected`）。
- UI 固定使用 `OrchestratorConfig::default()` 与 `AgentAssignment::single(agent_id)`，**没有** mock agent 选项，也没有并发/探测等可调项；这些只在 CLI 里暴露。
- agent 表单的 `args` 按空白切分、`env` 按逗号切分，都不支持引号（源码 `ponytail:` 注释：需要时改用 `shell-words`，或直接写 `agents.toml`）。
- 用户 agent 配置读失败不会阻止窗口打开：`load_registry` 退化成一个不可能存在的路径，只加载内置预设并在状态栏提示。
- 取消只是 `bridge.cancel()` → `orchestrator.cancel()`，不等待；运行结束由 `Update::Finished` 回报完成数。
