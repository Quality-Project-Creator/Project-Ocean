//! The engine behind [`crate::Orchestrator`]: shared run state, the event bus,
//! persistence, cancellation and the per-attempt agent protocol (prompt
//! composition, the completion confirmation loop, verification).

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use ocean_acp::{spawn, AgentConnection, AgentSession, ClientOptions, PermissionPolicy};
use ocean_core::context::ProjectStore;
use ocean_core::domain::{
    AgentConfig, Project, Role, Task, TaskResult, TaskState, VerificationResult,
};
use ocean_core::events::Event;
use ocean_core::lock::{FileLockManager, WriteLease};
use ocean_core::prompts::{
    coder_prompt, docs_prompt, extract_summary, orchestrator_prompt, parse_plan,
    parse_verification, reports_completion, verifier_prompt, CoderVars, DocsVars, OrchestratorVars,
    PlanTask, VerifierVars, COMPLETION_MARKER,
};
use ocean_core::registry::AgentRegistry;
use serde_json::json;
use tokio::sync::{broadcast, watch, Mutex as AsyncMutex};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use crate::types::{AgentAssignment, OrchestratorConfig, RunSnapshot, RunState, RunSummary, TaskSummary};

/// Depth of the event bus; a subscriber that falls this far behind loses the
/// oldest events and sees a `Lagged` error.
const EVENT_BUFFER: usize = 1024;

/// How long a cancelled turn is given to unwind before its future is dropped.
const CANCEL_GRACE: Duration = Duration::from_secs(2);

/// What one attempt of a task ended with.
enum Outcome {
    Completed,
    /// Verification failed and the retry budget allows another attempt.
    Retry,
    Cancelled,
    Failed(String),
}

/// Shared cancellation flag: readable synchronously, awaitable as a future.
#[derive(Clone)]
pub(crate) struct CancelToken {
    flag: Arc<AtomicBool>,
    tx: watch::Sender<bool>,
    rx: watch::Receiver<bool>,
}

impl CancelToken {
    fn new() -> Self {
        let (tx, rx) = watch::channel(false);
        Self {
            flag: Arc::new(AtomicBool::new(false)),
            tx,
            rx,
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    pub(crate) fn cancel(&self) {
        self.set(true);
    }

    pub(crate) fn reset(&self) {
        self.set(false);
    }

    fn set(&self, value: bool) {
        self.flag.store(value, Ordering::SeqCst);
        self.tx.send_replace(value);
    }

    /// Resolves once the run has been cancelled.
    pub(crate) async fn cancelled(&self) {
        let mut rx = self.rx.clone();
        while !*rx.borrow_and_update() {
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}

/// Everything a run mutates, behind one short-lived lock.
#[derive(Default)]
pub(crate) struct State {
    pub tasks: Vec<Task>,
    pub reasons: HashMap<Uuid, String>,
    pub started_at: HashMap<Uuid, DateTime<Utc>>,
    pub finished_at: HashMap<Uuid, DateTime<Utc>>,
    pub run_started_at: Option<DateTime<Utc>>,
}

pub(crate) struct Engine {
    pub project: Project,
    pub store: ProjectStore,
    pub registry: AgentRegistry,
    pub config: OrchestratorConfig,
    pub assignment: AgentAssignment,
    pub events: broadcast::Sender<Event>,
    pub run: watch::Sender<RunState>,
    pub locks: FileLockManager,
    pub cancel: CancelToken,
    pub state: Mutex<State>,
    /// The run's single verifier process, shared by every verification.
    verifier: AsyncMutex<Option<AgentConnection>>,
}

impl Engine {
    pub(crate) fn new(
        project: Project,
        store: ProjectStore,
        registry: AgentRegistry,
        config: OrchestratorConfig,
        assignment: AgentAssignment,
    ) -> Self {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let (run, _) = watch::channel(RunState::default());
        Self {
            project,
            store,
            registry,
            config,
            assignment,
            events,
            run,
            locks: FileLockManager::new(),
            cancel: CancelToken::new(),
            state: Mutex::new(State::default()),
            verifier: AsyncMutex::new(None),
        }
    }

    // ----- state, events, persistence -------------------------------------

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    pub(crate) fn error(&self, task_id: Option<Uuid>, message: impl Into<String>) {
        self.emit(Event::Error {
            task_id,
            message: message.into(),
        });
    }

    pub(crate) fn set_run(&self, run: RunState) {
        self.run.send_replace(run);
    }

    pub(crate) fn tasks(&self) -> Vec<Task> {
        self.lock().tasks.clone()
    }

    fn task(&self, id: Uuid) -> Option<Task> {
        self.lock().tasks.iter().find(|task| task.id == id).cloned()
    }

    pub(crate) fn snapshot(&self) -> RunSnapshot {
        RunSnapshot {
            project_id: self.project.id,
            run: *self.run.borrow(),
            tasks: self.tasks(),
            leases: self.locks.snapshot(),
        }
    }

    pub(crate) fn store_tasks(&self, tasks: Vec<Task>) {
        self.lock().tasks = tasks;
        self.save(None);
        self.emit(Event::ProjectUpdated {
            project_id: self.project.id,
        });
    }

    pub(crate) fn begin_run(&self, tasks: Vec<Task>) {
        {
            let mut state = self.lock();
            state.tasks = tasks;
            state.reasons.clear();
            state.started_at.clear();
            state.finished_at.clear();
            state.run_started_at = Some(Utc::now());
        }
        self.save(None);
        self.emit(Event::ProjectUpdated {
            project_id: self.project.id,
        });
        self.set_run(RunState::Running);
    }

    fn save(&self, task_id: Option<Uuid>) {
        let tasks = self.tasks();
        if let Err(err) = self.store.save_tasks(&tasks) {
            self.error(task_id, format!("cannot save tasks.json: {err:#}"));
        }
    }

    fn log(&self, id: Uuid, entry: serde_json::Value) {
        if let Err(err) = self.store.append_session(id, &entry) {
            self.error(Some(id), format!("cannot append to the session log: {err:#}"));
        }
    }

    fn update_task(&self, id: Uuid, change: impl FnOnce(&mut Task)) {
        {
            let mut state = self.lock();
            if let Some(task) = state.tasks.iter_mut().find(|task| task.id == id) {
                change(task);
            }
        }
        self.save(Some(id));
    }

    fn set_state(&self, id: Uuid, state: TaskState) {
        self.update_task(id, |task| task.set_state(state));
        self.emit(Event::TaskStateChanged { task_id: id, state });
    }

    fn fail(&self, id: Uuid, reason: impl Into<String>) {
        let reason = reason.into();
        self.lock().reasons.insert(id, reason.clone());
        self.log(id, json!({"kind": "error", "message": reason}));
        self.error(Some(id), reason);
        self.set_state(id, TaskState::Failed);
    }

    fn cancel_task(&self, id: Uuid, reason: impl Into<String>) {
        let reason = reason.into();
        self.lock().reasons.insert(id, reason.clone());
        self.log(id, json!({"kind": "cancelled", "message": reason}));
        self.set_state(id, TaskState::Cancelled);
    }

    fn begin_attempt(&self, id: Uuid) -> u32 {
        let mut attempt = 0;
        self.update_task(id, |task| {
            task.attempts += 1;
            attempt = task.attempts;
        });
        attempt
    }

    fn mark_started(&self, id: Uuid) {
        self.lock().started_at.entry(id).or_insert_with(Utc::now);
    }

    fn mark_finished(&self, id: Uuid) {
        self.lock().finished_at.insert(id, Utc::now());
    }

    fn record_result(&self, id: Uuid, text: &str, reported_complete: bool, probes: u32) {
        let summary = extract_summary(text).unwrap_or_else(|| text.to_string());
        self.update_task(id, |task| {
            task.result = Some(TaskResult {
                summary,
                reported_complete,
                probes,
            });
        });
    }

    fn record_verification(&self, id: Uuid, verdict: &VerificationResult) {
        self.update_task(id, |task| task.verification = Some(verdict.clone()));
        self.log(
            id,
            json!({
                "kind": "verification",
                "passed": verdict.passed,
                "issues": verdict.issues,
                "raw": verdict.raw,
            }),
        );
        self.emit(Event::Verification {
            task_id: id,
            passed: verdict.passed,
            issues: verdict.issues.clone(),
        });
    }

    pub(crate) fn summary(&self) -> RunSummary {
        let cancelled = self.cancel.is_cancelled();
        let state = self.lock();
        RunSummary {
            tasks: state
                .tasks
                .iter()
                .map(|task| TaskSummary {
                    id: task.id,
                    title: task.title.clone(),
                    role: task.role,
                    batch: task.batch,
                    state: task.state,
                    attempts: task.attempts,
                    started_at: state.started_at.get(&task.id).copied(),
                    finished_at: state.finished_at.get(&task.id).copied(),
                    reason: state.reasons.get(&task.id).cloned(),
                })
                .collect(),
            started_at: state.run_started_at.unwrap_or_else(Utc::now),
            finished_at: Utc::now(),
            cancelled,
        }
    }

    // ----- planning --------------------------------------------------------

    pub(crate) async fn plan(&self, goal: &str) -> Vec<Task> {
        if self.cancel.is_cancelled() {
            return Vec::new();
        }
        let context = self.store.read_agents_md().ok().flatten().unwrap_or_default();
        let prompt = match orchestrator_prompt(&OrchestratorVars {
            goal: goal.to_string(),
            project_context: context,
        }) {
            Ok(prompt) => prompt,
            Err(err) => {
                self.error(None, format!("cannot compose the orchestrator prompt: {err:#}"));
                return self.fallback(goal);
            }
        };
        let reply = match self.ask_planner(&prompt).await {
            Ok(reply) => reply,
            Err(reason) => {
                if self.cancel.is_cancelled() {
                    return Vec::new();
                }
                self.error(None, format!("planning failed: {reason}"));
                return self.fallback(goal);
            }
        };
        match parse_plan(&reply) {
            Ok(plan) => self.tasks_from_plan(plan),
            Err(err) => {
                self.error(
                    None,
                    format!("the planner's reply is not a valid plan ({err:#}); falling back to a single task"),
                );
                self.fallback(goal)
            }
        }
    }

    /// One prompt on a fresh orchestrator-role process; nothing is streamed as
    /// an event because planning owns no task.
    async fn ask_planner(&self, prompt: &str) -> Result<String, String> {
        let agent_id = self.assignment.orchestrator.clone();
        let connection = match self.race(self.open(&agent_id)).await {
            Some(Ok(connection)) => connection,
            Some(Err(err)) => return Err(format!("{err:#}")),
            None => return Err("the run was cancelled".to_string()),
        };
        let session = match self.race(self.session(&connection, &agent_id)).await {
            Some(Ok(session)) => session,
            Some(Err(err)) => {
                connection.shutdown().await;
                return Err(format!("{err:#}"));
            }
            None => {
                connection.shutdown().await;
                return Err("the run was cancelled".to_string());
            }
        };
        let outcome = self.race(session.prompt(prompt)).await;
        connection.shutdown().await;
        match outcome {
            Some(Ok(outcome)) => Ok(outcome.text),
            Some(Err(err)) => Err(err.to_string()),
            None => Err("the run was cancelled".to_string()),
        }
    }

    fn tasks_from_plan(&self, plan: Vec<PlanTask>) -> Vec<Task> {
        let mut tasks = Vec::with_capacity(plan.len());
        let mut dependencies = Vec::with_capacity(plan.len());
        for planned in plan {
            let mut task = Task::new(planned.title, planned.prompt, planned.role);
            task.batch = planned.batch;
            task.write_paths = planned
                .write_paths
                .iter()
                .map(|path| self.project.root.join(path))
                .collect();
            tasks.push(task);
            dependencies.push(planned.depends_on);
        }
        let ids: Vec<Uuid> = tasks.iter().map(|task| task.id).collect();
        for (task, indices) in tasks.iter_mut().zip(dependencies) {
            task.depends_on = indices
                .iter()
                .filter_map(|index| ids.get(*index).copied())
                .collect();
        }
        tasks
    }

    /// The plan of last resort: one coder task carrying the whole goal.
    fn fallback(&self, goal: &str) -> Vec<Task> {
        // ponytail: `write_paths` is empty, so this task takes no write lease
        // and serialises against nothing; narrow it once the planner reliably
        // declares the paths it touches.
        vec![Task::new("项目目标", goal, Role::Coder)]
    }

    // ----- scheduling ------------------------------------------------------

    /// Run one batch: keep starting every task whose dependencies completed
    /// until nothing is left to start and nothing is in flight.
    pub(crate) async fn run_batch(self: &Arc<Self>, ids: &[Uuid]) {
        let mut in_flight: HashSet<Uuid> = HashSet::new();
        let mut running = JoinSet::new();
        while !self.cancel.is_cancelled() {
            self.fail_blocked(ids, &in_flight);
            for id in self.ready(ids, &in_flight) {
                if running.len() >= self.config.concurrency.max(1) {
                    break;
                }
                let Some(task) = self.task(id) else { continue };
                in_flight.insert(id);
                self.set_state(id, TaskState::Queued);
                let engine = Arc::clone(self);
                running.spawn(async move {
                    engine.run_attempt(task).await;
                    id
                });
            }
            if running.is_empty() {
                break;
            }
            match running.join_next().await {
                Some(Ok(id)) => {
                    in_flight.remove(&id);
                }
                Some(Err(err)) => {
                    self.error(None, format!("an attempt panicked: {err}"));
                    // ponytail: a panic cannot be attributed to one task, so
                    // every in-flight task fails; a respawn loop would be worse.
                    for id in std::mem::take(&mut in_flight) {
                        self.fail(id, "the attempt panicked");
                    }
                }
                None => break,
            }
        }
        // A cancelled run must not return while attempts still hold leases.
        while running.join_next().await.is_some() {}
    }

    /// Tasks of this batch that may start now.
    // ponytail: quadratic in the task count; plans are tens of tasks, index by
    // id if that ever changes.
    fn ready(&self, ids: &[Uuid], in_flight: &HashSet<Uuid>) -> Vec<Uuid> {
        let state = self.lock();
        let completed: HashSet<Uuid> = state
            .tasks
            .iter()
            .filter(|task| task.state == TaskState::Completed)
            .map(|task| task.id)
            .collect();
        ids.iter()
            .copied()
            .filter(|id| !in_flight.contains(id))
            .filter_map(|id| state.tasks.iter().find(|task| task.id == id))
            .filter(|task| !task.state.is_terminal())
            .filter(|task| task.depends_on.iter().all(|id| completed.contains(id)))
            .map(|task| task.id)
            .collect()
    }

    /// Fail every task whose dependency can no longer complete.
    fn fail_blocked(&self, ids: &[Uuid], in_flight: &HashSet<Uuid>) {
        let blocked: Vec<(Uuid, String)> = {
            let state = self.lock();
            ids.iter()
                .filter(|id| !in_flight.contains(id))
                .filter_map(|id| state.tasks.iter().find(|task| task.id == *id))
                .filter(|task| !task.state.is_terminal())
                .filter_map(|task| {
                    let blockers: Vec<&str> = task
                        .depends_on
                        .iter()
                        .filter_map(|id| state.tasks.iter().find(|other| other.id == *id))
                        .filter(|dep| dep.state.is_terminal() && dep.state != TaskState::Completed)
                        .map(|dep| dep.title.as_str())
                        .collect();
                    (!blockers.is_empty())
                        .then(|| (task.id, format!("dependency did not complete: {}", blockers.join(", "))))
                })
                .collect()
        };
        for (id, reason) in blocked {
            self.fail(id, reason);
        }
    }

    /// Mark whatever never reached a terminal state and close the run.
    pub(crate) async fn finish_run(&self) {
        let cancelled = self.cancel.is_cancelled();
        let unfinished: Vec<(Uuid, String)> = {
            let state = self.lock();
            state
                .tasks
                .iter()
                .filter(|task| !task.state.is_terminal())
                .map(|task| {
                    let unmet: Vec<&str> = task
                        .depends_on
                        .iter()
                        .filter_map(|id| state.tasks.iter().find(|other| other.id == *id))
                        .filter(|dep| dep.state != TaskState::Completed)
                        .map(|dep| dep.title.as_str())
                        .collect();
                    let reason = if cancelled {
                        "the run was cancelled".to_string()
                    } else if unmet.is_empty() {
                        "the task was never scheduled".to_string()
                    } else {
                        format!("dependency did not complete: {}", unmet.join(", "))
                    };
                    (task.id, reason)
                })
                .collect()
        };
        for (id, reason) in unfinished {
            if cancelled {
                self.cancel_task(id, reason);
            } else {
                self.fail(id, reason);
            }
        }
        if let Some(connection) = self.verifier.lock().await.take() {
            connection.shutdown().await;
        }
        self.set_run(if cancelled {
            RunState::Cancelled
        } else {
            RunState::Finished
        });
    }

    /// Free expired leases for as long as the run is active.
    pub(crate) fn spawn_reaper(self: &Arc<Self>) -> Option<JoinHandle<()>> {
        let ttl = self.config.lock_ttl?;
        let engine = Arc::clone(self);
        Some(tokio::spawn(async move {
            let period = (ttl / 2).max(Duration::from_millis(1));
            loop {
                tokio::time::sleep(period).await;
                // ponytail: a reaped lease does not abort the attempt that still
                // holds it; fail the attempt from here if that ever matters.
                for task_id in engine.locks.reap_expired() {
                    engine.error(
                        Some(task_id),
                        "the write lease expired and was reaped while the task was still running",
                    );
                }
                if !matches!(*engine.run.borrow(), RunState::Planning | RunState::Running) {
                    break;
                }
            }
        }))
    }

    // ----- one attempt of one task ----------------------------------------

    async fn run_attempt(self: Arc<Self>, task: Task) {
        let id = task.id;
        let attempt = self.begin_attempt(id);
        let mut lease = None;
        let outcome = match self.race(self.acquire(&task)).await {
            Some(Ok(acquired)) => {
                self.mark_started(id);
                self.emit(Event::LockAcquired {
                    task_id: id,
                    paths: acquired.paths().to_vec(),
                });
                lease = Some(acquired);
                self.execute(&task, attempt).await
            }
            Some(Err(err)) => Outcome::Failed(format!("{err:#}")),
            None => Outcome::Cancelled,
        };
        // Before the lease goes back, so a task that waited for it starts
        // strictly after this one finished.
        self.mark_finished(id);
        let held = lease.is_some();
        drop(lease);
        if held {
            self.emit(Event::LockReleased { task_id: id });
        }
        let outcome = if self.cancel.is_cancelled() && !matches!(outcome, Outcome::Completed) {
            Outcome::Cancelled
        } else {
            outcome
        };
        match outcome {
            Outcome::Completed => self.set_state(id, TaskState::Completed),
            Outcome::Retry => self.set_state(id, TaskState::Queued),
            Outcome::Cancelled => self.cancel_task(id, "the run was cancelled"),
            Outcome::Failed(reason) => self.fail(id, reason),
        }
    }

    async fn acquire(&self, task: &Task) -> Result<WriteLease> {
        let wanted: Pin<Box<dyn Future<Output = Result<WriteLease>> + Send>> =
            match self.config.lock_ttl {
                Some(ttl) => Box::pin(self.locks.acquire_with_ttl(task.id, &task.write_paths, ttl)),
                None => Box::pin(self.locks.acquire(task.id, &task.write_paths)),
            };
        wanted
            .await
            .with_context(|| format!("cannot lock the write paths of `{}`", task.title))
    }

    /// A fresh process and a fresh session for one task attempt.
    async fn execute(&self, task: &Task, attempt: u32) -> Outcome {
        let agent_id = self.assignment.id_for(task.role).to_string();
        let connection = match check(self.race(self.open(&agent_id)).await) {
            Ok(connection) => connection,
            Err(outcome) => return outcome,
        };
        let session = match check(self.race(self.session(&connection, &agent_id)).await) {
            Ok(session) => session,
            Err(outcome) => {
                connection.shutdown().await;
                return outcome;
            }
        };
        self.update_task(task.id, |task| {
            task.session_id = Some(session.session_id().to_string());
        });
        self.set_state(task.id, TaskState::Running);
        let outcome = self.drive(task, &agent_id, &session, attempt).await;
        connection.shutdown().await;
        outcome
    }

    /// The role prompt, the completion confirmation loop and verification.
    async fn drive(
        &self,
        task: &Task,
        agent_id: &str,
        session: &AgentSession,
        attempt: u32,
    ) -> Outcome {
        let prompt = match self.first_prompt(task) {
            Ok(prompt) => prompt,
            Err(err) => return Outcome::Failed(format!("cannot compose the role prompt: {err:#}")),
        };
        let mut text = match self.turn(task, agent_id, session, &prompt, attempt).await {
            Ok(text) => text,
            Err(outcome) => return outcome,
        };

        // A verifier task is one prompt whose verdict is its outcome.
        if task.role == Role::Verifier {
            let verdict = parse_verification(&text);
            self.record_verification(task.id, &verdict);
            return if verdict.passed {
                Outcome::Completed
            } else {
                Outcome::Failed(format!(
                    "the verifier task rejected the work: {}",
                    verdict.issues.join("; ")
                ))
            };
        }

        let mut probes = 0;
        while !reports_completion(&text) {
            if probes >= self.config.max_probes {
                self.record_result(task.id, &text, false, probes);
                return Outcome::Failed(format!(
                    "the agent did not report completion after {probes} status probe(s)"
                ));
            }
            self.set_state(task.id, TaskState::AwaitingCompletion);
            if self.race(tokio::time::sleep(self.config.probe_interval)).await.is_none() {
                return Outcome::Cancelled;
            }
            probes += 1;
            text = match self.turn(task, agent_id, session, &probe_message(), attempt).await {
                Ok(text) => text,
                Err(outcome) => return outcome,
            };
        }
        let summary = extract_summary(&text).unwrap_or_else(|| text.clone());
        self.record_result(task.id, &text, true, probes);
        if !self.config.verify {
            return Outcome::Completed;
        }
        self.set_state(task.id, TaskState::Verifying);
        match self.verify(task, &summary, attempt).await {
            Ok(verdict) if verdict.passed => Outcome::Completed,
            Ok(_) if attempt < task.max_attempts => Outcome::Retry,
            Ok(verdict) => Outcome::Failed(format!(
                "verification failed after {attempt} attempt(s): {}",
                verdict.issues.join("; ")
            )),
            Err(outcome) => outcome,
        }
    }

    /// Hand a task that reported completion to the independent verifier.
    async fn verify(
        &self,
        task: &Task,
        summary: &str,
        attempt: u32,
    ) -> Result<VerificationResult, Outcome> {
        let connection = self.verifier().await?;
        let agent_id = connection.agent_id().to_string();
        let session = check(self.race(self.session(&connection, &agent_id)).await)?;
        let prompt = verifier_prompt(&VerifierVars {
            title: task.title.clone(),
            task: task.prompt.clone(),
            write_paths: self.relative_paths(&task.write_paths),
            agent_summary: summary.to_string(),
            project_context: self.project_context(&task.write_paths),
        })
        .map_err(|err| Outcome::Failed(format!("cannot compose the verifier prompt: {err:#}")))?;
        let text = self.turn(task, &agent_id, &session, &prompt, attempt).await?;
        let verdict = parse_verification(&text);
        self.record_verification(task.id, &verdict);
        Ok(verdict)
    }

    /// The run's one verifier process, started on first use.
    async fn verifier(&self) -> Result<AgentConnection, Outcome> {
        let mut slot = self.verifier.lock().await;
        if let Some(connection) = slot.as_ref() {
            if connection.failure().is_none() {
                return Ok(connection.clone());
            }
        }
        let agent_id = self.assignment.verifier.clone();
        let connection = check(self.race(self.open(&agent_id)).await)?;
        *slot = Some(connection.clone());
        Ok(connection)
    }

    /// One prompt turn: stream the agent's chunks as events, log prompt and
    /// reply, and give up as soon as the run is cancelled.
    async fn turn(
        &self,
        task: &Task,
        agent_id: &str,
        session: &AgentSession,
        text: &str,
        attempt: u32,
    ) -> Result<String, Outcome> {
        self.log(
            task.id,
            json!({
                "kind": "prompt",
                "agent_id": agent_id,
                "session_id": session.session_id(),
                "attempt": attempt,
                "text": text,
            }),
        );
        // Subscribed before prompting, so no chunk of this turn is missed.
        let mut updates = session.subscribe();
        let mut prompt = std::pin::pin!(session.prompt(text));
        let mut closed = false;
        let result = loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => break None,
                update = updates.recv(), if !closed => match update {
                    Some(update) => self.emit(update.to_event(task.id)),
                    None => closed = true,
                },
                result = &mut prompt => break Some(result),
            }
        };
        let Some(result) = result else {
            let _ = session.cancel().await;
            let _ = tokio::time::timeout(CANCEL_GRACE, prompt).await;
            return Err(Outcome::Cancelled);
        };
        while let Ok(update) = updates.try_recv() {
            self.emit(update.to_event(task.id));
        }
        let outcome = result.map_err(|err| Outcome::Failed(err.to_string()))?;
        self.log(
            task.id,
            json!({
                "kind": "reply",
                "agent_id": agent_id,
                "session_id": session.session_id(),
                "attempt": attempt,
                "text": outcome.text,
                "reported_complete": reports_completion(&outcome.text),
            }),
        );
        Ok(outcome.text)
    }

    // ----- agents and prompts ---------------------------------------------

    async fn open(&self, agent_id: &str) -> Result<AgentConnection> {
        let config = self.agent_config(agent_id)?;
        spawn(&config, &self.project.root, self.client_options())
            .await
            .with_context(|| format!("cannot start agent `{agent_id}`"))
    }

    async fn session(&self, connection: &AgentConnection, agent_id: &str) -> Result<AgentSession> {
        connection
            .new_session(&self.project.root)
            .await
            .with_context(|| format!("agent `{agent_id}` cannot open a session"))
    }

    fn client_options(&self) -> ClientOptions {
        ClientOptions {
            initialize_timeout: self.config.initialize_timeout,
            prompt_timeout: self.config.prompt_timeout,
            permission_policy: PermissionPolicy::AutoApprove,
        }
    }

    /// The project's own entry wins over a registry preset with the same id.
    fn agent_config(&self, agent_id: &str) -> Result<AgentConfig> {
        self.project
            .agents
            .iter()
            .find(|agent| agent.id == agent_id)
            .cloned()
            .or_else(|| self.registry.get(agent_id).cloned())
            .ok_or_else(|| {
                anyhow::anyhow!("agent `{agent_id}` is configured neither in the project nor in the registry")
            })
    }

    fn first_prompt(&self, task: &Task) -> Result<String> {
        let project_context = self.project_context(&task.write_paths);
        let write_paths = self.relative_paths(&task.write_paths);
        match task.role {
            Role::Coder => coder_prompt(&CoderVars {
                title: task.title.clone(),
                task: task.prompt.clone(),
                write_paths,
                project_context,
                prior_issues: self.prior_issues(task.id),
            }),
            Role::Docs => {
                let prompt = docs_prompt(&DocsVars {
                    title: task.title.clone(),
                    task: task.prompt.clone(),
                    write_paths,
                    project_context,
                })?;
                // The docs template has no placeholder for them.
                let issues = self.prior_issues(task.id);
                if issues.is_empty() {
                    return Ok(prompt);
                }
                Ok(format!(
                    "{prompt}\n\n## 先前的验证问题（重试时必须逐条处理）\n\n{}",
                    issues
                        .iter()
                        .enumerate()
                        .map(|(index, issue)| format!("{}. {issue}", index + 1))
                        .collect::<Vec<_>>()
                        .join("\n")
                ))
            }
            Role::Verifier => verifier_prompt(&VerifierVars {
                title: task.title.clone(),
                task: task.prompt.clone(),
                write_paths,
                agent_summary: String::new(),
                project_context,
            }),
            Role::Orchestrator => bail!("a task cannot have the orchestrator role"),
        }
    }

    fn prior_issues(&self, id: Uuid) -> Vec<String> {
        self.lock()
            .tasks
            .iter()
            .find(|task| task.id == id)
            .and_then(|task| task.verification.as_ref())
            .map(|verdict| verdict.issues.clone())
            .unwrap_or_default()
    }

    /// `.ocean/AGENTS.md` plus the `INDEX.md` of every directory the task may
    /// write into.
    fn project_context(&self, write_paths: &[PathBuf]) -> String {
        let mut sections = Vec::new();
        if let Ok(Some(agents_md)) = self.store.read_agents_md() {
            sections.push(format!("### .ocean/AGENTS.md\n\n{agents_md}"));
        }
        let mut seen = HashSet::new();
        for path in write_paths {
            // ponytail: the index of the *parent* directory; a declared
            // directory's own INDEX.md is only picked up when it is nested.
            let Some(directory) = self.relative(path).parent().map(Path::to_path_buf) else {
                continue;
            };
            if !seen.insert(directory.clone()) {
                continue;
            }
            if let Ok(Some(index)) = self.store.read_module_index(&directory) {
                sections.push(format!("### {}/INDEX.md\n\n{index}", directory.display()));
            }
        }
        sections.join("\n\n")
    }

    fn relative_paths(&self, paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|path| self.relative(path).display().to_string())
            .collect()
    }

    fn relative(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.project.root).unwrap_or(path).to_path_buf()
    }

    /// Run `future` unless the run is cancelled first.
    async fn race<T>(&self, future: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            _ = self.cancel.cancelled() => None,
            value = future => Some(value),
        }
    }
}

/// Status probe of the completion loop. It names neither verdict key, so an
/// agent that sniffs `passed`/`issues` does not mistake it for an audit.
fn probe_message() -> String {
    format!(
        "状态确认（无人值守）：请继续当前任务，不要等待人工回复。若任务已经完成并验证，请在最终消息的最后一行以 {COMPLETION_MARKER} 开头，用一句话写清改了什么、怎么验证的；若尚未完成，请继续工作。"
    )
}

/// Turn a raced `Option<Result<T>>` into the attempt's own error type.
fn check<T>(result: Option<Result<T>>) -> Result<T, Outcome> {
    match result {
        Some(Ok(value)) => Ok(value),
        Some(Err(err)) => Err(Outcome::Failed(format!("{err:#}"))),
        None => Err(Outcome::Cancelled),
    }
}
