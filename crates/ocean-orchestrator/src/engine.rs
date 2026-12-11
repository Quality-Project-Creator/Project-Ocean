//! The engine behind [`crate::Orchestrator`]: shared run state, the event bus,
//! persistence, cancellation and the per-attempt agent protocol.
//!
//! One attempt of a coder/docs task is: a kickoff message carrying the whole
//! contract and the eight-element briefing, short continuation probes until the
//! agent reports completion, the final-reply gate, then an independent
//! verification read through the strict `VERDICT:` grammar. Every layer has a
//! breaker so a run cannot spin: identical replies, identical blockers and
//! identical verification gaps each stop the task instead of retrying forever.
//!
//! A reply that carries a structured report block drives the loop instead of
//! the legacy markers: `ready` reaches the gate, `progress` keeps probing,
//! `blocked` goes through the blocker audit, `waiting` parks the task in the
//! Attention queue, `failed` fails it and `dropped` ends it quietly. A block
//! that is malformed is a protocol error that keeps the task probing.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use ocean_acp::{
    spawn, AcpError, AgentConnection, AgentSession, ClientOptions, PermissionDecision,
    PermissionPolicy, PermissionRecord, PromptOutcome,
};
use ocean_core::brief::{
    assert_prompt_fits, fit_brief, render_brief, Coverage, EvidenceBrief,
    MAX_VERIFICATION_BRIEF_CHARS,
};
use ocean_core::briefing::{render_briefing, Briefing};
use ocean_core::context::ProjectStore;
use ocean_core::domain::{
    AgentConfig, Attention, Project, Role, Task, TaskResult, TaskState, VerificationResult,
};
use ocean_core::events::Event;
use ocean_core::fingerprint::{gap_fingerprint, reply_fingerprint};
use ocean_core::lock::{FileLockManager, WriteLease};
use ocean_core::prompts::{
    coder_prompt, docs_prompt, extract_summary, orchestrator_prompt, parse_plan,
    reports_completion, verifier_prompt, CoderVars, DocsVars, OrchestratorVars, PlanTask,
    VerifierVars, BLOCKED_NUDGE, COMPLETION_MARKER, CONTINUATION_HINT, FINAL_REPLY_INSTRUCTION,
    REPEATED_REPLY_NUDGE, SCHEMA_RETRY_INSTRUCTION,
};
use ocean_core::registry::AgentRegistry;
use ocean_core::report::{parse_report, ReportState};
use ocean_core::verdict::{
    is_safety_refusal, parse_blocked, parse_progress, parse_role_mismatch, parse_verdict,
    ProgressReason, ProgressSignal, Verdict, SCHEMA_ERROR_ISSUE,
};
use serde_json::json;
use tokio::sync::{broadcast, watch, Mutex as AsyncMutex};
use tokio::task::{JoinHandle, JoinSet};
use uuid::Uuid;

use crate::types::{
    snake, AgentAssignment, AttentionPolicy, OrchestratorConfig, RunSnapshot, RunState, RunSummary,
    TaskReport, TaskSummary,
};

/// Depth of the event bus; a subscriber that falls this far behind loses the
/// oldest events and sees a `Lagged` error.
const EVENT_BUFFER: usize = 1024;

/// How long a cancelled turn is given to unwind before its future is dropped.
const CANCEL_GRACE: Duration = Duration::from_secs(2);

/// Characters of the task prompt the objective digest keeps; the verifier reads
/// the whole prompt through `VerifierVars::task` anyway.
const OBJECTIVE_DIGEST_CHARS: usize = 400;

/// Characters of the project context the briefing's "relevant facts" keeps; the
/// prompt renders the whole context in its own section.
const FACTS_CHARS: usize = 400;

/// Files above this size are compared by size and mtime only.
const MAX_HASHED_BYTES: u64 = 8 * 1024 * 1024;

/// What the brief says about the commands it cannot list.
const COMMANDS_OMISSION: &str =
    "commands: the client only forwards agent message chunks, so it observes no tool calls";

/// FNV-1a 64-bit offset basis.
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// FNV-1a 64-bit prime.
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// How many times one agent call is tried before its failure stands.
const TRANSIENT_ATTEMPTS: u32 = 3;
/// Wait before the first retry; it grows with every attempt.
const TRANSIENT_BACKOFF: Duration = Duration::from_millis(100);
/// Consecutive failures of one kind before they are reported as a system problem.
const SYSTEM_PROBLEM_LIMIT: u32 = 3;

/// What one attempt of a task ended with.
enum Outcome {
    Completed,
    /// Verification was not met and the retry budget allows another attempt.
    Retry,
    Cancelled,
    Failed(String),
    /// The agent asked a question only a person can answer; the task waits in
    /// the Attention queue.
    AwaitingHuman(Attention),
    /// The agent had nothing to do; the task ends quietly.
    Dropped(String),
}

/// What a worker reply asks the host to do next.
enum Turn {
    /// No report block: the legacy markers decide.
    Legacy,
    /// Still working, or a report block the grammar could not read.
    Progress,
    /// Done; the final-reply gate and the verifier follow.
    Ready,
    /// Cannot continue; the blocker text goes through the blocker audit.
    Blocked(String),
    /// One concrete question only a person can answer.
    Waiting(Attention),
    /// The task cannot be done.
    Failed(String),
    /// There was nothing to do.
    Dropped(String),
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

/// One observed file: enough to notice a change without keeping its content.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FileState {
    size: u64,
    modified: Option<SystemTime>,
    /// Content hash of a regular file small enough to read; `None` otherwise.
    hash: Option<u64>,
}

/// What the declared write paths looked like at one moment.
type Snapshot = BTreeMap<PathBuf, FileState>;

/// Everything a run mutates, behind one short-lived lock.
#[derive(Default)]
pub(crate) struct State {
    pub tasks: Vec<Task>,
    pub reasons: HashMap<Uuid, String>,
    pub started_at: HashMap<Uuid, DateTime<Utc>>,
    pub finished_at: HashMap<Uuid, DateTime<Utc>>,
    pub run_started_at: Option<DateTime<Utc>>,
    /// Files observed changing during the task's last attempt.
    pub changed_files: HashMap<Uuid, Vec<String>>,
    /// The task agent's own last reply.
    pub final_text: HashMap<Uuid, String>,
    /// Fingerprint of the last not-met gap set and how often it repeated.
    pub gap_streak: HashMap<Uuid, (String, u32)>,
    /// How many verifications in a row reported no substantive progress.
    pub no_progress_streak: HashMap<Uuid, u32>,
    /// The question a task is waiting on, while it is in the Attention queue.
    pub attention: HashMap<Uuid, Attention>,
    /// What a person answered, injected into the next attempt's briefing.
    pub answers: HashMap<Uuid, Vec<String>>,
    /// How often the same kind of agent failure followed itself, run-wide.
    pub failure_streak: Option<(&'static str, u32)>,
    pub reports: HashMap<Uuid, TaskReport>,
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
    /// How many of that connection's permission decisions are already logged.
    verifier_logged: AtomicUsize,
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
            verifier_logged: AtomicUsize::new(0),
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
            state.changed_files.clear();
            state.final_text.clear();
            state.gap_streak.clear();
            state.no_progress_streak.clear();
            state.attention.clear();
            state.answers.clear();
            state.failure_streak = None;
            state.reports.clear();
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
            self.error(
                Some(id),
                format!("cannot append to the session log: {err:#}"),
            );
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

    /// Park a task in the Attention queue: the question is a structured field
    /// of the agent's report, never something read out of its prose.
    fn park(&self, id: Uuid, attention: Attention) {
        self.set_state(id, TaskState::AwaitingHuman);
        self.log(
            id,
            json!({
                "kind": "attention",
                "question": attention.question,
                "question_for": attention.question_for,
            }),
        );
        self.emit(Event::Attention {
            task_id: id,
            question: attention.question.clone(),
            question_for: attention.question_for.clone(),
        });
        self.lock().attention.insert(id, attention);
    }

    /// The tasks a process without a run answers from: `.ocean/tasks.json`
    /// seeds the engine when it holds no tasks of its own. An engine that
    /// already holds tasks — a run of this process, finished or not — is left
    /// alone.
    pub(crate) fn seed(&self) -> Result<()> {
        if !self.lock().tasks.is_empty() {
            return Ok(());
        }
        let tasks = self
            .store
            .load_tasks()
            .with_context(|| format!("cannot read {}", self.store.tasks_path().display()))?;
        self.lock().tasks = tasks;
        Ok(())
    }

    /// Answer the question a parked task is waiting on. Only a task in
    /// `AwaitingHuman` accepts an answer; it goes back to `Queued`.
    pub(crate) fn answer(&self, id: Uuid, answer: &str) -> Result<()> {
        let task = self
            .task(id)
            .with_context(|| format!("task {id} is not part of this run"))?;
        if task.state != TaskState::AwaitingHuman {
            bail!("task {id} is not waiting for a person");
        }
        if answer.trim().is_empty() {
            bail!("the answer to task {id} is empty");
        }
        self.log(id, json!({"kind": "answer", "answer": answer}));
        {
            let mut state = self.lock();
            state.attention.remove(&id);
            state
                .answers
                .entry(id)
                .or_default()
                .push(answer.to_string());
        }
        self.set_state(id, TaskState::Queued);
        Ok(())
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
                "verdict": snake(&verdict.verdict),
                "passed": verdict.passed,
                "gaps": verdict.gaps,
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

    /// What a task that just became terminal hands back to its parent agent.
    fn report(&self, id: Uuid) -> Option<TaskReport> {
        let state = self.lock();
        let task = state.tasks.iter().find(|task| task.id == id)?;
        Some(TaskReport {
            run_status: snake(&task.state),
            requested_role: task.role,
            // ponytail: a task is never re-dispatched to another role, so both
            // roles are the same until the scheduler can reassign one.
            resolved_role: task.role,
            model_verdict: task.verification.as_ref().map(|verdict| verdict.verdict),
            file_change: state.changed_files.get(&id).cloned().unwrap_or_default(),
            final_text: state.final_text.get(&id).cloned().unwrap_or_default(),
            error_message: state.reasons.get(&id).cloned(),
        })
    }

    /// Publish the parent report of a terminal task, on the event bus and in
    /// its session log.
    fn emit_report(&self, id: Uuid) {
        let Some(report) = self.report(id) else {
            return;
        };
        let formatted = report.format();
        self.lock().reports.insert(id, report);
        self.log(id, json!({"kind": "task_report", "report": formatted}));
        self.emit(Event::TaskReport {
            task_id: id,
            report: formatted,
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
                    verdict: task.verification.as_ref().map(|verdict| verdict.verdict),
                    report: state.reports.get(&task.id).cloned(),
                    awaiting_human: task.state == TaskState::AwaitingHuman,
                    question: state
                        .attention
                        .get(&task.id)
                        .map(|attention| attention.question.clone()),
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
        let context = self
            .store
            .read_agents_md()
            .ok()
            .flatten()
            .unwrap_or_default();
        let prompt = match orchestrator_prompt(&OrchestratorVars {
            goal: goal.to_string(),
            project_context: context,
        }) {
            Ok(prompt) => prompt,
            Err(err) => {
                self.error(
                    None,
                    format!("cannot compose the orchestrator prompt: {err:#}"),
                );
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
        let connection = match self.race(self.open(&agent_id, Role::Orchestrator)).await {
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
        let outcome = self.race(self.retry(|| session.prompt(prompt))).await;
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
    /// until nothing is left to start and nothing is in flight. `gated` is
    /// false for the single task an answer resumed: a person asked for it, so
    /// it runs whatever the rest of the snapshot looks like.
    pub(crate) async fn run_batch(self: &Arc<Self>, ids: &[Uuid], gated: bool) {
        let mut in_flight: HashSet<Uuid> = HashSet::new();
        let mut running = JoinSet::new();
        while !self.cancel.is_cancelled() {
            if gated {
                self.fail_blocked(ids, &in_flight);
            }
            for id in self.ready(ids, &in_flight, gated) {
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
                        self.emit_report(id);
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
    fn ready(&self, ids: &[Uuid], in_flight: &HashSet<Uuid>, gated: bool) -> Vec<Uuid> {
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
            // A parked task waits for a person; the run never re-runs it.
            .filter(|task| task.state != TaskState::AwaitingHuman)
            .filter(|task| !gated || task.depends_on.iter().all(|id| completed.contains(id)))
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
                    (!blockers.is_empty()).then(|| {
                        (
                            task.id,
                            format!("dependency did not complete: {}", blockers.join(", ")),
                        )
                    })
                })
                .collect()
        };
        for (id, reason) in blocked {
            self.fail(id, reason);
            self.emit_report(id);
        }
    }

    /// Mark whatever never reached a terminal state and close the run. A task
    /// parked in the Attention queue stays parked: only a person moves it.
    pub(crate) async fn finish_run(&self) {
        let cancelled = self.cancel.is_cancelled();
        let unfinished: Vec<(Uuid, String)> = {
            let state = self.lock();
            state
                .tasks
                .iter()
                .filter(|task| !task.state.is_terminal())
                .filter(|task| task.state != TaskState::AwaitingHuman)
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
            self.emit_report(id);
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
        let outcome = if self.cancel.is_cancelled()
            && !matches!(
                outcome,
                Outcome::Completed | Outcome::AwaitingHuman(_) | Outcome::Dropped(_)
            ) {
            Outcome::Cancelled
        } else {
            outcome
        };
        match outcome {
            Outcome::Completed => self.set_state(id, TaskState::Completed),
            Outcome::Retry => self.set_state(id, TaskState::Queued),
            Outcome::Cancelled => self.cancel_task(id, "the run was cancelled"),
            Outcome::Failed(reason) => self.fail(id, reason),
            Outcome::AwaitingHuman(attention) => self.park(id, attention),
            // A dropped task ends quietly: terminal, with no error event.
            Outcome::Dropped(reason) => self.cancel_task(id, format!("dropped: {reason}")),
        }
        if self.task(id).is_some_and(|task| task.state.is_terminal()) {
            self.emit_report(id);
        }
    }

    /// Run one answered task on its own, outside a run, so a person gets
    /// progress without restarting the run. Every other task stays as it is.
    pub(crate) async fn resume(self: &Arc<Self>, id: Uuid) {
        self.set_run(RunState::Running);
        let reaper = self.spawn_reaper();
        self.run_batch(&[id], false).await;
        if let Some(reaper) = reaper {
            reaper.abort();
        }
        if let Some(connection) = self.verifier.lock().await.take() {
            connection.shutdown().await;
        }
        // The snapshot the answered task leaves behind is what `ocean status`
        // and the next process read.
        self.save(None);
        self.set_run(RunState::Idle);
    }

    /// `true` while a run is planning or executing.
    pub(crate) fn is_active(&self) -> bool {
        matches!(*self.run.borrow(), RunState::Planning | RunState::Running)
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

    /// A fresh process and a fresh session for one task attempt, wrapped in a
    /// before/after observation of the paths the task may write.
    async fn execute(&self, task: &Task, attempt: u32) -> Outcome {
        let agent_id = self.assignment.id_for(task.role).to_string();
        let connection = match check(self.race(self.open(&agent_id, task.role)).await) {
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
        let before = self.file_snapshot(&task.write_paths);
        let outcome = self
            .drive(task, &agent_id, &session, attempt, &before)
            .await;
        self.log_permissions(task.id, &connection.permission_decisions(), 0);
        // Re-observed after the whole attempt, so a task that never reached
        // verification still reports what it touched.
        let changed = self.observe(&before, task);
        self.lock().changed_files.insert(task.id, changed);
        connection.shutdown().await;
        outcome
    }

    /// The role prompt, the completion confirmation loop, the final-reply gate
    /// and verification.
    async fn drive(
        &self,
        task: &Task,
        agent_id: &str,
        session: &AgentSession,
        attempt: u32,
        before: &Snapshot,
    ) -> Outcome {
        // A verifier task is one prompt whose verdict is its outcome.
        if task.role == Role::Verifier {
            let prompt = match self.verification_prompt(task, "", &[], attempt) {
                Ok(prompt) => prompt,
                Err(outcome) => return outcome,
            };
            return match self
                .read_verdict(task, agent_id, session, &prompt, attempt)
                .await
            {
                Ok((verdict, _)) => {
                    self.lock().final_text.insert(task.id, verdict.raw.clone());
                    if verdict.verdict == Verdict::Pass {
                        Outcome::Completed
                    } else {
                        Outcome::Failed(format!(
                            "the verifier task rejected the work: {}",
                            verdict.gaps.join("; ")
                        ))
                    }
                }
                Err(outcome) => outcome,
            };
        }

        let prompt = match self.first_prompt(task) {
            Ok(prompt) => prompt,
            Err(err) => return Outcome::Failed(format!("cannot compose the role prompt: {err:#}")),
        };
        let mut text = match self
            .worker_turn(task, agent_id, session, &prompt, attempt)
            .await
        {
            Ok(text) => text,
            Err(outcome) => return outcome,
        };

        let mut probes = 0;
        let mut last_reply: Option<String> = None;
        let mut repeated = 0;
        let mut last_blocker: Option<String> = None;
        let mut blocked = 0;
        loop {
            let turn = self.read_turn(task.id, &text);
            // The blocked audit comes first: a safety refusal ends the task even
            // when the agent also claimed progress.
            let mut nudge_blocked = false;
            let blocker = match turn {
                Turn::Legacy => parse_blocked(&text),
                Turn::Blocked(ref blocker) => Some(blocker.clone()),
                // A report block wins over the legacy markers.
                _ => None,
            };
            if let Some(blocker) = blocker {
                if is_safety_refusal(&blocker) {
                    return Outcome::Failed(format!("blocked: {blocker}"));
                }
                let fingerprint = reply_fingerprint(&blocker);
                blocked = streak(last_blocker.as_deref(), blocked, &fingerprint);
                last_blocker = Some(fingerprint);
                if blocked >= self.config.blocked_turn_limit {
                    return Outcome::Failed(format!("blocked: {blocker}"));
                }
                nudge_blocked = true;
            } else {
                last_blocker = None;
                blocked = 0;
            }

            match turn {
                Turn::Ready => break,
                Turn::Legacy if reports_completion(&text) => break,
                Turn::Failed(summary) => {
                    self.record_result(task.id, &text, false, probes);
                    return Outcome::Failed(format!("failed: {summary}"));
                }
                Turn::Dropped(summary) => {
                    self.record_result(task.id, &text, false, probes);
                    return Outcome::Dropped(summary);
                }
                Turn::Waiting(attention) => match self.config.attention_policy {
                    AttentionPolicy::Wait => {
                        self.record_result(task.id, &text, false, probes);
                        return Outcome::AwaitingHuman(attention);
                    }
                    AttentionPolicy::Fail => {
                        return Outcome::Failed(format!("blocked: {}", attention.question));
                    }
                    // Unattended: the agent keeps going, as if it had reported
                    // progress.
                    AttentionPolicy::Continue => {}
                },
                Turn::Legacy | Turn::Progress | Turn::Blocked(_) => {}
            }

            let fingerprint = reply_fingerprint(&text);
            repeated = streak(last_reply.as_deref(), repeated, &fingerprint);
            let repeated_now = repeated > 1;
            last_reply = Some(fingerprint);
            if repeated >= self.config.repeated_reply_limit {
                return Outcome::Failed("paused(no_progress_after_completion_claim)".to_string());
            }

            if probes >= self.config.max_probes {
                self.record_result(task.id, &text, false, probes);
                return Outcome::Failed(format!(
                    "the agent did not report completion after {probes} status probe(s)"
                ));
            }
            self.set_state(task.id, TaskState::AwaitingCompletion);
            if self
                .race(tokio::time::sleep(self.config.probe_interval))
                .await
                .is_none()
            {
                return Outcome::Cancelled;
            }
            probes += 1;
            let probe = probe_message(repeated_now, nudge_blocked);
            text = match self
                .worker_turn(task, agent_id, session, &probe, attempt)
                .await
            {
                Ok(text) => text,
                Err(outcome) => return outcome,
            };
        }

        let summary = extract_summary(&text).unwrap_or_else(|| text.clone());
        self.record_result(task.id, &text, true, probes);

        // Final-reply gate: the completion proposal is accepted, so the agent
        // writes its hand-over without tools and without claiming verification.
        let mut final_text = match self
            .worker_turn(task, agent_id, session, FINAL_REPLY_INSTRUCTION, attempt)
            .await
        {
            Ok(text) => text,
            Err(outcome) => return outcome,
        };
        if final_text.trim().is_empty() {
            final_text = match self
                .worker_turn(task, agent_id, session, FINAL_REPLY_INSTRUCTION, attempt)
                .await
            {
                Ok(text) => text,
                Err(outcome) => return outcome,
            };
        }
        self.log(
            task.id,
            json!({"kind": "final_reply", "attempt": attempt, "text": final_text}),
        );
        // An empty final reply must not erase the completion report from what
        // the parent agent gets back.
        let recorded = if final_text.trim().is_empty() {
            text.clone()
        } else {
            final_text.clone()
        };
        self.lock().final_text.insert(task.id, recorded);
        let claim = if final_text.trim().is_empty() {
            summary
        } else {
            final_text
        };

        let changed = self.observe(before, task);
        self.lock().changed_files.insert(task.id, changed.clone());
        if !self.config.verify {
            return Outcome::Completed;
        }
        self.set_state(task.id, TaskState::Verifying);
        match self.verify(task, &claim, &changed, attempt).await {
            Ok((verdict, progress)) => self.after_verdict(task, &verdict, progress, attempt),
            Err(outcome) => outcome,
        }
    }

    /// Read a worker reply: a report block wins over the legacy markers, a
    /// reply without one leaves them in charge, and a block the grammar cannot
    /// read is a protocol error that keeps the task probing.
    fn read_turn(&self, id: Uuid, text: &str) -> Turn {
        match parse_report(text) {
            Ok(None) => Turn::Legacy,
            Ok(Some(report)) => match report.state {
                ReportState::Progress => Turn::Progress,
                ReportState::Ready => Turn::Ready,
                ReportState::Blocked => {
                    Turn::Blocked(parse_blocked(text).unwrap_or(report.summary))
                }
                ReportState::Waiting => Turn::Waiting(Attention {
                    task_id: id,
                    // The grammar guarantees a question for `waiting`.
                    question: report.question.unwrap_or_default(),
                    question_for: report.question_for,
                }),
                ReportState::Failed => Turn::Failed(report.summary),
                ReportState::Dropped => Turn::Dropped(report.summary),
            },
            Err(err) => {
                self.log(
                    id,
                    json!({"kind": "error", "message": format!("malformed report block: {err}")}),
                );
                Turn::Progress
            }
        }
    }

    /// Where a verdict that was read without an error takes the task.
    fn after_verdict(
        &self,
        task: &Task,
        verdict: &VerificationResult,
        progress: Option<ProgressSignal>,
        attempt: u32,
    ) -> Outcome {
        // Work that drifted from the objective is never accepted, whatever the
        // verdict says.
        if progress.is_some_and(|signal| signal.reason == Some(ProgressReason::Drifted)) {
            return Outcome::Failed("drifted_from_objective".to_string());
        }
        match verdict.verdict {
            Verdict::Pass => Outcome::Completed,
            // The verifier was asked twice and still could not answer in the
            // grammar; re-running the coder would not fix the verifier.
            Verdict::SchemaError => Outcome::Failed(format!(
                "the verification verdict could not be parsed after one retry: {SCHEMA_ERROR_ISSUE}"
            )),
            Verdict::Fail | Verdict::Partial => {
                if let Some(signal) = progress {
                    let count = if signal.progressed {
                        0
                    } else {
                        self.no_progress(task.id) + 1
                    };
                    self.lock().no_progress_streak.insert(task.id, count);
                    if count >= self.config.no_progress_limit {
                        return Outcome::Failed("paused(no_substantive_progress)".to_string());
                    }
                }
                let fingerprint = gap_fingerprint(&verdict.gaps);
                let (previous, count) = self
                    .lock()
                    .gap_streak
                    .get(&task.id)
                    .cloned()
                    .unwrap_or_default();
                let count = streak(Some(&previous), count, &fingerprint);
                self.lock().gap_streak.insert(task.id, (fingerprint, count));
                if count >= self.config.repeated_not_met_limit {
                    return Outcome::Failed("paused(no_progress)".to_string());
                }
                if attempt < task.max_attempts {
                    Outcome::Retry
                } else {
                    Outcome::Failed(format!(
                        "verification failed after {attempt} attempt(s): {}",
                        verdict.gaps.join("; ")
                    ))
                }
            }
        }
    }

    /// How many verifications in a row reported no substantive progress. A
    /// missing or unreadable signal neither counts nor resets the streak.
    fn no_progress(&self, id: Uuid) -> u32 {
        self.lock()
            .no_progress_streak
            .get(&id)
            .copied()
            .unwrap_or_default()
    }

    /// Hand a task that reported completion to the independent verifier.
    async fn verify(
        &self,
        task: &Task,
        claim: &str,
        changed_files: &[String],
        attempt: u32,
    ) -> Result<(VerificationResult, Option<ProgressSignal>), Outcome> {
        let connection = self.verifier().await?;
        let agent_id = connection.agent_id().to_string();
        let session = check(self.race(self.session(&connection, &agent_id)).await)?;
        let prompt = self.verification_prompt(task, claim, changed_files, attempt)?;
        let verdict = self
            .read_verdict(task, &agent_id, &session, &prompt, attempt)
            .await?;
        let decisions = connection.permission_decisions();
        self.log_permissions(
            task.id,
            &decisions,
            self.verifier_logged.load(Ordering::SeqCst),
        );
        self.verifier_logged
            .store(decisions.len(), Ordering::SeqCst);
        Ok(verdict)
    }

    /// Prompt the verifier session once, retry it exactly once when its reply
    /// carried no parseable verdict, and record what the grammar made of it.
    /// The progress signal comes from the reply the verdict was read from.
    async fn read_verdict(
        &self,
        task: &Task,
        agent_id: &str,
        session: &AgentSession,
        prompt: &str,
        attempt: u32,
    ) -> Result<(VerificationResult, Option<ProgressSignal>), Outcome> {
        let reply = self.turn(task, agent_id, session, prompt, attempt).await?;
        if let Some(reason) = parse_role_mismatch(&reply) {
            return Err(Outcome::Failed(format!("role_mismatch: {reason}")));
        }
        let mut parsed = parse_verdict(&reply);
        let mut progress = parse_progress(&reply);
        if parsed.verdict == Verdict::SchemaError {
            let retry = self
                .turn(task, agent_id, session, SCHEMA_RETRY_INSTRUCTION, attempt)
                .await?;
            if let Some(reason) = parse_role_mismatch(&retry) {
                return Err(Outcome::Failed(format!("role_mismatch: {reason}")));
            }
            parsed = parse_verdict(&retry);
            progress = parse_progress(&retry);
        }
        let verdict = VerificationResult::from_parsed(parsed);
        self.record_verification(task.id, &verdict);
        Ok((verdict, progress))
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
        let connection = check(self.race(self.open(&agent_id, Role::Verifier)).await)?;
        self.verifier_logged.store(0, Ordering::SeqCst);
        *slot = Some(connection.clone());
        Ok(connection)
    }

    /// One prompt turn of the task's own agent: streamed as events, logged, and
    /// remembered as the task's final text.
    async fn worker_turn(
        &self,
        task: &Task,
        agent_id: &str,
        session: &AgentSession,
        text: &str,
        attempt: u32,
    ) -> Result<String, Outcome> {
        let reply = self.turn(task, agent_id, session, text, attempt).await?;
        self.lock().final_text.insert(task.id, reply.clone());
        Ok(reply)
    }

    /// One prompt turn: stream the agent's chunks as events, log prompt and
    /// reply, and give up as soon as the run is cancelled. A transient failure
    /// is tried again with a growing backoff.
    async fn turn(
        &self,
        task: &Task,
        agent_id: &str,
        session: &AgentSession,
        text: &str,
        attempt: u32,
    ) -> Result<String, Outcome> {
        let mut tries = 0;
        let outcome = loop {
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
            match self.prompt_once(task.id, session, text).await {
                Some(Ok(outcome)) => break outcome,
                Some(Err(error)) => {
                    self.note_failure(&error);
                    if !retryable(&error, tries) {
                        return Err(Outcome::Failed(error.to_string()));
                    }
                    tries += 1;
                    // The agent may still be working on the turn that failed.
                    let _ = session.cancel().await;
                    if self
                        .race(tokio::time::sleep(TRANSIENT_BACKOFF * tries))
                        .await
                        .is_none()
                    {
                        return Err(Outcome::Cancelled);
                    }
                }
                None => return Err(Outcome::Cancelled),
            }
        };
        self.note_success();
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

    /// One `session/prompt` turn: stream the agent's chunks as events and give
    /// up as soon as the run is cancelled. `None` means the run was cancelled.
    async fn prompt_once(
        &self,
        task_id: Uuid,
        session: &AgentSession,
        text: &str,
    ) -> Option<Result<PromptOutcome, AcpError>> {
        // Subscribed before prompting, so no chunk of this turn is missed.
        let mut updates = session.subscribe();
        let mut prompt = std::pin::pin!(session.prompt(text));
        let mut closed = false;
        let result = loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => break None,
                update = updates.recv(), if !closed => match update {
                    Some(update) => self.emit(update.to_event(task_id)),
                    None => closed = true,
                },
                result = &mut prompt => break Some(result),
            }
        };
        let Some(result) = result else {
            let _ = session.cancel().await;
            let _ = tokio::time::timeout(CANCEL_GRACE, prompt).await;
            return None;
        };
        while let Ok(update) = updates.try_recv() {
            self.emit(update.to_event(task_id));
        }
        Some(result)
    }

    /// Count one failed agent call; the same kind three times in a row is
    /// reported as a system problem, so a single hiccup stays quiet.
    fn note_failure(&self, error: &AcpError) {
        let count = {
            let mut state = self.lock();
            let count = match state.failure_streak {
                Some((kind, count)) if kind == error.kind() => count + 1,
                _ => 1,
            };
            state.failure_streak = Some((error.kind(), count));
            count
        };
        if count >= SYSTEM_PROBLEM_LIMIT {
            self.error(
                None,
                format!(
                    "system problem: agent failures of kind `{}` happened {count} times in a row: {error}",
                    error.kind()
                ),
            );
        }
    }

    /// A call that worked ends the streak of failures.
    fn note_success(&self) {
        self.lock().failure_streak = None;
    }

    // ----- agents and prompts ---------------------------------------------

    async fn open(&self, agent_id: &str, role: Role) -> Result<AgentConnection> {
        let config = self.agent_config(agent_id)?;
        self.retry(|| spawn(&config, &self.project.root, self.client_options(role)))
            .await
            .with_context(|| format!("cannot start agent `{agent_id}`"))
    }

    async fn session(&self, connection: &AgentConnection, agent_id: &str) -> Result<AgentSession> {
        self.retry(|| connection.new_session(&self.project.root))
            .await
            .with_context(|| format!("agent `{agent_id}` cannot open a session"))
    }

    /// Run `call` until it succeeds, retrying a transient failure with a
    /// growing backoff; a failure that is not transient ends the call at once.
    async fn retry<T, F, Fut>(&self, mut call: F) -> Result<T, AcpError>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<T, AcpError>>,
    {
        let mut tries = 0;
        loop {
            match call().await {
                Ok(value) => {
                    self.note_success();
                    return Ok(value);
                }
                Err(error) => {
                    self.note_failure(&error);
                    if !retryable(&error, tries) {
                        return Err(error);
                    }
                    tries += 1;
                    tokio::time::sleep(TRANSIENT_BACKOFF * tries).await;
                }
            }
        }
    }

    /// Every connection runs under the tool ceiling of the role it plays, so a
    /// verifier session can never be granted a write.
    fn client_options(&self, role: Role) -> ClientOptions {
        ClientOptions {
            initialize_timeout: self.config.initialize_timeout,
            prompt_timeout: self.config.prompt_timeout,
            permission_policy: PermissionPolicy::Ceiling(role),
        }
    }

    /// Log the connection's permission decisions from `logged` onwards, so a
    /// shared verifier connection does not repeat what it already reported.
    fn log_permissions(&self, id: Uuid, decisions: &[PermissionRecord], logged: usize) {
        for record in decisions.iter().skip(logged) {
            let mut entry = json!({
                "kind": "permission",
                "agent_id": record.request.agent_id,
                "session_id": record.request.session_id,
                "tool_call": record.request.tool_call,
                "decision": decision_label(&record.decision),
                "selected": record.selected,
                "reason": record.reason,
            });
            // The UI and the CLI read the tool name and the exact arguments out
            // of this entry; a request that carried neither keeps the old shape.
            if let Some(entry) = entry.as_object_mut() {
                if let Some(tool_name) = &record.tool_name {
                    entry.insert("tool_name".to_string(), json!(tool_name));
                }
                if let Some(arguments) = &record.arguments {
                    entry.insert("arguments".to_string(), json!(arguments));
                }
            }
            self.log(id, entry);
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
                anyhow::anyhow!(
                    "agent `{agent_id}` is configured neither in the project nor in the registry"
                )
            })
    }

    fn first_prompt(&self, task: &Task) -> Result<String> {
        let project_context = self.project_context(&task.write_paths);
        let write_paths = self.relative_paths(&task.write_paths);
        let briefing = render_briefing(&self.briefing(task, &project_context));
        // A truncated briefing is read back from the task's own session log,
        // which holds the whole kickoff prompt.
        let task_id = self
            .relative(&self.store.session_path(task.id))
            .display()
            .to_string();
        match task.role {
            Role::Coder => coder_prompt(&CoderVars {
                task_id,
                title: task.title.clone(),
                task: task.prompt.clone(),
                write_paths,
                briefing,
                project_context,
                prior_issues: self.prior_issues(task.id),
            }),
            Role::Docs => docs_prompt(&DocsVars {
                task_id,
                title: task.title.clone(),
                task: task.prompt.clone(),
                write_paths,
                briefing,
                project_context,
            }),
            Role::Verifier | Role::Orchestrator => {
                bail!(
                    "a task cannot be dispatched with the {role:?} role prompt",
                    role = task.role
                )
            }
        }
    }

    /// The eight elements a child agent needs, since it inherits no context.
    fn briefing(&self, task: &Task, project_context: &str) -> Briefing {
        let gaps = self.prior_issues(task.id);
        let mut facts = truncate(project_context, FACTS_CHARS);
        // A resumed task does not remember what it asked, so the answers a
        // person gave ride along with the facts.
        for answer in self.answers(task.id) {
            facts.push_str(&format!(
                "\n人的回答（针对你先前的提问，必须据此推进）：{answer}"
            ));
        }
        Briefing {
            objective: task.title.clone(),
            why: task.prompt.clone(),
            facts,
            ruled_out: if gaps.is_empty() {
                String::new()
            } else {
                format!(
                    "上一轮校验指出的缺口（已经试过、不要重走同一条路）：\n{}",
                    gaps.iter()
                        .map(|gap| format!("- {gap}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                )
            },
            scope_and_ownership: self.relative_paths(&task.write_paths),
            constraints: "无人值守：没有人会回答你的问题，不得请求确认或等待人类回复；所有命令必须非交互运行；\
                          不得执行 git 写命令（add / commit / push / reset）；角色工具天花板：子代理不得再委派或创建任务。"
                .to_string(),
            out_of_scope: "写路径之外的一切文件一律只读；不得顺手清理无关代码；不得改写 `.ocean/` 下宿主维护的文件。"
                .to_string(),
            deliverable: format!(
                "在声明的写路径内完成「{}」：代码改动、必要的测试，以及受影响的 Tier A 索引（AGENTS.md / INDEX.md / 文件头）。",
                task.title
            ),
            acceptance: format!(
                "最后一行以 {COMPLETION_MARKER} 开头上报完成；随后由独立校验智能体按需求逐条审计，未通过会带着缺口回到你这里重试。"
            ),
            response_format: "简洁交接：改了什么、证据在哪里、没做什么与没验证什么；不超过 200 字，不要复述上下文。"
                .to_string(),
        }
    }

    /// The bounded evidence index and the verifier prompt built around it.
    fn verification_prompt(
        &self,
        task: &Task,
        claim: &str,
        changed_files: &[String],
        attempt: u32,
    ) -> Result<String, Outcome> {
        let messages = self.session_messages(task.id, attempt);
        let brief = EvidenceBrief {
            objective_digest: format!(
                "{}\n{}",
                task.title,
                truncate(&task.prompt, OBJECTIVE_DIGEST_CHARS)
            ),
            claim: claim.to_string(),
            changed_files: changed_files.to_vec(),
            commands: Vec::new(),
            baseline_ref: None,
            recent_tail: messages
                .iter()
                .rev()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
            coverage: Coverage {
                source_message_count: messages.len(),
                omitted_content: vec![COMMANDS_OMISSION.to_string()],
                ..Coverage::default()
            },
        };
        let brief = fit_brief(brief, MAX_VERIFICATION_BRIEF_CHARS).map_err(|err| {
            Outcome::Failed(format!("the verification brief exceeds the limit: {err}"))
        })?;
        // `render_brief` escapes every value, so no sub-agent reply can forge a
        // block boundary inside the prompt.
        let prompt = verifier_prompt(&VerifierVars {
            title: task.title.clone(),
            task: task.prompt.clone(),
            write_paths: self.relative_paths(&task.write_paths),
            brief: render_brief(&brief),
            project_context: self.project_context(&task.write_paths),
        })
        .map_err(|err| Outcome::Failed(format!("cannot compose the verifier prompt: {err:#}")))?;
        assert_prompt_fits(&prompt).map_err(|err| {
            Outcome::Failed(format!("the verification brief exceeds the limit: {err}"))
        })?;
        Ok(prompt)
    }

    /// The audited session's replies, read back from its JSONL log.
    fn session_messages(&self, id: Uuid, attempt: u32) -> Vec<String> {
        let Ok(raw) = std::fs::read_to_string(self.store.session_path(id)) else {
            return Vec::new();
        };
        raw.lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|entry| {
                entry["kind"] == "reply" && entry["attempt"].as_u64() == Some(u64::from(attempt))
            })
            .map(|entry| entry["text"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    /// Gaps the last verification handed back; empty on the first attempt.
    fn prior_issues(&self, id: Uuid) -> Vec<String> {
        self.lock()
            .tasks
            .iter()
            .find(|task| task.id == id)
            .and_then(|task| task.verification.as_ref())
            .map(|verdict| verdict.gaps.clone())
            .unwrap_or_default()
    }

    /// What a person answered for this task, oldest first.
    fn answers(&self, id: Uuid) -> Vec<String> {
        self.lock().answers.get(&id).cloned().unwrap_or_default()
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
        path.strip_prefix(&self.project.root)
            .unwrap_or(path)
            .to_path_buf()
    }

    /// Declared write paths may be relative to the project root, and the
    /// observation runs in the orchestrator's own working directory.
    fn absolute(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.project.root.join(path)
        }
    }

    // ----- file change observation ----------------------------------------

    /// Best-effort observation of the paths a task declared: existence, size,
    /// mtime and a content hash, recursing into directories.
    fn file_snapshot(&self, paths: &[PathBuf]) -> Snapshot {
        let mut out = Snapshot::new();
        for path in paths {
            self.walk(&self.absolute(path), &mut out);
        }
        out
    }

    fn walk(&self, path: &Path, out: &mut Snapshot) {
        let Ok(metadata) = std::fs::metadata(path) else {
            return;
        };
        let modified = metadata.modified().ok();
        if metadata.is_dir() {
            out.insert(
                path.to_path_buf(),
                FileState {
                    size: metadata.len(),
                    modified,
                    hash: None,
                },
            );
            if let Ok(entries) = std::fs::read_dir(path) {
                for entry in entries.flatten() {
                    self.walk(&entry.path(), out);
                }
            }
            return;
        }
        if !metadata.is_file() {
            return;
        }
        // ponytail: a huge file is compared by size and mtime only; hash it in
        // chunks if a project ever writes multi-gigabyte declared paths.
        let hash = (metadata.len() <= MAX_HASHED_BYTES)
            .then(|| std::fs::read(path).map(|bytes| fnv1a64(&bytes)).ok())
            .flatten();
        out.insert(
            path.to_path_buf(),
            FileState {
                size: metadata.len(),
                modified,
                hash,
            },
        );
    }

    /// Relative paths created, modified or deleted since `before`.
    fn observe(&self, before: &Snapshot, task: &Task) -> Vec<String> {
        let after = self.file_snapshot(&task.write_paths);
        let mut changed = BTreeSet::new();
        for (path, state) in &after {
            if before.get(path) != Some(state) {
                changed.insert(self.relative(path).display().to_string());
            }
        }
        for path in before.keys() {
            if !after.contains_key(path) {
                changed.insert(self.relative(path).display().to_string());
            }
        }
        changed.into_iter().collect()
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

/// Consecutive identical fingerprints, counting the one just seen: a different
/// fingerprint starts a new streak.
fn streak(previous: Option<&str>, count: u32, fingerprint: &str) -> u32 {
    match previous {
        Some(previous) if previous == fingerprint => count + 1,
        _ => 1,
    }
}

/// Whether a failed agent call may be tried again: transient trouble only, and
/// never a launch that failed, up to [`TRANSIENT_ATTEMPTS`] tries in total.
fn retryable(error: &AcpError, tries: u32) -> bool {
    error.is_transient() && error.kind() != "spawn" && tries + 1 < TRANSIENT_ATTEMPTS
}

/// A follow-up probe: one continuation hint, plus the nudge the latest reply
/// earned. It carries neither the verdict schema nor the final-reply marker, so
/// a work turn can never be mistaken for an audit or for the gate.
fn probe_message(repeated: bool, blocked: bool) -> String {
    let mut message = CONTINUATION_HINT.to_string();
    if repeated {
        message.push('\n');
        message.push_str(REPEATED_REPLY_NUDGE);
    }
    if blocked {
        message.push('\n');
        message.push_str(BLOCKED_NUDGE);
    }
    message
}

fn decision_label(decision: &PermissionDecision) -> String {
    match decision {
        PermissionDecision::Allow => "allow".to_string(),
        PermissionDecision::Deny => "deny".to_string(),
        PermissionDecision::Select(id) => format!("select:{id}"),
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(FNV_OFFSET_BASIS, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(FNV_PRIME)
    })
}

/// Turn a raced `Option<Result<T>>` into the attempt's own error type.
fn check<T>(result: Option<Result<T>>) -> Result<T, Outcome> {
    match result {
        Some(Ok(value)) => Ok(value),
        Some(Err(err)) => Err(Outcome::Failed(format!("{err:#}"))),
        None => Err(Outcome::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_identical_fingerprint_grows_a_streak() {
        let mut last = None;
        let mut count = 0;
        for (fingerprint, expected) in [("a", 1), ("a", 2), ("a", 3), ("b", 1), ("b", 2), ("a", 1)]
        {
            count = streak(last.as_deref(), count, fingerprint);
            last = Some(fingerprint.to_string());
            assert_eq!(count, expected, "{fingerprint}");
        }
    }

    #[test]
    fn a_probe_carries_only_the_hint_and_the_nudges_it_earned() {
        assert_eq!(probe_message(false, false), CONTINUATION_HINT);
        let repeated = probe_message(true, false);
        assert!(repeated.starts_with(CONTINUATION_HINT));
        assert!(repeated.contains(REPEATED_REPLY_NUDGE));
        assert!(!repeated.contains(BLOCKED_NUDGE));
        let both = probe_message(true, true);
        assert!(both.contains(REPEATED_REPLY_NUDGE) && both.contains(BLOCKED_NUDGE));
        for message in [repeated, both] {
            assert!(!message.contains(ocean_core::prompts::VERDICT_SCHEMA));
            assert!(!message.contains(ocean_core::prompts::FINAL_REPLY_MARKER));
            assert!(!message.contains(ocean_core::report::REPORT_MARKER));
            assert!(!message.contains(ocean_core::verdict::PROGRESS_MARKER));
        }
    }

    #[test]
    fn only_a_transient_failure_is_tried_again_and_a_failed_launch_never_is() {
        let launch = AcpError::Spawn {
            agent_id: "a".to_string(),
            command: "agent".to_string(),
            source: std::io::Error::other("connection refused"),
        };
        assert!(!retryable(&launch, 0), "a failed launch is never retried");

        let timeout = AcpError::Timeout {
            agent_id: "a".to_string(),
            method: "session/prompt",
            session_id: None,
            timeout: Duration::from_secs(1),
        };
        assert!(retryable(&timeout, 0));
        assert!(retryable(&timeout, 1));
        assert!(!retryable(&timeout, 2), "three tries in total");

        let cancelled = AcpError::Cancelled {
            agent_id: "a".to_string(),
            method: "session/prompt",
            session_id: None,
        };
        assert!(!retryable(&cancelled, 0));
    }
}
