//! Headless entry point for Project Ocean: `ocean`.
//!
//! Every command reads and writes the same files the UI does: the project index
//! and the agent registry under `${XDG_CONFIG_HOME:-~/.config}/project-ocean/`,
//! and the `.ocean/` context of each project. Failures print one line on stderr
//! and exit non-zero; nothing here panics on malformed input.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use ocean_core::context::ProjectStore;
use ocean_core::domain::{AgentConfig, Project, Task, TaskState};
use ocean_core::events::Event;
use ocean_core::projects::{create_project, ProjectIndex};
use ocean_core::registry::{default_user_config_path, AgentRegistry};
use ocean_core::verdict::Verdict;
use ocean_orchestrator::{
    AgentAssignment, Orchestrator, OrchestratorConfig, RunState, RunSummary, TaskSummary,
};
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;

/// Appended to every help screen, so the config locations and the mock agent
/// are always one `--help` away.
const EPILOGUE: &str = "\
Config files:
  project index    ${XDG_CONFIG_HOME:-~/.config}/project-ocean/projects.json
  agent registry   ${XDG_CONFIG_HOME:-~/.config}/project-ocean/agents.toml
  project context  <project root>/.ocean/{project.json,tasks.json,sessions/,AGENTS.md}

Mock agent (`ocean run --mock`):
  Every role runs against the scripted ocean-mock-agent instead of a real agent.
  The binary is taken from OCEAN_MOCK_AGENT, else from the directory of the ocean
  executable, else from <workspace>/target/debug/ocean-mock-agent. Its behaviour is
  scripted by `MOCK:` directives in the goal or in a task prompt; see
  crates/ocean-mock-agent/src/directives.rs.";

/// `println!` that treats a closed stdout (`ocean agents list | head`) as
/// success instead of panicking on the broken pipe.
macro_rules! outln {
    ($($arg:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stdout().lock(), $($arg)*);
    }};
}

#[derive(Parser)]
#[command(
    name = "ocean",
    version,
    about = "Project Ocean: plan a goal, dispatch it to ACP sub-agents, verify the result and serialise conflicting writes",
    after_help = EPILOGUE
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a project, or list the remembered ones.
    #[command(after_help = EPILOGUE)]
    Project {
        #[command(subcommand)]
        action: ProjectAction,
    },
    /// List the ACP agents, or add one of your own.
    #[command(after_help = EPILOGUE)]
    Agents {
        #[command(subcommand)]
        action: AgentsAction,
    },
    /// Plan a goal, run the tasks batch by batch and verify the results.
    Run(RunArgs),
    /// Print the persisted task snapshot of a project; starts no agent.
    Status(StatusArgs),
}

#[derive(Subcommand)]
enum ProjectAction {
    /// Create the project, initialise its `.ocean/` context and remember it.
    #[command(after_help = EPILOGUE)]
    Create {
        /// Project name.
        name: String,
        /// Project root; defaults to `./<slug of the name>`.
        #[arg(long, value_name = "DIR")]
        root: Option<PathBuf>,
        /// Registry agent to attach; repeat the flag for several.
        #[arg(long = "agent", value_name = "ID")]
        agents: Vec<String>,
    },
    /// List the remembered projects; unreadable roots are reported as broken.
    #[command(after_help = EPILOGUE)]
    List {
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum AgentsAction {
    /// List every agent: built-in presets first, then your own.
    #[command(after_help = EPILOGUE)]
    List {
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Add an agent to the user registry, or replace the entry with the same id.
    #[command(after_help = EPILOGUE)]
    Add {
        /// Agent id; must match `[a-z0-9][a-z0-9_-]*`.
        #[arg(long)]
        id: String,
        /// Display name.
        #[arg(long)]
        name: String,
        /// Executable to launch.
        #[arg(long)]
        command: String,
        /// Argument for the command; repeat the flag for several.
        #[arg(long = "arg", value_name = "ARG")]
        args: Vec<String>,
        /// Environment variable as KEY=VALUE; repeat the flag for several.
        #[arg(long = "env", value_name = "KEY=VALUE")]
        env: Vec<String>,
        /// What the agent needs before it can run.
        #[arg(long)]
        description: Option<String>,
        /// Working directory of the agent process.
        #[arg(long, value_name = "DIR")]
        cwd: Option<PathBuf>,
    },
}

#[derive(Args)]
#[command(after_help = EPILOGUE)]
struct RunArgs {
    /// Project root, or the name of a remembered project.
    #[arg(long, value_name = "ROOT_OR_NAME")]
    project: String,
    /// What the orchestrator should achieve.
    #[arg(long)]
    goal: String,
    /// Run every role against the scripted mock agent instead of a real one.
    #[arg(long, conflicts_with = "agent")]
    mock: bool,
    /// Agent id to use for every role; defaults to the project's first agent.
    #[arg(long, value_name = "ID")]
    agent: Option<String>,
    /// How many tasks of one batch may run at the same time.
    #[arg(long, default_value_t = 4)]
    concurrency: usize,
    /// How many status probes one attempt may send before the task fails.
    #[arg(long, default_value_t = 20)]
    max_probes: u32,
    /// How long to wait before probing an agent that has not reported completion.
    #[arg(long, default_value_t = 30_000)]
    probe_interval_ms: u64,
    /// Do not let the verifier agent audit a task that reported completion.
    #[arg(long)]
    no_verify: bool,
    /// Print one JSON object per line instead of text.
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
#[command(after_help = EPILOGUE)]
struct StatusArgs {
    /// Project root, or the name of a remembered project.
    #[arg(long, value_name = "ROOT_OR_NAME")]
    project: String,
    /// Print JSON instead of text.
    #[arg(long)]
    json: bool,
}

#[tokio::main]
async fn main() -> ExitCode {
    match dispatch(Cli::parse()).await {
        Ok(code) => code,
        Err(err) => {
            eprintln!("ocean: error: {err:#}");
            ExitCode::FAILURE
        }
    }
}

async fn dispatch(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Command::Project { action } => match action {
            ProjectAction::Create { name, root, agents } => project_create(&name, root, &agents),
            ProjectAction::List { json } => project_list(json),
        },
        Command::Agents { action } => match action {
            AgentsAction::List { json } => agents_list(json),
            AgentsAction::Add {
                id,
                name,
                command,
                args,
                env,
                description,
                cwd,
            } => agents_add(id, name, command, args, env, description, cwd),
        },
        Command::Run(args) => run_goal(args).await,
        Command::Status(args) => status(args),
    }
}

// ----- project -------------------------------------------------------------

fn project_create(name: &str, root: Option<PathBuf>, agent_ids: &[String]) -> Result<ExitCode> {
    let registry = AgentRegistry::load(None).context("cannot load the agent registry")?;
    let mut agents = Vec::with_capacity(agent_ids.len());
    for id in agent_ids {
        agents.push(
            registry
                .get(id)
                .with_context(|| format!("unknown agent `{id}`; run `ocean agents list`"))?
                .clone(),
        );
    }

    let root = root.unwrap_or_else(|| PathBuf::from(slug(name)));
    let root = std::path::absolute(&root)
        .with_context(|| format!("cannot resolve the project root {}", root.display()))?;
    let project = create_project(name, &root, agents)?;

    let mut index = ProjectIndex::load_default()?;
    index.add(&project.root);
    index.save_default()?;

    outln!("created project `{}`", project.name);
    outln!("  id:     {}", project.id);
    outln!("  root:   {}", project.root.display());
    if project.agents.is_empty() {
        outln!("  agents: none (attach one with `ocean project create --agent <ID>`, or pass `--agent`/`--mock` to `ocean run`)");
    } else {
        let ids: Vec<&str> = project
            .agents
            .iter()
            .map(|agent| agent.id.as_str())
            .collect();
        outln!("  agents: {}", ids.join(", "));
    }
    Ok(ExitCode::SUCCESS)
}

fn project_list(as_json: bool) -> Result<ExitCode> {
    let index = ProjectIndex::load_default()?;
    let rows: Vec<(&PathBuf, Result<Project>)> = index
        .roots()
        .iter()
        .map(|root| (root, ProjectStore::new(root).load_project()))
        .collect();

    if as_json {
        let entries: Vec<Value> = rows
            .iter()
            .map(|(root, loaded)| match loaded {
                Ok(project) => json!({
                    "id": project.id,
                    "name": project.name,
                    "root": project.root,
                    "agents": project.agents.len(),
                    "broken": false,
                }),
                Err(err) => json!({
                    "id": Value::Null,
                    "name": Value::Null,
                    "root": root,
                    "agents": 0,
                    "broken": true,
                    "error": format!("{err:#}"),
                }),
            })
            .collect();
        outln!("{}", serde_json::to_string_pretty(&entries)?);
        return Ok(ExitCode::SUCCESS);
    }

    if rows.is_empty() {
        outln!("no projects yet: create one with `ocean project create <NAME>`");
    }
    for (root, loaded) in &rows {
        match loaded {
            Ok(project) => outln!(
                "{}  {}  agents={}  id={}",
                project.name,
                project.root.display(),
                project.agents.len(),
                project.id
            ),
            Err(err) => outln!("{}  BROKEN: {err:#}", root.display()),
        }
    }
    Ok(ExitCode::SUCCESS)
}

// ----- agents --------------------------------------------------------------

fn agents_list(as_json: bool) -> Result<ExitCode> {
    let registry = AgentRegistry::load(None).context("cannot load the agent registry")?;
    if as_json {
        outln!("{}", serde_json::to_string_pretty(registry.all())?);
    } else {
        for agent in registry.all() {
            print_agent(agent);
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
fn agents_add(
    id: String,
    name: String,
    command: String,
    args: Vec<String>,
    env: Vec<String>,
    description: Option<String>,
    cwd: Option<PathBuf>,
) -> Result<ExitCode> {
    if name.trim().is_empty() {
        bail!("--name must not be empty");
    }
    let mut agent = AgentConfig::new(id, name, command);
    agent.args = args;
    agent.description = description.unwrap_or_default();
    agent.cwd = cwd;
    for pair in env {
        let (key, value) = pair
            .split_once('=')
            .with_context(|| format!("--env expects KEY=VALUE, got `{pair}`"))?;
        if key.trim().is_empty() {
            bail!("--env key must not be empty in `{pair}`");
        }
        agent.env.insert(key.trim().to_string(), value.to_string());
    }

    let mut registry = AgentRegistry::load(None).context("cannot load the agent registry")?;
    // Validates the id and the command; the stored entry is always a user entry.
    registry.upsert(agent.clone())?;
    registry.save()?;

    print_agent(&agent);
    if let Some(path) = default_user_config_path() {
        outln!("  saved to {}", path.display());
    }
    Ok(ExitCode::SUCCESS)
}

fn print_agent(agent: &AgentConfig) {
    let kind = if agent.builtin { "builtin" } else { "user" };
    outln!("{:<24} {:<7} {}", agent.id, kind, agent.name);
    let args: Vec<String> = agent
        .args
        .iter()
        .map(|arg| {
            if arg.contains(char::is_whitespace) {
                format!("{arg:?}")
            } else {
                arg.clone()
            }
        })
        .collect();
    outln!("    $ {} {}", agent.command, args.join(" "));
}

// ----- status --------------------------------------------------------------

fn status(args: StatusArgs) -> Result<ExitCode> {
    let project = resolve_project(&args.project)?;
    let store = ProjectStore::new(&project.root);
    let tasks = store
        .load_tasks()
        .with_context(|| format!("cannot read {}", store.tasks_path().display()))?;
    let details: Vec<Detail> = tasks
        .iter()
        .map(|task| Detail::of_persisted(&store, task))
        .collect();

    if args.json {
        let tasks: Vec<Value> = tasks
            .iter()
            .zip(&details)
            .map(|(task, detail)| {
                let mut value = serde_json::to_value(task)?;
                value["reason"] = json!(detail.reason);
                value["report"] = json!(detail.report);
                Ok(value)
            })
            .collect::<Result<_>>()?;
        outln!(
            "{}",
            serde_json::to_string_pretty(&json!({"project": project, "tasks": tasks}))?
        );
        return Ok(ExitCode::SUCCESS);
    }

    outln!(
        "project `{}` ({}) at {}",
        project.name,
        project.id,
        project.root.display()
    );
    if tasks.is_empty() {
        outln!("no tasks yet: run `ocean run --project <ROOT_OR_NAME> --goal <TEXT>`");
    }
    for (task, detail) in tasks.iter().zip(&details) {
        row(
            &task.id.to_string(),
            &snake(&task.role),
            task.batch,
            task.attempts,
            &snake(&task.state),
            &task.title,
            detail,
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// What a task row shows besides its snapshot fields: the verifier's verdict,
/// why the task ended and the parent report it handed back.
struct Detail {
    verdict: Option<&'static str>,
    reason: Option<String>,
    report: Option<String>,
}

impl Detail {
    /// A finished run knows all three first-hand.
    fn of_summary(task: &TaskSummary) -> Self {
        Self {
            verdict: task.verdict.map(verdict_label),
            reason: task.reason.clone(),
            report: task.report.as_ref().map(|report| report.format()),
        }
    }

    /// A persisted task keeps only its verification in `tasks.json`; the
    /// terminal reason and the report survive in the session log the
    /// orchestrator appended to, so no live orchestrator is needed.
    fn of_persisted(store: &ProjectStore, task: &Task) -> Self {
        let report = persisted_report(store, task);
        Self {
            verdict: task
                .verification
                .as_ref()
                .map(|verdict| verdict_label(verdict.verdict)),
            reason: report
                .as_deref()
                .and_then(report_reason)
                .map(str::to_string)
                .or_else(|| reason_of(task)),
            report,
        }
    }
}

/// Why a persisted task did not pass, derived from its verification: `gaps`
/// and `issues` are not empty for a PASS either, so branch on the verdict.
fn reason_of(task: &Task) -> Option<String> {
    let verification = task.verification.as_ref()?;
    let reason = match verification.verdict {
        Verdict::Pass => return None,
        Verdict::Fail | Verdict::Partial => verification.gaps.join("; "),
        // The reply carried no parseable verdict statement.
        Verdict::SchemaError => verification.issues.join("; "),
    };
    (!reason.is_empty()).then_some(reason)
}

/// The last parent report a task's session log recorded, or `None` when the log
/// is missing, unreadable or holds no report yet.
fn persisted_report(store: &ProjectStore, task: &Task) -> Option<String> {
    let raw = std::fs::read_to_string(store.session_path(task.id)).ok()?;
    raw.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["kind"] == "task_report")
        .filter_map(|entry| entry["report"].as_str().map(str::to_string))
        .next_back()
}

/// The terminal reason a parent report recorded, e.g. `paused(no_progress)`,
/// `blocked: …` or `role_mismatch: …`.
///
/// ponytail: reads the `error_message:` line of the formatted report, so a
/// reason spanning several lines shows only its first; the report printed below
/// it keeps the whole text.
fn report_reason(report: &str) -> Option<&str> {
    report
        .lines()
        .find_map(|line| line.strip_prefix("error_message: "))
        .filter(|reason| !reason.trim().is_empty())
}

/// Label of a verifier verdict; `schema error` is the host's own outcome for a
/// reply that carried no parseable `VERDICT:` statement.
fn verdict_label(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Pass => "PASS",
        Verdict::Fail => "FAIL",
        Verdict::Partial => "PARTIAL",
        Verdict::SchemaError => "schema error",
    }
}

// ----- run -----------------------------------------------------------------

async fn run_goal(args: RunArgs) -> Result<ExitCode> {
    if args.goal.trim().is_empty() {
        bail!("--goal must not be empty");
    }
    let mut project = resolve_project(&args.project)?;
    let registry = AgentRegistry::load(None).context("cannot load the agent registry")?;

    let assignment = if args.mock {
        let mut agent = AgentConfig::new("mock", "Ocean mock agent", mock_agent_command()?);
        agent.description = "scripted ACP test double, selected by --mock".to_string();
        // First, so it wins over a project agent that happens to use the id.
        project.agents.insert(0, agent);
        AgentAssignment::single("mock")
    } else if let Some(id) = &args.agent {
        let known =
            project.agents.iter().any(|agent| agent.id == *id) || registry.get(id).is_some();
        if !known {
            bail!("unknown agent `{id}`: it is configured neither in the project nor in the registry (`ocean agents list`)");
        }
        AgentAssignment::single(id.clone())
    } else {
        AgentAssignment::for_project(&project)
            .context("the project has no agent configured: pass --agent <ID> or --mock")?
    };

    let config = OrchestratorConfig {
        concurrency: args.concurrency,
        probe_interval: Duration::from_millis(args.probe_interval_ms),
        max_probes: args.max_probes,
        verify: !args.no_verify,
        ..OrchestratorConfig::default()
    };
    if !args.json {
        outln!(
            "project `{}` at {}, agent {}, concurrency {}, verify {}",
            project.name,
            project.root.display(),
            assignment.orchestrator,
            config.concurrency,
            config.verify
        );
    }

    let store = ProjectStore::new(&project.root);
    let orchestrator = Orchestrator::new(project, store, registry, config, assignment);
    let mut events = orchestrator.subscribe();
    let mut runner = tokio::spawn({
        let orchestrator = orchestrator.clone();
        let goal = args.goal.clone();
        async move { orchestrator.run(&goal).await }
    });

    let mut open = true;
    let summary = loop {
        tokio::select! {
            joined = &mut runner => break joined.context("the run task panicked")?,
            event = events.recv(), if open => match event {
                Ok(event) => print_event(&orchestrator, &event, args.json)?,
                Err(broadcast::error::RecvError::Lagged(missed)) => {
                    eprintln!("ocean: {missed} event(s) dropped, the stream is too slow");
                }
                Err(broadcast::error::RecvError::Closed) => open = false,
            },
            _ = tokio::signal::ctrl_c() => {
                eprintln!("ocean: interrupted, cancelling the run and releasing its write leases");
                tokio::spawn({
                    let orchestrator = orchestrator.clone();
                    async move {
                        // `run()` clears the cancel flag when it starts, so keep
                        // cancelling until the run is live (or give up after 1s).
                        for _ in 0..50 {
                            orchestrator.cancel().await;
                            if orchestrator.snapshot().run != RunState::Idle {
                                return;
                            }
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                    }
                });
            }
        }
    };
    while let Ok(event) = events.try_recv() {
        print_event(&orchestrator, &event, args.json)?;
    }

    print_summary(&summary, args.json)?;
    let unfinished = summary
        .tasks
        .iter()
        .filter(|task| task.state != TaskState::Completed)
        .count();
    if summary.cancelled || unfinished > 0 {
        eprintln!(
            "ocean: {unfinished} of {} task(s) did not complete{}",
            summary.tasks.len(),
            if summary.cancelled {
                " (the run was cancelled)"
            } else {
                ""
            }
        );
        return Ok(ExitCode::FAILURE);
    }
    Ok(ExitCode::SUCCESS)
}

fn print_event(orchestrator: &Orchestrator, event: &Event, as_json: bool) -> Result<()> {
    if as_json {
        outln!("{}", serde_json::to_string(event)?);
        return Ok(());
    }
    match event {
        Event::TaskStateChanged { task_id, state } => {
            let title = orchestrator
                .snapshot()
                .tasks
                .iter()
                .find(|task| task.id == *task_id)
                .map(|task| task.title.clone())
                .unwrap_or_default();
            outln!(
                "[task {}] {} title={title:?}",
                short(&task_id.to_string()),
                snake(state)
            );
        }
        Event::AgentOutput {
            agent_id, chunk, ..
        } => {
            for line in chunk.lines() {
                outln!("  [{agent_id}] {line}");
            }
        }
        Event::LockAcquired { task_id, paths } => {
            let paths: Vec<String> = paths
                .iter()
                .map(|path| path.display().to_string())
                .collect();
            outln!(
                "[task {}] lock acquired: {}",
                short(&task_id.to_string()),
                paths.join(", ")
            );
        }
        Event::LockReleased { task_id } => {
            outln!("[task {}] lock released", short(&task_id.to_string()));
        }
        Event::Verification {
            task_id,
            passed,
            issues,
        } => {
            let verdict = if *passed { "passed" } else { "failed" };
            outln!(
                "[task {}] verification {verdict}",
                short(&task_id.to_string())
            );
            for issue in issues {
                outln!("    issue: {issue}");
            }
        }
        Event::TaskReport { task_id, report } => {
            outln!("[task {}] parent report:", short(&task_id.to_string()));
            for line in report.lines() {
                outln!("    {line}");
            }
        }
        Event::ProjectUpdated { project_id } => outln!("project {project_id} updated"),
        Event::Error { task_id, message } => match task_id {
            Some(task_id) => eprintln!("error [task {}]: {message}", short(&task_id.to_string())),
            None => eprintln!("error: {message}"),
        },
    }
    Ok(())
}

fn print_summary(summary: &RunSummary, as_json: bool) -> Result<()> {
    if as_json {
        let mut value = serde_json::to_value(summary)?;
        value["type"] = json!("summary");
        outln!("{}", serde_json::to_string(&value)?);
        return Ok(());
    }
    let elapsed = (summary.finished_at - summary.started_at).num_milliseconds();
    outln!(
        "run summary: {} task(s) in {elapsed} ms, cancelled: {}",
        summary.tasks.len(),
        summary.cancelled
    );
    for task in &summary.tasks {
        row(
            &task.id.to_string(),
            &snake(&task.role),
            task.batch,
            task.attempts,
            &snake(&task.state),
            &task.title,
            &Detail::of_summary(task),
        );
    }
    Ok(())
}

// ----- shared --------------------------------------------------------------

/// A project root (a directory holding `.ocean/project.json`) or the name of a
/// remembered project. The returned root is always absolute, as ACP requires.
fn resolve_project(selector: &str) -> Result<Project> {
    let direct = ProjectStore::new(selector);
    let mut project = if direct.project_path().is_file() {
        direct
            .load_project()
            .with_context(|| format!("cannot read {}", direct.project_path().display()))?
    } else {
        let index = ProjectIndex::load_default().context("cannot read the project index")?;
        index
            .roots()
            .iter()
            .filter_map(|root| ProjectStore::new(root).load_project().ok())
            .find(|project| project.name.eq_ignore_ascii_case(selector))
            .with_context(|| {
                format!(
                    "unknown project `{selector}`: pass a project root (a directory holding \
                     .ocean/project.json) or a name from `ocean project list`"
                )
            })?
    };
    project.root = std::path::absolute(&project.root)
        .with_context(|| format!("cannot resolve the project root {}", project.root.display()))?;
    Ok(project)
}

/// `OCEAN_MOCK_AGENT`, else the mock agent next to this executable, else the
/// workspace's debug build.
fn mock_agent_command() -> Result<String> {
    if let Some(path) = std::env::var_os("OCEAN_MOCK_AGENT").filter(|value| !value.is_empty()) {
        return Ok(path.to_string_lossy().into_owned());
    }
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        candidates.push(dir.join("ocean-mock-agent"));
    }
    candidates
        .push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/ocean-mock-agent"));
    for candidate in &candidates {
        if candidate.is_file() {
            return Ok(candidate.to_string_lossy().into_owned());
        }
    }
    let tried: Vec<String> = candidates
        .iter()
        .map(|path| path.display().to_string())
        .collect();
    bail!(
        "cannot find the mock agent: set OCEAN_MOCK_AGENT or build it with \
         `cargo build -p ocean-mock-agent` (tried {})",
        tried.join(", ")
    )
}

fn row(id: &str, role: &str, batch: u32, attempts: u32, state: &str, title: &str, detail: &Detail) {
    outln!(
        "  {:<8} {:<9} batch {:<3} attempts {:<3} {:<19} {title}",
        short(id),
        role,
        batch,
        attempts,
        state
    );
    if let Some(verdict) = detail.verdict {
        outln!("           verdict: {verdict}");
    }
    if let Some(reason) = &detail.reason {
        outln!("           reason: {reason}");
    }
    if let Some(report) = &detail.report {
        outln!("           report:");
        for line in report.lines() {
            outln!("             {line}");
        }
    }
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// The snake_case name a domain enum serialises to, for text output.
fn snake<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "unknown".to_string())
}

/// Directory name for a project name: lowercase, every run of non-alphanumeric
/// characters collapsed into one `-`.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let slug = out.trim_matches('-').to_string();
    if slug.is_empty() {
        "project".to_string()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocean_core::domain::{Role, VerificationResult};

    #[test]
    fn slug_lowercases_and_collapses_separators() {
        assert_eq!(slug("Demo Project"), "demo-project");
        assert_eq!(slug("  Ocean//CLI  "), "ocean-cli");
        assert_eq!(slug("我的项目"), "我的项目");
        assert_eq!(slug("--"), "project");
        assert_eq!(slug(""), "project");
    }

    #[test]
    fn short_id_never_panics_on_a_short_string() {
        assert_eq!(short("3f2a1b9c-0000"), "3f2a1b9c");
        assert_eq!(short("abc"), "abc");
    }

    #[test]
    fn snake_renders_the_serialised_name() {
        assert_eq!(snake(&TaskState::AwaitingCompletion), "awaiting_completion");
        assert_eq!(snake(&RunState::Finished), "finished");
    }

    #[test]
    fn every_verdict_has_its_own_label() {
        assert_eq!(verdict_label(Verdict::Pass), "PASS");
        assert_eq!(verdict_label(Verdict::Fail), "FAIL");
        assert_eq!(verdict_label(Verdict::Partial), "PARTIAL");
        assert_eq!(verdict_label(Verdict::SchemaError), "schema error");
    }

    #[test]
    fn a_persisted_reason_branches_on_the_verdict_and_not_on_the_gaps() {
        let mut task = Task::new("t", "p", Role::Coder);
        task.verification = Some(VerificationResult::new(
            Verdict::Pass,
            vec!["a bullet the verifier mentioned".to_string()],
            "VERDICT: PASS".to_string(),
        ));
        assert_eq!(
            reason_of(&task),
            None,
            "a PASS carries gaps that are no issues"
        );

        task.verification = Some(VerificationResult::new(
            Verdict::Partial,
            vec!["evidence is missing".to_string()],
            "VERDICT: PARTIAL".to_string(),
        ));
        assert_eq!(reason_of(&task).as_deref(), Some("evidence is missing"));

        task.verification = Some(VerificationResult::new(
            Verdict::SchemaError,
            Vec::new(),
            "looks fine to me".to_string(),
        ));
        assert!(
            reason_of(&task).is_some_and(|reason| reason.contains("could not be parsed")),
            "a schema error must say the verdict was unreadable"
        );
    }

    #[test]
    fn a_report_hands_back_the_terminal_reason_it_recorded() {
        let report = "run_status: failed\n\
                      model_verdict: missing\n\
                      error_message: paused(no_progress)\n";
        assert_eq!(report_reason(report), Some("paused(no_progress)"));
        assert_eq!(
            report_reason("run_status: completed\nerror_message: \n"),
            None
        );
    }
}
