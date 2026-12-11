# Project Ocean

Project Ocean 是一个多智能体编排平台：你给它一个项目目标，它把目标拆成任务，把每个任务派给一个**全新的**编码子代理，按子代理的**结构化报告**反复追问直到上报完成，再让一个**独立的**校验代理审计结果，审计不通过就带着缺口重试，并且把写入路径重叠的子代理串行化。子代理通过 ACP（Agent Client Protocol，stdio 上的 JSON-RPC）接入，所以任何说 ACP 的 agent 都能用。

它解决的是"让多个 agent 并行改同一个仓库"这件事里的五个具体问题：

- **完成判定**：agent 说"我好了"不等于真的好了。Ocean 读子代理回复里的结构化报告块 `OCEAN_REPORT`，状态是 `ready` 才进入完成确认；它也可以上报 `progress`（继续追问）、`blocked`、`waiting`（只有一个具体问题，等人回答）、`failed` 或 `dropped`。没有报告块时，回退到旧协议：只认最终消息最后一行主动打印的完成标记 `OCEAN_TASK_COMPLETE`，没打印就继续追问；接受提案后还要过一道**最终回复门**（不许再调工具、不许自称已验证）。
- **结果可信度**：上报完成之后还要过独立 verifier 这一关。verifier 必须输出**恰好一条** `VERDICT: PASS|FAIL|PARTIAL` 语句；解析不出来是宿主自己的 `schema_error`，只重试校验者一次，**不重跑 coder**。verifier 还要给一行实质进展信号 `PROGRESS: yes|no`，宿主据此判断"有没有实质进展"与"是否偏离目标"，而不只看进程是否还活着。
- **需要人时不要卡死**：子代理只能问**恰好一个**具体问题并给出来源指针，问题进 Attention 队列；你在 CLI 或界面上回答后，答案会进下一次 briefing，任务继续跑。
- **写冲突**：两个 agent 同时写同一个文件会互相破坏。Ocean 按任务声明的写入路径发放独占写租约，路径重叠就排队。
- **可验证性**：没有真实 agent 也能端到端跑通全部边界情况，靠内置的可脚本化 mock agent。

## 架构

```
ocean-cli (ocean) ─┐
                    ├─> ocean-orchestrator ─> ocean-acp ─> 子进程 (ACP agent)
ocean-ui  (GPUI)  ─┘         │                     │
                              └────> ocean-core <───┘
```

- **`ocean-core`**：领域模型（`Project` / `AgentConfig` / `Task` / `TaskState` / `Role` / `Attention` / `Event`）、项目上下文目录 `.ocean/` 的读写、全局项目索引、文件写锁管理器、ACP agent 注册表、四个角色提示词模板，以及一组**契约层纯函数**：`verdict`（`VERDICT:` 严格文法、`PROGRESS:` 信号、blocked / `ROLE_MISMATCH` 解析、缺口提取）、`report`（`OCEAN_REPORT` 块与六种状态）、`budget`（注入预算、截断与读指针）、`fingerprint`（缺口与回复指纹）、`brief`（有界证据索引）、`ceiling`（角色工具天花板）、`briefing`（八要素 briefing）。它不依赖 ACP 也不依赖 UI，可以在无头机器上单独构建和测试。
- **`ocean-acp`**：ACP 客户端。`spawn` 启动一个子进程并完成 `initialize` 握手，`AgentConnection::new_session` 开会话，`AgentSession::prompt` 发一轮提示并流式接收输出，`cancel` / `shutdown` / `kill` 负责收尾；权限请求按 `PermissionPolicy`（含 `Ceiling(role)`）自动应答并记录决策，拒绝理由通过 `_meta` 回传给 agent。所有失败都收敛成带类型的 `AcpError`，并由 `is_transient()` / `kind()` 区分瞬时故障与真实失败。
- **`ocean-orchestrator`**：主代理。一次运行由一个 `Orchestrator` 拥有：规划（只路由）、批次调度、报告状态机、Attention 队列与回答恢复、完成确认循环、最终回复门、校验与重试、四个熔断、blocked 协议、角色不匹配早退、瞬时故障退避重试、写租约、父任务报告、事件广播、`.ocean/` 落盘都在这里。
- **`ocean-cli`**：无头入口 `ocean`，子命令 `project` / `agents` / `run` / `status` / `answer`。它与 UI 读写同一批文件（项目索引、agent 注册表、各项目的 `.ocean/`），默认只打印需要人决策的项。
- **`ocean-ui`**：GPUI 桌面界面，左侧项目、中间任务看板（顶部"需要你"区域、任务卡片含 verdict 标签、父任务报告、可展开的 steps 列表、权限决策、输出流、文件锁、错误）、右侧 agent 配置面板。
- **`ocean-mock-agent`**：可脚本化的 ACP 测试替身，用 `MOCK:` 指令驱动，测试套件靠它覆盖每一条边界路径。

**从目标到已验证任务的数据流**：`Orchestrator::plan(goal)` 在一个全新的 orchestrator 角色进程上发一轮提示（`orchestrator.md` 模板 + `.ocean/AGENTS.md`），主代理**只路由**：任务 `prompt` 只转述原始目标并附路由事实（角色、写路径、批次、依赖），不写实现方案或验收标准；用 `parse_plan` 解析出任务数组（`title` / `prompt` / `role` / `batch` / `depends_on` / `write_paths`，路径会拼到项目根目录上），解析不了就回退成单个 coder 任务。`execute` 按 batch 序号严格串行放行，批内任务在依赖全部 `Completed` 且未超并发上限时才启动。每次尝试先申请写租约，再起一个新进程 + 新会话，连接按角色套上工具天花板，首条消息注入角色提示词 + 八要素 briefing + 项目上下文（`.ocean/AGENTS.md` 加上各写入路径父目录的 `INDEX.md`，两者都受注入预算约束）。每一轮提示的流式输出转成 `Event::AgentOutput` 广播，`prompt` / `reply` / `final_reply` / `verification` / `permission` / `attention` / `answer` / `task_report` 逐条追加到 `.ocean/sessions/<task_id>.jsonl`。子代理回复里的报告块决定下一步（`progress` 继续追问、`ready` 进最终回复门与校验、`blocked` 走阻塞审计、`waiting` 进 Attention 队列、`failed` 失败、`dropped` 静默结束）；上报完成后进入最终回复门，再交给 verifier；`VERDICT: PASS` 则 `Completed`，`FAIL` / `PARTIAL` 则同一任务回到 `Queued` 并把缺口带进下一次尝试，schema 错误只重试校验者一次。任务快照持续写入 `.ocean/tasks.json`。

## 仓库结构

```
Cargo.toml                 workspace：6 个 members，default-members 不含 ocean-ui
crates/ocean-core/         领域、.ocean/ 存储、项目索引、写锁、注册表、提示词、契约纯函数
  src/report.rs            子智能体结构化报告（OCEAN_REPORT 块与六种状态）
  src/budget.rs            注入预算、截断与读指针
  prompts/*.md             四个角色提示词模板（include_str! 内嵌）
  assets/agents.toml       16 个内置 ACP agent 预设（include_str! 内嵌）
  tests/budget_guard.rs    预算守卫：注入量相对基线增长即失败
crates/ocean-acp/          ACP 客户端（子进程 + JSON-RPC over stdio + 权限/角色天花板 + 瞬时故障判定）
crates/ocean-orchestrator/ 规划（只路由）、调度、报告状态机、Attention、最终回复门、校验重试、熔断、父任务报告、事件广播
  examples/permission_agent.rs   每回合请求写权限的脚本化 agent（只被集成测试用）
crates/ocean-cli/          无头入口 ocean
crates/ocean-ui/           GPUI 桌面界面
crates/ocean-mock-agent/   可脚本化的 ACP 测试替身
scripts/verify.sh          门禁单一真源（本地与 CI 都只调用它）
.github/workflows/ci.yml   GitHub Actions：headless 与 ocean-ui 两个 job
AGENTS.md                  给在本仓库工作的 agent 的导航文档
crates/*/INDEX.md          每个 crate 的模块清单、公开签名、验证命令与坑
.trae/specs/               MVP 与两轮优化的 spec / tasks / checklist
```

每个 crate 目录下的 `INDEX.md` 记录了该 crate 的模块地图、对外签名、验证命令与注意事项，改代码前先看它。

## 构建与运行

需要 Rust 工具链；仓库里没有 `rust-toolchain` 文件，各 crate 均为 `edition = "2021"`（本仓库在 rustc / cargo 1.92.0 上构建，CI 也把工具链钉在 1.92.0）。工作区依赖版本见根 `Cargo.toml` 与 `Cargo.lock`（`agent-client-protocol` 5.6.1、`gpui` 0.2.2）。

```bash
cargo build                              # 构建 default-members（不含 ocean-ui）
cargo run -p ocean-cli -- --help         # 无头 CLI
cargo run -p ocean-ui                    # GPUI 桌面界面
cargo test                               # default-members 的全部单元与集成测试（312 个）
cargo test -p ocean-ui                   # ocean-ui 自己的单元测试（32 个，需 GPUI 系统库）
```

`ocean-ui` 被排除在 `default-members` 之外，是为了让没有图形依赖的机器也能 `cargo build` / `cargo test`。

### 门禁与 CI

`scripts/verify.sh` 是门禁的**单一真源**，本地与 CI 都只调用它，两边不会漂移：

```bash
./scripts/verify.sh        # 无头门禁：fmt → clippy → build → test
./scripts/verify.sh --ui   # 只跑 cargo check -p ocean-ui --locked（需要 GPUI 系统库）
./scripts/verify.sh --all  # 无头门禁 + ocean-ui 类型检查（OCEAN_VERIFY_UI=1 等价）
```

无头门禁按序执行 `cargo fmt --all -- --check` → `cargo clippy --locked --all-targets -- -D warnings` → `cargo build --locked` → `cargo test --locked`（根目录单次调用，避免嵌套 cargo 抢 target 目录），任一步失败即整体失败。脚本末尾有**元断言**：测试输出里必须出现 `test result:` 行，且通过用例合计大于 0，否则判失败——防止门禁被静默跳过。

测试门禁里带着两个守卫，改提示词模板或注入内容时不要绕过它们：

| 守卫 | 位置 | 拦住什么 |
| --- | --- | --- |
| 预算守卫 | `crates/ocean-core/tests/budget_guard.rs` | 四个角色提示词的渲染字符数超过基线（orchestrator 2,473 / coder 8,089 / verifier 4,136 / docs 4,033），或注入块超过 4,000 / 1,500 字符 |
| 漂移测试 | `crates/ocean-core/src/prompts.rs::the_templates_agree_with_the_contract_tokens` | 模板里念出的协议 token 与解析器常量不一致（报告标记与六种状态、`PROGRESS` 与两个原因、blocked / role-mismatch / 完成标记） |

注入量增长必须是有意识的决定：确认这次增长值得后，在同一个 commit 里改 `tests/budget_guard.rs` 的基线（断言是 `size <= baseline`，变短的提示词不需要改）。

`.github/workflows/ci.yml` 在 push 任意分支与创建 PR 时触发，两个 job 都调用同一个脚本：

| job | 运行环境 | 做什么 |
| --- | --- | --- |
| `headless` | ubuntu-24.04，工具链钉 1.92.0（含 rustfmt、clippy），启用 rust 缓存 | `./scripts/verify.sh` |
| `ocean-ui` | ubuntu-24.04，工具链钉 1.92.0，启用 rust 缓存 | 先 `apt-get` 安装 GPUI 系统库，再 `./scripts/verify.sh --ui` |

`ocean-ui` job 安装的系统库清单（以 `.github/workflows/ci.yml` 为准）：`pkg-config`、`libfreetype-dev`、`libfontconfig1-dev`、`libx11-dev`、`libxext-dev`、`libxrender-dev`、`libxcb1-dev`、`libxkbcommon-dev`、`libxkbcommon-x11-dev`、`libwayland-dev`、`libvulkan-dev`、`libudev-dev`、`libdbus-1-dev`。代码里没有对应的依赖声明，所以请以这个清单为准。

当前仓库状态下，`cargo test`（default-members 的 312 个测试）与 `cargo test -p ocean-ui`（32 个测试）都已在本环境跑通。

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

# 7. 回答一个停在 Attention 队列里的任务（task id 取自 status 的输出）
cargo run -p ocean-cli -- answer --project "Demo Project" <TASK_ID> "写到 src/a.rs"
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
| `--attention <wait\|fail\|continue>` | 子代理提问时的处置：停放等待、立即按阻塞失败、或当作 `progress` 继续追问 | `wait` |
| `--json` | 每行输出一个 JSON 对象（事件 + 一行 `type: "summary"`），永不过滤 | 关 |
| `--verbose` | 打印全部事件与全部任务行 | 关 |

`ocean status` 接受 `--project` / `--json` / `--verbose`；`ocean answer` 接受 `--project`、位置参数 `<TASK_ID>` 与 `<TEXT>`，以及 `--mock` / `--agent`。

**注意力优先的默认输出**：不加 `--json` / `--verbose` 时，`run` 与 `status` 只打印需要人决策的事件（Attention 提问、错误、任务失败、未完成任务的父任务报告）与任务行（等待人 / 失败 / `dropped: …`），其余折叠成一行计数（`2 running, 5 completed, 1 needs you`）。`--verbose` 打印全部，`--json` 永不过滤。

行为细节：任何任务没到 `Completed`、或运行被取消，进程以非零码退出，并在 stderr 打印未完成任务数；`Ctrl-C` 会取消运行并等待写租约释放。`run` 与 `status` 都会打印每个任务的 verdict（`PASS` / `FAIL` / `PARTIAL` / `schema error`）、终态原因（如 `paused(no_progress)`、`paused(no_substantive_progress)`、`drifted_from_objective`、`dropped: …`、`blocked: …`、`role_mismatch: …`）与结构化父任务报告；等待人回答的任务还会打印问题、来源指针与完整的 `ocean answer` 命令。`status` 不需要活的编排器，终态原因、报告与问题是从 `.ocean/sessions/<task_id>.jsonl` 里读回来的。`--project` 先按"含 `.ocean/project.json` 的目录"匹配，再按项目名（忽略大小写）匹配。

`ocean answer` 回答并恢复一个被停放的任务：任务 id 必须属于该项目且状态是等待人，答案不能为空；它调用 `Orchestrator::answer`——没有活跃 run 时先从 `.ocean/tasks.json` 播种，然后**只单独执行这一个任务**，其余未完成任务既不运行也不被改写。任务未到 `Completed` 时以非零码退出。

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

- **主代理只路由**：`orchestrator.md` 要求每个任务的 `prompt` 只**转述原始目标**里属于该任务的那一部分，并附上**路由事实**（`role`、`write_paths`、`batch`、`depends_on`）；禁止新增实现方案、验收标准、检查清单或技术选型，禁止读代码与详细日志、禁止替子代理解决阻塞。计划 JSON 的字段与校验不变。
- **批次**：`batch` 升序去重后逐个放行，前一批全部结束才启动下一批；批内 `depends_on` 指向的任务必须已 `Completed`，否则该任务直接失败并写明被哪个依赖挡住。
- **并发上限**：同一 batch 内同时在跑的任务数不超过 `concurrency`（下限 1），超出的保持 `Queued`。
- **结构化报告（`OCEAN_REPORT`）**：子代理每条回复带一个报告块，四个标记各占一行（允许普通 Markdown 装饰）——`OCEAN_REPORT: <state>`、`SUMMARY: <一行文字>`、`QUESTION: <恰好一个具体问题>`、`QUESTION_FOR: <来源指针>`。状态限于 `progress | waiting | ready | blocked | failed | dropped`；`SUMMARY` 必填并被截断到 600 字符；`QUESTION` 只在 `waiting` 时出现且恰好一个。**报告块优先于旧的完成标记与阻塞标记**，没有报告块时才回退到旧协议。块写错（未知状态、两条报告行、两个问题、不是 `waiting` 却带问题、`waiting` 却没有问题、`SUMMARY` 为空）是协议错误：宿主记一条错误日志并当作 `progress` 继续追问。
- **报告状态机**：`ready` 进入最终回复门与校验（完成标记仍须在最后一行）；`progress` 继续追问并计入探测次数；`blocked` 走既有三轮阻塞审计（安全/策略拒绝立即失败）；`waiting` 进入 Attention 队列；`failed` 任务以 `failed: <摘要>` 失败；`dropped` 任务静默结束（`Cancelled`，reason `dropped: <摘要>`，不发错误事件、不重试、不告警）。
- **Attention 与回答恢复**：`waiting` 报告把任务停到"等待人"状态（非终态、不参与调度），问题连同任务 id 与来源指针进入 Attention 队列并广播 `Event::Attention`。你在 CLI（`ocean answer`）或界面里回答后，答案写进该任务的会话日志、进入下一次尝试的 briefing，任务回到 `Queued`。无人值守时用 `--attention` / `attention_policy` 选策略：`wait`（默认，停放等待）、`fail`（立即按阻塞失败）、`continue`（当作 `progress` 继续追问，超过探测上限后失败）。
- **完成确认循环（分层追问）**：没有报告块时，只有子代理最终消息的最后一个非空行以 `OCEAN_TASK_COMPLETE` 开头才算上报完成（消息中间复述标记不算）。首条消息带全量契约与 briefing，后续追问只有一句 continuation hint，不重复目标与固定规则；检测到最新回复与此前重复时追加 no-progress nudge，未达阈值的阻塞上报追加 blocked nudge。未上报时任务进入 `AwaitingCompletion`，每隔 `probe_interval` 追问一次，累计 `max_probes` 次仍未上报则任务 `Failed`。每轮提示还有 `prompt_timeout` 上限。
- **重复回复熔断**：子代理连续 `repeated_reply_limit`（默认 3）次回复的归一化指纹相同，任务以 `paused(no_progress_after_completion_claim)` 失败，不再追问。
- **blocked 协议**：子代理可以用单独一行 `OCEAN_TASK_BLOCKED: <阻塞点>` 上报阻塞。同一阻塞条件连续 `blocked_turn_limit`（默认 3）轮才判阻塞，在此之前宿主继续追问；阻塞原因是安全或策略拒绝时立即判阻塞。
- **最终回复门**：接受完成提案后，宿主发一条最终回复指令：该回合不得再调用工具、写出最终摘要、**不得声称校验已通过**（自己跑过的检查只能表述为"我运行过的检查"），也**不要再写报告块**。回复为空时只重试一次，随后仍进入校验。
- **校验结论严格文法**：verifier 的回复必须包含恰好一条 `VERDICT: PASS|FAIL|PARTIAL` 语句。允许普通 Markdown 装饰，token 之后可以跟解释；但只要有一条候选行无法解析、多条 verdict 语句 token 不一致、或解释里出现另外两个大写 token，整条回复就判为 `schema_error`——它永远不会被当成通过。
- **schema 错误只重试一次**：首次校验回复没有可解析的 verdict 时，宿主附一条显式 schema 指令（要求"恰好一条 `VERDICT: <PASS|FAIL|PARTIAL>`"）重试校验者一次；第二次合法就按该 verdict 流转，两次都失败则任务以 schema 错误失败，**不重跑 coder**。
- **实质进展信号**：verdict 行之后必须紧跟恰好一行 `PROGRESS: yes`、`PROGRESS: no (stalled)` 或 `PROGRESS: no (drifted)`（只用小写）。宿主用它判断"有没有实质进展"，而不只看进程是否还活着：`drifted` 无论 verdict 是什么都立即以 `drifted_from_objective` 失败且不重试；`FAIL` / `PARTIAL` 时连续 `no_progress_limit`（默认 2）次 `no` 以 `paused(no_substantive_progress)` 失败，`yes` 清零；缺失或读不懂的信号既不计数也不清零。进展只通过 verdict 与终止原因体现，**没有 `Event::Progress`**。
- **缺口回灌**：`FAIL` / `PARTIAL` 时，宿主提取 verdict 行之上的 `- ` bullet（最多 10 条、每条 500 字符；没有 bullet 时把整段理由当作一条）渲染进下一次 coder 尝试。`PARTIAL` 按"未达标"处理（回灌并重试），但保留标签用于展示与统计。任务保持同一任务重试，不新建任务。
- **缺口指纹熔断**：归一化（去首尾空白、压缩空白、去重、排序）后的缺口集合哈希连续 `repeated_not_met_limit`（默认 5）次相同，任务以 `paused(no_progress)` 失败；缺口集合一变，连击归零继续重试。另有 `max_attempts`（`Task::new` 默认 3）兜底。
- **角色不匹配早退**：verifier 发现任务要求写文件或超出校验职责时，只回一行 `ROLE_MISMATCH: <原因>`；宿主把任务判为角色不匹配，不重试同一角色、不重跑 coder。
- **瞬时故障退避重试**：ACP 层把超时、连接重置 / 拒绝、HTTP 408 / 429 / 5xx、供应商限流或过载判为瞬时故障，编排器对启动、会话与每一轮提示退避重试，最多 3 次；**子进程启动失败与取消不自动重试**；同一类失败连续 3 次才上报为系统问题，一次成功即清零。
- **重试先核对现场**：注入的提示词带一段 recovery note——在重复任何外部动作之前，先重新检查当前目录、git 历史与已经产出的产物，确认上一次到底做到了哪里。
- **注入预算与读指针**：briefing 不超过 1,500 字符、项目上下文块不超过 4,000 字符、报告摘要不超过 600 字符。超限时按字符边界截断并附读指针（briefing 指向该任务的会话记录路径、上下文块指向 `.ocean/AGENTS.md` 与相关模块的 `INDEX.md`），截断说明本身也计入预算。
- **有界证据索引**：verifier 不再拿到整份会话记录，而是一份索引——目标摘要、完成声明、观测到的文件变更、命令、最近消息尾部，以及 `coverage` 声明（来源消息数、是否被截断、被省略了什么）。brief 上限 14,000 字符、整份校验提示上限 16,000 字符，超限时按"最近消息 → 命令与文件 → 基线引用 → 完成声明"逐级降级，仍超限则任务硬失败。提示词明确说明"该 brief 是索引而非完整证明"，不可信的子代理回复在嵌入前会转义 `<` / `>`。
- **角色工具天花板**：每个连接都按它扮演的角色套上工具天花板（纯函数，编排器与 ACP 客户端共用同一份判定）。verifier 永远拿不到写、编辑、再委派或向用户提问的权限；coder / docs 不能创建子任务；编排器不受限。每次决策都记进会话日志；被拒绝时，拒绝理由写进记录并通过 `_meta["ocean.permission.reason"]` 回传给智能体。
- **八要素 briefing**：子代理不继承父会话上下文，所以首条消息按固定七个小节组装——目标与原因 / 相关事实与已排除路径 / 范围与文件归属 / 约束与禁止动作 / 交付物 / 验收标准 / 期望的回复格式与长度（空字段渲染为"（未提供）"）。所有子代理提示词还带一段统一的**委派契约**：不继承上下文、不得再委派、不得向最终用户提问、只改归属范围内的文件、只用手头提供的工具、如实报告、对父代理作答。
- **父任务报告**：任务进入终态时，宿主把结构化 `key: value` 报告（运行状态、请求角色、实际角色、模型 verdict、文件变更观测、最终文本、错误信息）写进会话日志并发 `Event::TaskReport`，CLI 与 UI 都会展示。报告只陈述观测、不替父代理下结论，并原样保留免责语义：文件变更仅为尽力而为的观测，不是文件系统沙箱或安全边界，"未观测到变更"不能证明没有发生写入。
- **写租约**：任务启动前为它声明的 `write_paths` 申请独占租约，全部路径一次性授予（不会部分授予）。路径按词法规范化后逐段比较：同一文件、或一方是另一方的父目录即冲突，`src/foo` 与 `src/foobar` 不冲突。等待者按到达顺序排队，后来的请求不能插队；空路径列表不加锁，规范化后为空的路径（如 `.`）会被拒绝。可选的 `lock_ttl` 到期后由运行期 reaper 回收并发出 `Event::Error`，但不会中止仍持有租约的那次尝试。
- **取消**：`Orchestrator::cancel()` 停止调度、对在飞的会话发 `session/cancel`、等运行状态离开 `Planning`/`Running`，未完成任务标记为 `Cancelled`，租约全部释放。
- **可观测性**：所有状态变化、输出块、锁、校验结论、Attention 提问、父任务报告、错误都走 `tokio::sync::broadcast`（缓冲 1024，落后太多的订阅者会收到 `Lagged`），同时镜像到 `.ocean/tasks.json` 与 `.ocean/sessions/<task_id>.jsonl`。

## 界面（`ocean-ui`）

看板按"人的注意力预算"组织：

- **需要你**：顶部区域先回答"现在有需要我的吗"——等待回答的任务（带问题、来源指针与一个回答输入框）排在前面，然后是失败任务；健康任务按状态折叠成紧凑计数行。
- **steps 列表**：任务卡片上有一份由事件流派生的步骤列表（状态变化、输出首行、写租约获取/释放、校验结论、Attention 提问），连续相同的行折叠成 `×N` 计数，默认折叠，点开才显示。它**不持久化**，只在当前进程内有效。
- **权限请求**：展示每个任务的权限决策——工具调用标题、允许/拒绝，以及被拒绝时的拒绝理由。
- **回答**：在"需要你"区域输入答案即可恢复任务；没有活跃运行时，编排器从 `.ocean/tasks.json` 播种并只单独执行被回答的那一个任务。

## mock agent 与 `MOCK:` 指令

`ocean-mock-agent` 是一个完整的 ACP v1 stdio 服务端，`ocean run --mock` 让所有角色都跑它。指令写在 goal 或任务提示里，前缀 `MOCK:`，一条指令到下一个 `MOCK:` 或行尾为止；未知指令和解析不了的值会被忽略。提示里没有指令时，回落到环境变量 `OCEAN_MOCK_DIRECTIVES`。

| 指令 | 效果 |
| --- | --- |
| `MOCK:complete_after=N` | 从本会话第 N 次提示起上报完成 |
| `MOCK:never_complete` | 永不上报完成（用来测探测上限） |
| `MOCK:delay_ms=MS` | 回答前睡眠，用来测超时与取消 |
| `MOCK:write=路径::内容` | 在会话 cwd 内写文件（绝对路径与 `..` 会被拒绝）；最终回复回合不写文件 |
| `MOCK:echo=文本` | 逐字回答该文本（优先级最高，可用来伪造计划） |
| `MOCK:verdict=PASS\|FAIL\|PARTIAL` | 校验请求回答这个 verdict（压过其它校验指令） |
| `MOCK:fail_verification` / `MOCK:pass_verification` | 校验请求分别回答 `FAIL` / `PASS` |
| `MOCK:fail_verification_first=N` | 本进程前 N 次校验回答 `FAIL`，之后 `PASS` |
| `MOCK:schema_error_first=N` | 本进程前 N 次校验回答完全不含 `VERDICT:` 行（用来测 schema 重试） |
| `MOCK:blocked=文本` | 每回合回答单行 `OCEAN_TASK_BLOCKED: <文本>` |
| `MOCK:blocked_first=N` | 只在本会话前 N 次提示上报阻塞（不带 `blocked=` 时用默认阻塞文案） |
| `MOCK:role_mismatch=原因` | 回答单行 `ROLE_MISMATCH: <原因>` |
| `MOCK:repeat_reply` | 每回合都回答同一句进度文案，永不上报完成（用来测重复回复熔断） |
| `MOCK:empty_final_reply` | 最终回复回合回答空消息 |
| `MOCK:empty_final_reply_first=N` | 本会话前 N 次最终回复回合回答空消息 |
| `MOCK:report=progress\|waiting\|ready\|blocked\|failed\|dropped` | worker 回合回答一个结构化报告块（`ready` 末行仍发完成标记，`blocked` 另带阻塞行，`dropped` 回合不执行 `write=`） |
| `MOCK:question=文本` | `waiting` 报告要问的那一个问题（不带时用默认问题） |
| `MOCK:question_for=指针` | 报告的 `QUESTION_FOR:` 行 |
| `MOCK:progress=yes\|no` | 在校验回答的 verdict 行之后追加 `PROGRESS:` 行 |
| `MOCK:progress_reason=stalled\|drifted` | `PROGRESS: no` 的原因，缺省 `stalled` |

**校验请求判定规则**：提示包含**精确**串 `VERDICT: <PASS|FAIL|PARTIAL>`，或存在显式校验指令（`verdict=`、`fail_verification`、`pass_verification`、`fail_verification_first=`、`schema_error_first=`）时回答 verdict，默认 `PASS`。刻意不用 `verify` / `audit` / `passed` / `issues` 关键词——Project Ocean 的 coder 提示词本身就会合法地谈论校验与审计。回答形状固定：先理由，再**恰好一行** `VERDICT: PASS|FAIL|PARTIAL`；`FAIL` / `PARTIAL` 在 verdict 行**之上**列 `- ` bullet 缺口（固定两条，便于缺口指纹熔断测试），`PASS` 无缺口；`progress=` 只把进展行追加到校验回答上，worker 回答与无 verdict 行的回答都不带。指令优先级：`echo` > 角色不匹配 > blocked > 校验 verdict > 最终回复回合 > 报告块 > 完成报告（`repeat_reply` 顶替完成报告这一档）；校验请求与最终回复回合永不输出报告块。

测试套件用这些指令覆盖：规划失败回退、多批次不重叠、路径冲突串行 / 不冲突并行、完成确认轮询、探测上限、最终回复门与空回复重试、verdict 通过 / 回灌 / PARTIAL、schema 重试一次与两次失败、缺口指纹熔断、重复回复熔断、blocked 阈值与安全例外、角色不匹配、brief coverage 与超限失败、verifier 工具天花板拒绝写权限、父任务报告、租约 TTL 回收、取消、agent 起不来、依赖失败，以及六种报告状态、畸形报告块、Attention 停放与回答恢复、三种 `attention_policy`、无进展熔断、偏离目标、瞬时故障重试与无报告块时回退旧标记。

## 归属与许可

本仓库的校验文法、委派契约与几段提示词文本改编自 [`MiniMax-AI/minimax-code`](https://github.com/MiniMax-AI/minimax-code)（MIT 许可）：

- `VERDICT: PASS|FAIL|PARTIAL` 严格文法与 `schema_error` 语义（`crates/ocean-core/src/verdict.rs`、`prompts/verifier.md`）
- 委派任务契约、阻塞审计、最终回复门（`crates/ocean-core/src/prompts.rs`、`prompts/{coder,verifier,docs}.md`）
- 有界证据索引与 `coverage` 声明（`crates/ocean-core/src/brief.rs`）
- 角色工具天花板（`crates/ocean-core/src/ceiling.rs`）
- 八要素 briefing（`crates/ocean-core/src/briefing.rs`、`prompts/orchestrator.md`）

"只路由"、结构化报告与 Attention、实质进展信号、recovery note 与注入预算改编自 [`deepseek-ai/dsh-superagent-prototype`](https://github.com/deepseek-ai/dsh-superagent-prototype)（MIT 许可）：

- 主代理只路由（`prompts/orchestrator.md`）
- 子智能体报告块、Attention 队列与"只问一个具体问题"（`crates/ocean-core/src/report.rs`、`src/domain.rs`、`src/prompts.rs` 的 `REPORT_CONTRACT`、`prompts/{coder,docs}.md`）
- 实质进展信号与偏离目标判定（`crates/ocean-core/src/verdict.rs`、`prompts/verifier.md`）
- 重试先核对现场（`crates/ocean-core/src/prompts.rs` 的 `RECOVERY_NOTE`）
- 注入预算与读指针（`crates/ocean-core/src/budget.rs`）

每个改编过的文件都在文件头注明了来源仓库与 MIT 许可。**没有使用 minimax-code 仓库 `third_party/` 目录下的任何代码**（其中的 Apache-2.0 / MPL-2.0 组件一律未引入）。**tucano（Apache-2.0）只贡献了思路**——界面按注意力预算重排与预算守卫的做法是受它启发的，本仓库**没有复制它的任何代码**。

## 已知限制 / 未验证

- **UI 从未在本环境渲染过**：这里没有显示器。`cargo check -p ocean-ui` 与 `cargo test -p ocean-ui` 能通过，但窗口、布局、输入框（含 IME）、滚动与鼠标交互都没有人眼验证过；"需要你"区域、steps 列表与权限行同样未经人眼确认。
- **真实 agent 路径未跑过**：所有端到端测试都对着 mock agent。16 个内置预设的启动命令来自官方注册表或厂商文档（见 `assets/agents.toml` 顶部注释），但本环境没有安装或登录其中任何一个，`--agent <真实 id>` 的完整链路（握手、权限、真实提示词下的报告块、完成标记与 verdict / 进展文法）尚未验证。
- **没有 `Event::Progress`**：进展信号只体现在 verdict 与终止原因（`paused(no_substantive_progress)` / `drifted_from_objective`）里，事件流上没有独立的进展事件。
- **UI 权限行不展示原始参数**：界面展示的是工具调用标题、决策与拒绝理由；ACP 层记录的就是标题（没有标题时退回到调用 id），智能体请求时的原始参数既不在权限记录里，也不进会话日志——要等 `PermissionRecord` 带上参数后才能展示。
- **只转发 `agent_message_chunk`**：agent 的思考、工具调用、计划等 `session/update` 变体在 `ocean-acp` 里被直接丢弃，UI 只能看到文本流；也因此证据索引里的 `commands` 恒为空、`baseline_ref` 恒为 `None`，并在 `coverage.omitted_content` 里显式声明，校验者只能靠文件变更观测、最近回复尾部与自己跑命令来判断。
- **权限请求只有脚本化验证**：`crates/ocean-orchestrator/examples/permission_agent.rs` 会在每回合请求一次写权限，集成测试据此验证了校验会话被角色天花板拒绝；`PermissionPolicy` 的其余分支只有单元测试。没有任何真实 agent 发过 `session/request_permission`。
- **瞬时故障判定是子串匹配**：`AcpError::is_transient` 按关键词表做大小写不敏感的子串匹配（见 `error.rs` 里的 `ponytail:` 注释），无关文本里恰好出现 `500` 之类的数字会被误判为瞬时故障；等智能体开始发送结构化的供应商元数据后再改成分类判定。
- **文件变更观测不是安全边界**：观测基于大小、mtime 与 8 MiB 以内的内容哈希，且只覆盖任务声明的写路径；父任务报告里原样保留了这条免责。
- **回退计划不加锁**：规划失败时生成的那个 coder 任务 `write_paths` 为空，因此不申请任何写租约，等于不与其他任务互斥。
- **校验只针对上报完成的任务**：`--no-verify` 或 `verify = false` 时任务上报完成即算完成（仍然会过最终回复门）。
- **跨行终态原因只显示第一行**：CLI 的 `status` 与 UI 卡片都从父任务报告的 `error_message:` 行取原因，跨多行的原因只显示第一行（报告全文仍然完整打印）。
- **非 stdio 传输、远程 agent、多用户与权限体系、数据库、智能体市场、Git 平台集成**都不在 MVP 范围内（见 `.trae/specs/build-project-ocean-mvp/spec.md` 的"范围外"）。
