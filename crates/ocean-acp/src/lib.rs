//! ACP (Agent Client Protocol) client for Project Ocean.
//!
//! [`spawn`] launches an agent as a child process, completes the `initialize`
//! handshake and hands back an [`AgentConnection`]. From there the orchestrator
//! opens an [`AgentSession`] per project directory, sends prompts, watches the
//! agent's output as it streams and cancels or shuts the agent down. Every
//! failure surfaces as an [`AcpError`] instead of a hang or a panic.

mod client;
mod error;
mod permission;

pub use client::{
    spawn, AgentConnection, AgentSession, ClientOptions, PromptOutcome, SessionUpdate, StopReason,
};
pub use error::{is_transient_error, AcpError};
pub use permission::{
    PermissionDecision, PermissionOption, PermissionOptionKind, PermissionPolicy, PermissionRecord,
    PermissionRequest,
};
