# ocean-core

领域模型与所有"没有 ACP、没有 UI"的基础设施：项目上下文目录 `.ocean/`、全局项目索引、文件写锁、ACP agent 注册表、四个角色提示词模板及其协议解析器。它是依赖图的叶子，`ocean-acp` / `ocean-orchestrator` / `ocean-cli` / `ocean-ui` 都依赖它。

## 模块

| 文件 | 内容 |
| --- | --- |
| `src/lib.rs` | 只 `pub mod` 七个模块，无其他逻辑 |
| `src/domain.rs` | `Role`、`TaskState`、`Task`、`TaskResult`、`VerificationResult`、`AgentConfig`、`Project` |
| `src/context.rs` | `ProjectStore`：`.ocean/` 初始化与读写、JSONL 会话追加、原子写 |
| `src/projects.rs` | `ProjectIndex`（`projects.json`）与 `create_project` |
| `src/lock.rs` | `FileLockManager` / `WriteLease` / `LeaseInfo`：路径重叠判定、等待队列、TTL 回收 |
| `src/events.rs` | `Event`：编排器广播给 CLI/UI 的唯一通道 |
| `src/prompts.rs` | 模板渲染、完成标记判定、verdict 解析、计划解析与校验 |
| `src/registry.rs` | 内置预设（`assets/agents.toml`）+ 用户配置合并、校验、保存 |
| `prompts/{orchestrator,coder,verifier,docs}.md` | 角色提示词模板，`include_str!` 内嵌 |
| `assets/agents.toml` | 16 个内置 ACP agent 预设，`include_str!` 内嵌 |

## 对外入口

```rust
// domain —— 枚举均 #[serde(rename_all = "snake_case")]
pub enum Role { Orchestrator, Coder, Verifier, Docs }
pub enum TaskState { Pending, Queued, Running, AwaitingCompletion, Verifying, Completed, Failed, Cancelled }
impl TaskState { pub fn is_terminal(self) -> bool }
pub struct Task { pub id: Uuid, pub title: String, pub prompt: String, pub role: Role, pub batch: u32,
    pub depends_on: Vec<Uuid>, pub write_paths: Vec<PathBuf>, pub state: TaskState, pub attempts: u32,
    pub max_attempts: u32, pub session_id: Option<String>, pub result: Option<TaskResult>,
    pub verification: Option<VerificationResult>, pub created_at: DateTime<Utc>, pub updated_at: DateTime<Utc> }
impl Task {
    pub fn new(title: impl Into<String>, prompt: impl Into<String>, role: Role) -> Self;  // batch 1, max_attempts 3
    pub fn set_state(&mut self, state: TaskState);
}
pub struct TaskResult { pub summary: String, pub reported_complete: bool, pub probes: u32 }
pub struct VerificationResult { pub passed: bool, pub issues: Vec<String>, pub raw: String }
pub struct AgentConfig { pub id: String, pub name: String, pub description: String, pub command: String,
    pub args: Vec<String>, pub env: BTreeMap<String, String>, pub cwd: Option<PathBuf>, pub builtin: bool }
impl AgentConfig { pub fn new(id: impl Into<String>, name: impl Into<String>, command: impl Into<String>) -> Self }
pub struct Project { pub id: Uuid, pub name: String, pub root: PathBuf, pub created_at: DateTime<Utc>,
    pub agents: Vec<AgentConfig> }
impl Project { pub fn new(name: impl Into<String>, root: impl Into<PathBuf>) -> Self }

// context
pub const OCEAN_DIR: &str = ".ocean";
impl ProjectStore {
    pub fn new(root: impl Into<PathBuf>) -> Self;
    pub fn root(&self) -> &Path;
    pub fn ocean_dir(&self) -> PathBuf;  pub fn project_path(&self) -> PathBuf;  pub fn tasks_path(&self) -> PathBuf;
    pub fn sessions_dir(&self) -> PathBuf;  pub fn agents_md_path(&self) -> PathBuf;
    pub fn session_path(&self, task_id: Uuid) -> PathBuf;
    pub fn init(&self, project: &Project) -> Result<()>;   // 幂等：已存在的 tasks.json / AGENTS.md 保留
    pub fn save_project(&self, project: &Project) -> Result<()>;
    pub fn load_project(&self) -> Result<Project>;
    pub fn save_tasks(&self, tasks: &[Task]) -> Result<()>;
    pub fn load_tasks(&self) -> Result<Vec<Task>>;
    pub fn append_session<T: Serialize>(&self, task_id: Uuid, entry: &T) -> Result<()>;
    pub fn read_agents_md(&self) -> Result<Option<String>>;
    pub fn read_module_index(&self, relative: impl AsRef<Path>) -> Result<Option<String>>;
}

// projects
impl ProjectIndex {
    pub fn default_path() -> Option<PathBuf>;   // ${XDG_CONFIG_HOME:-~/.config}/project-ocean/projects.json
    pub fn load(path: &Path) -> Result<Self>;   // 文件不存在 = 空索引
    pub fn load_default() -> Result<Self>;
    pub fn roots(&self) -> &[PathBuf];
    pub fn add(&mut self, root: &Path);         // 词法规范化后去重
    pub fn remove(&mut self, root: &Path) -> bool;
    pub fn save(&self, path: &Path) -> Result<()>;
    pub fn save_default() -> Result<()>;
    pub fn projects(&self) -> Vec<Project>;     // 读不出来的根目录直接跳过
}
pub fn create_project(name: &str, root: &Path, agents: Vec<AgentConfig>) -> Result<Project>;

// lock —— FileLockManager 是 Clone + Send + Sync
impl FileLockManager {
    pub fn new() -> Self;
    pub async fn acquire(&self, task_id: Uuid, paths: &[PathBuf]) -> Result<WriteLease>;
    pub fn try_acquire(&self, task_id: Uuid, paths: &[PathBuf]) -> Option<WriteLease>;
    pub async fn acquire_timeout(&self, task_id: Uuid, paths: &[PathBuf], timeout: Duration) -> Result<WriteLease>;
    pub async fn acquire_with_ttl(&self, task_id: Uuid, paths: &[PathBuf], ttl: Duration) -> Result<WriteLease>;
    pub fn reap_expired(&self) -> Vec<Uuid>;
    pub fn snapshot(&self) -> Vec<LeaseInfo>;      // LeaseInfo { task_id, paths, acquired_at }
    pub fn release_task(&self, task_id: Uuid);
}
impl WriteLease { pub fn task_id(&self) -> Uuid; pub fn paths(&self) -> &[PathBuf]; pub fn release(self) }  // Drop 即释放

// events —— #[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    TaskStateChanged { task_id: Uuid, state: TaskState },
    AgentOutput { task_id: Uuid, agent_id: String, chunk: String },
    LockAcquired { task_id: Uuid, paths: Vec<PathBuf> },   LockReleased { task_id: Uuid },
    Verification { task_id: Uuid, passed: bool, issues: Vec<String> },
    ProjectUpdated { project_id: Uuid },
    Error { task_id: Option<Uuid>, message: String },
}

// prompts —— *Vars 的字段与模板占位符一一对应，见 src/prompts.rs
pub const COMPLETION_MARKER: &str = "OCEAN_TASK_COMPLETE";
pub fn render(template: &str, vars: &BTreeMap<String, String>) -> Result<String>;   // 未知占位符报错
pub fn orchestrator_prompt(vars: &OrchestratorVars) -> Result<String>;
pub fn coder_prompt(vars: &CoderVars) -> Result<String>;
pub fn verifier_prompt(vars: &VerifierVars) -> Result<String>;
pub fn docs_prompt(vars: &DocsVars) -> Result<String>;
pub fn reports_completion(text: &str) -> bool;                 // 只认最后一个非空行
pub fn extract_summary(text: &str) -> Option<String>;
pub fn parse_verification(text: &str) -> VerificationResult;    // 解析失败 = 不通过
pub fn parse_plan(text: &str) -> Result<Vec<PlanTask>>;
pub struct PlanTask { pub title: String, pub prompt: String, pub role: Role, pub batch: u32,
    pub depends_on: Vec<usize>, pub write_paths: Vec<String> }

// registry
pub const ACP_REGISTRY_URL: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
impl AgentRegistry {
    pub fn builtin() -> Result<Vec<AgentConfig>>;
    pub fn load(user_config: Option<PathBuf>) -> Result<Self>;   // None = 默认用户配置路径
    pub fn all(&self) -> &[AgentConfig];                        // 内置在前
    pub fn get(&self, id: &str) -> Option<&AgentConfig>;
    pub fn user_entries(&self) -> Vec<AgentConfig>;
    pub fn upsert(&mut self, agent: AgentConfig) -> Result<()>;  // 校验后插入/替换，存为用户条目
    pub fn save(&self) -> Result<()>;
    pub fn save_to(&self, path: &Path) -> Result<()>;
}
pub fn default_user_config_path() -> Option<PathBuf>;   // ${XDG_CONFIG_HOME:-~/.config}/project-ocean/agents.toml
```

## 验证

```bash
cargo test -p ocean-core
```

全部是 `#[cfg(test)]` 单元测试（没有 `tests/` 目录）：领域类型 JSON 往返、`.ocean/` 读写与畸形文件、索引去重、锁的串行/并行/唤醒/超时/TTL/回收、提示词渲染与三类解析、注册表合并与校验。

## 坑与约束

- **不得引入 ACP 或 UI 依赖**：`Cargo.toml` 只有 serde / serde_json / toml / thiserror / anyhow / tokio / uuid / chrono。
- 可失败操作返回 `anyhow::Result`，错误信息带出错文件路径，不 panic；写文件一律"临时兄弟文件 + rename"原子替换。
- 写锁**只做词法比较，从不访问文件系统**：同一路径或父子目录算冲突，`src/foo` 与 `src/foobar` 不冲突；等待者按到达顺序整批授予，不会部分授予；空 `paths` 不加锁，规范化后为空的路径（如 `.`）报错。
- 完成标记只认最后一个非空行的开头，消息中间复述标记不算上报完成。
- `parse_verification` 刻意"失败安全"：解析不出来、`passed` 类型不对、`passed: true` 却列了 issues，一律 `passed = false` 并给出原因。
- `parse_plan` 拒绝空数组、`role = orchestrator`、自引用/越界依赖、空标题或空 prompt。
- `parse_first_json` 对病态输入是二次复杂度（源码有 `ponytail:` 注释说明上限）。
- `builtin` 字段由条目来自哪个文件决定，文件里写它会被忽略；预设的 `env` 必须为空（有测试断言）。
- `ACP_REGISTRY_URL` 目前只是常量，代码里没有联网逻辑。
