# Project Ocean

用 Rust 写的多智能体编排平台：主代理把项目目标拆成任务，通过 ACP（stdio 上的 JSON-RPC）派给全新的子代理，追问直到子代理主动上报完成，再由独立 verifier 审计并按需重试，同时用文件写租约串行化重叠的写入路径；提供 GPUI 桌面界面与无头 CLI。

> 别混淆两个 `AGENTS.md`：本文件描述 **Project Ocean 自己的仓库**。被 Project Ocean 编排的目标项目把上下文放在它自己的 `.ocean/AGENTS.md`（由 `crates/ocean-core/src/context.rs` 读写），与本文件无关。

## 架构概览

单向三层依赖：`ocean-cli` / `ocean-ui`（入口）→ `ocean-orchestrator`（编排）→ `ocean-acp`（协议）→ `ocean-core`（领域与基础设施）。编排器与入口之间只有一条通道：`ocean-core::events::Event` 的 tokio broadcast。所有运行状态落盘到项目根的 `.ocean/`（`project.json`、`tasks.json`、`sessions/*.jsonl`）。`ocean-mock-agent` 是独立的测试替身，不在依赖图里。

## 目录地图

```
Cargo.toml                       # workspace：6 个 crate；default-members 不含 ocean-ui
crates/
├── ocean-core/                  # 领域 + 基础设施（无 ACP、无 UI 依赖）
│   ├── src/{domain,events,context,projects,lock,registry,prompts}.rs
│   ├── prompts/{orchestrator,coder,verifier,docs}.md   # include_str! 内嵌的角色提示词
│   └── assets/agents.toml       # 16 个内置 ACP agent 预设（include_str!）
├── ocean-acp/                   # ACP 客户端：子进程 + 握手 + 会话 + 流式输出 + 权限
├── ocean-orchestrator/          # 主代理：规划 / 批次调度 / 完成循环 / 校验 / 租约 / 事件
├── ocean-cli/                   # 无头入口 `ocean`（clap）
├── ocean-ui/                    # GPUI 界面 `ocean-ui`（不在 default-members）
└── ocean-mock-agent/            # 可脚本化 ACP 测试替身（`MOCK:` 指令）
.trae/specs/build-project-ocean-mvp/   # 需求 spec.md / tasks.md / checklist.md
README.md                        # Tier B：给人看的说明
AGENTS.md                       # Tier A：本文件
crates/*/INDEX.md               # Tier A：每个 crate 的模块索引
```

## 快速导航

| 领域 | 入口 | 作用 |
| --- | --- | --- |
| 领域与基础设施 | `crates/ocean-core/INDEX.md` | 类型、`.ocean/` 存储、项目索引、写锁、注册表、提示词 |
| ACP 协议 | `crates/ocean-acp/INDEX.md` | 起子进程、握手、会话、流式、取消、权限 |
| 编排 | `crates/ocean-orchestrator/INDEX.md` | 规划、调度、完成确认、校验重试、租约、事件 |
| CLI | `crates/ocean-cli/INDEX.md` | `ocean project / agents / run / status` |
| 界面 | `crates/ocean-ui/INDEX.md` | 项目列表、任务看板、agent 配置 |
| 测试替身 | `crates/ocean-mock-agent/INDEX.md` | `MOCK:` 指令与 ACP 服务端 |
| 需求与验收 | `.trae/specs/build-project-ocean-mvp/` | 需求、任务拆解、验收清单 |

## 构建与测试

| 命令 | 用途 |
| --- | --- |
| `cargo build` | 构建 default-members（5 个 crate，不含 ocean-ui） |
| `cargo test` | default-members 的全部单元 + 集成测试（129 个） |
| `cargo test -p <crate>` | 单个 crate：core(60) / acp(14) / orchestrator(15+1) / cli(15) / mock-agent(24) |
| `cargo check -p ocean-ui` | 界面类型检查（需要 GPUI 的系统库） |
| `cargo test -p ocean-ui` | 界面纯逻辑测试（20 个） |
| `cargo run -p ocean-cli -- --help` | CLI 帮助 |
| `cargo run -p ocean-ui` | 启动界面（需要 X11/Wayland） |

`default-members` 故意排除 `ocean-ui`：没有 GPUI 系统库的无头机器也能构建与测试核心，图形依赖不阻塞核心验证。GPUI 在 Linux 上需要 xkbcommon（含 xkbcommon-x11）、wayland、vulkan、udev、dbus 的开发库。`ocean-acp` / `ocean-orchestrator` / `ocean-cli` 的集成测试会在二进制缺失时自己 `cargo build -p ocean-mock-agent`，并从测试可执行文件路径推出 `target/<profile>/ocean-mock-agent`。

## 约定

- 文件 `snake_case.rs`；类型 `PascalCase`；函数 `snake_case`；常量 `SCREAMING_SNAKE`。
- 测试只用内置 `#[cfg(test)]` 与 `tests/` 集成测试，没有额外框架；需要 agent 的测试一律走 `ocean-mock-agent`，不联网、不用真实 agent。
- 枚举统一 `#[serde(rename_all = "snake_case")]`；`Event` 用内部 `type` 标签以便写 JSONL。新增变体要同步 CLI 文本输出与 UI 中文标签（`ocean-ui/src/state.rs`）。
- 角色提示词与内置预设用 `include_str!` 内嵌；预设的 `env` 必须为空（凭据不进仓库，有测试断言）。
- 有意的简化用 `ponytail:` 注释写明上限与升级路径。
- 文档里的命令、路径、参数、签名必须与源码一致；不确定就写"未核实"，不要猜。

## 架构约束

- 依赖方向只能向内：`ocean-cli` / `ocean-ui` → `ocean-orchestrator` → `ocean-acp` → `ocean-core`，绝不反向。
- `ocean-core` 不得引入 ACP 或 UI 依赖（它的 `Cargo.toml` 只有 serde / serde_json / toml / thiserror / anyhow / tokio / uuid / chrono）。
- 编排器与 CLI/UI 之间**只有** `Event` 广播一条通道，不允许绕过事件直接读编排器内部状态。
- 对目标项目的写入必须先拿 `FileLockManager` 的写租约；编排器自己只写 `.ocean/`。
- 不要执行 git 写命令（`add` / `commit` / `push` / `reset` / `checkout`），除非用户明确要求；只读的 `status` / `log` / `diff` 可以。

## 跨切面模式

### 错误处理
- 可失败操作返回 `anyhow::Result`；`ocean-acp` 用带类型的 `AcpError`（七种变体，都带 agent_id）。
- 错误信息必须带上下文：出错的文件路径、agent id、方法名或 session id。
- 不 panic：畸形 JSON / TOML、缺失文件都转成带说明的错误。
- 写配置文件与 `.ocean/` 快照一律"临时兄弟文件 + rename"原子替换。

### 日志与输出
- 没有日志框架：CLI 写 stdout/stderr；agent 子进程的 stderr 直接继承。
- 协议通道（ACP 的 stdout）只能有 JSON-RPC，诊断一律走 stderr。

### 并发
- 编排器跑在 tokio 上；`FileLockManager` 内部是 `std::sync::Mutex` + FIFO 等待队列，**从不跨 await 持锁**。
- 锁按路径集合整批原子授予（不部分授予），等待者按到达顺序服务，避免饥饿。
- `WriteLease` 是 RAII（Drop 即释放），可跨 await 持有；TTL 租约必须靠调用方 `reap_expired()` 回收。
- 事件总线是 `tokio::sync::broadcast`（缓冲 1024），订阅者落后会收到 `Lagged`，调用方必须处理。
- UI 用独立线程里的 current-thread runtime + `LocalSet` 桥接 gpui，不阻塞渲染循环。

## 关键环境变量

| 变量 | 作用 | 必需 |
| --- | --- | --- |
| `XDG_CONFIG_HOME` | 配置根目录（默认 `~/.config`），决定 `project-ocean/agents.toml` 与 `projects.json` 的位置 | 否 |
| `HOME` | 没有 `XDG_CONFIG_HOME` 时的回退 | 否 |
| `OCEAN_MOCK_AGENT` | `ocean run --mock` 使用的 mock 二进制路径（优先于自动探测） | 否 |
| `OCEAN_MOCK_DIRECTIVES` | mock agent 的指令兜底（提示里没有任何 `MOCK:` 指令时生效） | 否 |

## AI Agent 须知

本仓库采用两层文档模型：

- **Tier A（本文件 + 所有 `crates/*/INDEX.md` + 源文件顶部的 `//!` 文件头）**：与代码改动原子同步。代码改完而 Tier A 没更新，等于没改完。
- **Tier B（`README.md`）**：迭代结束时批量更新；开发过程中不读不写。

改代码时：

1. 新增 / 删除 / 重命名文件 → 更新所在 crate 的 `INDEX.md`（Files 表）。
2. 改公开 API → 更新该 crate 的 `INDEX.md`（Public API、Interface Contract、Modification Risk）。
3. 新增调用方 → 更新被调用 crate 的 `INDEX.md` 的 Dependents。
4. 模块或导航条目变化 → 更新本文件。
5. 开发过程中不要动 `README.md`。

L2 现状：26 个源文件全部有 `//!` 模块文档；`# Errors` / `# Panics` 等合同小节只在部分文件里存在，需要时按 Rust 惯例补齐。

## Agent 工作流（改代码前必读）

- [ ] 用"快速导航"定位目标 crate，并打开它的 `INDEX.md`
- [ ] 改公开 API 前先看该 crate 的 **Dependents**，评估影响面
- [ ] 改签名或错误类型前确认 **Modification Risk**
- [ ] 按 **Task Routing** 找到该改的文件，不要凭猜测新建文件
- [ ] 跑该 crate 的 `Tests` 命令（`cargo test -p <crate>`）；涉及界面时加 `cargo check -p ocean-ui`
- [ ] 同步更新 Tier A 索引（见"AI Agent 须知"）
