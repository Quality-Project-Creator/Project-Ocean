//! The verifier verdict grammar and the two markers a sub-agent may print
//! instead of working on.
//!
//! Grammar adapted from `MiniMax-AI/minimax-code` (MIT),
//! `packages/agent-tools/src/desktop/task-verification.ts`: candidate lines are
//! counted before their payload is validated, so a valid statement sitting next
//! to a malformed one stays ambiguous instead of silently resolving to the
//! first parseable verdict. Anything the grammar cannot read is
//! [`Verdict::SchemaError`] — never a pass.

use serde::{Deserialize, Serialize};

/// The three tokens a verifier may choose, plus the host's own outcome for a
/// reply that did not follow the grammar.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
    Partial,
    /// The reply carried no single well-formed verdict statement. Fail-safe:
    /// it is never treated as a pass, and the orchestrator retries the verifier
    /// instead of the coder.
    #[default]
    SchemaError,
}

/// A verifier reply read through the grammar.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ParsedVerdict {
    pub verdict: Verdict,
    /// The reply with every verdict line removed; empty when the reply was
    /// nothing but the statement. On [`Verdict::SchemaError`] it is the whole
    /// reply, so the violation stays visible in the session log.
    pub reason: String,
    /// Evidence gaps to hand back to the next attempt. Empty on
    /// [`Verdict::SchemaError`]: there is no verdict to take gaps from.
    pub gaps: Vec<String>,
    /// The reply exactly as received.
    pub raw: String,
}

/// Label of the verdict statement. Matched case-insensitively, like the
/// candidate scan, so `verdict: PASS` is read rather than silently ignored.
const VERDICT_LABEL: &str = "VERDICT";

/// Tokens the grammar accepts. Uppercase only: `VERDICT: pass` is a visible
/// violation the host can ask the verifier to fix, not a guess.
const VERDICT_TOKENS: [&str; 3] = ["PASS", "FAIL", "PARTIAL"];

/// Marker a sub-agent prints on its own line to report that it cannot continue.
pub const BLOCKED_MARKER: &str = "OCEAN_TASK_BLOCKED";

/// Marker a verifier prints on its own line when the task is not a verification
/// job at all.
pub const ROLE_MISMATCH_MARKER: &str = "ROLE_MISMATCH";

/// At most this many gaps are handed back to the next attempt.
pub const MAX_GAPS: usize = 10;

/// Every gap is cut to this many characters.
pub const MAX_GAP_CHARS: usize = 500;

/// The single gap of a verdict that came with no reason at all.
pub const NO_REASON_GAP: &str = "verifier gave no reason";

/// Issue a legacy reader sees for a reply that carried no verdict statement.
pub const SCHEMA_ERROR_ISSUE: &str = "verifier verdict could not be parsed: the reply must carry exactly one `VERDICT: PASS|FAIL|PARTIAL` statement";

/// Blocker keywords that mean a safety or policy refusal, which blocks the task
/// at once instead of waiting for the three-round audit. Matched against the
/// lowercased blocker; `refus` covers `refuse` / `refused` / `refusal`.
pub const SAFETY_REFUSAL_KEYWORDS: &[&str] = &[
    "safety",
    "policy",
    "refus",
    "unsafe",
    "not allowed",
    "安全",
    "策略",
    "拒绝",
];

/// Parse the one verdict statement a verifier reply must carry.
///
/// Every line that mentions `VERDICT` (case-insensitively) or opens with an
/// uppercase verdict token after decoration is a candidate; a candidate that
/// does not parse, two candidates with different tokens, or an explanation
/// mentioning another uppercase token all yield [`Verdict::SchemaError`].
pub fn parse_verdict(text: &str) -> ParsedVerdict {
    let mut token: Option<Verdict> = None;
    let mut malformed = false;
    let mut reason_lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        if !is_candidate(line) {
            reason_lines.push(line);
            continue;
        }
        match line_verdict(line) {
            Some(found) => match token {
                None => token = Some(found),
                Some(previous) if previous == found => {}
                Some(_) => malformed = true,
            },
            None => malformed = true,
        }
    }

    let verdict = match (malformed, token) {
        (false, Some(token)) => token,
        _ => Verdict::SchemaError,
    };
    if verdict == Verdict::SchemaError {
        return ParsedVerdict {
            verdict,
            reason: text.trim().to_string(),
            gaps: Vec::new(),
            raw: text.to_string(),
        };
    }
    let reason = reason_lines.join("\n").trim().to_string();
    let gaps = extract_gaps(&reason);
    ParsedVerdict {
        verdict,
        reason,
        gaps,
        raw: text.to_string(),
    }
}

/// Evidence gaps of a verdict: its `- ` / `* ` bullets, at most [`MAX_GAPS`],
/// each cut to [`MAX_GAP_CHARS`]. A reply that ignored the bullet format still
/// has to produce a usable list, so the whole reason becomes one gap; an empty
/// reason yields [`NO_REASON_GAP`].
pub fn extract_gaps(reason: &str) -> Vec<String> {
    let bullets: Vec<String> = reason
        .lines()
        .map(str::trim)
        .filter_map(bullet_body)
        .take(MAX_GAPS)
        .map(|body| truncate_chars(body, MAX_GAP_CHARS))
        .collect();
    if !bullets.is_empty() {
        return bullets;
    }
    let trimmed = reason.trim();
    if trimmed.is_empty() {
        return vec![NO_REASON_GAP.to_string()];
    }
    vec![truncate_chars(trimmed, MAX_GAP_CHARS)]
}

/// The blocker a sub-agent reported with [`BLOCKED_MARKER`], or `None` when it
/// reported none. The marker must open a line of its own (decoration allowed
/// before it, around it and after the value) and be followed by a colon and a
/// non-empty blocker; the first such line wins.
pub fn parse_blocked(text: &str) -> Option<String> {
    marker_value(text, BLOCKED_MARKER)
}

/// The reason a verifier gave with [`ROLE_MISMATCH_MARKER`], or `None`.
/// Same rules as [`parse_blocked`].
pub fn parse_role_mismatch(text: &str) -> Option<String> {
    marker_value(text, ROLE_MISMATCH_MARKER)
}

/// `true` when `blocker` names a safety or policy refusal. See
/// [`SAFETY_REFUSAL_KEYWORDS`] for the list.
pub fn is_safety_refusal(blocker: &str) -> bool {
    let lowered = blocker.to_lowercase();
    SAFETY_REFUSAL_KEYWORDS
        .iter()
        .any(|keyword| lowered.contains(keyword))
}

/// Label of the progress statement a verifier reply carries next to its
/// verdict. Case-sensitive, like every protocol token.
pub const PROGRESS_MARKER: &str = "PROGRESS";

/// The reasons a verifier may give for `PROGRESS: no`.
pub const PROGRESS_REASONS: &[&str] = &["stalled", "drifted"];

/// Why a verifier judged that the audited work made no substantive progress.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProgressReason {
    /// The work stopped moving.
    Stalled,
    /// The work moved away from the objective.
    Drifted,
}

/// The progress statement of a verifier reply.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgressSignal {
    pub progressed: bool,
    /// `None` when a `no` carried no reason the grammar recognises; the caller
    /// decides how strict to be.
    pub reason: Option<ProgressReason>,
}

/// Parse the one `PROGRESS:` statement of a verifier reply.
///
/// Grammar: `PROGRESS: yes`, `PROGRESS: no`, or `PROGRESS: no` followed by one
/// reason (`stalled` or `drifted`, optionally bracketed) on the same line.
/// Decoration around the line is tolerated, the marker must open the line and
/// be followed by a colon, and both answer and reason are lowercase tokens. A
/// reply with no statement, with two of them, or with an answer the grammar
/// does not know yields `None`: an unreadable signal is never a pass. A
/// `PROGRESS` line is not a verdict candidate, so it leaves [`parse_verdict`]
/// alone.
pub fn parse_progress(text: &str) -> Option<ProgressSignal> {
    let mut values = text.lines().filter_map(|line| {
        let line = strip_trailing_decoration(strip_leading_decoration(line));
        let rest = line.strip_prefix(PROGRESS_MARKER)?;
        let rest = rest
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '_' | '`' | '~'));
        Some(rest.strip_prefix(':')?.trim())
    });
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let answer_end = value
        .find(|c: char| c.is_whitespace() || matches!(c, '(' | '['))
        .unwrap_or(value.len());
    let (answer, tail) = value.split_at(answer_end);
    match answer {
        "yes" => Some(ProgressSignal {
            progressed: true,
            reason: None,
        }),
        "no" => Some(ProgressSignal {
            progressed: false,
            reason: progress_reason(tail),
        }),
        _ => None,
    }
}

/// The reason a `PROGRESS: no` line carries, or `None` when the text after the
/// answer is not one of [`PROGRESS_REASONS`].
fn progress_reason(tail: &str) -> Option<ProgressReason> {
    let token = tail.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '(' | ')' | '[' | ']' | '*' | '_' | '`' | '~' | '.' | ',' | ';' | ':' | '!' | '?'
            )
    });
    match token {
        "stalled" => Some(ProgressReason::Stalled),
        "drifted" => Some(ProgressReason::Drifted),
        _ => None,
    }
}

/// First `max_chars` characters of `text`; shared with the brief degradation so
/// both cut on character boundaries instead of bytes.
pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn is_candidate(line: &str) -> bool {
    line.to_lowercase().contains("verdict")
        || leading_token(strip_leading_decoration(line)).is_some()
}

/// The verdict a candidate line states, or `None` when the line mentions
/// `VERDICT` without stating one.
fn line_verdict(line: &str) -> Option<Verdict> {
    let normalized = strip_trailing_decoration(strip_leading_decoration(line));
    let payload = strip_label(normalized)?;
    let (token, explanation) = leading_token(payload)?;
    if mentions_other_token(explanation, token) {
        return None;
    }
    Some(match token {
        "PASS" => Verdict::Pass,
        "FAIL" => Verdict::Fail,
        _ => Verdict::Partial,
    })
}

/// Everything after the `VERDICT:` label, or `None` for a line that only
/// mentions the word — including a bare label whose value is on another line.
fn strip_label(line: &str) -> Option<&str> {
    if line.len() < VERDICT_LABEL.len() || !line.is_char_boundary(VERDICT_LABEL.len()) {
        return None;
    }
    let (label, rest) = line.split_at(VERDICT_LABEL.len());
    if !label.eq_ignore_ascii_case(VERDICT_LABEL) {
        return None;
    }
    rest.trim_start().strip_prefix(':')
}

/// The uppercase token `payload` opens with (decoration skipped) and the
/// explanation after it.
fn leading_token(payload: &str) -> Option<(&'static str, &str)> {
    let trimmed = payload.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, '*' | '_' | '`' | '~' | '(' | '[' | '{' | '<')
    });
    VERDICT_TOKENS.into_iter().find_map(|token| {
        let rest = trimmed.strip_prefix(token)?;
        (!starts_word(rest)).then_some((token, rest))
    })
}

/// `true` when `explanation` mentions an uppercase verdict token other than the
/// chosen one, which would make the statement ambiguous.
fn mentions_other_token(explanation: &str, chosen: &str) -> bool {
    VERDICT_TOKENS.into_iter().any(|token| {
        token != chosen
            && explanation.match_indices(token).any(|(start, _)| {
                let before = explanation[..start].chars().next_back();
                let after = explanation[start + token.len()..].chars().next();
                !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
            })
    })
}

fn starts_word(text: &str) -> bool {
    text.chars().next().is_some_and(is_word_char)
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Body of a `- ` / `* ` bullet, or `None` for any other line.
fn bullet_body(line: &str) -> Option<&str> {
    let marker = line.chars().next()?;
    if !matches!(marker, '-' | '*') {
        return None;
    }
    let rest = &line[marker.len_utf8()..];
    if !rest.starts_with(|c: char| c.is_whitespace()) {
        return None;
    }
    let body = rest.trim();
    (!body.is_empty()).then_some(body)
}

/// Value of the first line that opens with `marker:` and says something after
/// it. Decoration is tolerated around the marker and after the value, which is
/// how an agent emphasises a report; the marker itself stays case-sensitive
/// because it is a protocol token.
fn marker_value(text: &str, marker: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let line = strip_trailing_decoration(strip_leading_decoration(line));
        let rest = line.strip_prefix(marker)?;
        let rest = rest
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '_' | '`' | '~'));
        let value = rest.strip_prefix(':')?.trim();
        (!value.is_empty()).then(|| value.to_string())
    })
}

/// Shared with [`crate::report`], so a report block tolerates exactly the same
/// decoration as the legacy markers.
pub(crate) fn strip_leading_decoration(line: &str) -> &str {
    let mut value = line.trim_start();
    loop {
        let previous = value;
        value = strip_blockquote(value);
        value = strip_list_marker(value);
        value = strip_heading(value);
        value = strip_emphasis(value);
        value = value.trim_start();
        if value == previous {
            return value;
        }
    }
}

pub(crate) fn strip_trailing_decoration(line: &str) -> &str {
    line.trim_end_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '*' | '_' | '`' | '~' | '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>'
            )
    })
}

fn strip_blockquote(value: &str) -> &str {
    let mut rest = value;
    while let Some(tail) = rest.strip_prefix('>') {
        rest = tail.trim_start();
    }
    rest
}

fn strip_list_marker(value: &str) -> &str {
    let Some(first) = value.chars().next() else {
        return value;
    };
    if matches!(first, '-' | '+' | '*') {
        let rest = &value[first.len_utf8()..];
        return if rest.starts_with(|c: char| c.is_whitespace()) {
            rest.trim_start()
        } else {
            value
        };
    }
    let digits = value.len() - value.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 {
        return value;
    }
    let rest = &value[digits..];
    let tail = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')'));
    match tail {
        Some(tail) if tail.starts_with(|c: char| c.is_whitespace()) => tail.trim_start(),
        _ => value,
    }
}

fn strip_heading(value: &str) -> &str {
    let hashes = value.len() - value.trim_start_matches('#').len();
    if (1..=6).contains(&hashes) {
        value[hashes..].trim_start()
    } else {
        value
    }
}

fn strip_emphasis(value: &str) -> &str {
    for marker in ["```", "**", "__", "~~", "``", "*", "_", "`"] {
        if let Some(rest) = value.strip_prefix(marker) {
            return rest.trim_start();
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_token_parses_and_the_statement_is_stripped_from_the_reason() {
        for (text, expected) in [
            ("VERDICT: PASS", Verdict::Pass),
            ("VERDICT: FAIL", Verdict::Fail),
            ("VERDICT: PARTIAL", Verdict::Partial),
        ] {
            let parsed = parse_verdict(text);
            assert_eq!(parsed.verdict, expected, "{text}");
            assert_eq!(parsed.reason, "", "{text}");
            assert_eq!(parsed.raw, text);
        }

        let parsed = parse_verdict("checked the diff\nVERDICT: PASS\nnothing else to add");
        assert_eq!(parsed.verdict, Verdict::Pass);
        assert_eq!(parsed.reason, "checked the diff\nnothing else to add");
        assert!(!parsed.reason.contains("VERDICT"));
    }

    #[test]
    fn an_explanation_may_follow_the_token() {
        let parsed = parse_verdict("VERDICT: FAIL — two gaps remain");
        assert_eq!(parsed.verdict, Verdict::Fail);
        assert_eq!(parsed.reason, "");
    }

    #[test]
    fn markdown_decoration_is_tolerated() {
        for line in [
            "VERDICT: PASS",
            "  VERDICT: PASS  ",
            "> VERDICT: PASS",
            "- VERDICT: PASS",
            "+ VERDICT: PASS",
            "* VERDICT: PASS",
            "1. VERDICT: PASS",
            "2) VERDICT: PASS",
            "### VERDICT: PASS",
            "**VERDICT: PASS**",
            "__VERDICT: PASS__",
            "`VERDICT: PASS`",
            "```VERDICT: PASS```",
            "~~VERDICT: PASS~~",
            "> - **VERDICT: PASS**",
            "VERDICT:PASS",
            "VERDICT: **PASS**",
            "verdict: PASS",
            "VERDICT: PASS.",
        ] {
            assert_eq!(parse_verdict(line).verdict, Verdict::Pass, "{line:?}");
        }
    }

    #[test]
    fn a_candidate_that_does_not_parse_is_a_schema_error() {
        for text in [
            "",
            "looks fine to me",
            // Prose mentioning the word is a candidate, so it must state one.
            "the verdict is pass",
            // A bare label whose value never arrives.
            "VERDICT:",
            "VERDICT",
            // Lowercase tokens are not the grammar.
            "VERDICT: pass",
            "VERDICT: Passed",
            // Not a token at all.
            "VERDICT: MAYBE",
            // A bare token line states nothing.
            "PASS",
            "**FAIL**",
            // A mention anywhere in the line makes the line a candidate.
            "I will now write the VERDICT line",
        ] {
            assert_eq!(
                parse_verdict(text).verdict,
                Verdict::SchemaError,
                "{text:?}"
            );
        }
    }

    #[test]
    fn the_same_token_twice_is_fine_but_a_conflict_is_not() {
        assert_eq!(
            parse_verdict("VERDICT: PASS\nsecond thought\nVERDICT: PASS").verdict,
            Verdict::Pass
        );
        for text in [
            "VERDICT: PASS\nVERDICT: FAIL",
            "VERDICT: PASS\nverdict: PARTIAL",
            "VERDICT: PASS\nVERDICT: pass",
        ] {
            assert_eq!(
                parse_verdict(text).verdict,
                Verdict::SchemaError,
                "{text:?}"
            );
        }
    }

    #[test]
    fn an_explanation_mentioning_another_token_is_a_schema_error() {
        assert_eq!(
            parse_verdict("VERDICT: PASS because FAIL paths are covered").verdict,
            Verdict::SchemaError
        );
        assert_eq!(
            parse_verdict("VERDICT: FAIL — a PARTIAL would be wrong").verdict,
            Verdict::SchemaError
        );
        // The same token again, or a lowercase one, keeps the statement readable.
        assert_eq!(
            parse_verdict("VERDICT: PASS — PASS on both checks").verdict,
            Verdict::Pass
        );
        assert_eq!(
            parse_verdict("VERDICT: PASS — the fail path is covered").verdict,
            Verdict::Pass
        );
        // A token glued to a word is not a token.
        assert_eq!(
            parse_verdict("VERDICT: PASS — COMPASS is unrelated").verdict,
            Verdict::Pass
        );
    }

    #[test]
    fn a_schema_error_keeps_the_reply_as_the_reason_and_takes_no_gaps() {
        let parsed = parse_verdict("- gap one\nthe verdict is unclear");
        assert_eq!(parsed.verdict, Verdict::SchemaError);
        assert_eq!(parsed.reason, "- gap one\nthe verdict is unclear");
        assert!(parsed.gaps.is_empty());
    }

    #[test]
    fn gaps_come_from_bullets() {
        let gaps = extract_gaps("- first gap\n  * second gap\nplain line\n-  third gap  ");
        assert_eq!(gaps, vec!["first gap", "second gap", "third gap"]);
    }

    #[test]
    fn gaps_are_capped_at_ten_items_of_five_hundred_characters() {
        let many: Vec<String> = (0..12).map(|index| format!("- gap {index}")).collect();
        let gaps = extract_gaps(&many.join("\n"));
        assert_eq!(gaps.len(), MAX_GAPS);
        assert_eq!(gaps[0], "gap 0");
        assert_eq!(gaps[MAX_GAPS - 1], "gap 9");

        let long = format!("- {}", "x".repeat(600));
        let gaps = extract_gaps(&long);
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0].chars().count(), MAX_GAP_CHARS);
    }

    #[test]
    fn a_reason_without_bullets_becomes_one_gap() {
        assert_eq!(
            extract_gaps("  the parser still panics on empty input  "),
            vec!["the parser still panics on empty input".to_string()]
        );
        assert_eq!(extract_gaps("   \n  "), vec![NO_REASON_GAP.to_string()]);
        // Emphasis is not a bullet marker.
        assert_eq!(
            extract_gaps("**bold** line"),
            vec!["**bold** line".to_string()]
        );
    }

    #[test]
    fn a_verdict_hands_back_its_bullets_as_gaps() {
        let parsed = parse_verdict(
            "- src/a.rs:12 panics on empty input\n- no test for the error path\nVERDICT: FAIL",
        );
        assert_eq!(parsed.verdict, Verdict::Fail);
        assert_eq!(
            parsed.reason,
            "- src/a.rs:12 panics on empty input\n- no test for the error path"
        );
        assert_eq!(
            parsed.gaps,
            vec![
                "src/a.rs:12 panics on empty input".to_string(),
                "no test for the error path".to_string(),
            ]
        );
    }

    #[test]
    fn the_blocked_marker_needs_its_own_line() {
        assert_eq!(
            parse_blocked("tried twice\nOCEAN_TASK_BLOCKED: no credentials for the registry"),
            Some("no credentials for the registry".to_string())
        );
        assert_eq!(
            parse_blocked("> - **OCEAN_TASK_BLOCKED**: network unreachable"),
            Some("network unreachable".to_string())
        );
        for text in [
            "",
            "nothing to report",
            // Mid-line, so the agent is only talking about the protocol.
            "I would print OCEAN_TASK_BLOCKED: but I am not blocked",
            "OCEAN_TASK_BLOCKED",
            "OCEAN_TASK_BLOCKED:",
            "ocean_task_blocked: lowercase",
        ] {
            assert_eq!(parse_blocked(text), None, "{text:?}");
        }
    }

    #[test]
    fn the_role_mismatch_marker_needs_its_own_line() {
        assert_eq!(
            parse_role_mismatch("ROLE_MISMATCH: the task asks me to write src/a.rs"),
            Some("the task asks me to write src/a.rs".to_string())
        );
        assert_eq!(
            parse_role_mismatch("**ROLE_MISMATCH**: reassign to a coder"),
            Some("reassign to a coder".to_string())
        );
        assert_eq!(parse_role_mismatch("a ROLE_MISMATCH would be wrong"), None);
        assert_eq!(parse_role_mismatch("ROLE_MISMATCH:"), None);
    }

    #[test]
    fn safety_refusals_are_recognised_by_keyword() {
        for blocker in [
            "refused: the request violates our safety policy",
            "Policy violation",
            "This action is unsafe",
            "Writing there is not allowed",
            "该操作被安全策略拒绝",
            "拒绝执行：策略不允许",
        ] {
            assert!(is_safety_refusal(blocker), "{blocker:?}");
        }
        for blocker in [
            "no credentials for the registry",
            "the dependency is missing",
            "cargo test times out",
        ] {
            assert!(!is_safety_refusal(blocker), "{blocker:?}");
        }
    }

    #[test]
    fn progress_reads_yes_and_no_with_or_without_a_reason() {
        assert_eq!(
            parse_progress("PROGRESS: yes"),
            Some(ProgressSignal {
                progressed: true,
                reason: None
            })
        );
        assert_eq!(
            parse_progress("PROGRESS: no"),
            Some(ProgressSignal {
                progressed: false,
                reason: None
            })
        );
        assert_eq!(
            parse_progress("PROGRESS: no (stalled)"),
            Some(ProgressSignal {
                progressed: false,
                reason: Some(ProgressReason::Stalled)
            })
        );
        assert_eq!(
            parse_progress("PROGRESS: no drifted"),
            Some(ProgressSignal {
                progressed: false,
                reason: Some(ProgressReason::Drifted)
            })
        );
        for line in [
            "  PROGRESS:no  ",
            "> - **PROGRESS**: no (stalled)",
            "`PROGRESS: no drifted`",
            "PROGRESS: no (drifted).",
        ] {
            assert!(
                parse_progress(line).is_some_and(|signal| !signal.progressed),
                "{line:?}"
            );
        }
    }

    #[test]
    fn an_unreadable_progress_statement_is_no_signal() {
        for text in [
            "",
            "no progress statement here",
            // Mid-line, so the agent is only talking about the protocol.
            "I will add a PROGRESS line next turn",
            // A bare label states nothing.
            "PROGRESS",
            "PROGRESS:",
            // Uppercase and unknown answers are not the grammar.
            "PROGRESS: YES",
            "PROGRESS: maybe",
            // Two statements are ambiguous.
            "PROGRESS: yes\nPROGRESS: no",
        ] {
            assert_eq!(parse_progress(text), None, "{text:?}");
        }
        // An unknown reason keeps the `no` and leaves the strictness to the caller.
        assert_eq!(
            parse_progress("PROGRESS: no (confused)"),
            Some(ProgressSignal {
                progressed: false,
                reason: None
            })
        );
    }

    #[test]
    fn a_progress_line_is_not_a_verdict_candidate() {
        let text = "- src/a.rs:12 panics on empty input\nPROGRESS: no (stalled)\nVERDICT: FAIL";
        let parsed = parse_verdict(text);
        assert_eq!(parsed.verdict, Verdict::Fail);
        assert!(parsed.reason.contains("PROGRESS: no (stalled)"));
        assert_eq!(
            parse_progress(text),
            Some(ProgressSignal {
                progressed: false,
                reason: Some(ProgressReason::Stalled)
            })
        );

        // A progress line alone states no verdict, and a verdict alone states
        // no progress.
        assert_eq!(parse_verdict("PROGRESS: yes").verdict, Verdict::SchemaError);
        assert_eq!(parse_progress("VERDICT: PASS"), None);
    }

    #[test]
    fn the_reason_constant_matches_the_enum() {
        assert_eq!(PROGRESS_REASONS, &["stalled", "drifted"]);
        for (token, reason) in [
            ("stalled", ProgressReason::Stalled),
            ("drifted", ProgressReason::Drifted),
        ] {
            assert_eq!(progress_reason(token), Some(reason));
            assert_eq!(
                serde_json::to_string(&reason).unwrap(),
                format!("\"{token}\"")
            );
            assert_eq!(
                serde_json::from_str::<ProgressReason>(&format!("\"{token}\"")).unwrap(),
                reason
            );
        }
    }
}
