# Project Ocean

Project Ocean 是一个多智能体编排平台：你给它一个项目目标，它把目标拆成任务，把每个任务派给一个**全新的**编码子代理，反复追问直到子代理明确上报完成，再让一个**独立的**校验代理审计结果，审计不通过就带着问题重试，并且把写入路径重叠的子代理串行化。子代理通过 ACP（Agent Client Protocol，stdio 上的 JSON-RPC）接入，所以任何说 ACP 的 agent 都能用。

它解决的是"让多个 agent 并行改同一个仓库"这件事里的四个具体问题：

- **完成判定**：agent 说"我好了"不等于真的好了。Ocean 只认子代理在最终消息最后一行主动打印的完成标记 `OCEAN_TASK_COMPLETE`，没打印就继续追问。
- **结果可信度**：上报完成之后还要过独立 verifier 这一关，verifier 的结论解析不出来就按失败处理。
- **写冲突**：两个 agent 同时写同一个文件会互相破坏。Ocean 按任务声明的写入路径发放独占写租约，路径重叠就排队。
- **可验证性**：没有真实 agent 也能端到端跑通全部边界情况，靠内置的可脚本化 mock agent。

## 架构

```
ocean-cli (ocean) ─┐
                    ├─> ocean-orchestrator ─> ocean-acp ─> 子进程 (ACP agent)
ocean-ui  (GPUI)  ─┘         │                     │
                              └────> ocean-core <───┘
```

- **`ocean-core`**：领域模型（`Project` / `AgentConfig` / `Task` / `TaskState` / `Role` / `Event`）、项目上下文目录 `.ocean/` 的读写、全局项目索引、文件写锁管理器、ACP agent 注册表、四个角色提示词模板及其解析器。它不依赖 ACP 也不依赖 UI，可以在无头机器上单独构建和测试。
- **`ocean-acp`**：ACP 客户端。`spawn` 启动一个子进程并完成 `initialize` 握手，`AgentConnection::new_session` 开会话，`AgentSession::prompt` 发一轮提示并流式接收输出，`cancel` / `shutdown` / `kill` 负责收尾。所有失败都收敛成带类型的 `AcpError`。
- **`ocean-orchestrator`**：主代理。一次运行由一个 `Orchestrator` 拥有：规划、批次调度、完成确认循环、校验与重试、写租约、事件广播、`.ocean/` 落盘都在这里。
- **`ocean-cli`**：无头入口 `ocean`，子命令 `project` / `agents` / `run` / `status`。它与 UI 读写同一批文件（项目索引、agent 注册表、各项目的 `.ocean/`）。
- **`ocean-ui`**：GPUI 桌面界面，左侧项目、中间任务看板（状态、输出流、文件锁、错误）、右侧 agent 配置面板。
- **`ocean-mock-agent`**：可脚本化的 ACP 测试替身，用 `MOCK:` 指令驱动，测试套件靠它覆盖每一条边界路径。

**从目标到已验证任务的数据流**：`Orchestrator::plan(goal)` 在一个全新的 orchestrator 角色进程上发一轮提示（`orchestrator.md` 模板 + `.ocean/AGENTS.md`），用 `parse_plan` 解析出任务数组（`title` / `prompt` / `role` / `batch` / `depends_on` / `write_paths`，路径会拼到项目根目录上）；解析不了就回退成单个 coder 任务。`execute` 按 batch 序号严格串行放行，批内任务在依赖全部 `Completed` 且未超并发上限时才启动。每次尝试先申请写租约，再起一个新进程 + 新会话，注入角色提示词（项目上下文 = `.ocean/AGENTS.md` 加上各写入路径父目录的 `INDEX.md`）。每一轮提示的流式输出转成 `Event::AgentOutput` 广播，prompt / reply / verification 逐条追加到 `.ocean/sessions/<task_id>.jsonl`。没上报完成就按 `probe_interval` 追问，最多 `max_probes` 次；上报完成后交给 verifier，verdict 通过则 `Completed`，不通过且还有重试预算则回到 `Queued` 并把 issues 带进下一次提示，预算用尽则 `Failed`。任务快照持续写入 `.ocean/tasks.json`。

## 仓库结构

```
Cargo.toml                 workspace：6 个 members，default-members 不含 ocean-ui
crates/ocean-core/         领域、.ocean/ 存储、项目索引、写锁、注册表、提示词
  prompts/*.md             四个角色提示词模板（include_str! 内嵌）
  assets/agents.toml       16 个内置 ACP agent 预设（include_str! 内嵌）
crates/ocean-acp/          ACP 客户端（子进程 + JSON-RPC over stdio）
crates/ocean-orchestrator/ 规划、调度、完成确认、校验重试、事件广播
crates/ocean-cli/          无头入口 ocean
crates/ocean-ui/           GPUI 桌面界面
crates/ocean-mock-agent/   可脚本化的 ACP 测试替身
AGENTS.md                  给在本仓库工作的 agent 的导航文档
crates/*/INDEX.md          每个 crate 的模块清单、公开签名、验证命令与坑
.trae/specs/               MVP 的 spec / tasks / checklist
```

每个 crate 目录下的 `INDEX.md` 记录了该 crate 的模块地图、对外签名、验证命令与注意事项，改代码前先看它。

## 构建与运行

需要 Rust 工具链；仓库里没有 `rust-toolchain` 文件，各 crate 均为 `edition = "2021"`（本仓库在 rustc / cargo 1.92.0 上构建）。工作区依赖版本见根 `Cargo.toml` 与 `Cargo.lock`（`agent-client-protocol` 5.6.1、`gpui` 0.2.2）。

```bash
cargo build                              # 构建 default-members（不含 ocean-ui）
cargo run -p ocean-cli -- --help         # 无头 CLI
cargo run -p ocean-ui                    # GPUI 桌面界面
cargo test                               # default-members 的全部单元与集成测试
cargo test -p ocean-ui                   # ocean-ui 自己的单元测试（需 GPUI 系统库）
```

`ocean-ui` 被排除在 `default-members` 之外，是为了让没有图形依赖的机器也能 `cargo build` / `cargo test`。它依赖的 Linux 系统库（xkbcommon、wayland、vulkan、udev、dbus）记录在 `.trae/specs/build-project-ocean-mvp/tasks.md` 的 SubTask 9.5 与 `spec.md` 的 Impact 一节；代码里没有对应的依赖声明，所以请以那两处为准。

当前仓库状态下，`cargo test`（default-members 的全部测试）与 `cargo test -p ocean-ui` 都已在本环境跑通。

## CLI 演练

```bash
# 1. 创建项目：默认根目录是 ./<名称的 slug>，--agent 可重复
cargo run -p ocean-cli -- project create "Demo Project" --root /tmp/demo --agent gemini

# 2. 列出记住的项目（读不出来的根目录标记为 BROKEN，不会整体失败）
cargo run -p ocean-cli -- project list
cargo run -p ocean-cli -- project list --json

# 3. 查看 agent：内置预设在前，用户条目在后
cargo run -p ocean-cli -- agents list
cargo run -p ocean-cli -- agents list --json

# 4. 添加/覆盖一个用户 agent
cargo run -p ocean-cli -- agents add \
  --id my-agent --name "My Agent" --command my-agent \
  --arg acp --env MODE=fast --description "需要先登录" --cwd /tmp/demo

# 5. 运行：--project 接受项目根目录或记住的项目名
cargo run -p ocean-cli -- run --project "Demo Project" --goal "给解析器补上空输入的测试"

# 6. 查看持久化的任务快照（不启动任何 agent）
cargo run -p ocean-cli -- status --project "Demo Project"
cargo run -p ocean-cli -- status --project /tmp/demo --json
```

`ocean run` 的全部参数（`--help` 原文）：

| 参数 | 含义 | 默认 |
| --- | --- | --- |
| `--project <ROOT_OR_NAME>` | 项目根目录，或记住的项目名（必填） | — |
| `--goal <GOAL>` | 要达成的目标（必填，空串报错） | — |
| `--mock` | 所有角色都跑 mock agent；与 `--agent` 互斥 | 关 |
| `--agent <ID>` | 所有角色都用这个 agent；缺省用项目的第一个 agent | — |
| `--concurrency <N>` | 同一 batch 内同时执行的任务数 | `4` |
| `--max-probes <N>` | 一次尝试最多发多少次状态确认 | `20` |
| `--probe-interval-ms <MS>` | 两次状态确认之间的等待 | `30000` |
| `--no-verify` | 上报完成的任务不交给 verifier 审计 | 关 |
| `--json` | 每行输出一个 JSON 对象（事件 + 一行 `type: "summary"`） | 关 |

行为细节：任何任务没到 `Completed`、或运行被取消，进程以非零码退出，并在 stderr 打印未完成任务数；`Ctrl-C` 会取消运行并等待写租约释放。`status` 打印的失败原因取自最近一次校验的 issues（持久化的任务本身不保存失败原因）。`--project` 先按"含 `.ocean/project.json` 的目录"匹配，再按项目名（忽略大小写）匹配。

## 配置 ACP 智能体

**内置预设**：16 个，位于 `crates/ocean-core/assets/agents.toml`，用 `include_str!` 编译进 `ocean-core`。id 依次为 `claude-acp`、`codex-acp`、`gemini`、`goose`、`opencode`、`cline`、`cursor`、`kiro`、`qwen-code`、`junie`、`github-copilot-cli`、`amp-acp`、`auggie`、`mistral-vibe`、`kimi-code`、`qoder`。每个条目给出 `command` + `args`，并在 `description` 里写清运行前需要做什么（安装、登录、API key）。**预设的 `env` 一律为空**，仓库里不携带任何凭据；有一个测试专门断言这一点。

**用户配置**：`${XDG_CONFIG_HOME:-~/.config}/project-ocean/agents.toml`（`XDG_CONFIG_HOME` 必须是绝对路径，否则按 XDG 规范忽略并回落到 `$HOME/.config`）。形状与内置文件一致：

```toml
[[agents]]
id = "my-agent"          # 必填，必须匹配 [a-z0-9][a-z0-9_-]*
name = "My Agent"        # 必填
description = "..."      # 可选
command = "my-agent"     # 必填，非空，不能含 NUL
args = ["acp"]           # 可选
cwd = "/tmp/demo"        # 可选
env = { MODE = "fast" }  # 可选

[[agents]]
id = "gemini"            # 与内置同 id：整条替换内置预设
command = "my-gemini"
args = ["--acp"]
```

`builtin` 字段由条目来自哪个文件决定，手写它会被忽略。同一文件内重复 id、空 command、非法 id 都会报错并指明文件；文件不存在不算错误。`agents add` 只写用户条目（内置预设不会被复制进用户文件），写入走临时文件 + rename 的原子替换。

**官方注册表**：`ocean_core::registry::ACP_REGISTRY_URL` = `https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json`，目前只是给将来刷新预设列表用的常量，代码里没有联网逻辑。

**agent 查找顺序**：编排器先在项目自己的 `agents` 里找 id，找不到再去注册表找；`ocean run --mock` 会把 mock agent 插到项目 agent 列表的第一位并让所有角色都用它。

## 编排行为

- **批次**：`batch` 升序去重后逐个放行，前一批全部结束才启动下一批；批内 `depends_on` 指向的任务必须已 `Completed`，否则该任务直接失败并写明被哪个依赖挡住。
- **并发上限**：同一 batch 内同时在跑的任务数不超过 `concurrency`（下限 1），超出的保持 `Queued`。
- **完成确认循环**：只有子代理最终消息的最后一个非空行以 `OCEAN_TASK_COMPLETE` 开头才算上报完成（消息中间复述标记不算）。未上报时任务进入 `AwaitingCompletion`，每隔 `probe_interval` 发一条状态确认（措辞刻意不含 `passed` / `issues`，避免被误当成审计请求），累计 `max_probes` 次仍未上报则任务 `Failed`。每轮提示还有 `prompt_timeout` 上限。
- **校验与重试**：上报完成后任务进入 `Verifying`，交给独立 verifier 进程（一次运行只起一个 verifier 进程，每次校验开新会话）。verdict 解析支持裸 JSON、```json 围栏和夹在散文里的 JSON；解析失败、或 `passed: true` 却列了 issues，一律按不通过处理。不通过且当前尝试序号仍小于 `max_attempts`（`Task::new` 默认 3，即最多 3 次尝试）时回到 `Queued`，下一次提示会带上"先前的验证问题"；预算用尽则 `Failed`。`role = verifier` 的任务本身只有一轮提示，verdict 就是它的结论。
- **写租约**：任务启动前为它声明的 `write_paths` 申请独占租约，全部路径一次性授予（不会部分授予）。路径按词法规范化后逐段比较：同一文件、或一方是另一方的父目录即冲突，`src/foo` 与 `src/foobar` 不冲突。等待者按到达顺序排队，后来的请求不能插队；空路径列表不加锁，规范化后为空的路径（如 `.`）会被拒绝。可选的 `lock_ttl` 到期后由运行期 reaper 回收并发出 `Event::Error`，但不会中止仍持有租约的那次尝试。
- **取消**：`Orchestrator::cancel()` 停止调度、对在飞的会话发 `session/cancel`、等运行状态离开 `Planning`/`Running`，未完成任务标记为 `Cancelled`，租约全部释放。
- **可观测性**：所有状态变化、输出块、锁、校验结论、错误都走 `tokio::sync::broadcast`（缓冲 1024，落后太多的订阅者会收到 `Lagged`），同时镜像到 `.ocean/tasks.json` 与 `.ocean/sessions/<task_id>.jsonl`。

## mock agent 与 `MOCK:` 指令

`ocean-mock-agent` 是一个完整的 ACP v1 stdio 服务端，`ocean run --mock` 让所有角色都跑它。指令写在 goal 或任务提示里，前缀 `MOCK:`，一条指令到下一个 `MOCK:` 或行尾为止；未知指令和解析不了的值会被忽略。提示里没有指令时，回落到环境变量 `OCEAN_MOCK_DIRECTIVES`。

| 指令 | 效果 |
| --- | --- |
| `MOCK:complete_after=N` | 从本会话第 N 次提示起上报完成 |
| `MOCK:never_complete` | 永不上报完成（用来测探测上限） |
| `MOCK:delay_ms=MS` | 回答前睡眠，用来测超时与取消 |
| `MOCK:write=路径::内容` | 在会话 cwd 内写文件（绝对路径与 `..` 会被拒绝） |
| `MOCK:fail_verification` / `MOCK:pass_verification` | 校验请求分别答失败 / 通过 |
| `MOCK:fail_verification_first=N` | 本进程前 N 次校验答失败，之后通过 |
| `MOCK:echo=文本` | 逐字回答该文本（用来伪造计划或校验输出） |

在没有显式 `fail_verification` / `pass_verification` 时，一个提示被判定为"校验请求"的条件是同时出现 `passed` 与 `issues`（大小写不敏感）——刻意不用 `verify` / `audit` 关键词，因为 coder 提示词本身就会提到 verifier 和审计。测试套件用这些指令覆盖：规划失败回退、多批次不重叠、路径冲突串行 / 不冲突并行、完成确认轮询、探测上限、校验失败重试、verifier 任务、租约 TTL 回收、取消、agent 起不来、依赖失败。

## 已知限制 / 未验证

- **UI 从未在本环境渲染过**：这里没有显示器。`cargo check -p ocean-ui` 与 `cargo test -p ocean-ui` 能通过，但窗口、布局、输入框（含 IME）、滚动与鼠标交互都没有人眼验证过。
- **权限请求未端到端验证**：编排器硬编码 `PermissionPolicy::AutoApprove`（优先选 `allow_once`，其次 `allow_always`；agent 没给匹配选项就回 `cancelled`）。决策逻辑有单元测试，但没有真实 agent 发过 `session/request_permission`。
- **只转发 `agent_message_chunk`**：agent 的思考、工具调用、计划等 `session/update` 变体在 `ocean-acp` 里被直接丢弃，UI 只能看到文本流。
- **真实 agent 路径未跑过**：所有端到端测试都对着 mock agent。16 个内置预设的启动命令来自官方注册表或厂商文档（见 `assets/agents.toml` 顶部注释），但本环境没有安装或登录其中任何一个，`--agent <真实 id>` 的完整链路（握手、权限、真实提示词下的完成标记）尚未验证。
- **回退计划不加锁**：规划失败时生成的那个 coder 任务 `write_paths` 为空，因此不申请任何写租约，等于不与其他任务互斥。
- **校验只针对上报完成的任务**：`--no-verify` 或 `verify = false` 时任务上报完成即算完成。
- **非 stdio 传输、远程 agent、多用户与权限体系、数据库、智能体市场、Git 平台集成**都不在 MVP 范围内（见 `.trae/specs/build-project-ocean-mvp/spec.md` 的"范围外"）。
