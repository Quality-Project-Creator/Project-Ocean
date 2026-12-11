//! Project Ocean's orchestrator: the main agent that decomposes a project goal
//! into tasks and drives Project Ocean's own sub-agents to completion.
//!
//! One [`Orchestrator`] owns one run:
//!
//! 1. [`plan`](Orchestrator::plan) asks the orchestrator-role agent for a task
//!    array and falls back to a single unconstrained coder task when the reply
//!    is unusable.
//! 2. [`execute`](Orchestrator::execute) releases batches strictly one after
//!    another; inside a batch tasks run up to the concurrency limit, each one
//!    only once every dependency completed and while holding a write lease over
//!    its declared paths.
//! 3. A coder/docs task is complete only when the agent itself reports it
//!    (the completion confirmation loop, then the final-reply gate), and then
//!    only when an independent verifier process agrees; a `FAIL` / `PARTIAL`
//!    verdict requeues the same task with the gaps attached until the retry
//!    budget or a no-progress breaker stops it.
//!
//! Every state change, output chunk, lock, verdict and terminal parent report
//! is published on a [`tokio::sync::broadcast`] channel and mirrored into
//! `.ocean/`.
//!
//! ```no_run
//! # use ocean_core::{context::ProjectStore, domain::Project, registry::AgentRegistry};
//! # use ocean_orchestrator::{AgentAssignment, Orchestrator, OrchestratorConfig};
//! # async fn demo() {
//! let project = Project::new("Demo", "/tmp/demo");
//! let store = ProjectStore::new(&project.root);
//! let registry = AgentRegistry::load(None).unwrap();
//! let assignment = AgentAssignment::for_project(&project).unwrap();
//! let orchestrator = Orchestrator::new(project, store, registry, OrchestratorConfig::default(), assignment);
//! let mut events = orchestrator.subscribe();
//! let summary = orchestrator.run("ship the parser").await;
//! println!("{:?}", summary.tasks);
//! # }
//! ```

mod engine;
mod types;

use std::sync::Arc;

use anyhow::Result;
use ocean_core::context::ProjectStore;
use ocean_core::domain::{Project, Task};
use ocean_core::events::Event;
use ocean_core::registry::AgentRegistry;
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::engine::Engine;
pub use crate::types::{
    AgentAssignment, AttentionPolicy, OrchestratorConfig, RunSnapshot, RunState, RunSummary,
    TaskReport, TaskSummary, FILE_CHANGE_LIMITATIONS,
};

/// The main agent. Cheap to clone; every clone drives the same run.
#[derive(Clone)]
pub struct Orchestrator {
    engine: Arc<Engine>,
}

impl Orchestrator {
    /// `assignment` says which agent id plays which role; the agent itself is
    /// looked up in the project's own agents first, then in `registry`.
    pub fn new(
        project: Project,
        store: ProjectStore,
        registry: AgentRegistry,
        config: OrchestratorConfig,
        assignment: AgentAssignment,
    ) -> Self {
        Self {
            engine: Arc::new(Engine::new(project, store, registry, config, assignment)),
        }
    }

    /// Every event of the run from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.engine.events.subscribe()
    }

    /// Tasks, held write leases and run state; cheap enough for a UI loop.
    pub fn snapshot(&self) -> RunSnapshot {
        self.engine.snapshot()
    }

    /// Decompose `goal` into tasks. Never fails: an unusable planner reply
    /// yields a single coder task whose `write_paths` is empty, i.e.
    /// unconstrained. Returns no tasks when the run is cancelled meanwhile.
    pub async fn plan(&self, goal: &str) -> Vec<Task> {
        self.engine.cancel.reset();
        self.engine.set_run(RunState::Planning);
        let tasks = self.engine.plan(goal).await;
        self.engine.store_tasks(tasks.clone());
        let run = if self.engine.cancel.is_cancelled() {
            RunState::Cancelled
        } else {
            RunState::Idle
        };
        self.engine.set_run(run);
        tasks
    }

    /// Run `tasks` batch by batch and report what each one ended as.
    pub async fn execute(&self, tasks: Vec<Task>) -> RunSummary {
        self.engine.cancel.reset();
        self.execute_tasks(tasks).await
    }

    /// [`plan`](Self::plan) followed by [`execute`](Self::execute).
    pub async fn run(&self, goal: &str) -> RunSummary {
        let tasks = self.plan(goal).await;
        self.execute_tasks(tasks).await
    }

    /// Stop scheduling, cancel the sessions in flight and wait until the run
    /// has released its leases and marked the unfinished tasks `Cancelled`.
    pub async fn cancel(&self) {
        self.engine.cancel.cancel();
        let mut run = self.engine.run.subscribe();
        while matches!(*run.borrow(), RunState::Planning | RunState::Running) {
            if run.changed().await.is_err() {
                break;
            }
        }
    }

    /// Answer the question a task parked in the Attention queue is waiting on.
    ///
    /// Only a task in `AwaitingHuman` accepts an answer: it is appended to that
    /// task's session log, recorded so the next attempt's briefing carries it,
    /// and the task goes back to `Queued`. While a run is active the scheduler
    /// picks it up; when no run is active, that one task is executed on its own
    /// so the answer turns into progress without restarting the run.
    ///
    /// A process that holds no tasks of its own answers from the persisted
    /// snapshot: `.ocean/tasks.json` seeds the engine first, and the other
    /// tasks of that snapshot are neither run nor rewritten.
    pub async fn answer(&self, task_id: Uuid, answer: &str) -> Result<()> {
        self.engine.seed()?;
        self.engine.answer(task_id, answer)?;
        if !self.engine.is_active() {
            self.engine.cancel.reset();
            self.engine.resume(task_id).await;
        }
        Ok(())
    }

    async fn execute_tasks(&self, tasks: Vec<Task>) -> RunSummary {
        let engine = Arc::clone(&self.engine);
        engine.begin_run(tasks);
        let reaper = engine.spawn_reaper();
        let mut batches: Vec<u32> = engine.tasks().iter().map(|task| task.batch).collect();
        batches.sort_unstable();
        batches.dedup();
        for batch in batches {
            if engine.cancel.is_cancelled() {
                break;
            }
            let ids: Vec<Uuid> = engine
                .tasks()
                .iter()
                .filter(|task| task.batch == batch)
                .map(|task| task.id)
                .collect();
            engine.run_batch(&ids, true).await;
        }
        engine.finish_run().await;
        if let Some(reaper) = reaper {
            reaper.abort();
        }
        engine.summary()
    }
}
