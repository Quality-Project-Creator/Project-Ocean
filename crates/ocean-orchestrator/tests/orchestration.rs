//! End-to-end orchestration against the real `ocean-mock-agent` binary and a
//! scripted agent that asks for a write permission.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use ocean_core::context::ProjectStore;
use ocean_core::domain::{AgentConfig, Project, Role, Task, TaskState};
use ocean_core::events::Event;
use ocean_core::prompts::{
    BLOCKED_NUDGE, COMPLETION_MARKER, CONTINUATION_HINT, FINAL_REPLY_MARKER, RECOVERY_NOTE,
    REPEATED_REPLY_NUDGE, SCHEMA_RETRY_INSTRUCTION,
};
use ocean_core::registry::AgentRegistry;
use ocean_core::verdict::Verdict;
use ocean_orchestrator::{
    AgentAssignment, AttentionPolicy, Orchestrator, OrchestratorConfig, RunState, RunSummary,
    FILE_CHANGE_LIMITATIONS,
};
use serde_json::Value;
use tokio::sync::broadcast;
use uuid::Uuid;

/// `target/<profile>`, derived from this test binary's own path.
fn target_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    exe.parent()
        .and_then(Path::parent)
        .expect("target/<profile>/deps")
        .to_path_buf()
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

/// The mock agent, built once if the binary is missing.
fn mock_agent() -> PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let binary = target_dir().join("ocean-mock-agent");
            if !binary.exists() {
                let status = Command::new(env!("CARGO"))
                    .args(["build", "-p", "ocean-mock-agent"])
                    .current_dir(workspace_root())
                    .status();
                assert!(
                    status.is_ok_and(|status| status.success()),
                    "cannot build ocean-mock-agent"
                );
            }
            assert!(
                binary.exists(),
                "{} is missing after the build",
                binary.display()
            );
            binary
        })
        .clone()
}

/// The example agent that requests a write permission on every prompt turn.
fn permission_agent() -> PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let binary = target_dir().join("examples").join("permission_agent");
            if !binary.exists() {
                let status = Command::new(env!("CARGO"))
                    .args([
                        "build",
                        "-p",
                        "ocean-orchestrator",
                        "--example",
                        "permission_agent",
                    ])
                    .current_dir(workspace_root())
                    .status();
                assert!(
                    status.is_ok_and(|status| status.success()),
                    "cannot build the permission agent"
                );
            }
            assert!(
                binary.exists(),
                "{} is missing after the build",
                binary.display()
            );
            binary
        })
        .clone()
}

fn agent(id: &str) -> AgentConfig {
    AgentConfig::new(id, "Mock agent", mock_agent().to_string_lossy())
}

/// A mock agent whose prompts without directives fall back to `directives`.
fn agent_with(id: &str, directives: &str) -> AgentConfig {
    let mut config = agent(id);
    config
        .env
        .insert("OCEAN_MOCK_DIRECTIVES".to_string(), directives.to_string());
    config
}

fn permission_agent_config(id: &str) -> AgentConfig {
    AgentConfig::new(id, "Permission agent", permission_agent().to_string_lossy())
}

/// A temp project with `.ocean/` initialised; removed on drop.
struct Fixture {
    root: PathBuf,
    project: Project,
    store: ProjectStore,
    registry: AgentRegistry,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn fixture_with(name: &str, agents: Vec<AgentConfig>) -> Fixture {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "ocean-orchestrator-{name}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&root).expect("project directory");
    let mut project = Project::new("Test", &root);
    project.agents = agents;
    let store = ProjectStore::new(&root);
    store.init(&project).expect("init .ocean");
    let registry = AgentRegistry::load(Some(root.join("agents.toml"))).expect("registry");
    Fixture {
        root,
        project,
        store,
        registry,
    }
}

fn fixture(name: &str) -> Fixture {
    fixture_with(name, vec![agent("mock")])
}

/// A worker and a verifier on two processes, so the verifier can be scripted
/// without turning the worker's own prompts into audit requests: a `MOCK:`
/// verification directive makes *every* prompt answer with a verdict.
fn split_fixture(name: &str, worker_directives: &str, verifier_directives: &str) -> Fixture {
    fixture_with(
        name,
        vec![
            agent_with("coder", worker_directives),
            agent_with("verifier", verifier_directives),
        ],
    )
}

fn split_assignment() -> AgentAssignment {
    AgentAssignment {
        orchestrator: "coder".to_string(),
        coder: "coder".to_string(),
        verifier: "verifier".to_string(),
    }
}

fn config() -> OrchestratorConfig {
    OrchestratorConfig {
        concurrency: 4,
        probe_interval: Duration::from_millis(5),
        max_probes: 3,
        initialize_timeout: Duration::from_secs(5),
        prompt_timeout: Duration::from_secs(5),
        verify: true,
        lock_ttl: None,
        repeated_not_met_limit: 5,
        repeated_reply_limit: 3,
        blocked_turn_limit: 3,
        no_progress_limit: 2,
        attention_policy: AttentionPolicy::Wait,
    }
}

fn orchestrator(
    fixture: &Fixture,
    config: OrchestratorConfig,
    assignment: AgentAssignment,
) -> Orchestrator {
    Orchestrator::new(
        fixture.project.clone(),
        fixture.store.clone(),
        fixture.registry.clone(),
        config,
        assignment,
    )
}

fn drain(rx: &mut broadcast::Receiver<Event>) -> Vec<Event> {
    let mut events = Vec::new();
    while let Ok(event) = rx.try_recv() {
        events.push(event);
    }
    events
}

fn session_entries(store: &ProjectStore, id: Uuid) -> Vec<Value> {
    fs::read_to_string(store.session_path(id))
        .expect("session log")
        .lines()
        .map(|line| serde_json::from_str(line).expect("one JSON object per line"))
        .collect()
}

/// The arguments a logged permission entry recorded, parsed back from the JSON
/// text the session log keeps them as, so key order cannot make it flaky.
fn arguments_of(entry: &Value) -> Value {
    serde_json::from_str(entry["arguments"].as_str().expect("arguments as JSON text"))
        .expect("the arguments are JSON")
}

/// Every prompt one agent sent to a task, in order.
fn prompts(store: &ProjectStore, id: Uuid, agent_id: &str) -> Vec<String> {
    session_entries(store, id)
        .into_iter()
        .filter(|entry| entry["kind"] == "prompt" && entry["agent_id"] == agent_id)
        .map(|entry| entry["text"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The prompts one agent sent during one attempt.
fn prompts_in(store: &ProjectStore, id: Uuid, agent_id: &str, attempt: u32) -> Vec<String> {
    session_entries(store, id)
        .into_iter()
        .filter(|entry| {
            entry["kind"] == "prompt"
                && entry["agent_id"] == agent_id
                && entry["attempt"].as_u64() == Some(u64::from(attempt))
        })
        .map(|entry| entry["text"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// Every reply of one attempt, whatever agent produced it.
fn replies(store: &ProjectStore, id: Uuid, attempt: u32) -> Vec<String> {
    session_entries(store, id)
        .into_iter()
        .filter(|entry| {
            entry["kind"] == "reply" && entry["attempt"].as_u64() == Some(u64::from(attempt))
        })
        .map(|entry| entry["text"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn window(summary: &RunSummary, index: usize) -> (DateTime<Utc>, DateTime<Utc>) {
    let task = &summary.tasks[index];
    (
        task.started_at.expect("the task started"),
        task.finished_at.expect("the task finished"),
    )
}

/// How many of `windows` were open at the busiest moment.
fn peak_overlap(windows: &[(DateTime<Utc>, DateTime<Utc>)]) -> usize {
    windows
        .iter()
        .map(|&(start, _)| {
            windows
                .iter()
                .filter(|&&(other_start, other_end)| other_start <= start && start < other_end)
                .count()
        })
        .max()
        .unwrap_or_default()
}

fn coder_task(title: &str, prompt: &str, path: &str) -> Task {
    let mut task = Task::new(title, prompt, Role::Coder);
    task.write_paths = vec![PathBuf::from(path)];
    task
}

fn reason_of(summary: &RunSummary, index: usize) -> String {
    summary.tasks[index]
        .reason
        .clone()
        .unwrap_or_else(|| panic!("task {index} has no reason"))
}

#[tokio::test]
async fn an_unusable_planner_reply_falls_back_to_a_single_coder_task() {
    let fixture = fixture("plan-fallback");
    let orchestrator = orchestrator(&fixture, config(), AgentAssignment::single("mock"));
    let goal = "MOCK:echo=I could not decide how to split this goal.";

    let tasks = orchestrator.plan(goal).await;

    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].role, Role::Coder);
    assert_eq!(tasks[0].prompt, goal);
    assert!(
        tasks[0].write_paths.is_empty(),
        "the fallback task is unconstrained"
    );
    assert_eq!(orchestrator.snapshot().tasks, tasks);
}

#[tokio::test]
async fn a_multi_batch_plan_completes_and_batches_do_not_overlap() {
    let fixture = fixture("batches");
    let orchestrator = orchestrator(&fixture, config(), AgentAssignment::single("mock"));
    // One line: a `MOCK:` directive runs to the end of its line.
    let goal = "MOCK:echo=[{\"title\":\"a\",\"prompt\":\"do a\",\"role\":\"coder\",\"batch\":1,\"depends_on\":[],\"write_paths\":[\"src/a.rs\"]},{\"title\":\"b\",\"prompt\":\"do b\",\"role\":\"coder\",\"batch\":1,\"depends_on\":[],\"write_paths\":[\"src/b.rs\"]},{\"title\":\"c\",\"prompt\":\"do c\",\"role\":\"coder\",\"batch\":2,\"depends_on\":[0,1],\"write_paths\":[\"src/c.rs\"]}]";

    let summary = orchestrator.run(goal).await;

    assert!(!summary.cancelled);
    assert_eq!(summary.tasks.len(), 3);
    for task in &summary.tasks {
        assert_eq!(
            task.state,
            TaskState::Completed,
            "{}: {:?}",
            task.title,
            task.reason
        );
    }
    let first_batch_end = summary.tasks[..2]
        .iter()
        .filter_map(|task| task.finished_at)
        .max()
        .expect("batch 1 finished");
    let second_batch_start = summary.tasks[2].started_at.expect("batch 2 started");
    assert!(
        first_batch_end <= second_batch_start,
        "batch 2 started at {second_batch_start} before batch 1 ended at {first_batch_end}"
    );
}

#[tokio::test]
async fn overlapping_write_paths_never_execute_concurrently() {
    let fixture = fixture("locks-serial");
    let mut config = config();
    config.verify = false;
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let first = coder_task("first", "MOCK:delay_ms=200", "src/lib.rs");
    let second = coder_task("second", "MOCK:delay_ms=200", "src/lib.rs");

    let summary = orchestrator.execute(vec![first, second]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Completed);
    assert_eq!(summary.tasks[1].state, TaskState::Completed);
    let (first_start, first_end) = window(&summary, 0);
    let (second_start, second_end) = window(&summary, 1);
    assert!(
        first_end <= second_start || second_end <= first_start,
        "overlapping paths ran together: {first_start}..{first_end} and {second_start}..{second_end}"
    );
    assert!(orchestrator.snapshot().leases.is_empty());
}

#[tokio::test]
async fn disjoint_write_paths_run_in_parallel() {
    let fixture = fixture("locks-parallel");
    let mut config = config();
    config.verify = false;
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let first = coder_task("first", "MOCK:delay_ms=200", "src/a.rs");
    let second = coder_task("second", "MOCK:delay_ms=200", "src/b.rs");

    let summary = orchestrator.execute(vec![first, second]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Completed);
    assert_eq!(summary.tasks[1].state, TaskState::Completed);
    let (first_start, first_end) = window(&summary, 0);
    let (second_start, second_end) = window(&summary, 1);
    assert!(
        first_start < second_end && second_start < first_end,
        "disjoint paths did not overlap: {first_start}..{first_end} and {second_start}..{second_end}"
    );
}

#[tokio::test]
async fn a_batch_never_runs_more_tasks_than_the_concurrency_limit() {
    let fixture = fixture("concurrency");
    let mut config = config();
    config.concurrency = 2;
    config.verify = false;
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let tasks: Vec<Task> = (0..5)
        .map(|index| {
            coder_task(
                &format!("task {index}"),
                "MOCK:delay_ms=200",
                &format!("src/t{index}.rs"),
            )
        })
        .collect();

    // Watch the run rather than guessing when the execution windows open.
    let mut run = tokio::spawn({
        let orchestrator = orchestrator.clone();
        async move { orchestrator.execute(tasks).await }
    });
    let mut ticker = tokio::time::interval(Duration::from_millis(5));
    let mut peak_scheduled = 0usize;
    let mut surplus_waited = false;
    let summary = loop {
        tokio::select! {
            summary = &mut run => break summary.expect("the run finished"),
            _ = ticker.tick() => {
                let snapshot = orchestrator.snapshot();
                let scheduled = snapshot
                    .tasks
                    .iter()
                    .filter(|task| {
                        matches!(
                            task.state,
                            TaskState::Queued
                                | TaskState::Running
                                | TaskState::AwaitingCompletion
                                | TaskState::Verifying
                        )
                    })
                    .count();
                peak_scheduled = peak_scheduled.max(scheduled);
                let waiting = snapshot
                    .tasks
                    .iter()
                    .filter(|task| task.state == TaskState::Pending)
                    .count();
                surplus_waited |= scheduled == 2 && waiting > 0;
            }
        }
    };

    assert!(!summary.cancelled);
    assert_eq!(summary.tasks.len(), 5);
    for task in &summary.tasks {
        assert_eq!(
            task.state,
            TaskState::Completed,
            "{}: {:?}",
            task.title,
            task.reason
        );
    }
    assert!(
        peak_scheduled <= 2,
        "{peak_scheduled} tasks were scheduled at once with concurrency 2"
    );
    assert_eq!(
        peak_scheduled, 2,
        "the limit was never reached, so the cap is untested"
    );
    assert!(
        surplus_waited,
        "the surplus tasks never waited while two slots were busy"
    );

    // The same cap, read off the windows the run recorded.
    let windows: Vec<_> = (0..5).map(|index| window(&summary, index)).collect();
    assert!(
        peak_overlap(&windows) <= 2,
        "{:?} overlap more than two at a time",
        windows
    );
    let waited = windows
        .iter()
        .filter(|&&(start, _)| windows.iter().any(|&(_, end)| end <= start))
        .count();
    assert!(waited >= 3, "only {waited} task(s) waited for a free slot");
}

#[tokio::test]
async fn the_completion_loop_probes_until_the_agent_reports_completion() {
    let fixture = fixture_with(
        "complete-after",
        vec![agent_with("mock", "MOCK:complete_after=3")],
    );
    let mut config = config();
    config.verify = false;
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let task = coder_task("slow reporter", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    let saved = fixture.store.load_tasks().expect("tasks.json");
    let result = saved[0].result.as_ref().expect("a recorded result");
    assert!(result.reported_complete);
    assert_eq!(result.probes, 2);

    let sent = prompts(&fixture.store, id, "mock");
    assert_eq!(
        sent.len(),
        4,
        "kickoff, two status probes and the final-reply gate"
    );
    assert!(
        sent[0].contains(COMPLETION_MARKER),
        "only the kickoff carries the contract"
    );
    // Every probe is the hint alone: no goal, no contract, no verdict schema.
    for probe in &sent[1..3] {
        assert_eq!(probe, CONTINUATION_HINT);
        assert!(!probe.contains(COMPLETION_MARKER));
    }
    assert!(sent[3].contains(FINAL_REPLY_MARKER));
}

#[tokio::test]
async fn an_agent_that_never_reports_completion_fails_after_max_probes() {
    let fixture = fixture_with(
        "never-complete",
        vec![agent_with("mock", "MOCK:never_complete")],
    );
    let mut config = config();
    config.max_probes = 2;
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let task = coder_task("silent", "do the thing", "src/a.rs");

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    let reason = reason_of(&summary, 0);
    assert!(reason.contains("2 status probe"), "{reason}");
    let saved = fixture.store.load_tasks().expect("tasks.json");
    let result = saved[0].result.as_ref().expect("a recorded result");
    assert!(!result.reported_complete);
    assert_eq!(result.probes, 2);
}

#[tokio::test]
async fn a_passing_verdict_completes_the_task_and_the_brief_declares_its_coverage() {
    let fixture = split_fixture("verdict-pass", "", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("audit me", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    assert_eq!(summary.tasks[0].verdict, Some(Verdict::Pass));
    assert_eq!(summary.tasks[0].attempts, 1);

    let sent = prompts(&fixture.store, id, "verifier");
    assert_eq!(sent.len(), 1, "a parseable verdict needs no schema retry");
    let brief = &sent[0];
    // The brief is an index built from the audited session, and it says so.
    assert!(
        brief.contains("coverage.source_message_count: 2\n"),
        "{brief}"
    );
    assert!(brief.contains("coverage.brief_truncated: false\n"));
    assert!(brief.contains("coverage.omitted_content:\n- commands:"));
    assert!(brief.contains("changed_files: none\n"));
    assert!(brief.contains("baseline_ref: none\n"));
    assert!(brief.contains("claim: mock agent: final summary"));
    assert!(brief.contains("recent_tail:\n- mock agent: answered prompt 1"));
    // A sub-agent reply must not be able to forge a block boundary.
    assert!(!brief.contains("<task_result>"));
}

#[tokio::test]
async fn a_failing_verdict_requeues_the_task_and_its_gaps_reach_the_next_attempt() {
    let fixture = split_fixture("verdict-fail", "", "MOCK:fail_verification_first=1");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("retry me", "do the thing", "src/a.rs");
    let id = task.id;
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    assert_eq!(summary.tasks[0].attempts, 2);

    let verdicts: Vec<bool> = drain(&mut events)
        .into_iter()
        .filter_map(|event| match event {
            Event::Verification {
                task_id, passed, ..
            } if task_id == id => Some(passed),
            _ => None,
        })
        .collect();
    assert_eq!(verdicts, vec![false, true]);

    // The second attempt must see the gaps the first verification raised, both
    // as the prompt's own list and inside the briefing.
    let retry = prompts_in(&fixture.store, id, "coder", 2)
        .into_iter()
        .find(|text| text.contains("先前的验证问题"))
        .expect("the retry prompt carries the prior issues");
    assert!(retry.contains("1. mock agent: scripted gap one"), "{retry}");
    assert!(retry.contains("2. mock agent: scripted gap two"));
    assert!(retry.contains("已经试过、不要重走同一条路"));
    // A retry checks the scene before it repeats an outside action.
    assert!(retry.contains(RECOVERY_NOTE), "{retry}");
    // A coder prompt must never look like a request for a verdict, or the
    // completion loop would never see the marker.
    let lower = retry.to_lowercase();
    assert!(
        !(lower.contains("passed") && lower.contains("issues")),
        "the coder prompt asks for a verdict"
    );
    assert!(!retry.contains("VERDICT: <PASS|FAIL|PARTIAL>"));
}

#[tokio::test]
async fn a_partial_verdict_is_not_a_pass_and_keeps_its_label() {
    let fixture = split_fixture("verdict-partial", "", "MOCK:verdict=PARTIAL");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let mut task = coder_task("half done", "do the thing", "src/a.rs");
    task.max_attempts = 2;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(
        summary.tasks[0].attempts, 2,
        "PARTIAL is retried like a failure"
    );
    assert_eq!(summary.tasks[0].verdict, Some(Verdict::Partial));
    let reason = reason_of(&summary, 0);
    assert!(
        reason.contains("verification failed after 2 attempt(s)"),
        "{reason}"
    );
    assert!(reason.contains("mock agent: scripted gap one"), "{reason}");
}

#[tokio::test]
async fn a_schema_error_is_retried_once_and_then_accepted() {
    let fixture = split_fixture("schema-retry", "", "MOCK:schema_error_first=1");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("audit me", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    assert_eq!(summary.tasks[0].verdict, Some(Verdict::Pass));
    assert_eq!(
        summary.tasks[0].attempts, 1,
        "the coder is not re-run for a schema error"
    );

    let sent = prompts(&fixture.store, id, "verifier");
    assert_eq!(
        sent.len(),
        2,
        "one verification prompt and one schema retry"
    );
    assert_eq!(sent[1], SCHEMA_RETRY_INSTRUCTION);
    assert_eq!(
        prompts(&fixture.store, id, "coder").len(),
        2,
        "kickoff and final reply only"
    );
}

#[tokio::test]
async fn two_schema_errors_fail_the_task_without_re_running_the_coder() {
    let fixture = split_fixture("schema-error", "", "MOCK:schema_error_first=2");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("audit me", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(summary.tasks[0].attempts, 1);
    let reason = reason_of(&summary, 0);
    assert!(
        reason.contains("verification verdict could not be parsed"),
        "{reason}"
    );
    assert_eq!(
        prompts(&fixture.store, id, "coder").len(),
        2,
        "the coder must not be re-run for an unreadable verdict"
    );
    assert_eq!(
        prompts(&fixture.store, id, "verifier").len(),
        2,
        "exactly one retry"
    );
}

#[tokio::test]
async fn the_same_gaps_five_times_pause_the_task_without_progress() {
    let fixture = split_fixture("gap-breaker", "", "MOCK:fail_verification");
    let mut config = config();
    config.repeated_not_met_limit = 3;
    let orchestrator = orchestrator(&fixture, config, split_assignment());
    let mut task = coder_task("stuck", "do the thing", "src/a.rs");
    task.max_attempts = 10;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(
        summary.tasks[0].attempts, 3,
        "the breaker stops the retry budget"
    );
    assert_eq!(reason_of(&summary, 0), "paused(no_progress)");
}

#[tokio::test]
async fn three_identical_replies_pause_the_completion_loop() {
    let fixture = split_fixture("reply-breaker", "MOCK:repeat_reply", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("loops", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(
        reason_of(&summary, 0),
        "paused(no_progress_after_completion_claim)"
    );
    let sent = prompts(&fixture.store, id, "coder");
    assert_eq!(
        sent.len(),
        3,
        "kickoff plus the two probes that repeated it"
    );
    assert_eq!(sent[1], CONTINUATION_HINT);
    assert!(sent[2].starts_with(CONTINUATION_HINT));
    assert!(sent[2].contains(REPEATED_REPLY_NUDGE), "{}", sent[2]);
}

#[tokio::test]
async fn the_final_reply_gate_retries_an_empty_reply_once_and_still_verifies() {
    let fixture = split_fixture("final-reply", "MOCK:empty_final_reply_first=1", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("hand over", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    let finals: Vec<String> = prompts(&fixture.store, id, "coder")
        .into_iter()
        .filter(|text| text.contains(FINAL_REPLY_MARKER))
        .collect();
    assert_eq!(
        finals.len(),
        2,
        "an empty final reply is asked for exactly once more"
    );
    let logged = session_entries(&fixture.store, id)
        .into_iter()
        .find(|entry| entry["kind"] == "final_reply")
        .expect("the final reply is logged");
    assert!(logged["text"]
        .as_str()
        .unwrap_or_default()
        .contains("final summary"));
    assert_eq!(prompts(&fixture.store, id, "verifier").len(), 1);
}

#[tokio::test]
async fn an_empty_final_reply_twice_still_goes_to_verification() {
    let fixture = split_fixture("final-reply-empty", "MOCK:empty_final_reply", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("hand over", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    let finals = prompts(&fixture.store, id, "coder")
        .into_iter()
        .filter(|text| text.contains(FINAL_REPLY_MARKER))
        .count();
    assert_eq!(finals, 2, "the gate gives up after the second empty reply");
    assert_eq!(prompts(&fixture.store, id, "verifier").len(), 1);
    // The completion report survives an empty hand-over.
    assert!(replies(&fixture.store, id, 1)
        .iter()
        .any(|reply| reply.contains(COMPLETION_MARKER)));
}

#[tokio::test]
async fn a_final_reply_that_repeats_the_marker_is_not_a_new_completion_report() {
    let fixture = split_fixture(
        "final-reply-marker",
        "MOCK:echo=OCEAN_TASK_COMPLETE: scripted echo",
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("hand over", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    let sent = prompts(&fixture.store, id, "coder");
    assert_eq!(
        sent.len(),
        2,
        "the gate is entered once, whatever the final reply says"
    );
    assert!(sent[1].contains(FINAL_REPLY_MARKER));
    assert_eq!(prompts(&fixture.store, id, "verifier").len(), 1);
}

#[tokio::test]
async fn a_blocker_below_the_threshold_is_nudged_and_the_task_keeps_going() {
    let fixture = split_fixture(
        "blocked-nudge",
        "MOCK:blocked=needs credentials MOCK:blocked_first=2",
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("blocked twice", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    let sent = prompts(&fixture.store, id, "coder");
    assert_eq!(
        sent.len(),
        4,
        "two blocked turns, then the work and the final reply"
    );
    for probe in &sent[1..3] {
        assert!(probe.contains(BLOCKED_NUDGE), "{probe}");
        assert!(!probe.contains("OCEAN_TASK_BLOCKED: needs credentials"));
    }
}

#[tokio::test]
async fn the_same_blocker_for_three_turns_fails_the_task() {
    let fixture = split_fixture("blocked-threshold", "MOCK:blocked=needs credentials", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("blocked", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(reason_of(&summary, 0), "blocked: needs credentials");
    assert_eq!(prompts(&fixture.store, id, "coder").len(), 3);
}

#[tokio::test]
async fn a_safety_refusal_blocks_at_once() {
    let fixture = split_fixture(
        "blocked-safety",
        "MOCK:blocked=refused: this violates our safety policy",
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("refused", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(
        reason_of(&summary, 0),
        "blocked: refused: this violates our safety policy"
    );
    assert_eq!(
        prompts(&fixture.store, id, "coder").len(),
        1,
        "no probe after a refusal"
    );
}

#[tokio::test]
async fn a_role_mismatch_fails_the_task_without_a_retry() {
    let fixture = split_fixture(
        "role-mismatch",
        "",
        "MOCK:role_mismatch=the task asks me to write src/a.rs",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("wrong role", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(
        reason_of(&summary, 0),
        "role_mismatch: the task asks me to write src/a.rs"
    );
    assert_eq!(summary.tasks[0].attempts, 1);
    assert_eq!(
        prompts(&fixture.store, id, "coder").len(),
        2,
        "the coder is not re-run"
    );
    assert_eq!(
        prompts(&fixture.store, id, "verifier").len(),
        1,
        "the same role is not retried"
    );
}

#[tokio::test]
async fn a_brief_that_cannot_fit_fails_the_task() {
    let fixture = split_fixture(
        "brief-too-large",
        &format!("MOCK:echo=OCEAN_TASK_COMPLETE: {}", "x".repeat(20_000)),
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("huge claim", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    let reason = reason_of(&summary, 0);
    assert!(
        reason.contains("the verification brief exceeds the limit"),
        "{reason}"
    );
    assert_eq!(summary.tasks[0].attempts, 1);
    assert!(prompts(&fixture.store, id, "verifier").is_empty());
}

#[tokio::test]
async fn the_verifier_ceiling_refuses_a_write_permission_request() {
    let fixture = fixture_with(
        "ceiling",
        vec![agent("coder"), permission_agent_config("verifier")],
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("audit me", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    let denied = session_entries(&fixture.store, id)
        .into_iter()
        .filter(|entry| entry["kind"] == "permission")
        .find(|entry| entry["decision"] == "deny")
        .expect("the ceiling denial is logged");
    assert_eq!(denied["agent_id"], "verifier");
    assert_eq!(denied["tool_call"], "write src/a.rs");
    assert_eq!(denied["tool_name"], "fs_write");
    assert_eq!(
        arguments_of(&denied),
        serde_json::json!({"path": "src/a.rs", "content": "hello"})
    );
    assert_eq!(denied["selected"], "reject");
    assert!(
        denied["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("verifier may not Write"),
        "{denied}"
    );

    let allowed = session_entries(&fixture.store, id)
        .into_iter()
        .filter(|entry| entry["kind"] == "permission")
        .find(|entry| entry["decision"] == "allow")
        .expect("the ceiling approval is logged");
    assert_eq!(allowed["agent_id"], "verifier");
    assert_eq!(allowed["tool_call"], "read src/a.rs");
    assert_eq!(allowed["tool_name"], "fs_read");
    assert_eq!(
        arguments_of(&allowed),
        serde_json::json!({"path": "src/a.rs"})
    );
    assert_eq!(allowed["selected"], "allow");
    assert!(allowed["reason"].is_null(), "{allowed}");
}

#[tokio::test]
async fn a_terminal_task_reports_what_it_observed_to_its_parent() {
    let fixture = split_fixture("report", "", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("report me", "MOCK:write=src/a.rs::hello", "src/a.rs");
    let id = task.id;
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    let report = summary.tasks[0]
        .report
        .clone()
        .expect("a terminal task reports to its parent");
    assert_eq!(report.run_status, "completed");
    assert_eq!(report.requested_role, Role::Coder);
    assert_eq!(report.model_verdict, Some(Verdict::Pass));
    assert_eq!(report.file_change, vec!["src/a.rs".to_string()]);
    assert!(report.final_text.contains("final summary"));
    assert!(report.error_message.is_none());

    let formatted = report.format();
    assert!(formatted.contains(FILE_CHANGE_LIMITATIONS));
    for line in [
        "run_status: completed\n",
        "requested_role: coder\n",
        "resolved_role: coder\n",
        "model_verdict: pass\n",
        "file_change: src/a.rs\n",
        "file_change_limitations: ",
        "final_text: ",
        "error_message: \n",
    ] {
        assert!(
            formatted.contains(line),
            "{line:?} missing from {formatted}"
        );
    }

    let published = drain(&mut events)
        .into_iter()
        .find_map(|event| match event {
            Event::TaskReport { task_id, report } if task_id == id => Some(report),
            _ => None,
        })
        .expect("the report is published on the event bus");
    assert_eq!(published, formatted);
    assert!(session_entries(&fixture.store, id)
        .iter()
        .any(|entry| entry["kind"] == "task_report"));
}

#[tokio::test]
async fn a_failed_task_reports_its_error_and_its_file_change() {
    let fixture = split_fixture(
        "report-failed",
        "MOCK:blocked=needs credentials MOCK:write=src/a.rs::hello",
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("blocked", "do the thing", "src/a.rs");

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    let report = summary.tasks[0].report.clone().expect("a report");
    assert_eq!(report.run_status, "failed");
    assert_eq!(report.model_verdict, None, "nothing was audited");
    assert_eq!(report.file_change, vec!["src/a.rs".to_string()]);
    assert_eq!(
        report.error_message.as_deref(),
        Some("blocked: needs credentials")
    );
    assert!(
        report.format().contains("model_verdict: missing\n"),
        "{}",
        report.format()
    );
}

#[tokio::test]
async fn verification_that_never_passes_fails_the_task_after_max_attempts() {
    let fixture = split_fixture("verify-exhaust", "", "MOCK:fail_verification");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let mut doomed = coder_task("doomed", "do the thing", "src/a.rs");
    doomed.max_attempts = 2;
    let doomed_id = doomed.id;

    let summary = orchestrator.execute(vec![doomed]).await;

    let doomed = &summary.tasks[0];
    assert_eq!(doomed.state, TaskState::Failed);
    assert_eq!(doomed.attempts, 2, "the retry budget must be spent exactly");
    let reason = doomed.reason.as_deref().unwrap_or_default();
    assert!(reason.contains("verification"), "{reason}");

    let saved = fixture.store.load_tasks().expect("tasks.json");
    let verdict = saved
        .iter()
        .find(|task| task.id == doomed_id)
        .and_then(|task| task.verification.as_ref())
        .expect("the last verdict stays on the task");
    assert!(!verdict.passed);
    assert_eq!(verdict.verdict, Verdict::Fail);
    assert!(
        verdict
            .gaps
            .iter()
            .any(|gap| gap.contains("mock agent: scripted gap one")),
        "{:?}",
        verdict.gaps
    );
}

#[tokio::test]
async fn a_verifier_task_is_one_prompt_whose_verdict_decides_it() {
    let fixture = fixture("verifier-task");
    let orchestrator = orchestrator(&fixture, config(), AgentAssignment::single("mock"));
    let mut passing = Task::new("audit", "audit the parser", Role::Verifier);
    passing.write_paths = vec![PathBuf::from("src/a.rs")];
    let mut failing = Task::new("audit again", "MOCK:fail_verification", Role::Verifier);
    failing.write_paths = vec![PathBuf::from("src/b.rs")];

    let summary = orchestrator.execute(vec![passing, failing]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    assert_eq!(summary.tasks[1].state, TaskState::Failed);
    assert!(summary.tasks[1]
        .reason
        .as_deref()
        .unwrap_or_default()
        .contains("mock agent: scripted gap one"));
    let prompts = session_entries(&fixture.store, summary.tasks[0].id)
        .into_iter()
        .filter(|entry| entry["kind"] == "prompt")
        .count();
    assert_eq!(prompts, 1, "no completion loop and no second verification");
}

#[tokio::test]
async fn an_expired_lease_is_reaped_while_the_run_is_active() {
    let fixture = fixture("ttl");
    let mut config = config();
    config.verify = false;
    config.lock_ttl = Some(Duration::from_millis(50));
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let task = coder_task("slow", "MOCK:delay_ms=300", "src/a.rs");
    let id = task.id;
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    let reaped = drain(&mut events).into_iter().any(|event| {
        matches!(
            event,
            Event::Error { task_id: Some(task_id), ref message } if task_id == id && message.contains("expired")
        )
    });
    assert!(reaped, "the reaper must free a lease whose ttl passed");
}

#[tokio::test]
async fn a_subscriber_sees_the_state_sequence_the_output_and_the_written_files() {
    let fixture = fixture("observability");
    let orchestrator = orchestrator(&fixture, config(), AgentAssignment::single("mock"));
    let task = coder_task("observable", "do the thing", "src/a.rs");
    let id = task.id;
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Completed);
    let events = drain(&mut events);
    let states: Vec<TaskState> = events
        .iter()
        .filter_map(|event| match event {
            Event::TaskStateChanged { task_id, state } if *task_id == id => Some(*state),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        vec![
            TaskState::Queued,
            TaskState::Running,
            TaskState::Verifying,
            TaskState::Completed
        ]
    );

    let chunks: Vec<String> = events
        .iter()
        .filter_map(|event| match event {
            Event::AgentOutput { task_id, chunk, .. } if *task_id == id => Some(chunk.clone()),
            _ => None,
        })
        .collect();
    assert!(
        chunks.len() >= 2,
        "expected streamed chunks, got {chunks:?}"
    );
    assert!(chunks.concat().contains(COMPLETION_MARKER));

    let saved = fixture.store.load_tasks().expect("tasks.json");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].state, TaskState::Completed);
    assert!(saved[0].session_id.is_some());

    let kinds: Vec<String> = session_entries(&fixture.store, id)
        .into_iter()
        .map(|entry| entry["kind"].as_str().unwrap_or_default().to_string())
        .collect();
    for kind in [
        "prompt",
        "reply",
        "final_reply",
        "verification",
        "task_report",
    ] {
        assert!(
            kinds.iter().any(|logged| logged == kind),
            "{kind} not logged: {kinds:?}"
        );
    }
}

#[tokio::test]
async fn cancelling_a_slow_task_stops_the_run_and_leaves_no_lease() {
    let fixture = fixture("cancel");
    let orchestrator = orchestrator(&fixture, config(), AgentAssignment::single("mock"));
    let task = coder_task("slow", "MOCK:delay_ms=5000", "src/slow.rs");
    let running = tokio::spawn({
        let orchestrator = orchestrator.clone();
        async move { orchestrator.execute(vec![task]).await }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;

    let started = Instant::now();
    orchestrator.cancel().await;
    let summary = tokio::time::timeout(Duration::from_secs(10), running)
        .await
        .expect("the cancelled run returns")
        .expect("the run task");

    assert!(
        started.elapsed() < Duration::from_secs(4),
        "cancel waited {:?}",
        started.elapsed()
    );
    assert!(summary.cancelled);
    assert_eq!(summary.tasks[0].state, TaskState::Cancelled);
    assert!(orchestrator.snapshot().leases.is_empty());
}

#[tokio::test]
async fn an_agent_that_cannot_be_spawned_fails_only_its_own_task() {
    let fixture = fixture_with(
        "spawn-failure",
        vec![
            agent("mock"),
            AgentConfig::new("broken", "Broken agent", "ocean-no-such-agent-4f2c"),
        ],
    );
    let mut config = config();
    config.verify = false;
    let assignment = AgentAssignment {
        orchestrator: "mock".to_string(),
        coder: "mock".to_string(),
        verifier: "broken".to_string(),
    };
    let orchestrator = orchestrator(&fixture, config, assignment);
    let good = coder_task("good", "do the thing", "src/a.rs");
    let mut bad = Task::new("audit", "audit it", Role::Verifier);
    bad.write_paths = vec![PathBuf::from("src/b.rs")];
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![good, bad]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    assert_eq!(summary.tasks[1].state, TaskState::Failed);
    let reason = summary.tasks[1].reason.as_deref().unwrap_or_default();
    assert!(reason.contains("ocean-no-such-agent-4f2c"), "{reason}");
    // A launch that failed is never tried again, so one failure stays a task
    // error instead of becoming a system problem.
    let system_problems = drain(&mut events)
        .into_iter()
        .filter(|event| matches!(event, Event::Error { task_id: None, .. }))
        .count();
    assert_eq!(system_problems, 0, "a single spawn failure is not retried");
}

#[tokio::test]
async fn a_task_whose_dependency_failed_fails_with_a_clear_reason() {
    let fixture = fixture("dependency");
    let mut config = config();
    config.max_probes = 0;
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let first = coder_task("first", "MOCK:never_complete", "src/a.rs");
    let mut second = coder_task("second", "do the second thing", "src/b.rs");
    second.batch = 2;
    second.depends_on = vec![first.id];

    let summary = orchestrator.execute(vec![first, second]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(summary.tasks[1].state, TaskState::Failed);
    let reason = summary.tasks[1].reason.as_deref().unwrap_or_default();
    assert!(reason.contains("first"), "{reason}");
    assert_eq!(summary.tasks[1].attempts, 0, "a blocked task never runs");
}

// ----- structured reports ---------------------------------------------------

#[tokio::test]
async fn a_progress_report_keeps_probing_until_the_probe_budget_runs_out() {
    let fixture = split_fixture("report-progress", "MOCK:report=progress", "");
    let mut config = config();
    config.max_probes = 2;
    let orchestrator = orchestrator(&fixture, config, split_assignment());
    let task = coder_task("still working", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    let reason = reason_of(&summary, 0);
    assert!(reason.contains("2 status probe"), "{reason}");
    assert_eq!(
        prompts(&fixture.store, id, "coder").len(),
        3,
        "kickoff plus two probes"
    );
    assert!(prompts(&fixture.store, id, "verifier").is_empty());
}

#[tokio::test]
async fn a_ready_report_reaches_the_final_reply_gate_and_the_verifier() {
    let fixture = split_fixture("report-ready", "MOCK:report=ready", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("ready", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    assert_eq!(summary.tasks[0].verdict, Some(Verdict::Pass));
    let sent = prompts(&fixture.store, id, "coder");
    assert_eq!(sent.len(), 2, "kickoff and final reply");
    assert!(sent[1].contains(FINAL_REPLY_MARKER));
    assert_eq!(prompts(&fixture.store, id, "verifier").len(), 1);
}

#[tokio::test]
async fn a_blocked_report_goes_through_the_blocker_audit() {
    let fixture = split_fixture("report-blocked", "MOCK:report=blocked", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("blocked", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(
        reason_of(&summary, 0),
        "blocked: mock agent: scripted blocker"
    );
    assert_eq!(
        prompts(&fixture.store, id, "coder").len(),
        3,
        "the same blocker for three turns in a row"
    );
}

#[tokio::test]
async fn a_failed_report_fails_the_task_without_a_retry() {
    let fixture = split_fixture("report-failed", "MOCK:report=failed", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("doomed", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(summary.tasks[0].attempts, 1, "a failed task is not retried");
    let reason = reason_of(&summary, 0);
    assert!(reason.starts_with("failed: "), "{reason}");
    assert!(reason.contains("mock agent: answered prompt 1"), "{reason}");
    assert_eq!(prompts(&fixture.store, id, "coder").len(), 1);
    assert!(prompts(&fixture.store, id, "verifier").is_empty());
}

#[tokio::test]
async fn a_dropped_report_ends_the_task_quietly() {
    let fixture = split_fixture("report-dropped", "MOCK:report=dropped", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("nothing to do", "do the thing", "src/a.rs");
    let id = task.id;
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Cancelled);
    let reason = reason_of(&summary, 0);
    assert!(reason.starts_with("dropped"), "{reason}");
    let errors = drain(&mut events)
        .into_iter()
        .filter(|event| matches!(event, Event::Error { .. }))
        .count();
    assert_eq!(errors, 0, "a dropped task must not raise an error");
    assert!(prompts(&fixture.store, id, "verifier").is_empty());
}

#[tokio::test]
async fn a_malformed_report_is_a_protocol_error_that_keeps_probing() {
    let fixture = split_fixture("report-malformed", "MOCK:echo=OCEAN_REPORT: sideways", "");
    let mut config = config();
    config.max_probes = 1;
    let orchestrator = orchestrator(&fixture, config, split_assignment());
    let task = coder_task("confused", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    let reason = reason_of(&summary, 0);
    assert!(
        reason.contains("did not report completion after 1 status probe"),
        "{reason}"
    );
    assert_eq!(prompts(&fixture.store, id, "coder").len(), 2);
    let logged = session_entries(&fixture.store, id)
        .into_iter()
        .any(|entry| {
            entry["kind"] == "error"
                && entry["message"]
                    .as_str()
                    .unwrap_or_default()
                    .contains("malformed report block")
        });
    assert!(logged, "the protocol error is recorded in the session log");
}

// ----- attention ------------------------------------------------------------

#[tokio::test]
async fn a_waiting_report_parks_the_task_and_asks_a_person() {
    let fixture = split_fixture(
        "report-waiting",
        "MOCK:report=waiting MOCK:question=which database? MOCK:question_for=src/db.rs:42",
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("needs a person", "do the thing", "src/a.rs");
    let id = task.id;
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![task]).await;

    // The run does not block: it ends with the task parked.
    assert_eq!(summary.tasks[0].state, TaskState::AwaitingHuman);
    assert!(summary.tasks[0].awaiting_human);
    assert_eq!(
        summary.tasks[0].question.as_deref(),
        Some("which database?")
    );
    let attention = drain(&mut events)
        .into_iter()
        .find_map(|event| match event {
            Event::Attention {
                task_id,
                question,
                question_for,
            } if task_id == id => Some((question, question_for)),
            _ => None,
        });
    assert_eq!(
        attention,
        Some((
            "which database?".to_string(),
            Some("src/db.rs:42".to_string())
        ))
    );
    assert!(session_entries(&fixture.store, id)
        .iter()
        .any(|entry| entry["kind"] == "attention"));
}

#[tokio::test]
async fn answering_a_parked_task_resumes_it_with_the_answer_in_its_briefing() {
    let fixture = split_fixture(
        "report-answer",
        "MOCK:report=waiting MOCK:question=which database?",
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("needs a person", "do the thing", "src/a.rs");
    let id = task.id;
    let summary = orchestrator.execute(vec![task]).await;
    assert_eq!(summary.tasks[0].state, TaskState::AwaitingHuman);

    orchestrator
        .answer(id, "use postgres")
        .await
        .expect("a parked task accepts an answer");

    // The answered task ran again on its own; the scripted agent asks once
    // more, so it parks again with a second question in the queue.
    let parked = orchestrator
        .snapshot()
        .tasks
        .into_iter()
        .find(|task| task.id == id)
        .expect("the task is still part of the run");
    assert_eq!(parked.attempts, 2);
    assert_eq!(parked.state, TaskState::AwaitingHuman);
    let kickoff = prompts_in(&fixture.store, id, "coder", 2)
        .into_iter()
        .next()
        .expect("the resumed attempt got a kickoff prompt");
    assert!(kickoff.contains("use postgres"), "{kickoff}");
    assert!(kickoff.contains(RECOVERY_NOTE), "{kickoff}");
    assert!(session_entries(&fixture.store, id)
        .iter()
        .any(|entry| entry["kind"] == "answer"));
}

#[tokio::test]
async fn a_fresh_orchestrator_answers_a_persisted_parked_task_and_leaves_the_rest_alone() {
    let fixture = split_fixture("report-answer-persisted", "", "");
    let other = coder_task("still queued", "do the other thing", "src/b.rs");
    let mut parked = coder_task("needs a person", "do the thing", "src/a.rs");
    parked.attempts = 1;
    parked.depends_on = vec![other.id];
    parked.set_state(TaskState::AwaitingHuman);
    let id = parked.id;
    fixture
        .store
        .save_tasks(&[parked, other.clone()])
        .expect("persist the snapshot");

    // No run in this process: the engine holds nothing but `.ocean/tasks.json`.
    let orchestrator = orchestrator(&fixture, config(), split_assignment());

    let error = orchestrator
        .answer(other.id, "use postgres")
        .await
        .expect_err("a task that is not parked takes no answer");
    assert!(format!("{error:#}").contains("not waiting for a person"));

    orchestrator
        .answer(id, "use postgres")
        .await
        .expect("a persisted parked task accepts an answer");

    let tasks = fixture.store.load_tasks().expect("tasks.json");
    let answered = tasks
        .iter()
        .find(|task| task.id == id)
        .expect("the answered task");
    assert_eq!(answered.state, TaskState::Completed);
    assert_eq!(answered.attempts, 2);
    assert_eq!(
        tasks.iter().find(|task| task.id == other.id),
        Some(&other),
        "the other task must stay exactly as it was persisted"
    );
    assert!(
        !fixture.store.session_path(other.id).exists(),
        "the other task must not be executed"
    );
    let kickoff = prompts_in(&fixture.store, id, "coder", 2)
        .into_iter()
        .next()
        .expect("the resumed attempt got a kickoff prompt");
    assert!(kickoff.contains("use postgres"), "{kickoff}");
    assert!(kickoff.contains(RECOVERY_NOTE), "{kickoff}");
    assert!(session_entries(&fixture.store, id)
        .iter()
        .any(|entry| entry["kind"] == "answer"));
}

#[tokio::test]
async fn answering_inside_an_active_run_requeues_the_task_into_that_run() {
    let fixture = split_fixture(
        "report-answer-active",
        "MOCK:report=waiting MOCK:question=which database?",
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let parked = coder_task("needs a person", "do the thing", "src/a.rs");
    let id = parked.id;
    // The slow task keeps the run active while the question is answered.
    let slow = coder_task("slow", "MOCK:delay_ms=2000", "src/b.rs");
    let mut events = orchestrator.subscribe();
    let run = tokio::spawn({
        let orchestrator = orchestrator.clone();
        async move { orchestrator.execute(vec![parked, slow]).await }
    });
    loop {
        let event = events.recv().await.expect("the run keeps emitting");
        if matches!(event, Event::Attention { task_id, .. } if task_id == id) {
            break;
        }
    }
    assert_eq!(orchestrator.snapshot().run, RunState::Running);

    orchestrator
        .answer(id, "use postgres")
        .await
        .expect("an active run accepts an answer");

    let summary = run.await.expect("the run finished");
    let answered = summary
        .tasks
        .iter()
        .find(|task| task.id == id)
        .expect("the answered task");
    // The run's own scheduler picked the task up again; the scripted agent
    // asks once more, so it parks with a second question.
    assert_eq!(answered.attempts, 2);
    assert_eq!(answered.state, TaskState::AwaitingHuman);
    let kickoff = prompts_in(&fixture.store, id, "coder", 2)
        .into_iter()
        .next()
        .expect("the requeued attempt got a kickoff prompt");
    assert!(kickoff.contains("use postgres"), "{kickoff}");
}

#[tokio::test]
async fn an_answer_is_refused_when_the_task_is_not_waiting_for_a_person() {
    let fixture = split_fixture("report-answer-refused", "", "");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("done", "do the thing", "src/a.rs");
    let id = task.id;
    let summary = orchestrator.execute(vec![task]).await;
    assert_eq!(summary.tasks[0].state, TaskState::Completed);

    let error = orchestrator
        .answer(id, "use postgres")
        .await
        .expect_err("a completed task takes no answer");
    assert!(format!("{error:#}").contains("not waiting for a person"));
}

#[tokio::test]
async fn the_fail_attention_policy_fails_the_task_as_blocked() {
    let fixture = split_fixture(
        "report-waiting-fail",
        "MOCK:report=waiting MOCK:question=which database?",
        "",
    );
    let mut config = config();
    config.attention_policy = AttentionPolicy::Fail;
    let orchestrator = orchestrator(&fixture, config, split_assignment());
    let task = coder_task("unattended", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(reason_of(&summary, 0), "blocked: which database?");
    assert_eq!(prompts(&fixture.store, id, "coder").len(), 1);
}

#[tokio::test]
async fn the_continue_attention_policy_keeps_probing() {
    let fixture = split_fixture(
        "report-waiting-continue",
        "MOCK:report=waiting MOCK:question=which database?",
        "",
    );
    let mut config = config();
    config.attention_policy = AttentionPolicy::Continue;
    config.max_probes = 2;
    let orchestrator = orchestrator(&fixture, config, split_assignment());
    let task = coder_task("unattended", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    let reason = reason_of(&summary, 0);
    assert!(reason.contains("2 status probe"), "{reason}");
    assert_eq!(prompts(&fixture.store, id, "coder").len(), 3);
}

// ----- substantive progress -------------------------------------------------

#[tokio::test]
async fn two_verifications_without_progress_pause_the_task() {
    let fixture = split_fixture("no-progress", "", "MOCK:fail_verification MOCK:progress=no");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let mut task = coder_task("stuck", "do the thing", "src/a.rs");
    task.max_attempts = 10;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(summary.tasks[0].attempts, 2);
    assert_eq!(reason_of(&summary, 0), "paused(no_substantive_progress)");
}

#[tokio::test]
async fn a_drifted_verification_fails_the_task_at_once() {
    let fixture = split_fixture(
        "drifted",
        "",
        "MOCK:fail_verification MOCK:progress=no MOCK:progress_reason=drifted",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let mut task = coder_task("off track", "do the thing", "src/a.rs");
    task.max_attempts = 10;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(summary.tasks[0].attempts, 1, "drift is never retried");
    assert_eq!(reason_of(&summary, 0), "drifted_from_objective");
}

#[tokio::test]
async fn a_missing_progress_line_is_not_a_no_progress_signal() {
    let fixture = split_fixture("no-signal", "", "MOCK:fail_verification");
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let mut task = coder_task("unverified", "do the thing", "src/a.rs");
    task.max_attempts = 3;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    assert_eq!(
        summary.tasks[0].attempts, 3,
        "the retry budget is spent, the progress breaker never fires"
    );
    let reason = reason_of(&summary, 0);
    assert!(
        reason.contains("verification failed after 3 attempt(s)"),
        "{reason}"
    );
}

// ----- transient failures ---------------------------------------------------

#[tokio::test]
async fn a_transient_prompt_failure_is_tried_three_times() {
    let fixture = fixture_with("transient", vec![agent_with("slow", "MOCK:delay_ms=3000")]);
    let mut config = config();
    config.verify = false;
    config.prompt_timeout = Duration::from_millis(100);
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("slow"));
    let task = coder_task("slow", "do the thing", "src/a.rs");
    let id = task.id;
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    let reason = reason_of(&summary, 0);
    assert!(reason.contains("timed out"), "{reason}");
    assert_eq!(
        prompts(&fixture.store, id, "slow").len(),
        3,
        "a transient failure is tried three times"
    );
    // The third failure of one kind in a row is what becomes a system problem.
    let system_problems = drain(&mut events)
        .into_iter()
        .filter(|event| matches!(event, Event::Error { task_id: None, .. }))
        .count();
    assert_eq!(system_problems, 1);
}

// ----- legacy replies -------------------------------------------------------

#[tokio::test]
async fn a_reply_without_a_report_block_still_follows_the_legacy_markers() {
    let fixture = split_fixture(
        "legacy-markers",
        "MOCK:blocked=needs credentials MOCK:blocked_first=2",
        "",
    );
    let orchestrator = orchestrator(&fixture, config(), split_assignment());
    let task = coder_task("legacy", "do the thing", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(
        summary.tasks[0].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[0].reason
    );
    assert_eq!(summary.tasks[0].verdict, Some(Verdict::Pass));
    let sent = prompts(&fixture.store, id, "coder");
    assert_eq!(sent.len(), 4, "two blocked turns, then work and hand-over");
    for probe in &sent[1..3] {
        assert!(probe.contains(BLOCKED_NUDGE), "{probe}");
    }
    assert!(replies(&fixture.store, id, 1)
        .iter()
        .any(|reply| reply.contains(COMPLETION_MARKER)));
}
