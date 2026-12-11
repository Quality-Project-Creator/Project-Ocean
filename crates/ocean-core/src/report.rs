//! The structured report a sub-agent sends instead of free text.
//!
//! Adapted from `deepseek-ai/dsh-superagent-prototype` (MIT), `docs/001-domain.md`:
//! a `Report` is a state plus one concrete question, and "waiting on a person"
//! is never inferred from prose. The grammar is a set of single-line markers
//! read with the same decoration tolerance as the legacy markers in
//! [`crate::verdict`]; a reply that opens a report block and gets it wrong is an
//! error, while a reply without one leaves the legacy markers in charge.
//!
//! ```text
//! OCEAN_REPORT: <state>
//! SUMMARY: <one line of text>
//! QUESTION: <exactly one concrete question>
//! QUESTION_FOR: <pointer to what triggered the question>
//! ```

use serde::{Deserialize, Serialize};

use crate::verdict::{strip_leading_decoration, strip_trailing_decoration, truncate_chars};

/// Label of the report statement. Case-sensitive, like every protocol token.
pub const REPORT_MARKER: &str = "OCEAN_REPORT";

/// The states a report may declare, in the order a prompt lists them.
pub const REPORT_STATES: &[&str] = &[
    "progress", "waiting", "ready", "blocked", "failed", "dropped",
];

/// Field label of the one-line summary. Public so a drift test can assert the
/// templates name the fields this parser reads.
pub const SUMMARY_LABEL: &str = "SUMMARY";

/// Field label of the single question a `waiting` report must carry.
pub const QUESTION_LABEL: &str = "QUESTION";

/// Field label of the optional pointer to whatever triggered the question.
pub const QUESTION_FOR_LABEL: &str = "QUESTION_FOR";

/// A summary is cut to this many characters; the full text stays in the session
/// log behind a read pointer.
pub const MAX_REPORT_SUMMARY_CHARS: usize = 600;

/// What a sub-agent says about its task.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReportState {
    /// Still working; the host keeps probing.
    Progress,
    /// One concrete question for a person; the task waits in the Attention queue.
    Waiting,
    /// Done; the host runs the final-reply gate and the verifier.
    Ready,
    /// Cannot continue.
    Blocked,
    /// Failed for a reason of its own.
    Failed,
    /// Nothing to do; the task ends quietly.
    Dropped,
}

/// A report block read through the grammar.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct WorkerReport {
    pub state: ReportState,
    pub summary: String,
    /// The one question of a [`ReportState::Waiting`] report, `None` otherwise.
    pub question: Option<String>,
    /// Free-form pointer to what triggered the question (task id, event id or
    /// path); only kept next to a question, since a pointer without one names
    /// nothing.
    pub question_for: Option<String>,
    /// `true` when the summary was cut to [`MAX_REPORT_SUMMARY_CHARS`].
    pub summary_truncated: bool,
}

/// Why a reply that opened a report block could not be read.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReportError {
    #[error("reply carries {0} `{marker}` lines; exactly one is required", marker = REPORT_MARKER)]
    MultipleReports(usize),
    #[error("unknown report state `{0}`; expected one of {states}", states = REPORT_STATES.join("|"))]
    UnknownState(String),
    #[error("reply carries {0} `{label}` lines; at most one question is allowed", label = QUESTION_LABEL)]
    MultipleQuestions(usize),
    #[error("a `{label}` needs state `waiting`, but the report state is `{state:?}`", label = QUESTION_LABEL)]
    QuestionWithoutWaiting { state: ReportState },
    #[error("report state `waiting` needs exactly one `{label}` line", label = QUESTION_LABEL)]
    WaitingWithoutQuestion,
    #[error("`{label}` is missing or empty", label = SUMMARY_LABEL)]
    EmptySummary,
}

/// Parse the report block of a sub-agent reply.
///
/// `Ok(None)` when the reply opens no [`REPORT_MARKER`] line at all, so the
/// caller falls back to the legacy markers; `Err` when a block is present but
/// malformed. Legacy marker lines are never consumed: a reply may carry both
/// and the caller decides precedence.
pub fn parse_report(text: &str) -> Result<Option<WorkerReport>, ReportError> {
    let mut states: Vec<&str> = Vec::new();
    let mut questions: Vec<&str> = Vec::new();
    let mut summary: Option<&str> = None;
    let mut question_for: Option<&str> = None;

    for line in text.lines() {
        if let Some(value) = field(line, REPORT_MARKER) {
            states.push(strip_trailing_decoration(strip_leading_decoration(value)));
        } else if let Some(value) = field(line, QUESTION_FOR_LABEL) {
            question_for.get_or_insert(value);
        } else if let Some(value) = field(line, QUESTION_LABEL) {
            questions.push(value);
        } else if let Some(value) = field(line, SUMMARY_LABEL) {
            summary.get_or_insert(value);
        }
    }

    let Some(&raw_state) = states.first() else {
        return Ok(None);
    };
    if states.len() > 1 {
        return Err(ReportError::MultipleReports(states.len()));
    }
    let state = ReportState::from_token(raw_state)
        .ok_or_else(|| ReportError::UnknownState(raw_state.to_string()))?;
    if questions.len() > 1 {
        return Err(ReportError::MultipleQuestions(questions.len()));
    }
    // An empty question line states no question, so `waiting` cannot rest on it.
    let question = questions.first().copied().filter(|value| !value.is_empty());
    if question.is_some() && state != ReportState::Waiting {
        return Err(ReportError::QuestionWithoutWaiting { state });
    }
    if state == ReportState::Waiting && question.is_none() {
        return Err(ReportError::WaitingWithoutQuestion);
    }
    let summary = summary
        .filter(|value| !value.is_empty())
        .ok_or(ReportError::EmptySummary)?;

    Ok(Some(WorkerReport {
        state,
        summary: truncate_chars(summary, MAX_REPORT_SUMMARY_CHARS),
        question: question.map(str::to_string),
        question_for: question
            .and(question_for.filter(|value| !value.is_empty()))
            .map(str::to_string),
        summary_truncated: summary.chars().count() > MAX_REPORT_SUMMARY_CHARS,
    }))
}

impl ReportState {
    /// The state a [`REPORT_MARKER`] line declares, or `None` for a token the
    /// grammar does not know.
    fn from_token(token: &str) -> Option<Self> {
        match token {
            "progress" => Some(ReportState::Progress),
            "waiting" => Some(ReportState::Waiting),
            "ready" => Some(ReportState::Ready),
            "blocked" => Some(ReportState::Blocked),
            "failed" => Some(ReportState::Failed),
            "dropped" => Some(ReportState::Dropped),
            _ => None,
        }
    }
}

/// Value of a line that opens with `label:` — decoration before the label and
/// between label and colon is tolerated — or `None` for any other line.
/// Everything between the label and the colon must be decoration, so `QUESTION`
/// never reads a `QUESTION_FOR` line.
fn field<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    let line = strip_leading_decoration(line);
    let rest = line.strip_prefix(label)?;
    let rest =
        rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '_' | '`' | '~'));
    Some(rest.strip_prefix(':')?.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompts::{reports_completion, COMPLETION_MARKER};
    use crate::verdict::parse_blocked;

    fn report(text: &str) -> WorkerReport {
        parse_report(text).unwrap().expect("a report block")
    }

    #[test]
    fn every_state_parses_and_the_constant_matches_the_enum() {
        assert_eq!(REPORT_STATES.len(), 6);
        for token in REPORT_STATES {
            let mut text = format!("OCEAN_REPORT: {token}\nSUMMARY: did the thing");
            if *token == "waiting" {
                text.push_str("\nQUESTION: which path?");
            }
            let parsed = report(&text);
            let state = ReportState::from_token(token).unwrap();
            assert_eq!(parsed.state, state, "{token}");
            assert_eq!(parsed.summary, "did the thing");
            assert_eq!(parsed.question.is_some(), *token == "waiting", "{token}");
            assert!(parsed.question_for.is_none());
            assert!(!parsed.summary_truncated);
            // The serde name is the token the grammar reads, so a prompt, a
            // stored report and this parser cannot drift apart.
            assert_eq!(
                serde_json::to_string(&state).unwrap(),
                format!("\"{token}\"")
            );
            assert_eq!(
                serde_json::from_str::<ReportState>(&format!("\"{token}\"")).unwrap(),
                state
            );
        }
    }

    #[test]
    fn markdown_decoration_is_tolerated() {
        let parsed = report(
            "> - **OCEAN_REPORT**: waiting\n\
             `SUMMARY`: 需要人确认写路径\n\
             1. **QUESTION**: 写 `src/a.rs` 还是 `src/b.rs`？\n\
             __QUESTION_FOR__: task-42\n",
        );
        assert_eq!(parsed.state, ReportState::Waiting);
        assert_eq!(parsed.summary, "需要人确认写路径");
        assert_eq!(
            parsed.question.as_deref(),
            Some("写 `src/a.rs` 还是 `src/b.rs`？")
        );
        assert_eq!(parsed.question_for.as_deref(), Some("task-42"));

        // A token line keeps its value through trailing decoration too.
        assert_eq!(
            report("OCEAN_REPORT: **ready**.\nSUMMARY: done").state,
            ReportState::Ready
        );
    }

    #[test]
    fn a_reply_without_a_report_block_is_none() {
        for text in [
            "",
            "still working on it",
            "OCEAN_TASK_BLOCKED: no credentials for the registry",
            "I will print OCEAN_REPORT once I am done",
            "SUMMARY: a summary line is not a report block",
        ] {
            assert_eq!(parse_report(text), Ok(None), "{text:?}");
        }
    }

    #[test]
    fn every_malformed_block_is_an_error() {
        let ready = "OCEAN_REPORT: ready\nSUMMARY: done";
        for (label, text, expected) in [
            (
                "unknown state",
                "OCEAN_REPORT: almost\nSUMMARY: done",
                ReportError::UnknownState("almost".to_string()),
            ),
            (
                "empty state",
                "OCEAN_REPORT:\nSUMMARY: done",
                ReportError::UnknownState(String::new()),
            ),
            (
                "two report lines",
                &format!("{ready}\nOCEAN_REPORT: progress"),
                ReportError::MultipleReports(2),
            ),
            (
                "two questions",
                "OCEAN_REPORT: waiting\nSUMMARY: s\nQUESTION: first?\nQUESTION: second?",
                ReportError::MultipleQuestions(2),
            ),
            (
                "question without waiting",
                &format!("{ready}\nQUESTION: which one?"),
                ReportError::QuestionWithoutWaiting {
                    state: ReportState::Ready,
                },
            ),
            (
                "waiting without question",
                "OCEAN_REPORT: waiting\nSUMMARY: s",
                ReportError::WaitingWithoutQuestion,
            ),
            (
                "waiting with an empty question",
                "OCEAN_REPORT: waiting\nSUMMARY: s\nQUESTION:",
                ReportError::WaitingWithoutQuestion,
            ),
            (
                "empty summary",
                "OCEAN_REPORT: ready\nSUMMARY:   ",
                ReportError::EmptySummary,
            ),
            (
                "missing summary",
                "OCEAN_REPORT: ready",
                ReportError::EmptySummary,
            ),
        ] {
            assert_eq!(parse_report(text), Err(expected), "{label}");
        }
    }

    #[test]
    fn a_summary_is_cut_to_the_budget() {
        let exact = "x".repeat(MAX_REPORT_SUMMARY_CHARS);
        let parsed = report(&format!("OCEAN_REPORT: ready\nSUMMARY: {exact}"));
        assert_eq!(parsed.summary, exact);
        assert!(!parsed.summary_truncated);

        let over = "x".repeat(MAX_REPORT_SUMMARY_CHARS + 1);
        let parsed = report(&format!("OCEAN_REPORT: ready\nSUMMARY: {over}"));
        assert_eq!(parsed.summary.chars().count(), MAX_REPORT_SUMMARY_CHARS);
        assert!(parsed.summary_truncated);

        // Multi-byte text is cut on a character boundary, never mid-sequence.
        let wide = "写".repeat(MAX_REPORT_SUMMARY_CHARS + 10);
        let parsed = report(&format!("OCEAN_REPORT: ready\nSUMMARY: {wide}"));
        assert_eq!(parsed.summary.chars().count(), MAX_REPORT_SUMMARY_CHARS);
        assert!(parsed.summary_truncated);
        assert!(parsed.summary.chars().all(|c| c == '写'));
    }

    #[test]
    fn the_question_pointer_is_optional_and_free_form() {
        let bare = report("OCEAN_REPORT: waiting\nSUMMARY: s\nQUESTION: which path?");
        assert_eq!(bare.question.as_deref(), Some("which path?"));
        assert!(bare.question_for.is_none());

        let pointed = report(
            "OCEAN_REPORT: waiting\nSUMMARY: s\nQUESTION: which path?\nQUESTION_FOR: .ocean/sessions/abc.jsonl",
        );
        assert_eq!(
            pointed.question_for.as_deref(),
            Some(".ocean/sessions/abc.jsonl")
        );

        // A pointer without a question names nothing, so it is dropped.
        let stray = report("OCEAN_REPORT: progress\nSUMMARY: s\nQUESTION_FOR: task-42");
        assert!(stray.question.is_none());
        assert!(stray.question_for.is_none());
    }

    #[test]
    fn legacy_markers_are_left_alone() {
        let text = format!(
            "OCEAN_REPORT: blocked\nSUMMARY: 卡在凭据上\nOCEAN_TASK_BLOCKED: no credentials for the registry\n{COMPLETION_MARKER}: 上报完成"
        );
        let parsed = report(&text);
        assert_eq!(parsed.state, ReportState::Blocked);
        assert_eq!(
            parse_blocked(&text),
            Some("no credentials for the registry".to_string())
        );
        assert!(reports_completion(&text));
    }
}
