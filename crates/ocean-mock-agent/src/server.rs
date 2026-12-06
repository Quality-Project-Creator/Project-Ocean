//! The ACP v1 agent: `initialize`, `session/new`, `session/prompt` and
//! `session/cancel`, with per-session scripted behaviour.
//!
//! Diagnostics go to stderr; stdout carries JSON-RPC only.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    AgentCapabilities, CancelNotification, ContentBlock, ContentChunk, Implementation,
    InitializeRequest, InitializeResponse, NewSessionRequest, NewSessionResponse, PromptRequest,
    PromptResponse, SessionId, SessionNotification, SessionUpdate, StopReason, TextContent,
};
use agent_client_protocol::v1::{ConnectionTo, Responder};
use agent_client_protocol::{
    on_receive_notification, on_receive_request, Agent, Client, ConnectTo, Error, Result,
};
use tokio::sync::watch;

use crate::directives::{self, Directives, Turn};

/// Directives for callers that cannot control the prompt text. Only read when
/// the prompt itself carries no directive.
const DIRECTIVES_ENV: &str = "OCEAN_MOCK_DIRECTIVES";

struct Session {
    cwd: PathBuf,
    prompts: u32,
    /// Final-reply turns this session answered, so
    /// `MOCK:empty_final_reply_first=N` can empty only the first N of them.
    finals: u32,
    /// Set by `session/cancel`, cleared by the next prompt.
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct State {
    sessions: Mutex<HashMap<SessionId, Session>>,
    created: AtomicU32,
    /// Verification prompts this process has answered, so
    /// `MOCK:fail_verification_first=N` can fail the first N of them.
    verdicts: AtomicU32,
}

impl State {
    fn create(&self, cwd: PathBuf) -> SessionId {
        let index = self.created.fetch_add(1, Ordering::SeqCst) + 1;
        let id = SessionId::new(format!("mock-session-{index}"));
        let session = Session {
            cwd,
            prompts: 0,
            finals: 0,
            cancel: watch::channel(false).0,
        };
        self.sessions.lock().unwrap().insert(id.clone(), session);
        id
    }

    fn cancel(&self, id: &SessionId) {
        match self.sessions.lock().unwrap().get(id) {
            Some(session) => {
                session.cancel.send_replace(true);
            }
            None => eprintln!("ocean-mock-agent: session/cancel for unknown session `{id}`"),
        }
    }
}

/// The agent, ready to be connected to a client transport.
pub fn agent() -> impl ConnectTo<Client> {
    let state = Arc::new(State::default());
    Agent
        .v1()
        .name("ocean-mock-agent")
        .on_receive_request(
            async move |_request: InitializeRequest, responder, _cx| {
                responder.respond(
                    InitializeResponse::new(ProtocolVersion::V1)
                        .agent_capabilities(AgentCapabilities::new())
                        .agent_info(Implementation::new(
                            "ocean-mock-agent",
                            env!("CARGO_PKG_VERSION"),
                        )),
                )
            },
            on_receive_request!(),
        )
        .on_receive_request(
            {
                let state = state.clone();
                async move |request: NewSessionRequest, responder, _cx| {
                    let id = state.create(request.cwd);
                    eprintln!("ocean-mock-agent: session `{id}` created");
                    responder.respond(NewSessionResponse::new(id))
                }
            },
            on_receive_request!(),
        )
        .on_receive_request(
            {
                let state = state.clone();
                async move |request: PromptRequest, responder, cx: ConnectionTo<Client>| {
                    let session_id = request.session_id.clone();
                    let prompt = prompt_text(&request.prompt);
                    // A final-reply turn is the gate after an accepted
                    // completion proposal, not another round of work.
                    let final_reply = directives::is_final_reply(&prompt);
                    let (cwd, index, finals, cancel) = {
                        let mut sessions = state.sessions.lock().unwrap();
                        let Some(session) = sessions.get_mut(&session_id) else {
                            return responder.respond_with_error(
                                Error::invalid_params()
                                    .data(format!("unknown session `{session_id}`")),
                            );
                        };
                        if final_reply {
                            session.finals += 1;
                        } else {
                            session.prompts += 1;
                        }
                        session.cancel.send_replace(false);
                        (
                            session.cwd.clone(),
                            session.prompts,
                            session.finals,
                            session.cancel.subscribe(),
                        )
                    };
                    let from_prompt = Directives::parse(&prompt);
                    let directives = if from_prompt.is_empty() {
                        Directives::parse(&std::env::var(DIRECTIVES_ENV).unwrap_or_default())
                    } else {
                        from_prompt
                    };
                    let verdict = directives::answers_a_verdict(&directives, &prompt, index);
                    let verdicts = state
                        .verdicts
                        .fetch_add(u32::from(verdict), Ordering::SeqCst);
                    let turn = directives::turn(&directives, &prompt, index, verdicts, finals);
                    // The turn runs in its own task so a slow prompt neither
                    // blocks the dispatch loop nor delays `session/cancel`.
                    cx.spawn(run_turn(
                        cx.clone(),
                        responder,
                        session_id,
                        cwd,
                        index,
                        turn,
                        cancel,
                    ))
                }
            },
            on_receive_request!(),
        )
        .on_receive_notification(
            {
                let state = state.clone();
                async move |notification: CancelNotification, _cx| {
                    state.cancel(&notification.session_id);
                    Ok(())
                }
            },
            on_receive_notification!(),
        )
}

async fn run_turn(
    cx: ConnectionTo<Client>,
    responder: Responder<PromptResponse>,
    session_id: SessionId,
    cwd: PathBuf,
    index: u32,
    turn: Turn,
    mut cancel: watch::Receiver<bool>,
) -> Result<()> {
    if let Some(ms) = turn.delay_ms {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(ms)) => {}
            _ = wait_for_cancel(&mut cancel) => {}
        }
    }
    if is_cancelled(&cancel) {
        eprintln!("ocean-mock-agent: prompt {index} of session `{session_id}` cancelled");
        return responder.respond(PromptResponse::new(StopReason::Cancelled));
    }

    for (path, content) in &turn.writes {
        write_file(&cwd, path, content);
    }

    // One `session/update` per line, so a client's streaming path sees several
    // chunks that concatenate back into the answer. An empty answer streams none.
    for chunk in turn.text.split_inclusive('\n') {
        cx.send_notification(SessionNotification::new(
            session_id.clone(),
            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                TextContent::new(chunk),
            ))),
        ))?;
    }
    responder.respond(PromptResponse::new(StopReason::EndTurn))
}

fn is_cancelled(cancel: &watch::Receiver<bool>) -> bool {
    *cancel.borrow()
}

/// Resolves once the session has been cancelled.
async fn wait_for_cancel(cancel: &mut watch::Receiver<bool>) {
    loop {
        if is_cancelled(cancel) {
            return;
        }
        if cancel.changed().await.is_err() {
            return;
        }
    }
}

fn prompt_text(blocks: &[ContentBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn write_file(cwd: &Path, relative: &str, content: &str) {
    let path = Path::new(relative);
    if path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        eprintln!(
            "ocean-mock-agent: refusing to write `{relative}`: only paths inside the session cwd are scripted"
        );
        return;
    }
    let target = cwd.join(path);
    if let Some(parent) = target.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            eprintln!(
                "ocean-mock-agent: cannot create {}: {error}",
                parent.display()
            );
            return;
        }
    }
    if let Err(error) = std::fs::write(&target, content) {
        eprintln!(
            "ocean-mock-agent: cannot write {}: {error}",
            target.display()
        );
    }
}
