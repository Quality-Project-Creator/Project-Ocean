//! Domain model: projects, agents, tasks and the results they produce.

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::verdict::{ParsedVerdict, Verdict, SCHEMA_ERROR_ISSUE};

/// Role an agent plays when working on a task.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Orchestrator,
    Coder,
    Verifier,
    Docs,
}

/// Lifecycle of a task inside the orchestrator.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    #[default]
    Pending,
    Queued,
    Running,
    AwaitingCompletion,
    /// A sub-agent asked a question only a person can answer; the task waits in
    /// the Attention queue and resumes once the answer arrives.
    AwaitingHuman,
    Verifying,
    Completed,
    Failed,
    Cancelled,
}

impl TaskState {
    /// `true` once the task will never be scheduled again.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskState::Completed | TaskState::Failed | TaskState::Cancelled
        )
    }
}

/// A question a sub-agent asked that only a person can answer.
///
/// Adapted from `deepseek-ai/dsh-superagent-prototype` (MIT), `docs/001-domain.md`:
/// the question is a structured field of the sub-agent's report, never something
/// read out of its prose.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Attention {
    pub task_id: Uuid,
    pub question: String,
    /// Free-form pointer to what triggered the question: a task id, an event id
    /// or a path.
    pub question_for: Option<String>,
}

/// A unit of work dispatched to a sub-agent.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Task {
    pub id: Uuid,
    pub title: String,
    pub prompt: String,
    pub role: Role,
    pub batch: u32,
    pub depends_on: Vec<Uuid>,
    pub write_paths: Vec<PathBuf>,
    pub state: TaskState,
    pub attempts: u32,
    pub max_attempts: u32,
    pub session_id: Option<String>,
    pub result: Option<TaskResult>,
    pub verification: Option<VerificationResult>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl Task {
    /// New pending task in batch 1 with the default retry budget; the planner
    /// overwrites `batch`, `depends_on` and `write_paths` as needed.
    pub fn new(title: impl Into<String>, prompt: impl Into<String>, role: Role) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            title: title.into(),
            prompt: prompt.into(),
            role,
            batch: 1,
            depends_on: Vec::new(),
            write_paths: Vec::new(),
            state: TaskState::default(),
            attempts: 0,
            max_attempts: 3,
            session_id: None,
            result: None,
            verification: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Move the task to `state` and refresh `updated_at`.
    pub fn set_state(&mut self, state: TaskState) {
        self.state = state;
        self.updated_at = Utc::now();
    }
}

/// What a sub-agent reported when its session ended.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct TaskResult {
    pub summary: String,
    pub reported_complete: bool,
    pub probes: u32,
}

/// Verdict of the verifier agent auditing a finished task.
///
/// `passed`, `issues` and `raw` stay for the CLI, the UI and `.ocean/tasks.json`
/// readers written before the `VERDICT:` grammar; [`VerificationResult::new`]
/// derives the first two from `verdict` and `gaps`. `verdict` and `gaps`
/// default when missing, so a tasks file written by an older run still loads —
/// as a `schema_error`, which is exactly what an unreadable verdict is.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct VerificationResult {
    pub passed: bool,
    pub issues: Vec<String>,
    pub raw: String,
    #[serde(default)]
    pub verdict: Verdict,
    #[serde(default)]
    pub gaps: Vec<String>,
}

impl VerificationResult {
    /// Build a result from the grammar outcome: `passed` is true only for a
    /// `VERDICT: PASS`, and `issues` mirrors `gaps` so legacy readers still see
    /// what the verifier asked for. A schema error adds an issue saying so.
    pub fn new(verdict: Verdict, gaps: Vec<String>, raw: String) -> Self {
        let mut issues = gaps.clone();
        if verdict == Verdict::SchemaError {
            issues.insert(0, SCHEMA_ERROR_ISSUE.to_string());
        }
        Self {
            passed: verdict == Verdict::Pass,
            issues,
            raw,
            verdict,
            gaps,
        }
    }

    /// Build a result from a parsed verifier reply.
    pub fn from_parsed(parsed: ParsedVerdict) -> Self {
        Self::new(parsed.verdict, parsed.gaps, parsed.raw)
    }
}

/// How to launch one ACP agent: command, arguments and environment.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AgentConfig {
    pub id: String,
    pub name: String,
    pub description: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: Option<PathBuf>,
    pub builtin: bool,
}

impl AgentConfig {
    /// User-defined agent with no description, arguments or environment.
    pub fn new(id: impl Into<String>, name: impl Into<String>, command: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            command: command.into(),
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
            builtin: false,
        }
    }
}

/// A project: a root directory plus the agents configured for it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub root: PathBuf,
    pub created_at: DateTime<Utc>,
    pub agents: Vec<AgentConfig>,
}

impl Project {
    /// New project with no agents configured.
    pub fn new(name: impl Into<String>, root: impl Into<PathBuf>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            root: root.into(),
            created_at: Utc::now(),
            agents: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fully_populated_task() -> Task {
        let mut task = Task::new("add parser", "implement the parser", Role::Coder);
        task.batch = 2;
        task.depends_on = vec![Uuid::new_v4()];
        task.write_paths = vec![PathBuf::from("src/parser.rs"), PathBuf::from("src/ast")];
        task.attempts = 1;
        task.session_id = Some("session-1".to_string());
        task.result = Some(TaskResult {
            summary: "parser done".to_string(),
            reported_complete: true,
            probes: 2,
        });
        task.verification = Some(VerificationResult::new(
            Verdict::Fail,
            vec!["missing test for empty input".to_string()],
            "VERDICT: FAIL\n- missing test for empty input".to_string(),
        ));
        task.set_state(TaskState::Verifying);
        task
    }

    #[test]
    fn task_round_trips_through_json() {
        let task = fully_populated_task();
        let json = serde_json::to_string(&task).unwrap();
        assert_eq!(serde_json::from_str::<Task>(&json).unwrap(), task);
    }

    #[test]
    fn every_task_state_round_trips_in_snake_case() {
        let cases = [
            (TaskState::Pending, "pending"),
            (TaskState::Queued, "queued"),
            (TaskState::Running, "running"),
            (TaskState::AwaitingCompletion, "awaiting_completion"),
            (TaskState::AwaitingHuman, "awaiting_human"),
            (TaskState::Verifying, "verifying"),
            (TaskState::Completed, "completed"),
            (TaskState::Failed, "failed"),
            (TaskState::Cancelled, "cancelled"),
        ];
        for (state, name) in cases {
            let quoted = format!("\"{name}\"");
            assert_eq!(serde_json::to_string(&state).unwrap(), quoted);
            assert_eq!(serde_json::from_str::<TaskState>(&quoted).unwrap(), state);

            let mut task = Task::new("t", "p", Role::Coder);
            task.set_state(state);
            let json = serde_json::to_string(&task).unwrap();
            assert_eq!(serde_json::from_str::<Task>(&json).unwrap(), task);
        }
    }

    #[test]
    fn a_tasks_file_written_before_the_waiting_state_still_loads() {
        let legacy = r#"{
            "id": "6d3c1a5e-0b4f-4a2e-9a5f-1f0c2b3d4e5f",
            "title": "add parser",
            "prompt": "implement the parser",
            "role": "coder",
            "batch": 1,
            "depends_on": [],
            "write_paths": ["src/parser.rs"],
            "state": "running",
            "attempts": 0,
            "max_attempts": 3,
            "session_id": null,
            "result": null,
            "verification": null,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }"#;
        let task: Task = serde_json::from_str(legacy).unwrap();
        assert_eq!(task.state, TaskState::Running);
        assert_eq!(task.title, "add parser");
    }

    #[test]
    fn an_attention_question_round_trips_through_json() {
        let attention = Attention {
            task_id: Uuid::new_v4(),
            question: "写 src/a.rs 还是 src/b.rs？".to_string(),
            question_for: Some("task-42".to_string()),
        };
        let json = serde_json::to_string(&attention).unwrap();
        assert_eq!(serde_json::from_str::<Attention>(&json).unwrap(), attention);

        let bare = Attention {
            question_for: None,
            ..attention
        };
        let json = serde_json::to_string(&bare).unwrap();
        assert_eq!(serde_json::from_str::<Attention>(&json).unwrap(), bare);
    }

    #[test]
    fn roles_serialize_in_snake_case() {
        for (role, name) in [
            (Role::Orchestrator, "orchestrator"),
            (Role::Coder, "coder"),
            (Role::Verifier, "verifier"),
            (Role::Docs, "docs"),
        ] {
            let quoted = format!("\"{name}\"");
            assert_eq!(serde_json::to_string(&role).unwrap(), quoted);
            assert_eq!(serde_json::from_str::<Role>(&quoted).unwrap(), role);
        }
    }

    #[test]
    fn project_with_agents_round_trips_through_json() {
        let mut project = Project::new("Demo", "/tmp/demo");
        let mut agent = AgentConfig::new("custom", "Custom agent", "my-agent");
        agent.description = "user configured".to_string();
        agent.args = vec!["--acp".to_string()];
        agent
            .env
            .insert("API_KEY".to_string(), "secret".to_string());
        agent.cwd = Some(PathBuf::from("/tmp/demo"));
        agent.builtin = true;
        project.agents.push(agent);
        project
            .agents
            .push(AgentConfig::new("other", "Other", "other"));

        let json = serde_json::to_string(&project).unwrap();
        assert_eq!(serde_json::from_str::<Project>(&json).unwrap(), project);
    }

    #[test]
    fn terminal_states_are_reported() {
        assert!(TaskState::Completed.is_terminal());
        assert!(TaskState::Failed.is_terminal());
        assert!(TaskState::Cancelled.is_terminal());
        assert!(!TaskState::Pending.is_terminal());
        assert!(!TaskState::AwaitingCompletion.is_terminal());
        // A task waiting for a person resumes once the answer arrives.
        assert!(!TaskState::AwaitingHuman.is_terminal());
        assert_eq!(TaskState::default(), TaskState::Pending);
    }

    #[test]
    fn a_verification_result_derives_passed_and_issues_from_the_verdict() {
        let fail = VerificationResult::new(
            Verdict::Fail,
            vec!["missing test".to_string()],
            "VERDICT: FAIL".to_string(),
        );
        assert!(!fail.passed);
        assert_eq!(fail.issues, vec!["missing test".to_string()]);
        assert_eq!(fail.gaps, fail.issues);

        let pass = VerificationResult::new(Verdict::Pass, Vec::new(), "VERDICT: PASS".to_string());
        assert!(pass.passed);
        assert!(pass.issues.is_empty());

        let partial = VerificationResult::new(
            Verdict::Partial,
            vec!["evidence is missing".to_string()],
            "VERDICT: PARTIAL".to_string(),
        );
        assert!(!partial.passed, "PARTIAL is not a pass");

        let schema = VerificationResult::new(
            Verdict::SchemaError,
            Vec::new(),
            "looks fine to me".to_string(),
        );
        assert!(!schema.passed);
        assert_eq!(schema.issues, vec![SCHEMA_ERROR_ISSUE.to_string()]);
        assert!(schema.gaps.is_empty());
    }

    #[test]
    fn verdicts_serialize_in_snake_case() {
        for (verdict, name) in [
            (Verdict::Pass, "pass"),
            (Verdict::Fail, "fail"),
            (Verdict::Partial, "partial"),
            (Verdict::SchemaError, "schema_error"),
        ] {
            let quoted = format!("\"{name}\"");
            assert_eq!(serde_json::to_string(&verdict).unwrap(), quoted);
            assert_eq!(serde_json::from_str::<Verdict>(&quoted).unwrap(), verdict);
        }
    }

    #[test]
    fn a_verification_written_before_the_grammar_still_loads() {
        let legacy: VerificationResult =
            serde_json::from_str(r#"{"passed":false,"issues":["old"],"raw":"{}"}"#).unwrap();
        assert!(!legacy.passed);
        assert_eq!(legacy.issues, vec!["old".to_string()]);
        assert_eq!(legacy.verdict, Verdict::SchemaError);
        assert!(legacy.gaps.is_empty());
    }
}
