//! Configuration and the read models the CLI and the UI consume.

use std::time::Duration;

use chrono::{DateTime, Utc};
use ocean_core::domain::{Project, Role, Task, TaskState};
use ocean_core::lock::LeaseInfo;
use ocean_core::verdict::Verdict;
use serde::Serialize;
use uuid::Uuid;

/// What the orchestrator does when a sub-agent reports `waiting`, i.e. asks a
/// question only a person can answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AttentionPolicy {
    /// Park the task in the Attention queue until a person answers.
    #[default]
    Wait,
    /// Fail the task as blocked right away.
    Fail,
    /// Keep probing, as if the agent had reported progress.
    Continue,
}

/// Knobs of one orchestrator run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrchestratorConfig {
    /// How many tasks of one batch may execute at the same time.
    pub concurrency: usize,
    /// How long to wait before asking an agent that has not reported completion
    /// to continue.
    pub probe_interval: Duration,
    /// How many status probes one attempt may send before the task fails.
    pub max_probes: u32,
    /// Bound for `initialize` and `session/new`.
    pub initialize_timeout: Duration,
    /// Bound for one `session/prompt` turn.
    pub prompt_timeout: Duration,
    /// Whether a coder/docs task that reported completion is audited by the
    /// verifier agent before it counts as completed.
    pub verify: bool,
    /// Expiry of a write lease. Expired leases stay locked until the reaper
    /// runs, which the orchestrator does for as long as a run is active.
    pub lock_ttl: Option<Duration>,
    /// How many consecutive verifications may report the same gap set before
    /// the task pauses with `paused(no_progress)`.
    pub repeated_not_met_limit: u32,
    /// How many consecutive identical agent replies pause the completion loop
    /// with `paused(no_progress_after_completion_claim)`.
    pub repeated_reply_limit: u32,
    /// How many consecutive turns must report the same blocker before the task
    /// fails as blocked. A safety or policy refusal blocks at once.
    pub blocked_turn_limit: u32,
    /// How many consecutive verifications may report no substantive progress
    /// before the task fails with `paused(no_substantive_progress)`.
    pub no_progress_limit: u32,
    /// What to do when a sub-agent asks a question only a person can answer.
    pub attention_policy: AttentionPolicy,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            concurrency: 4,
            probe_interval: Duration::from_secs(30),
            max_probes: 20,
            initialize_timeout: Duration::from_secs(30),
            prompt_timeout: Duration::from_secs(900),
            verify: true,
            lock_ttl: None,
            repeated_not_met_limit: 5,
            repeated_reply_limit: 3,
            blocked_turn_limit: 3,
            no_progress_limit: 2,
            attention_policy: AttentionPolicy::Wait,
        }
    }
}

/// Which agent id plays which role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentAssignment {
    pub orchestrator: String,
    pub coder: String,
    pub verifier: String,
}

impl AgentAssignment {
    /// The same agent for every role.
    pub fn single(agent_id: impl Into<String>) -> Self {
        let agent_id = agent_id.into();
        Self {
            orchestrator: agent_id.clone(),
            coder: agent_id.clone(),
            verifier: agent_id,
        }
    }

    /// Every role on the project's first agent; `None` when the project has no
    /// agent configured.
    pub fn for_project(project: &Project) -> Option<Self> {
        project
            .agents
            .first()
            .map(|agent| Self::single(agent.id.clone()))
    }

    /// The agent id that plays `role`.
    pub fn id_for(&self, role: Role) -> &str {
        match role {
            Role::Orchestrator => &self.orchestrator,
            Role::Verifier => &self.verifier,
            // ponytail: docs tasks write files like coder tasks, so they share
            // the coder agent; add a `docs` field when a project needs a
            // dedicated documentation agent.
            Role::Coder | Role::Docs => &self.coder,
        }
    }
}

/// Where a run currently is.
#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    #[default]
    Idle,
    Planning,
    Running,
    Cancelled,
    Finished,
}

/// Everything a UI loop needs to draw the run, cheap enough to poll.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct RunSnapshot {
    pub project_id: Uuid,
    pub run: RunState,
    pub tasks: Vec<Task>,
    pub leases: Vec<LeaseInfo>,
}

/// The disclaimer every parent report carries about its file-change line: the
/// observation is not a sandbox and "nothing observed" proves nothing.
pub const FILE_CHANGE_LIMITATIONS: &str = "best-effort observation only; not a filesystem sandbox or security boundary; no_observed_change does not prove that no write occurred";

/// What a finished task hands back to its parent agent.
///
/// Every field is an observation: the report states what ran, what the verifier
/// said and which files were seen changing, and leaves the conclusion to the
/// parent.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct TaskReport {
    /// Terminal state of the task, in snake case.
    pub run_status: String,
    /// The role the plan asked for.
    pub requested_role: Role,
    /// The role that actually ran the task.
    pub resolved_role: Role,
    /// The verifier's verdict, or `None` when nothing was audited.
    pub model_verdict: Option<Verdict>,
    /// Paths observed to have been created, modified or deleted.
    pub file_change: Vec<String>,
    /// The task agent's own final text.
    pub final_text: String,
    /// Why the task failed or was cancelled.
    pub error_message: Option<String>,
}

impl TaskReport {
    /// The report as `key: value` lines, in a fixed order. It only lists what
    /// was observed; it never compares the verdict with the file observation
    /// and never states a second status.
    pub fn format(&self) -> String {
        let mut out = String::new();
        let mut line = |key: &str, value: &str| out.push_str(&format!("{key}: {value}\n"));
        line("run_status", &self.run_status);
        line("requested_role", &snake(&self.requested_role));
        line("resolved_role", &snake(&self.resolved_role));
        line(
            "model_verdict",
            &self
                .model_verdict
                .map(|verdict| snake(&verdict))
                .unwrap_or_else(|| "missing".to_string()),
        );
        line("file_change", &join_or_none(&self.file_change));
        line("file_change_limitations", FILE_CHANGE_LIMITATIONS);
        line("final_text", &self.final_text);
        line("error_message", self.error_message.as_deref().unwrap_or(""));
        out
    }
}

/// One task's outcome, with the window it actually executed in.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct TaskSummary {
    pub id: Uuid,
    pub title: String,
    pub role: Role,
    pub batch: u32,
    pub state: TaskState,
    pub attempts: u32,
    /// When the task's first attempt took its write lease and started working.
    pub started_at: Option<DateTime<Utc>>,
    /// When the task's last attempt ended, before its lease was released.
    pub finished_at: Option<DateTime<Utc>>,
    /// Why the task failed or was cancelled.
    pub reason: Option<String>,
    /// The last verdict the independent verifier reported.
    pub verdict: Option<Verdict>,
    /// The parent report, once the task reached a terminal state.
    pub report: Option<TaskReport>,
    /// `true` while the task waits in the Attention queue for a person.
    pub awaiting_human: bool,
    /// The one question the task is waiting on, while it awaits a person.
    pub question: Option<String>,
}

/// What a finished run produced.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct RunSummary {
    pub tasks: Vec<TaskSummary>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub cancelled: bool,
}

/// The snake-case name a unit enum serializes to.
pub(crate) fn snake<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn join_or_none(values: &[String]) -> String {
    if values.is_empty() {
        "none".to_string()
    } else {
        values.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> TaskReport {
        TaskReport {
            run_status: "failed".to_string(),
            requested_role: Role::Coder,
            resolved_role: Role::Coder,
            model_verdict: Some(Verdict::Partial),
            file_change: vec!["src/a.rs".to_string(), "src/b.rs".to_string()],
            final_text: "rewrote the parser".to_string(),
            error_message: Some("verification failed".to_string()),
        }
    }

    #[test]
    fn a_report_is_key_value_lines_carrying_the_observation_disclaimer() {
        let formatted = report().format();
        assert_eq!(
            formatted,
            format!(
                "run_status: failed\n\
                 requested_role: coder\n\
                 resolved_role: coder\n\
                 model_verdict: partial\n\
                 file_change: src/a.rs, src/b.rs\n\
                 file_change_limitations: {FILE_CHANGE_LIMITATIONS}\n\
                 final_text: rewrote the parser\n\
                 error_message: verification failed\n"
            )
        );
        assert!(formatted.contains(FILE_CHANGE_LIMITATIONS));
    }

    #[test]
    fn an_unaudited_task_reports_a_missing_verdict_and_no_file_change() {
        let formatted = TaskReport {
            model_verdict: None,
            file_change: Vec::new(),
            error_message: None,
            ..report()
        }
        .format();
        assert!(formatted.contains("model_verdict: missing\n"));
        assert!(formatted.contains("file_change: none\n"));
        assert!(formatted.ends_with("error_message: \n"));
    }
}
