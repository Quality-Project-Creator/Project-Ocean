# Module: ocean-core

领域模型、`.ocean/` 项目上下文存储、项目索引、文件写锁、ACP 智能体注册表、角色提示词，以及契约层纯函数（verdict 文法 / 指纹 / 有界证据索引 / 角色工具天花板 / 八要素 briefing）；无 ACP / UI 依赖，可无头构建测试。

Status: active | Fan-in: 4 | Fan-out: 0（仅外部 crate）

## Dependents (Fan-in: 4)

- `crates/ocean-acp` → `domain::{AgentConfig, Role}`、`events::Event`、`ceiling::{classify_request, role_allows, RequestKind}`
- `crates/ocean-orchestrator` → `brief::{assert_prompt_fits, fit_brief, render_brief, Coverage, EvidenceBrief, MAX_VERIFICATION_BRIEF_CHARS}`、`briefing::{render_briefing, Briefing}`、`context::ProjectStore`、`domain::*`、`events::Event`、`fingerprint::{gap_fingerprint, reply_fingerprint}`、`lock::{FileLockManager, WriteLease, LeaseInfo}`、`prompts::*`、`registry::AgentRegistry`、`verdict::{parse_verdict, parse_blocked, parse_role_mismatch, is_safety_refusal, Verdict, SCHEMA_ERROR_ISSUE}`
- `crates/ocean-cli` → `context`、`domain`、`events`、`projects::{create_project, ProjectIndex}`、`registry::{AgentRegistry, default_user_config_path}`、`verdict::Verdict`
- `crates/ocean-ui` → `context`、`domain`、`events`、`lock::LeaseInfo`、`projects`、`registry`、`verdict::Verdict`

## Modification Risk

- 改 `domain` 字段名/类型 → **BREAKING**：影响 `.ocean/project.json`、`tasks.json` 的 serde 兼容与全部 4 个 dependents。
- 增删 `events::Event` 变体 → **BREAKING**：`ocean-ui/src/state.rs`、`ocean-cli` 的事件打印按变体分支。
- 改 `VERDICT:` 文法、完成标记或计划 JSON 三份契约 → **BREAKING**：编排器的解析与 mock 智能体的判定都依赖它们。
- 改 `verdict` 的候选行判定、`MAX_GAPS` / `MAX_GAP_CHARS` 或 `SCHEMA_ERROR_ISSUE` 文案 → 行为变更：编排器的 schema 重试、缺口回灌与 CLI/UI 展示随之变化。
- 改 `brief` 的 14,000 / 16,000 上限或降级顺序 → 行为变更：超限的任务直接失败，不再是"悄悄截断"。
- 改 `ceiling::role_allows` 矩阵或 `classify_request` 的关键字顺序 → 行为变更：`ocean-acp` 的权限决策与编排器/权限测试断言同步变。
- 改 `fingerprint` 的归一化或哈希算法 → 行为变更：熔断连击跨运行不再可比（当前 FNV-1a 64 刻意不用 `DefaultHasher`）。
- 改 `briefing` 的小节顺序或占位符 → 行为变更：提示词测试逐条断言这些字符串。
- 改 `lock` 的重叠规则或授予语义 → 行为变更：编排器的并发假设与测试断言会随之变化。
- 新增内置预设 → 兼容：只改 `assets/agents.toml`。
- 新增 `prompts/*.md` 内容 → 兼容：注意措辞契约（coder / docs 不得出现 `VERDICT: <PASS|FAIL|PARTIAL>`、`passed`、`issues`、`OCEAN_FINAL_REPLY`）。

## Task Routing

| 任务 | 改这里 |
| --- | --- |
| 加任务状态 / 改任务字段 | `src/domain.rs` |
| 改事件种类 | `src/events.rs`（同步 UI / CLI） |
| 改 `.ocean/` 布局或读写 | `src/context.rs` |
| 改项目索引 / 新建项目流程 | `src/projects.rs` |
| 改路径重叠规则、租约、TTL | `src/lock.rs` |
| 改 verdict 文法、blocked / `ROLE_MISMATCH` 解析、缺口提取 | `src/verdict.rs` |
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
| `Role`、`TaskState`（`is_terminal`）、`Task`（`new`、`set_state`）、`TaskResult`、`VerificationResult`（`new`、`from_parsed`）、`AgentConfig`（`new`）、`Project`（`new`） | `src/domain.rs` | 全部 `Serialize + Deserialize`，枚举 `snake_case`；`VerificationResult` 新增 `verdict` / `gaps`（`#[serde(default)]`），`passed` / `issues` / `raw` 留给旧读者 |
| `Event`（8 变体，`type` 标签） | `src/events.rs` | 编排器 → CLI/UI 的唯一事件契约，含 `TaskReport { task_id, report }` |
| `OCEAN_DIR`、`ProjectStore`（`new`/`init`/`save_project`/`load_project`/`save_tasks`/`load_tasks`/`append_session`/`read_agents_md`/`read_module_index` + `root`/`ocean_dir`/`project_path`/`tasks_path`/`sessions_dir`/`session_path`/`agents_md_path`） | `src/context.rs` | `.ocean/` 上下文读写 |
| `ProjectIndex`（`default_path`/`load`/`load_default`/`roots`/`add`/`remove`/`save`/`save_default`/`projects`）、`create_project` | `src/projects.rs` | 全局项目索引与建项目 |
| `FileLockManager`（`new`/`acquire`/`try_acquire`/`acquire_timeout`/`acquire_with_ttl`/`reap_expired`/`snapshot`/`release_task`）、`WriteLease`（`task_id`/`paths`/`release`，RAII）、`LeaseInfo` | `src/lock.rs` | 写路径租约 |
| `Verdict`（Pass / Fail / Partial / SchemaError）、`ParsedVerdict`、`parse_verdict`、`extract_gaps`、`parse_blocked`、`parse_role_mismatch`、`is_safety_refusal`、`BLOCKED_MARKER`、`ROLE_MISMATCH_MARKER`、`MAX_GAPS`、`MAX_GAP_CHARS`、`NO_REASON_GAP`、`SCHEMA_ERROR_ISSUE`、`SAFETY_REFUSAL_KEYWORDS` | `src/verdict.rs` | 校验结论严格文法与两个上报标记 |
| `normalize_gaps`、`gap_fingerprint`、`reply_fingerprint` | `src/fingerprint.rs` | 归一化 + FNV-1a 64，输出 16 位十六进制 |
| `MAX_VERIFICATION_BRIEF_CHARS`、`MAX_SUBAGENT_VERIFICATION_PROMPT_CHARS`、`Coverage`、`EvidenceBrief`、`BriefTooLarge`、`fit_brief`、`render_brief`、`escape_untrusted`、`assert_prompt_fits` | `src/brief.rs` | 有界证据索引与逐级降级 |
| `RequestKind`、`classify_request`、`role_allows`、`is_write_kind` | `src/ceiling.rs` | 角色工具天花板（纯函数） |
| `BRIEFING_PLACEHOLDER`、`Briefing`、`render_briefing` | `src/briefing.rs` | 八要素 briefing 渲染 |
| `COMPLETION_MARKER`、`VERDICT_SCHEMA`、`FINAL_REPLY_MARKER`、`DELEGATED_TASK_CONTRACT`、`SCHEMA_RETRY_INSTRUCTION`、`FINAL_REPLY_INSTRUCTION`、`CONTINUATION_HINT`、`REPEATED_REPLY_NUDGE`、`BLOCKED_NUDGE`、`render`、`{orchestrator,coder,verifier,docs}_prompt` + 各自 `*Vars`、`reports_completion`、`extract_summary`、`parse_verification`、`parse_plan`、`PlanTask` | `src/prompts.rs` | 提示词渲染、宿主消息常量与解析契约 |
| `ACP_REGISTRY_URL`、`AgentRegistry`（`builtin`/`load`/`all`/`get`/`user_entries`/`upsert`/`save`/`save_to`）、`default_user_config_path` | `src/registry.rs` | 内置预设 + 用户配置合并 |

## Files

| File | Lines | 说明 |
| --- | --- | --- |
| `src/lib.rs` | 19 | 模块声明与 crate 意图 |
| `src/brief.rs` | 384 | ⚠ 超 300 行，含 10 个测试 |
| `src/briefing.rs` | 180 | 八要素 briefing 渲染，含 3 个测试 |
| `src/ceiling.rs` | 203 | 角色工具天花板与请求分类，含 4 个测试 |
| `src/context.rs` | 345 | ⚠ 超 300 行，含 7 个测试 |
| `src/domain.rs` | 355 | ⚠ 超 300 行，含 8 个测试 |
| `src/events.rs` | 97 | 事件枚举，含 1 个测试 |
| `src/fingerprint.rs` | 116 | 缺口 / 回复指纹，含 5 个测试 |
| `src/lock.rs` | 775 | ⚠ 超 300 行，含 15 个测试 |
| `src/projects.rs` | 261 | 项目索引，含 8 个测试 |
| `src/prompts.rs` | 1018 | ⚠ 远超 300 行，含 17 个测试 |
| `src/registry.rs` | 514 | ⚠ 超 300 行，含 13 个测试 |
| `src/verdict.rs` | 602 | ⚠ 超 300 行，含 14 个测试 |
| `prompts/coder.md` | 198 | 编程者提示词（委派契约 + 阻塞协议 + 最终回复门 + 无人值守工作流 + 渐进式索引规范） |
| `prompts/orchestrator.md` | 69 | 规划提示词（输出计划 JSON + 八要素 briefing 说明） |
| `prompts/verifier.md` | 90 | 校验者提示词（Deliverable Gate + 完成审计 + `VERDICT` 文法 + 证据索引声明） |
| `prompts/docs.md` | 75 | 文档产出提示词（委派契约 + 索引写作规范） |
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
- `parse_verdict`：先收集候选行（提到 `verdict` 或以大写 token 开头的行）再校验；候选行不可解析、多条 verdict token 不一致、token 之后解释里出现其它大写 token，一律 `Verdict::SchemaError`。成功时把 verdict 行从 `reason` 剔除，`raw` 保留原文；token 只认大写 `PASS` / `FAIL` / `PARTIAL`，Markdown 装饰（引用、列表、标题、强调、反引号）可容忍。
- `extract_gaps`：只认 `- ` / `* ` bullet，最多 `MAX_GAPS`（10）条、每条 `MAX_GAP_CHARS`（500）字符；无 bullet 时整段理由为一条，空理由为 `NO_REASON_GAP`；`SchemaError` 不产生缺口。
- `parse_blocked` / `parse_role_mismatch`：标记必须独占一行（前后允许 Markdown 装饰）、大小写敏感、冒号后值非空，取第一条。
- `is_safety_refusal`：对 lowercased 阻塞点做关键字子串匹配（`safety` / `policy` / `refus` / `unsafe` / `not allowed` / `安全` / `策略` / `拒绝`）。
- `gap_fingerprint` / `reply_fingerprint`：归一化（trim、压缩空白、去空、去重、排序；回复再 lowercase）后 FNV-1a 64，输出 16 位十六进制；不用 `DefaultHasher`，因此跨 Rust 版本稳定。
- `fit_brief`：超限时按"最近消息 → 命令与文件 → 基线引用 → 完成声明"逐级降级，每步写入 `coverage.omitted_content`；仍超限返回 `BriefTooLarge::Brief`。`assert_prompt_fits` 守 16,000 字符的整份提示上限。
- `render_brief` / `escape_untrusted`：所有值转义 `<` / `>`（`\u003c` / `\u003e`），子智能体回复无法伪造块边界；空列表渲染为 `none`。
- `role_allows`：orchestrator 全放行；coder / docs 只禁 `Delegate`；verifier 禁 `Write` / `Edit` / `Delegate` / `AskUser`；无法分类的请求归 `RequestKind::Other`（放行）。
- `render_briefing`：小节顺序固定（目标与原因 / 相关事实与已排除路径 / 范围与文件归属 / 约束与禁止动作 / 交付物 / 验收标准 / 期望的回复格式与长度），空字段渲染为 `BRIEFING_PLACEHOLDER`（`（未提供）`）。
- 措辞契约：`VERDICT_SCHEMA`（`VERDICT: <PASS|FAIL|PARTIAL>`）逐字出现在 verifier 提示词与 `SCHEMA_RETRY_INSTRUCTION`；coder / docs 提示词与 `CONTINUATION_HINT` / `REPEATED_REPLY_NUDGE` / `BLOCKED_NUDGE` 都不含它，也不含 `passed` / `issues`；`FINAL_REPLY_MARKER` 只出现在 `FINAL_REPLY_INSTRUCTION`。
- `parse_verification` 只是 `parse_verdict` 的兼容壳，映射到 `VerificationResult`；旧 `tasks.json`（无 `verdict` / `gaps`）仍能反序列化，缺字段按 `schema_error` 处理。
- `parse_plan`：只接受 JSON 数组；拒绝未知角色、`orchestrator` 角色、空 title / prompt、越界或自引用依赖、空数组。
- `AgentRegistry::upsert` 存入的条目一律 `builtin == false`；`save` 只写用户条目。

## Tests

- `cargo test -p ocean-core`（105 个）：brief 10、briefing 3、ceiling 4、context 7、domain 8、events 1、fingerprint 5、lock 15、projects 8、prompts 17、registry 13、verdict 14。覆盖：领域/事件 serde 往返（含旧 `VerificationResult` 兼容）、上下文读写、锁（冲突串行化、无冲突并行、释放唤醒、TTL、规范化、快照）、注册表（预设数量与合法性、合并覆盖、保存往返、非法配置）、项目索引、verdict 文法各分支与缺口上限、指纹稳定性与 FNV 向量、brief 降级路径与转义、角色天花板矩阵、briefing 顺序与占位符、提示词（渲染、完成标记、措辞契约、计划解析）。

- 门禁与 CI：本地与 CI 均通过 `./scripts/verify.sh` 执行（fmt → clippy → build → test → 可选 `--ui`），工作流见 `.github/workflows/ci.yml` 的 `headless` 与 `ocean-ui` 两个 job。

## Key Decisions

- 编排器不放进本 crate，避免与 `ocean-acp` 循环依赖。
- 写锁用纯词法路径比较，不访问文件系统，便于测试与跨平台。
- 提示词模板用 `include_str!` 内嵌，模板与解析契约同 crate 维护。
- verdict / fingerprint / brief / ceiling / briefing 全部是纯函数，编排器与 `ocean-acp` 共用同一份判定，两边不会各自漂移。
- 指纹自实现 FNV-1a 64 而不是 `DefaultHasher`：后者输出随 Rust 版本变化，熔断连击跨运行就不可比。
- verdict 解析"先数候选行、再校验内容"，一条合法语句旁边躺着一条畸形语句时判 `schema_error`，而不是静默取第一条可解析的。
