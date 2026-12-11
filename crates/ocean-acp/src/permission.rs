//! Answering `session/request_permission` for an unattended orchestrator.

use std::sync::Arc;

use agent_client_protocol::v1::schema::{
    Meta, PermissionOptionId, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome, ToolKind,
};
use ocean_core::ceiling::{classify_request, role_allows};
use ocean_core::domain::Role;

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
    /// Approve only what the role's tool ceiling allows, so a verifier can
    /// never be granted a write.
    Ceiling(Role),
}

impl std::fmt::Debug for PermissionPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AutoApprove => f.write_str("AutoApprove"),
            Self::Deny => f.write_str("Deny"),
            Self::Ask(_) => f.write_str("Ask(..)"),
            Self::Ceiling(role) => write!(f, "Ceiling({role:?})"),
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
    /// Why the policy refused, when it had a reason to give.
    pub reason: Option<String>,
    /// The programmatic tool name the agent asked with; `None` when it sent
    /// none (the field is optional in ACP v1).
    pub tool_name: Option<String>,
    /// The exact arguments the agent asked with: the tool call's `rawInput` as
    /// compact JSON, in full. `None` when the agent sent none; nothing is
    /// invented for a request that carried no input.
    pub arguments: Option<String>,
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
    let (decision, reason) = match policy {
        PermissionPolicy::AutoApprove => (PermissionDecision::Allow, None),
        PermissionPolicy::Deny => (PermissionDecision::Deny, None),
        PermissionPolicy::Ask(ask) => (ask(&view), None),
        PermissionPolicy::Ceiling(role) => {
            let hint = kind_hint(request);
            let kind = classify_request(&hint);
            if role_allows(*role, kind) {
                (PermissionDecision::Allow, None)
            } else {
                let role = format!("{role:?}").to_lowercase();
                (
                    PermissionDecision::Deny,
                    Some(format!(
                        "role ceiling: {role} may not {kind:?} (tool: {hint})"
                    )),
                )
            }
        }
    };
    let selected = match &decision {
        PermissionDecision::Allow => pick(
            &request.options,
            &[
                PermissionOptionKind::AllowOnce,
                PermissionOptionKind::AllowAlways,
            ],
        ),
        PermissionDecision::Deny => pick(
            &request.options,
            &[
                PermissionOptionKind::RejectOnce,
                PermissionOptionKind::RejectAlways,
            ],
        ),
        PermissionDecision::Select(id) => request
            .options
            .iter()
            .find(|option| option.option_id.0.as_ref() == id.as_str())
            .map(|option| option.option_id.clone()),
    };
    let outcome = match &selected {
        Some(id) => RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id.clone())),
        None => RequestPermissionOutcome::Cancelled,
    };
    let record = PermissionRecord {
        request: view,
        decision,
        selected: selected.map(|id| id.0.to_string()),
        reason,
        tool_name: request.tool_call.fields.name.clone(),
        // `Value`'s `Display` is compact JSON, so the arguments stay exact.
        arguments: request
            .tool_call
            .fields
            .raw_input
            .as_ref()
            .map(ToString::to_string),
    };
    (record, outcome)
}

/// The `_meta` key carrying a refusal's reason to the agent. ACP v1 has no
/// reason field on a permission response, so `_meta` is the only place for one.
const REASON_META_KEY: &str = "ocean.permission.reason";

/// The answer to send the agent: `outcome`, plus the policy's reason under
/// [`REASON_META_KEY`] when it refused with one.
pub(crate) fn respond(
    record: &PermissionRecord,
    outcome: RequestPermissionOutcome,
) -> RequestPermissionResponse {
    let response = RequestPermissionResponse::new(outcome);
    let Some(reason) = &record.reason else {
        return response;
    };
    let mut meta = Meta::new();
    meta.insert(REASON_META_KEY.to_string(), reason.clone().into());
    response.meta(meta)
}

/// The signal the ceiling classifies: the tool-call kind when the agent sent a
/// real one, then the tool name, then the title, then the call id. The SDK
/// defaults `kind` to `Other`, which says nothing, so a name such as
/// `fs_write` behind it must still be seen.
fn kind_hint(request: &RequestPermissionRequest) -> String {
    let fields = &request.tool_call.fields;
    fields
        .kind
        .filter(|kind| *kind != ToolKind::Other)
        .map(|kind| format!("{kind:?}"))
        .or_else(|| fields.name.clone())
        .or_else(|| fields.title.clone())
        .unwrap_or_else(|| request.tool_call.tool_call_id.0.to_string())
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
    use agent_client_protocol::__private::serde_json::json;
    use agent_client_protocol::v1::schema::{SessionId, ToolCallUpdate, ToolCallUpdateFields};
    use ocean_core::ceiling::RequestKind;

    /// `allow_once` and `reject_once`, so both answers have an option to pick.
    const BOTH: [PermissionOptionKind; 2] = [
        PermissionOptionKind::AllowOnce,
        PermissionOptionKind::RejectOnce,
    ];

    /// One hint per [`RequestKind`], so every cell of the role matrix is checked.
    const HINTS: [(&str, RequestKind); 8] = [
        ("read src/lib.rs", RequestKind::Read),
        ("write src/lib.rs", RequestKind::Write),
        ("apply_patch src/lib.rs", RequestKind::Edit),
        ("bash cargo test", RequestKind::Execute),
        ("fetch https://example.com", RequestKind::Network),
        ("task", RequestKind::Delegate),
        ("ask_user", RequestKind::AskUser),
        ("wibble", RequestKind::Other),
    ];

    fn tool_request(
        fields: ToolCallUpdateFields,
        kinds: &[PermissionOptionKind],
    ) -> RequestPermissionRequest {
        let options = kinds
            .iter()
            .enumerate()
            .map(|(index, kind)| {
                PermissionOption::new(format!("option-{index}"), format!("{kind:?}"), *kind)
            })
            .collect();
        RequestPermissionRequest::new(
            SessionId::new("session-1"),
            ToolCallUpdate::new("call-1", fields),
            options,
        )
    }

    fn request(kinds: &[PermissionOptionKind]) -> RequestPermissionRequest {
        tool_request(
            ToolCallUpdateFields::new().title("write src/lib.rs".to_string()),
            kinds,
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

    #[test]
    fn the_ceiling_answers_exactly_what_the_role_allows() {
        for (hint, kind) in HINTS {
            assert_eq!(classify_request(hint), kind, "{hint:?}");
            let request = tool_request(ToolCallUpdateFields::new().title(hint.to_string()), &BOTH);
            for role in [Role::Orchestrator, Role::Coder, Role::Verifier, Role::Docs] {
                let allowed = role_allows(role, kind);
                let (record, _) = decide("agent", &request, &PermissionPolicy::Ceiling(role));
                assert_eq!(
                    record.decision,
                    if allowed {
                        PermissionDecision::Allow
                    } else {
                        PermissionDecision::Deny
                    },
                    "{role:?} {kind:?}"
                );
                assert_eq!(
                    record.selected.as_deref(),
                    Some(if allowed { "option-0" } else { "option-1" }),
                    "{role:?} {kind:?}"
                );
                assert_eq!(record.reason.is_some(), !allowed, "{role:?} {kind:?}");
            }
        }
    }

    #[test]
    fn a_ceiling_denial_names_the_role_the_kind_and_the_hint() {
        let request = tool_request(
            ToolCallUpdateFields::new().name("fs_write".to_string()),
            &BOTH,
        );
        let (record, outcome) = decide(
            "verifier",
            &request,
            &PermissionPolicy::Ceiling(Role::Verifier),
        );
        assert_eq!(record.decision, PermissionDecision::Deny);
        assert_eq!(record.selected.as_deref(), Some("option-1"));
        assert_eq!(
            record.reason.as_deref(),
            Some("role ceiling: verifier may not Write (tool: fs_write)")
        );
        assert_eq!(
            outcome,
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new("option-1"))
        );
    }

    #[test]
    fn the_tool_call_kind_wins_and_the_sdk_default_kind_falls_back_to_the_name() {
        let by_kind = tool_request(
            ToolCallUpdateFields::new()
                .kind(ToolKind::Read)
                .name("fs_write".to_string()),
            &BOTH,
        );
        let (record, _) = decide(
            "verifier",
            &by_kind,
            &PermissionPolicy::Ceiling(Role::Verifier),
        );
        assert_eq!(record.decision, PermissionDecision::Allow);

        let by_name = tool_request(
            ToolCallUpdateFields::new()
                .kind(ToolKind::Other)
                .name("fs_write".to_string()),
            &BOTH,
        );
        let (record, _) = decide(
            "verifier",
            &by_name,
            &PermissionPolicy::Ceiling(Role::Verifier),
        );
        assert_eq!(record.decision, PermissionDecision::Deny);
    }

    #[test]
    fn an_unclassifiable_request_is_other_and_allowed() {
        let request = tool_request(ToolCallUpdateFields::new(), &BOTH);
        assert_eq!(classify_request("call-1"), RequestKind::Other);
        let (record, _) = decide(
            "verifier",
            &request,
            &PermissionPolicy::Ceiling(Role::Verifier),
        );
        assert_eq!(record.decision, PermissionDecision::Allow);
        assert_eq!(record.selected.as_deref(), Some("option-0"));
        assert_eq!(record.reason, None);
    }

    #[test]
    fn the_other_policies_answer_as_before_and_record_no_reason() {
        let request = request(&BOTH);
        let ask = PermissionPolicy::Ask(Arc::new(|_: &PermissionRequest| PermissionDecision::Deny));
        for (policy, expected) in [
            (PermissionPolicy::AutoApprove, PermissionDecision::Allow),
            (PermissionPolicy::Deny, PermissionDecision::Deny),
            (ask, PermissionDecision::Deny),
        ] {
            let (record, _) = decide("coder", &request, &policy);
            assert_eq!(record.decision, expected);
            assert_eq!(record.reason, None);
        }
    }

    #[test]
    fn a_refusal_tells_the_agent_why_and_an_approval_carries_no_reason() {
        let request = tool_request(
            ToolCallUpdateFields::new().name("fs_write".to_string()),
            &BOTH,
        );
        let (record, outcome) = decide(
            "verifier",
            &request,
            &PermissionPolicy::Ceiling(Role::Verifier),
        );
        let response = respond(&record, outcome);
        let meta = response.meta.expect("the agent is told why");
        assert_eq!(meta[REASON_META_KEY].as_str(), record.reason.as_deref());
        assert_eq!(
            response.outcome,
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new("option-1"))
        );

        let (record, outcome) = decide("coder", &request, &PermissionPolicy::AutoApprove);
        assert!(respond(&record, outcome).meta.is_none());
    }

    #[test]
    fn a_record_keeps_the_tool_name_and_the_exact_arguments() {
        let request = tool_request(
            ToolCallUpdateFields::new()
                .title("write src/a.rs".to_string())
                .name("fs_write".to_string())
                .raw_input(json!({"path": "src/a.rs"})),
            &BOTH,
        );
        let (record, _) = decide("coder", &request, &PermissionPolicy::AutoApprove);
        assert_eq!(record.tool_name.as_deref(), Some("fs_write"));
        assert_eq!(record.arguments.as_deref(), Some(r#"{"path":"src/a.rs"}"#));
    }

    #[test]
    fn a_request_without_a_name_or_arguments_records_none() {
        let request = request(&BOTH);
        let (record, _) = decide("coder", &request, &PermissionPolicy::AutoApprove);
        assert_eq!(record.tool_name, None);
        assert_eq!(record.arguments, None);
    }
}
