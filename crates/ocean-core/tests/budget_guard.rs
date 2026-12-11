//! Budget guard: how much a sub-agent is told must not grow silently.
//!
//! Every role prompt is rendered with a representative set of variables and
//! measured against the baseline recorded here, and the injected blocks are
//! measured against the budgets in [`ocean_core::budget`]. Growth is not
//! forbidden, but it has to be a decision: the numbers below are the only
//! record of how much each prompt weighs, so a longer prompt fails this test
//! until someone reads the diff and updates the baseline on purpose. A prompt
//! that got shorter needs no update — the assertion is `size <= baseline`.

use ocean_core::brief::{render_brief, Coverage, EvidenceBrief};
use ocean_core::briefing::{render_briefing, Briefing};
use ocean_core::budget::{MAX_BRIEFING_CHARS, MAX_CONTEXT_BLOCK_CHARS};
use ocean_core::prompts::{
    coder_prompt, docs_prompt, orchestrator_prompt, verifier_prompt, CoderVars, DocsVars,
    OrchestratorVars, VerifierVars,
};

const TASK_ID: &str = "task-7";
const TITLE: &str = "为解析器补充空输入处理";
const TASK: &str = "原始目标：解析器在空输入时会崩溃，请完成这一部分。";
const GOAL: &str = "解析器在空输入时会崩溃，请修复它，并保持 cargo test -p ocean-core 全绿。";

/// A realistic `.ocean/AGENTS.md` block.
const PROJECT_CONTEXT: &str = "\
# 项目上下文

Project Ocean：多智能体协同的项目管理平台（Rust workspace）。

## 目录地图

- crates/ocean-core：领域模型、上下文存储、提示词
- crates/ocean-orchestrator：主代理与调度

## 构建与测试

- cargo test -p ocean-core";

/// A block that fits its budget, and differs from every oversized one at both
/// ends so [`injected`] can tell the two renders apart.
const SENTINEL: &str = "Ω";

fn write_paths() -> Vec<String> {
    vec![
        "crates/ocean-core/src/parser.rs".to_string(),
        "crates/ocean-core/tests/parser.rs".to_string(),
    ]
}

/// The eight elements the host renders for a worker.
fn briefing() -> String {
    render_briefing(&Briefing {
        objective: "为解析器补充空输入处理".to_string(),
        why: "空输入会让编排器在规划阶段 panic".to_string(),
        facts: "crates/ocean-core/src/parser.rs 是唯一入口；现有 3 个解析测试".to_string(),
        ruled_out: "已排除：升级 serde_json".to_string(),
        scope_and_ownership: write_paths(),
        constraints: "不新增依赖；保持 parse_plan 的既有契约".to_string(),
        out_of_scope: "不要改动 crates/ocean-orchestrator".to_string(),
        deliverable: "空输入返回错误而不是 panic，并有测试覆盖".to_string(),
        acceptance: "cargo test -p ocean-core 全绿".to_string(),
        response_format: "不超过 200 字的摘要，附实际运行的命令".to_string(),
    })
}

/// Gaps a previous verification handed back.
fn prior_issues() -> Vec<String> {
    vec![
        "crates/ocean-core/src/parser.rs:42 — 空输入仍然 panic".to_string(),
        "crates/ocean-core/tests/parser.rs — 缺少空输入用例".to_string(),
    ]
}

/// The bounded evidence index a verifier receives.
fn brief() -> String {
    render_brief(&EvidenceBrief {
        objective_digest: "为解析器补充空输入处理".to_string(),
        claim: "空输入现在返回 Err，并补了一个测试".to_string(),
        changed_files: vec!["crates/ocean-core/src/parser.rs".to_string()],
        commands: vec!["cargo test -p ocean-core".to_string()],
        baseline_ref: Some("origin/main".to_string()),
        recent_tail: vec!["全部测试通过".to_string()],
        coverage: Coverage {
            source_message_count: 12,
            ..Coverage::default()
        },
    })
}

fn orchestrator_with(project_context: &str) -> String {
    orchestrator_prompt(&OrchestratorVars {
        goal: GOAL.to_string(),
        project_context: project_context.to_string(),
    })
    .unwrap()
}

fn coder_with(briefing: &str, project_context: &str) -> String {
    coder_prompt(&CoderVars {
        task_id: TASK_ID.to_string(),
        title: TITLE.to_string(),
        task: TASK.to_string(),
        write_paths: write_paths(),
        briefing: briefing.to_string(),
        project_context: project_context.to_string(),
        prior_issues: prior_issues(),
    })
    .unwrap()
}

fn verifier_with(project_context: &str) -> String {
    verifier_prompt(&VerifierVars {
        title: TITLE.to_string(),
        task: TASK.to_string(),
        write_paths: write_paths(),
        brief: brief(),
        project_context: project_context.to_string(),
    })
    .unwrap()
}

fn docs_with(briefing: &str, project_context: &str) -> String {
    docs_prompt(&DocsVars {
        task_id: TASK_ID.to_string(),
        title: TITLE.to_string(),
        task: TASK.to_string(),
        write_paths: write_paths(),
        briefing: briefing.to_string(),
        project_context: project_context.to_string(),
    })
    .unwrap()
}

/// The four role prompts with the fixtures above, in the order of [`BASELINE`].
fn role_prompts() -> [(&'static str, String); 4] {
    [
        ("orchestrator", orchestrator_with(PROJECT_CONTEXT)),
        ("coder", coder_with(&briefing(), PROJECT_CONTEXT)),
        ("verifier", verifier_with(PROJECT_CONTEXT)),
        ("docs", docs_with(&briefing(), PROJECT_CONTEXT)),
    ]
}

/// Rendered size in characters of each prompt from [`role_prompts`], same
/// order. Zero slack on purpose: any growth fails until it is recorded here.
///
/// To update a baseline: run this test, read the rendered size from the failure
/// message, confirm the diff that made the prompt longer is worth its tokens —
/// every prompt is paid for on every task — and then write the new number in
/// the same commit as the change that caused it.
const BASELINE: [(&str, usize); 4] = [
    ("orchestrator", 2_473),
    ("coder", 8_089),
    ("verifier", 4_136),
    ("docs", 4_033),
];

/// What the `long` render injected where the `short` render injected its own
/// block: the stretch of `long` that is neither the template prefix nor the
/// template suffix the two renders share.
fn injected<'a>(long: &'a str, short: &str) -> &'a str {
    let mut start = 0;
    for (a, b) in long.chars().zip(short.chars()) {
        if a != b {
            break;
        }
        start += a.len_utf8();
    }
    let mut end = long.len();
    for (a, b) in long.chars().rev().zip(short.chars().rev()) {
        if a != b {
            break;
        }
        end -= a.len_utf8();
    }
    &long[start..end]
}

#[test]
fn the_rendered_prompts_do_not_grow_past_their_baseline() {
    for ((name, prompt), (baseline_name, baseline)) in role_prompts().into_iter().zip(BASELINE) {
        assert_eq!(name, baseline_name, "BASELINE is out of order");
        let chars = prompt.chars().count();
        assert!(
            chars <= baseline,
            "{name} 提示词渲染为 {chars} 字符，超过基线 {baseline}：\
             注入量增长必须是有意识的决定——确认这次增长值得后，\
             把 tests/budget_guard.rs 里的 {name} 基线改成 {chars}"
        );
    }
}

#[test]
fn the_injected_blocks_stay_inside_their_budgets() {
    let long_context = "项".repeat(MAX_CONTEXT_BLOCK_CHARS + 500);
    for (name, long, short) in [
        (
            "orchestrator",
            orchestrator_with(&long_context),
            orchestrator_with(SENTINEL),
        ),
        (
            "verifier",
            verifier_with(&long_context),
            verifier_with(SENTINEL),
        ),
        (
            "coder",
            coder_with(&briefing(), &long_context),
            coder_with(&briefing(), SENTINEL),
        ),
        (
            "docs",
            docs_with(&briefing(), &long_context),
            docs_with(&briefing(), SENTINEL),
        ),
    ] {
        // The budget covers the truncation note too.
        let block = injected(&long, &short);
        let chars = block.chars().count();
        assert!(
            chars <= MAX_CONTEXT_BLOCK_CHARS,
            "{name} 的项目上下文块注入 {chars} 字符，超过预算 {MAX_CONTEXT_BLOCK_CHARS}"
        );
        assert!(block.contains("已截断"), "{name}：{block}");
        assert!(
            block.contains("完整内容见 .ocean/AGENTS.md"),
            "{name}：{block}"
        );
        // A block that fits is injected verbatim and carries no note.
        assert!(short.contains(SENTINEL), "{name}");
        assert!(!short.contains("已截断"), "{name}");
    }

    let long_briefing = "要".repeat(MAX_BRIEFING_CHARS + 500);
    for (name, long, short) in [
        (
            "coder",
            coder_with(&long_briefing, PROJECT_CONTEXT),
            coder_with(SENTINEL, PROJECT_CONTEXT),
        ),
        (
            "docs",
            docs_with(&long_briefing, PROJECT_CONTEXT),
            docs_with(SENTINEL, PROJECT_CONTEXT),
        ),
    ] {
        let block = injected(&long, &short);
        let chars = block.chars().count();
        assert!(
            chars <= MAX_BRIEFING_CHARS,
            "{name} 的 briefing 块注入 {chars} 字符，超过预算 {MAX_BRIEFING_CHARS}"
        );
        assert!(block.contains("已截断"), "{name}：{block}");
        assert!(
            block.contains(&format!("完整内容见 {TASK_ID}")),
            "{name}：{block}"
        );
        assert!(short.contains(SENTINEL), "{name}");
        assert!(!short.contains("已截断"), "{name}");
    }
}
