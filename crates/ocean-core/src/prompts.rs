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

use std::collections::BTreeMap;

use anyhow::{bail, Result};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::domain::{Role, VerificationResult};

/// Marker a sub-agent must print at the start of the last line of its final
/// message to report that the task is finished and verified.
pub const COMPLETION_MARKER: &str = "OCEAN_TASK_COMPLETE";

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
    pub title: String,
    pub task: String,
    /// Paths the agent may write, relative to the project root.
    pub write_paths: Vec<String>,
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
    /// What the audited agent claimed; untrusted, only a lead for the audit.
    pub agent_summary: String,
    pub project_context: String,
}

/// Variables of [`docs_prompt`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DocsVars {
    pub title: String,
    pub task: String,
    pub write_paths: Vec<String>,
    pub project_context: String,
}

/// Prompt asking the main agent to decompose `vars.goal` into a task array.
pub fn orchestrator_prompt(vars: &OrchestratorVars) -> Result<String> {
    let mut map = BTreeMap::new();
    map.insert("goal".to_string(), vars.goal.clone());
    map.insert("project_context".to_string(), context_block(&vars.project_context));
    render(ORCHESTRATOR_TEMPLATE, &map)
}

/// Prompt for a coding sub-agent, including the completion protocol.
pub fn coder_prompt(vars: &CoderVars) -> Result<String> {
    let mut map = BTreeMap::new();
    map.insert("title".to_string(), vars.title.clone());
    map.insert("task".to_string(), vars.task.clone());
    map.insert("write_paths".to_string(), write_paths_block(&vars.write_paths));
    map.insert("project_context".to_string(), context_block(&vars.project_context));
    map.insert("prior_issues".to_string(), issues_block(&vars.prior_issues));
    map.insert("completion_marker".to_string(), COMPLETION_MARKER.to_string());
    render(CODER_TEMPLATE, &map)
}

/// Prompt for the independent agent auditing another agent's work.
pub fn verifier_prompt(vars: &VerifierVars) -> Result<String> {
    let mut map = BTreeMap::new();
    map.insert("title".to_string(), vars.title.clone());
    map.insert("task".to_string(), vars.task.clone());
    map.insert("write_paths".to_string(), write_paths_block(&vars.write_paths));
    map.insert("agent_summary".to_string(), vars.agent_summary.clone());
    map.insert("project_context".to_string(), context_block(&vars.project_context));
    render(VERIFIER_TEMPLATE, &map)
}

/// Prompt for producing or refreshing `AGENTS.md` and module `INDEX.md` files.
pub fn docs_prompt(vars: &DocsVars) -> Result<String> {
    let mut map = BTreeMap::new();
    map.insert("title".to_string(), vars.title.clone());
    map.insert("task".to_string(), vars.task.clone());
    map.insert("write_paths".to_string(), write_paths_block(&vars.write_paths));
    map.insert("project_context".to_string(), context_block(&vars.project_context));
    map.insert("completion_marker".to_string(), COMPLETION_MARKER.to_string());
    render(DOCS_TEMPLATE, &map)
}

fn context_block(context: &str) -> String {
    let trimmed = context.trim();
    if trimmed.is_empty() {
        "（项目上下文为空：先阅读项目根目录的 `AGENTS.md` 与相关模块的 `INDEX.md`。）".to_string()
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

#[derive(Deserialize)]
struct Verdict {
    passed: bool,
    #[serde(default)]
    issues: Vec<String>,
}

/// Parse the verifier agent's verdict out of its final message.
///
/// Accepts a bare JSON object, one inside a ```json fence and one surrounded
/// by prose. Anything else fails safe: `passed` is `false` and the issue
/// explains why, because a verdict that cannot be read must never pass.
pub fn parse_verification(text: &str) -> VerificationResult {
    let raw = text.to_string();
    let verdict = match parse_first_json::<Verdict>(text, b'{', b'}') {
        Ok(verdict) => verdict,
        Err(err) => {
            return VerificationResult {
                passed: false,
                issues: vec![format!("verifier verdict could not be parsed: {err:#}")],
                raw,
            }
        }
    };
    // A verdict that passes while listing issues is not trustworthy either.
    if verdict.passed && !verdict.issues.is_empty() {
        let mut issues = vec![
            "verifier verdict is self-contradictory: `passed` is true but issues were listed; treated as failed"
                .to_string(),
        ];
        issues.extend(verdict.issues);
        return VerificationResult {
            passed: false,
            issues,
            raw,
        };
    }
    VerificationResult {
        passed: verdict.passed,
        issues: verdict.issues,
        raw,
    }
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

    fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    #[test]
    fn render_fills_every_placeholder() {
        let out = render(
            "goal={{goal}}; paths={{write_paths}}; again {{goal}}",
            &vars(&[("goal", "ship"), ("write_paths", "src/")]),
        )
        .unwrap();
        assert_eq!(out, "goal=ship; paths=src/; again ship");
        assert_eq!(render("no placeholders", &BTreeMap::new()).unwrap(), "no placeholders");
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
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            project_context: "project map".to_string(),
            prior_issues: vec!["src/parser.rs:1 — empty input panics".to_string()],
        })
        .unwrap();
        assert!(coder.contains("add parser"));
        assert!(coder.contains("- `src/parser.rs`"));
        assert!(coder.contains("1. src/parser.rs:1 — empty input panics"));
        assert!(coder.contains("project map"));
        assert!(coder.contains(COMPLETION_MARKER));

        let verifier = verifier_prompt(&VerifierVars {
            title: "audit parser".to_string(),
            task: "verify the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
            agent_summary: "all done".to_string(),
            project_context: String::new(),
        })
        .unwrap();
        assert!(verifier.contains("all done"));
        assert!(verifier.contains("\"passed\""));

        let orchestrator = orchestrator_prompt(&OrchestratorVars {
            goal: "ship the parser".to_string(),
            project_context: String::new(),
        })
        .unwrap();
        assert!(orchestrator.contains("ship the parser"));

        let docs = docs_prompt(&DocsVars {
            title: "refresh indexes".to_string(),
            task: "write AGENTS.md".to_string(),
            write_paths: vec!["AGENTS.md".to_string()],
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
            assert!(!prompt.contains("{{"), "unfilled placeholder in {name} prompt");
        }
    }

    #[test]
    fn the_coder_prompt_carries_the_unattended_workflow_contract() {
        let prompt = coder_prompt(&CoderVars {
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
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
            assert!(prompt.contains(element), "the coder prompt lacks `{element}`");
        }

        // Nobody answers, so the prompt must forbid stopping for a human and
        // must not smuggle in an approval gate.
        assert!(prompt.contains("绝不向用户请求确认"));
        assert!(prompt.contains("绝不等待人类回复"));
        for gate in ["请确认", "请用户确认", "等待用户确认", "等待人工确认"] {
            assert!(!prompt.contains(gate), "the coder prompt gates on `{gate}`");
        }

        // Ponytail efficiency ladder and the self-review pass.
        for rule in ["效率与自审纪律（Ponytail）", "YAGNI", "自审（报告完成之前）", "ponytail:"] {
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
    fn the_coder_prompt_carries_the_progressive_index_contract() {
        let prompt = coder_prompt(&CoderVars {
            title: "add parser".to_string(),
            task: "implement the parser".to_string(),
            write_paths: vec!["src/parser.rs".to_string()],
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
            assert!(prompt.contains(element), "the coder prompt lacks `{element}`");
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
        assert!(!lowered.contains("passed"), "the coder prompt must not mention `passed`");
        assert!(!lowered.contains("issues"), "the coder prompt must not mention `issues`");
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
    fn verification_accepts_bare_fenced_and_prose_wrapped_json() {
        let bare = parse_verification(r#"{"passed": true, "issues": []}"#);
        assert!(bare.passed);
        assert!(bare.issues.is_empty());
        assert_eq!(bare.raw, r#"{"passed": true, "issues": []}"#);

        let fenced = parse_verification(
            "verdict below\n```json\n{\"passed\": false, \"issues\": [\"src/a.rs:12 — empty input panics\"]}\n```\n",
        );
        assert!(!fenced.passed);
        assert_eq!(fenced.issues, vec!["src/a.rs:12 — empty input panics".to_string()]);

        let wrapped = parse_verification(
            "I ran the tests myself.\n{\"passed\": true, \"issues\": []}\nNothing else to add.",
        );
        assert!(wrapped.passed);
    }

    #[test]
    fn verification_fails_safe_on_unusable_input() {
        for text in [
            "",
            "looks fine to me",
            "{ not json }",
            r#"{"passed": "yes", "issues": []}"#,
            r#"{"passed": true, "issues": ["but src/a.rs:3 is still broken"]}"#,
        ] {
            let result = parse_verification(text);
            assert!(!result.passed, "must fail safe for {text:?}");
            assert!(!result.issues.is_empty(), "must explain itself for {text:?}");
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
            ("unknown role", r#"[{"title": "t", "prompt": "p", "role": "wizard", "batch": 1, "depends_on": [], "write_paths": []}]"#),
            ("orchestrator role", r#"[{"title": "t", "prompt": "p", "role": "orchestrator", "batch": 1, "depends_on": [], "write_paths": []}]"#),
            ("dependency out of range", r#"[{"title": "t", "prompt": "p", "role": "coder", "batch": 1, "depends_on": [3], "write_paths": []}]"#),
            ("self dependency", r#"[{"title": "t", "prompt": "p", "role": "coder", "batch": 1, "depends_on": [0], "write_paths": []}]"#),
            ("empty title", r#"[{"title": "  ", "prompt": "p", "role": "coder", "batch": 1, "depends_on": [], "write_paths": []}]"#),
            ("empty prompt", r#"[{"title": "t", "prompt": "", "role": "coder", "batch": 1, "depends_on": [], "write_paths": []}]"#),
            ("malformed json", r#"[{"title": "t", "prompt": }]"#),
            ("empty plan", "[]"),
            ("no json at all", "I could not decide how to split this goal."),
        ] {
            assert!(parse_plan(text).is_err(), "{label} must be rejected");
        }
    }
}
