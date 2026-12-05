//! Configuration and the read models the CLI and the UI consume.

use std::time::Duration;

use chrono::{DateTime, Utc};
use ocean_core::domain::{Project, Role, Task, TaskState};
use ocean_core::lock::LeaseInfo;
use serde::Serialize;
use uuid::Uuid;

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
}

/// What a finished run produced.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct RunSummary {
    pub tasks: Vec<TaskSummary>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    pub cancelled: bool,
}
