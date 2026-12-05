//! Spawning an agent process and driving it over ACP (JSON-RPC over stdio).

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema::{
    CancelNotification, ContentBlock, InitializeRequest, NewSessionRequest, PromptRequest,
    RequestPermissionRequest, RequestPermissionResponse, SessionId, SessionNotification,
    SessionUpdate as WireUpdate, TextContent,
};
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::{
    Agent, ByteStreams, Client, ErrorCode, is_connection_terminated,
    is_incoming_transport_closed,
};
use ocean_core::domain::AgentConfig;
use ocean_core::events::Event;
use tokio::process::{Child, Command};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use uuid::Uuid;

use crate::error::AcpError;
use crate::permission::{self, PermissionPolicy, PermissionRecord};

pub use agent_client_protocol::v1::schema::StopReason;

/// How long [`AgentConnection::shutdown`] waits for the agent to exit on its own.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);
/// How long an error path waits for the child's exit status before reporting
/// the connection as merely closed.
const EXIT_WAIT: Duration = Duration::from_secs(1);

/// Knobs for one agent connection.
#[derive(Clone, Debug)]
pub struct ClientOptions {
    /// Bound for `initialize` and `session/new`.
    pub initialize_timeout: Duration,
    /// Bound for one `session/prompt` turn.
    pub prompt_timeout: Duration,
    /// How `session/request_permission` is answered.
    pub permission_policy: PermissionPolicy,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            initialize_timeout: Duration::from_secs(10),
            prompt_timeout: Duration::from_secs(600),
            permission_policy: PermissionPolicy::AutoApprove,
        }
    }
}

/// One streamed piece of agent output, delivered as it arrives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionUpdate {
    pub agent_id: String,
    pub session_id: String,
    pub text: String,
}

impl SessionUpdate {
    /// Forward this chunk as the `ocean_core` event the CLI and UI consume.
    pub fn to_event(&self, task_id: Uuid) -> Event {
        Event::AgentOutput {
            task_id,
            agent_id: self.agent_id.clone(),
            chunk: self.text.clone(),
        }
    }
}

/// What one prompt turn produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptOutcome {
    /// The assistant text of this turn, concatenated from the streamed chunks.
    pub text: String,
    pub stop_reason: StopReason,
}

/// Start `config` in `cwd`, complete the `initialize` handshake and return a
/// handle to the live connection.
///
/// The child's stderr is inherited so agent diagnostics reach Ocean's stderr.
pub async fn spawn(
    config: &AgentConfig,
    cwd: &Path,
    options: ClientOptions,
) -> Result<AgentConnection, AcpError> {
    let mut command = Command::new(&config.command);
    command
        .args(&config.args)
        .envs(&config.env)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|source| AcpError::Spawn {
        agent_id: config.id.clone(),
        command: config.command.clone(),
        source,
    })?;
    let stdin = child.stdin.take().expect("stdin was piped");
    let stdout = child.stdout.take().expect("stdout was piped");
    let transport = ByteStreams::new(stdin.compat_write(), stdout.compat());

    let (kill, kill_rx) = mpsc::unbounded_channel();
    let (exit_tx, exit) = watch::channel(None);
    tokio::spawn(watch_child(child, kill_rx, exit_tx));

    let signals = Arc::new(Signals::default());
    let (status_tx, status) = watch::channel(ConnectionStatus::Running);
    let router = Arc::new(Router {
        agent_id: config.id.clone(),
        options: options.clone(),
        sessions: Mutex::new(HashMap::new()),
        permissions: Mutex::new(Vec::new()),
        exit,
    });
    let shared = Arc::new(Shared {
        router: router.clone(),
        status,
        kill,
        signals: signals.clone(),
    });

    let (ready_tx, ready_rx) = oneshot::channel();
    let handler_router = router.clone();
    let main_router = router.clone();
    let main_signals = signals.clone();
    tokio::spawn(async move {
        let result = Client
            .v1()
            .on_receive_notification(
                async move |notification: SessionNotification, _cx| {
                    handler_router.on_update(notification);
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                {
                    let router = router.clone();
                    async move |request: RequestPermissionRequest, responder, _cx| {
                        responder.respond(router.answer_permission(&request))
                    }
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(transport, async move |cx: ConnectionTo<Agent>| {
                // The agent rejects every request before `initialize` answers,
                // so the handshake is awaited before the handle is handed out.
                let outcome = match cx
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await
                {
                    Ok(_) => Ok(cx.clone()),
                    Err(error) => Err(main_router.classify("initialize", None, error).await),
                };
                let ready = outcome.is_ok();
                if ready_tx.send(outcome).is_err() || !ready {
                    return Ok(());
                }
                // Serve until asked to stop or until the agent's stdout closes.
                tokio::select! {
                    _ = main_signals.shutdown.notified() => {}
                    _ = cx.incoming_closed() => {}
                }
                Ok(())
            })
            .await;
        let _ = status_tx.send(ConnectionStatus::Ended {
            error: result.err().map(|error| error.message),
            exit: router.exit_status(EXIT_WAIT).await,
            expected: signals.stopping.load(Ordering::SeqCst),
        });
    });

    let ready = tokio::time::timeout(options.initialize_timeout, ready_rx).await;
    let outcome = match ready {
        Err(_) => Err(AcpError::Timeout {
            agent_id: config.id.clone(),
            method: "initialize",
            session_id: None,
            timeout: options.initialize_timeout,
        }),
        Ok(Ok(outcome)) => outcome,
        Ok(Err(_)) => Err(AcpError::Handshake {
            agent_id: config.id.clone(),
            reason: "the connection ended before `initialize` completed".to_string(),
        }),
    };
    match outcome {
        Ok(cx) => Ok(AgentConnection { shared, cx }),
        Err(error) => {
            // Nobody will hold the connection: stop serving and reap the child.
            shared.signals.shutdown.notify_one();
            let _ = shared.kill.send(());
            Err(error)
        }
    }
}

/// A live connection to one agent process.
#[derive(Clone)]
pub struct AgentConnection {
    shared: Arc<Shared>,
    cx: ConnectionTo<Agent>,
}

impl std::fmt::Debug for AgentConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentConnection")
            .field("agent_id", &self.agent_id())
            .finish_non_exhaustive()
    }
}

impl AgentConnection {
    /// The `AgentConfig::id` this connection was spawned from.
    pub fn agent_id(&self) -> &str {
        &self.shared.router.agent_id
    }

    /// Open a session in `cwd`, which ACP requires to be absolute.
    pub async fn new_session(&self, cwd: &Path) -> Result<AgentSession, AcpError> {
        if self.shared.is_ended() {
            return Err(self.shared.closed());
        }
        let router = &self.shared.router;
        let request = NewSessionRequest::new(cwd);
        let response = tokio::time::timeout(
            router.options.initialize_timeout,
            self.cx.send_request(request).block_task(),
        )
        .await;
        let response = match response {
            Err(_) => {
                return Err(AcpError::Timeout {
                    agent_id: router.agent_id.clone(),
                    method: "session/new",
                    session_id: None,
                    timeout: router.options.initialize_timeout,
                });
            }
            Ok(Err(error)) => return Err(router.classify("session/new", None, error).await),
            Ok(Ok(response)) => response,
        };
        let session_id = response.session_id;
        let state = Arc::new(SessionState::default());
        router
            .sessions
            .lock()
            .expect("session registry mutex")
            .insert(session_id.0.to_string(), state.clone());
        Ok(AgentSession {
            shared: self.shared.clone(),
            cx: self.cx.clone(),
            session_id,
            state,
        })
    }

    /// Stop serving, close the child's stdin and make sure the process is gone.
    pub async fn shutdown(&self) {
        self.shared.signals.stopping.store(true, Ordering::SeqCst);
        self.shared.signals.shutdown.notify_one();
        let _ = tokio::time::timeout(SHUTDOWN_GRACE, self.closed()).await;
        let _ = self.shared.kill.send(());
        let _ = self.shared.router.exit_status(SHUTDOWN_GRACE).await;
    }

    /// Kill the agent process now. In-flight requests fail with
    /// [`AcpError::AgentExited`].
    pub fn kill(&self) {
        let _ = self.shared.kill.send(());
    }

    /// Resolves once the connection has ended: `None` when it ended cleanly,
    /// `Some` with the failure that ended it.
    pub async fn closed(&self) -> Option<AcpError> {
        let mut status = self.shared.status.clone();
        loop {
            let current = status.borrow().clone();
            if matches!(current, ConnectionStatus::Ended { .. }) {
                return ended_error(&self.shared.router.agent_id, &current);
            }
            if status.changed().await.is_err() {
                return None;
            }
        }
    }

    /// The failure that already ended the connection, if any.
    pub fn failure(&self) -> Option<AcpError> {
        ended_error(&self.shared.router.agent_id, &self.shared.status.borrow())
    }

    /// Every permission request answered so far, in order.
    pub fn permission_decisions(&self) -> Vec<PermissionRecord> {
        self.shared
            .router
            .permissions
            .lock()
            .expect("permission log mutex")
            .clone()
    }
}

/// One session of an agent connection.
#[derive(Clone)]
pub struct AgentSession {
    shared: Arc<Shared>,
    cx: ConnectionTo<Agent>,
    session_id: SessionId,
    state: Arc<SessionState>,
}

impl std::fmt::Debug for AgentSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentSession")
            .field("agent_id", &self.shared.router.agent_id)
            .field("session_id", &self.session_id())
            .finish_non_exhaustive()
    }
}

impl AgentSession {
    /// The agent's id for this session.
    pub fn session_id(&self) -> &str {
        &self.session_id.0
    }

    /// Stream the agent's output chunks as they arrive. Only chunks sent after
    /// this call are delivered.
    pub fn subscribe(&self) -> mpsc::UnboundedReceiver<SessionUpdate> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.state
            .subscribers
            .lock()
            .expect("subscriber mutex")
            .push(tx);
        rx
    }

    /// Send one prompt turn and wait for the agent to stop.
    pub async fn prompt(&self, text: &str) -> Result<PromptOutcome, AcpError> {
        if self.shared.is_ended() {
            return Err(self.shared.closed());
        }
        let router = &self.shared.router;
        let session_id = self.session_id();
        // Chunks are appended in arrival order and the agent's response is
        // dispatched after every notification of the turn, so everything from
        // `start` onwards belongs to this turn.
        let start = self.state.chunk_count();
        let request = PromptRequest::new(
            self.session_id.clone(),
            vec![ContentBlock::Text(TextContent::new(text))],
        );
        let response = tokio::time::timeout(
            router.options.prompt_timeout,
            self.cx.send_request(request).block_task(),
        )
        .await;
        match response {
            Err(_) => Err(AcpError::Timeout {
                agent_id: router.agent_id.clone(),
                method: "session/prompt",
                session_id: Some(session_id.to_string()),
                timeout: router.options.prompt_timeout,
            }),
            Ok(Err(error)) => {
                Err(router
                    .classify("session/prompt", Some(session_id), error)
                    .await)
            }
            Ok(Ok(response)) => Ok(PromptOutcome {
                text: self.state.text_since(start),
                stop_reason: response.stop_reason,
            }),
        }
    }

    /// Ask the agent to stop the turn that is in flight.
    pub async fn cancel(&self) -> Result<(), AcpError> {
        if self.shared.is_ended() {
            return Err(self.shared.closed());
        }
        let notification = CancelNotification::new(self.session_id.clone());
        self.cx
            .send_notification(notification)
            .map_err(|error| AcpError::Protocol {
                agent_id: self.shared.router.agent_id.clone(),
                method: "session/cancel",
                session_id: Some(self.session_id().to_string()),
                source: error,
            })
    }
}

#[derive(Default)]
struct Signals {
    shutdown: Notify,
    /// Set by a graceful [`AgentConnection::shutdown`], so an expected exit is
    /// not reported as a failure.
    stopping: AtomicBool,
}

/// What the handles share; dropping the last one kills the child.
struct Shared {
    router: Arc<Router>,
    status: watch::Receiver<ConnectionStatus>,
    kill: mpsc::UnboundedSender<()>,
    signals: Arc<Signals>,
}

impl Shared {
    fn is_ended(&self) -> bool {
        matches!(*self.status.borrow(), ConnectionStatus::Ended { .. })
    }

    fn closed(&self) -> AcpError {
        ended_error(&self.router.agent_id, &self.status.borrow())
            .unwrap_or_else(|| AcpError::Closed {
                agent_id: self.router.agent_id.clone(),
                reason: "the connection is no longer running".to_string(),
            })
    }
}

/// The part of the state the SDK's message handlers need.
struct Router {
    agent_id: String,
    options: ClientOptions,
    sessions: Mutex<HashMap<String, Arc<SessionState>>>,
    permissions: Mutex<Vec<PermissionRecord>>,
    exit: watch::Receiver<Option<String>>,
}

impl Router {
    fn on_update(&self, notification: SessionNotification) {
        // ponytail: only agent message text is forwarded; thoughts, tool calls
        // and plans are dropped. Add the variants here when the UI needs them.
        let WireUpdate::AgentMessageChunk(chunk) = notification.update else {
            return;
        };
        let ContentBlock::Text(text) = chunk.content else {
            return;
        };
        let Some(state) = self.session(&notification.session_id) else {
            return;
        };
        state.push(SessionUpdate {
            agent_id: self.agent_id.clone(),
            session_id: notification.session_id.0.to_string(),
            text: text.text,
        });
    }

    fn session(&self, session_id: &SessionId) -> Option<Arc<SessionState>> {
        self.sessions
            .lock()
            .expect("session registry mutex")
            .get(session_id.0.as_ref())
            .cloned()
    }

    fn answer_permission(&self, request: &RequestPermissionRequest) -> RequestPermissionResponse {
        let (record, outcome) =
            permission::decide(&self.agent_id, request, &self.options.permission_policy);
        self.permissions
            .lock()
            .expect("permission log mutex")
            .push(record);
        RequestPermissionResponse::new(outcome)
    }

    /// Turn an SDK error into the typed error the orchestrator sees.
    async fn classify(
        &self,
        method: &'static str,
        session_id: Option<&str>,
        error: agent_client_protocol::Error,
    ) -> AcpError {
        let session_id = session_id.map(str::to_string);
        if error.code == ErrorCode::REQUEST_CANCELLED {
            return AcpError::Cancelled {
                agent_id: self.agent_id.clone(),
                method,
                session_id,
            };
        }
        if is_incoming_transport_closed(&error) || is_connection_terminated(&error) {
            // The agent stopped talking: an exit status is what makes this a
            // dead process rather than a closed connection.
            return match self.exit_status(EXIT_WAIT).await {
                Some(status) => AcpError::AgentExited {
                    agent_id: self.agent_id.clone(),
                    session_id,
                    status,
                },
                None => AcpError::Closed {
                    agent_id: self.agent_id.clone(),
                    reason: error.message,
                },
            };
        }
        AcpError::Protocol {
            agent_id: self.agent_id.clone(),
            method,
            session_id,
            source: error,
        }
    }

    /// The child's exit status once it is known, or `None` after `within`.
    async fn exit_status(&self, within: Duration) -> Option<String> {
        let mut exit = self.exit.clone();
        let wait = async move {
            loop {
                let current = exit.borrow().clone();
                if current.is_some() {
                    return current;
                }
                if exit.changed().await.is_err() {
                    return None;
                }
            }
        };
        tokio::time::timeout(within, wait).await.ok().flatten()
    }
}

#[derive(Default)]
struct SessionState {
    /// Every agent message chunk of the session, in arrival order.
    chunks: Mutex<Vec<String>>,
    subscribers: Mutex<Vec<mpsc::UnboundedSender<SessionUpdate>>>,
}

impl SessionState {
    fn push(&self, update: SessionUpdate) {
        self.chunks
            .lock()
            .expect("chunk log mutex")
            .push(update.text.clone());
        self.subscribers
            .lock()
            .expect("subscriber mutex")
            .retain(|subscriber| subscriber.send(update.clone()).is_ok());
    }

    fn chunk_count(&self) -> usize {
        self.chunks.lock().expect("chunk log mutex").len()
    }

    fn text_since(&self, start: usize) -> String {
        self.chunks.lock().expect("chunk log mutex")[start..].concat()
    }
}

#[derive(Clone, Debug)]
enum ConnectionStatus {
    Running,
    Ended {
        error: Option<String>,
        exit: Option<String>,
        expected: bool,
    },
}

fn ended_error(agent_id: &str, status: &ConnectionStatus) -> Option<AcpError> {
    let ConnectionStatus::Ended {
        error,
        exit,
        expected,
    } = status
    else {
        return None;
    };
    if *expected {
        return None;
    }
    if let Some(status) = exit {
        return Some(AcpError::AgentExited {
            agent_id: agent_id.to_string(),
            session_id: None,
            status: status.clone(),
        });
    }
    error.as_ref().map(|reason| AcpError::Closed {
        agent_id: agent_id.to_string(),
        reason: reason.clone(),
    })
}

/// Reap the child and report how it exited. A kill request — including the one
/// dropping the last handle implies — terminates it.
async fn watch_child(
    mut child: Child,
    mut kill: mpsc::UnboundedReceiver<()>,
    exit: watch::Sender<Option<String>>,
) {
    // `Child::wait` borrows the child, so a kill request is served in a second
    // phase once the wait future is gone.
    let mut reaped = None;
    {
        let wait = child.wait();
        tokio::pin!(wait);
        tokio::select! {
            result = &mut wait => reaped = Some(result),
            _ = kill.recv() => {}
        }
    }
    let status = match reaped {
        Some(result) => result,
        None => {
            let _ = child.kill().await;
            child.wait().await
        }
    };
    let _ = exit.send(Some(match status {
        Ok(status) => status.to_string(),
        Err(error) => format!("exit status unavailable: {error}"),
    }));
}
