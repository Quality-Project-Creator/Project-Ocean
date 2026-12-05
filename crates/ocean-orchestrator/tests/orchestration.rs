//! End-to-end orchestration against the real `ocean-mock-agent` binary.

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
use ocean_core::prompts::COMPLETION_MARKER;
use ocean_core::registry::AgentRegistry;
use ocean_orchestrator::{AgentAssignment, Orchestrator, OrchestratorConfig, RunSummary};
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

/// The mock agent, built once if the binary is missing.
fn mock_agent() -> PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let binary = target_dir().join("ocean-mock-agent");
            if binary.exists() {
                return binary;
            }
            let root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .expect("workspace root");
            let status = Command::new(env!("CARGO"))
                .args(["build", "-p", "ocean-mock-agent"])
                .current_dir(root)
                .status();
            assert!(
                status.is_ok_and(|status| status.success()),
                "cannot build ocean-mock-agent"
            );
            assert!(binary.exists(), "{} is missing after the build", binary.display());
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

fn config() -> OrchestratorConfig {
    OrchestratorConfig {
        concurrency: 4,
        probe_interval: Duration::from_millis(5),
        max_probes: 3,
        initialize_timeout: Duration::from_secs(5),
        prompt_timeout: Duration::from_secs(5),
        verify: true,
        lock_ttl: None,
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

#[tokio::test]
async fn an_unusable_planner_reply_falls_back_to_a_single_coder_task() {
    let fixture = fixture("plan-fallback");
    let orchestrator = orchestrator(&fixture, config(), AgentAssignment::single("mock"));
    let goal = "MOCK:echo=I could not decide how to split this goal.";

    let tasks = orchestrator.plan(goal).await;

    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].role, Role::Coder);
    assert_eq!(tasks[0].prompt, goal);
    assert!(tasks[0].write_paths.is_empty(), "the fallback task is unconstrained");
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
        assert_eq!(task.state, TaskState::Completed, "{}: {:?}", task.title, task.reason);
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
        assert_eq!(task.state, TaskState::Completed, "{}: {:?}", task.title, task.reason);
    }
    assert!(
        peak_scheduled <= 2,
        "{peak_scheduled} tasks were scheduled at once with concurrency 2"
    );
    assert_eq!(peak_scheduled, 2, "the limit was never reached, so the cap is untested");
    assert!(surplus_waited, "the surplus tasks never waited while two slots were busy");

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
    let fixture = fixture_with("complete-after", vec![agent_with("mock", "MOCK:complete_after=3")]);
    let mut config = config();
    config.verify = false;
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let task = coder_task("slow reporter", "MOCK:complete_after=3", "src/a.rs");
    let id = task.id;

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Completed, "{:?}", summary.tasks[0].reason);
    let saved = fixture.store.load_tasks().expect("tasks.json");
    let result = saved[0].result.as_ref().expect("a recorded result");
    assert!(result.reported_complete);
    assert_eq!(result.probes, 2);

    let prompts = session_entries(&fixture.store, id)
        .into_iter()
        .filter(|entry| entry["kind"] == "prompt")
        .count();
    assert_eq!(prompts, 3, "one task prompt plus two status probes");
}

#[tokio::test]
async fn an_agent_that_never_reports_completion_fails_after_max_probes() {
    let fixture = fixture_with("never-complete", vec![agent_with("mock", "MOCK:never_complete")]);
    let mut config = config();
    config.max_probes = 2;
    let orchestrator = orchestrator(&fixture, config, AgentAssignment::single("mock"));
    let task = coder_task("silent", "MOCK:never_complete", "src/a.rs");

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Failed);
    let reason = summary.tasks[0].reason.as_deref().unwrap_or_default();
    assert!(reason.contains("2 status probe"), "{reason}");
    let saved = fixture.store.load_tasks().expect("tasks.json");
    let result = saved[0].result.as_ref().expect("a recorded result");
    assert!(!result.reported_complete);
    assert_eq!(result.probes, 2);
}

#[tokio::test]
async fn a_failing_verification_requeues_the_task_and_a_passing_one_completes_it() {
    let fixture = fixture_with(
        "verify-retry",
        vec![agent_with("mock", "MOCK:fail_verification_first=1")],
    );
    let orchestrator = orchestrator(&fixture, config(), AgentAssignment::single("mock"));
    let task = coder_task("retry me", "MOCK:fail_verification_first=1", "src/a.rs");
    let id = task.id;
    let mut events = orchestrator.subscribe();

    let summary = orchestrator.execute(vec![task]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Completed, "{:?}", summary.tasks[0].reason);
    assert_eq!(summary.tasks[0].attempts, 2);

    let verdicts: Vec<bool> = drain(&mut events)
        .into_iter()
        .filter_map(|event| match event {
            Event::Verification { task_id, passed, .. } if task_id == id => Some(passed),
            _ => None,
        })
        .collect();
    assert_eq!(verdicts, vec![false, true]);

    // The second attempt must see the issues the first verification raised.
    let entries = session_entries(&fixture.store, id);
    let retry_prompt = entries
        .iter()
        .filter(|entry| entry["kind"] == "prompt" && entry["attempt"] == 2)
        .map(|entry| entry["text"].as_str().unwrap_or_default().to_string())
        .find(|text| text.contains("mock agent: verification was scripted to fail"))
        .expect("the retry prompt carries the prior issues");
    assert!(retry_prompt.contains("先前的验证问题"));
    // A coder prompt must never look like a request for a verdict, or the
    // completion loop would never see the marker.
    let lower = retry_prompt.to_lowercase();
    assert!(
        !(lower.contains("passed") && lower.contains("issues")),
        "the coder prompt asks for a verdict"
    );
}

#[tokio::test]
async fn verification_that_never_passes_fails_the_task_after_max_attempts() {
    let fixture = fixture("verify-exhaust");
    let orchestrator = orchestrator(&fixture, config(), AgentAssignment::single("mock"));
    // Only this task's verification prompts carry the directive, so the shared
    // verifier process keeps failing them while auditing the other task.
    let mut doomed = coder_task("doomed", "MOCK:fail_verification_first=99", "src/a.rs");
    doomed.max_attempts = 2;
    let doomed_id = doomed.id;
    let healthy = coder_task("healthy", "do the other thing", "src/b.rs");

    let summary = orchestrator.execute(vec![doomed, healthy]).await;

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
    assert!(
        verdict
            .issues
            .iter()
            .any(|issue| issue.contains("mock agent: verification was scripted to fail")),
        "{:?}",
        verdict.issues
    );

    // One exhausted task must not abort the batch.
    assert_eq!(
        summary.tasks[1].state,
        TaskState::Completed,
        "{:?}",
        summary.tasks[1].reason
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

    assert_eq!(summary.tasks[0].state, TaskState::Completed, "{:?}", summary.tasks[0].reason);
    assert_eq!(summary.tasks[1].state, TaskState::Failed);
    assert!(
        summary.tasks[1]
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("mock agent: verification was scripted to fail")
    );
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

    assert_eq!(summary.tasks[0].state, TaskState::Completed, "{:?}", summary.tasks[0].reason);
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
    assert!(chunks.len() >= 2, "expected streamed chunks, got {chunks:?}");
    assert!(chunks.concat().contains(COMPLETION_MARKER));

    let saved = fixture.store.load_tasks().expect("tasks.json");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].state, TaskState::Completed);
    assert!(saved[0].session_id.is_some());

    let kinds: Vec<String> = session_entries(&fixture.store, id)
        .into_iter()
        .map(|entry| entry["kind"].as_str().unwrap_or_default().to_string())
        .collect();
    for kind in ["prompt", "reply", "verification"] {
        assert!(kinds.iter().any(|logged| logged == kind), "{kind} not logged: {kinds:?}");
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

    let summary = orchestrator.execute(vec![good, bad]).await;

    assert_eq!(summary.tasks[0].state, TaskState::Completed, "{:?}", summary.tasks[0].reason);
    assert_eq!(summary.tasks[1].state, TaskState::Failed);
    let reason = summary.tasks[1].reason.as_deref().unwrap_or_default();
    assert!(reason.contains("ocean-no-such-agent-4f2c"), "{reason}");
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
