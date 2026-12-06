# 借鉴 minimax-code 深度优化 Project Ocean Spec

## Why
Project Ocean 的完成确认循环、校验结论契约与子智能体边界目前是自研的薄弱点：校验结论解析失败与"工作真的不合格"被混为一谈（会无意义地重跑 coder）、缺少"相同缺口反复出现"的熔断、子智能体提示词缺少统一的委派契约与 briefing 结构、校验者会吃到整份会话记录。`MiniMax-AI/minimax-code`（MIT）在同一问题上已有成熟答案（Goal 续跑契约、`VERDICT:` 严格文法、缺口指纹熔断、委派契约、有界证据索引），可直接改编落地；同时仓库目前没有任何 CI，需要一并建立并跑到全绿。

## What Changes
- 校验结论契约从 JSON `{"passed","issues"}` 升级为**单行 `VERDICT: PASS|FAIL|PARTIAL` + 严格文法**，并区分 `schema_error`（校验者没按格式回答）与真实不通过。
- 校验解析失败只重试**一次**校验者（附显式 schema 指令），两次都失败判 `schema_error`，**不重跑 coder**。
- 引入**缺口指纹熔断**（归一化后哈希，连续 5 次相同缺口 → `paused(no_progress)`）与**重复回复熔断**（连续 3 次相同回复 → `paused(no_progress_after_completion_claim)`）。
- FAIL/PARTIAL 的缺口以 `- ` bullet 列表回灌给下一次 coder 尝试；任务保持同一任务重试，不新建任务。
- 完成确认循环分层：kickoff 注入全量契约，后续追问只带短 hint，并按触发条件追加 no-progress nudge；coder 上报完成后进入**最终回复门**（不得再调工具、不得自称已验证、空回复只重试一次）。
- 新增 **blocked 协议**：coder 可上报 `OCEAN_TASK_BLOCKED: <blocker>`；同一阻塞连续 3 轮才判阻塞，安全/策略拒绝立即判阻塞。
- 所有子智能体提示词加入统一的**委派契约**段；编排器按**八要素 briefing** 组装子智能体首条消息。
- 校验者输入改为**有界证据索引**（带 `coverage.omittedContent` 声明与"索引不是完整证明"提示），不再喂整份会话记录。
- 校验者新增 **Deliverable Gate + `ROLE_MISMATCH` 早退**；编排器对校验会话施加**角色工具天花板**（拒绝写类权限请求）。
- 父任务报告改为结构化 `key: value` 行，并保留"文件变更仅为观测、不是安全边界"的免责；UI/CLI 展示同步。
- 新增 CI：`.github/workflows/ci.yml`（headless + ocean-ui 两个 job）+ 单一真源门禁脚本 `scripts/verify.sh`（含"测试步骤确实执行"的元断言）；修复 `cargo fmt` 与 `clippy::never_loop`。
- **BREAKING**：校验结论文本契约、mock 智能体的校验判定与输出、完成确认循环的轮次语义、提示词模板变量均发生变化，`.ocean/sessions/*.jsonl` 中历史校验记录仍可读但不再被新解析器接受为 verdict。

## Impact
- Affected specs: `build-project-ocean-mvp`（修改其"校验智能体自动审核""完成确认循环""角色提示词"三项能力）
- Affected code:
  - `crates/ocean-core/src/{domain.rs,prompts.rs,events.rs}`、`crates/ocean-core/prompts/{coder,verifier,docs,orchestrator}.md`
  - `crates/ocean-orchestrator/src/{engine.rs,types.rs}`、`crates/ocean-orchestrator/tests/orchestration.rs`
  - `crates/ocean-mock-agent/src/{directives.rs,server.rs,tests.rs}`、`tests/stdio.rs`
  - `crates/ocean-acp/src/permission.rs`（角色工具天花板接线）
  - `crates/ocean-cli/src/main.rs`、`crates/ocean-ui/src/{state.rs,app.rs}`（verdict 类型与父任务报告展示）
  - 新增 `scripts/verify.sh`、`.github/workflows/ci.yml`
  - Tier A 索引 `AGENTS.md` 与各 crate `INDEX.md`；`README.md`（归属声明与新行为）
- 参考资料（实现时优先读取，可能不在持久盘上，缺失则按本 spec 与 GitHub 原文重建）：
  - `/tmp/ocean-notes/minimax-code-digest.md`（minimax-code 提示词与设计摘要，含原文引用与 P0/P1/P2 映射）
  - `/tmp/ocean-notes/ci-state.md`（远端与 CI 现状、GPUI 系统库清单、风险）
- 许可：minimax-code 为 MIT，改编的提示词必须保留出处声明；不得引入其 `third_party/` 下的 Apache-2.0 / MPL-2.0 代码。

## 假设（用户未确认，按推荐默认执行）
- 范围 = P0 全部 + 精选 P1（完成提案最终回复门、追问分层、有界证据索引、角色工具天花板、父任务报告格式）；P2 与结构性 P1 不做。
- 交付 = 提交到当前分支 `trae/agent-ASBP2p` 并推送，创建 PR 到默认分支 `trae/agent-RJEZWk`，在 PR 上把 CI 迭代到全绿后停止，由用户决定是否合并。

## ADDED Requirements

### Requirement: 校验结论严格文法
系统 SHALL 要求校验者输出且仅输出一条可机械解析的 verdict 语句，并按严格文法解析。
#### Scenario: 正常解析
- **WHEN** 校验者回复中恰有一条 `VERDICT: PASS`（或 `FAIL` / `PARTIAL`），允许 Markdown 装饰（前置 `>`/`-`/`**`/反引号与尾随空白）
- **THEN** 系统解析出对应 verdict，并把 verdict 行从理由文本中剔除后落盘
#### Scenario: 文法违例
- **WHEN** 出现任一候选行无法解析、多条 verdict 行 token 不一致、或 token 之后的解释里出现其它大写 verdict token
- **THEN** 系统判为 `schema_error`，不产生 PASS/FAIL 结论

### Requirement: 校验解析失败只重试一次
系统 SHALL 在 verdict 解析失败时只重试校验者一次，并附显式 schema 指令。
#### Scenario: 一次重试成功
- **WHEN** 首次校验回复无合法 verdict，系统追加"上一条回复没有可解析的 verdict，请在本次重试中包含恰好一条 `VERDICT: <PASS|FAIL|PARTIAL>`"并重试，第二次合法
- **THEN** 任务按该 verdict 继续流转，coder 不被重跑
#### Scenario: 两次都失败
- **WHEN** 重试后仍无合法 verdict
- **THEN** 任务以 `schema_error` 失败，原因写明校验格式错误，且**不**重跑 coder

### Requirement: 缺口指纹熔断
系统 SHALL 对校验不通过的缺口集合做归一化指纹，并只在指纹相同时累加连击。
#### Scenario: 相同缺口反复出现
- **WHEN** 归一化（去首尾空白、压缩空白、去重、排序）后的缺口集合哈希连续 5 次相同
- **THEN** 任务停止重试并以 `paused(no_progress)` 失败
#### Scenario: 缺口发生变化
- **WHEN** 新一轮缺口集合的指纹与上一轮不同
- **THEN** 连击计数归零，继续重试

### Requirement: 重复回复熔断
系统 SHALL 在完成确认循环中检测重复回复并熔断。
#### Scenario: 连续重复回复
- **WHEN** 子智能体连续 3 次回复的归一化文本指纹相同
- **THEN** 系统停止追问，任务以 `paused(no_progress_after_completion_claim)` 失败

### Requirement: 缺口回灌
系统 SHALL 把校验者的缺口以 bullet 列表形式回灌给下一次 coder 尝试。
#### Scenario: FAIL 带 bullet
- **WHEN** 校验者返回 `VERDICT: FAIL` 且在 verdict 行之前列出 `- ` bullet
- **THEN** 系统提取最多 10 条、每条最多 500 字符的缺口，渲染进下一次 coder 尝试的输入；无 bullet 时把整段理由作为单条缺口
#### Scenario: PARTIAL
- **WHEN** 校验者返回 `VERDICT: PARTIAL`
- **THEN** 系统按"未达标"处理（回灌缺口并重试），但保留 PARTIAL 标签用于展示与统计

### Requirement: 完成提案最终回复门
系统 SHALL 在接受 coder 的完成上报后要求其写出最终回复，且不得自称已验证。
#### Scenario: 最终回复门
- **WHEN** coder 上报完成标记
- **THEN** 系统接受提案并发送一条最终回复指令：本回合不得再调用工具、写出最终摘要、**不得声称校验已通过**（自己跑过的检查只能表述为"我运行过的检查"）
#### Scenario: 空回复
- **WHEN** 最终回复为空
- **THEN** 系统只重试一次；第二次仍为空则不再重试，提案仍进入校验

### Requirement: 追问分层与 nudge
系统 SHALL 在 kickoff 注入全量契约，后续追问只带短提示，并按触发条件追加 nudge。
#### Scenario: 首次与后续追问
- **WHEN** 任务开始与后续每次追问
- **THEN** 首条消息包含完整契约；后续追问只包含一句 continuation hint，不重复目标与固定规则
#### Scenario: 重复回复 nudge
- **WHEN** 检测到最新回复与此前回复重复
- **THEN** 追问消息追加"你的最新回复与此前重复，不要再重复同一总结，重新检查证据并采取实质不同的下一步"

### Requirement: blocked 协议
系统 SHALL 允许子智能体上报阻塞，并按严格审计判定。
#### Scenario: 一般阻塞
- **WHEN** coder 上报 `OCEAN_TASK_BLOCKED: <blocker>`，且同一阻塞条件未连续出现 3 轮
- **THEN** 系统继续追问，不判定任务失败
#### Scenario: 阻塞阈值与安全例外
- **WHEN** 同一阻塞条件连续 3 轮出现
- **THEN** 任务以 blocked 失败；若阻塞原因为安全或策略拒绝，则立即判 blocked，不等待 3 轮

### Requirement: 子智能体委派契约
系统 SHALL 在每个子智能体提示词中包含统一的委派契约段。
#### Scenario: 契约内容
- **WHEN** 系统创建 coder / verifier / docs 子智能体
- **THEN** 提示词包含：不继承父会话上下文、不得再委派或创建其它任务、不得向最终用户提问（缺信息时返回确切阻塞点与父代理需要回答的最小问题）、只修改声明归属的文件、只使用本回合提供的工具、如实报告、对父代理而非用户作答

### Requirement: 八要素 briefing
系统 SHALL 按固定八要素组装子智能体首条消息。
#### Scenario: briefing 结构
- **WHEN** 编排器派发任务
- **THEN** 首条消息包含：目标与原因、相关事实与已排除路径、范围与文件归属、约束与禁止动作、交付物、验收标准、期望的回复格式与长度（第八要素为"期望回复格式与长度"）

### Requirement: 校验者有界证据索引
系统 SHALL 向校验者提供有界证据索引而非整份会话记录。
#### Scenario: 索引内容与上限
- **WHEN** 编排器组装校验输入
- **THEN** 输入包含目标摘要、完成声明、文件变更观测、最近消息尾部、以及 `coverage`（来源消息数、是否截断、被省略内容）；brief 上限 14,000 字符、整份校验提示上限 16,000 字符，超限时按"最近消息 → 命令与文件 → 基线引用 → 完成声明"逐级降级，仍超限则硬失败
#### Scenario: 索引性质声明
- **WHEN** 校验者收到 brief
- **THEN** 提示词明确说明"该 brief 是索引而非完整证明"，并声明被省略的内容；不可信数据（子智能体回复）不得进入系统级段落，嵌入 JSON 时转义 `<` / `>`

### Requirement: 角色边界与工具天花板
系统 SHALL 让校验者不能写文件，并支持角色不匹配早退。
#### Scenario: Deliverable Gate
- **WHEN** 校验任务要求写文件或超出校验职责
- **THEN** 校验者立即返回 `ROLE_MISMATCH: <原因>` 并建议改派；系统将该任务判为角色不匹配（不重试同一角色、不重跑 coder）
#### Scenario: 工具天花板
- **WHEN** 校验会话中的智能体发起写类权限请求
- **THEN** 系统按角色工具天花板（纯函数）拒绝该请求，并记录决策

### Requirement: 父任务报告格式
系统 SHALL 以结构化 `key: value` 行输出子任务报告，且不替父代理下结论。
#### Scenario: 报告内容
- **WHEN** 一个任务结束
- **THEN** 报告包含运行状态、请求角色、实际角色、模型 verdict、文件变更观测（变更文件列表 + 免责说明）、最终文本、错误信息
#### Scenario: 观测免责
- **WHEN** 报告包含文件变更观测
- **THEN** 必须原样保留免责语义：仅为尽力而为的观测，不是文件系统沙箱或安全边界；"未观测到变更"不能证明没有发生写入

### Requirement: 提示词归属声明
系统 SHALL 为改编自 minimax-code 的提示词保留出处与许可声明。
#### Scenario: 归属
- **WHEN** 提示词文件包含改编内容
- **THEN** 文件头部注明来源仓库 `MiniMax-AI/minimax-code` 与 MIT 许可，README 同步说明

### Requirement: CI 门禁
系统 SHALL 提供可本地复现的单一真源门禁与 GitHub Actions 工作流，并在推送分支上全绿。
#### Scenario: 门禁单一真源
- **WHEN** 开发者或 CI 执行 `scripts/verify.sh`
- **THEN** 按序执行 `cargo fmt --check` → `cargo clippy --locked --all-targets -- -D warnings` → `cargo build --locked` → `cargo test --locked`（根目录单次调用）→ 可选 `cargo check -p ocean-ui --locked`；任一步失败即整体失败
#### Scenario: 元断言
- **WHEN** 门禁脚本执行完毕
- **THEN** 脚本断言测试步骤确实执行且测试数量非零，否则判失败（防止门禁被静默跳过）
#### Scenario: 工作流
- **WHEN** 推送任意分支或创建 PR
- **THEN** `headless` job（ubuntu-24.04、工具链钉 1.92.0、含 rustfmt 与 clippy、启用缓存）运行门禁脚本；`ocean-ui` job 安装 GPUI 系统库后执行 `cargo check -p ocean-ui --locked`
#### Scenario: 全绿
- **WHEN** 本次改动推送到分支并创建 PR
- **THEN** 所有 job 通过；若失败则修复后重新推送，直至全绿

## MODIFIED Requirements

### Requirement: 校验智能体自动审核
原实现：校验者回复 JSON `{"passed": bool, "issues": [...]}`，解析失败一律判不通过并重跑 coder。
现实现：改为 `VERDICT: PASS|FAIL|PARTIAL` 严格文法；解析失败只重试校验者一次并判 `schema_error`（不重跑 coder）；不通过时提取 bullet 缺口回灌下一次 coder 尝试，并受缺口指纹熔断与重试上限约束；校验者输入改为有界证据索引；校验会话施加角色工具天花板。

### Requirement: 完成确认循环（GOAL）
原实现：每次提示后检查完成标记，未上报则等待 `probe_interval` 后继续追问，直到上报完成、达到 `max_probes` 或超时。
现实现：保留"必须由子智能体主动上报完成"这一核心；追问消息分层（kickoff 全量契约 + 后续短 hint + 重复回复 nudge）；新增重复回复熔断；新增最终回复门（不得自称已验证、空回复只重试一次）；新增 blocked 协议与严格阻塞审计。

### Requirement: 角色提示词
原实现：四类模板（orchestrator / coder / verifier / docs）+ 占位符渲染；coder 含改造版 Superpowers 与 Ponytail 规则、要求产出 `AGENTS.md` 与模块 `INDEX.md`。
现实现：保留上述全部；新增统一的委派契约段、verifier 的 `VERDICT` 文法与逐条需求完成审计、verifier 的 Deliverable Gate、coder 的 blocked 协议与最终回复门约束、八要素 briefing 变量、归属声明。

## REMOVED Requirements
无。

## 范围外
- 新增 explorer 角色；权限模型重写；上下文压缩模块；Plan Mode 判据；任务清单工具；记忆分层。
- 校验者的 per-run token/turn 硬上限。
- "无新工具进展" nudge（需要转发 tool call 事件，当前 ACP 客户端只转发 `agent_message_chunk`）。
- 事件驱动唤醒（当前完成确认依赖追问，不属于状态轮询）。
- 代码评审 XML 输出契约与评审校准清单。
