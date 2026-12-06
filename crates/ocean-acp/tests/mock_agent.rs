//! Integration tests against the real `ocean-mock-agent` binary.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use ocean_acp::{spawn, AcpError, ClientOptions, StopReason};
use ocean_core::domain::AgentConfig;

const COMPLETION_MARKER: &str = "OCEAN_TASK_COMPLETE";

/// `target/<profile>`, derived from this test binary's own path.
fn target_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    exe.parent()
        .and_then(Path::parent)
        .expect("target/<profile>/deps")
        .to_path_buf()
}

/// The mock agent, built once if the binary is missing.
fn mock_agent() -> PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let binary = target_dir().join("ocean-mock-agent");
            if binary.exists() {
                return binary;
            }
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .expect("workspace root");
            let status = Command::new(env!("CARGO"))
                .args(["build", "-p", "ocean-mock-agent"])
                .current_dir(root)
                .status();
            assert!(
                status.is_ok_and(|status| status.success()),
                "cannot build ocean-mock-agent"
            );
            assert!(
                binary.exists(),
                "{} is missing after the build",
                binary.display()
            );
            binary
        })
        .clone()
}

fn agent() -> AgentConfig {
    AgentConfig::new("mock", "Mock agent", mock_agent().to_string_lossy())
}

fn options() -> ClientOptions {
    ClientOptions {
        prompt_timeout: Duration::from_secs(10),
        ..ClientOptions::default()
    }
}

/// A private directory for one test; the caller removes it.
fn scratch(name: &str) -> PathBuf {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "ocean-acp-{name}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).expect("scratch directory");
    dir
}

/// Project Ocean's rule: the marker only counts at the start of the last
/// non-blank line.
fn reports_completion(text: &str) -> bool {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| line.starts_with(COMPLETION_MARKER))
}

#[tokio::test]
async fn handshake_returns_a_session_id() {
    let cwd = scratch("handshake");
    let connection = spawn(&agent(), &cwd, options()).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    assert!(
        session.session_id().starts_with("mock-session-"),
        "unexpected session id `{}`",
        session.session_id()
    );
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn a_plain_prompt_returns_the_text_and_end_turn() {
    let cwd = scratch("prompt");
    let connection = spawn(&agent(), &cwd, options()).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    let outcome = session.prompt("say something").await.expect("prompt");
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(
        outcome.text.contains("answered prompt 1"),
        "{}",
        outcome.text
    );
    assert!(reports_completion(&outcome.text), "{}", outcome.text);
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn chunks_stream_before_the_prompt_resolves() {
    let cwd = scratch("stream");
    let connection = spawn(&agent(), &cwd, options()).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    let mut updates = session.subscribe();
    let mut prompt = std::pin::pin!(session.prompt("stream please"));

    // `biased` polls the subscription first, so a prompt that had already
    // resolved would take the second branch and fail the test.
    let first = tokio::select! {
        biased;
        update = updates.recv() => update.expect("a chunk"),
        outcome = &mut prompt => panic!("the prompt resolved before any chunk: {outcome:?}"),
    };
    assert_eq!(first.agent_id, "mock");
    assert_eq!(first.session_id, session.session_id());

    let outcome = prompt.await.expect("prompt");
    let mut streamed = first.text;
    while let Ok(update) = updates.try_recv() {
        streamed.push_str(&update.text);
    }
    assert_eq!(streamed, outcome.text);
    assert!(streamed.contains('\n'), "one chunk per line: {streamed:?}");
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn completion_is_reported_from_the_second_prompt_onwards() {
    let cwd = scratch("complete-after");
    let connection = spawn(&agent(), &cwd, options()).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    let first = session
        .prompt("MOCK:complete_after=2")
        .await
        .expect("prompt");
    let second = session
        .prompt("MOCK:complete_after=2")
        .await
        .expect("prompt");
    assert!(!reports_completion(&first.text), "{}", first.text);
    assert!(reports_completion(&second.text), "{}", second.text);
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn never_complete_never_reports_completion() {
    let cwd = scratch("never-complete");
    let connection = spawn(&agent(), &cwd, options()).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    let outcome = session.prompt("MOCK:never_complete").await.expect("prompt");
    assert_eq!(outcome.stop_reason, StopReason::EndTurn);
    assert!(!reports_completion(&outcome.text), "{}", outcome.text);
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn a_scripted_write_lands_in_the_session_cwd() {
    let cwd = scratch("write");
    let connection = spawn(&agent(), &cwd, options()).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    session
        .prompt("go\nMOCK:write=out/hello.txt::hi there")
        .await
        .expect("prompt");
    let written = std::fs::read_to_string(cwd.join("out/hello.txt")).expect("the scripted file");
    assert_eq!(written, "hi there");
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn a_slow_prompt_times_out() {
    let cwd = scratch("timeout");
    let options = ClientOptions {
        prompt_timeout: Duration::from_millis(150),
        ..options()
    };
    let connection = spawn(&agent(), &cwd, options).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    let error = session
        .prompt("MOCK:delay_ms=3000")
        .await
        .expect_err("the prompt must time out");
    assert!(
        matches!(
            error,
            AcpError::Timeout {
                method: "session/prompt",
                ..
            }
        ),
        "{error}"
    );
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn cancelling_an_in_flight_prompt_returns_promptly() {
    let cwd = scratch("cancel");
    let connection = spawn(&agent(), &cwd, options()).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    let prompt = tokio::spawn({
        let session = session.clone();
        async move { session.prompt("MOCK:delay_ms=5000").await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;

    let started = Instant::now();
    session.cancel().await.expect("cancel");
    let outcome = tokio::time::timeout(Duration::from_secs(2), prompt)
        .await
        .expect("the cancelled prompt resolves")
        .expect("the prompt task")
        .expect("prompt outcome");
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(outcome.stop_reason, StopReason::Cancelled);
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn killing_the_agent_mid_session_surfaces_an_error() {
    let cwd = scratch("kill");
    let connection = spawn(&agent(), &cwd, options()).await.expect("spawn");
    let session = connection.new_session(&cwd).await.expect("session");
    let prompt = tokio::spawn({
        let session = session.clone();
        async move { session.prompt("MOCK:delay_ms=5000").await }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;

    connection.kill();
    let error = tokio::time::timeout(Duration::from_secs(5), prompt)
        .await
        .expect("a dead agent must not hang the prompt")
        .expect("the prompt task")
        .expect_err("the agent is gone");
    assert!(matches!(error, AcpError::AgentExited { .. }), "{error}");
    let ended = connection.closed().await.expect("the connection failed");
    assert!(matches!(ended, AcpError::AgentExited { .. }), "{ended}");
    connection.shutdown().await;
    let _ = std::fs::remove_dir_all(&cwd);
}

#[tokio::test]
async fn a_missing_command_is_a_spawn_error() {
    let cwd = scratch("spawn");
    let mut config = agent();
    config.command = "ocean-no-such-agent-4f2c".to_string();
    let error = spawn(&config, &cwd, options())
        .await
        .expect_err("a missing command cannot spawn");
    assert!(matches!(error, AcpError::Spawn { .. }), "{error}");
    let _ = std::fs::remove_dir_all(&cwd);
}
