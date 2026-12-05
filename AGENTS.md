# AGENTS.md

本文件是给要在这个仓库里干活的 AI agent 的导航文档。Project Ocean 是一个 Rust workspace：主代理把项目目标拆成任务，通过 ACP（stdio 上的 JSON-RPC）派给全新的子代理，追问直到子代理上报完成，再由独立 verifier 审计并按需重试，同时用文件写租约串行化重叠的写入路径。它有 GPUI 桌面界面 `ocean-ui` 和无头 CLI `ocean`。

> 区分两个 `AGENTS.md`：本文件描述 **Project Ocean 自己的仓库**。被 Project Ocean 编排的目标项目，把自己的上下文放在该项目根目录下的 `.ocean/AGENTS.md`（由 `ocean-core/src/context.rs` 创建与读取），与本文件无关。

## Crate 地图

| Crate | 职责（一句话） |
| --- | --- |
| `ocean-core` | 领域模型、`.ocean/` 上下文存储、项目索引、文件写锁、agent 注册表、角色提示词；不依赖 ACP 与 UI |
| `ocean-acp` | ACP 客户端：起子进程、`initialize`、`session/new`、`session/prompt`、流式输出、取消与关闭 |
| `ocean-orchestrator` | 主代理：规划、批次调度、完成确认循环、校验与重试、写租约、事件广播与落盘 |
| `ocean-cli` | 无头入口 `ocean`：`project` / `agents` / `run` / `status` |
| `ocean-ui` | GPUI 桌面界面：项目列表、任务看板、agent 配置面板 |
| `ocean-mock-agent` | 可脚本化的 ACP 测试替身（`MOCK:` 指令） |

## 每个 crate 先打开哪个文件

| Crate | 入口文件 | 为什么 |
| --- | --- | --- |
| `ocean-core` | `src/lib.rs` → `src/domain.rs` | 七个模块的清单与全部领域类型 |
| `ocean-core` | `src/lock.rs`、`src/prompts.rs`、`src/registry.rs` | 三个最容易改错的核心：锁语义、协议解析、预设合并 |
| `ocean-acp` | `src/lib.rs` → `src/client.rs` | 对外 API 全在 `client.rs`，`error.rs` / `permission.rs` 是配套 |
| `ocean-orchestrator` | `src/lib.rs` → `src/engine.rs` | `Orchestrator` 的公开方法在 `lib.rs`，实现全在 `engine.rs` |
| `ocean-cli` | `src/main.rs` | 单文件；clap 定义、命令实现、`--mock` 解析顺序都在这里 |
| `ocean-ui` | `src/main.rs` → `src/app.rs` | 窗口与三栏布局在 `app.rs`，`state.rs` / `forms.rs` 是不含 gpui 的可测逻辑 |
| `ocean-mock-agent` | `src/directives.rs` → `src/server.rs` | 指令语义与 ACP 服务端 |

各 crate 目录下的 `INDEX.md` 有模块清单、公开签名、验证命令与坑。

## 构建与测试

```bash
cargo build                       # 只构建 default-members（5 个 crate，不含 ocean-ui）
cargo test                        # default-members 的全部单元 + 集成测试
cargo test -p ocean-core          # 单个 crate；同理 -p ocean-acp / -p ocean-orchestrator / -p ocean-cli / -p ocean-mock-agent
cargo test -p ocean-ui            # ocean-ui 的单元测试（需要 GPUI 的系统库）
cargo check -p ocean-ui           # 只做类型检查
cargo run -p ocean-cli -- --help
cargo run -p ocean-ui
```

`default-members` 故意不含 `ocean-ui`（根 `Cargo.toml` 里有注释）：这样没有 GPUI 系统库的无头机器也能 `cargo build` / `cargo test`，核心验证不会被图形依赖阻塞。要动 UI 时必须显式加 `-p ocean-ui`。

`ocean-acp`、`ocean-orchestrator`、`ocean-cli` 的集成测试会自己 `cargo build -p ocean-mock-agent`（二进制不存在时），并从测试可执行文件路径推出 `target/<profile>/ocean-mock-agent`。

## 仓库约定

- **不要执行 git 写命令**（`git add` / `commit` / `push` / `reset` / `checkout` 等），除非用户明确要求。只读的 `git status` / `git log` / `git diff` 可以。
- **角色提示词**放在 `crates/ocean-core/prompts/{orchestrator,coder,verifier,docs}.md`，用 `include_str!` 编译进 `ocean-core`，占位符是 `{{name}}`；渲染时未知占位符会报错而不是留空。新增占位符要同时改模板和 `src/prompts.rs` 里对应的 `*Vars` 与 `*_prompt`。
- **内置 agent 预设**放在 `crates/ocean-core/assets/agents.toml`（同样 `include_str!`）；`builtin` 字段由文件来源决定，手写无效。预设的 `env` 必须保持为空——凭据不进仓库。
- **事件是编排器与 CLI/UI 之间唯一的通道**：`ocean-core/src/events.rs` 的 `Event`（`tokio::sync::broadcast`）。CLI 与 UI 不直接调用编排器内部，也不要新增绕过事件的旁路。
- 有意的简化用 `ponytail:` 注释标明上限与升级路径；非平凡逻辑留一个可运行的检查（仓库里都是 `#[cfg(test)]` 单元测试或 `tests/` 集成测试，没有额外测试框架）。
- 依赖方向：`ocean-cli` / `ocean-ui` → `ocean-orchestrator` → `ocean-acp` → `ocean-core`。`ocean-core` 不得引入 ACP 或 UI 依赖。

## 跨切面约定

- 枚举一律 `#[serde(rename_all = "snake_case")]`（`Role`、`TaskState`、`RunState`），`Event` 用内部 `type` 标签以便写 JSONL；新增变体要考虑 CLI 的文本输出与 UI 的中文标签（`ocean-ui/src/state.rs` 的 `state_label` / `role_label` / `run_label`）。
- 可失败操作返回 `anyhow::Result`（`ocean-acp` 用带类型的 `AcpError`），错误信息要带上出错的文件路径或 agent id；写配置文件与 `.ocean/` 快照一律"临时兄弟文件 + rename"原子替换。
- 提示词与协议的信任边界在 `ocean-core/src/prompts.rs`：完成标记只认最后一个非空行，verdict 解析失败按不通过处理，计划在使用前逐项校验。
- 测试只用 Rust 内置的 `#[cfg(test)]` 与 `tests/` 集成测试，没有额外框架；需要 agent 的测试统一走 `ocean-mock-agent`，不要引入真实 agent 或网络。
- 有意的简化必须写 `ponytail:` 注释并说明上限与升级路径；不要为了让 diff 好看而把约束挪到别处。

## 本仓库的文档

- `README.md`：给人看的项目说明（架构、构建运行、CLI 演练、ACP 配置、编排行为、已知限制）。
- `AGENTS.md`（本文件）：给 agent 的仓库导航。
- `crates/*/INDEX.md`：每个 crate 的模块地图、对外签名、验证命令与坑——改某个 crate 之前先读它。
- 文档里的命令、路径、参数、签名必须与源码一致；改代码时同步改对应的 `INDEX.md`，不确定的地方写明"未核实"，不要猜。

## 改哪里

| 想做的事 | 改这里 |
| --- | --- |
| 新增一个内置 agent | `crates/ocean-core/assets/agents.toml` 追加一个 `[[agents]]`（`id` 必须匹配 `[a-z0-9][a-z0-9_-]*`，`env` 留空，运行前提写进 `description`） |
| 改某个角色的提示词 | `crates/ocean-core/prompts/<role>.md`；协议解析（完成标记、verdict、计划）在 `crates/ocean-core/src/prompts.rs` |
| 改调度行为（批次、并发、探测、校验、重试、租约） | `crates/ocean-orchestrator/src/engine.rs`（`run_batch` / `ready` / `drive` / `verify` / `acquire`），阈值在 `src/types.rs` 的 `OrchestratorConfig` |
| 改写锁的重叠规则或等待策略 | `crates/ocean-core/src/lock.rs`（`conflicts` / `wanted_paths` / `wait_for`） |
| 新增 CLI 参数或子命令 | `crates/ocean-cli/src/main.rs`（clap 的 `*Args` / `*Action` 与对应函数） |
| 新增一个 UI 面板 | `crates/ocean-ui/src/app.rs` 里加 `fn <panel>(&self, cx) -> Div` 并在 `Render::render` 中 `.child(...)`；纯逻辑放 `state.rs` 或 `forms.rs` 以便无窗口测试 |
| 新增一个 `MOCK:` 指令 | `crates/ocean-mock-agent/src/directives.rs`（`Directives` 字段 + `apply` + `reply`），测试在 `src/tests.rs` 与 `tests/stdio.rs` |
