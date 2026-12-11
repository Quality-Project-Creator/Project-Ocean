# Tasks

- [x] Task 0: 基线与分支
  - [x] SubTask 0.1: `git fetch origin trae/agent-ASBP2p`，从其 tip 创建分支 `trae/agent-deepseek-superagent`（切换前工作树必须干净；本 spec 目录是未跟踪文件，会随切换保留）
  - [x] SubTask 0.2: 在新分支上跑 `./scripts/verify.sh --all`，记录基线测试数与门禁结果（无头门禁全绿，227 测试；`--ui` 因本机 crates 镜像 403 无法本地执行，改由 CI 验证）
  - [x] SubTask 0.3: 确认基线包含 `.trae/specs/optimize-from-minimax-code/`、`scripts/verify.sh`、`.github/workflows/ci.yml` 与契约层模块

- [x] Task 1: 契约层纯函数（`ocean-core`，不依赖 ACP/UI）
  - [x] SubTask 1.1: 新增 worker 报告解析：`WorkerReport { state, summary, question, question_for }`、`parse_report`（识别 `OCEAN_REPORT` 块；状态常量集合 `progress|waiting|ready|blocked|failed|dropped`；摘要截断到 600 字符；问题恰好一个；来源指针可选）；旧标记解析保持不变
  - [x] SubTask 1.2: 新增 Attention 类型与事件（`Attention { task_id, question, question_for }`、`Event::Attention`）与 `TaskState` 的"等待人"变体（serde 兼容旧 `tasks.json`）
  - [x] SubTask 1.3: 新增进展信号解析 `parse_progress`（`PROGRESS: yes|no` + 原因 `stalled|drifted`）
  - [x] SubTask 1.4: 新增注入预算纯函数：预算常量（briefing 1,500 / 上下文块 4,000 / 报告摘要 600）、`clamp_block(text, max) -> { text, truncated, pointer }`、读指针渲染
  - [x] SubTask 1.5: 漂移测试：断言模板中的标记、状态集合与字段名与解析器常量一致（常量与 `contract_tokens()` 由本任务提供，模板侧断言在 Task 2）
  - [x] SubTask 1.6: 单元测试覆盖以上全部（含旧标记兼容、截断保留指针、非法状态与多问题拒绝）

- [x] Task 2: 提示词改造（`ocean-core/prompts/*.md` + `src/prompts.rs`）
  - [x] SubTask 2.1: `orchestrator.md`：只路由——只转发原始目标与路由事实（角色、写路径、批次、依赖），禁止新增实现方案/验收标准/检查清单，禁止读代码与详细日志、禁止替子智能体解决阻塞；计划 JSON 字段不变
  - [x] SubTask 2.2: `coder.md` / `docs.md`：结构化报告块与六种状态语义；需要人时只问**一个**具体问题并给出问题来源；重试时先核对现场（目录、git 历史、已有产物）的 recovery note；渲染顺序改为固定模板在前、动态块在后
  - [x] SubTask 2.3: `verifier.md`：新增 `PROGRESS: yes|no` 与 `stalled|drifted` 原因；偏离目标判定；保留 verdict 文法、brief 性质声明与 Deliverable Gate
  - [x] SubTask 2.4: `prompts.rs`：新增报告/进展/恢复说明常量与渲染入口，接入注入预算；保持既有不变量（coder/docs 不得含 verdict schema 串与 `passed`/`issues`；`OCEAN_FINAL_REPLY` 只出现在最终回复指令）
  - [x] SubTask 2.5: 测试更新与新增（orchestrator 禁令断言、报告块渲染、缓存友好顺序、预算截断）

- [x] Task 3: mock 智能体适配（`ocean-mock-agent`）
  - [x] SubTask 3.1: 支持报告块输出与新指令（如 `MOCK:report=<state>`、`MOCK:question=<text>`、`MOCK:progress=no`、`MOCK:drift`、`MOCK:dropped`、`MOCK:failed`）
  - [x] SubTask 3.2: 保持既有指令、最终回复门与校验判定规则不回归
  - [x] SubTask 3.3: 更新并新增测试（进程内 + stdio）

- [x] Task 4: 编排器改造（`ocean-orchestrator`）
  - [x] SubTask 4.1: 报告状态机：`ready` → 最终回复门与校验；`progress` → 继续追问并计探测次数；`blocked` → 既有三轮审计；`failed` → 失败并记录原因；`dropped` → 静默结束不重试不告警；无报告块时沿用旧标记
  - [x] SubTask 4.2: Attention 队列与恢复：`waiting` 进入等待人状态并广播 Attention 事件；回答写入任务会话并出现在下一次尝试的 briefing；新增 `attention_policy`（`wait` 默认 / `fail` / `continue`）与相关配置
  - [x] SubTask 4.3: 进展判定：无实质进展连续达到阈值（默认 2）→ `paused(no_substantive_progress)`；`drifted` → `drifted_from_objective`；与既有缺口指纹熔断并列
  - [x] SubTask 4.4: 注入预算接入：briefing、上下文块、报告摘要按预算截断并附读指针
  - [x] SubTask 4.5: 瞬时故障退避重试（最多 3 次；启动失败不自动重试；同类问题连续 3 次才上报系统问题）
  - [x] SubTask 4.6: 重试注入 recovery note
  - [x] SubTask 4.7: 事件与摘要扩展（Attention 事件；`TaskSummary` 增加 `awaiting_human` 与 `question`；未新增 `Event::Progress`，进展通过 verdict 与终止原因体现）
  - [x] SubTask 4.8: 集成测试更新与新增（六种状态、Attention 恢复、三种 attention_policy、无进展熔断、drift、瞬时重试、recovery note）

- [x] Task 5: ACP 层（`ocean-acp`）
  - [x] SubTask 5.1: `AcpError` 增加瞬时故障判定（连接重置、超时、429、5xx、供应商错误）
  - [x] SubTask 5.2: 确认权限拒绝理由回传与记录覆盖所有拒绝路径
  - [x] SubTask 5.3: 单元测试

- [x] Task 6: CLI 与界面（`ocean-cli`、`ocean-ui`）
  - [x] SubTask 6.1: CLI：默认只打印需要人决策的项与失败项，其余折叠为计数摘要，`--verbose` 打印全部；新增回答 Attention 的入口与 `--attention` 策略；展示新终态原因（`paused(no_substantive_progress)`、`drifted_from_objective`、`dropped`、等待人）
  - [x] SubTask 6.2: UI：顶部"需要你"区域（Attention 问题、失败与阻塞），健康任务折叠为紧凑行；任务卡片的 steps 列表（由事件流派生，默认折叠）；权限请求展示工具名与精确参数、拒绝理由可见；新增状态标签与回答输入
  - [x] SubTask 6.3: 测试更新（保持无窗口可测）

- [x] Task 7: 门禁与守卫
  - [x] SubTask 7.1: 预算守卫测试纳入 `scripts/verify.sh`（`crates/ocean-core/tests/budget_guard.rs`，记录基线注入字符数，增长即失败）
  - [x] SubTask 7.2: 漂移测试纳入同一门禁（`prompts::tests::the_templates_agree_with_the_contract_tokens`）
  - [x] SubTask 7.3: 本地 `./scripts/verify.sh` 全绿（元断言观测 312 个测试）

- [x] Task 8: 文档、提交推送与 CI 全绿
  - [x] SubTask 8.1: Tier A 索引同步（`AGENTS.md`、六个 crate 的 `INDEX.md`）与 `README.md`（新行为、DeepSeek 归属、tucano 仅思路借鉴、预算与漂移守卫）
  - [x] SubTask 8.2: 提交到 `trae/agent-deepseek-superagent` 并推送
  - [x] SubTask 8.3: 创建 PR（base 为 `trae/agent-ASBP2p`，只含本次增量）
  - [x] SubTask 8.4: 观察 CI；任何 job 失败则定位修复、重新提交推送，直至全部全绿

- [x] Task 9: Attention 恢复的持久化播种（Task 6 暴露的缺口）
  - [x] SubTask 9.1: `Orchestrator::answer()` 在内存任务为空时从 `ProjectStore` 载入持久化任务；只恢复被回答的那一个任务（单任务执行），不受其它未完成任务或未满足依赖影响；结束后持久化 `tasks.json`
  - [x] SubTask 9.2: 移除 `ocean-cli` 与 `ocean-ui` 里"重放持久化快照 + 守卫"的绕过实现，改为调用新行为
  - [x] SubTask 9.3: 测试：全新进程回答被停放的任务并完成；其它未完成任务保持原状；活跃 run 中回答仍走重新排队；CLI `ocean answer` 在存在其它未完成任务时可用

- [x] Task 10: 权限请求展示精确参数（验收 FAIL 项）
  - [x] SubTask 10.1: 查清 ACP SDK 权限请求里可用的工具名与参数来源（权限请求的 `tool_call` 自带 `name` 与 `rawInput`，无需 `session/update` 回退）
  - [x] SubTask 10.2: `PermissionRecord` 增加工具名与参数（原始输入）字段并填充；保持拒绝理由与既有行为不变
  - [x] SubTask 10.3: UI 权限行展示工具名与参数（超长截断、可展开）；CLI 在 `--verbose` 下打印；测试覆盖提取与渲染
  - [x] SubTask 10.4: 编排器 `log_permissions` 把 `tool_name` 与 `arguments` 写入任务会话日志；脚本化权限 agent 补发 `name` 与 `rawInput`，端到端验证 UI/CLI 能读到参数

# Task Dependencies
- Task 0 是所有任务的前置（基线与分支）
- Task 1 是 Task 2–6 的前置（契约与纯函数）
- Task 2 与 Task 3 依赖 Task 1，二者可并行
- Task 4 依赖 Task 1、2、3
- Task 5 依赖 Task 1，可与 Task 4 并行
- Task 6 依赖 Task 1 与 Task 4（Attention、进展信号与新终态来自编排器）
- Task 7 依赖 Task 2–6
- Task 8 依赖 Task 7

# 协作与约束
- 允许并行多智能体协作，但**同一 crate 的 `Cargo.toml` 与 `lib.rs` 只由一个 agent 修改**；跨 crate 不要顺手改代码。
- 参考资料：`/tmp/ocean-notes/deepseek-super-agent.md`、`/tmp/ocean-notes/tucano-digest.md`；若文件缺失，按本 spec 与 `deepseek-ai/dsh-superagent-prototype` 原文重建。
- 未经用户明确要求不执行 git 写命令；本 spec 的 Task 8 已获授权提交、推送并创建 PR。
- 机器为 2 核 / 3G：逐个 crate 串行跑测试；测试必须根目录单次 `cargo test --locked`（避免嵌套 cargo 抢 target 目录）。
- 提示词归属：改编自 DeepSeek 原型（MIT）的段落必须保留出处声明；tucano（Apache-2.0）只借鉴思路，不复制代码。
