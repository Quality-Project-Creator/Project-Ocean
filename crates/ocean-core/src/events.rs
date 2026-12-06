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
    }
}
