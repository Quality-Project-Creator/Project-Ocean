//! Injection budgets: what a sub-agent is told inline and what it is pointed to.
//!
//! Adapted from `deepseek-ai/dsh-superagent-prototype` (MIT), `docs/007-architecture.md`:
//! the assignment text of a worker's first message is capped, a report summary
//! is capped, and only truncated content gets a read pointer. The budget covers
//! the note as well, so a block that was cut stays inside its budget and still
//! says where the rest lives.

use crate::prompts::COMPLETION_MARKER;
use crate::report::{REPORT_MARKER, REPORT_STATES};
use crate::verdict::{BLOCKED_MARKER, PROGRESS_MARKER, PROGRESS_REASONS, ROLE_MISMATCH_MARKER};

/// Character budget of the briefing injected into a worker's first message.
pub const MAX_BRIEFING_CHARS: usize = 1_500;

/// Character budget of a project context block injected into a prompt.
pub const MAX_CONTEXT_BLOCK_CHARS: usize = 4_000;

/// A block brought under its budget.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClampedBlock {
    /// The block as it may be injected: the kept prefix plus, when anything was
    /// cut, the truncation note. Never longer than the budget it was clamped to.
    pub text: String,
    pub truncated: bool,
    /// Length of the block before clamping, in characters.
    pub original_chars: usize,
    /// The read pointer attached to a truncated block; `None` when nothing was
    /// cut, because then there is nothing to read up on.
    pub pointer: Option<String>,
}

/// Marks the place where a block was cut.
const ELLIPSIS: &str = "…";

/// Cut `text` to `max_chars` characters and, when something was cut, append a
/// note naming the original length and where the full text can be read.
///
/// The budget covers the note too: the body is cut to whatever room the note
/// leaves, so the returned text never exceeds `max_chars`. The cut is on a
/// character boundary, so a multi-byte sequence is never split. A block that
/// already fits is returned untouched and carries no pointer.
pub fn clamp_block(text: &str, max_chars: usize, pointer: Option<&str>) -> ClampedBlock {
    let original_chars = text.chars().count();
    if original_chars <= max_chars {
        return ClampedBlock {
            text: text.to_string(),
            truncated: false,
            original_chars,
            pointer: None,
        };
    }
    let note = note_within(original_chars, pointer, max_chars);
    let mut kept: String = text
        .chars()
        .take(max_chars - note.chars().count())
        .collect();
    kept.push_str(&note);
    ClampedBlock {
        text: kept,
        truncated: true,
        original_chars,
        pointer: pointer.map(str::to_string),
    }
}

/// The note a truncated block ends with: the full one when it fits the budget,
/// otherwise the shortest form that still points at the rest. A pointer is
/// never cut in half, so a budget too small for it keeps the ellipsis alone.
fn note_within(original_chars: usize, pointer: Option<&str>, max_chars: usize) -> String {
    [
        truncation_note(original_chars, pointer),
        pointer_note(pointer),
    ]
    .into_iter()
    .find(|note| note.chars().count() <= max_chars)
    .unwrap_or_else(|| ELLIPSIS.chars().take(max_chars).collect())
}

fn truncation_note(original_chars: usize, pointer: Option<&str>) -> String {
    match pointer {
        Some(pointer) => {
            format!("{ELLIPSIS}（已截断，原文 {original_chars} 字符；完整内容见 {pointer}）")
        }
        None => format!("{ELLIPSIS}（已截断，原文 {original_chars} 字符）"),
    }
}

/// The full note without its prose: the ellipsis and the read pointer.
fn pointer_note(pointer: Option<&str>) -> String {
    match pointer {
        Some(pointer) => format!("{ELLIPSIS}（见 {pointer}）"),
        None => ELLIPSIS.to_string(),
    }
}

/// Every protocol token a sub-agent prompt is expected to mention: the report
/// marker and its states, the progress marker and its reasons, the blocked and
/// role-mismatch markers and the completion marker. A drift test asserts the
/// templates against this list instead of against a copy of it.
pub fn contract_tokens() -> Vec<&'static str> {
    let mut tokens = vec![REPORT_MARKER];
    tokens.extend(REPORT_STATES.iter().copied());
    tokens.push(PROGRESS_MARKER);
    tokens.extend(PROGRESS_REASONS.iter().copied());
    tokens.push(BLOCKED_MARKER);
    tokens.push(ROLE_MISMATCH_MARKER);
    tokens.push(COMPLETION_MARKER);
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::MAX_REPORT_SUMMARY_CHARS;

    #[test]
    fn the_budgets_match_the_adopted_limits() {
        assert_eq!(MAX_BRIEFING_CHARS, 1_500);
        assert_eq!(MAX_CONTEXT_BLOCK_CHARS, 4_000);
        assert_eq!(MAX_REPORT_SUMMARY_CHARS, 600);
    }

    #[test]
    fn a_block_that_fits_is_untouched_and_carries_no_pointer() {
        let text = "x".repeat(MAX_BRIEFING_CHARS);
        let clamped = clamp_block(&text, MAX_BRIEFING_CHARS, Some(".ocean/sessions/abc.jsonl"));
        assert_eq!(clamped.text, text);
        assert!(!clamped.truncated);
        assert_eq!(clamped.original_chars, MAX_BRIEFING_CHARS);
        assert!(clamped.pointer.is_none());
        assert!(!clamped.text.contains("已截断"));
    }

    #[test]
    fn one_character_over_is_cut_and_pointed_at() {
        let text = "x".repeat(MAX_BRIEFING_CHARS + 1);
        let clamped = clamp_block(&text, MAX_BRIEFING_CHARS, Some(".ocean/sessions/abc.jsonl"));
        assert!(clamped.truncated);
        assert_eq!(clamped.original_chars, MAX_BRIEFING_CHARS + 1);
        assert_eq!(
            clamped.pointer.as_deref(),
            Some(".ocean/sessions/abc.jsonl")
        );
        // The budget covers the note too: the body gets only the room it leaves.
        let note = truncation_note(MAX_BRIEFING_CHARS + 1, Some(".ocean/sessions/abc.jsonl"));
        assert_eq!(clamped.text.chars().count(), MAX_BRIEFING_CHARS);
        assert_eq!(
            clamped.text,
            format!(
                "{}…（已截断，原文 1501 字符；完整内容见 .ocean/sessions/abc.jsonl）",
                "x".repeat(MAX_BRIEFING_CHARS - note.chars().count())
            )
        );
    }

    #[test]
    fn a_truncated_block_without_a_pointer_still_says_how_long_it_was() {
        let clamped = clamp_block(&"y".repeat(40), 30, None);
        assert!(clamped.truncated);
        assert!(clamped.pointer.is_none());
        let note = truncation_note(40, None);
        assert_eq!(
            clamped.text,
            format!(
                "{}…（已截断，原文 40 字符）",
                "y".repeat(30 - note.chars().count())
            )
        );
    }

    #[test]
    fn a_multi_byte_block_is_cut_on_a_character_boundary() {
        let text = "写".repeat(60);
        let clamped = clamp_block(&text, 40, Some("task-1"));
        assert!(clamped.truncated);
        assert_eq!(clamped.original_chars, 60);
        // The kept characters survive whole: no split sequence.
        assert_eq!(clamped.text.chars().take(4).collect::<String>(), "写写写写");
        assert!(!clamped.text.contains('\u{FFFD}'));
        assert!(clamped.text.contains("原文 60 字符"));
    }

    #[test]
    fn a_note_that_does_not_fit_falls_back_to_the_shortest_pointer_note() {
        // Twelve characters leave room for the pointer note and one body character.
        let clamped = clamp_block(&"z".repeat(50), 12, Some("task-1"));
        assert_eq!(clamped.text, "z…（见 task-1）");

        // Whatever the budget, the returned text stays inside it; a budget too
        // small for the pointer keeps the ellipsis alone.
        for max_chars in [0, 1, 5, 11, 12, 13, 30] {
            for pointer in [None, Some("task-1")] {
                let clamped = clamp_block(&"z".repeat(50), max_chars, pointer);
                assert!(clamped.truncated);
                assert!(
                    clamped.text.chars().count() <= max_chars,
                    "budget {max_chars} with {pointer:?}: {:?}",
                    clamped.text
                );
            }
        }
        assert_eq!(
            clamp_block(&"z".repeat(50), 5, Some("task-1")).text,
            "zzzz…"
        );
        assert_eq!(clamp_block(&"z".repeat(50), 0, None).text, "");
    }

    #[test]
    fn the_contract_tokens_name_every_protocol_token_once() {
        let tokens = contract_tokens();
        for expected in [
            "OCEAN_REPORT",
            "progress",
            "waiting",
            "ready",
            "blocked",
            "failed",
            "dropped",
            "PROGRESS",
            "stalled",
            "drifted",
            "OCEAN_TASK_BLOCKED",
            "ROLE_MISMATCH",
            "OCEAN_TASK_COMPLETE",
        ] {
            assert!(tokens.contains(&expected), "missing token {expected}");
        }
        let mut unique = tokens.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), tokens.len(), "tokens must be unique");
    }
}
