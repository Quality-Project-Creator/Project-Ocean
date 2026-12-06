# Project Ocean — AGENTS.md

多智能体协同的项目管理平台：主智能体把项目目标拆成任务，为每个任务新建一个通过 ACP（Agent Client Protocol）接入的子智能体，持续追问直到它主动上报完成，再由独立校验智能体按 `VERDICT: PASS|FAIL|PARTIAL` 严格文法审核，不通过则带着缺口回退重试；写路径重叠的子智能体自动串行化。

Status: active | 语言: Rust（edition 2021）| crate 数: 6 | 测试: 227 通过（default-members）+ 23（ocean-ui）

## 架构概览

```
目标 ──▶ ocean-orchestrator ──▶ ocean-acp ──▶ 子进程智能体（ACP / JSON-RPC over stdio）
            │        │                              ▲
            │        └── ocean-core（领域 / 上下文 / 写锁 / 注册表 / 提示词 / 契约纯函数）
            │                        ▲
            ├──▶ ocean-cli（无头）───┤
            └──▶ ocean-ui（GPUI）────┘
ocean-mock-agent：可脚本化的假智能体，被测试与 `ocean run --mock` 以子进程方式拉起
```

## 目录地图

```
Cargo.toml                     workspace 清单（default-members 不含 ocean-ui）
crates/
├── ocean-core/                领域模型 + .ocean 上下文存储 + 项目索引 + 写锁 + 注册表 + 提示词 + 契约纯函数
│   ├── src/verdict.rs         VERDICT 严格文法、blocked / ROLE_MISMATCH 解析、缺口提取
│   ├── src/fingerprint.rs     缺口指纹与回复指纹（FNV-1a 64）
│   ├── src/brief.rs           校验者有界证据索引（14,000 / 16,000 字符上限）
│   ├── src/ceiling.rs         角色工具天花板（纯函数）
│   ├── src/briefing.rs        八要素 briefing 渲染
│   ├── prompts/               四类角色提示词模板（include_str! 内嵌）
│   └── assets/agents.toml     16 个内置 ACP 智能体预设（include_str! 内嵌）
├── ocean-acp/                 ACP 客户端：子进程、握手、会话、流式输出、取消、权限（含角色天花板）
├── ocean-orchestrator/        主智能体：规划、批次/并发调度、完成确认循环、最终回复门、校验重试、熔断、事件广播
│   └── examples/permission_agent.rs   每回合请求写权限的脚本化 agent（只被集成测试用）
├── ocean-cli/                 无头入口 `ocean`
├── ocean-ui/                  GPUI 桌面界面 `ocean-ui`（需显式 -p）
└── ocean-mock-agent/          测试替身 `ocean-mock-agent`
scripts/verify.sh              门禁单一真源：fmt → clippy → build → test →（可选）ocean-ui check
.github/workflows/ci.yml       GitHub Actions：headless 与 ocean-ui 两个 job，都调用 verify.sh
.trae/specs/build-project-ocean-mvp/   需求 spec.md、任务 tasks.md、验收 checklist.md
.trae/specs/optimize-with-minimax-code/   本轮优化的 spec.md、任务 tasks.md
```

## 快速导航

| 我要做的事 | 先看 |
| --- | --- |
| 改任务状态机 / 领域字段 | `crates/ocean-core/src/domain.rs` → `crates/ocean-core/INDEX.md` |
| 改调度、批次、完成确认、校验重试 | `crates/ocean-orchestrator/src/engine.rs` |
| 改校验结论文法（`VERDICT:`）、blocked / `ROLE_MISMATCH` 解析、缺口提取 | `crates/ocean-core/src/verdict.rs` |
| 改缺口指纹 / 回复指纹与两个熔断阈值 | `crates/ocean-core/src/fingerprint.rs` + `engine.rs`（`repeated_not_met_limit` / `repeated_reply_limit`；阻塞阈值是 `blocked_turn_limit`） |
| 改校验者证据索引、上限与降级顺序 | `crates/ocean-core/src/brief.rs` + `engine.rs`（`verification_prompt`） |
| 改角色工具天花板与权限接线 | `crates/ocean-core/src/ceiling.rs` + `crates/ocean-acp/src/permission.rs` |
| 改八要素 briefing | `crates/ocean-core/src/briefing.rs` + `engine.rs`（`briefing`） |
| 改追问分层、nudge、最终回复门文案 | `crates/ocean-core/src/prompts.rs`（常量）+ `prompts/coder.md` |
| 改角色提示词 | `crates/ocean-core/prompts/*.md` + `src/prompts.rs`（解析契约） |
| 改父任务报告格式与展示 | `crates/ocean-orchestrator/src/types.rs`（`TaskReport`）+ `ocean-cli` / `ocean-ui` |
| 改 ACP 连接、会话、权限 | `crates/ocean-acp/src/client.rs`、`permission.rs` |
| 新增/修改内置智能体预设 | `crates/ocean-core/assets/agents.toml` + `src/registry.rs` |
| 改写锁或路径重叠规则 | `crates/ocean-core/src/lock.rs` |
| 改命令行 | `crates/ocean-cli/src/main.rs` |
| 改界面 | `crates/ocean-ui/src/app.rs`、`state.rs`、`bridge.rs` |
| 改测试替身行为 | `crates/ocean-mock-agent/src/directives.rs`、`server.rs` |
| 改门禁或 CI | `scripts/verify.sh`、`.github/workflows/ci.yml` |

## 构建与测试

| 命令 | 说明 |
| --- | --- |
| `./scripts/verify.sh` | 无头门禁单一真源：`cargo fmt --all -- --check` → `cargo clippy --locked --all-targets -- -D warnings` → `cargo build --locked` → `cargo test --locked`（根目录单次调用）；末尾元断言"测试步骤确实执行且通过用例数非零" |
| `./scripts/verify.sh --ui` | 只跑 `cargo check -p ocean-ui --locked`（需要 GPUI 系统库） |
| `./scripts/verify.sh --all` | 无头门禁 + `ocean-ui` 类型检查；`OCEAN_VERIFY_UI=1` 等价于追加 `--ui` |
| `cargo build` | 构建 default-members（core / acp / orchestrator / cli / mock-agent），无头环境可用 |
| `cargo test` | 跑 default-members 全部测试（227 个：core 105、mock-agent 45、orchestrator 37、cli 21、acp 19） |
| `cargo test -p <crate>` | 单个 crate；`ocean-ui` 必须显式 `-p`（23 个） |
| `cargo check -p ocean-ui` | 界面类型检查（GPUI 依赖系统库：xkbcommon、wayland、vulkan、udev、dbus，链接还需 `libxkbcommon-x11-dev`） |
| `cargo run -p ocean-cli -- --help` | 命令行帮助；`run --mock` 用假智能体端到端跑通 |
| `cargo run -p ocean-ui` | 需要 X11/Wayland 显示环境 |

CI（`.github/workflows/ci.yml`，push 任意分支与 PR 都触发）只有两个 job，且都调用同一个脚本：`headless`（ubuntu-24.04、工具链钉 1.92.0 含 rustfmt/clippy、启用 rust 缓存）跑 `./scripts/verify.sh`；`ocean-ui` 先 `apt-get` 安装 GPUI 系统库，再跑 `./scripts/verify.sh --ui`。本地与 CI 因此不会漂移。

环境：rustc/cargo 1.92.0；2 核 / 3G 内存下逐个 crate 串行跑测试。`Cargo.lock` 中 `libc 0.2.189` / `mio 1.2.4` 是为 gpui 依赖链特意固定的版本，不要随意升级。

## 约定

- 命名：模块 `snake_case`，类型 `PascalCase`，函数动词开头，常量 `SCREAMING_SNAKE`。
- 每个源文件顶部用 `//!` 写模块意图（31 个源文件已全部具备）。
- 提示词与预设通过 `include_str!` 内嵌进二进制，改它们不需要改构建脚本。
- 注释只写"为什么"，不重复代码；已有 `ponytail:` 注释标记待优化点。
- 文档分两层：**Tier A**（`AGENTS.md`、各 crate `INDEX.md`、文件头）随代码原子更新；**Tier B**（`README.md`）在迭代末尾批量更新。
- 未经用户明确要求，不执行任何 git 写命令（add / commit / push）。
- **归属**：改编自 `MiniMax-AI/minimax-code`（MIT）的提示词与契约文本，必须在文件头保留出处与许可声明；不得引入其 `third_party/` 目录下的任何代码。
- **措辞契约**（`ocean-core/src/prompts.rs` 的测试逐条断言，改文案前先读）：
  - 校验者提示词与 schema 重试指令必须**逐字**包含 `VERDICT: <PASS|FAIL|PARTIAL>`——mock 智能体只凭这个串判定"这是校验请求"。
  - coder / docs 提示词与所有追问消息（continuation hint、两个 nudge）不得包含该串，也不得出现 `passed` / `issues`（大小写不敏感）。
  - 只有最终回复指令可以包含 `OCEAN_FINAL_REPLY`；任何提示词模板都不得包含它。

## 架构约束

- 依赖方向：`ocean-ui` / `ocean-cli` → `ocean-orchestrator` → `ocean-acp` → `ocean-core`。**禁止反向**；`ocean-core` 不得依赖 ACP、tokio 进程或任何 UI 库（否则与 `ocean-acp` 形成循环依赖，这正是编排器独立成 crate 的原因）。
- `ocean-core` 必须能在无头环境构建与测试；`ocean-ui` 不在 `default-members` 内。
- ACP 版本固定为 `agent-client-protocol` 5.6.1 的稳定 v1 协议，不启用 `unstable_protocol_v2`，不使用旧的 `agent-client-protocol-tokio`。
- 所有落盘写操作必须原子（临时文件 + rename）；会话记录只追加（JSONL）。
- 智能体预设中不得内嵌任何密钥或占位密钥，需要的认证写进 `description`。
- 校验结论只认单行 `VERDICT: PASS|FAIL|PARTIAL` 严格文法；解析不出来是宿主自己的 `schema_error`，**只重试校验者一次**，两次都失败即任务失败，**不重跑 coder**。
- blocked 协议：`OCEAN_TASK_BLOCKED: <blocker>` 必须独占一行；同一阻塞条件连续 `blocked_turn_limit`（默认 3）轮才判阻塞，安全或策略拒绝立即判阻塞。
- `ROLE_MISMATCH: <原因>` 立即判角色不匹配：不重试同一角色、不重跑 coder。
- 两个熔断：缺口指纹连续 `repeated_not_met_limit`（默认 5）次相同 → `paused(no_progress)`；回复指纹连续 `repeated_reply_limit`（默认 3）次相同 → `paused(no_progress_after_completion_claim)`。
- 角色工具天花板是纯函数（`ocean_core::ceiling`），由 `ocean-acp` 的 `PermissionPolicy::Ceiling(role)` 执行；编排器按角色给每个连接装配策略，校验会话永远拿不到写/编辑/委派/向用户提问的权限。
- 校验者输入是**有界证据索引**（brief 上限 14,000 字符、整份校验提示上限 16,000 字符），不是整份会话记录；不可信文本嵌入前必须转义 `<` / `>`。
- 父任务报告（`TaskReport` / `Event::TaskReport`）只陈述观测：文件变更是尽力而为的观测，不是文件系统沙箱或安全边界，"未观测到变更"不能证明没有写入；报告不替父代理下结论。

## 跨切面模式

### 错误处理
- `ocean-core` / `ocean-cli` / `ocean-orchestrator` 用 `anyhow::Result`，错误信息带文件路径或任务 id，绝不 panic。
- 需要被上层分支处理的错误用 `thiserror` 具名枚举（`ocean_acp::AcpError`、`ocean_core::brief::BriefTooLarge`）。
- 外部输入（配置文件、agent 回复、JSON-RPC）解析失败一律"失败安全"：校验结论解析不出就判 `schema_error`（永不当作通过），且只重试校验者、不重跑 coder。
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
- `Event` 共 8 个变体：`task_state_changed` / `agent_output` / `lock_acquired` / `lock_released` / `verification` / `task_report` / `project_updated` / `error`。
- 状态变更即落盘：`.ocean/tasks.json`、`.ocean/project.json`；会话与校验结论追加到 `.ocean/sessions/<task-id>.jsonl`，`kind` 取值 `prompt` / `reply` / `final_reply` / `verification` / `permission` / `task_report` / `error` / `cancelled`。

### 协议契约（子智能体 ↔ 编排器）
- `OCEAN_TASK_COMPLETE`：最后一条非空行以它开头才算上报完成；随后宿主发最终回复门指令。
- `OCEAN_FINAL_REPLY`：只出现在宿主发的最终回复指令里；该回合不得再调工具、不得自称已验证，空回复只重试一次。
- `VERDICT: PASS|FAIL|PARTIAL`：恰好一条；允许多数 Markdown 装饰，但候选行不可解析、多条 token 不一致、或解释里出现其它大写 token 都判 `schema_error`。
- `OCEAN_TASK_BLOCKED: <blocker>` / `ROLE_MISMATCH: <原因>`：各自独占一行，值不能为空。
- 缺口回灌：FAIL / PARTIAL 的 `- ` bullet（最多 10 条、每条 500 字符；无 bullet 时整段理由算一条）渲染进下一次 coder 尝试，任务保持同一任务重试。

## 关键环境变量

| 变量 | 作用 |
| --- | --- |
| `XDG_CONFIG_HOME` / `HOME` | 决定 `project-ocean/agents.toml`（用户智能体配置）与 `project-ocean/projects.json`（项目索引）位置 |
| `OCEAN_MOCK_AGENT` | `ocean run --mock` 使用的假智能体二进制路径（否则按同目录 → `target/debug/` 顺序查找） |
| `OCEAN_MOCK_DIRECTIVES` | 提示词里没有 `MOCK:` 指令时的兜底指令串 |
| `OCEAN_VERIFY_UI` | 设为 `1` 时 `scripts/verify.sh` 追加 `cargo check -p ocean-ui --locked`（等价于 `--all`） |
| `DISPLAY` / `WAYLAND_DISPLAY` | `ocean-ui` 启动所需 |

## AI Agent 须知（Tier A / Tier B）

- **Tier A（本文件 + 各 crate `INDEX.md` + 文件头）**：改代码时必须同步更新。改了公开 API 就更新对应 `INDEX.md` 的 Public API / Dependents / Modification Risk。
- **Tier B（`README.md`）**：人读文档，迭代末尾再同步，不要在每次改动时重写。
- 项目被 Project Ocean 编排时，目标项目自己的上下文在它的 `.ocean/` 目录里（`AGENTS.md`、`INDEX.md`、`tasks.json`、`sessions/`），与本仓库的 `AGENTS.md` 无关。

## Agent 工作流（改代码前必读）

1. 用上面的**快速导航**定位 crate，再打开该 crate 的 `INDEX.md`。
2. 改公开 API 前先看 `INDEX.md` 的 **Dependents** 与 **Modification Risk**，评估影响面。
3. 改行为前先看 **Interface Contract**，不要破坏其中的不变量（尤其是完成标记、`VERDICT:` 文法、计划 JSON 三份契约，以及上面的措辞契约）。
4. 按 **Task Routing** 选文件，不要在 crate 之间"顺手"改代码。
5. 改完跑该 crate 的 **Tests** 命令；跨 crate 改动跑 `cargo test`（`ocean-ui` 另跑 `cargo check -p ocean-ui`），或直接跑 `./scripts/verify.sh`（`--all` 含 UI）。
6. 同步更新受影响的 Tier A 索引；需要时再更新 `README.md`。
7. 未经明确要求不要提交或推送。
