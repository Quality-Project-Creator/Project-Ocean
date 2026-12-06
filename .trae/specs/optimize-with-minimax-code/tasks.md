# Tasks

- [x] Task 1: 契约层纯函数（`ocean-core`，不依赖 ACP/UI）
  - [x] SubTask 1.1: 新增 `Verdict`（Pass / Fail / Partial / SchemaError）与 `parse_verdict`：收集候选行、容忍 Markdown 装饰、任一候选行不可解析即 schema_error、多条 verdict token 必须一致、token 之后解释中不得出现其它大写 verdict token、解析成功后把 verdict 行从理由中剔除；扩展 `VerificationResult`（保留 `passed`/`issues`/`raw` 以兼容 CLI/UI，新增 verdict 类型与 gaps）
  - [x] SubTask 1.2: 新增 blocked 与角色不匹配解析：`parse_blocked(text) -> Option<String>`（`OCEAN_TASK_BLOCKED: <blocker>`）、`parse_role_mismatch(text) -> Option<String>`（`ROLE_MISMATCH: <原因>`）
  - [x] SubTask 1.3: 缺口与回复指纹：`normalize_gaps`（trim、压缩空白、去重、排序）、`gap_fingerprint`（稳定哈希）、`reply_fingerprint`
  - [x] SubTask 1.4: 有界证据索引纯函数：`EvidenceBrief`（目标摘要、完成声明、文件变更观测、最近消息尾部、`coverage{source_message_count, brief_truncated, omitted_content}`）、`fit_brief` 逐级降级（最近消息 → 命令与文件 → 基线引用 → 完成声明 → 硬失败）、14,000 / 16,000 字符上限、嵌入 JSON 时转义 `<` / `>`
  - [x] SubTask 1.5: 角色工具天花板纯函数 `role_tool_ceiling(role)`（verifier 拒绝写类请求）与八要素 briefing 渲染
  - [x] SubTask 1.6: 单元测试覆盖全部纯函数（含文法违例各分支、降级路径、指纹稳定性）

- [x] Task 2: 提示词改造（`ocean-core/prompts/*.md` + `src/prompts.rs`）
  - [x] SubTask 2.1: `verifier.md`：`VERDICT: PASS|FAIL|PARTIAL` 文法说明（"宿主会机械解析这条语句"）、FAIL 时在 verdict 行之前列 `- ` bullet、逐条需求完成审计（不确定即视为未完成）、Deliverable Gate + `ROLE_MISMATCH`、委派契约段、"brief 是索引不是完整证明"声明、归属声明
  - [x] SubTask 2.2: `coder.md`：委派契约段、blocked 协议（`OCEAN_TASK_BLOCKED`）与严格阻塞审计（3 轮阈值、安全拒绝立即）、最终回复门约束（不得自称已验证）、八要素 briefing 变量、归属声明；**保留**既有 TDD / 系统化调试 / 完成前验证 / Ponytail / 渐进式索引规范与"无人值守、无人工确认"不变量
  - [x] SubTask 2.3: `docs.md`：委派契约段 + 归属声明
  - [x] SubTask 2.4: `orchestrator.md`：八要素 briefing 组装说明；计划 JSON 契约保持不变
  - [x] SubTask 2.5: `prompts.rs`：新增/扩展模板变量与渲染入口，接线 `parse_verdict` / `parse_blocked` / `parse_role_mismatch`；保留 `reports_completion` 语义
  - [x] SubTask 2.6: 测试更新与新增（占位符渲染、verdict 文法、blocked / ROLE_MISMATCH 解析、coder 契约断言），并确认提示词不触发 mock 的校验误判

- [x] Task 3: mock 智能体适配（`ocean-mock-agent`）
  - [x] SubTask 3.1: 校验回复改为单行 `VERDICT: PASS|FAIL|PARTIAL` + `- ` bullet 缺口；校验请求判定规则改为"提示词要求 verdict 语句"（不再用 `passed` + `issues` 关键词）
  - [x] SubTask 3.2: 支持最终回复门（识别最终回复指令，不再上报完成标记、不再写文件）、blocked 上报、`ROLE_MISMATCH`、以及新指令（如 `MOCK:verdict=PASS|FAIL|PARTIAL`、`MOCK:schema_error_first=N`、`MOCK:blocked`、`MOCK:role_mismatch`、`MOCK:repeat_reply`）
  - [x] SubTask 3.3: 更新并新增测试（进程内 + stdio），保持既有指令行为不回归

- [x] Task 4: 编排器改造（`ocean-orchestrator`）
  - [x] SubTask 4.1: 校验解析接线：`parse_verdict` + schema 重试一次（附显式 schema 指令）+ 两次失败判 `schema_error`（**不重跑 coder**）
  - [x] SubTask 4.2: 缺口回灌：提取 bullet（最多 10 条 / 每条 500 字符，无 bullet 时整段理由为一条），渲染进下一次 coder 尝试；PARTIAL 按未达标处理并保留标签
  - [x] SubTask 4.3: 熔断：缺口指纹连续 5 次相同 → `paused(no_progress)`；回复指纹连续 3 次相同 → `paused(no_progress_after_completion_claim)`；新增配置项（`repeated_not_met_limit` 默认 5、`repeated_reply_limit` 默认 3）
  - [x] SubTask 4.4: 追问分层：kickoff 注入全量契约，后续追问只带短 continuation hint；检测到重复回复时追加 no-progress nudge
  - [x] SubTask 4.5: 最终回复门：接受完成提案后发送最终回复指令（不得再调工具、不得自称已验证），空回复只重试一次，随后进入校验
  - [x] SubTask 4.6: blocked 协议：一般阻塞需同一条件连续 3 轮才判 blocked；安全/策略拒绝立即判 blocked
  - [x] SubTask 4.7: `ROLE_MISMATCH` 处理：判角色不匹配（不重试同一角色、不重跑 coder）
  - [x] SubTask 4.8: 校验输入改为有界证据索引：从会话 JSONL 与文件变更观测组装 brief，带 `coverage` 声明与逐级降级
  - [x] SubTask 4.9: 角色工具天花板接线：verifier 会话使用拒绝写类权限请求的策略，并记录决策
  - [x] SubTask 4.10: 父任务报告：`key: value` 行（运行状态、请求角色、实际角色、模型 verdict、文件变更观测 + 免责、最终文本、错误信息），不替父代理下结论；事件与 `RunSummary` 相应扩展
  - [x] SubTask 4.11: 集成测试更新与新增（schema 重试、schema_error 不重跑 coder、缺口回灌、缺口熔断、重复回复熔断、最终回复门、blocked 阈值与安全例外、ROLE_MISMATCH、brief 上限与 coverage、工具天花板、父报告格式）

- [x] Task 5: 权限接线（`ocean-acp`）
  - [x] SubTask 5.1: `PermissionPolicy` 支持按角色天花板拒绝写类权限请求（复用 Task 1 纯函数），决策进入 `permission_decisions()`
  - [x] SubTask 5.2: 单元测试覆盖按角色允许/拒绝

- [x] Task 6: CLI 与界面展示（`ocean-cli`、`ocean-ui`）
  - [x] SubTask 6.1: CLI：摘要与 `status` 展示新 verdict 类型（PASS / FAIL / PARTIAL / schema_error / blocked / role_mismatch）与父任务报告行
  - [x] SubTask 6.2: UI：`state.rs` / `app.rs` 增加 verdict 标签、报告展示与熔断/阻塞原因显示
  - [x] SubTask 6.3: 测试更新（保持无窗口可测）

- [x] Task 7: CI 与门禁
  - [x] SubTask 7.1: 新增 `scripts/verify.sh`：按序 `cargo fmt --check` → `cargo clippy --locked --all-targets -- -D warnings` → `cargo build --locked` → `cargo test --locked`（根目录单次调用）→ 可选 `cargo check -p ocean-ui --locked`；末尾元断言"测试步骤确实执行且测试数非零"
  - [x] SubTask 7.2: 新增 `.github/workflows/ci.yml`：push（所有分支）+ pull_request 触发；`headless` job（ubuntu-24.04、工具链钉 1.92.0 含 rustfmt/clippy、启用 rust 缓存、调用门禁脚本）与 `ocean-ui` job（安装 GPUI 系统库后 `cargo check -p ocean-ui --locked`）
  - [x] SubTask 7.3: 修复 `clippy::never_loop`（`crates/ocean-mock-agent/src/tests.rs:277`）
  - [x] SubTask 7.4: 全仓 `cargo fmt`（在所有代码改动完成后执行，避免反复 churn）
  - [x] SubTask 7.5: 本地跑通 `scripts/verify.sh`（含 `OCEAN_VERIFY_UI=1` 的 UI 检查）

- [x] Task 8: 文档同步、提交推送与 CI 全绿
  - [x] SubTask 8.1: Tier A 索引同步：`AGENTS.md` 与六个 crate 的 `INDEX.md`（新契约、配置项、行数、测试数、门禁脚本、CI、归属）
  - [x] SubTask 8.2: `README.md`：新行为说明、CI 与门禁用法、minimax-code 归属与 MIT 声明
  - [x] SubTask 8.3: 全量验证（门禁脚本 + `cargo check -p ocean-ui`）
  - [x] SubTask 8.4: 提交到当前分支 `trae/agent-ASBP2p` 并推送，创建 PR 到默认分支 `trae/agent-RJEZWk`
  - [x] SubTask 8.5: 观察 CI 运行；任何 job 失败则定位修复、重新提交推送，直至全部全绿

# Task Dependencies
- Task 1 是所有后续任务的前置（契约与纯函数）
- Task 2 与 Task 3 依赖 Task 1，二者可并行
- Task 4 依赖 Task 1、2、3
- Task 5 依赖 Task 1，可与 Task 4 并行
- Task 6 依赖 Task 1 与 Task 4（父任务报告与 verdict 类型来自编排器）
- Task 7 依赖 Task 2–6（格式化与 clippy 必须在代码改动之后）
- Task 8 依赖 Task 7

# 协作与约束
- 允许并行多智能体协作，但**同一 crate 的 `Cargo.toml` 与 `lib.rs` 只由一个 agent 修改**；跨 crate 不要顺手改代码。
- 参考资料：`/tmp/ocean-notes/minimax-code-digest.md`（提示词原文与映射）、`/tmp/ocean-notes/ci-state.md`（CI 现状与系统库清单）；若文件缺失，按本 spec 与 `MiniMax-AI/minimax-code` 原文重建。
- 未经用户明确要求，不执行 git 写命令；本 spec 的 Task 8 已获授权提交、推送并创建 PR。
- 机器为 2 核 / 3G：逐个 crate 串行跑测试；CI 中测试必须根目录单次 `cargo test --locked`（避免嵌套 cargo 抢 target 目录）。
