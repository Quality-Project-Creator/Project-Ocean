//! The orchestrator is tokio-based while gpui has its own executor, so the run
//! lives on a dedicated thread with a current-thread tokio runtime. Its
//! broadcast events and the snapshots that follow them are forwarded over a
//! channel the UI awaits on the gpui executor, which keeps the render loop free.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ocean_core::context::ProjectStore;
use ocean_core::domain::Project;
use ocean_core::events::Event;
use ocean_core::registry::AgentRegistry;
use ocean_orchestrator::{
    AgentAssignment, Orchestrator, OrchestratorConfig, RunSnapshot, RunSummary,
};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use uuid::Uuid;

/// What the UI asks the runtime thread to do.
pub enum Command {
    Run {
        project: Project,
        registry: AgentRegistry,
        agent_id: String,
        goal: String,
    },
    /// Answer the question a parked task is waiting on; with no live run the
    /// orchestrator answers from the persisted snapshot.
    Answer {
        project: Project,
        registry: AgentRegistry,
        agent_id: String,
        task_id: Uuid,
        answer: String,
    },
    Cancel,
}

/// What the runtime thread reports back.
pub enum Update {
    Event(Event),
    Snapshot(RunSnapshot),
    Finished(RunSummary),
    /// The answer was recorded and the task ran again.
    Answered(Uuid),
    Failed(String),
}

/// One update, tagged with the project whose run produced it so the UI can
/// ignore the ones belonging to a project it is no longer showing.
pub struct Message {
    pub project_id: Uuid,
    pub update: Update,
}

/// Handle to the orchestrator thread; the messages come back on the receiver
/// returned alongside it.
pub struct Bridge {
    commands: UnboundedSender<Command>,
}

impl Bridge {
    pub fn spawn() -> (Self, UnboundedReceiver<Message>) {
        let (commands, command_rx) = unbounded_channel();
        let (messages, message_rx) = unbounded_channel();
        std::thread::spawn(move || run_thread(command_rx, messages));
        (Self { commands }, message_rx)
    }

    pub fn start(&self, project: Project, registry: AgentRegistry, agent_id: String, goal: String) {
        let _ = self.commands.send(Command::Run {
            project,
            registry,
            agent_id,
            goal,
        });
    }

    pub fn cancel(&self) {
        let _ = self.commands.send(Command::Cancel);
    }

    /// Answer the question a parked task is waiting on.
    pub fn answer(
        &self,
        project: Project,
        registry: AgentRegistry,
        agent_id: String,
        task_id: Uuid,
        answer: String,
    ) {
        let _ = self.commands.send(Command::Answer {
            project,
            registry,
            agent_id,
            task_id,
            answer,
        });
    }
}

/// Owns the runtime for as long as the UI keeps its command sender alive.
fn run_thread(mut commands: UnboundedReceiver<Command>, messages: UnboundedSender<Message>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("cannot build the tokio runtime");
    // `spawn_local` keeps the orchestrator futures off the Send bound, which the
    // current-thread runtime does not need.
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async move {
        let busy = Arc::new(AtomicBool::new(false));
        let mut current: Option<Orchestrator> = None;
        while let Some(command) = commands.recv().await {
            match command {
                Command::Run {
                    project,
                    registry,
                    agent_id,
                    goal,
                } => {
                    let project_id = project.id;
                    if busy.load(Ordering::SeqCst) {
                        let _ = messages.send(Message {
                            project_id,
                            update: Update::Failed("已有运行在进行中".to_string()),
                        });
                        continue;
                    }
                    busy.store(true, Ordering::SeqCst);
                    let store = ProjectStore::new(&project.root);
                    let assignment = AgentAssignment::single(agent_id);
                    let orchestrator = Orchestrator::new(
                        project,
                        store,
                        registry,
                        OrchestratorConfig::default(),
                        assignment,
                    );
                    current = Some(orchestrator.clone());
                    let forwarder = tokio::task::spawn_local(forward(
                        orchestrator.subscribe(),
                        orchestrator.clone(),
                        messages.clone(),
                    ));
                    let runner = orchestrator.clone();
                    let messages = messages.clone();
                    let busy = Arc::clone(&busy);
                    tokio::task::spawn_local(async move {
                        let summary = runner.run(&goal).await;
                        forwarder.abort();
                        let _ = messages.send(Message {
                            project_id,
                            update: Update::Snapshot(runner.snapshot()),
                        });
                        let _ = messages.send(Message {
                            project_id,
                            update: Update::Finished(summary),
                        });
                        busy.store(false, Ordering::SeqCst);
                    });
                }
                Command::Answer {
                    project,
                    registry,
                    agent_id,
                    task_id,
                    answer,
                } => {
                    let project_id = project.id;
                    if busy.load(Ordering::SeqCst) {
                        let _ = messages.send(Message {
                            project_id,
                            update: Update::Failed("已有运行在进行中".to_string()),
                        });
                        continue;
                    }
                    busy.store(true, Ordering::SeqCst);
                    let orchestrator = match current.clone() {
                        Some(live) => live,
                        None => {
                            let store = ProjectStore::new(&project.root);
                            let orchestrator = Orchestrator::new(
                                project,
                                store,
                                registry,
                                OrchestratorConfig::default(),
                                AgentAssignment::single(agent_id),
                            );
                            current = Some(orchestrator.clone());
                            orchestrator
                        }
                    };
                    let forwarder = tokio::task::spawn_local(forward(
                        orchestrator.subscribe(),
                        orchestrator.clone(),
                        messages.clone(),
                    ));
                    let messages = messages.clone();
                    let busy = Arc::clone(&busy);
                    tokio::task::spawn_local(async move {
                        let outcome = orchestrator.answer(task_id, &answer).await;
                        forwarder.abort();
                        let _ = messages.send(Message {
                            project_id,
                            update: Update::Snapshot(orchestrator.snapshot()),
                        });
                        let _ = messages.send(Message {
                            project_id,
                            update: match outcome {
                                Ok(()) => Update::Answered(task_id),
                                Err(err) => Update::Failed(format!("回答失败：{err:#}")),
                            },
                        });
                        busy.store(false, Ordering::SeqCst);
                    });
                }
                Command::Cancel => {
                    if let Some(orchestrator) = current.clone() {
                        tokio::task::spawn_local(async move { orchestrator.cancel().await });
                    }
                }
            }
        }
    });
}

/// Every event of a run, each one followed by a fresh snapshot so tasks, leases
/// and the run state never lag behind the output.
async fn forward(
    mut events: tokio::sync::broadcast::Receiver<Event>,
    orchestrator: Orchestrator,
    messages: UnboundedSender<Message>,
) {
    let project_id = orchestrator.snapshot().project_id;
    loop {
        // ponytail: one snapshot per event, which clones every task; debounce
        // or batch here if a run ever streams thousands of chunks per second.
        let update = match events.recv().await {
            Ok(event) => Update::Event(event),
            Err(RecvError::Lagged(missed)) => {
                Update::Failed(format!("事件流落后 {missed} 条，已跳过"))
            }
            Err(RecvError::Closed) => break,
        };
        let _ = messages.send(Message { project_id, update });
        let _ = messages.send(Message {
            project_id,
            update: Update::Snapshot(orchestrator.snapshot()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use ocean_core::domain::{AgentConfig, Role, Task, TaskState};
    use ocean_core::projects::create_project;

    /// The whole plumbing without a window: the runtime thread starts, drives an
    /// orchestrator whose agent cannot be launched, and forwards what it emits.
    #[tokio::test]
    async fn a_run_forwards_its_events_and_its_summary() {
        let root = std::env::temp_dir().join(format!("ocean-ui-bridge-{}", Uuid::new_v4()));
        let project = create_project("Bridge", &root, Vec::new()).unwrap();
        let project_id = project.id;
        let mut registry =
            AgentRegistry::load(Some(root.join("agents.toml"))).expect("built-ins load");
        registry
            .upsert(AgentConfig::new(
                "missing",
                "Missing",
                "/nonexistent/ocean-test-agent",
            ))
            .unwrap();

        let (bridge, mut messages) = Bridge::spawn();
        bridge.start(
            project,
            registry,
            "missing".to_string(),
            "ship the parser".to_string(),
        );

        let mut events = 0;
        let mut summary = None;
        while let Ok(Some(message)) =
            tokio::time::timeout(Duration::from_secs(60), messages.recv()).await
        {
            assert_eq!(message.project_id, project_id);
            match message.update {
                Update::Event(_) => events += 1,
                Update::Snapshot(_) => {}
                Update::Answered(_) => {}
                Update::Failed(_) => {}
                Update::Finished(run) => {
                    summary = Some(run);
                    break;
                }
            }
        }
        let _ = std::fs::remove_dir_all(&root);

        assert!(events > 0, "the run must forward its events");
        let summary = summary.expect("the run must finish");
        assert_eq!(summary.tasks.len(), 1, "the fallback plan is one task");
        assert!(!summary.cancelled);
    }

    /// Without a live run the orchestrator answers from `.ocean/tasks.json`,
    /// and the unfinished tasks of that snapshot are left alone.
    #[tokio::test]
    async fn answering_a_persisted_parked_task_works_while_other_tasks_are_unfinished() {
        let root = std::env::temp_dir().join(format!("ocean-ui-bridge-answer-{}", Uuid::new_v4()));
        let project = create_project("Bridge", &root, Vec::new()).unwrap();
        let project_id = project.id;
        let mut registry =
            AgentRegistry::load(Some(root.join("agents.toml"))).expect("built-ins load");
        registry
            .upsert(AgentConfig::new(
                "missing",
                "Missing",
                "/nonexistent/ocean-test-agent",
            ))
            .unwrap();

        let store = ProjectStore::new(&root);
        let other = Task::new("still queued", "do the other thing", Role::Coder);
        let mut parked = Task::new("needs a person", "do the thing", Role::Coder);
        parked.depends_on = vec![other.id];
        parked.set_state(TaskState::AwaitingHuman);
        let parked_id = parked.id;
        store
            .save_tasks(&[parked, other.clone()])
            .expect("persist the snapshot");

        let (bridge, mut messages) = Bridge::spawn();
        bridge.answer(
            project,
            registry,
            "missing".to_string(),
            parked_id,
            "use postgres".to_string(),
        );

        let mut answered = None;
        let mut failure = None;
        while let Ok(Some(message)) =
            tokio::time::timeout(Duration::from_secs(60), messages.recv()).await
        {
            assert_eq!(message.project_id, project_id);
            match message.update {
                Update::Answered(id) => {
                    answered = Some(id);
                    break;
                }
                Update::Failed(reason) => failure = Some(reason),
                _ => {}
            }
        }
        let tasks = store.load_tasks().expect("tasks.json");
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(answered, Some(parked_id), "{failure:?}");
        assert_eq!(
            tasks.iter().find(|task| task.id == other.id),
            Some(&other),
            "the unfinished task must stay as it was persisted"
        );
    }
}
