# Project Ocean — AGENTS.md

多智能体协同的项目管理平台：主智能体把项目目标拆成任务，为每个任务新建一个通过 ACP（Agent Client Protocol）接入的子智能体，持续追问直到它主动上报完成，再由独立校验智能体审核，不通过则带着问题回退重试；写路径重叠的子智能体自动串行化。

Status: active | 语言: Rust（edition 2021）| crate 数: 6 | 测试: 150 通过

## 架构概览

```
目标 ──▶ ocean-orchestrator ──▶ ocean-acp ──▶ 子进程智能体（ACP / JSON-RPC over stdio）
            │        │                              ▲
            │        └── ocean-core（领域 / 上下文 / 写锁 / 注册表 / 提示词）
            │                        ▲
            ├──▶ ocean-cli（无头）───┤
            └──▶ ocean-ui（GPUI）────┘
ocean-mock-agent：可脚本化的假智能体，被测试与 `ocean run --mock` 以子进程方式拉起
```

## 目录地图

```
Cargo.toml                     workspace 清单（default-members 不含 ocean-ui）
crates/
├── ocean-core/                领域模型 + .ocean 上下文存储 + 项目索引 + 写锁 + 注册表 + 提示词
│   ├── prompts/               四类角色提示词模板（include_str! 内嵌）
│   └── assets/agents.toml     16 个内置 ACP 智能体预设（include_str! 内嵌）
├── ocean-acp/                 ACP 客户端：子进程、握手、会话、流式输出、取消、权限
├── ocean-orchestrator/        主智能体：规划、批次/并发调度、完成确认循环、校验重试、事件广播
├── ocean-cli/                 无头入口 `ocean`
├── ocean-ui/                  GPUI 桌面界面 `ocean-ui`（需显式 -p）
└── ocean-mock-agent/          测试替身 `ocean-mock-agent`
.trae/specs/build-project-ocean-mvp/   需求 spec.md、任务 tasks.md、验收 checklist.md
```

## 快速导航

| 我要做的事 | 先看 |
| --- | --- |
| 改任务状态机 / 领域字段 | `crates/ocean-core/src/domain.rs` → `crates/ocean-core/INDEX.md` |
| 改调度、批次、完成确认、校验重试 | `crates/ocean-orchestrator/src/engine.rs` |
| 改 ACP 连接、会话、权限 | `crates/ocean-acp/src/client.rs`、`permission.rs` |
| 改角色提示词 | `crates/ocean-core/prompts/*.md` + `src/prompts.rs`（解析契约） |
| 新增/修改内置智能体预设 | `crates/ocean-core/assets/agents.toml` + `src/registry.rs` |
| 改写锁或路径重叠规则 | `crates/ocean-core/src/lock.rs` |
| 改命令行 | `crates/ocean-cli/src/main.rs` |
| 改界面 | `crates/ocean-ui/src/app.rs`、`state.rs`、`bridge.rs` |
| 改测试替身行为 | `crates/ocean-mock-agent/src/directives.rs`、`server.rs` |

## 构建与测试

| 命令 | 说明 |
| --- | --- |
| `cargo build` | 构建 default-members（core / acp / orchestrator / cli / mock-agent），无头环境可用 |
| `cargo test` | 跑 default-members 全部测试 |
| `cargo test -p <crate>` | 单个 crate；`ocean-ui` 必须显式 `-p` |
| `cargo check -p ocean-ui` | 界面类型检查（GPUI 依赖系统库：xkbcommon、wayland、vulkan、udev、dbus，链接还需 `libxkbcommon-x11-dev`） |
| `cargo run -p ocean-cli -- --help` | 命令行帮助；`run --mock` 用假智能体端到端跑通 |
| `cargo run -p ocean-ui` | 需要 X11/Wayland 显示环境 |

环境：rustc/cargo 1.92；2 核 / 3G 内存下逐个 crate 串行跑测试。`Cargo.lock` 中 `libc 0.2.189` / `mio 1.2.4` 是为 gpui 依赖链特意固定的版本，不要随意升级。

## 约定

- 命名：模块 `snake_case`，类型 `PascalCase`，函数动词开头，常量 `SCREAMING_SNAKE`。
- 每个源文件顶部用 `//!` 写模块意图（26 个源文件已全部具备）。
- 提示词与预设通过 `include_str!` 内嵌进二进制，改它们不需要改构建脚本。
- 注释只写"为什么"，不重复代码；已有 `ponytail:` 注释标记待优化点。
- 文档分两层：**Tier A**（`AGENTS.md`、各 crate `INDEX.md`、文件头）随代码原子更新；**Tier B**（`README.md`）在迭代末尾批量更新。
- 未经用户明确要求，不执行任何 git 写命令（add / commit / push）。

## 架构约束

- 依赖方向：`ocean-ui` / `ocean-cli` → `ocean-orchestrator` → `ocean-acp` → `ocean-core`。**禁止反向**；`ocean-core` 不得依赖 ACP、tokio 进程或任何 UI 库（否则与 `ocean-acp` 形成循环依赖，这正是编排器独立成 crate 的原因）。
- `ocean-core` 必须能在无头环境构建与测试；`ocean-ui` 不在 `default-members` 内。
- ACP 版本固定为 `agent-client-protocol` 5.6.1 的稳定 v1 协议，不启用 `unstable_protocol_v2`，不使用旧的 `agent-client-protocol-tokio`。
- 所有落盘写操作必须原子（临时文件 + rename）；会话记录只追加（JSONL）。
- 智能体预设中不得内嵌任何密钥或占位密钥，需要的认证写进 `description`。

## 跨切面模式

### 错误处理
- `ocean-core` / `ocean-cli` / `ocean-orchestrator` 用 `anyhow::Result`，错误信息带文件路径或任务 id，绝不 panic。
- 需要被上层分支处理的错误用 `thiserror` 具名枚举（`ocean_acp::AcpError`）。
- 外部输入（配置文件、agent 回复、JSON-RPC）解析失败一律"失败安全"：例如校验结论解析不出就判 `passed: false`。
- 单个任务失败不得中止同批次其它任务。

### 日志与输出
- 没有日志框架：可观测性靠 `ocean_core::events::Event` 广播 + 落盘的 `tasks.json` / `sessions/*.jsonl`。
- CLI 结果走 stdout、诊断走 stderr；`ocean-mock-agent` 与任何 ACP 智能体的 stdout 只能是 JSON-RPC。

### 并发与锁
- 异步运行时统一用 tokio；`ocean-ui` 用独立线程上的 current-thread runtime + `LocalSet` 桥接 gpui 执行器。
- 写锁由 `ocean_core::lock::FileLockManager` 统一授予：路径词法规范化、按 component 判定重叠、FIFO 等待、整体原子授予；租约 RAII，TTL 租约必须由调用方周期 `reap_expired()`。
- 编排器同一时刻只允许一次运行（UI 侧 `busy` 标志）。

### 事件与持久化
- 编排器是唯一事件源（`tokio::sync::broadcast`），CLI 与 UI 只订阅；UI 每个事件后追加一次 `snapshot()`。
- 状态变更即落盘：`.ocean/tasks.json`、`.ocean/project.json`；会话与校验结论追加到 `.ocean/sessions/<task-id>.jsonl`。

## 关键环境变量

| 变量 | 作用 |
| --- | --- |
| `XDG_CONFIG_HOME` / `HOME` | 决定 `project-ocean/agents.toml`（用户智能体配置）与 `project-ocean/projects.json`（项目索引）位置 |
| `OCEAN_MOCK_AGENT` | `ocean run --mock` 使用的假智能体二进制路径（否则按同目录 → `target/debug/` 顺序查找） |
| `OCEAN_MOCK_DIRECTIVES` | 提示词里没有 `MOCK:` 指令时的兜底指令串 |
| `DISPLAY` / `WAYLAND_DISPLAY` | `ocean-ui` 启动所需 |

## AI Agent 须知（Tier A / Tier B）

- **Tier A（本文件 + 各 crate `INDEX.md` + 文件头）**：改代码时必须同步更新。改了公开 API 就更新对应 `INDEX.md` 的 Public API / Dependents / Modification Risk。
- **Tier B（`README.md`）**：人读文档，迭代末尾再同步，不要在每次改动时重写。
- 项目被 Project Ocean 编排时，目标项目自己的上下文在它的 `.ocean/` 目录里（`AGENTS.md`、`INDEX.md`、`tasks.json`、`sessions/`），与本仓库的 `AGENTS.md` 无关。

## Agent 工作流（改代码前必读）

1. 用上面的**快速导航**定位 crate，再打开该 crate 的 `INDEX.md`。
2. 改公开 API 前先看 `INDEX.md` 的 **Dependents** 与 **Modification Risk**，评估影响面。
3. 改行为前先看 **Interface Contract**，不要破坏其中的不变量（尤其是完成标记、校验 JSON、计划 JSON 三份契约）。
4. 按 **Task Routing** 选文件，不要在 crate 之间"顺手"改代码。
5. 改完跑该 crate 的 **Tests** 命令；跨 crate 改动跑 `cargo test`（`ocean-ui` 另跑 `cargo check -p ocean-ui`）。
6. 同步更新受影响的 Tier A 索引；需要时再更新 `README.md`。
7. 未经明确要求不要提交或推送。
