# Module: ocean-core

领域模型、`.ocean/` 项目上下文存储、项目索引、文件写锁、ACP 智能体注册表、角色提示词，以及契约层纯函数（verdict 文法 / 进展信号 / 结构化报告 / 注入预算 / 指纹 / 有界证据索引 / 角色工具天花板 / 八要素 briefing）；无 ACP / UI 依赖，可无头构建测试。

Status: active | Fan-in: 4 | Fan-out: 0（仅外部 crate）

## Dependents (Fan-in: 4)

- `crates/ocean-acp` → `domain::{AgentConfig, Role}`、`events::Event`、`ceiling::{classify_request, role_allows, RequestKind}`
- `crates/ocean-orchestrator` → `brief::{assert_prompt_fits, fit_brief, render_brief, Coverage, EvidenceBrief, MAX_VERIFICATION_BRIEF_CHARS}`、`briefing::{render_briefing, Briefing}`、`context::ProjectStore`、`domain::{AgentConfig, Attention, Project, Role, Task, TaskResult, TaskState, VerificationResult}`、`events::Event`、`fingerprint::{gap_fingerprint, reply_fingerprint}`、`lock::{FileLockManager, WriteLease, LeaseInfo}`、`prompts::*`、`registry::AgentRegistry`、`report::{parse_report, ReportState}`、`verdict::{parse_verdict, parse_blocked, parse_progress, parse_role_mismatch, is_safety_refusal, ProgressReason, ProgressSignal, Verdict, SCHEMA_ERROR_ISSUE}`
- `crates/ocean-cli` → `context`、`domain`、`events`、`projects::{create_project, ProjectIndex}`、`registry::{AgentRegistry, default_user_config_path}`、`verdict::Verdict`
- `crates/ocean-ui` → `context`、`domain::{Attention, Role, Task, TaskState, VerificationResult}`、`events`、`lock::LeaseInfo`、`projects`、`registry`、`verdict::Verdict`

## Modification Risk

- 改 `domain` 字段名/类型 → **BREAKING**：影响 `.ocean/project.json`、`tasks.json` 的 serde 兼容与全部 4 个 dependents。新增 `TaskState::AwaitingHuman` 与 `Attention` 是兼容增强（旧 `tasks.json` 仍可读，测试断言了这一点），但改它们的名字或 serde 名会破坏落盘兼容。
- 增删 `events::Event` 变体 → **BREAKING**：`ocean-ui/src/state.rs`、`ocean-cli` 的事件打印按变体分支。
- 改 `VERDICT:` 文法、完成标记或计划 JSON 三份契约 → **BREAKING**：编排器的解析与 mock 智能体的判定都依赖它们。
- 改报告文法（`REPORT_MARKER`、六个状态 token、三个字段标签、`MAX_REPORT_SUMMARY_CHARS`）→ **BREAKING**：编排器按状态分支、mock 智能体按同一套行首输出、漂移测试按 `contract_tokens()` 断言模板。
- 改进展文法（`PROGRESS_MARKER`、`PROGRESS_REASONS`）→ 行为变更：编排器的"无实质进展"熔断与"偏离目标"失败随之变化；worker 提示词**不得**出现 `PROGRESS`（漂移测试会失败）。
- 改 `budget` 的三个预算常量或 `clamp_block` 的截断说明 → 行为变更：注入量与读指针随之变化，`tests/budget_guard.rs` 的基线可能需要同步更新。
- 改 `verdict` 的候选行判定、`MAX_GAPS` / `MAX_GAP_CHARS` 或 `SCHEMA_ERROR_ISSUE` 文案 → 行为变更：编排器的 schema 重试、缺口回灌与 CLI/UI 展示随之变化。
- 改 `brief` 的 14,000 / 16,000 上限或降级顺序 → 行为变更：超限的任务直接失败，不再是"悄悄截断"。
- 改 `ceiling::role_allows` 矩阵或 `classify_request` 的关键字顺序 → 行为变更：`ocean-acp` 的权限决策与编排器/权限测试断言同步变。
- 改 `fingerprint` 的归一化或哈希算法 → 行为变更：熔断连击跨运行不再可比（当前 FNV-1a 64 刻意不用 `DefaultHasher`）。
- 改 `briefing` 的小节顺序或占位符 → 行为变更：提示词测试逐条断言这些字符串。
- 改 `lock` 的重叠规则或授予语义 → 行为变更：编排器的并发假设与测试断言会随之变化。
- 新增内置预设 → 兼容：只改 `assets/agents.toml`。
- 新增 `prompts/*.md` 内容 → 兼容：注意措辞契约（coder / docs 不得出现 `VERDICT: <PASS|FAIL|PARTIAL>`、`passed`、`issues`、`PROGRESS`、`OCEAN_FINAL_REPLY`），且注入量增长会撞预算守卫。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 加任务状态 / 改任务字段 / 改 Attention | `src/domain.rs` |
| 改事件种类 | `src/events.rs`（同步 UI / CLI） |
| 改 `.ocean/` 布局或读写 | `src/context.rs` |
| 改项目索引 / 新建项目流程 | `src/projects.rs` |
| 改路径重叠规则、租约、TTL | `src/lock.rs` |
| 改 verdict 文法、进展信号、blocked / `ROLE_MISMATCH` 解析、缺口提取 | `src/verdict.rs` |
| 改子智能体报告文法、状态集合、摘要上限 | `src/report.rs` |
| 改注入预算、截断说明、读指针、契约 token 清单 | `src/budget.rs` + `tests/budget_guard.rs` |
| 改缺口 / 回复指纹 | `src/fingerprint.rs` |
| 改证据索引结构、上限、降级顺序、转义 | `src/brief.rs` |
| 改角色工具天花板 / 请求分类 | `src/ceiling.rs` |
| 改八要素 briefing 结构与渲染 | `src/briefing.rs` |
| 改角色提示词文案 | `prompts/*.md` |
| 改提示词渲染 / 解析契约 / 宿主消息常量 | `src/prompts.rs` |
| 加内置智能体预设 | `assets/agents.toml` |
| 改用户配置合并 / 校验 / 保存 | `src/registry.rs` |

## Public API

| Export | File | Description |
| --- | --- | --- |
| `Role`、`TaskState`（9 个变体，含 `AwaitingHuman`；`is_terminal`）、`Attention { task_id, question, question_for }`、`Task`（`new`、`set_state`）、`TaskResult`、`VerificationResult`（`new`、`from_parsed`）、`AgentConfig`（`new`）、`Project`（`new`） | `src/domain.rs` | 全部 `Serialize + Deserialize`，枚举 `snake_case`；`VerificationResult` 的 `verdict` / `gaps` 是 `#[serde(default)]`，`passed` / `issues` / `raw` 留给旧读者 |
| `Event`（9 变体，`type` 标签） | `src/events.rs` | 编排器 → CLI/UI 的唯一事件契约，含 `Attention { task_id, question, question_for }` 与 `TaskReport { task_id, report }` |
| `REPORT_MARKER`、`REPORT_STATES`（6 个）、`SUMMARY_LABEL`、`QUESTION_LABEL`、`QUESTION_FOR_LABEL`、`MAX_REPORT_SUMMARY_CHARS`（600）、`ReportState`（Progress / Waiting / Ready / Blocked / Failed / Dropped）、`WorkerReport { state, summary, question, question_for, summary_truncated }`、`ReportError`（6 个变体）、`parse_report` | `src/report.rs` | 子智能体结构化报告文法与解析；`Ok(None)` 表示没有报告块（回退旧标记），`Err` 表示块写错了 |
| `MAX_BRIEFING_CHARS`（1,500）、`MAX_CONTEXT_BLOCK_CHARS`（4,000）、`ClampedBlock { text, truncated, original_chars, pointer }`、`clamp_block`、`contract_tokens()` | `src/budget.rs` | 注入预算、截断与读指针；`contract_tokens()` 是漂移测试断言模板用的协议 token 清单 |
| `OCEAN_DIR`、`ProjectStore`（`new`/`init`/`save_project`/`load_project`/`save_tasks`/`load_tasks`/`append_session`/`read_agents_md`/`read_module_index` + `root`/`ocean_dir`/`project_path`/`tasks_path`/`sessions_dir`/`session_path`/`agents_md_path`） | `src/context.rs` | `.ocean/` 上下文读写 |
| `ProjectIndex`（`default_path`/`load`/`load_default`/`roots`/`add`/`remove`/`save`/`save_default`/`projects`）、`create_project` | `src/projects.rs` | 全局项目索引与建项目 |
| `FileLockManager`（`new`/`acquire`/`try_acquire`/`acquire_timeout`/`acquire_with_ttl`/`reap_expired`/`snapshot`/`release_task`）、`WriteLease`（`task_id`/`paths`/`release`，RAII）、`LeaseInfo` | `src/lock.rs` | 写路径租约 |
| `Verdict`（Pass / Fail / Partial / SchemaError）、`ParsedVerdict`、`parse_verdict`、`extract_gaps`、`parse_blocked`、`parse_role_mismatch`、`is_safety_refusal`、`BLOCKED_MARKER`、`ROLE_MISMATCH_MARKER`、`MAX_GAPS`、`MAX_GAP_CHARS`、`NO_REASON_GAP`、`SCHEMA_ERROR_ISSUE`、`SAFETY_REFUSAL_KEYWORDS` | `src/verdict.rs` | 校验结论严格文法与两个上报标记 |
| `PROGRESS_MARKER`、`PROGRESS_REASONS`（`stalled` / `drifted`）、`ProgressReason`、`ProgressSignal { progressed, reason }`、`parse_progress` | `src/verdict.rs` | 校验者的实质进展信号；读不懂的信号返回 `None`，永不当作"有进展" |
| `normalize_gaps`、`gap_fingerprint`、`reply_fingerprint` | `src/fingerprint.rs` | 归一化 + FNV-1a 64，输出 16 位十六进制 |
| `MAX_VERIFICATION_BRIEF_CHARS`、`MAX_SUBAGENT_VERIFICATION_PROMPT_CHARS`、`Coverage`、`EvidenceBrief`、`BriefTooLarge`、`fit_brief`、`render_brief`、`escape_untrusted`、`assert_prompt_fits` | `src/brief.rs` | 有界证据索引与逐级降级 |
| `RequestKind`、`classify_request`、`role_allows`、`is_write_kind` | `src/ceiling.rs` | 角色工具天花板（纯函数） |
| `BRIEFING_PLACEHOLDER`、`Briefing`、`render_briefing` | `src/briefing.rs` | 八要素 briefing 渲染 |
| `COMPLETION_MARKER`、`VERDICT_SCHEMA`、`FINAL_REPLY_MARKER`、`DELEGATED_TASK_CONTRACT`、`REPORT_CONTRACT`、`RECOVERY_NOTE`、`SCHEMA_RETRY_INSTRUCTION`、`FINAL_REPLY_INSTRUCTION`、`CONTINUATION_HINT`、`REPEATED_REPLY_NUDGE`、`BLOCKED_NUDGE`、`render`、`{orchestrator,coder,verifier,docs}_prompt` + 各自 `*Vars`（coder / docs 新增 `task_id`）、`reports_completion`、`extract_summary`、`parse_verification`、`parse_plan`、`PlanTask` | `src/prompts.rs` | 提示词渲染、宿主消息常量与解析契约；渲染时按预算截断注入块 |
| `ACP_REGISTRY_URL`、`AgentRegistry`（`builtin`/`load`/`all`/`get`/`user_entries`/`upsert`/`save`/`save_to`）、`default_user_config_path` | `src/registry.rs` | 内置预设 + 用户配置合并 |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/lib.rs` | 21 | 模块声明与 crate 意图 |
| `src/brief.rs` | 384 | ⚠ 超 300 行，含 10 个测试 |
| `src/briefing.rs` | 180 | 八要素 briefing 渲染，含 3 个测试 |
| `src/budget.rs` | 235 | 注入预算、截断与读指针、契约 token 清单，含 7 个测试 |
| `src/ceiling.rs` | 203 | 角色工具天花板与请求分类，含 4 个测试 |
| `src/context.rs` | 345 | ⚠ 超 300 行，含 7 个测试 |
| `src/domain.rs` | 417 | ⚠ 超 300 行，含 10 个测试 |
| `src/events.rs` | 133 | 事件枚举，含 1 个测试 |
| `src/fingerprint.rs` | 116 | 缺口 / 回复指纹，含 5 个测试 |
| `src/lock.rs` | 775 | ⚠ 超 300 行，含 15 个测试 |
| `src/projects.rs` | 261 | 项目索引，含 8 个测试 |
| `src/prompts.rs` | 1338 | ⚠ 远超 300 行，含 22 个测试 |
| `src/registry.rs` | 514 | ⚠ 超 300 行，含 13 个测试 |
| `src/report.rs` | 362 | ⚠ 超 300 行，子智能体报告文法与解析，含 7 个测试 |
| `src/verdict.rs` | 796 | ⚠ 远超 300 行，含 18 个测试 |
| `tests/budget_guard.rs` | 262 | 预算守卫：四个角色提示词的渲染基线与注入块预算，含 2 个测试 |
| `prompts/coder.md` | 206 | 编程者提示词（委派契约 + 结构化报告 + 阻塞协议 + 最终回复门 + 无人值守工作流 + 渐进式索引规范 + recovery note） |
| `prompts/orchestrator.md` | 80 | 规划提示词（只路由 + 输出计划 JSON + 八要素 briefing 说明） |
| `prompts/verifier.md` | 108 | 校验者提示词（Deliverable Gate + 完成审计 + `VERDICT` 文法 + 实质进展信号 + 证据索引声明） |
| `prompts/docs.md` | 83 | 文档产出提示词（委派契约 + 结构化报告 + 索引写作规范 + recovery note） |
| `assets/agents.toml` | 125 | 16 个内置 ACP 预设 |

## Dependencies (Fan-out: 0)

外部：serde、serde_json、toml 0.9、thiserror 2、anyhow、tokio（workspace：`sync` / `time` / `macros` / `rt`）、uuid（v4 / serde）、chrono（serde）。

## Interface Contract

- 不得引入 ACP、进程或 UI 依赖；不得在 `domain` / `events` 上加非 serde 派生以外的隐式行为。
- 路径比较一律词法规范化 + 按 component 判定重叠（`src/foo` 与 `src/foobar` 不冲突）；租约整体原子授予，FIFO 等待；空路径报错，空切片表示不锁。
- TTL 租约不会自动过期，必须调用 `reap_expired()`。
- `project.json` / `tasks.json` / `agents.toml` / `projects.json` 均为原子写；`sessions/*.jsonl` 只追加，每行一个 JSON 对象。
- `read_agents_md` / `read_module_index` 缺失返回 `Ok(None)`；必需文件缺失或损坏返回 `Err`（含路径）。
- `reports_completion`：最后一条非空行以 `OCEAN_TASK_COMPLETE` 开头才算完成。
- `parse_report`：逐行识别 `OCEAN_REPORT:` / `SUMMARY:` / `QUESTION:` / `QUESTION_FOR:`（标签前后的 Markdown 装饰可容忍，`QUESTION` 不会误读 `QUESTION_FOR` 行）；没有 `OCEAN_REPORT` 行时返回 `Ok(None)`，旧标记完全不动。块必须**恰好一条**报告行、状态在六个 token 内、`SUMMARY` 非空、问题**恰好一个**且只在 `waiting` 时出现，否则返回 `ReportError`。摘要按字符截断到 600（多字节不会被劈开），`summary_truncated` 记录是否被截；`QUESTION_FOR` 只在有问题时保留。
- `parse_progress`：只认行首（允许装饰）`PROGRESS:` + 小写 `yes` / `no`，`no` 后可跟 `stalled` / `drifted`（可带括号）；没有、出现两次、或答案不在文法内都返回 `None`（读不懂的信号绝不算"有进展"）。`PROGRESS` 行不是 verdict 候选行，不影响 `parse_verdict`。
- `parse_verdict`：先收集候选行（提到 `verdict` 或以大写 token 开头的行）再校验；候选行不可解析、多条 verdict token 不一致、token 之后解释里出现其它大写 token，一律 `Verdict::SchemaError`。成功时把 verdict 行从 `reason` 剔除，`raw` 保留原文；token 只认大写 `PASS` / `FAIL` / `PARTIAL`，Markdown 装饰（引用、列表、标题、强调、反引号）可容忍。
- `extract_gaps`：只认 `- ` / `* ` bullet，最多 `MAX_GAPS`（10）条、每条 `MAX_GAP_CHARS`（500）字符；无 bullet 时整段理由为一条，空理由为 `NO_REASON_GAP`；`SchemaError` 不产生缺口。
- `parse_blocked` / `parse_role_mismatch`：标记必须独占一行（前后允许 Markdown 装饰）、大小写敏感、冒号后值非空，取第一条。
- `is_safety_refusal`：对 lowercased 阻塞点做关键字子串匹配（`safety` / `policy` / `refus` / `unsafe` / `not allowed` / `安全` / `策略` / `拒绝`）。
- `gap_fingerprint` / `reply_fingerprint`：归一化（trim、压缩空白、去空、去重、排序；回复再 lowercase）后 FNV-1a 64，输出 16 位十六进制；不用 `DefaultHasher`，因此跨 Rust 版本稳定。
- `clamp_block(text, max_chars, pointer)`：未超预算时原样返回且 `pointer` 为 `None`；超预算时按字符边界截断并附截断说明（说明本身计入预算，返回文本永不超过 `max_chars`），说明放不下时退到最短的读指针形式，再放不下只留省略号。读指针不会被截成半截。
- 提示词渲染：`context_block` 把项目上下文截到 4,000 字符（读指针是 `.ocean/AGENTS.md` 与相关模块目录的 `INDEX.md`），`briefing_block` 把 briefing 截到 1,500 字符（读指针是任务 id，编排器传的是该任务会话记录路径）；空块渲染为固定提示语。注入块排在固定模板之后。
- `fit_brief`：超限时按"最近消息 → 命令与文件 → 基线引用 → 完成声明"逐级降级，每步写入 `coverage.omitted_content`；仍超限返回 `BriefTooLarge::Brief`。`assert_prompt_fits` 守 16,000 字符的整份提示上限。
- `render_brief` / `escape_untrusted`：所有值转义 `<` / `>`（`\u003c` / `\u003e`），子智能体回复无法伪造块边界；空列表渲染为 `none`。
- `role_allows`：orchestrator 全放行；coder / docs 只禁 `Delegate`；verifier 禁 `Write` / `Edit` / `Delegate` / `AskUser`；无法分类的请求归 `RequestKind::Other`（放行）。
- `render_briefing`：小节顺序固定（目标与原因 / 相关事实与已排除路径 / 范围与文件归属 / 约束与禁止动作 / 交付物 / 验收标准 / 期望的回复格式与长度），空字段渲染为 `BRIEFING_PLACEHOLDER`（`（未提供）`）。
- 措辞契约：`VERDICT_SCHEMA`（`VERDICT: <PASS|FAIL|PARTIAL>`）逐字出现在 verifier 提示词与 `SCHEMA_RETRY_INSTRUCTION`；coder / docs 提示词与 `CONTINUATION_HINT` / `REPEATED_REPLY_NUDGE` / `BLOCKED_NUDGE` 都不含它，也不含 `passed` / `issues` / `PROGRESS`；`FINAL_REPLY_MARKER` 只出现在 `FINAL_REPLY_INSTRUCTION`；`REPORT_CONTRACT` 与 `RECOVERY_NOTE` 同时出现在 coder 与 docs 提示词里；报告块不得出现在校验回合与最终回复回合。
- `contract_tokens()` 是漂移测试的唯一真源：worker 提示词必须念出其中除 `PROGRESS` 与两个原因之外的全部 token，verifier 提示词必须念出 `PROGRESS` 与两个原因。
- `parse_verification` 只是 `parse_verdict` 的兼容壳，映射到 `VerificationResult`；旧 `tasks.json`（无 `verdict` / `gaps`）仍能反序列化，缺字段按 `schema_error` 处理；旧 `tasks.json`（无 `awaiting_human` 状态）照常加载。
- `parse_plan`：只接受 JSON 数组；拒绝未知角色、`orchestrator` 角色、空 title / prompt、越界或自引用依赖、空数组。
- `AgentRegistry::upsert` 存入的条目一律 `builtin == false`；`save` 只写用户条目。

## Tests

- `cargo test -p ocean-core`（132 个：130 个单元 + 2 个预算守卫）。单元：brief 10、briefing 3、budget 7、ceiling 4、context 7、domain 10、events 1、fingerprint 5、lock 15、projects 8、prompts 22、registry 13、report 7、verdict 18。覆盖：领域/事件 serde 往返（含旧 `tasks.json`、旧 `VerificationResult` 与 `Attention` 往返）、上下文读写、锁（冲突串行化、无冲突并行、释放唤醒、TTL、规范化、快照）、注册表（预设数量与合法性、合并覆盖、保存往返、非法配置）、项目索引、verdict 文法各分支与缺口上限、进展信号各分支与"读不懂即无信号"、报告文法（六种状态、装饰容忍、每一种畸形块、摘要截断与多字节、问题指针、旧标记不被消费）、指纹稳定性与 FNV 向量、brief 降级路径与转义、角色天花板矩阵、briefing 顺序与占位符、预算截断与读指针、提示词（渲染、缓存友好顺序、措辞契约、漂移测试、只路由、报告契约、计划解析）。
- 预算守卫 `tests/budget_guard.rs`：四个角色提示词的渲染基线是 orchestrator 2,473 / coder 8,089 / verifier 4,136 / docs 4,033 字符（`size <= baseline`），以及注入块不超过 4,000 / 1,500 字符且截断时带读指针。注入量增长即失败——确认值得后在同一个 commit 里改基线。

- 门禁与 CI：本地与 CI 均通过 `./scripts/verify.sh` 执行（fmt → clippy → build → test → 可选 `--ui`），工作流见 `.github/workflows/ci.yml` 的 `headless` 与 `ocean-ui` 两个 job；测试门禁同时跑预算守卫与漂移测试。

## Key Decisions

- 编排器不放进本 crate，避免与 `ocean-acp` 循环依赖。
- 写锁用纯词法路径比较，不访问文件系统，便于测试与跨平台。
- 提示词模板用 `include_str!` 内嵌，模板与解析契约同 crate 维护。
- verdict / progress / report / budget / fingerprint / brief / ceiling / briefing 全部是纯函数，编排器与 `ocean-acp` 共用同一份判定，两边不会各自漂移。
- 报告块优先于旧标记、而不是替换它们：没有报告块的回复仍按完成标记 / blocked / `ROLE_MISMATCH` 解析，旧会话记录与旧子智能体继续可用。
- 漂移测试断言 `contract_tokens()` 这一份清单，而不是在测试里抄一份 token 列表，所以模板与解析器常量不可能各改各的。
- 指纹自实现 FNV-1a 64 而不是 `DefaultHasher`：后者输出随 Rust 版本变化，熔断连击跨运行就不可比。
- verdict 解析"先数候选行、再校验内容"，一条合法语句旁边躺着一条畸形语句时判 `schema_error`，而不是静默取第一条可解析的。
