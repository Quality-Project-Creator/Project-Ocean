//! Observability events emitted by the orchestrator and consumed by the CLI and UI.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::TaskState;

/// Event stream entry. Serialized with an internal `type` tag so it can be
/// written to JSONL and consumed by the UI without a schema per variant.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    TaskStateChanged {
        task_id: Uuid,
        state: TaskState,
    },
    AgentOutput {
        task_id: Uuid,
        agent_id: String,
        chunk: String,
    },
    LockAcquired {
        task_id: Uuid,
        paths: Vec<PathBuf>,
    },
    LockReleased {
        task_id: Uuid,
    },
    Verification {
        task_id: Uuid,
        passed: bool,
        issues: Vec<String>,
    },
    /// A question only a person can answer, raised by a task whose report state
    /// is `waiting`. Structured fields, never inferred from agent prose.
    Attention {
        task_id: Uuid,
        question: String,
        question_for: Option<String>,
    },
    /// The structured parent report of a task that reached a terminal state.
    /// `report` is the formatted `key: value` text the orchestrator hands to a
    /// parent agent, so `ocean-core` stays free of the orchestrator's own types.
    TaskReport {
        task_id: Uuid,
        report: String,
    },
    ProjectUpdated {
        project_id: Uuid,
    },
    Error {
        task_id: Option<Uuid>,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_round_trips_through_json() {
        let task_id = Uuid::new_v4();
        let events = vec![
            Event::TaskStateChanged {
                task_id,
                state: TaskState::Running,
            },
            Event::AgentOutput {
                task_id,
                agent_id: "coder-1".to_string(),
                chunk: "line one\nline two".to_string(),
            },
            Event::LockAcquired {
                task_id,
                paths: vec![PathBuf::from("src/lib.rs"), PathBuf::from("src/parser")],
            },
            Event::LockReleased { task_id },
            Event::Verification {
                task_id,
                passed: false,
                issues: vec!["no test for empty input".to_string()],
            },
            Event::Attention {
                task_id,
                question: "写 src/a.rs 还是 src/b.rs？".to_string(),
                question_for: Some("task-42".to_string()),
            },
            Event::ProjectUpdated {
                project_id: Uuid::new_v4(),
            },
            Event::Error {
                task_id: None,
                message: "boom".to_string(),
            },
        ];

        for event in &events {
            let json = serde_json::to_string(event).unwrap();
            assert_eq!(&serde_json::from_str::<Event>(&json).unwrap(), event);
        }

        let tagged = serde_json::to_value(&events[0]).unwrap();
        assert_eq!(tagged["type"], "task_state_changed");
        assert_eq!(tagged["state"], "running");

        let attention = serde_json::to_value(&events[5]).unwrap();
        assert_eq!(attention["type"], "attention");
        assert_eq!(attention["question"], "写 src/a.rs 还是 src/b.rs？");
        assert_eq!(attention["question_for"], "task-42");

        // The pointer is optional: an absent one serializes as `null` and reads
        // back as `None`.
        let bare = Event::Attention {
            task_id,
            question: "which path?".to_string(),
            question_for: None,
        };
        let bare = serde_json::to_value(&bare).unwrap();
        assert_eq!(bare["type"], "attention");
        assert!(bare["question_for"].is_null());
        assert_eq!(
            serde_json::from_value::<Event>(bare).unwrap(),
            Event::Attention {
                task_id,
                question: "which path?".to_string(),
                question_for: None,
            }
        );
    }
}
