//! The role tool ceiling: which kinds of permission request each role may make.
//!
//! Adapted from `MiniMax-AI/minimax-code` (MIT),
//! `packages/agent-tools/src/desktop/canonical-tool-policy.ts`: the second,
//! role-shaped cut over an already capability-filtered tool list. It is a pure
//! function so the ACP permission policy and the orchestrator cannot drift on
//! what a verifier is allowed to do.

use serde::{Deserialize, Serialize};

use crate::domain::Role;

/// What a permission request is asking for.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    Read,
    Write,
    Edit,
    Execute,
    Network,
    /// Starting or appending to another task.
    Delegate,
    AskUser,
    /// Nothing the host could classify; the ceiling leaves it to the caller.
    Other,
}

/// Best-effort classification of a free-form kind, label or tool title.
///
/// Substring matching in a fixed order, because a hint such as
/// `write src/lib.rs` names the verb somewhere inside a sentence. Delegation
/// and user questions are checked first, then mutations, then execution,
/// network and reads; an unknown hint is [`RequestKind::Other`].
pub fn classify_request(kind_hint: &str) -> RequestKind {
    let hint = kind_hint.trim().to_lowercase();
    const RULES: [(&[&str], RequestKind); 7] = [
        (
            &[
                "delegate",
                "subagent",
                "sub_agent",
                "task",
                "spawn",
                "dispatch",
            ],
            RequestKind::Delegate,
        ),
        (
            &[
                "ask_user",
                "askuser",
                "ask user",
                "question",
                "user_input",
                "confirm",
            ],
            RequestKind::AskUser,
        ),
        (
            &["edit", "patch", "replace", "rename", "move"],
            RequestKind::Edit,
        ),
        (
            &[
                "write", "create", "delete", "remove", "mkdir", "append", "save", "upload",
            ],
            RequestKind::Write,
        ),
        (
            &[
                "execute", "exec", "bash", "shell", "terminal", "command", "run",
            ],
            RequestKind::Execute,
        ),
        (
            &["network", "http", "fetch", "web", "url", "download"],
            RequestKind::Network,
        ),
        (
            &[
                "read", "list", "search", "grep", "glob", "view", "inspect", "open",
            ],
            RequestKind::Read,
        ),
    ];
    RULES
        .into_iter()
        .find_map(|(keywords, kind)| {
            keywords
                .iter()
                .any(|keyword| hint.contains(keyword))
                .then_some(kind)
        })
        .unwrap_or(RequestKind::Other)
}

/// `true` when `role` may make a request of `kind`.
///
/// A verifier never writes, edits, delegates or asks the user; sub-agents
/// (coder, docs) may do anything but delegate, because a child must not create
/// tasks of its own; the orchestrator is unlimited.
pub fn role_allows(role: Role, kind: RequestKind) -> bool {
    match role {
        Role::Orchestrator => true,
        Role::Coder | Role::Docs => kind != RequestKind::Delegate,
        Role::Verifier => !matches!(
            kind,
            RequestKind::Write | RequestKind::Edit | RequestKind::Delegate | RequestKind::AskUser
        ),
    }
}

/// `true` for the mutation kinds the verifier ceiling exists to refuse.
pub fn is_write_kind(kind: RequestKind) -> bool {
    matches!(kind, RequestKind::Write | RequestKind::Edit)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KINDS: [RequestKind; 8] = [
        RequestKind::Read,
        RequestKind::Write,
        RequestKind::Edit,
        RequestKind::Execute,
        RequestKind::Network,
        RequestKind::Delegate,
        RequestKind::AskUser,
        RequestKind::Other,
    ];

    #[test]
    fn the_verifier_ceiling_refuses_every_mutation_and_delegation() {
        for kind in ALL_KINDS {
            let expected = !matches!(
                kind,
                RequestKind::Write
                    | RequestKind::Edit
                    | RequestKind::Delegate
                    | RequestKind::AskUser
            );
            assert_eq!(role_allows(Role::Verifier, kind), expected, "{kind:?}");
        }
        for kind in [RequestKind::Write, RequestKind::Edit] {
            assert!(is_write_kind(kind), "{kind:?}");
            assert!(!role_allows(Role::Verifier, kind), "{kind:?}");
        }
        for kind in [
            RequestKind::Read,
            RequestKind::Execute,
            RequestKind::Network,
            RequestKind::Other,
        ] {
            assert!(!is_write_kind(kind), "{kind:?}");
            assert!(role_allows(Role::Verifier, kind), "{kind:?}");
        }
    }

    #[test]
    fn sub_agents_may_do_anything_but_delegate() {
        for role in [Role::Coder, Role::Docs] {
            for kind in ALL_KINDS {
                assert_eq!(
                    role_allows(role, kind),
                    kind != RequestKind::Delegate,
                    "{role:?} {kind:?}"
                );
            }
        }
    }

    #[test]
    fn the_orchestrator_is_unlimited() {
        for kind in ALL_KINDS {
            assert!(role_allows(Role::Orchestrator, kind), "{kind:?}");
        }
    }

    #[test]
    fn free_form_hints_map_to_kinds() {
        for (hint, expected) in [
            ("read src/lib.rs", RequestKind::Read),
            ("fs/read_text_file", RequestKind::Read),
            ("grep -n TODO", RequestKind::Read),
            ("write src/lib.rs", RequestKind::Write),
            ("create directory src/new", RequestKind::Write),
            ("edit src/lib.rs", RequestKind::Edit),
            ("apply_patch", RequestKind::Edit),
            ("bash: cargo test", RequestKind::Execute),
            ("run_command", RequestKind::Execute),
            ("fetch https://example.com", RequestKind::Network),
            ("task", RequestKind::Delegate),
            ("delegate to a worker", RequestKind::Delegate),
            ("ask_user", RequestKind::AskUser),
            ("", RequestKind::Other),
            ("allow_once", RequestKind::Other),
        ] {
            assert_eq!(classify_request(hint), expected, "{hint:?}");
        }
    }
}
