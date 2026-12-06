# Checklist

> 验收记录：本地 `./scripts/verify.sh --all` 退出 0（fmt / clippy / build / test / ocean-ui check，227 个测试通过，元断言观测到 12 行 result）；GitHub Actions 两次运行（push `47635353227`、pull_request `47635370338`）的 `headless gates` 与 `ocean-ui check` 全部通过；PR #1 已开向 `trae/agent-RJEZWk`。逐项验收：48 项中 46 项 PASS、0 项 FAIL、2 项受环境限制无法观测。

## 校验结论契约
- [x] 校验者提示词要求且仅要求一条 `VERDICT: PASS|FAIL|PARTIAL` 语句，并说明宿主会机械解析
- [x] 解析器容忍 Markdown 装饰，解析成功后把 verdict 行从理由中剔除再落盘（`gaps`/`issues` 取自剔除后的理由；`raw` 保留原文）
- [x] 任一候选行不可解析、多条 token 不一致、解释中出现其它大写 verdict token → `schema_error`
- [x] 解析失败只重试校验者一次并附显式 schema 指令；两次失败判 `schema_error` 且**不重跑 coder**
- [x] `VerificationResult` 仍提供 `passed` / `issues` / `raw`，CLI 与 UI 无需破坏性改动

## 缺口、熔断与重试
- [x] FAIL / PARTIAL 的 `- ` bullet 缺口被提取（最多 10 条、每条 500 字符，无 bullet 时整段为一条）并回灌下一次 coder 尝试
- [x] PARTIAL 按未达标处理并保留标签
- [x] 缺口集合归一化后指纹连续 5 次相同 → 任务以 `paused(no_progress)` 失败（集成测试用阈值 3 覆盖；默认 5 由配置默认值与单元测试覆盖）
- [x] 缺口指纹变化时连击计数归零
- [x] 完成确认循环中回复指纹连续 3 次相同 → `paused(no_progress_after_completion_claim)` 失败
- [x] 熔断阈值可通过配置项调整（默认 5 / 3）

## 完成确认循环
- [x] kickoff 注入全量契约，后续追问只带短 continuation hint
- [x] 检测到重复回复时追加 no-progress nudge
- [x] 接受完成提案后进入最终回复门：本回合不得再调工具、不得自称已验证
- [x] 最终回复为空只重试一次，第二次为空仍进入校验
- [x] 仍保留"必须由子智能体主动上报完成标记"这一核心不变量

## blocked 与角色边界
- [x] coder 可上报 `OCEAN_TASK_BLOCKED: <blocker>`；同一阻塞连续 3 轮才判 blocked
- [x] 安全/策略拒绝立即判 blocked
- [x] 校验者遇到需要写文件的任务立即返回 `ROLE_MISMATCH: <原因>`；系统判角色不匹配且不重跑 coder
- [x] 校验会话按角色工具天花板拒绝写类权限请求，并记录决策（宿主侧已用脚本化 ACP agent 端到端验证；真实智能体尚未发起过权限请求）
- [x] 角色工具天花板是 `ocean-core` 中的纯函数（不依赖 ACP）

## 委派契约与 briefing
- [x] coder / verifier / docs 提示词均含统一委派契约段（不继承父会话、不再委派、不向用户提问、只改归属文件、只用本回合工具、如实报告、对父代理作答）
- [x] 编排器按八要素组装子智能体首条消息（实现为 7 个小节 / 10 个字段，覆盖目标与原因、相关事实与已排除路径、范围与文件归属、约束与禁止动作、交付物、验收标准、期望回复格式与长度）
- [x] coder 提示词原有不变量未被破坏：TDD、系统化调试、完成前验证、Ponytail 纪律、渐进式索引规范、无人工确认

## 有界证据索引
- [x] 校验输入为证据索引而非整份会话记录，含目标摘要、完成声明、文件变更观测、最近消息尾部与 `coverage`
- [x] brief 上限 14,000 字符、整份校验提示上限 16,000 字符，超限按既定顺序逐级降级，仍超限则硬失败
- [x] 提示词声明"brief 是索引而非完整证明"并说明被省略内容
- [x] 不可信数据不进入系统级段落，嵌入 JSON 时转义 `<` / `>`

## 父任务报告
- [x] 报告为 `key: value` 行：运行状态、请求角色、实际角色、模型 verdict、文件变更观测、最终文本、错误信息
- [x] 文件变更观测保留免责语义（仅为观测、不是安全边界、未观测到变更不能证明未写入）
- [ ] 格式化器不替父代理下结论；CLI 与 UI 均展示该报告 —— **部分待人工验收**：CLI 已验证（打印与 `--json`、测试覆盖）；UI 只有视图模型与 23 个逻辑测试，窗口从未渲染

## 归属与许可
- [x] 改编自 minimax-code 的提示词文件头部注明来源仓库与 MIT 许可
- [x] README 同步说明归属；未引入其 `third_party/` 下的 Apache-2.0 / MPL-2.0 代码

## mock 智能体
- [x] 校验回复输出 `VERDICT:` 行与 `- ` bullet 缺口
- [x] 校验请求判定不再依赖 `passed` + `issues` 关键词，且不会误判 coder 轮次
- [x] 支持最终回复门、blocked、`ROLE_MISMATCH` 与新增指令
- [x] 既有指令行为不回归，进程内与 stdio 测试全绿

## CI 与门禁
- [x] `scripts/verify.sh` 按序执行 fmt → clippy（`--locked --all-targets -D warnings`）→ build → test（根目录单次 `--locked`）→ 可选 UI 检查
- [x] 门禁脚本含元断言：测试步骤确实执行且测试数非零
- [x] `.github/workflows/ci.yml` 在 push 与 PR 上触发，含 `headless` 与 `ocean-ui` 两个 job
- [x] 工具链钉在 1.92.0，runner 使用 `ubuntu-24.04`，启用缓存
- [x] `ocean-ui` job 安装 GPUI 所需系统库后执行 `cargo check -p ocean-ui --locked`
- [x] `clippy::never_loop` 已修复，全仓已 `cargo fmt`
- [x] 本地 `scripts/verify.sh` 通过（含 UI 检查）

## 文档与交付
- [x] `AGENTS.md` 与六个 crate 的 `INDEX.md` 已同步新契约、配置项、行数、测试数、门禁脚本与 CI
- [x] `README.md` 说明新行为、CI 用法与归属声明
- [x] 改动已提交到 `trae/agent-ASBP2p` 并推送，已创建 PR 到 `trae/agent-RJEZWk`
- [x] PR 上所有 CI job 全绿

## 已知限制与与 spec 的差异
- **最终回复门未在宿主侧强制**：指令文本声明"此后每一次工具调用都会被拒绝"，但宿主并未在该回合收紧权限（ACP 权限策略是连接级），目前只有 mock 遵守。
- **verdict 行剔除的落盘形态**：`gaps`/`issues` 取自剔除 verdict 行后的理由，`raw` 保留原文，`VerificationResult` 没有独立的 `reason` 字段。
- **缺口熔断的集成测试阈值**为 3，默认 5 由配置默认值与单元测试覆盖。
- **mock 的显式校验指令**（`verdict=` / `fail_verification` / `schema_error_first=` 等）会让任意提示变成校验请求，仅用于测试。
- **UI 从未渲染**（无显示环境）；**真实智能体链路**与**真实权限请求**未验证，全部端到端证据来自 mock 与脚本化 agent。
