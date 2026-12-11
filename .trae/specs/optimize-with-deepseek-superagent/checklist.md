# Checklist

## 基线
- [ ] 分支 `trae/agent-deepseek-superagent` 基于 `origin/trae/agent-ASBP2p`，且基线门禁 `./scripts/verify.sh --all` 通过
- [ ] 基线包含上一轮的契约层模块、`scripts/verify.sh`、`.github/workflows/ci.yml` 与 `.trae/specs/optimize-from-minimax-code/`

## 主智能体只路由
- [ ] orchestrator 提示词明确：只转发原始目标与路由事实（角色、写路径、批次、依赖）
- [ ] orchestrator 提示词禁止新增实现方案、验收标准、检查清单与技术选型
- [ ] orchestrator 提示词禁止读代码、查看详细日志与替子智能体解决阻塞
- [ ] 计划 JSON 契约字段未变，且有测试断言上述禁令存在

## 结构化报告
- [ ] 存在 `OCEAN_REPORT` 报告块解析，状态集合为 `progress | waiting | ready | blocked | failed | dropped`
- [ ] 摘要截断到 600 字符；问题恰好一个，多于一个或缺失时按规则处理
- [ ] 六种状态在编排器中的流转符合 spec（ready→最终回复门与校验；progress→追问并计探测；blocked→三轮审计；failed→失败；dropped→静默结束）
- [ ] 无报告块时，完成标记、blocked 标记与 ROLE_MISMATCH 解析仍然生效
- [ ] 报告解析有单元测试，非法状态与超长摘要被正确处理

## Attention
- [ ] `waiting` 使任务进入"等待人"状态，问题进入 Attention 队列并携带任务 id 与来源指针
- [ ] 广播 Attention 事件；CLI 与 UI 都能列出待回答问题
- [ ] 回答后任务恢复，答案写入会话记录并出现在下一次尝试的 briefing
- [ ] `attention_policy` 支持 `wait`（默认）/ `fail` / `continue`，且三种策略都有测试
- [ ] 新增 `TaskState` 变体与 `Event` 变体后，旧 `tasks.json` 仍可反序列化

## 实质进展判定
- [ ] verifier 提示词要求 `PROGRESS: yes|no`，为 `no` 时给出 `stalled` 或 `drifted`
- [ ] 连续达到阈值（默认 2）无实质进展 → 任务以 `paused(no_substantive_progress)` 失败
- [ ] `drifted` → 任务以 `drifted_from_objective` 失败且不再重试
- [ ] 进展判定与既有缺口指纹熔断、重复回复熔断互不干扰

## 注入预算与读指针
- [ ] briefing ≤1,500 字符、上下文块 ≤4,000 字符、报告摘要 ≤600 字符
- [ ] 超限块被截断并附读指针（文件路径、会话记录路径或任务 id）
- [ ] 预算守卫测试存在，且注入量相对基线增长会让测试失败
- [ ] 提示词渲染顺序为固定模板在前、动态块在后

## 注意力优先的呈现
- [ ] UI 顶部有"需要你"区域（Attention、失败、阻塞），健康任务折叠为紧凑行
- [ ] 任务卡片提供由事件派生、不落库的 steps 列表（默认折叠）
- [ ] 权限请求展示工具名与精确参数，拒绝理由可见并回传给智能体
- [ ] CLI 默认只打印需要人决策的项与失败项，其余为计数摘要；`--verbose` 打印全部
- [ ] 新终态原因（`paused(no_substantive_progress)`、`drifted_from_objective`、`dropped`、等待人）在 CLI 与 UI 可见

## 韧性与恢复
- [ ] `AcpError` 具备瞬时故障判定（连接重置、超时、429、5xx、供应商错误）
- [ ] 瞬时故障退避重试最多 3 次；启动失败不自动重试；同类问题连续 3 次才上报系统问题
- [ ] 重试时注入 recovery note（先核对目录、git 历史与已有产物）

## 提示词与漂移
- [ ] coder/docs 提示词仍不含 verdict schema 串与 `passed` / `issues`；`OCEAN_FINAL_REPLY` 只出现在最终回复指令
- [ ] 漂移测试断言模板标记、状态集合与解析器常量一致
- [ ] 改编自 DeepSeek 原型的段落保留出处与 MIT 声明；未复制 tucano 代码

## mock 智能体
- [ ] 支持报告块与新指令（report / question / progress / drift / dropped / failed）
- [ ] 既有指令、最终回复门与校验判定不回归，进程内与 stdio 测试全绿

## 门禁、文档与交付
- [ ] 预算守卫与漂移测试纳入 `scripts/verify.sh`
- [ ] 本地 `./scripts/verify.sh --all` 全绿
- [ ] `AGENTS.md` 与六个 crate 的 `INDEX.md` 已同步新契约、预算、状态与测试数；`README.md` 说明新行为与归属
- [ ] 改动已提交到 `trae/agent-deepseek-superagent` 并推送，已创建 PR（base `trae/agent-ASBP2p`）
- [ ] PR 上所有 CI job 全绿
