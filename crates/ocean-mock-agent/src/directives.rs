//! Scripted behaviour: the directives a prompt may carry and the answer they
//! produce.
//!
//! Precedence, highest first: `echo` > role mismatch > blocked > verification
//! verdict > final-reply turn > report block > completion report
//! (`repeat_reply` replaces the completion report).

/// Project Ocean's completion marker. The orchestrator only honours it when it
/// starts the last non-blank line of the agent's message.
pub const COMPLETION_MARKER: &str = "OCEAN_TASK_COMPLETE";

/// Prefix of a blocked report, `OCEAN_TASK_BLOCKED: <blocker>`.
pub const BLOCKED_PREFIX: &str = "OCEAN_TASK_BLOCKED:";

/// Prefix of a role-mismatch report, `ROLE_MISMATCH: <reason>`.
pub const ROLE_MISMATCH_PREFIX: &str = "ROLE_MISMATCH:";

/// Marker the orchestrator's final-reply instruction carries.
pub const FINAL_REPLY_MARKER: &str = "OCEAN_FINAL_REPLY";

/// Start of a structured sub-agent report, `OCEAN_REPORT: <state>`.
pub const REPORT_PREFIX: &str = "OCEAN_REPORT:";

/// The report's required summary line, `SUMMARY: <one line of text>`.
pub const SUMMARY_PREFIX: &str = "SUMMARY:";

/// The report's question line, `QUESTION: <one concrete question>`. Required
/// when the state is `waiting`, forbidden otherwise.
pub const QUESTION_PREFIX: &str = "QUESTION:";

/// The report's optional pointer to what triggered the question.
pub const QUESTION_FOR_PREFIX: &str = "QUESTION_FOR:";

/// Start of the verifier's substantive-progress line.
pub const PROGRESS_PREFIX: &str = "PROGRESS:";

/// The exact schema instruction the verifier prompt and the schema-retry
/// instruction carry. Its presence — not the words around it — is what makes a
/// prompt a verification request: the coder prompt legitimately talks about
/// verification.
pub const VERDICT_SCHEMA: &str = "VERDICT: <PASS|FAIL|PARTIAL>";

/// A verification answer that passes: the reason, then the one verdict line.
pub const PASSING_VERDICT: &str =
    "mock agent: audited the brief and found no blocking gap\nVERDICT: PASS";

/// A verification answer that fails: the reason, the `- ` gaps, then the one
/// verdict line. The gaps are fixed so a fingerprint breaker sees them repeat.
pub const FAILING_VERDICT: &str = "mock agent: audited the brief and found these gaps
- mock agent: scripted gap one
- mock agent: scripted gap two
VERDICT: FAIL";

/// A verification answer that is only partially complete, shaped like a failure.
pub const PARTIAL_VERDICT: &str = "mock agent: audited the brief and found these gaps
- mock agent: scripted gap one
- mock agent: scripted gap two
VERDICT: PARTIAL";

/// A verification answer with no verdict line at all, so the host must call it
/// a schema error. Deliberately avoids the word `verdict` and every uppercase
/// verdict token.
pub const SCHEMA_ERROR_REPLY: &str = "mock agent: I read the brief and have impressions, but this answer deliberately omits the statement the host asked for.";

/// The fixed progress text `MOCK:repeat_reply` answers every turn with.
pub const REPEATED_REPLY: &str = "mock agent: still working on the task";

/// Blocker reported when `MOCK:blocked_first=N` is scripted without a text.
const DEFAULT_BLOCKER: &str = "mock agent: scripted blocker";

/// Question asked when `MOCK:report=waiting` is scripted without `MOCK:question=`.
const DEFAULT_QUESTION: &str =
    "mock agent: which environment should this change be validated against?";

const PREFIX: &str = "MOCK:";

/// The verdict a verification answer reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Fail,
    Partial,
}

impl Verdict {
    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_uppercase().as_str() {
            "PASS" => Some(Self::Pass),
            "FAIL" => Some(Self::Fail),
            "PARTIAL" => Some(Self::Partial),
            _ => None,
        }
    }

    /// The whole answer: reason, `- ` gaps when the verdict is not a pass, then
    /// the single verdict line.
    fn answer(self) -> &'static str {
        match self {
            Self::Pass => PASSING_VERDICT,
            Self::Fail => FAILING_VERDICT,
            Self::Partial => PARTIAL_VERDICT,
        }
    }
}

/// The state a structured sub-agent report carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReportState {
    Progress,
    Waiting,
    Ready,
    Blocked,
    Failed,
    Dropped,
}

impl ReportState {
    /// Every state the report grammar accepts, in the grammar's own order.
    pub const ALL: [Self; 6] = [
        Self::Progress,
        Self::Waiting,
        Self::Ready,
        Self::Blocked,
        Self::Failed,
        Self::Dropped,
    ];

    /// Only the lowercase grammar tokens parse; anything else is not a state,
    /// so the mock never emits one.
    fn parse(text: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|state| state.token() == text.trim())
    }

    /// The lowercase token the report line carries.
    fn token(self) -> &'static str {
        match self {
            Self::Progress => "progress",
            Self::Waiting => "waiting",
            Self::Ready => "ready",
            Self::Blocked => "blocked",
            Self::Failed => "failed",
            Self::Dropped => "dropped",
        }
    }
}

/// The verifier's substantive-progress signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Yes,
    No,
}

impl Progress {
    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "yes" => Some(Self::Yes),
            "no" => Some(Self::No),
            _ => None,
        }
    }
}

/// Why a `PROGRESS: no` signal says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressReason {
    Stalled,
    Drifted,
}

impl ProgressReason {
    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "stalled" => Some(Self::Stalled),
            "drifted" => Some(Self::Drifted),
            _ => None,
        }
    }

    fn token(self) -> &'static str {
        match self {
            Self::Stalled => "stalled",
            Self::Drifted => "drifted",
        }
    }
}

/// Directives found in a prompt, or in `OCEAN_MOCK_DIRECTIVES`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Directives {
    /// Report completion from the Nth prompt of the session onwards.
    pub complete_after: Option<u32>,
    /// Never report completion.
    pub never_complete: bool,
    /// Sleep this long before answering.
    pub delay_ms: Option<u64>,
    /// Files to write before answering, as `(path relative to the session cwd, content)`.
    pub writes: Vec<(String, String)>,
    /// Answer a verification request with [`FAILING_VERDICT`].
    pub fail_verification: bool,
    /// Answer a verification request with [`PASSING_VERDICT`].
    pub pass_verification: bool,
    /// Fail the first N verification prompts this process answers, pass the
    /// ones after that.
    pub fail_verification_first: Option<u32>,
    /// Answer with exactly this text.
    pub echo: Option<String>,
    /// Answer a verification request with this verdict, whatever the other
    /// verification directives say.
    pub verdict: Option<Verdict>,
    /// Answer the first N verification prompts this process sees with
    /// [`SCHEMA_ERROR_REPLY`] instead of a verdict line.
    pub schema_error_first: Option<u32>,
    /// Report this blocker instead of working on the task.
    pub blocked: Option<String>,
    /// Report blocked only on the first N prompts of the session.
    pub blocked_first: Option<u32>,
    /// Answer with `ROLE_MISMATCH: <reason>`.
    pub role_mismatch: Option<String>,
    /// Answer every turn with the same progress text and never report completion.
    pub repeat_reply: bool,
    /// Answer final-reply turns with an empty message.
    pub empty_final_reply: bool,
    /// Answer only the first N final-reply turns with an empty message.
    pub empty_final_reply_first: Option<u32>,
    /// Answer a worker turn with a structured report block in this state.
    pub report: Option<ReportState>,
    /// The one question a `waiting` report asks.
    pub question: Option<String>,
    /// The pointer a report's `QUESTION_FOR` line carries.
    pub question_for: Option<String>,
    /// Append this progress signal to a verification answer.
    pub progress: Option<Progress>,
    /// Why a `no` progress signal says so; `stalled` when unset.
    pub progress_reason: Option<ProgressReason>,
}

impl Directives {
    /// Every `MOCK:` directive in `text`.
    ///
    /// A directive runs to the next `MOCK:` or to the end of its line,
    /// whichever comes first, and surrounding whitespace is trimmed. Unknown
    /// directives and unparsable values are ignored.
    pub fn parse(text: &str) -> Self {
        let mut directives = Self::default();
        let mut rest = text;
        while let Some(start) = rest.find(PREFIX) {
            let tail = &rest[start + PREFIX.len()..];
            let end = [tail.find('\n'), tail.find(PREFIX)]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(tail.len());
            directives.apply(tail[..end].trim());
            rest = &tail[end..];
        }
        directives
    }

    fn apply(&mut self, body: &str) {
        let (key, value) = match body.split_once('=') {
            Some((key, value)) => (key.trim(), Some(value)),
            None => (body, None),
        };
        match key {
            "complete_after" => set_number(&mut self.complete_after, value),
            "delay_ms" => set_number(&mut self.delay_ms, value),
            "never_complete" => self.never_complete = true,
            "write" => {
                if let Some((path, content)) = value.and_then(|value| value.split_once("::")) {
                    let path = path.trim();
                    if !path.is_empty() {
                        self.writes.push((path.to_string(), content.to_string()));
                    }
                }
            }
            "fail_verification" => self.fail_verification = true,
            "pass_verification" => self.pass_verification = true,
            "fail_verification_first" => set_number(&mut self.fail_verification_first, value),
            "echo" => self.echo = value.map(str::to_string),
            "verdict" => {
                if let Some(verdict) = value.and_then(Verdict::parse) {
                    self.verdict = Some(verdict);
                }
            }
            "schema_error_first" => set_number(&mut self.schema_error_first, value),
            "blocked" => set_text(&mut self.blocked, value),
            "blocked_first" => set_number(&mut self.blocked_first, value),
            "role_mismatch" => set_text(&mut self.role_mismatch, value),
            "repeat_reply" => self.repeat_reply = true,
            "empty_final_reply" => self.empty_final_reply = true,
            "empty_final_reply_first" => set_number(&mut self.empty_final_reply_first, value),
            "report" => {
                if let Some(state) = value.and_then(ReportState::parse) {
                    self.report = Some(state);
                }
            }
            "question" => set_text(&mut self.question, value),
            "question_for" => set_text(&mut self.question_for, value),
            "progress" => {
                if let Some(progress) = value.and_then(Progress::parse) {
                    self.progress = Some(progress);
                }
            }
            "progress_reason" => {
                if let Some(reason) = value.and_then(ProgressReason::parse) {
                    self.progress_reason = Some(reason);
                }
            }
            _ => {}
        }
    }

    /// Whether `text` carried no directive this agent knows.
    pub fn is_empty(&self) -> bool {
        self.complete_after.is_none()
            && !self.never_complete
            && self.delay_ms.is_none()
            && self.writes.is_empty()
            && !self.fail_verification
            && !self.pass_verification
            && self.fail_verification_first.is_none()
            && self.echo.is_none()
            && self.verdict.is_none()
            && self.schema_error_first.is_none()
            && self.blocked.is_none()
            && self.blocked_first.is_none()
            && self.role_mismatch.is_none()
            && !self.repeat_reply
            && !self.empty_final_reply
            && self.empty_final_reply_first.is_none()
            && self.report.is_none()
            && self.question.is_none()
            && self.question_for.is_none()
            && self.progress.is_none()
            && self.progress_reason.is_none()
    }
}

/// Stores a parsed number; an unparsable value leaves the directive unset.
fn set_number<T: std::str::FromStr>(slot: &mut Option<T>, value: Option<&str>) {
    if let Some(number) = value.and_then(|value| value.trim().parse().ok()) {
        *slot = Some(number);
    }
}

/// Stores a non-empty text value; `MOCK:blocked` without text is not a directive.
fn set_text(slot: &mut Option<String>, value: Option<&str>) {
    if let Some(text) = value.map(str::trim).filter(|text| !text.is_empty()) {
        *slot = Some(text.to_string());
    }
}

/// Flattens a scripted value, so no prompt text can break the report's
/// one-marker-per-line shape.
fn one_line(text: &str) -> String {
    text.replace(['\n', '\r'], " ")
}

/// Everything a prompt turn does, decided from the directives and the prompt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Turn {
    /// Sleep this long before answering.
    pub delay_ms: Option<u64>,
    /// Files to write before answering, as `(path relative to the session cwd, content)`.
    pub writes: Vec<(String, String)>,
    /// The text to stream back, one `session/update` per line.
    pub text: String,
}

/// What a prompt turn answers and writes.
///
/// `index` is the 1-based position of the prompt in its session (a final-reply
/// turn does not advance it), `prompt` is the text the client sent — only the
/// verification and final-reply rules read it — `verdicts` is how many
/// verification prompts this process already answered and `finals` how many
/// final-reply turns this session already answered.
pub fn turn(directives: &Directives, prompt: &str, index: u32, verdicts: u32, finals: u32) -> Turn {
    let final_reply = is_final_reply(prompt);
    let text = if let Some(echo) = &directives.echo {
        echo.clone()
    } else if let Some(reason) = &directives.role_mismatch {
        format!("{ROLE_MISMATCH_PREFIX} {reason}")
    } else if let Some(blocker) = blocker(directives, index) {
        format!("{BLOCKED_PREFIX} {blocker}")
    } else if answers_a_verdict(directives, prompt, index) {
        verdict_answer(directives, verdicts)
    } else if final_reply {
        final_summary(directives, index, finals)
    } else if let Some(state) = directives.report {
        report_answer(directives, state, index)
    } else if directives.repeat_reply {
        REPEATED_REPLY.to_string()
    } else {
        completion_report(directives, index)
    };
    Turn {
        delay_ms: directives.delay_ms,
        // The final-reply gate forbids tool use, so it forbids scripted writes
        // too, and a dropped task leaves nothing behind.
        writes: if final_reply || directives.report == Some(ReportState::Dropped) {
            Vec::new()
        } else {
            directives.writes.clone()
        },
        text,
    }
}

/// Whether this turn answers with a verdict rather than a completion report.
pub fn answers_a_verdict(directives: &Directives, prompt: &str, index: u32) -> bool {
    directives.echo.is_none()
        && directives.role_mismatch.is_none()
        && blocker(directives, index).is_none()
        && (directives.verdict.is_some()
            || directives.fail_verification
            || directives.pass_verification
            || directives.fail_verification_first.is_some()
            || directives.schema_error_first.is_some()
            || asks_for_a_verdict(prompt))
}

/// Whether the prompt is the orchestrator's final-reply instruction.
pub fn is_final_reply(prompt: &str) -> bool {
    prompt.contains(FINAL_REPLY_MARKER)
}

/// A prompt asks for a verdict when it carries the exact schema instruction.
///
/// Keyword matching on `verify`/`audit`/`passed`/`issues` would misfire:
/// Project Ocean's coder prompt mentions the verifier and the audit without
/// asking for a verdict.
fn asks_for_a_verdict(prompt: &str) -> bool {
    prompt.contains(VERDICT_SCHEMA)
}

/// The blocker this turn reports, if any.
fn blocker(directives: &Directives, index: u32) -> Option<String> {
    let text = match (&directives.blocked, directives.blocked_first) {
        (Some(text), _) => text.clone(),
        (None, Some(_)) => DEFAULT_BLOCKER.to_string(),
        (None, None) => return None,
    };
    if directives.blocked_first.is_some_and(|n| index > n) {
        return None;
    }
    Some(text)
}

fn verdict_answer(directives: &Directives, verdicts: u32) -> String {
    if directives.schema_error_first.is_some_and(|n| verdicts < n) {
        return SCHEMA_ERROR_REPLY.to_string();
    }
    let mut answer = directives
        .verdict
        .unwrap_or_else(|| {
            let fail = directives.fail_verification
                || directives
                    .fail_verification_first
                    .is_some_and(|n| verdicts < n);
            if fail {
                Verdict::Fail
            } else {
                Verdict::Pass
            }
        })
        .answer()
        .to_string();
    if let Some(progress) = progress_line(directives) {
        answer.push('\n');
        answer.push_str(&progress);
    }
    answer
}

/// The progress line a scripted verification answer ends with, below the
/// verdict line. An answer that omits the verdict statement carries none.
fn progress_line(directives: &Directives) -> Option<String> {
    match directives.progress? {
        Progress::Yes => Some(format!("{PROGRESS_PREFIX} yes")),
        Progress::No => Some(format!(
            "{PROGRESS_PREFIX} no ({})",
            directives
                .progress_reason
                .unwrap_or(ProgressReason::Stalled)
                .token()
        )),
    }
}

/// The structured report a worker turn answers with.
///
/// The block is always well-formed: one state line, the required summary line,
/// a question line exactly when the state is `waiting`, and the pointer line
/// only when it was scripted. The legacy markers stay: `ready` ends with the
/// completion marker and `blocked` carries the blocker line.
fn report_answer(directives: &Directives, state: ReportState, index: u32) -> String {
    let mut text = format!(
        "{REPORT_PREFIX} {}\n{SUMMARY_PREFIX} mock agent: answered prompt {index} of this session",
        state.token()
    );
    if state == ReportState::Waiting {
        let question = directives.question.as_deref().unwrap_or(DEFAULT_QUESTION);
        text.push_str(&format!("\n{QUESTION_PREFIX} {}", one_line(question)));
    }
    if let Some(pointer) = &directives.question_for {
        text.push_str(&format!("\n{QUESTION_FOR_PREFIX} {}", one_line(pointer)));
    }
    match state {
        ReportState::Ready => text.push_str(&format!(
            "\n{COMPLETION_MARKER}: mock agent finished {index} prompt(s) of this session"
        )),
        ReportState::Blocked => text.push_str(&format!(
            "\n{BLOCKED_PREFIX} {}",
            directives.blocked.as_deref().unwrap_or(DEFAULT_BLOCKER)
        )),
        ReportState::Progress
        | ReportState::Waiting
        | ReportState::Failed
        | ReportState::Dropped => {}
    }
    text
}

fn final_summary(directives: &Directives, index: u32, finals: u32) -> String {
    let empty = directives.empty_final_reply
        || directives
            .empty_final_reply_first
            .is_some_and(|n| finals <= n);
    if empty {
        return String::new();
    }
    format!("mock agent: final summary of the work done in {index} prompt(s) of this session")
}

fn completion_report(directives: &Directives, index: u32) -> String {
    let complete =
        !directives.never_complete && directives.complete_after.is_none_or(|n| index >= n);
    if complete {
        format!(
            "mock agent: answered prompt {index}\n{COMPLETION_MARKER}: mock agent finished {index} prompt(s) of this session"
        )
    } else {
        format!("mock agent: still working on prompt {index}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A prompt shaped like the verifier prompt and the schema-retry instruction.
    const VERDICT_PROMPT: &str =
        "audit the brief and reply with exactly one `VERDICT: <PASS|FAIL|PARTIAL>` line";
    const FINAL_PROMPT: &str = "OCEAN_FINAL_REPLY: write your final reply, no tool calls";

    #[test]
    fn several_directives_on_one_line_are_parsed() {
        let directives = Directives::parse("go MOCK:delay_ms=5 MOCK:write=a.txt::x y MOCK:echo=hi");
        assert_eq!(directives.delay_ms, Some(5));
        assert_eq!(
            directives.writes,
            vec![("a.txt".to_string(), "x y".to_string())]
        );
        assert_eq!(directives.echo.as_deref(), Some("hi"));
    }

    #[test]
    fn unknown_and_unparsable_directives_are_ignored() {
        let directives = Directives::parse(
            "MOCK:wat MOCK:complete_after=soon MOCK:write=broken MOCK:verdict=MAYBE MOCK:blocked= MOCK:role_mismatch= MOCK:report=sideways MOCK:progress=maybe MOCK:progress_reason=nope MOCK:question= MOCK:question_for=",
        );
        assert!(directives.is_empty());
    }

    #[test]
    fn completion_is_reported_from_the_nth_prompt_onwards() {
        let directives = Directives::parse("MOCK:complete_after=2");
        assert!(!turn(&directives, "task", 1, 0, 0)
            .text
            .contains(COMPLETION_MARKER));
        assert!(turn(&directives, "task", 2, 0, 0)
            .text
            .lines()
            .last()
            .unwrap()
            .starts_with(COMPLETION_MARKER));
        assert!(turn(&directives, "task", 3, 0, 0)
            .text
            .contains(COMPLETION_MARKER));
    }

    #[test]
    fn a_prompt_without_directives_reports_completion() {
        let text = turn(&Directives::default(), "task", 1, 0, 0).text;
        assert!(text.lines().last().unwrap().starts_with(COMPLETION_MARKER));
    }

    #[test]
    fn only_the_schema_instruction_makes_a_prompt_a_verification_request() {
        let directives = Directives::default();
        // The coder prompt talks about verification without asking for a verdict.
        assert!(!answers_a_verdict(
            &directives,
            "a verifier will audit whether this passed and list its issues",
            1
        ));
        assert!(!answers_a_verdict(&directives, "do the work", 1));
        assert!(answers_a_verdict(&directives, VERDICT_PROMPT, 1));
    }

    #[test]
    fn a_verification_answer_carries_exactly_one_verdict_line() {
        for (directives, expected) in [
            (Directives::parse("MOCK:pass_verification"), PASSING_VERDICT),
            (Directives::parse("MOCK:fail_verification"), FAILING_VERDICT),
            (Directives::parse("MOCK:verdict=PARTIAL"), PARTIAL_VERDICT),
            (Directives::default(), PASSING_VERDICT),
        ] {
            let text = turn(&directives, VERDICT_PROMPT, 1, 0, 0).text;
            assert_eq!(text, expected);
            assert_eq!(text.matches("VERDICT:").count(), 1, "{text}");
            let verdict_line = text.lines().last().unwrap();
            assert!(verdict_line.starts_with("VERDICT: "), "{text}");
            // Gaps go above the verdict line; a pass carries none.
            let gaps = text.lines().filter(|line| line.starts_with("- ")).count();
            let expected_gaps = if expected == PASSING_VERDICT { 0 } else { 2 };
            assert_eq!(gaps, expected_gaps, "{text}");
        }
    }

    #[test]
    fn verdict_directive_overrides_the_other_verification_directives() {
        let directives = Directives::parse("MOCK:fail_verification MOCK:verdict=PASS");
        assert_eq!(
            turn(&directives, VERDICT_PROMPT, 1, 9, 0).text,
            PASSING_VERDICT
        );
    }

    #[test]
    fn fail_verification_first_fails_only_the_first_n_verdicts() {
        let directives = Directives::parse("MOCK:fail_verification_first=2");
        assert_eq!(directives.fail_verification_first, Some(2));
        assert!(!directives.is_empty());
        assert_eq!(
            turn(&directives, VERDICT_PROMPT, 1, 0, 0).text,
            FAILING_VERDICT
        );
        assert_eq!(
            turn(&directives, VERDICT_PROMPT, 2, 1, 0).text,
            FAILING_VERDICT
        );
        assert_eq!(
            turn(&directives, VERDICT_PROMPT, 3, 2, 0).text,
            PASSING_VERDICT
        );
        // An explicit verification directive makes any prompt a verification request.
        assert_eq!(
            turn(&directives, "do the work", 1, 0, 0).text,
            FAILING_VERDICT
        );
        // An explicit `fail_verification` still wins.
        let always = Directives::parse("MOCK:fail_verification MOCK:fail_verification_first=0");
        assert_eq!(turn(&always, VERDICT_PROMPT, 1, 9, 0).text, FAILING_VERDICT);
    }

    #[test]
    fn schema_error_first_answers_without_a_verdict_line() {
        let directives = Directives::parse("MOCK:schema_error_first=1");
        let first = turn(&directives, VERDICT_PROMPT, 1, 0, 0).text;
        assert_eq!(first, SCHEMA_ERROR_REPLY);
        assert!(!first.contains("VERDICT"), "{first}");
        let second = turn(&directives, VERDICT_PROMPT, 2, 1, 0).text;
        assert_eq!(second, PASSING_VERDICT);
    }

    #[test]
    fn a_final_reply_turn_reports_no_completion_and_writes_nothing() {
        let directives = Directives::parse("MOCK:complete_after=3 MOCK:write=a.txt::x");
        assert!(!turn(&directives, "do the work", 1, 0, 0)
            .text
            .contains(COMPLETION_MARKER));
        let last = turn(&directives, FINAL_PROMPT, 1, 0, 1);
        assert!(!last.text.contains(COMPLETION_MARKER), "{}", last.text);
        assert!(last.writes.is_empty());
        assert!(!last.text.is_empty());
        // The counter did not move, so prompt 2 still does not report completion.
        assert!(!turn(&directives, "do the work", 2, 0, 1)
            .text
            .contains(COMPLETION_MARKER));
    }

    #[test]
    fn empty_final_reply_directives_empty_only_the_scripted_turns() {
        let always = Directives::parse("MOCK:empty_final_reply");
        assert_eq!(turn(&always, FINAL_PROMPT, 1, 0, 1).text, "");
        let first = Directives::parse("MOCK:empty_final_reply_first=1");
        assert_eq!(turn(&first, FINAL_PROMPT, 1, 0, 1).text, "");
        assert!(!turn(&first, FINAL_PROMPT, 1, 0, 2).text.is_empty());
    }

    #[test]
    fn blocked_and_role_mismatch_answer_with_one_line() {
        let blocked = Directives::parse("MOCK:blocked=needs credentials");
        let text = turn(&blocked, "do the work", 1, 0, 0).text;
        assert_eq!(text, "OCEAN_TASK_BLOCKED: needs credentials");
        assert!(!text.contains(COMPLETION_MARKER));

        let mismatch = Directives::parse("MOCK:role_mismatch=the task asks for writes");
        let text = turn(&mismatch, VERDICT_PROMPT, 1, 0, 0).text;
        assert_eq!(text, "ROLE_MISMATCH: the task asks for writes");
    }

    #[test]
    fn blocked_first_reports_blocked_only_on_the_first_n_prompts() {
        let directives = Directives::parse("MOCK:blocked=needs credentials MOCK:blocked_first=2");
        assert_eq!(
            turn(&directives, "do the work", 2, 0, 0).text,
            "OCEAN_TASK_BLOCKED: needs credentials"
        );
        assert!(turn(&directives, "do the work", 3, 0, 0)
            .text
            .contains(COMPLETION_MARKER));
        // Scripted without a text, it still reports a blocker.
        let bare = Directives::parse("MOCK:blocked_first=1");
        assert!(turn(&bare, "do the work", 1, 0, 0)
            .text
            .starts_with(BLOCKED_PREFIX));
    }

    #[test]
    fn repeat_reply_always_answers_the_same_text_without_completion() {
        let directives = Directives::parse("MOCK:repeat_reply");
        for index in 1..=3 {
            let text = turn(&directives, "do the work", index, 0, 0).text;
            assert_eq!(text, REPEATED_REPLY);
            assert!(!text.contains(COMPLETION_MARKER));
        }
    }

    #[test]
    fn echo_wins_over_every_other_directive() {
        let directives = Directives::parse(
            "MOCK:echo=scripted MOCK:role_mismatch=nope MOCK:blocked=nope MOCK:verdict=FAIL",
        );
        assert_eq!(turn(&directives, VERDICT_PROMPT, 1, 0, 0).text, "scripted");
        assert!(!answers_a_verdict(&directives, VERDICT_PROMPT, 1));
    }

    #[test]
    fn role_mismatch_beats_blocked_and_blocked_beats_a_verdict() {
        let both = Directives::parse("MOCK:role_mismatch=wrong role MOCK:blocked=nope");
        assert_eq!(
            turn(&both, "do the work", 1, 0, 0).text,
            "ROLE_MISMATCH: wrong role"
        );
        let blocked = Directives::parse("MOCK:blocked=nope MOCK:verdict=FAIL");
        assert_eq!(
            turn(&blocked, VERDICT_PROMPT, 1, 0, 0).text,
            "OCEAN_TASK_BLOCKED: nope"
        );
        // A verdict still beats the final-reply turn.
        let verdict = Directives::parse("MOCK:verdict=FAIL");
        assert_eq!(turn(&verdict, FINAL_PROMPT, 1, 0, 1).text, FAILING_VERDICT);
    }

    #[test]
    fn a_report_directive_parses_only_the_six_grammar_states() {
        for state in ReportState::ALL {
            let directives = Directives::parse(&format!("MOCK:report={}", state.token()));
            assert_eq!(directives.report, Some(state));
        }
        for unknown in ["MOCK:report=READY", "MOCK:report=done", "MOCK:report="] {
            assert_eq!(Directives::parse(unknown).report, None, "{unknown}");
        }
    }

    #[test]
    fn every_report_block_is_well_formed() {
        for state in ReportState::ALL {
            for scripted in [
                "",
                " MOCK:question=which one? MOCK:question_for=src/lib.rs:12",
            ] {
                let directives =
                    Directives::parse(&format!("MOCK:report={}{scripted}", state.token()));
                let text = turn(&directives, "do the work", 1, 0, 0).text;
                assert_eq!(text.matches(REPORT_PREFIX).count(), 1, "{text}");
                assert_eq!(text.matches(SUMMARY_PREFIX).count(), 1, "{text}");
                let state_line = text
                    .lines()
                    .find(|line| line.starts_with(REPORT_PREFIX))
                    .expect("a report state line");
                let token = state_line.trim_start_matches(REPORT_PREFIX).trim();
                assert!(
                    ReportState::ALL.iter().any(|known| known.token() == token),
                    "unknown state `{token}` in {text}"
                );
                let summary = text
                    .lines()
                    .find(|line| line.starts_with(SUMMARY_PREFIX))
                    .expect("a summary line");
                assert!(!summary.trim_start_matches(SUMMARY_PREFIX).trim().is_empty());
                // A question is required exactly when the state is `waiting`, and
                // there is never a second one.
                let questions = text
                    .lines()
                    .filter(|line| line.starts_with(QUESTION_PREFIX))
                    .count();
                assert_eq!(
                    questions,
                    usize::from(state == ReportState::Waiting),
                    "{text}"
                );
                assert_eq!(
                    text.matches(QUESTION_FOR_PREFIX).count(),
                    usize::from(scripted.contains("question_for=")),
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn the_report_summary_describes_the_turn() {
        assert_eq!(
            turn(
                &Directives::parse("MOCK:report=progress"),
                "do the work",
                3,
                0,
                0
            )
            .text,
            "OCEAN_REPORT: progress\nSUMMARY: mock agent: answered prompt 3 of this session"
        );
    }

    #[test]
    fn a_waiting_report_asks_exactly_one_question() {
        let bare = turn(
            &Directives::parse("MOCK:report=waiting"),
            "do the work",
            2,
            0,
            0,
        )
        .text;
        let question = bare
            .lines()
            .find(|line| line.starts_with(QUESTION_PREFIX))
            .expect("a default question");
        assert!(question.ends_with('?'), "{bare}");
        assert!(!bare.contains(QUESTION_FOR_PREFIX), "{bare}");

        let scripted = turn(
            &Directives::parse(
                "MOCK:report=waiting MOCK:question=which database? MOCK:question_for=src/db.rs:42",
            ),
            "do the work",
            2,
            0,
            0,
        )
        .text;
        assert!(
            scripted.contains("\nQUESTION: which database?\n"),
            "{scripted}"
        );
        assert!(
            scripted.ends_with("\nQUESTION_FOR: src/db.rs:42"),
            "{scripted}"
        );

        // A question scripted for another state is not emitted.
        let ready = turn(
            &Directives::parse("MOCK:report=ready MOCK:question=which database?"),
            "do the work",
            1,
            0,
            0,
        )
        .text;
        assert!(!ready.contains(QUESTION_PREFIX), "{ready}");
    }

    #[test]
    fn a_scripted_question_cannot_break_the_one_marker_per_line_shape() {
        let directives = Directives::parse("MOCK:report=waiting MOCK:question=which\rone?");
        let text = turn(&directives, "do the work", 1, 0, 0).text;
        assert!(!text.contains('\r'), "{text:?}");
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with(QUESTION_PREFIX))
                .count(),
            1,
            "{text:?}"
        );
    }

    #[test]
    fn an_unknown_report_state_never_reaches_a_reply() {
        let directives = Directives::parse("MOCK:report=sideways MOCK:question=a?");
        let text = turn(&directives, "do the work", 1, 0, 0).text;
        assert!(!text.contains(REPORT_PREFIX), "{text}");
        assert!(!text.contains(QUESTION_PREFIX), "{text}");
        assert!(
            text.lines().last().unwrap().starts_with(COMPLETION_MARKER),
            "{text}"
        );
    }

    #[test]
    fn ready_keeps_the_completion_marker_and_the_other_states_do_not() {
        let ready = turn(
            &Directives::parse("MOCK:report=ready"),
            "do the work",
            1,
            0,
            0,
        )
        .text;
        assert!(
            ready.lines().last().unwrap().starts_with(COMPLETION_MARKER),
            "{ready}"
        );

        for state in [
            ReportState::Progress,
            ReportState::Waiting,
            ReportState::Failed,
            ReportState::Dropped,
        ] {
            let directives = Directives::parse(&format!("MOCK:report={}", state.token()));
            let text = turn(&directives, "do the work", 1, 0, 0).text;
            assert!(!text.contains(COMPLETION_MARKER), "{text}");
        }
    }

    #[test]
    fn a_blocked_report_also_carries_the_legacy_blocked_line() {
        let text = turn(
            &Directives::parse("MOCK:report=blocked"),
            "do the work",
            1,
            0,
            0,
        )
        .text;
        assert!(text.starts_with("OCEAN_REPORT: blocked\n"), "{text}");
        assert!(
            text.lines().any(|line| line.starts_with(BLOCKED_PREFIX)),
            "{text}"
        );
        assert!(!text.contains(COMPLETION_MARKER), "{text}");
        // The blocker text is reused once the blocked directive itself expired.
        let scripted = turn(
            &Directives::parse(
                "MOCK:report=blocked MOCK:blocked=needs credentials MOCK:blocked_first=0",
            ),
            "do the work",
            1,
            0,
            0,
        )
        .text;
        assert!(
            scripted.contains("OCEAN_TASK_BLOCKED: needs credentials"),
            "{scripted}"
        );
    }

    #[test]
    fn a_dropped_turn_writes_nothing() {
        let dropped = Directives::parse("MOCK:report=dropped MOCK:write=out.txt::x");
        assert!(turn(&dropped, "do the work", 1, 0, 0).writes.is_empty());
        let failed = Directives::parse("MOCK:report=failed MOCK:write=out.txt::x");
        assert_eq!(turn(&failed, "do the work", 1, 0, 0).writes.len(), 1);
    }

    #[test]
    fn a_report_block_beats_repeat_reply_and_the_completion_report() {
        let directives =
            Directives::parse("MOCK:report=progress MOCK:repeat_reply MOCK:complete_after=1");
        let text = turn(&directives, "do the work", 1, 0, 0).text;
        assert!(text.starts_with(REPORT_PREFIX), "{text}");
        assert_ne!(text, REPEATED_REPLY);
        assert!(!text.contains(COMPLETION_MARKER), "{text}");
    }

    #[test]
    fn the_legacy_tiers_win_over_a_report_block() {
        let echo = Directives::parse("MOCK:echo=scripted MOCK:report=waiting");
        assert_eq!(turn(&echo, "do the work", 1, 0, 0).text, "scripted");

        // A verification request never answers with a report block.
        let report = Directives::parse("MOCK:report=ready");
        let text = turn(&report, VERDICT_PROMPT, 1, 0, 0).text;
        assert_eq!(text, PASSING_VERDICT);
        assert!(!text.contains(REPORT_PREFIX), "{text}");

        // Neither does a final-reply turn, which also writes nothing.
        let last = turn(&report, FINAL_PROMPT, 1, 0, 1);
        assert!(!last.text.contains(REPORT_PREFIX), "{}", last.text);
        assert!(!last.text.contains(COMPLETION_MARKER), "{}", last.text);
        assert!(last.writes.is_empty());

        // An explicit blocker directive still answers with the single legacy line.
        let blocked = Directives::parse("MOCK:blocked=needs credentials MOCK:report=blocked");
        assert_eq!(
            turn(&blocked, "do the work", 1, 0, 0).text,
            "OCEAN_TASK_BLOCKED: needs credentials"
        );
    }

    #[test]
    fn a_verification_answer_ends_with_the_scripted_progress_line() {
        for (scripted, expected) in [
            ("MOCK:progress=yes", "PROGRESS: yes"),
            ("MOCK:progress=no", "PROGRESS: no (stalled)"),
            (
                "MOCK:progress=no MOCK:progress_reason=stalled",
                "PROGRESS: no (stalled)",
            ),
            (
                "MOCK:progress=no MOCK:progress_reason=drifted",
                "PROGRESS: no (drifted)",
            ),
        ] {
            let text = turn(&Directives::parse(scripted), VERDICT_PROMPT, 1, 0, 0).text;
            assert_eq!(text, format!("{PASSING_VERDICT}\n{expected}"), "{scripted}");
            assert!(
                text.lines().last().unwrap().starts_with(PROGRESS_PREFIX),
                "{text}"
            );
            assert_eq!(text.matches("VERDICT:").count(), 1, "{text}");

            // A failing verdict keeps its gaps above the verdict line.
            let failing = Directives::parse(&format!("MOCK:fail_verification {scripted}"));
            assert_eq!(
                turn(&failing, VERDICT_PROMPT, 1, 0, 0).text,
                format!("{FAILING_VERDICT}\n{expected}")
            );
        }
    }

    #[test]
    fn a_worker_reply_never_carries_a_progress_line() {
        let directives = Directives::parse("MOCK:progress=no MOCK:progress_reason=drifted");
        let text = turn(&directives, "do the work", 1, 0, 0).text;
        assert!(!text.contains(PROGRESS_PREFIX), "{text}");
        assert!(
            text.lines().last().unwrap().starts_with(COMPLETION_MARKER),
            "{text}"
        );
        // `progress=` alone does not make a prompt a verification request.
        assert!(!answers_a_verdict(&directives, "do the work", 1));
        // An answer that omits the verdict statement carries none either.
        let schema = Directives::parse("MOCK:schema_error_first=1 MOCK:progress=yes");
        assert_eq!(
            turn(&schema, VERDICT_PROMPT, 1, 0, 0).text,
            SCHEMA_ERROR_REPLY
        );
    }
}
