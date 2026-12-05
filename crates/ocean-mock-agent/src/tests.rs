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

use crate::directives::{COMPLETION_MARKER, FAILING_VERDICT, PASSING_VERDICT};
use crate::server;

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
        assert!(updates >= 2, "expected several session/update notifications, got {updates}");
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
            assert_eq!(reports_completion(&text), prompt >= 3, "prompt {prompt}: {text}");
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

    assert_eq!(std::fs::read_to_string(cwd.join("out/one.txt")).unwrap(), "first");
    assert_eq!(std::fs::read_to_string(cwd.join("two.txt")).unwrap(), "second");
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
            // No directive: a prompt asking for a verdict passes by default.
            ("audit the diff and reply with passed and issues", PASSING_VERDICT),
        ] {
            session.send_prompt(prompt)?;
            let text = session.read_to_string().await?;
            assert_eq!(text, expected, "prompt {prompt:?}");
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn fail_verification_first_fails_only_the_first_n_verdicts() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;

        // A prompt that asks for no verdict must not spend the verdict budget.
        session.send_prompt("do the work\nMOCK:fail_verification_first=1")?;
        assert!(reports_completion(&session.read_to_string().await?));

        for expected in [FAILING_VERDICT, PASSING_VERDICT] {
            session.send_prompt("reply with passed and issues\nMOCK:fail_verification_first=1")?;
            assert_eq!(session.read_to_string().await?, expected);
        }
        Ok(())
    })
    .await
}

#[tokio::test]
async fn a_coder_prompt_is_not_mistaken_for_a_verification_request() -> Result<()> {
    with_agent(async |cx| {
        initialized(&cx).await?;
        let mut session = session(&cx, &any_cwd()).await?;
        session.send_prompt("你的改动随后会被一个独立的 verifier 代理审计，请按可被审计的方式工作。")?;
        let text = session.read_to_string().await?;
        assert!(reports_completion(&text), "{text}");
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
        let stop_reason = loop {
            match session.read_update().await? {
                SessionMessage::PromptResponse(response) => break response?.stop_reason,
                other => panic!("a cancelled turn streams nothing: {other:?}"),
            }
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
