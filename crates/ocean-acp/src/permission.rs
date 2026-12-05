//! Answering `session/request_permission` for an unattended orchestrator.

use std::sync::Arc;

use agent_client_protocol::v1::schema::{
    PermissionOptionId, RequestPermissionOutcome, RequestPermissionRequest,
    SelectedPermissionOutcome,
};

pub use agent_client_protocol::v1::schema::{PermissionOption, PermissionOptionKind};

/// What to do with an agent's permission request.
#[derive(Clone)]
pub enum PermissionPolicy {
    /// Project Ocean runs unattended: approve, preferring `allow_once`.
    AutoApprove,
    /// Refuse, preferring `reject_once`.
    Deny,
    /// Route the request to a callback. It runs on the connection's message
    /// loop, so it must answer without blocking or awaiting.
    Ask(Arc<dyn Fn(&PermissionRequest) -> PermissionDecision + Send + Sync>),
}

impl std::fmt::Debug for PermissionPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AutoApprove => f.write_str("AutoApprove"),
            Self::Deny => f.write_str("Deny"),
            Self::Ask(_) => f.write_str("Ask(..)"),
        }
    }
}

/// A permission request as a callback sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRequest {
    pub agent_id: String,
    pub session_id: String,
    /// The tool call's title, or its id when the agent sent no title.
    pub tool_call: String,
    /// The options the agent offered.
    pub options: Vec<PermissionOption>,
}

/// The answer to a permission request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermissionDecision {
    /// Approve with the narrowest option the agent offered.
    Allow,
    /// Refuse with the narrowest option the agent offered.
    Deny,
    /// Answer with this exact option id. An id the agent did not offer falls
    /// back to `cancelled`.
    Select(String),
}

/// One answered permission request, kept so it can be logged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRecord {
    pub request: PermissionRequest,
    pub decision: PermissionDecision,
    /// The option id sent to the agent; `None` when the outcome was `cancelled`.
    pub selected: Option<String>,
}

/// Apply `policy` to `request`: the record to keep and the outcome to answer.
pub(crate) fn decide(
    agent_id: &str,
    request: &RequestPermissionRequest,
    policy: &PermissionPolicy,
) -> (PermissionRecord, RequestPermissionOutcome) {
    let view = PermissionRequest {
        agent_id: agent_id.to_string(),
        session_id: request.session_id.0.to_string(),
        tool_call: request
            .tool_call
            .fields
            .title
            .clone()
            .unwrap_or_else(|| request.tool_call.tool_call_id.0.to_string()),
        options: request.options.clone(),
    };
    let decision = match policy {
        PermissionPolicy::AutoApprove => PermissionDecision::Allow,
        PermissionPolicy::Deny => PermissionDecision::Deny,
        PermissionPolicy::Ask(ask) => ask(&view),
    };
    let selected = match &decision {
        PermissionDecision::Allow => pick(&request.options, &[
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::AllowAlways,
        ]),
        PermissionDecision::Deny => pick(&request.options, &[
            PermissionOptionKind::RejectOnce,
            PermissionOptionKind::RejectAlways,
        ]),
        PermissionDecision::Select(id) => request
            .options
            .iter()
            .find(|option| option.option_id.0.as_ref() == id.as_str())
            .map(|option| option.option_id.clone()),
    };
    let outcome = match &selected {
        Some(id) => {
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id.clone()))
        }
        None => RequestPermissionOutcome::Cancelled,
    };
    let record = PermissionRecord {
        request: view,
        decision,
        selected: selected.map(|id| id.0.to_string()),
    };
    (record, outcome)
}

fn pick(
    options: &[PermissionOption],
    kinds: &[PermissionOptionKind],
) -> Option<PermissionOptionId> {
    kinds.iter().find_map(|kind| {
        options
            .iter()
            .find(|option| option.kind == *kind)
            .map(|option| option.option_id.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        SessionId, ToolCallUpdate, ToolCallUpdateFields,
    };

    fn request(kinds: &[PermissionOptionKind]) -> RequestPermissionRequest {
        let options = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| {
                PermissionOption::new(format!("option-{index}"), format!("{kind:?}"), *kind)
            })
            .collect();
        RequestPermissionRequest::new(
            SessionId::new("session-1"),
            ToolCallUpdate::new(
                "call-1",
                ToolCallUpdateFields::new().title("write src/lib.rs".to_string()),
            ),
            options,
        )
    }

    #[test]
    fn unattended_runs_approve_with_the_narrowest_option() {
        let request = request(&[
            PermissionOptionKind::AllowAlways,
            PermissionOptionKind::AllowOnce,
        ]);
        let (record, outcome) = decide("coder", &request, &PermissionPolicy::AutoApprove);
        assert_eq!(record.selected.as_deref(), Some("option-1"));
        assert_eq!(record.request.tool_call, "write src/lib.rs");
        assert_eq!(
            outcome,
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new("option-1"))
        );
    }

    #[test]
    fn denying_picks_a_reject_option_and_records_it() {
        let request = request(&[
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::RejectOnce,
        ]);
        let (record, _) = decide("coder", &request, &PermissionPolicy::Deny);
        assert_eq!(record.decision, PermissionDecision::Deny);
        assert_eq!(record.selected.as_deref(), Some("option-1"));
    }

    #[test]
    fn a_callback_selects_by_id_and_an_unknown_id_cancels() {
        let request = request(&[PermissionOptionKind::AllowOnce]);
        let policy = PermissionPolicy::Ask(Arc::new(|request: &PermissionRequest| {
            PermissionDecision::Select(request.options[0].option_id.0.to_string())
        }));
        let (record, outcome) = decide("coder", &request, &policy);
        assert_eq!(record.selected.as_deref(), Some("option-0"));
        assert!(matches!(outcome, RequestPermissionOutcome::Selected(_)));

        let policy = PermissionPolicy::Ask(Arc::new(|_: &PermissionRequest| {
            PermissionDecision::Select("nope".to_string())
        }));
        let (record, outcome) = decide("coder", &request, &policy);
        assert_eq!(record.selected, None);
        assert_eq!(outcome, RequestPermissionOutcome::Cancelled);
    }

    #[test]
    fn an_agent_offering_no_matching_option_is_cancelled() {
        let request = request(&[PermissionOptionKind::RejectAlways]);
        let (record, outcome) = decide("coder", &request, &PermissionPolicy::AutoApprove);
        assert_eq!(record.selected, None);
        assert_eq!(outcome, RequestPermissionOutcome::Cancelled);
    }
}
