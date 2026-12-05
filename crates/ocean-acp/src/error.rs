//! Typed failures of the ACP client.

use std::time::Duration;

/// Every way driving an agent can fail. Each variant names the agent and, where
/// one applies, the JSON-RPC method and the session it happened in.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AcpError {
    /// The agent process could not be started.
    #[error("agent `{agent_id}`: cannot spawn `{command}`: {source}")]
    Spawn {
        agent_id: String,
        command: String,
        #[source]
        source: std::io::Error,
    },

    /// The agent never completed `initialize`.
    #[error("agent `{agent_id}`: `initialize` handshake failed: {reason}")]
    Handshake { agent_id: String, reason: String },

    /// The agent answered a request with a JSON-RPC error.
    #[error("agent `{agent_id}`: `{method}` failed{}: {source}", session_note(.session_id))]
    Protocol {
        agent_id: String,
        method: &'static str,
        session_id: Option<String>,
        #[source]
        source: agent_client_protocol::Error,
    },

    /// The agent process died while the connection was still in use.
    #[error("agent `{agent_id}`: process exited unexpectedly{} ({status})", session_note(.session_id))]
    AgentExited {
        agent_id: String,
        session_id: Option<String>,
        status: String,
    },

    /// The agent did not answer in time.
    #[error("agent `{agent_id}`: `{method}` timed out after {timeout:?}{}", session_note(.session_id))]
    Timeout {
        agent_id: String,
        method: &'static str,
        session_id: Option<String>,
        timeout: Duration,
    },

    /// The agent reported the request as cancelled.
    #[error("agent `{agent_id}`: `{method}` was cancelled{}", session_note(.session_id))]
    Cancelled {
        agent_id: String,
        method: &'static str,
        session_id: Option<String>,
    },

    /// The connection is gone, so nothing more can be sent over it.
    #[error("agent `{agent_id}`: connection is closed: {reason}")]
    Closed { agent_id: String, reason: String },
}

fn session_note(session_id: &Option<String>) -> String {
    match session_id {
        Some(session_id) => format!(" in session `{session_id}`"),
        None => String::new(),
    }
}
