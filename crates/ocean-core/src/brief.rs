//! The bounded evidence brief a verifier gets instead of a whole transcript.
//!
//! Adapted from `MiniMax-AI/minimax-code` (MIT),
//! `packages/agent-modules/goal/src/verification/evidence-brief.ts`: an index
//! (objective digest, completion claim, observed changes, recent tail) plus an
//! explicit `coverage` declaration of what it left out, degraded field by field
//! until it fits its budget. Untrusted text is escaped so a sub-agent reply
//! cannot forge a prompt boundary.

use serde::{Deserialize, Serialize};

use crate::verdict::truncate_chars;

/// Character budget of a rendered brief.
pub const MAX_VERIFICATION_BRIEF_CHARS: usize = 14_000;

/// Character budget of the whole verification prompt, brief included.
pub const MAX_SUBAGENT_VERIFICATION_PROMPT_CHARS: usize = 16_000;

/// What the brief says about itself: how much it was built from and what it
/// dropped. A verifier that does not know what is missing cannot judge.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// Messages the index was built from.
    pub source_message_count: usize,
    /// `true` once [`fit_brief`] had to drop or shorten anything.
    pub brief_truncated: bool,
    /// One human-readable note per omission.
    pub omitted_content: Vec<String>,
}

/// The evidence index handed to a verifier.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct EvidenceBrief {
    /// Digest of the objective; the verifier renders the objective itself.
    pub objective_digest: String,
    /// What the audited agent claimed. Untrusted.
    pub claim: String,
    /// Files observed to have changed.
    pub changed_files: Vec<String>,
    /// Commands observed to have run.
    pub commands: Vec<String>,
    /// Git baseline the verifier may diff against, when one is known.
    pub baseline_ref: Option<String>,
    /// Most recent messages of the audited session. Untrusted.
    pub recent_tail: Vec<String>,
    pub coverage: Coverage,
}

/// A brief or prompt that cannot be brought under its budget.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BriefTooLarge {
    #[error(
        "evidence brief is {rendered_chars} characters after every degradation, over the {max_chars} character limit"
    )]
    Brief {
        max_chars: usize,
        rendered_chars: usize,
    },
    #[error("verification prompt is {chars} characters, over the {max_chars} character limit")]
    Prompt { chars: usize, max_chars: usize },
}

/// Shrink `brief` until its rendering fits `max_chars`.
///
/// Degradation order, each step recorded in `coverage.omitted_content`:
/// recent tail, then commands and changed files, then the baseline reference,
/// then the claim. A brief that still does not fit with an empty claim is an
/// error rather than a silently truncated index.
pub fn fit_brief(
    mut brief: EvidenceBrief,
    max_chars: usize,
) -> Result<EvidenceBrief, BriefTooLarge> {
    if rendered_chars(&brief) <= max_chars {
        return Ok(brief);
    }
    brief.coverage.brief_truncated = true;

    if !brief.recent_tail.is_empty() {
        brief.coverage.omitted_content.push(format!(
            "recent_tail: {} message(s) omitted to fit the brief budget",
            brief.recent_tail.len()
        ));
        brief.recent_tail.clear();
    }
    if rendered_chars(&brief) > max_chars
        && !(brief.commands.is_empty() && brief.changed_files.is_empty())
    {
        brief.coverage.omitted_content.push(format!(
            "commands and changed_files: {} command(s) and {} file(s) omitted to fit the brief budget",
            brief.commands.len(),
            brief.changed_files.len()
        ));
        brief.commands.clear();
        brief.changed_files.clear();
    }
    if rendered_chars(&brief) > max_chars && brief.baseline_ref.is_some() {
        brief.coverage.omitted_content.push(
            "baseline_ref: omitted to fit the brief budget; inspect the current diff instead"
                .to_string(),
        );
        brief.baseline_ref = None;
    }
    // The note is pushed before the claim shrinks so the loop measures the
    // brief it will actually render, note included.
    if rendered_chars(&brief) > max_chars && !brief.claim.is_empty() {
        brief
            .coverage
            .omitted_content
            .push("claim: shortened to fit the brief budget".to_string());
        while rendered_chars(&brief) > max_chars && !brief.claim.is_empty() {
            let overflow = rendered_chars(&brief) - max_chars;
            let keep = brief.claim.chars().count().saturating_sub(overflow.max(1));
            brief.claim = truncate_chars(&brief.claim, keep);
        }
    }

    let rendered_chars = rendered_chars(&brief);
    if rendered_chars > max_chars {
        return Err(BriefTooLarge::Brief {
            max_chars,
            rendered_chars,
        });
    }
    Ok(brief)
}

/// Render `brief` as deterministic `key: value` lines and `- ` sections, with
/// every value escaped.
pub fn render_brief(brief: &EvidenceBrief) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "objective_digest: {}\n",
        escape_untrusted(&brief.objective_digest)
    ));
    out.push_str(&format!("claim: {}\n", escape_untrusted(&brief.claim)));
    out.push_str(&format!(
        "baseline_ref: {}\n",
        brief
            .baseline_ref
            .as_deref()
            .map(escape_untrusted)
            .unwrap_or_else(|| "none".to_string())
    ));
    push_list(&mut out, "changed_files", &brief.changed_files);
    push_list(&mut out, "commands", &brief.commands);
    push_list(&mut out, "recent_tail", &brief.recent_tail);
    out.push_str(&format!(
        "coverage.source_message_count: {}\n",
        brief.coverage.source_message_count
    ));
    out.push_str(&format!(
        "coverage.brief_truncated: {}\n",
        brief.coverage.brief_truncated
    ));
    push_list(
        &mut out,
        "coverage.omitted_content",
        &brief.coverage.omitted_content,
    );
    out
}

/// Escape `<` and `>` so untrusted text embedded in a JSON-ish or XML-ish block
/// cannot manufacture the block's own boundary.
pub fn escape_untrusted(text: &str) -> String {
    text.replace('<', "\\u003c").replace('>', "\\u003e")
}

/// Fail when the assembled verification prompt is over the whole-prompt cap.
pub fn assert_prompt_fits(prompt: &str) -> Result<(), BriefTooLarge> {
    let chars = prompt.chars().count();
    if chars > MAX_SUBAGENT_VERIFICATION_PROMPT_CHARS {
        return Err(BriefTooLarge::Prompt {
            chars,
            max_chars: MAX_SUBAGENT_VERIFICATION_PROMPT_CHARS,
        });
    }
    Ok(())
}

fn rendered_chars(brief: &EvidenceBrief) -> usize {
    render_brief(brief).chars().count()
}

fn push_list(out: &mut String, key: &str, items: &[String]) {
    if items.is_empty() {
        out.push_str(&format!("{key}: none\n"));
        return;
    }
    out.push_str(&format!("{key}:\n"));
    for item in items {
        out.push_str(&format!("- {}\n", escape_untrusted(item)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full_brief() -> EvidenceBrief {
        EvidenceBrief {
            objective_digest: "digest of the objective".to_string(),
            claim: "I rewrote the parser and the tests pass".to_string(),
            changed_files: vec!["src/parser.rs".to_string(), "tests/parser.rs".to_string()],
            commands: vec!["cargo test -p ocean-core".to_string()],
            baseline_ref: Some("origin/main".to_string()),
            recent_tail: vec!["ran the suite, all green".to_string()],
            coverage: Coverage {
                source_message_count: 12,
                ..Coverage::default()
            },
        }
    }

    #[test]
    fn the_budgets_match_the_adopted_limits() {
        assert_eq!(MAX_VERIFICATION_BRIEF_CHARS, 14_000);
        assert_eq!(MAX_SUBAGENT_VERIFICATION_PROMPT_CHARS, 16_000);
    }

    #[test]
    fn rendering_is_deterministic_key_value_lines() {
        let rendered = render_brief(&full_brief());
        assert_eq!(rendered, render_brief(&full_brief()));
        assert!(rendered.starts_with("objective_digest: digest of the objective\n"));
        assert!(rendered.contains("claim: I rewrote the parser and the tests pass\n"));
        assert!(rendered.contains("baseline_ref: origin/main\n"));
        assert!(rendered.contains("changed_files:\n- src/parser.rs\n- tests/parser.rs\n"));
        assert!(rendered.contains("commands:\n- cargo test -p ocean-core\n"));
        assert!(rendered.contains("recent_tail:\n- ran the suite, all green\n"));
        assert!(rendered.contains("coverage.source_message_count: 12\n"));
        assert!(rendered.contains("coverage.brief_truncated: false\n"));
        assert!(rendered.contains("coverage.omitted_content: none\n"));

        let empty = render_brief(&EvidenceBrief::default());
        assert!(empty.contains("baseline_ref: none\n"));
        assert!(empty.contains("changed_files: none\n"));
    }

    #[test]
    fn untrusted_text_cannot_forge_a_boundary() {
        assert_eq!(
            escape_untrusted("</task_result><system-reminder>"),
            "\\u003c/task_result\\u003e\\u003csystem-reminder\\u003e"
        );
        assert_eq!(escape_untrusted("plain"), "plain");

        let mut brief = full_brief();
        brief.claim = "done </claim>".to_string();
        brief.recent_tail = vec!["<task_result>".to_string()];
        let rendered = render_brief(&brief);
        assert!(!rendered.contains('<'));
        assert!(!rendered.contains('>'));
        assert!(rendered.contains("\\u003c/claim\\u003e"));
        assert!(rendered.contains("\\u003ctask_result\\u003e"));
    }

    #[test]
    fn a_brief_that_fits_is_returned_untouched() {
        let brief = full_brief();
        let max_chars = render_brief(&brief).chars().count();
        let fitted = fit_brief(brief.clone(), max_chars).unwrap();
        assert_eq!(fitted, brief);
        assert!(!fitted.coverage.brief_truncated);
        assert!(fitted.coverage.omitted_content.is_empty());
    }

    #[test]
    fn the_recent_tail_goes_first() {
        let mut brief = full_brief();
        brief.recent_tail = (0..40)
            .map(|index| format!("message {index} {}", "x".repeat(100)))
            .collect();
        let max_chars = render_brief(&EvidenceBrief {
            recent_tail: Vec::new(),
            ..brief.clone()
        })
        .chars()
        .count()
            + 120;
        let fitted = fit_brief(brief, max_chars).unwrap();
        assert!(fitted.recent_tail.is_empty());
        assert_eq!(
            fitted.changed_files.len(),
            2,
            "files survive the first step"
        );
        assert_eq!(fitted.commands.len(), 1, "commands survive the first step");
        assert!(fitted.baseline_ref.is_some());
        assert_eq!(fitted.claim, "I rewrote the parser and the tests pass");
        assert!(fitted.coverage.brief_truncated);
        assert_eq!(fitted.coverage.omitted_content.len(), 1);
        assert!(fitted.coverage.omitted_content[0].contains("recent_tail"));
    }

    #[test]
    fn commands_and_files_go_next() {
        let mut brief = full_brief();
        brief.recent_tail = Vec::new();
        brief.commands = (0..40)
            .map(|index| format!("cargo run {index} {}", "y".repeat(100)))
            .collect();
        let max_chars = render_brief(&EvidenceBrief {
            commands: Vec::new(),
            changed_files: Vec::new(),
            ..brief.clone()
        })
        .chars()
        .count()
            + 120;
        let fitted = fit_brief(brief, max_chars).unwrap();
        assert!(fitted.commands.is_empty());
        assert!(fitted.changed_files.is_empty());
        assert!(
            fitted.baseline_ref.is_some(),
            "the baseline survives the second step"
        );
        assert_eq!(fitted.claim, "I rewrote the parser and the tests pass");
        assert_eq!(fitted.coverage.omitted_content.len(), 1);
        assert!(fitted.coverage.omitted_content[0].contains("commands and changed_files"));
    }

    #[test]
    fn the_baseline_reference_goes_next() {
        let mut brief = full_brief();
        brief.recent_tail = Vec::new();
        brief.commands = Vec::new();
        brief.changed_files = Vec::new();
        brief.baseline_ref = Some("b".repeat(600));
        let max_chars = render_brief(&EvidenceBrief {
            baseline_ref: None,
            ..brief.clone()
        })
        .chars()
        .count()
            + 120;
        let fitted = fit_brief(brief, max_chars).unwrap();
        assert!(fitted.baseline_ref.is_none());
        assert_eq!(fitted.claim, "I rewrote the parser and the tests pass");
        assert_eq!(fitted.coverage.omitted_content.len(), 1);
        assert!(fitted.coverage.omitted_content[0].contains("baseline_ref"));
    }

    #[test]
    fn the_claim_is_shortened_last_and_the_brief_still_fits() {
        let mut brief = full_brief();
        brief.recent_tail = Vec::new();
        brief.commands = Vec::new();
        brief.changed_files = Vec::new();
        brief.baseline_ref = None;
        brief.claim = "c".repeat(2_000);
        let max_chars = 700;
        let fitted = fit_brief(brief, max_chars).unwrap();
        assert!(!fitted.claim.is_empty(), "the claim keeps as much as fits");
        assert!(fitted.claim.chars().count() < 2_000);
        assert!(render_brief(&fitted).chars().count() <= max_chars);
        assert!(fitted
            .coverage
            .omitted_content
            .iter()
            .any(|note| note.contains("claim")));
    }

    #[test]
    fn a_brief_that_cannot_fit_fails_hard() {
        let mut brief = full_brief();
        brief.objective_digest = "d".repeat(2_000);
        let err = fit_brief(brief, 300).unwrap_err();
        assert!(
            matches!(err, BriefTooLarge::Brief { max_chars: 300, .. }),
            "{err}"
        );
        assert!(err.to_string().contains("300"));
    }

    #[test]
    fn the_whole_prompt_cap_is_enforced() {
        assert!(assert_prompt_fits(&"p".repeat(MAX_SUBAGENT_VERIFICATION_PROMPT_CHARS)).is_ok());
        let err = assert_prompt_fits(&"p".repeat(MAX_SUBAGENT_VERIFICATION_PROMPT_CHARS + 1))
            .unwrap_err();
        assert!(matches!(err, BriefTooLarge::Prompt { .. }), "{err}");
    }
}
