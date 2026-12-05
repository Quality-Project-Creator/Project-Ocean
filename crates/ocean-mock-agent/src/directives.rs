//! Scripted behaviour: the directives a prompt may carry and the answer they
//! produce.

/// Project Ocean's completion marker. The orchestrator only honours it when it
/// starts the last non-blank line of the agent's message.
pub const COMPLETION_MARKER: &str = "OCEAN_TASK_COMPLETE";

/// Verdict answering a verification request that passes.
pub const PASSING_VERDICT: &str = r#"{"passed": true, "issues": []}"#;

/// Verdict answering a verification request that fails.
pub const FAILING_VERDICT: &str =
    r#"{"passed": false, "issues": ["mock agent: verification was scripted to fail"]}"#;

const PREFIX: &str = "MOCK:";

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
            "complete_after" => {
                if let Some(n) = value.and_then(|value| value.trim().parse().ok()) {
                    self.complete_after = Some(n);
                }
            }
            "delay_ms" => {
                if let Some(ms) = value.and_then(|value| value.trim().parse().ok()) {
                    self.delay_ms = Some(ms);
                }
            }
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
            "fail_verification_first" => {
                if let Some(n) = value.and_then(|value| value.trim().parse().ok()) {
                    self.fail_verification_first = Some(n);
                }
            }
            "echo" => self.echo = value.map(str::to_string),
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
    }
}

/// The text a prompt turn answers with.
///
/// `index` is the 1-based position of the prompt in its session, `prompt` is
/// the text the client sent — only the verification heuristic reads it — and
/// `verdicts` is how many verification prompts this process already answered.
pub fn reply(directives: &Directives, prompt: &str, index: u32, verdicts: u32) -> String {
    if let Some(echo) = &directives.echo {
        return echo.clone();
    }
    if answers_a_verdict(directives, prompt) {
        let fail = directives.fail_verification
            || directives
                .fail_verification_first
                .is_some_and(|n| verdicts < n);
        return if fail {
            FAILING_VERDICT
        } else {
            PASSING_VERDICT
        }
        .to_string();
    }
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

/// Whether this turn answers with a verdict rather than a completion report.
pub fn answers_a_verdict(directives: &Directives, prompt: &str) -> bool {
    directives.echo.is_none()
        && (directives.fail_verification
            || directives.pass_verification
            || asks_for_a_verdict(prompt))
}

/// A prompt asks for a verdict when it names both keys of the verdict JSON.
///
/// Keyword matching on `verify`/`audit` would misfire: Project Ocean's coder
/// prompt mentions the verifier and the audit without asking for a verdict.
fn asks_for_a_verdict(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    lower.contains("passed") && lower.contains("issues")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn several_directives_on_one_line_are_parsed() {
        let directives = Directives::parse("go MOCK:delay_ms=5 MOCK:write=a.txt::x y MOCK:echo=hi");
        assert_eq!(directives.delay_ms, Some(5));
        assert_eq!(directives.writes, vec![("a.txt".to_string(), "x y".to_string())]);
        assert_eq!(directives.echo.as_deref(), Some("hi"));
    }

    #[test]
    fn unknown_and_unparsable_directives_are_ignored() {
        let directives = Directives::parse("MOCK:wat MOCK:complete_after=soon MOCK:write=broken");
        assert!(directives.is_empty());
    }

    #[test]
    fn completion_is_reported_from_the_nth_prompt_onwards() {
        let directives = Directives::parse("MOCK:complete_after=2");
        assert!(!reply(&directives, "task", 1, 0).contains(COMPLETION_MARKER));
        assert!(reply(&directives, "task", 2, 0).lines().last().unwrap().starts_with(COMPLETION_MARKER));
        assert!(reply(&directives, "task", 3, 0).contains(COMPLETION_MARKER));
    }

    #[test]
    fn a_prompt_without_directives_reports_completion() {
        let text = reply(&Directives::default(), "task", 1, 0);
        assert!(text.lines().last().unwrap().starts_with(COMPLETION_MARKER));
    }

    #[test]
    fn fail_verification_first_fails_only_the_first_n_verdicts() {
        let directives = Directives::parse("MOCK:fail_verification_first=2");
        assert_eq!(directives.fail_verification_first, Some(2));
        assert!(!directives.is_empty());
        let verdict = "reply with passed and issues";
        assert_eq!(reply(&directives, verdict, 1, 0), FAILING_VERDICT);
        assert_eq!(reply(&directives, verdict, 2, 1), FAILING_VERDICT);
        assert_eq!(reply(&directives, verdict, 3, 2), PASSING_VERDICT);
        // A prompt that asks for no verdict stays a completion report.
        assert!(reply(&directives, "do the work", 1, 0).contains(COMPLETION_MARKER));
        // An explicit `fail_verification` still wins.
        let always = Directives::parse("MOCK:fail_verification MOCK:fail_verification_first=0");
        assert_eq!(reply(&always, verdict, 1, 9), FAILING_VERDICT);
    }}
