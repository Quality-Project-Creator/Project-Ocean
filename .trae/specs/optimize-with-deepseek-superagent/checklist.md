# Checklist

> 验收记录：无头门禁 `./scripts/verify.sh` 退出 0（fmt / clippy `-D warnings` / build / test，元断言观测 317 个测试）；`ocean-ui` 33 个测试通过（需独立 `CARGO_HOME` 直连 crates.io，本机默认镜像 403）；PR #2 的 `headless gates` 与 `ocean-ui check` 在 push 与 pull_request 两次运行中全部通过。逐项验收：42 项中 35 PASS、1 FAIL（已修复并复验）、6 项受环境限制无法完全观测。

## 基线
- [x] 分支 `trae/agent-deepseek-superagent` 基于 `origin/trae/agent-ASBP2p`；基线无头门禁通过（227 测试），`--all` 的 UI 检查在本机默认镜像下无法执行，由 CI 验证
- [x] 基线包含上一轮的契约层模块、`scripts/verify.sh`、`.github/workflows/ci.yml` 与 `.trae/specs/optimize-from-minimax-code/`

## 主智能体只路由
- [x] orchestrator 提示词明确：只转发原始目标与路由事实（角色、写路径、批次、依赖）
- [x] orchestrator 提示词禁止新增实现方案、验收标准、检查清单与技术选型
- [x] orchestrator 提示词禁止读代码、查看详细日志与替子智能体解决阻塞
- [x] 计划 JSON 契约字段未变，且有测试断言上述禁令存在

## 结构化报告
- [x] 存在 `OCEAN_REPORT` 报告块解析，状态集合为 `progress | waiting | ready | blocked | failed | dropped`
- [x] 摘要截断到 600 字符；问题恰好一个，多于一个或缺失时按规则处理
- [x] 六种状态在编排器中的流转符合 spec（ready→最终回复门与校验；progress→追问并计探测；blocked→三轮审计；failed→失败；dropped→静默结束）
- [x] 无报告块时，完成标记、blocked 标记与 ROLE_MISMATCH 解析仍然生效
- [x] 报告解析有单元测试，非法状态与超长摘要被正确处理

## Attention
- [x] `waiting` 使任务进入"等待人"状态，问题进入 Attention 队列并携带任务 id 与来源指针
- [x] 广播 Attention 事件；CLI 已验证可列出待答问题，UI 有代码与逻辑测试但**窗口从未渲染**
- [x] 回答后任务恢复，答案写入会话记录并出现在下一次尝试的 briefing；`answer()` 可从持久化状态播种并只恢复被回答的任务
- [x] `attention_policy` 支持 `wait`（默认）/ `fail` / `continue`，且三种策略都有测试
- [x] 新增 `TaskState` 变体与 `Event` 变体后，旧 `tasks.json` 仍可反序列化

## 实质进展判定
- [x] verifier 提示词要求 `PROGRESS: yes|no`，为 `no` 时给出 `stalled` 或 `drifted`
- [x] 连续达到阈值（默认 2）无实质进展 → 任务以 `paused(no_substantive_progress)` 失败
- [x] `drifted` → 任务以 `drifted_from_objective` 失败且不再重试
- [x] 进展判定与既有缺口指纹熔断、重复回复熔断互不干扰

## 注入预算与读指针
- [x] briefing ≤1,500 字符、上下文块 ≤4,000 字符、报告摘要 ≤600 字符
- [x] 超限块被截断并附读指针（文件路径、会话记录路径或任务 id）
- [x] 预算守卫测试存在，且注入量相对基线增长会让测试失败（已用"给模板加 1 字符"实证）
- [x] 提示词渲染顺序为固定模板在前、动态块在后

## 注意力优先的呈现
- [x] UI 顶部有"需要你"区域（Attention、失败、阻塞），健康任务折叠为紧凑行 —— 逻辑与单测齐备，**未渲染验证**
- [x] 任务卡片提供由事件派生、不落库的 steps 列表（默认折叠）—— 同上，未渲染验证
- [x] 权限请求展示工具名与精确参数，拒绝理由可见并回传给智能体（`PermissionRecord.tool_name` / `arguments` 取自权限请求的 `name` 与 `rawInput`；会话日志已带上这两个字段；真实智能体是否填写这两个字段未验证）
- [x] CLI 默认只打印需要人决策的项与失败项，其余为计数摘要；`--verbose` 打印全部；`--json` 保持完整
- [x] 新终态原因（`paused(no_substantive_progress)`、`drifted_from_objective`、`dropped`、等待人）在 CLI 已验证可见；UI 有标签与单测，未渲染验证

## 韧性与恢复
- [x] `AcpError` 具备瞬时故障判定（连接重置、超时、429、5xx、供应商错误）与 `kind()`
- [x] 瞬时故障退避重试最多 3 次；启动失败不自动重试；同类问题连续 3 次才上报系统问题
- [x] 重试时注入 recovery note（先核对目录、git 历史与已有产物）

## 提示词与漂移
- [x] coder/docs 提示词仍不含 verdict schema 串与 `passed` / `issues` / `PROGRESS`；`OCEAN_FINAL_REPLY` 只出现在最终回复指令
- [x] 漂移测试断言模板标记、状态集合与解析器常量一致
- [x] 改编自 DeepSeek 原型的段落保留出处与 MIT 声明；未复制 tucano 代码

## mock 智能体
- [x] 支持报告块与新指令（report / question / question_for / progress / progress_reason）
- [x] 既有指令、最终回复门与校验判定不回归，进程内与 stdio 测试全绿

## 门禁、文档与交付
- [x] 预算守卫与漂移测试纳入 `scripts/verify.sh`（随 `cargo test --locked` 执行，脚本注释已点名）
- [x] 本地 `./scripts/verify.sh` 全绿（317 测试）；`--all` 的 UI 检查受本机镜像限制，由 CI 与独立 `CARGO_HOME` 验证
- [x] `AGENTS.md` 与六个 crate 的 `INDEX.md` 已同步新契约、预算、状态与测试数；`README.md` 说明新行为与归属
- [x] 改动已提交到 `trae/agent-deepseek-superagent` 并推送，已创建 PR #2（base `trae/agent-ASBP2p`）
- [x] PR 上所有 CI job 全绿

## 已知限制与与 spec 的差异
- **没有 `Event::Progress`**：spec 的 BREAKING 列表提到 Attention / Progress 两个事件变体，实现只有 `Event::Attention`；进展通过 verdict 与终止原因体现。
- **无进展计数只作用于 FAIL / PARTIAL**：verdict 为 PASS 时 `PROGRESS: no (stalled)` 不触发暂停；`drifted` 无条件失败。
- **recovery note 注入每次 kickoff**，不只重试时（比 spec 更宽）。
- **`dropped` 没有新终态**：落在 `Cancelled` + reason `dropped: …`。
- **Attention 队列只在内存**：新进程靠 `seed()` 与会话日志中最后一条 `attention` 还原问题。
- **`ROLE_MISMATCH` 只在校验者回复上解析**（与基线一致）。
- **权限参数的真实来源未验证**：mock agent 不发权限请求，脚本化 agent 只发 `name` 与 `rawInput`；真实智能体若不填这两个字段，界面将只显示工具调用标题。
- **UI 从未渲染**（无显示环境）；**真实智能体链路**仍未验证。
