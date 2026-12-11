//! End-to-end tests: the SDK's own client role drives the agent in-process.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    CancelNotification, ContentBlock, InitializeRequest, PromptRequest, SessionId, StopReason,
};
use agent_client_protocol::v1::{ActiveSession, ConnectionTo, SessionMessage};
use agent_client_protocol::{Agent, Client, ErrorCode, Result};

use crate::directives::{
    COMPLETION_MARKER, FAILING_VERDICT, PARTIAL_VERDICT, PASSING_VERDICT, QUESTION_FOR_PREFIX,
    QUESTION_PREFIX, REPEATED_REPLY, REPORT_PREFIX, SCHEMA_ERROR_REPLY, SUMMARY_PREFIX,
};
use crate::server;

/// A prompt shaped like the verifier prompt and the schema-retry instruction.
const VERDICT_PROMPT: &str =
    "audit the brief and reply with exactly one `VERDICT: <PASS|FAIL|PARTIAL>` line";

static SCRATCH: AtomicU32 = AtomicU32::new(0);

/// A private directory for a test that needs one; the caller removes it.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ocean-mock-agent-{name}-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).expect("scratch directory");
    dir
}

/// Any absolute path works as a cwd for a test that writes nothing.
fn any_cwd() -> PathBuf {
    std::env::temp_dir()
}

async fn with_agent<T>(op: impl AsyncFnOnce(ConnectionTo<Agent>) -> Result<T>) -> Result<T> {
    Client.v1().connect_with(server::agent(), op).await
}

async fn initialized(cx: &ConnectionTo<Agent>) -> Result<()> {
    cx.send_request(InitializeRequest::new(ProtocolVersion::V1))
        .block_task()
        .await?;
    Ok(())
}

async fn session(cx: &ConnectionTo<Agent>, cwd: &Path) -> Result<ActiveSession<'static, Agent>> {
    Ok(cx
        .build_session(cwd)
        .block_task()
        .start_session()
        .await?
        .session)
}

/// Project Ocean's rule: the marker only counts at the start of the last
/// non-blank line.
fn reports_completion(text: &str) -> bool {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| line.trim_start().starts_with(COMPLETION_MARKER))
}

#[tokio::test]
async fn initialize_answers_v1_with_minimal_capabilities() -> Result<()> {
    with_agent(async |cx| {
        let response = cx
            .send_request(InitializeRequest::new(ProtocolVersion::V1))
            .block_task()
            .await?;
        assert_eq!(response.protocol_version, ProtocolVersion::V1);
        assert!(!response.agent_capabilities.load_session);
        assert!(response.auth_methods.is_empty());
        Ok(())
    })
    .await
}

#[tokio::test]
async fn session_new_returns_a_session_id() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let setup = cx
            .build_session(any_cwd())
            .block_task()
            .start_session()
            .await?;
        assert_eq!(setup.response.session_id, SessionId::new("mock-session-1"));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_plain_prompt_streams_updates_and_ends_the_turn() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;

        session.send_prompt("do the thing")?;
        let mut updates = 0;
        let stop_reason = loop {
            match session.read_update().await? {
                SessionMessage::Message(_) => updates += 1,
                SessionMessage::PromptResponse(response) => break response?.stop_reason,
                other => panic!("unexpected session message: {other:?}"),
            }
        };
        assert!(
            updates >= 2,
            "expected several session/update notifications, got {updates}"
        );
        assert_eq!(stop_reason, StopReason::EndTurn);

        session.send_prompt("and again")?;
        let text = session.read_to_string().await?;
        assert!(reports_completion(&text), "{text}");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn complete_after_reports_completion_only_from_the_nth_prompt() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        for prompt in 1..=4 {
            session.send_prompt("MOCK:complete_after=3")?;
            let text = session.read_to_string().await?;
            assert_eq!(
                reports_completion(&text),
                prompt >= 3,
                "prompt {prompt}: {text}"
            );
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn never_complete_never_reports_completion() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        for prompt in 1..=3 {
            session.send_prompt("MOCK:never_complete")?;
            let text = session.read_to_string().await?;
            assert!(!text.contains(COMPLETION_MARKER), "prompt {prompt}: {text}");
            assert!(!text.is_empty());
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn write_directives_create_files_in_the_session_cwd() -> Result<()> {
    let cwd = scratch_dir("writes");
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &cwd).await?;
        session.send_prompt(
            "MOCK:write=out/one.txt::first\nMOCK:write=two.txt::second\nMOCK:write=../escaped.txt::no",
        )?;
        session.read_to_string().await?;
        Ok(())
    })
    .await?;

    assert_eq!(
        std::fs::read_to_string(cwd.join("out/one.txt")).unwrap(),
        "first"
    );
    assert_eq!(
        std::fs::read_to_string(cwd.join("two.txt")).unwrap(),
        "second"
    );
    assert!(!cwd.parent().unwrap().join("escaped.txt").exists());
    let _ = std::fs::remove_dir_all(&cwd);
    Ok(())
}

#[tokio::test]
async fn delay_ms_delays_the_answer() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        let started = Instant::now();
        session.send_prompt("MOCK:delay_ms=250")?;
        session.read_to_string().await?;
        assert!(
            started.elapsed() >= Duration::from_millis(250),
            "answered after {:?}",
            started.elapsed()
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn verification_answers_carry_the_scripted_verdict() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        for (prompt, expected) in [
            ("MOCK:fail_verification", FAILING_VERDICT),
            ("MOCK:pass_verification", PASSING_VERDICT),
            ("MOCK:verdict=PARTIAL", PARTIAL_VERDICT),
            // No directive: a prompt asking for a verdict statement passes by default.
            (VERDICT_PROMPT, PASSING_VERDICT),
        ] {
            session.send_prompt(prompt)?;
            let text = session.read_to_string().await?;
            assert_eq!(text, expected, "prompt {prompt:?}");
            assert_eq!(text.matches("VERDICT:").count(), 1, "{text}");
            assert!(
                text.lines().last().unwrap().starts_with("VERDICT: "),
                "{text}"
            );
        }
        // FAIL and PARTIAL list their gaps as `- ` bullets above the verdict line.
        assert_eq!(
            FAILING_VERDICT
                .lines()
                .filter(|line| line.starts_with("- "))
                .count(),
            2
        );
        assert_eq!(
            PARTIAL_VERDICT
                .lines()
                .filter(|line| line.starts_with("- "))
                .count(),
            2
        );
        assert!(PASSING_VERDICT.lines().all(|line| !line.starts_with("- ")));
        Ok(())
    })
    .await
}

#[tokio::test]
async fn fail_verification_first_fails_only_the_first_n_verdicts() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;

        // A prompt carrying no verification directive must not spend the verdict budget.
        session.send_prompt("do the work")?;
        assert!(reports_completion(&session.read_to_string().await?));

        for expected in [FAILING_VERDICT, PASSING_VERDICT] {
            session.send_prompt(format!("{VERDICT_PROMPT}\nMOCK:fail_verification_first=1"))?;
            assert_eq!(session.read_to_string().await?, expected);
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn schema_error_first_answers_without_a_verdict_line_once() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        let prompt = format!("{VERDICT_PROMPT}\nMOCK:schema_error_first=1");

        session.send_prompt(&prompt)?;
        let text = session.read_to_string().await?;
        assert_eq!(text, SCHEMA_ERROR_REPLY);
        assert!(!text.contains("VERDICT"), "{text}");

        session.send_prompt(&prompt)?;
        assert_eq!(session.read_to_string().await?, PASSING_VERDICT);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn only_the_schema_instruction_makes_a_prompt_a_verification_request() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;

        // Mentions the verifier, `passed` and `issues`, but asks for no verdict.
        session.send_prompt("a verifier will audit whether this passed and list its issues")?;
        let text = session.read_to_string().await?;
        assert!(reports_completion(&text), "{text}");

        session.send_prompt(VERDICT_PROMPT)?;
        assert_eq!(session.read_to_string().await?, PASSING_VERDICT);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_coder_prompt_is_not_mistaken_for_a_verification_request() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        session.send_prompt(
            "你的改动随后会被一个独立的 verifier 代理审计，请按可被审计的方式工作。",
        )?;
        let text = session.read_to_string().await?;
        assert!(reports_completion(&text), "{text}");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_final_reply_turn_reports_no_completion_and_writes_nothing() -> Result<()> {
    let cwd = scratch_dir("final-reply");
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &cwd).await?;
        session.send_prompt("MOCK:complete_after=3")?;
        assert!(!reports_completion(&session.read_to_string().await?));

        session
            .send_prompt("OCEAN_FINAL_REPLY: write your final reply\nMOCK:write=final.txt::nope")?;
        let text = session.read_to_string().await?;
        assert!(!reports_completion(&text), "{text}");
        assert!(!text.contains(COMPLETION_MARKER), "{text}");
        assert!(!text.is_empty(), "{text}");
        assert!(
            !cwd.join("final.txt").exists(),
            "a final-reply turn must not write files"
        );

        // The prompt counter did not move, so this is still the second prompt.
        session.send_prompt("MOCK:complete_after=3")?;
        let text = session.read_to_string().await?;
        assert!(!reports_completion(&text), "{text}");
        assert!(text.contains("prompt 2"), "{text}");
        Ok(())
    })
    .await?;
    let _ = std::fs::remove_dir_all(&cwd);
    Ok(())
}

#[tokio::test]
async fn empty_final_reply_empties_only_the_scripted_final_turns() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;

        for expected_empty in [true, false] {
            session.send_prompt(
                "OCEAN_FINAL_REPLY: write your final reply\nMOCK:empty_final_reply_first=1",
            )?;
            let text = session.read_to_string().await?;
            assert_eq!(text.is_empty(), expected_empty, "{text}");
        }

        session.send_prompt("OCEAN_FINAL_REPLY: write your final reply\nMOCK:empty_final_reply")?;
        assert_eq!(session.read_to_string().await?, "");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn blocked_and_role_mismatch_answer_with_a_single_line() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        for (prompt, expected) in [
            (
                "MOCK:blocked=needs credentials",
                "OCEAN_TASK_BLOCKED: needs credentials",
            ),
            (
                "MOCK:role_mismatch=the task asks for writes",
                "ROLE_MISMATCH: the task asks for writes",
            ),
        ] {
            session.send_prompt(prompt)?;
            let text = session.read_to_string().await?;
            assert_eq!(text, expected, "prompt {prompt:?}");
            assert!(!text.contains(COMPLETION_MARKER), "{text}");
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn blocked_first_reports_blocked_only_on_the_first_n_prompts() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        for prompt in 1..=3 {
            session.send_prompt("MOCK:blocked=needs credentials MOCK:blocked_first=2")?;
            let text = session.read_to_string().await?;
            assert_eq!(
                text.starts_with("OCEAN_TASK_BLOCKED: needs credentials"),
                prompt <= 2,
                "prompt {prompt}: {text}"
            );
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn repeat_reply_always_answers_the_same_text() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        for prompt in 1..=3 {
            session.send_prompt("MOCK:repeat_reply")?;
            let text = session.read_to_string().await?;
            assert_eq!(text, REPEATED_REPLY, "prompt {prompt}");
            assert!(!reports_completion(&text), "{text}");
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn echo_answers_with_exactly_the_scripted_text() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        session.send_prompt("MOCK:echo=INJECTED <script>alert(1)</script>")?;
        let text = session.read_to_string().await?;
        assert_eq!(text, "INJECTED <script>alert(1)</script>");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn unknown_directives_fall_back_to_the_default_answer() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        session.send_prompt("MOCK:wat=1 MOCK:complete_after=soon MOCK:write=broken")?;
        let text = session.read_to_string().await?;
        assert!(reports_completion(&text), "{text}");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn cancel_ends_the_in_flight_prompt() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        session.send_prompt("MOCK:delay_ms=60000")?;
        cx.send_notification(CancelNotification::new(session.session_id().clone()))?;

        let started = Instant::now();
        let stop_reason = match session.read_update().await? {
            SessionMessage::PromptResponse(response) => response?.stop_reason,
            other => panic!("a cancelled turn streams nothing: {other:?}"),
        };
        assert_eq!(stop_reason, StopReason::Cancelled);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cancel waited for the scripted delay: {:?}",
            started.elapsed()
        );
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_prompt_for_an_unknown_session_is_rejected() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let error = cx
            .send_request(PromptRequest::new(
                SessionId::new("nope"),
                vec![ContentBlock::from("hi")],
            ))
            .block_task()
            .await
            .expect_err("an unknown session must be rejected");
        assert_eq!(error.code, ErrorCode::INVALID_PARAMS);
        Ok(())
    })
    .await
}

#[tokio::test]
async fn report_directives_answer_with_a_well_formed_report_block() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        for (prompt, state) in [
            ("MOCK:report=progress", "progress"),
            ("MOCK:report=waiting", "waiting"),
            ("MOCK:report=ready", "ready"),
            ("MOCK:report=blocked", "blocked"),
            ("MOCK:report=failed", "failed"),
            ("MOCK:report=dropped", "dropped"),
        ] {
            session.send_prompt(prompt)?;
            let text = session.read_to_string().await?;
            let head = format!("{REPORT_PREFIX} {state}\n{SUMMARY_PREFIX} ");
            assert!(text.starts_with(&head), "{prompt}: {text}");
            assert_eq!(text.matches(REPORT_PREFIX).count(), 1, "{prompt}: {text}");
            assert_eq!(text.matches(SUMMARY_PREFIX).count(), 1, "{prompt}: {text}");
            assert_eq!(
                text.lines()
                    .filter(|line| line.starts_with(QUESTION_PREFIX))
                    .count(),
                usize::from(state == "waiting"),
                "{prompt}: {text}"
            );
            assert_eq!(
                reports_completion(&text),
                state == "ready",
                "{prompt}: {text}"
            );
            assert_eq!(
                text.lines()
                    .any(|line| line.starts_with("OCEAN_TASK_BLOCKED:")),
                state == "blocked",
                "{prompt}: {text}"
            );
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_waiting_report_carries_the_scripted_question_and_its_pointer() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        session.send_prompt(
            "MOCK:report=waiting MOCK:question=which database? MOCK:question_for=src/db.rs:42",
        )?;
        let text = session.read_to_string().await?;
        assert!(
            text.contains(&format!("\n{QUESTION_PREFIX} which database?\n")),
            "{text}"
        );
        assert!(
            text.ends_with(&format!("\n{QUESTION_FOR_PREFIX} src/db.rs:42")),
            "{text}"
        );
        assert!(!reports_completion(&text), "{text}");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_dropped_report_writes_nothing() -> Result<()> {
    let cwd = scratch_dir("dropped");
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &cwd).await?;
        session.send_prompt("MOCK:report=dropped MOCK:write=out.txt::nope")?;
        let text = session.read_to_string().await?;
        assert!(text.starts_with(REPORT_PREFIX), "{text}");
        assert!(!reports_completion(&text), "{text}");
        Ok(())
    })
    .await?;
    assert!(
        !cwd.join("out.txt").exists(),
        "a dropped task must not write files"
    );
    let _ = std::fs::remove_dir_all(&cwd);
    Ok(())
}

#[tokio::test]
async fn verification_answers_end_with_the_scripted_progress_line() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        for (directive, expected) in [
            ("MOCK:progress=yes", "PROGRESS: yes"),
            ("MOCK:progress=no", "PROGRESS: no (stalled)"),
            (
                "MOCK:progress=no MOCK:progress_reason=drifted",
                "PROGRESS: no (drifted)",
            ),
        ] {
            session.send_prompt(format!("{VERDICT_PROMPT}\n{directive}"))?;
            let text = session.read_to_string().await?;
            assert_eq!(
                text,
                format!("{PASSING_VERDICT}\n{expected}"),
                "{directive}"
            );
            assert_eq!(text.matches("VERDICT:").count(), 1, "{text}");
        }

        // A worker reply never carries one.
        session.send_prompt("do the work MOCK:progress=no")?;
        let text = session.read_to_string().await?;
        assert!(!text.contains("PROGRESS:"), "{text}");
        assert!(reports_completion(&text), "{text}");
        Ok(())
    })
    .await
}

#[tokio::test]
async fn neither_a_verification_request_nor_a_final_reply_turn_answers_with_a_report() -> Result<()>
{
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;

        session.send_prompt(format!("{VERDICT_PROMPT}\nMOCK:report=ready"))?;
        let text = session.read_to_string().await?;
        assert_eq!(text, PASSING_VERDICT);
        assert!(!text.contains(REPORT_PREFIX), "{text}");

        session.send_prompt("OCEAN_FINAL_REPLY: write your final reply\nMOCK:report=ready")?;
        let text = session.read_to_string().await?;
        assert!(!text.contains(REPORT_PREFIX), "{text}");
        assert!(!reports_completion(&text), "{text}");
        Ok(())
    })
    .await
}
