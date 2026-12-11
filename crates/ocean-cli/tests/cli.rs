//! Integration tests: they run the built `ocean` binary against a temporary
//! config home and a temporary project root, so the real user config is never
//! touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;

use serde_json::{json, Value};

const OCEAN: &str = env!("CARGO_BIN_EXE_ocean");

/// Config home, home and working directory of one test; removed on drop.
struct Sandbox {
    root: PathBuf,
    config: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

impl Sandbox {
    fn new(tag: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "ocean-cli-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let sandbox = Self {
            config: root.join("config"),
            home: root.join("home"),
            work: root.join("work"),
            root,
        };
        for dir in [&sandbox.config, &sandbox.home, &sandbox.work] {
            fs::create_dir_all(dir).expect("create the sandbox directory");
        }
        sandbox
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(OCEAN);
        command
            .args(args)
            .current_dir(&self.work)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("HOME", &self.home);
        command
    }

    /// `ocean` with the mock agent pointed at by `OCEAN_MOCK_AGENT`.
    fn ocean(&self, args: &[&str]) -> Output {
        self.command(args)
            .env("OCEAN_MOCK_AGENT", mock_agent())
            .output()
            .expect("run ocean")
    }

    /// `ocean` with worker directives that the prompts themselves cannot
    /// carry: `MOCK:` inside the scripted plan would end the `MOCK:echo`
    /// directive that writes it.
    fn ocean_with_directives(&self, args: &[&str], directives: &str) -> Output {
        self.command(args)
            .env("OCEAN_MOCK_AGENT", mock_agent())
            .env("OCEAN_MOCK_DIRECTIVES", directives)
            .output()
            .expect("run ocean")
    }

    /// `ocean` with the mock agent left to the binary's own resolution order.
    fn ocean_without_mock_env(&self, args: &[&str]) -> Output {
        self.command(args)
            .env_remove("OCEAN_MOCK_AGENT")
            .output()
            .expect("run ocean")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// `target/<profile>/ocean-mock-agent`, built once if it is missing.
fn mock_agent() -> PathBuf {
    static BINARY: OnceLock<PathBuf> = OnceLock::new();
    BINARY
        .get_or_init(|| {
            let binary = std::env::current_exe()
                .expect("test executable path")
                .parent()
                .and_then(Path::parent)
                .expect("target/<profile>/deps")
                .join("ocean-mock-agent");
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
            assert!(
                binary.exists(),
                "{} is missing after the build",
                binary.display()
            );
            binary
        })
        .clone()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn parse(output: &Output) -> Value {
    serde_json::from_str(&stdout(output))
        .unwrap_or_else(|err| panic!("stdout is not JSON ({err}): {}", stdout(output)))
}

/// Every non-empty stdout line as a JSON object; panics on the first bad line.
fn json_lines(output: &Output) -> Vec<Value> {
    stdout(output)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|err| panic!("{line}: {err}")))
        .collect()
}

/// Create a project and return the root the index remembered for it.
fn create_project(sandbox: &Sandbox, name: &str) -> PathBuf {
    let created = sandbox.ocean(&["project", "create", name]);
    assert!(created.status.success(), "{}", stderr(&created));
    let index = fs::read_to_string(sandbox.config.join("project-ocean").join("projects.json"))
        .expect("the project index");
    let index: Value = serde_json::from_str(&index).expect("the index is JSON");
    PathBuf::from(index["roots"][0].as_str().expect("a remembered root"))
}

/// A persisted task whose verification carries `verdict` and `gaps`.
fn task_json(id: &str, title: &str, state: &str, verdict: &str, gaps: &[&str]) -> Value {
    json!({
        "id": id,
        "title": title,
        "prompt": "do it",
        "role": "coder",
        "batch": 1,
        "depends_on": [],
        "write_paths": [],
        "state": state,
        "attempts": 2,
        "max_attempts": 3,
        "session_id": null,
        "result": null,
        "verification": {
            "passed": verdict == "pass",
            "issues": gaps,
            "raw": "VERDICT",
            "verdict": verdict,
            "gaps": gaps,
        },
        "created_at": "2026-01-01T00:00:00Z",
        "updated_at": "2026-01-01T00:00:00Z",
    })
}

/// Replace a project's persisted task snapshot.
fn write_tasks(root: &Path, tasks: &[Value]) {
    let path = root.join(".ocean").join("tasks.json");
    fs::write(
        &path,
        serde_json::to_string(tasks).expect("serialise tasks"),
    )
    .expect("write tasks.json");
}

/// Replace a task's persisted session log.
fn write_session(root: &Path, id: &str, entries: &[Value]) {
    let dir = root.join(".ocean").join("sessions");
    fs::create_dir_all(&dir).expect("create the sessions directory");
    let log: String = entries.iter().map(|entry| format!("{entry}\n")).collect();
    fs::write(dir.join(format!("{id}.jsonl")), log).expect("write the session log");
}

/// A persisted task parked in the Attention queue; it was never verified.
fn parked_task_json(id: &str, title: &str) -> Value {
    let mut task = task_json(id, title, "awaiting_human", "pass", &[]);
    task["verification"] = Value::Null;
    task
}

/// The persisted tasks of a project, as JSON.
fn read_tasks(root: &Path) -> Value {
    let raw = fs::read_to_string(root.join(".ocean").join("tasks.json")).expect("tasks.json");
    serde_json::from_str(&raw).expect("tasks.json is JSON")
}

/// The session log of one task, one JSON object per line.
fn read_session(root: &Path, id: &str) -> Vec<Value> {
    let raw = fs::read_to_string(
        root.join(".ocean")
            .join("sessions")
            .join(format!("{id}.jsonl")),
    )
    .expect("the session log");
    raw.lines()
        .map(|line| serde_json::from_str(line).expect("a JSON line"))
        .collect()
}

/// A plan whose only task does the work; the worker directives ride in
/// `OCEAN_MOCK_DIRECTIVES`, since a `MOCK:` inside the echoed plan would end
/// the `MOCK:echo` directive that writes it.
const PLAN_GOAL: &str = r#"MOCK:echo=[{"title":"needs a person","prompt":"do the thing","role":"coder","batch":1,"depends_on":[],"write_paths":[]}]"#;

/// Worker directives that make the sub-agent ask a person one question.
const WAITING_DIRECTIVES: &str =
    "MOCK:report=waiting MOCK:question=which database? MOCK:question_for=src/db.rs:42";

#[test]
fn project_create_then_list_shows_the_project() {
    let sandbox = Sandbox::new("create");
    let created = sandbox.ocean(&["project", "create", "Demo Project", "--agent", "gemini"]);
    assert!(created.status.success(), "{}", stderr(&created));

    let root = sandbox.work.join("demo-project");
    assert!(root.join(".ocean").join("project.json").is_file());
    let text = stdout(&created);
    assert!(text.contains("Demo Project"), "{text}");
    assert!(text.contains(&root.display().to_string()), "{text}");

    let listed = sandbox.ocean(&["project", "list"]);
    assert!(listed.status.success(), "{}", stderr(&listed));
    let text = stdout(&listed);
    assert!(text.contains("Demo Project"), "{text}");
    assert!(text.contains(&root.display().to_string()), "{text}");

    let entries = parse(&sandbox.ocean(&["project", "list", "--json"]));
    let entries = entries.as_array().expect("an array of projects");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["name"], "Demo Project");
    assert_eq!(entries[0]["root"], root.display().to_string());
    assert_eq!(entries[0]["agents"], 1);
    assert_eq!(entries[0]["broken"], false);
}

#[test]
fn project_list_reports_a_broken_root_instead_of_failing() {
    let sandbox = Sandbox::new("broken");
    let root = create_project(&sandbox, "Gone");
    fs::remove_dir_all(&root).expect("remove the project root");

    let listed = sandbox.ocean(&["project", "list"]);
    assert!(listed.status.success(), "{}", stderr(&listed));
    assert!(stdout(&listed).contains("BROKEN"), "{}", stdout(&listed));

    let entries = parse(&sandbox.ocean(&["project", "list", "--json"]));
    assert_eq!(entries[0]["broken"], true);
    assert!(entries[0]["error"]
        .as_str()
        .is_some_and(|err| err.contains("project.json")));
}

#[test]
fn project_create_rejects_an_unknown_agent() {
    let sandbox = Sandbox::new("unknown-agent");
    let created = sandbox.ocean(&["project", "create", "Demo", "--agent", "nope"]);
    assert!(!created.status.success());
    assert!(
        stderr(&created).contains("unknown agent"),
        "{}",
        stderr(&created)
    );
}

#[test]
fn agents_list_shows_at_least_ten_builtins() {
    let sandbox = Sandbox::new("agents-list");
    let listed = sandbox.ocean(&["agents", "list", "--json"]);
    assert!(listed.status.success(), "{}", stderr(&listed));

    let agents = parse(&listed);
    let agents = agents.as_array().expect("an array of agents");
    let builtins = agents
        .iter()
        .filter(|agent| agent["builtin"] == true)
        .count();
    assert!(builtins >= 10, "only {builtins} built-in agents");
    for agent in agents {
        assert!(agent["id"].is_string());
        assert!(agent["name"].is_string());
        assert!(agent["command"].is_string());
        assert!(agent["args"].is_array());
    }

    let text = stdout(&sandbox.ocean(&["agents", "list"]));
    assert!(text.contains("claude-acp"), "{text}");
    assert!(text.contains("builtin"), "{text}");
}

#[test]
fn agents_add_persists_as_a_user_entry() {
    let sandbox = Sandbox::new("agents-add");
    let added = sandbox.ocean(&[
        "agents",
        "add",
        "--id",
        "my-agent",
        "--name",
        "My Agent",
        "--command",
        "my-agent",
        "--arg",
        "acp",
        "--env",
        "MODE=fast",
        "--description",
        "test agent",
    ]);
    assert!(added.status.success(), "{}", stderr(&added));
    let text = stdout(&added);
    assert!(text.contains("my-agent"), "{text}");
    assert!(text.contains("user"), "{text}");
    assert!(
        sandbox
            .config
            .join("project-ocean")
            .join("agents.toml")
            .is_file(),
        "the user registry was not written"
    );

    let agents = parse(&sandbox.ocean(&["agents", "list", "--json"]));
    let mine = agents
        .as_array()
        .expect("an array of agents")
        .iter()
        .find(|agent| agent["id"] == "my-agent")
        .expect("the user entry survives a reload");
    assert_eq!(mine["builtin"], false);
    assert_eq!(mine["name"], "My Agent");
    assert_eq!(mine["command"], "my-agent");
    assert_eq!(mine["args"], json!(["acp"]));
    assert_eq!(mine["env"]["MODE"], "fast");
    assert_eq!(mine["description"], "test agent");
}

#[test]
fn agents_add_rejects_an_invalid_id() {
    let sandbox = Sandbox::new("agents-invalid");
    let added = sandbox.ocean(&[
        "agents",
        "add",
        "--id",
        "Bad Id",
        "--name",
        "Bad",
        "--command",
        "bad",
    ]);
    assert!(!added.status.success());
    assert!(stderr(&added).contains("id"), "{}", stderr(&added));
    assert!(
        !sandbox
            .config
            .join("project-ocean")
            .join("agents.toml")
            .exists(),
        "an invalid entry must not be written"
    );
}

#[test]
fn status_prints_the_snapshot_of_a_fresh_project() {
    let sandbox = Sandbox::new("status");
    let root = create_project(&sandbox, "Fresh");

    let status = sandbox.ocean(&["status", "--project", "Fresh"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = stdout(&status);
    assert!(text.contains("Fresh"), "{text}");
    assert!(text.contains("no tasks yet"), "{text}");

    let value =
        parse(&sandbox.ocean(&["status", "--project", &root.display().to_string(), "--json"]));
    assert_eq!(value["project"]["name"], "Fresh");
    assert_eq!(value["tasks"], json!([]));
}

#[test]
fn run_with_the_mock_agent_and_no_verification_completes() {
    let sandbox = Sandbox::new("run-trivial");
    create_project(&sandbox, "Trivial");

    let run = sandbox.ocean(&[
        "run",
        "--project",
        "Trivial",
        "--goal",
        "say hello",
        "--mock",
        "--no-verify",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    let text = stdout(&run);
    assert!(text.contains("run summary"), "{text}");
    assert!(text.contains("completed"), "{text}");
    assert!(!text.contains("failed"), "{text}");
}

#[test]
fn run_with_a_scripted_plan_writes_tasks_json() {
    let sandbox = Sandbox::new("run-plan");
    let root = create_project(&sandbox, "Planned");
    let goal = r#"MOCK:echo=[{"title":"do a","prompt":"do a","role":"coder","batch":1,"depends_on":[],"write_paths":["src/a.rs"]}]"#;

    // No OCEAN_MOCK_AGENT: the binary has to find the mock agent itself.
    let run = sandbox.ocean_without_mock_env(&[
        "run",
        "--project",
        "Planned",
        "--goal",
        goal,
        "--mock",
        "--verbose",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    let text = stdout(&run);
    assert!(text.contains("run summary"), "{text}");
    assert!(text.contains("do a"), "{text}");
    assert!(text.contains("verification passed"), "{text}");

    let tasks = read_tasks(&root);
    let tasks = tasks.as_array().expect("an array of tasks");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["title"], "do a");
    assert_eq!(tasks[0]["state"], "completed");
}

#[test]
fn the_default_output_folds_healthy_tasks_into_counts() {
    let sandbox = Sandbox::new("run-fold");
    create_project(&sandbox, "Fold");
    let args = [
        "run",
        "--project",
        "Fold",
        "--goal",
        "say hello",
        "--mock",
        "--no-verify",
    ];

    let run = sandbox.ocean(&args);
    assert!(run.status.success(), "{}", stderr(&run));
    let text = stdout(&run);
    assert!(text.contains("run summary"), "{text}");
    assert!(text.contains("1 completed, 0 needs you"), "{text}");
    assert!(
        !text.contains("mock agent:"),
        "the agent's own output is folded away: {text}"
    );
    assert!(!text.contains("parent report:"), "{text}");

    let mut verbose_args = args.to_vec();
    verbose_args.push("--verbose");
    let verbose = sandbox.ocean(&verbose_args);
    assert!(verbose.status.success(), "{}", stderr(&verbose));
    let text = stdout(&verbose);
    assert!(text.contains("mock agent:"), "{text}");
    assert!(text.contains("parent report:"), "{text}");
    assert!(text.contains("run_status: completed"), "{text}");

    // JSON stays complete whatever the default view hides.
    let mut json_args = args.to_vec();
    json_args.push("--json");
    let json_run = sandbox.ocean(&json_args);
    let lines = json_lines(&json_run);
    assert!(lines
        .iter()
        .any(|line| line["type"] == "task_state_changed"));
    assert!(lines.iter().any(|line| line["type"] == "agent_output"));
    assert!(lines.iter().any(|line| line["type"] == "task_report"));
}

#[test]
fn run_json_output_is_one_json_object_per_line() {
    let sandbox = Sandbox::new("run-json");
    create_project(&sandbox, "Json");

    let run = sandbox.ocean(&[
        "run",
        "--project",
        "Json",
        "--goal",
        "say hello",
        "--mock",
        "--no-verify",
        "--json",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));

    let lines = json_lines(&run);
    assert!(lines
        .iter()
        .any(|line| line["type"] == "task_state_changed"));
    let summary = lines
        .iter()
        .find(|line| line["type"] == "summary")
        .expect("a summary line");
    assert_eq!(summary["cancelled"], false);
    assert_eq!(summary["tasks"][0]["state"], "completed");
}

#[test]
fn run_exits_non_zero_when_a_task_fails() {
    let sandbox = Sandbox::new("run-fail");
    create_project(&sandbox, "Broken");

    let run = sandbox
        .command(&[
            "run",
            "--project",
            "Broken",
            "--goal",
            "say hello",
            "--mock",
            "--no-verify",
        ])
        .env("OCEAN_MOCK_AGENT", "/nonexistent/ocean-mock-agent")
        .output()
        .expect("run ocean");

    assert!(!run.status.success());
    assert!(stdout(&run).contains("failed"), "{}", stdout(&run));
    assert!(
        stderr(&run).contains("did not complete"),
        "{}",
        stderr(&run)
    );
}

#[test]
fn an_unknown_project_or_a_missing_goal_fails_helpfully() {
    let sandbox = Sandbox::new("errors");
    create_project(&sandbox, "Known");

    let unknown = sandbox.ocean(&["run", "--project", "nope", "--goal", "say hello"]);
    assert!(!unknown.status.success());
    assert!(
        stderr(&unknown).contains("unknown project"),
        "{}",
        stderr(&unknown)
    );

    let missing_goal = sandbox.ocean(&["run", "--project", "Known"]);
    assert!(!missing_goal.status.success());
    assert!(
        stderr(&missing_goal).contains("--goal"),
        "{}",
        stderr(&missing_goal)
    );

    let no_agent = sandbox.ocean(&["run", "--project", "Known", "--goal", "say hello"]);
    assert!(!no_agent.status.success());
    assert!(
        stderr(&no_agent).contains("--mock"),
        "{}",
        stderr(&no_agent)
    );
}

#[test]
fn status_labels_every_verdict_of_a_persisted_task() {
    let sandbox = Sandbox::new("status-verdict");
    let root = create_project(&sandbox, "Verdicts");
    let mut unreadable = task_json(
        "3f2a1b9c-0000-4000-8000-000000000002",
        "unreadable verdict",
        "failed",
        "schema_error",
        &[],
    );
    // What `VerificationResult::new` writes for a reply without a verdict.
    unreadable["verification"]["issues"] = json!([
        "verifier verdict could not be parsed: the reply must carry exactly one `VERDICT: PASS|FAIL|PARTIAL` statement"
    ]);
    write_tasks(
        &root,
        &[
            task_json(
                "3f2a1b9c-0000-4000-8000-000000000001",
                "partial work",
                "failed",
                "partial",
                &["evidence is missing"],
            ),
            unreadable,
        ],
    );

    let status = sandbox.ocean(&["status", "--project", "Verdicts"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = stdout(&status);
    assert!(text.contains("verdict: PARTIAL"), "{text}");
    assert!(text.contains("reason: evidence is missing"), "{text}");
    assert!(text.contains("verdict: schema error"), "{text}");
    assert!(text.contains("could not be parsed"), "{text}");

    let value = parse(&sandbox.ocean(&["status", "--project", "Verdicts", "--json"]));
    let tasks = value["tasks"].as_array().expect("an array of tasks");
    assert_eq!(tasks[0]["verification"]["verdict"], "partial");
    assert_eq!(tasks[0]["reason"], "evidence is missing");
    assert_eq!(tasks[1]["verification"]["verdict"], "schema_error");
    assert!(tasks[1]["reason"]
        .as_str()
        .is_some_and(|reason| reason.contains("could not be parsed")));
}

#[test]
fn status_prints_the_persisted_parent_report_and_its_terminal_reason() {
    let sandbox = Sandbox::new("status-report");
    let root = create_project(&sandbox, "Reported");
    let id = "3f2a1b9c-0000-4000-8000-000000000003";
    write_tasks(
        &root,
        &[task_json(id, "blocked work", "failed", "schema_error", &[])],
    );
    let report = "run_status: failed\n\
                  requested_role: coder\n\
                  resolved_role: coder\n\
                  model_verdict: missing\n\
                  file_change: none\n\
                  file_change_limitations: best-effort observation only; not a filesystem sandbox or security boundary; no_observed_change does not prove that no write occurred\n\
                  final_text: \n\
                  error_message: blocked: no credentials for the registry\n";
    fs::create_dir_all(root.join(".ocean").join("sessions"))
        .expect("create the sessions directory");
    fs::write(
        root.join(".ocean")
            .join("sessions")
            .join(format!("{id}.jsonl")),
        format!("{}\n", json!({"kind": "task_report", "report": report})),
    )
    .expect("write the session log");

    let status = sandbox.ocean(&["status", "--project", "Reported"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = stdout(&status);
    assert!(
        text.contains("reason: blocked: no credentials for the registry"),
        "{text}"
    );
    assert!(text.contains("report:"), "{text}");
    assert!(
        text.contains("file_change_limitations: best-effort observation only"),
        "{text}"
    );
}

#[test]
fn status_verbose_prints_the_tool_name_and_arguments_of_a_permission() {
    let sandbox = Sandbox::new("status-permission");
    let root = create_project(&sandbox, "Permissions");
    let id = "3f2a1b9c-0000-4000-8000-000000000009";
    write_tasks(
        &root,
        &[task_json(
            id,
            "writes a file",
            "failed",
            "fail",
            &["did not write"],
        )],
    );
    write_session(
        &root,
        id,
        &[json!({
            "kind": "permission",
            "agent_id": "verifier",
            "session_id": "s1",
            "tool_call": "write src/a.rs",
            "tool_name": "fs_write",
            "arguments": "{\"path\":\"src/a.rs\"}",
            "decision": "deny",
            "selected": "reject_once",
            "reason": "role ceiling: verifier may not Write (tool: fs_write)",
        })],
    );

    let quiet = stdout(&sandbox.ocean(&["status", "--project", "Permissions"]));
    assert!(quiet.contains("writes a file"), "{quiet}");
    assert!(!quiet.contains("permission:"), "{quiet}");

    let verbose = stdout(&sandbox.ocean(&["status", "--project", "Permissions", "--verbose"]));
    assert!(verbose.contains("permission: fs_write"), "{verbose}");
    assert!(verbose.contains(r#"{"path":"src/a.rs"}"#), "{verbose}");
    assert!(verbose.contains("-> deny"), "{verbose}");
    assert!(verbose.contains("role ceiling"), "{verbose}");
}

#[test]
fn run_prints_the_parent_report_of_a_finished_task() {
    let sandbox = Sandbox::new("run-report");
    create_project(&sandbox, "Reported");

    let run = sandbox.ocean(&[
        "run",
        "--project",
        "Reported",
        "--goal",
        "say hello",
        "--mock",
        "--no-verify",
        "--verbose",
    ]);
    assert!(run.status.success(), "{}", stderr(&run));
    let text = stdout(&run);
    assert!(text.contains("parent report:"), "{text}");
    assert!(text.contains("run_status: completed"), "{text}");
    assert!(
        text.contains("file_change_limitations: best-effort observation only"),
        "{text}"
    );

    let json_run = sandbox.ocean(&[
        "run",
        "--project",
        "Reported",
        "--goal",
        "say hello",
        "--mock",
        "--no-verify",
        "--json",
    ]);
    assert!(json_run.status.success(), "{}", stderr(&json_run));
    let lines = json_lines(&json_run);
    let report = lines
        .iter()
        .find(|line| line["type"] == "task_report")
        .expect("a task_report line");
    assert!(report["report"]
        .as_str()
        .is_some_and(|report| report.contains("file_change_limitations")));
    let summary = lines
        .iter()
        .find(|line| line["type"] == "summary")
        .expect("a summary line");
    assert_eq!(summary["tasks"][0]["report"]["run_status"], "completed");
}

// ----- attention -----------------------------------------------------------

#[test]
fn a_parked_task_asks_its_question_on_the_default_output() {
    let sandbox = Sandbox::new("attention");
    let root = create_project(&sandbox, "Parked");
    let args = ["run", "--project", "Parked", "--goal", PLAN_GOAL, "--mock"];

    let run = sandbox.ocean_with_directives(&args, WAITING_DIRECTIVES);
    assert!(
        !run.status.success(),
        "a parked task leaves the run unfinished"
    );
    let text = stdout(&run);
    assert!(text.contains("needs you: which database?"), "{text}");
    assert!(text.contains("about: src/db.rs:42"), "{text}");
    assert!(text.contains("question: which database?"), "{text}");
    assert!(text.contains("awaiting_human"), "{text}");
    assert!(text.contains("1 needs you"), "{text}");

    // The id the question is printed with is the one `ocean answer` takes.
    let tasks = read_tasks(&root);
    assert_eq!(tasks[0]["state"], "awaiting_human");
    let id = tasks[0]["id"].as_str().expect("a task id");
    assert!(text.contains(id), "{text}");

    let mut json_args = args.to_vec();
    json_args.push("--json");
    let json_run = sandbox.ocean_with_directives(&json_args, WAITING_DIRECTIVES);
    let attention = json_lines(&json_run)
        .into_iter()
        .find(|line| line["type"] == "attention")
        .expect("an attention line");
    assert_eq!(attention["question"], "which database?");
    assert_eq!(attention["question_for"], "src/db.rs:42");
}

#[test]
fn status_shows_a_parked_task_with_its_question_and_folds_the_rest() {
    let sandbox = Sandbox::new("status-parked");
    let root = create_project(&sandbox, "Parked");
    let parked = "3f2a1b9c-0000-4000-8000-000000000004";
    let done = "3f2a1b9c-0000-4000-8000-000000000005";
    write_tasks(
        &root,
        &[
            parked_task_json(parked, "needs a person"),
            task_json(done, "finished work", "completed", "pass", &[]),
        ],
    );
    write_session(
        &root,
        parked,
        &[json!({
            "kind": "attention",
            "question": "which database?",
            "question_for": "src/db.rs:42",
        })],
    );

    let status = sandbox.ocean(&["status", "--project", "Parked"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let text = stdout(&status);
    assert!(text.contains("needs a person"), "{text}");
    assert!(text.contains("question: which database?"), "{text}");
    assert!(text.contains("about: src/db.rs:42"), "{text}");
    assert!(text.contains("1 completed, 1 needs you"), "{text}");
    assert!(
        !text.contains("finished work"),
        "a completed task is folded away: {text}"
    );

    let value = parse(&sandbox.ocean(&["status", "--project", "Parked", "--json"]));
    let tasks = value["tasks"].as_array().expect("an array of tasks");
    assert_eq!(tasks.len(), 2, "JSON stays complete");
    assert_eq!(tasks[0]["question"], "which database?");
    assert_eq!(tasks[0]["question_for"], "src/db.rs:42");
    assert!(tasks[1]["question"].is_null());

    let verbose = stdout(&sandbox.ocean(&["status", "--project", "Parked", "--verbose"]));
    assert!(verbose.contains("finished work"), "{verbose}");

    // An answer ends the question, even before the task leaves the queue.
    write_session(
        &root,
        parked,
        &[
            json!({"kind": "attention", "question": "which database?", "question_for": "src/db.rs:42"}),
            json!({"kind": "answer", "answer": "use postgres"}),
        ],
    );
    let answered = stdout(&sandbox.ocean(&["status", "--project", "Parked"]));
    assert!(
        !answered.contains("question: which database?"),
        "{answered}"
    );
}

#[test]
fn answer_resumes_a_parked_task_with_the_answer_in_its_briefing() {
    let sandbox = Sandbox::new("answer");
    let root = create_project(&sandbox, "Answered");
    let run = sandbox.ocean_with_directives(
        &[
            "run",
            "--project",
            "Answered",
            "--goal",
            PLAN_GOAL,
            "--mock",
        ],
        WAITING_DIRECTIVES,
    );
    assert!(!run.status.success());
    let tasks = read_tasks(&root);
    let id = tasks[0]["id"].as_str().expect("a task id").to_string();
    assert_eq!(tasks[0]["state"], "awaiting_human");

    let answered = sandbox.ocean_with_directives(
        &[
            "answer",
            "--project",
            "Answered",
            &id,
            "use postgres",
            "--mock",
        ],
        WAITING_DIRECTIVES,
    );
    // The scripted agent asks again, so the task parks a second time.
    assert!(!answered.status.success(), "{}", stderr(&answered));
    let text = stdout(&answered);
    assert!(text.contains("answering task"), "{text}");
    assert!(text.contains("which database?"), "{text}");
    assert!(text.contains("needs you: which database?"), "{text}");
    assert!(text.contains("is now awaiting_human"), "{text}");

    let log = read_session(&root, &id);
    assert!(log
        .iter()
        .any(|entry| entry["kind"] == "answer" && entry["answer"] == "use postgres"));
    let second = log
        .iter()
        .find(|entry| entry["kind"] == "prompt" && entry["attempt"] == 2)
        .expect("the resumed attempt got a kickoff prompt");
    assert!(
        second["text"]
            .as_str()
            .is_some_and(|prompt| prompt.contains("use postgres")),
        "the answer must reach the briefing: {second}"
    );

    let tasks = read_tasks(&root);
    assert_eq!(tasks[0]["attempts"], 2);
    assert_eq!(tasks[0]["state"], "awaiting_human");
}

#[test]
fn answer_works_while_other_tasks_of_the_snapshot_are_still_unfinished() {
    let sandbox = Sandbox::new("answer-unfinished");
    let root = create_project(&sandbox, "Unfinished");
    let parked = "3f2a1b9c-0000-4000-8000-000000000007";
    let other = "3f2a1b9c-0000-4000-8000-000000000008";
    let mut answered = parked_task_json(parked, "needs a person");
    // The dependency never completed; an answer resumes the task anyway.
    answered["depends_on"] = json!([other]);
    let mut unfinished = task_json(other, "still queued", "queued", "pass", &[]);
    unfinished["verification"] = Value::Null;
    write_tasks(&root, &[answered, unfinished]);

    let resumed = sandbox.ocean(&[
        "answer",
        "--project",
        "Unfinished",
        parked,
        "use postgres",
        "--mock",
    ]);
    assert!(resumed.status.success(), "{}", stderr(&resumed));
    let text = stdout(&resumed);
    assert!(text.contains("is now completed"), "{text}");

    let tasks = read_tasks(&root);
    assert_eq!(tasks[0]["state"], "completed");
    assert_eq!(tasks[1]["state"], "queued");
    assert_eq!(tasks[1]["attempts"], 2);
    assert!(
        !root
            .join(".ocean")
            .join("sessions")
            .join(format!("{other}.jsonl"))
            .exists(),
        "the unfinished task must not be executed"
    );
}

#[test]
fn answer_refuses_a_task_that_is_not_waiting_for_a_person() {
    let sandbox = Sandbox::new("answer-refused");
    let root = create_project(&sandbox, "NotParked");
    let id = "3f2a1b9c-0000-4000-8000-000000000006";
    write_tasks(&root, &[task_json(id, "done", "completed", "pass", &[])]);

    let refused = sandbox.ocean(&["answer", "--project", "NotParked", id, "yes", "--mock"]);
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("not waiting for a person"),
        "{}",
        stderr(&refused)
    );

    let unknown = sandbox.ocean(&[
        "answer",
        "--project",
        "NotParked",
        "00000000-0000-4000-8000-000000000000",
        "yes",
        "--mock",
    ]);
    assert!(!unknown.status.success());
    assert!(
        stderr(&unknown).contains("is not the id of a task"),
        "{}",
        stderr(&unknown)
    );
}

#[test]
fn the_attention_policy_can_fail_a_question_instead_of_parking_it() {
    let sandbox = Sandbox::new("attention-fail");
    create_project(&sandbox, "Unattended");
    let args = [
        "run",
        "--project",
        "Unattended",
        "--goal",
        PLAN_GOAL,
        "--mock",
        "--attention",
        "fail",
    ];

    let run = sandbox.ocean_with_directives(&args, WAITING_DIRECTIVES);
    assert!(!run.status.success());
    let text = stdout(&run);
    assert!(text.contains("blocked: which database?"), "{text}");
    assert!(text.contains("1 needs you"), "{text}");

    let mut bad = args.to_vec();
    bad.pop();
    bad.push("maybe");
    let refused = sandbox.ocean_with_directives(&bad, WAITING_DIRECTIVES);
    assert_eq!(refused.status.code(), Some(2), "a usage error exits 2");
}
