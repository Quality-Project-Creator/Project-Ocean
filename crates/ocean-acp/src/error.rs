//! Typed failures of the ACP client.

use std::time::Duration;

use agent_client_protocol::ErrorCode;

/// Substrings that mark a failure as transient: a connection reset or a refused
/// connection, a timeout, HTTP 408/429/5xx, and a provider that is rate
/// limiting, overloaded or temporarily unavailable. Matched case-insensitively
/// against the context an error carries.
// ponytail: plain substring matching, so a bare number such as `500` inside an
// unrelated id or token count reads as transient. Upgrade path: classify on
// structured provider metadata once agents send it.
const TRANSIENT_MARKERS: [&str; 13] = [
    "408",
    "429",
    "500",
    "502",
    "503",
    "504",
    "reset",
    "refused",
    "timed out",
    "timeout",
    "temporarily",
    "rate limit",
    "overloaded",
];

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

impl AcpError {
    /// Whether the failure is transient infrastructure trouble, which the
    /// orchestrator may retry with backoff.
    ///
    /// A [`Spawn`](Self::Spawn) never is: a launch that failed must not be
    /// retried automatically. A [`Cancelled`](Self::Cancelled) never is, and a
    /// [`Timeout`](Self::Timeout) always is. The remaining variants are
    /// classified by the context they carry: any of [`TRANSIENT_MARKERS`] in
    /// it, or a JSON-RPC internal error for [`Protocol`](Self::Protocol).
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Spawn { .. } | Self::Cancelled { .. } => false,
            Self::Timeout { .. } => true,
            Self::Handshake { reason, .. } | Self::Closed { reason, .. } => looks_transient(reason),
            Self::AgentExited { status, .. } => looks_transient(status),
            Self::Protocol { source, .. } => {
                source.code == ErrorCode::INTERNAL_ERROR || looks_transient(&source.to_string())
            }
        }
    }

    /// A stable identifier for this kind of failure, so the orchestrator can
    /// count "the same kind of problem three times in a row" without parsing
    /// messages.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Spawn { .. } => "spawn",
            Self::Handshake { .. } => "handshake",
            Self::Protocol { .. } => "protocol",
            Self::AgentExited { .. } => "agent_exited",
            Self::Timeout { .. } => "timeout",
            Self::Cancelled { .. } => "cancelled",
            Self::Closed { .. } => "closed",
        }
    }
}

/// [`AcpError::is_transient`] as a free function, for callers that hold the
/// error behind an `anyhow::Error` downcast.
pub fn is_transient_error(error: &AcpError) -> bool {
    error.is_transient()
}

fn looks_transient(text: &str) -> bool {
    let text = text.to_lowercase();
    TRANSIENT_MARKERS.iter().any(|marker| text.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::Error;

    fn spawn() -> AcpError {
        AcpError::Spawn {
            agent_id: "a".to_string(),
            command: "agent".to_string(),
            source: std::io::Error::new(
                std::io::ErrorKind::ConnectionRefused,
                "connection refused",
            ),
        }
    }

    fn handshake(reason: &str) -> AcpError {
        AcpError::Handshake {
            agent_id: "a".to_string(),
            reason: reason.to_string(),
        }
    }

    fn protocol(code: ErrorCode, message: &str) -> AcpError {
        AcpError::Protocol {
            agent_id: "a".to_string(),
            method: "session/prompt",
            session_id: None,
            source: Error::new(code, message),
        }
    }

    fn exited(status: &str) -> AcpError {
        AcpError::AgentExited {
            agent_id: "a".to_string(),
            session_id: None,
            status: status.to_string(),
        }
    }

    fn timeout() -> AcpError {
        AcpError::Timeout {
            agent_id: "a".to_string(),
            method: "session/prompt",
            session_id: None,
            timeout: Duration::from_secs(1),
        }
    }

    fn cancelled() -> AcpError {
        AcpError::Cancelled {
            agent_id: "a".to_string(),
            method: "session/prompt",
            session_id: None,
        }
    }

    fn closed(reason: &str) -> AcpError {
        AcpError::Closed {
            agent_id: "a".to_string(),
            reason: reason.to_string(),
        }
    }

    #[test]
    fn every_variant_reports_its_kind() {
        for (error, kind) in [
            (spawn(), "spawn"),
            (
                handshake("the connection ended before `initialize` completed"),
                "handshake",
            ),
            (
                protocol(ErrorCode::INVALID_PARAMS, "missing sessionId"),
                "protocol",
            ),
            (exited("exit status: 1"), "agent_exited"),
            (timeout(), "timeout"),
            (cancelled(), "cancelled"),
            (closed("the connection is no longer running"), "closed"),
        ] {
            assert_eq!(error.kind(), kind, "{error}");
        }
    }

    #[test]
    fn a_failed_launch_and_a_cancellation_are_never_transient() {
        // The spawn error's own context says `connection refused` and is still
        // not transient: a launch that failed must not be retried.
        assert!(!spawn().is_transient());
        assert!(!cancelled().is_transient());
        assert!(timeout().is_transient());
    }

    #[test]
    fn a_protocol_failure_is_transient_only_when_its_context_says_so() {
        assert!(protocol(ErrorCode::INVALID_PARAMS, "upstream returned HTTP 429").is_transient());
        assert!(protocol(ErrorCode::INTERNAL_ERROR, "the model call failed").is_transient());
        assert!(!protocol(ErrorCode::INVALID_PARAMS, "missing sessionId").is_transient());
        assert!(!protocol(ErrorCode::METHOD_NOT_FOUND, "no such tool").is_transient());
    }

    #[test]
    fn handshake_exit_and_closed_failures_are_transient_only_when_their_context_says_so() {
        assert!(handshake("the connection was reset").is_transient());
        assert!(!handshake("the connection ended before `initialize` completed").is_transient());
        assert!(exited("connection refused").is_transient());
        assert!(!exited("exit status: 1").is_transient());
        assert!(closed("the request timed out").is_transient());
        assert!(!closed("the connection is no longer running").is_transient());
    }

    #[test]
    fn the_matching_is_case_insensitive_and_covers_every_marker() {
        for marker in TRANSIENT_MARKERS {
            assert!(looks_transient(marker), "{marker}");
            assert!(looks_transient(&marker.to_uppercase()), "{marker}");
        }
        assert!(closed("Service Temporarily Unavailable: RATE LIMIT").is_transient());
        assert!(protocol(ErrorCode::INVALID_PARAMS, "Connection RESET by peer").is_transient());
    }

    #[test]
    fn the_free_function_agrees_with_the_method() {
        for error in [spawn(), timeout(), closed("overloaded"), closed("done")] {
            assert_eq!(is_transient_error(&error), error.is_transient(), "{error}");
        }
    }
}
