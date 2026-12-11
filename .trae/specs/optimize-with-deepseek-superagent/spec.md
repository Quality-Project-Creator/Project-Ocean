# 借鉴 DeepSeek Super-agent 优化 Project Ocean Spec

## Why
DeepSeek Harness 团队的 Super-agent 设计（文章《Super-agent 设计探索》+ 开源原型 `deepseek-ai/dsh-superagent-prototype`，MIT）与本项目理念相近，并在官方消融实验中证明了三点：主会话只路由不执行（自己干活会把 p95 从 15.7 分钟拖到 29.5 分钟）、子代理用结构化报告而非自由文本汇报状态、长跑系统必须由外部控制循环判断"有无实质进展"而非只看进程存活。Project Ocean 已具备独立 verifier、verdict 文法与熔断，但主智能体仍在替子智能体写实现计划、子智能体状态仍靠零散标记、缺少"等待人回答"的结构化通道、界面与命令行也未按"人的注意力预算"组织。

## What Changes
- 主智能体（orchestrator）改为**只路由**：只转发原始目标与路由事实（角色、写路径、批次、依赖），禁止新增实现方案、验收标准、检查清单，禁止读代码/日志或替子智能体解决阻塞。
- 子智能体改为**结构化报告**：`OCEAN_REPORT` 块（状态 `progress | waiting | ready | blocked | failed | dropped` + ≤600 字符摘要 + 可选**恰好一个**具体问题 + 可选问题来源指针），并新增 **Attention 队列**（等待人回答的问题）与"回答后恢复任务"的通道；旧的完成标记、blocked、ROLE_MISMATCH 解析保持兼容。
- 校验者 verdict 增加**实质进展信号**（`PROGRESS: yes|no` + 原因 `stalled|drifted`），编排器新增"无实质进展"熔断与"偏离目标"失败原因，与既有缺口指纹熔断并列。
- 注入子智能体的内容施加 **Inline & Spill 预算**：briefing ≤1,500 字符、项目上下文块 ≤4,000 字符、报告摘要 ≤600 字符，超限截断并附读指针；新增预算守卫测试（注入量增长即失败）。
- 界面与命令行按**注意力预算**重排：默认先回答"现在有需要我的吗"（Attention / 失败 / 阻塞置顶，健康任务折叠），任务卡片提供由事件流派生的 steps 列表，权限请求展示精确参数与拒绝理由，CLI 文本输出默认只打印需要人决策的项。
- 韧性：ACP 错误区分**瞬时故障**（退避重试最多 3 次；启动失败不自动重试；同类问题连续 3 次才上报系统问题），重试注入 **recovery note**（先核对目录、git 历史与已有产物再重复外部动作）。
- 提示词渲染改为**缓存友好顺序**（固定模板在前、动态块在后），并新增"模板标记与解析器常量一致"的漂移测试。
- **BREAKING**：新增 `TaskState` 变体（等待人）、`Event` 变体（Attention / Progress）、子智能体报告契约与 verdict 的 progress 行；旧会话记录仍可读，但不再产生新的旧式状态流转。

## Impact
- Affected specs: `build-project-ocean-mvp`、`optimize-from-minimax-code`（修改其"角色提示词""完成确认循环""校验智能体自动审核"三项能力）
- Affected code:
  - `crates/ocean-core/src/{domain.rs,events.rs,prompts.rs,context.rs}` + 新增报告/预算纯函数模块、`crates/ocean-core/prompts/{orchestrator,coder,verifier,docs}.md`
  - `crates/ocean-orchestrator/src/{engine.rs,types.rs}`、`tests/orchestration.rs`
  - `crates/ocean-acp/src/{error.rs,permission.rs}`
  - `crates/ocean-mock-agent/src/{directives.rs,server.rs,tests.rs}`
  - `crates/ocean-cli/src/main.rs`、`crates/ocean-ui/src/{state.rs,app.rs}`
  - `scripts/verify.sh`（纳入预算守卫与漂移测试）
  - Tier A 索引 `AGENTS.md` 与各 crate `INDEX.md`；`README.md`
- 参考资料（实现时优先读取）：
  - `/tmp/ocean-notes/deepseek-super-agent.md`（官方文章与原型文档摘要、原文引用、P0/P1/P2 映射）
  - `/tmp/ocean-notes/tucano-digest.md`（tucano 摘要；仅借鉴界面呈现与预算守卫思路）
- 许可：DeepSeek 原型为 MIT，改编的提示词必须保留出处声明；tucano 为 Apache-2.0，**只借鉴思路，不复制代码**。

## 假设（用户未确认，按推荐默认执行）
- **基线**：上一轮 minimax-code 优化与 CI 位于远端 `origin/trae/agent-ASBP2p`（PR #1 仍未合并），本地当前分支 `trae/agent-yKFVUN` 是 MVP 基线。本次在该远端分支之上开发：新建分支 `trae/agent-deepseek-superagent`。
- **交付**：提交、推送，创建 PR（base 为 `trae/agent-ASBP2p`，只包含本次增量），在 PR 上把 CI 迭代到全绿后停止，由用户决定合并顺序。
- **tucano**：仅作为界面呈现与预算守卫的次要参考，不引入其聊天式多智能体、MCP 网关或任何代码。

## ADDED Requirements

### Requirement: 主智能体只路由
系统 SHALL 让主智能体只做分派，不执行具体工作，也不替子智能体制定实现计划。
#### Scenario: 计划只含路由事实
- **WHEN** 主智能体产出任务计划
- **THEN** 每个任务的提示词只转述原始目标并给出路由事实（角色、写路径、批次、依赖），不得新增实现方案、验收标准、检查清单或技术选型
#### Scenario: 不越界
- **WHEN** 主智能体被要求阅读代码、查看详细日志或自行解决子智能体的阻塞
- **THEN** 提示词明确禁止这些行为，并要求把问题交回子智能体或其报告

### Requirement: 结构化子智能体报告
系统 SHALL 让子智能体以结构化报告汇报状态，并保留旧标记的兼容性。
#### Scenario: 报告解析
- **WHEN** 子智能体回复中含 `OCEAN_REPORT` 块（状态 + 摘要 + 可选问题 + 可选问题来源）
- **THEN** 系统解析出状态、摘要（截断到 600 字符）、问题与来源；状态取值限于 `progress | waiting | ready | blocked | failed | dropped`
#### Scenario: 状态流转
- **WHEN** 报告状态分别为 `ready` / `progress` / `blocked` / `failed` / `dropped`
- **THEN** `ready` 进入最终回复门与校验；`progress` 继续追问并计入探测次数；`blocked` 走既有三轮阻塞审计（安全/策略拒绝立即失败）；`failed` 任务失败并记录原因；`dropped` 任务静默结束、不重试、不告警
#### Scenario: 旧标记兼容
- **WHEN** 回复中没有报告块
- **THEN** 现有的完成标记、blocked 标记与 ROLE_MISMATCH 解析继续生效

### Requirement: Attention 队列与恢复
系统 SHALL 把"等待人回答"做成结构化问题队列，并支持回答后恢复任务。
#### Scenario: 等待人
- **WHEN** 子智能体报告状态为 `waiting` 并给出恰好一个具体问题
- **THEN** 任务进入"等待人"状态，问题进入 Attention 队列并携带任务 id 与来源指针，同时广播 Attention 事件
#### Scenario: 回答后恢复
- **WHEN** 用户在 CLI 或界面回答了某个 Attention 问题
- **THEN** 系统把答案写入该任务的会话记录并恢复任务，答案出现在下一次尝试的 briefing 中
#### Scenario: 无人值守策略
- **WHEN** 运行配置为无人值守（`attention_policy` 为 `fail` 或 `continue`）
- **THEN** `fail` 立即把任务判为阻塞失败；`continue` 把它当作 `progress` 继续追问，超过上限后失败；默认策略为 `wait`

### Requirement: 实质进展判定
系统 SHALL 以"是否取得实质进展"作为独立于进程存活与缺口指纹的判定信号。
#### Scenario: 进展信号
- **WHEN** 校验者回复 verdict
- **THEN** 回复中包含一行 `PROGRESS: yes` 或 `PROGRESS: no`；为 `no` 时必须给出原因（`stalled` 或 `drifted`）
#### Scenario: 无进展熔断
- **WHEN** 同一任务连续达到配置次数（默认 2）被判为无实质进展
- **THEN** 任务以 `paused(no_substantive_progress)` 失败并停止重试
#### Scenario: 偏离目标
- **WHEN** 校验者判定原因为 `drifted`
- **THEN** 任务以 `drifted_from_objective` 失败，不再重试

### Requirement: 注入预算与读指针
系统 SHALL 对注入子智能体的内容施加预算，超限时截断并给出读指针。
#### Scenario: 预算
- **WHEN** 系统组装子智能体首条消息
- **THEN** briefing 不超过 1,500 字符、项目上下文块不超过 4,000 字符、报告摘要不超过 600 字符
#### Scenario: 截断与指针
- **WHEN** 某块超出预算
- **THEN** 系统截断该块并附读指针（文件路径、会话记录路径或任务 id），使子智能体可以按需读取完整内容
#### Scenario: 预算守卫
- **WHEN** 提示词或上下文块的注入量相对基线增长
- **THEN** 预算守卫测试失败，阻止注入量无声膨胀

### Requirement: 注意力优先的呈现
系统 SHALL 让界面与命令行默认以"需要人处理"为中心。
#### Scenario: 界面
- **WHEN** 用户打开任务看板
- **THEN** 顶部是"需要你"区域（Attention 问题、失败与阻塞任务），健康运行中的任务折叠为紧凑行；任务卡片提供由事件流派生的 steps 列表（默认折叠）
#### Scenario: 权限请求
- **WHEN** 智能体发起权限请求
- **THEN** 界面展示工具名与精确参数；被拒绝时拒绝理由回传给智能体并可见
#### Scenario: 命令行
- **WHEN** 用户以默认模式运行 CLI
- **THEN** 文本输出只打印需要人决策的项与失败项，其余折叠为计数摘要；`--verbose` 打印全部

### Requirement: 瞬时故障与恢复
系统 SHALL 区分瞬时故障与真实失败，并在重试时要求先核对现场。
#### Scenario: 瞬时重试
- **WHEN** ACP 层发生瞬时故障（连接重置、超时、429、5xx、供应商错误）
- **THEN** 系统退避重试最多 3 次；子进程启动失败不自动重试；同类问题连续 3 次才上报为系统问题
#### Scenario: recovery note
- **WHEN** 任务进入重试
- **THEN** 注入的 briefing 含 recovery note：先核对目录、git 历史与已有产物，再重复任何外部动作

### Requirement: 提示词缓存友好与漂移测试
系统 SHALL 保持提示词前缀稳定，并防止模板与解析器约定漂移。
#### Scenario: 渲染顺序
- **WHEN** 系统渲染任一角色提示词
- **THEN** 固定模板段落在前，动态块（briefing、上下文、问题、恢复说明）在后
#### Scenario: 漂移测试
- **WHEN** 模板中的标记、状态集合或字段名与解析器常量不一致
- **THEN** 漂移测试失败

## MODIFIED Requirements

### Requirement: 角色提示词
原实现：四类模板 + 占位符渲染；orchestrator 负责把目标拆成带实现细节的任务；coder/docs 用完成标记、blocked 标记与 ROLE_MISMATCH 汇报。
现实现：orchestrator 改为只路由（禁止实现计划、验收标准、读代码与代解阻塞）；coder/docs 以结构化报告汇报（保留旧标记兼容），并遵守提问只问一个具体问题、重试先核对现场；verifier 增加实质进展信号与偏离判定；所有模板采用缓存友好顺序并保留归属声明。

### Requirement: 完成确认循环（GOAL）
原实现：检查完成标记，未上报则按间隔追问，直到上报完成、达到探测上限或超时；含重复回复熔断、最终回复门与 blocked 审计。
现实现：保留上述全部；追问依据从"是否出现完成标记"扩展为"报告状态"，新增 `waiting`（进入 Attention 队列并可恢复）、`failed`、`dropped` 三种终态路径；`progress` 计入探测次数。

### Requirement: 校验智能体自动审核
原实现：`VERDICT: PASS|FAIL|PARTIAL` 严格文法 + 一次 schema 重试 + 缺口回灌 + 缺口指纹熔断 + 有界证据索引 + 角色工具天花板。
现实现：保留上述全部；verdict 附带 `PROGRESS: yes|no` 与原因，新增无实质进展熔断与偏离目标失败原因。

### Requirement: 上下文注入
原实现：注入 `.ocean/AGENTS.md` 与相关模块 `INDEX.md`，校验者输入为有界证据索引（14,000 / 16,000 字符上限）。
现实现：保留校验者证据索引；worker 侧新增 briefing、上下文块与报告摘要的预算、截断与读指针，并新增预算守卫测试。

### Requirement: 界面与命令行输出
原实现：看板展示任务卡片（角色、状态、输出流、文件锁）、父任务报告；CLI 打印事件与摘要。
现实现：按注意力预算重排（"需要你"优先、健康折叠、steps 列表、权限参数与拒绝理由、CLI 默认只打印需人决策项与失败项）。

## REMOVED Requirements
无。

## 范围外
- 事件驱动架构（Source / Trigger / Thread / 订阅直通）与常驻运行模式。
- 每任务 git worktree 隔离（保留文件写租约作为冲突隔离手段）。
- observe / shadow 模式、策略版本化与准入表。
- 提示词分层 override 与基准漂移面板、链式召回（稳定对象 ID 引用图）。
- 后台作业槽位与"turn 结束才结算"、保留给人的并发槽。
- 按角色选模型（`AgentAssignment` 已支持按角色指定 agent）。
- 独立 Watchdog 会话巡检（本轮只做校验者的进展信号与熔断）。
- tucano 的聊天式多智能体、org chart 委派、MCP 网关与任何代码。
