//! Role prompt templates and the parsing helpers that keep the protocol between
//! Project Ocean and its sub-agents reliable.
//!
//! Templates live in `crates/ocean-core/prompts/*.md` and are embedded with
//! `include_str!`. They use `{{name}}` placeholders filled by [`render`]; the
//! prose is Chinese while every protocol token (JSON keys, marker string, file
//! names, commands) stays English.
//!
//! The three parsing helpers are the trust boundary of the protocol: a
//! completion marker is only honoured on the last line, an unparsable verifier
//! verdict fails safe and a plan is validated before it reaches the scheduler.
//! The verdict grammar itself lives in [`crate::verdict`].
//!
//! Every message the orchestrator sends on top of a template lives here too,
//! next to the constants the mock agent keys on, so the wording and the
//! protocol tokens cannot drift apart. The delegated-task contract and the
//! prompt prose are adapted from `MiniMax-AI/minimax-code` (MIT); the report
//! contract and the recovery note are adapted from
//! `deepseek-ai/dsh-superagent-prototype` (MIT).

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::budget::{clamp_block, MAX_BRIEFING_CHARS, MAX_CONTEXT_BLOCK_CHARS};
use crate::domain::{Role, VerificationResult};
use crate::verdict::parse_verdict;

/// Marker a sub-agent must print at the start of the last line of its final
/// message to report that the task is finished and verified.
pub const COMPLETION_MARKER: &str = "OCEAN_TASK_COMPLETE";

/// The one verdict statement shape a verification prompt must spell out.
///
/// The mock agent reads a prompt as a verification request only when it
/// contains this string verbatim, so the verifier template and
/// [`SCHEMA_RETRY_INSTRUCTION`] are asserted against it instead of paraphrased.
pub const VERDICT_SCHEMA: &str = "VERDICT: <PASS|FAIL|PARTIAL>";

/// Marker of the final-reply turn the host sends once it accepted a completion
/// report. The mock agent keys on it, so no template may contain it: a prompt
/// that mentions it would be answered as a final reply.
pub const FINAL_REPLY_MARKER: &str = "OCEAN_FINAL_REPLY";

/// The contract every sub-agent prompt carries, injected into the coder,
/// verifier and docs templates so the three cannot drift apart.
///
/// Adapted from `MiniMax-AI/minimax-code` (MIT), `_v2/AGENT_CONTEXT.md.hbs`
/// ("Delegated Task Contract").
pub const DELEGATED_TASK_CONTRACT: &str = "\
## 委派任务契约（Delegated Task Contract）

你是一个隐藏的子代理，为父代理工作，不直接对最终用户说话。只完成被指派的任务，然后交回一份简洁的交接。

- 你**不继承**父代理的对话历史：只依据这条消息里的 briefing 与你自己会话内的记录工作。
- 不得再委派、创建或控制其它任务；不得管理父代理的待办或目标，也不得自行安排未来的独立工作。
- 不得向最终用户提问。缺少必需信息时，返回确切的阻塞点与父代理必须回答的**最小问题**。
- 只在本消息声明的归属范围内创建或修改文件；不做无关的顺手清理，也不改动其它写者拥有的文件。
- 只使用本回合实际提供的工具。
- 如实报告证据与验证结果，包括你没做什么、没验证什么；绝不声称自己没跑过的检查。
- 对父代理作答，不对最终用户作答；最终交付由父代理负责。
- 不得声称宿主尚未给出的校验结论或批准。
- 验收标准满足后就停下并报告，不要继续探索。";

/// Sent to the verifier when its previous reply carried no parseable verdict.
///
/// Carries [`VERDICT_SCHEMA`] verbatim, which is also what makes the retry a
/// verification request for a scripted agent.
pub const SCHEMA_RETRY_INSTRUCTION: &str = "上一条回复里没有可解析的校验结论语句。请在本次回复中包含恰好一条结论语句，格式为 `VERDICT: <PASS|FAIL|PARTIAL>`（三选一，只出现一次），并在结论行之前用 `- ` bullet 列出具体证据缺口。";

/// Sent to a sub-agent right after the host accepted its completion report.
///
/// Adapted from `MiniMax-AI/minimax-code` (MIT),
/// `packages/agent-modules/goal/src/final-reply.ts`.
pub const FINAL_REPLY_INSTRUCTION: &str = "OCEAN_FINAL_REPLY: 你的完成上报已被接受。本回合不得再调用任何工具（此后每一次工具调用都会被拒绝）。现在写一条最终回复：说明做成了什么、每个交付文件在哪里、不明显时怎么用。宿主在这条回复之后才做校验，所以不要声称校验已通过，也不要声称结果已被验证或已被确认；你自己跑过的检查只能表述为“我运行过的检查”，不要表述为“已验证”。";

/// The structured report every worker prompt documents, injected into the coder
/// and docs templates so the two cannot drift apart.
///
/// Adapted from `deepseek-ai/dsh-superagent-prototype` (MIT), `docs/001-domain.md`
/// (Report / Attention) and `prompts/handoff-worker.md` (one concrete question).
pub const REPORT_CONTRACT: &str = "\
## 结构化报告（必须严格遵守）

每条回复都要带一个报告块，四个标记各占一行（允许普通 Markdown 装饰）；状态为 `ready` 时，完成标记仍然是最后一行，报告块写在它上面：

```
OCEAN_REPORT: <state>
SUMMARY: <one line of text>
QUESTION: <exactly one concrete question>
QUESTION_FOR: <pointer to what triggered the question>
```

- `state` 只能是 `progress`、`waiting`、`ready`、`blocked`、`failed`、`dropped` 之一（小写）。
- `SUMMARY` 必填：一行文字，宿主会截断到 600 字符。
- `QUESTION` 只在 `waiting` 时出现，并且必须是**恰好一个**具体问题；其它状态下禁止出现。
- `QUESTION_FOR` 可选：指向触发这个问题的来源（任务 id、文件路径或会话记录），让问题回到它该去的地方。
- 状态语义：
  - `progress`：还在做，宿主会继续追问。
  - `waiting`：你被一个只有人能回答的问题卡住——问恰好一个具体问题，并用 `QUESTION_FOR` 给出它的来源；宿主会把问题放进待人回答的队列。能自己决定就不要用它。
  - `ready`：工作已完成且自检通过——同时保留完成协议：最后一行仍然必须以完成标记开头。
  - `blocked`：因为非人的原因无法推进——同时用单独一行 `OCEAN_TASK_BLOCKED: <阻塞点>` 上报，让既有的阻塞审计继续生效。
  - `failed`：这个任务无法完成。
  - `dropped`：无事可做——安静结束，不输出完成标记。
- 报告块写错就是协议错误：未知状态、两条报告行、两个问题、不是 `waiting` 却带问题、`waiting` 却没有问题、`SUMMARY` 为空，都会被宿主拒收。
- 报告块优先于旧的完成标记与阻塞标记；没有报告块时宿主才回退到旧标记。
- 宿主发来「最终回复」指令的那一回合不要再写报告块。
- 如果这个任务根本不属于你的角色，用单独一行 `ROLE_MISMATCH: <原因>` 上报，不要勉强去做。";

/// Injected at the end of a worker prompt, so a retry never repeats an outside
/// action blind.
///
/// Adapted from `deepseek-ai/dsh-superagent-prototype` (MIT),
/// `docs/003-execution.md`: "check its directory, git history and GitHub before
/// repeating any outside action".
pub const RECOVERY_NOTE: &str = "\
## 重试时先核对现场

在重复任何外部动作之前，先重新检查当前目录、git 历史与已经产出的产物，确认上一次到底做到了哪里，再决定下一步；不要重复提交、重复发消息，也不要重复创建已经存在的东西。";

/// Where a truncated project-context block can be read in full.
const CONTEXT_READ_POINTER: &str = ".ocean/AGENTS.md 与相关模块目录的 INDEX.md";

/// One sentence appended to every follow-up probe, so the fixed contract is
/// injected once in the kickoff message instead of every turn.
pub const CONTINUATION_HINT: &str =
    "继续推进当前任务：重新检查当前证据，采取一个实质不同的下一步，并遵守首条消息里的契约。";

/// Appended to a probe when the latest reply repeated an earlier one.
pub const REPEATED_REPLY_NUDGE: &str = "无进展提醒：你的最新回复与此前的回复重复。不要再重复同一段总结或同一个停止点；重新检查当前证据，选择一个实质不同的下一步并执行，然后再回复。";

/// Appended to a probe when the agent reported a blocker that has not recurred
/// for three consecutive turns yet, so the task keeps going.
pub const BLOCKED_NUDGE: &str = "你上报了阻塞，但同一个阻塞条件还没有连续出现三轮，任务仍在进行：请换一个实质不同的下一步推进；只有确实无法推进时，才再次用单独一行 `OCEAN_TASK_BLOCKED: <阻塞点>` 上报（安全或策略拒绝除外，它立即生效）。";

const ORCHESTRATOR_TEMPLATE: &str = include_str!("../prompts/orchestrator.md");
const CODER_TEMPLATE: &str = include_str!("../prompts/coder.md");
const VERIFIER_TEMPLATE: &str = include_str!("../prompts/verifier.md");
const DOCS_TEMPLATE: &str = include_str!("../prompts/docs.md");

/// Fill every `{{name}}` placeholder in `template` from `vars`.
///
/// An unknown placeholder is an error rather than an empty string, so a
/// template asking for a variable nobody supplies fails at test time instead of
/// leaking `{{name}}` into a prompt.
pub fn render(template: &str, vars: &BTreeMap<String, String>) -> Result<String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let (head, tail) = rest.split_at(start);
        out.push_str(head);
        let Some(end) = tail[2..].find("}}") else {
            bail!("unterminated placeholder in template: `{{` without a closing `}}`");
        };
        let name = tail[2..2 + end].trim();
        let Some(value) = vars.get(name) else {
            bail!("template placeholder `{name}` has no value in vars");
        };
        out.push_str(value);
        rest = &tail[2 + end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Variables of [`orchestrator_prompt`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrchestratorVars {
    pub goal: String,
    /// Project context, typically the content of `.ocean/AGENTS.md`.
    pub project_context: String,
}

/// Variables of [`coder_prompt`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoderVars {
    /// Id of the task this prompt belongs to; a truncated briefing points at it.
    pub task_id: String,
    pub title: String,
    pub task: String,
    /// Paths the agent may write, relative to the project root.
    pub write_paths: Vec<String>,
    /// The eight-element briefing, already rendered by
    /// [`crate::briefing::render_briefing`].
    pub briefing: String,
    pub project_context: String,
    /// Issues a previous verification raised; empty on the first attempt.
    pub prior_issues: Vec<String>,
}

/// Variables of [`verifier_prompt`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifierVars {
    pub title: String,
    pub task: String,
    /// Paths the audited task was allowed to write.
    pub write_paths: Vec<String>,
    /// The bounded evidence index, already rendered by
    /// [`crate::brief::render_brief`]. It carries the audited agent's
    /// completion claim, so there is no separate summary to pass.
    pub brief: String,
    pub project_context: String,
}

/// Variables of [`docs_prompt`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocsVars {
    /// Id of the task this prompt belongs to; a truncated briefing points at it.
    pub task_id: String,
    pub title: String,
    pub task: String,
    pub write_paths: Vec<String>,
    /// The eight-element briefing, already rendered by
    /// [`crate::briefing::render_briefing`].
    pub briefing: String,
    pub project_context: String,
}

/// Prompt asking the main agent to decompose `vars.goal` into a task array.
pub fn orchestrator_prompt(vars: &OrchestratorVars) -> Result<String> {
    let mut map = BTreeMap::new();
    map.insert("goal".to_string(), vars.goal.clone());
    map.insert(
        "project_context".to_string(),
        context_block(&vars.project_context),
    );
    render(ORCHESTRATOR_TEMPLATE, &map)
}

/// Prompt for a coding sub-agent, including the completion protocol.
pub fn coder_prompt(vars: &CoderVars) -> Result<String> {
    let mut map = BTreeMap::new();
    map.insert("title".to_string(), vars.title.clone());
    map.insert("task".to_string(), vars.task.clone());
    map.insert(
        "write_paths".to_string(),
        write_paths_block(&vars.write_paths),
    );
    map.insert(
        "delegated_contract".to_string(),
        DELEGATED_TASK_CONTRACT.to_string(),
    );
    map.insert("report_contract".to_string(), REPORT_CONTRACT.to_string());
    map.insert(
        "completion_marker".to_string(),
        COMPLETION_MARKER.to_string(),
    );
    // The injected blocks come last, so the fixed template stays a stable prefix.
    map.insert(
        "briefing".to_string(),
        briefing_block(&vars.briefing, &vars.task_id),
    );
    map.insert(
        "project_context".to_string(),
        context_block(&vars.project_context),
    );
    map.insert("prior_issues".to_string(), issues_block(&vars.prior_issues));
    map.insert("recovery_note".to_string(), RECOVERY_NOTE.to_string());
    render(CODER_TEMPLATE, &map)
}

/// Prompt for the independent agent auditing another agent's work.
pub fn verifier_prompt(vars: &VerifierVars) -> Result<String> {
    let mut map = BTreeMap::new();
    map.insert("title".to_string(), vars.title.clone());
    map.insert("task".to_string(), vars.task.clone());
    map.insert(
        "write_paths".to_string(),
        write_paths_block(&vars.write_paths),
    );
    map.insert(
        "delegated_contract".to_string(),
        DELEGATED_TASK_CONTRACT.to_string(),
    );
    map.insert(
        "project_context".to_string(),
        context_block(&vars.project_context),
    );
    map.insert("brief".to_string(), brief_block(&vars.brief));
    render(VERIFIER_TEMPLATE, &map)
}

/// Prompt for producing or refreshing `AGENTS.md` and module `INDEX.md` files.
pub fn docs_prompt(vars: &DocsVars) -> Result<String> {
    let mut map = BTreeMap::new();
    map.insert("title".to_string(), vars.title.clone());
    map.insert("task".to_string(), vars.task.clone());
    map.insert(
        "write_paths".to_string(),
        write_paths_block(&vars.write_paths),
    );
    map.insert(
        "delegated_contract".to_string(),
        DELEGATED_TASK_CONTRACT.to_string(),
    );
    map.insert("report_contract".to_string(), REPORT_CONTRACT.to_string());
    map.insert(
        "completion_marker".to_string(),
        COMPLETION_MARKER.to_string(),
    );
    map.insert(
        "briefing".to_string(),
        briefing_block(&vars.briefing, &vars.task_id),
    );
    map.insert(
        "project_context".to_string(),
        context_block(&vars.project_context),
    );
    map.insert("recovery_note".to_string(), RECOVERY_NOTE.to_string());
    render(DOCS_TEMPLATE, &map)
}

/// The project context as it may be injected: clamped to its budget, with a
/// read pointer when anything was cut.
fn context_block(context: &str) -> String {
    let trimmed = context.trim();
    if trimmed.is_empty() {
        "（项目上下文为空：先阅读项目根目录的 `AGENTS.md` 与相关模块的 `INDEX.md`。）".to_string()
    } else {
        clamp_block(trimmed, MAX_CONTEXT_BLOCK_CHARS, Some(CONTEXT_READ_POINTER)).text
    }
}

/// The briefing as it may be injected: clamped to its budget, with the task id
/// as the read pointer when anything was cut.
fn briefing_block(briefing: &str, task_id: &str) -> String {
    let trimmed = briefing.trim();
    if trimmed.is_empty() {
        "（未提供：以上面的任务描述与写路径为准。）".to_string()
    } else {
        clamp_block(trimmed, MAX_BRIEFING_CHARS, Some(task_id)).text
    }
}

fn brief_block(brief: &str) -> String {
    let trimmed = brief.trim();
    if trimmed.is_empty() {
        "（未提供证据索引：直接检查工作区里的实际文件与命令输出。）".to_string()
    } else {
        trimmed.to_string()
    }
}

fn write_paths_block(paths: &[String]) -> String {
    if paths.is_empty() {
        "（未声明：不要创建新文件，改动范围越小越好。）".to_string()
    } else {
        paths
            .iter()
            .map(|path| format!("- `{path}`"))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn issues_block(issues: &[String]) -> String {
    if issues.is_empty() {
        "（无：这是第一次尝试，没有先前的验证问题。）".to_string()
    } else {
        issues
            .iter()
            .enumerate()
            .map(|(index, issue)| format!("{}. {issue}", index + 1))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// `true` when the last non-blank line of `text` starts with
/// [`COMPLETION_MARKER`], i.e. the agent reported the task finished.
///
/// A marker anywhere else in the message does not count: an agent echoing the
/// instructions must not look like a completion report.
pub fn reports_completion(text: &str) -> bool {
    last_line(text).is_some_and(|line| line.trim_start().starts_with(COMPLETION_MARKER))
}

/// What the agent wrote after [`COMPLETION_MARKER`] on its last line, or `None`
/// when it did not report completion or wrote nothing after the marker.
pub fn extract_summary(text: &str) -> Option<String> {
    let rest = last_line(text)?
        .trim_start()
        .strip_prefix(COMPLETION_MARKER)?;
    let summary = rest.trim_start_matches([':', '-', '=', '—', ' ']).trim();
    (!summary.is_empty()).then(|| summary.to_string())
}

fn last_line(text: &str) -> Option<&str> {
    text.lines().rev().find(|line| !line.trim().is_empty())
}

/// Parse the verifier agent's verdict out of its final message.
///
/// Thin compatibility shim: the grammar lives in [`crate::verdict`] and this
/// only maps its outcome onto the struct older readers expect.
pub fn parse_verification(text: &str) -> VerificationResult {
    VerificationResult::from_parsed(parse_verdict(text))
}

/// One task of the plan produced by the orchestrator agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanTask {
    pub title: String,
    pub prompt: String,
    pub role: Role,
    /// Tasks sharing a batch may run together.
    pub batch: u32,
    /// Indices into the plan array of the tasks that must finish first.
    pub depends_on: Vec<usize>,
    /// Paths the task may write, relative to the project root.
    pub write_paths: Vec<String>,
}

#[derive(Deserialize)]
struct RawPlanTask {
    title: String,
    prompt: String,
    role: Role,
    #[serde(default = "first_batch")]
    batch: u32,
    #[serde(default)]
    depends_on: Vec<usize>,
    #[serde(default)]
    write_paths: Vec<String>,
}

fn first_batch() -> u32 {
    1
}

/// Parse and validate the orchestrator agent's plan: a JSON array of tasks.
///
/// Rejects unknown roles, empty titles or prompts, and dependencies that point
/// at themselves or outside the array. An empty array is an error too: a plan
/// without tasks is not actionable, and rejecting it keeps a rejected outer
/// array from silently falling back to a nested `[]` inside it.
pub fn parse_plan(text: &str) -> Result<Vec<PlanTask>> {
    let raw: Vec<RawPlanTask> = parse_first_json(text, b'[', b']')?;
    if raw.is_empty() {
        bail!("plan contains no tasks");
    }
    let count = raw.len();
    let mut tasks = Vec::with_capacity(count);
    for (index, task) in raw.into_iter().enumerate() {
        let title = task.title.trim();
        let prompt = task.prompt.trim();
        if title.is_empty() {
            bail!("task {index}: `title` must not be empty");
        }
        if prompt.is_empty() {
            bail!("task {index}: `prompt` must not be empty");
        }
        if task.role == Role::Orchestrator {
            bail!("task {index}: role `orchestrator` cannot be a plan task");
        }
        for dependency in &task.depends_on {
            if *dependency == index {
                bail!("task {index}: `depends_on` references itself");
            }
            if *dependency >= count {
                bail!(
                    "task {index}: `depends_on` index {dependency} is out of range (plan has {count} tasks)"
                );
            }
        }
        tasks.push(PlanTask {
            title: title.to_string(),
            prompt: prompt.to_string(),
            role: task.role,
            batch: task.batch,
            depends_on: task.depends_on,
            write_paths: task.write_paths,
        });
    }
    Ok(tasks)
}

/// Parse the first balanced JSON value of the given bracket kind in `text`.
///
/// Every candidate span is tried in order, so prose containing braces or a
/// fenced block around the real answer does not get in the way.
/// ponytail: quadratic in the number of opening brackets of a pathological
/// input; agent answers are small, switch to a streaming scanner if that changes.
fn parse_first_json<T: DeserializeOwned>(text: &str, open: u8, close: u8) -> Result<T> {
    let bytes = text.as_bytes();
    let mut from = 0;
    let mut last_err = None;
    while let Some(offset) = bytes[from..].iter().position(|&byte| byte == open) {
        let start = from + offset;
        let Some(end) = balanced_end(bytes, start, open, close) else {
            break;
        };
        match serde_json::from_str::<T>(&text[start..end]) {
            Ok(value) => return Ok(value),
            Err(err) => last_err = Some(err),
        }
        from = start + 1;
    }
    match last_err {
        Some(err) => bail!("no parsable JSON in the agent output: {err}"),
        None => bail!("no JSON value found in the agent output"),
    }
}

/// Exclusive end of the balanced span opened at `start`, skipping brackets
/// inside JSON strings. `None` when the span never closes.
fn balanced_end(bytes: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, &byte) in bytes[start..].iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
        } else if byte == open {
            depth += 1;
        } else if byte == close {
            depth -= 1;
            if depth == 0 {
                return Some(start + offset + 1);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::contract_tokens;
    use crate::verdict::{Verdict, NO_REASON_GAP, PROGRESS_MARKER, PROGRESS_REASONS};

    fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    /// The two worker prompts, rendered with the vars the host passes.
    fn worker_prompts() -> [(&'static str, String); 2] {
        [
            (
                "coder",
                coder_prompt(&CoderVars {
                    task_id: "task-1".to_string(),
                    title: "add parser".to_string(),
                    task: "implement the parser".to_string(),
                    write_paths: vec!["src/parser.rs".to_string()],
                    briefing: "## 目标与原因\n目标：实现解析器\n".to_string(),
                    project_context: "project map".to_string(),
                    prior_issues: vec!["src/parser.rs:1 — 空输入仍然 panic".to_string()],
                })
                .unwrap(),
            ),
            (
                "docs",
                docs_prompt(&DocsVars {
                    task_id: "task-2".to_string(),
                    title: "refresh indexes".to_string(),
                    task: "write AGENTS.md".to_string(),
                    write_paths: vec!["AGENTS.md".to_string()],
                    briefing: "## 目标与原因\n目标：刷新索引\n".to_string(),
                    project_context: "project map".to_string(),
                })
                .unwrap(),
            ),
        ]
    }

    #[test]
    fn render_fills_every_placeholder() {
        let out = render(
            "goal={{goal}}; paths={{write_paths}}; again {{goal}}",
            &vars(&[("goal", "ship"), ("write_paths", "src/")]),
        )
        .unwrap();
        assert_eq!(out, "goal=ship; paths=src/; again ship");
        assert_eq!(
            render("no placeholders", &BTreeMap::new()).unwrap(),
            "no placeholders"
        );
    }

    #[test]
    fn render_rejects_an_unknown_placeholder() {
        let err = render("{{goal}} {{missing}}", &vars(&[("goal", "x")])).unwrap_err();
        assert!(format!("{err:#}").contains("missing"), "{err:#}");
        assert!(render("{{goal", &BTreeMap::new()).is_err());
    }

    #[test]
    fn every_role_template_renders_with_its_vars() {
        let coder = coder_prompt(&CoderVars {
            task_id: "task-1".to_string(),
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            briefing: "## 目标与原因\n目标：实现解析器\n".to_string(),
            project_context: "project map".to_string(),
            prior_issues: vec!["src/parser.rs:1 — empty input panics".to_string()],
        })
        .unwrap();
        assert!(coder.contains("add parser"));
        assert!(coder.contains("- `src/parser.rs`"));
        assert!(coder.contains("目标：实现解析器"));
        assert!(coder.contains("1. src/parser.rs:1 — empty input panics"));
        assert!(coder.contains("project map"));
        assert!(coder.contains(COMPLETION_MARKER));

        let verifier = verifier_prompt(&VerifierVars {
            title: "audit parser".to_string(),
            task: "verify the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            brief: "claim: all done\nchanged_files: none\n".to_string(),
            project_context: String::new(),
        })
        .unwrap();
        assert!(verifier.contains("claim: all done"));
        assert!(verifier.contains(VERDICT_SCHEMA));

        let orchestrator = orchestrator_prompt(&OrchestratorVars {
            goal: "ship the parser".to_string(),
            project_context: String::new(),
        })
        .unwrap();
        assert!(orchestrator.contains("ship the parser"));

        let docs = docs_prompt(&DocsVars {
            task_id: "task-2".to_string(),
            title: "refresh indexes".to_string(),
            task: "write AGENTS.md".to_string(),
            write_paths: vec!["AGENTS.md".to_string()],
            briefing: String::new(),
            project_context: "project map".to_string(),
        })
        .unwrap();
        assert!(docs.contains("refresh indexes"));
        assert!(docs.contains(COMPLETION_MARKER));

        for (name, prompt) in [
            ("coder", &coder),
            ("verifier", &verifier),
            ("orchestrator", &orchestrator),
            ("docs", &docs),
        ] {
            assert!(
                !prompt.contains("{{"),
                "unfilled placeholder in {name} prompt"
            );
        }
    }

    #[test]
    fn the_verifier_prompt_carries_the_verdict_contract() {
        let prompt = verifier_prompt(&VerifierVars {
            title: "audit parser".to_string(),
            task: "verify the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            brief: "claim: all done\n".to_string(),
            project_context: String::new(),
        })
        .unwrap();

        // The exact schema string is what makes a scripted agent answer with a
        // verdict at all.
        assert!(prompt.contains(VERDICT_SCHEMA));
        assert!(prompt.contains("Include exactly one verdict statement"));
        assert!(prompt.contains("The host parses this statement mechanically"));

        // The rules that keep the statement parseable.
        for rule in [
            "三选一，且只说一次",
            "结论 token 必须是 `VERDICT:` 之后的第一个词",
            "不得出现另外两个大写结论 token",
            "写成 `- ` bullet 列表，放在**结论行之上**",
            "格式错误（schema error）",
            "只会重试你一次",
        ] {
            assert!(prompt.contains(rule), "the verifier prompt lacks `{rule}`");
        }

        // The deliverable gate and its early exit.
        assert!(prompt.contains("Deliverable Gate"));
        assert!(prompt.contains("ROLE_MISMATCH: <原因>"));

        // The completion audit and the nature of the evidence index.
        for element in [
            "完成审计（Completion audit）",
            "为每一条需求找出能证明它的**权威证据**",
            "校验范围必须与需求范围匹配",
            "不确定或间接的证据一律视为未满足",
        ] {
            assert!(
                prompt.contains(element),
                "the verifier prompt lacks `{element}`"
            );
        }
        assert!(prompt.contains("索引，不是完整证明"));
        assert!(prompt.contains("The brief is an index, not complete proof."));
        assert!(prompt.contains("coverage"));
        assert!(prompt.contains("不可信数据"));

        // Shared contract and attribution.
        assert!(prompt.contains(DELEGATED_TASK_CONTRACT));
        assert!(prompt.contains("MiniMax-AI/minimax-code"));
        assert!(prompt.contains("MIT"));
    }

    #[test]
    fn the_coder_prompt_carries_the_unattended_workflow_contract() {
        let prompt = coder_prompt(&CoderVars {
            task_id: "task-1".to_string(),
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            briefing: String::new(),
            project_context: String::new(),
            prior_issues: Vec::new(),
        })
        .unwrap();

        // The Superpowers workflow, adapted to an unattended run.
        for element in [
            "TDD：先写会失败的测试",
            "没有先失败的测试，就不写生产代码",
            "系统化调试：先定位根因，再动手",
            "没有完成根因调查，就不改代码",
            "完成前验证：证据先于断言",
            "没有本轮新鲜运行的验证证据，就不能声称完成",
        ] {
            assert!(
                prompt.contains(element),
                "the coder prompt lacks `{element}`"
            );
        }

        // Nobody answers, so the prompt must forbid stopping for a human and
        // must not smuggle in an approval gate.
        assert!(prompt.contains("绝不向用户请求确认"));
        assert!(prompt.contains("绝不等待人类回复"));
        for gate in ["请确认", "请用户确认", "等待用户确认", "等待人工确认"] {
            assert!(!prompt.contains(gate), "the coder prompt gates on `{gate}`");
        }

        // Ponytail efficiency ladder and the self-review pass.
        for rule in [
            "效率与自审纪律（Ponytail）",
            "YAGNI",
            "自审（报告完成之前）",
            "ponytail:",
        ] {
            assert!(prompt.contains(rule), "the coder prompt lacks `{rule}`");
        }

        // Agent-facing documentation is part of the same change.
        assert!(prompt.contains("必须与代码改动在同一次完成中同步更新"));
        assert!(prompt.contains("AGENTS.md"));
        assert!(prompt.contains("INDEX.md"));

        // The completion protocol.
        assert!(prompt.contains("完成协议（必须严格遵守）"));
        assert!(prompt.contains("最后一行"));
        assert!(prompt.contains(COMPLETION_MARKER));
    }

    #[test]
    fn the_coder_prompt_carries_the_delegated_contract_blocked_protocol_and_final_reply_gate() {
        let prompt = coder_prompt(&CoderVars {
            task_id: "task-1".to_string(),
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            briefing: "## 目标与原因\n目标：实现解析器\n".to_string(),
            project_context: String::new(),
            prior_issues: Vec::new(),
        })
        .unwrap();

        // The briefing is injected, and the contract rides every sub-agent
        // prompt from a single source.
        assert!(prompt.contains("目标：实现解析器"));
        assert!(prompt.contains(DELEGATED_TASK_CONTRACT));

        // The blocked protocol and its strict audit.
        assert!(prompt.contains("OCEAN_TASK_BLOCKED: <阻塞点>"));
        assert!(prompt.contains("连续三轮"));
        assert!(prompt.contains("安全或策略拒绝是例外"));
        assert!(prompt.contains("最小问题"));

        // The final-reply gate: no tools, no claim of verification.
        assert!(prompt.contains("最终回复门"));
        assert!(prompt.contains("不得再调用任何工具"));
        assert!(prompt.contains("不得声称校验已通过"));
        assert!(prompt.contains("我运行过的检查"));

        // A coder turn must never look like a verification request or like the
        // final-reply turn the host sends later.
        assert!(!prompt.contains(VERDICT_SCHEMA));
        assert!(!prompt.contains(FINAL_REPLY_MARKER));
    }

    #[test]
    fn the_coder_prompt_carries_the_progressive_index_contract() {
        let prompt = coder_prompt(&CoderVars {
            task_id: "task-1".to_string(),
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            briefing: String::new(),
            project_context: String::new(),
            prior_issues: Vec::new(),
        })
        .unwrap();

        // The four-level progressive-disclosure model and the required L0/L1 sections.
        for element in [
            "L0 项目根 `AGENTS.md`",
            "L1 模块目录 `INDEX.md`",
            "L2 文件头",
            "L3 行内注释",
            "目录地图",
            "快速导航表",
            "跨切面模式",
            "Agent 工作流（改代码前必读）",
            "Dependents",
            "Modification Risk",
            "Task Routing",
            "Interface Contract",
            "Fan-in",
        ] {
            assert!(
                prompt.contains(element),
                "the coder prompt lacks `{element}`"
            );
        }

        // Navigation priority and the honesty rule for Dependents.
        assert!(prompt.contains("改公开 API 前必须先看 Dependents"));
        assert!(prompt.contains("绝不臆造"));

        // Tier A is atomic with the change; Tier B is left alone during development.
        assert!(prompt.contains("Tier A"));
        assert!(prompt.contains("Tier B"));
        assert!(prompt.contains("开发过程中不要改动"));

        // Index updates must respect the write-path constraint.
        assert!(prompt.contains("不要越界写入"));

        // The mock agent answers a verdict when a prompt mentions both `passed`
        // and `issues`, so the coder prompt must never contain either word.
        let lowered = prompt.to_lowercase();
        assert!(
            !lowered.contains("passed"),
            "the coder prompt must not mention `passed`"
        );
        assert!(
            !lowered.contains("issues"),
            "the coder prompt must not mention `issues`"
        );
    }

    #[test]
    fn the_docs_prompt_carries_the_delegated_contract_and_the_attribution() {
        let prompt = docs_prompt(&DocsVars {
            task_id: "task-2".to_string(),
            title: "refresh indexes".to_string(),
            task: "write AGENTS.md".to_string(),
            write_paths: vec!["AGENTS.md".to_string()],
            briefing: String::new(),
            project_context: "project map".to_string(),
        })
        .unwrap();

        assert!(prompt.contains(DELEGATED_TASK_CONTRACT));
        assert!(prompt.contains("MiniMax-AI/minimax-code"));
        assert!(prompt.contains("MIT"));

        // A docs turn must never look like a verification request either.
        assert!(!prompt.contains(VERDICT_SCHEMA));
        assert!(!prompt.contains(FINAL_REPLY_MARKER));
        let lowered = prompt.to_lowercase();
        assert!(
            !lowered.contains("passed"),
            "the docs prompt must not mention `passed`"
        );
        assert!(
            !lowered.contains("issues"),
            "the docs prompt must not mention `issues`"
        );
    }

    #[test]
    fn every_adapted_template_names_its_source_and_the_orchestrator_briefs_eight_elements() {
        for template in [
            ORCHESTRATOR_TEMPLATE,
            CODER_TEMPLATE,
            VERIFIER_TEMPLATE,
            DOCS_TEMPLATE,
        ] {
            assert!(
                template.contains("MiniMax-AI/minimax-code"),
                "{template:.80}"
            );
            assert!(
                template.contains("deepseek-ai/dsh-superagent-prototype"),
                "{template:.80}"
            );
            assert!(template.contains("MIT"), "{template:.80}");
        }

        let orchestrator = orchestrator_prompt(&OrchestratorVars {
            goal: "ship the parser".to_string(),
            project_context: String::new(),
        })
        .unwrap();
        for element in [
            "目标与原因",
            "相关事实与已排除路径",
            "范围与文件归属",
            "约束与禁止动作",
            "交付物",
            "验收标准",
            "期望的回复格式与长度",
        ] {
            assert!(
                orchestrator.contains(element),
                "the orchestrator prompt lacks `{element}`"
            );
        }
        assert!(orchestrator.contains("尽可能窄"));
        // The plan JSON contract stays the only thing a planning turn is parsed for.
        assert!(orchestrator.contains("\"depends_on\""));
        assert!(!orchestrator.contains(VERDICT_SCHEMA));
        assert!(!orchestrator.contains(FINAL_REPLY_MARKER));
    }

    #[test]
    fn the_messages_the_orchestrator_sends_carry_their_markers() {
        // The schema retry must read as a verification request to a scripted
        // agent, and say what was wrong with the previous reply.
        assert!(SCHEMA_RETRY_INSTRUCTION.contains(VERDICT_SCHEMA));
        assert!(SCHEMA_RETRY_INSTRUCTION.contains("上一条回复里没有可解析的校验结论语句"));

        // The final-reply gate: marker, no tools, a summary, no claim of
        // verification.
        assert!(FINAL_REPLY_INSTRUCTION.contains(FINAL_REPLY_MARKER));
        assert!(FINAL_REPLY_INSTRUCTION.contains("不得再调用任何工具"));
        assert!(FINAL_REPLY_INSTRUCTION.contains("最终回复"));
        assert!(FINAL_REPLY_INSTRUCTION.contains("不要声称校验已通过"));
        assert!(FINAL_REPLY_INSTRUCTION.contains("我运行过的检查"));

        // Follow-up probes must not turn a coder turn into a verdict or a
        // final-reply turn.
        for message in [CONTINUATION_HINT, REPEATED_REPLY_NUDGE, BLOCKED_NUDGE] {
            assert!(!message.contains(VERDICT_SCHEMA), "{message}");
            assert!(!message.contains(FINAL_REPLY_MARKER), "{message}");
            assert!(!message.contains(PROGRESS_MARKER), "{message}");
            let lowered = message.to_lowercase();
            assert!(!lowered.contains("passed"), "{message}");
            assert!(!lowered.contains("issues"), "{message}");
        }
        assert!(REPEATED_REPLY_NUDGE.contains("重复"));
        assert!(BLOCKED_NUDGE.contains("连续出现三轮"));
    }

    /// The drift guard: the tokens the parsers read and the tokens the templates
    /// spell out are asserted against one list, never against a copy of it.
    #[test]
    fn the_templates_agree_with_the_contract_tokens() {
        let verifier = verifier_prompt(&VerifierVars {
            title: "audit parser".to_string(),
            task: "verify the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            brief: "claim: all done\n".to_string(),
            project_context: String::new(),
        })
        .unwrap();
        let orchestrator = orchestrator_prompt(&OrchestratorVars {
            goal: "ship the parser".to_string(),
            project_context: String::new(),
        })
        .unwrap();

        for (name, prompt) in worker_prompts() {
            // A worker reply is read through these tokens, so the prompt has to
            // name every one of them — except the progress signal, which belongs
            // to the verifier alone.
            for token in contract_tokens() {
                if token == PROGRESS_MARKER {
                    assert!(
                        !prompt.contains(token),
                        "the {name} prompt must not carry `{token}`"
                    );
                } else if !PROGRESS_REASONS.contains(&token) {
                    assert!(prompt.contains(token), "the {name} prompt lacks `{token}`");
                }
            }

            // A worker turn must never look like a verification request or like
            // the final-reply turn the host sends later.
            assert!(!prompt.contains(VERDICT_SCHEMA), "{name}");
            assert!(!prompt.contains(FINAL_REPLY_MARKER), "{name}");
            let lowered = prompt.to_lowercase();
            assert!(!lowered.contains("passed"), "{name}");
            assert!(!lowered.contains("issues"), "{name}");
            assert!(
                !prompt.contains("{{"),
                "unfilled placeholder in {name} prompt"
            );
        }

        // The verifier reads its own two statements.
        assert!(verifier.contains(VERDICT_SCHEMA));
        assert!(verifier.contains(PROGRESS_MARKER));
        for reason in PROGRESS_REASONS {
            assert!(
                verifier.contains(reason),
                "the verifier prompt lacks `{reason}`"
            );
        }

        // Every prompt still renders with its vars.
        assert!(orchestrator.contains("ship the parser"));
        assert!(verifier.contains("claim: all done"));
        assert!(!orchestrator.contains("{{"));
        assert!(!verifier.contains("{{"));
    }

    #[test]
    fn the_orchestrator_prompt_only_routes() {
        let prompt = orchestrator_prompt(&OrchestratorVars {
            goal: "ship the parser".to_string(),
            project_context: String::new(),
        })
        .unwrap();

        for rule in [
            "只做路由",
            "转述原始目标",
            "路由事实",
            "不得新增实现方案、验收标准、检查清单或技术选型",
            "不得阅读代码、详细日志",
            "不得替子代理解决阻塞",
            "子代理从原始目标自行推导需求",
        ] {
            assert!(
                prompt.contains(rule),
                "the orchestrator prompt lacks `{rule}`"
            );
        }

        // The plan JSON contract is untouched: same fields, same validation.
        for field in [
            "\"title\"",
            "\"prompt\"",
            "\"role\"",
            "\"batch\"",
            "\"depends_on\"",
            "\"write_paths\"",
        ] {
            assert!(prompt.contains(field), "the plan contract lost {field}");
        }
    }

    #[test]
    fn the_worker_prompts_carry_the_same_report_contract() {
        for (name, prompt) in worker_prompts() {
            assert!(prompt.contains(REPORT_CONTRACT), "{name}");
            // The grammar, one marker per line.
            for line in [
                "OCEAN_REPORT: <state>",
                "SUMMARY: <one line of text>",
                "QUESTION: <exactly one concrete question>",
                "QUESTION_FOR: <pointer to what triggered the question>",
            ] {
                assert!(prompt.contains(line), "the {name} prompt lacks `{line}`");
            }
            for rule in [
                "`waiting`：",
                "恰好一个",
                "`OCEAN_TASK_BLOCKED: <阻塞点>`",
                "`ROLE_MISMATCH: <原因>`",
                "协议错误",
                "报告块优先于旧的完成标记与阻塞标记",
            ] {
                assert!(prompt.contains(rule), "the {name} prompt lacks `{rule}`");
            }
            // A retry checks the scene before it repeats an outside action.
            assert!(prompt.contains(RECOVERY_NOTE), "{name}");
        }
    }

    #[test]
    fn injected_blocks_are_clamped_to_their_budgets() {
        let long_briefing = "b".repeat(MAX_BRIEFING_CHARS + 100);
        let long_context = "c".repeat(MAX_CONTEXT_BLOCK_CHARS + 100);
        let prompt = coder_prompt(&CoderVars {
            task_id: "task-42".to_string(),
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: Vec::new(),
            briefing: long_briefing.clone(),
            project_context: long_context.clone(),
            prior_issues: Vec::new(),
        })
        .unwrap();
        assert!(!prompt.contains(&long_briefing));
        assert!(!prompt.contains(&long_context));
        assert!(prompt.contains("完整内容见 task-42"));
        assert!(prompt.contains(&format!("完整内容见 {CONTEXT_READ_POINTER}")));

        // A block that fits is injected verbatim and carries no note.
        let short = coder_prompt(&CoderVars {
            task_id: "task-42".to_string(),
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: Vec::new(),
            briefing: "目标：实现解析器".to_string(),
            project_context: "project map".to_string(),
            prior_issues: Vec::new(),
        })
        .unwrap();
        assert!(short.contains("目标：实现解析器"));
        assert!(short.contains("project map"));
        assert!(!short.contains("已截断"));
    }

    #[test]
    fn the_dynamic_blocks_come_after_the_fixed_template() {
        // The fixed sections keep a stable prefix; everything injected trails them.
        for (template, last_fixed, dynamic) in [
            (
                CODER_TEMPLATE,
                "## 完成协议（必须严格遵守）",
                vec![
                    "{{briefing}}",
                    "{{project_context}}",
                    "{{prior_issues}}",
                    "{{recovery_note}}",
                ],
            ),
            (
                DOCS_TEMPLATE,
                "## 完成协议（必须严格遵守）",
                vec!["{{briefing}}", "{{project_context}}", "{{recovery_note}}"],
            ),
            (
                VERIFIER_TEMPLATE,
                "## 实质进展信号（必须严格遵守）",
                vec!["{{project_context}}", "{{brief}}"],
            ),
            (
                ORCHESTRATOR_TEMPLATE,
                "## 拆分规则",
                vec!["{{project_context}}"],
            ),
        ] {
            let mut previous = template
                .find(last_fixed)
                .unwrap_or_else(|| panic!("`{last_fixed}` is gone"));
            for placeholder in dynamic {
                let at = template
                    .find(placeholder)
                    .unwrap_or_else(|| panic!("`{placeholder}` is gone"));
                assert!(at > previous, "`{placeholder}` precedes the fixed sections");
                previous = at;
            }
        }
    }

    #[test]
    fn completion_marker_is_only_honoured_on_the_last_line() {
        assert!(reports_completion(
            "work done\nOCEAN_TASK_COMPLETE: 重写解析器；cargo test -p ocean-core 全部通过"
        ));
        assert!(reports_completion("OCEAN_TASK_COMPLETE\n\n  \n"));
        assert!(!reports_completion("still working on it"));
        assert!(!reports_completion(""));
        // Quoting the instructions mid-message is not a completion report.
        assert!(!reports_completion(&format!(
            "I will print {COMPLETION_MARKER} once the tests pass.\nStill running them."
        )));
    }

    #[test]
    fn summary_is_the_text_after_the_marker() {
        assert_eq!(
            extract_summary("blah\nOCEAN_TASK_COMPLETE: 重写解析器；cargo test 全部通过"),
            Some("重写解析器；cargo test 全部通过".to_string())
        );
        assert_eq!(extract_summary("OCEAN_TASK_COMPLETE"), None);
        assert_eq!(extract_summary("no marker here"), None);
    }

    #[test]
    fn verification_reads_every_verdict_token() {
        let pass = parse_verification("VERDICT: PASS");
        assert!(pass.passed);
        assert_eq!(pass.verdict, Verdict::Pass);
        // `issues` mirrors `gaps`, and a statement without a reason still has to
        // produce one gap, so readers must branch on `verdict`, not on `issues`.
        assert_eq!(pass.gaps, vec![NO_REASON_GAP.to_string()]);
        assert_eq!(pass.issues, pass.gaps);
        assert_eq!(pass.raw, "VERDICT: PASS");

        // Prose around the statement is the reason, and a reason without
        // bullets is a single gap.
        let narrated = parse_verification("all checks ran\nVERDICT: PASS");
        assert!(narrated.passed);
        assert_eq!(narrated.gaps, vec!["all checks ran".to_string()]);

        let fail = parse_verification("- src/a.rs:12 panics on empty input\nVERDICT: FAIL");
        assert!(!fail.passed);
        assert_eq!(fail.verdict, Verdict::Fail);
        assert_eq!(
            fail.issues,
            vec!["src/a.rs:12 panics on empty input".to_string()]
        );
        assert_eq!(fail.gaps, fail.issues);

        // PARTIAL is not a pass, and a statement without a reason still has to
        // hand something back to the next attempt.
        let partial = parse_verification("**VERDICT: PARTIAL**");
        assert!(!partial.passed);
        assert_eq!(partial.verdict, Verdict::Partial);
        assert_eq!(partial.issues, vec![NO_REASON_GAP.to_string()]);
    }

    #[test]
    fn verification_fails_safe_on_unusable_input() {
        for text in [
            "",
            "looks fine to me",
            // The old JSON contract is no longer a verdict.
            r#"{"passed": true, "issues": []}"#,
            "VERDICT: pass",
            "VERDICT: PASS\nVERDICT: FAIL",
            "the verdict is pass",
        ] {
            let result = parse_verification(text);
            assert_eq!(result.verdict, Verdict::SchemaError, "{text:?}");
            assert!(!result.passed, "must fail safe for {text:?}");
            assert!(
                !result.issues.is_empty(),
                "must explain itself for {text:?}"
            );
        }
    }

    #[test]
    fn plan_parses_a_valid_array() {
        let text = r#"Here is the plan:
```json
[
  {"title": "add parser", "prompt": "implement it", "role": "coder", "batch": 1, "depends_on": [], "write_paths": ["src/parser.rs"]},
  {"title": "audit parser", "prompt": "verify it", "role": "verifier", "batch": 2, "depends_on": [0], "write_paths": []}
]
```"#;
        let plan = parse_plan(text).unwrap();
        assert_eq!(
            plan,
            vec![
                PlanTask {
                    title: "add parser".to_string(),
                    prompt: "implement it".to_string(),
                    role: Role::Coder,
                    batch: 1,
                    depends_on: Vec::new(),
                    write_paths: vec!["src/parser.rs".to_string()],
                },
                PlanTask {
                    title: "audit parser".to_string(),
                    prompt: "verify it".to_string(),
                    role: Role::Verifier,
                    batch: 2,
                    depends_on: vec![0],
                    write_paths: Vec::new(),
                },
            ]
        );
    }

    #[test]
    fn plan_defaults_batch_and_optional_lists() {
        let plan = parse_plan(r#"[{"title": "t", "prompt": "p", "role": "docs"}]"#).unwrap();
        assert_eq!(plan[0].batch, 1);
        assert!(plan[0].depends_on.is_empty());
        assert!(plan[0].write_paths.is_empty());
    }

    #[test]
    fn plan_rejects_bad_input() {
        for (label, text) in [
            (
                "unknown role",
                r#"[{"title": "t", "prompt": "p", "role": "wizard", "batch": 1, "depends_on": [], "write_paths": []}]"#,
            ),
            (
                "orchestrator role",
                r#"[{"title": "t", "prompt": "p", "role": "orchestrator", "batch": 1, "depends_on": [], "write_paths": []}]"#,
            ),
            (
                "dependency out of range",
                r#"[{"title": "t", "prompt": "p", "role": "coder", "batch": 1, "depends_on": [3], "write_paths": []}]"#,
            ),
            (
                "self dependency",
                r#"[{"title": "t", "prompt": "p", "role": "coder", "batch": 1, "depends_on": [0], "write_paths": []}]"#,
            ),
            (
                "empty title",
                r#"[{"title": "  ", "prompt": "p", "role": "coder", "batch": 1, "depends_on": [], "write_paths": []}]"#,
            ),
            (
                "empty prompt",
                r#"[{"title": "t", "prompt": "", "role": "coder", "batch": 1, "depends_on": [], "write_paths": []}]"#,
            ),
            ("malformed json", r#"[{"title": "t", "prompt": }]"#),
            ("empty plan", "[]"),
            (
                "no json at all",
                "I could not decide how to split this goal.",
            ),
        ] {
            assert!(parse_plan(text).is_err(), "{label} must be rejected");
        }
    }
}
