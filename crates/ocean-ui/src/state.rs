//! Pure view-model of the agent board: what the UI draws, folded from the
//! orchestrator's events and snapshots. No gpui types here, so every part of it
//! is testable without a window.

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use ocean_core::domain::{Role, Task, TaskState};
use ocean_core::events::Event;
use ocean_core::lock::LeaseInfo;
use ocean_orchestrator::{RunSnapshot, RunState};
use uuid::Uuid;

/// Output lines kept per task; older lines are dropped.
pub const MAX_OUTPUT_LINES: usize = 200;
/// Error messages kept on the board; older ones are dropped.
pub const MAX_ERRORS: usize = 20;
/// Output lines shown on one task card.
pub const OUTPUT_TAIL: usize = 8;

/// Streaming output of one task: the complete lines plus the line still being
/// written, because a chunk may stop in the middle of a line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputLog {
    lines: Vec<String>,
    pending: String,
}

impl OutputLog {
    /// Append a chunk, keeping at most [`MAX_OUTPUT_LINES`] complete lines.
    pub fn push(&mut self, chunk: &str) {
        let mut parts = chunk.split('\n');
        if let Some(first) = parts.next() {
            self.pending.push_str(first.trim_end_matches('\r'));
        }
        for part in parts {
            let line = std::mem::take(&mut self.pending);
            self.lines.push(line);
            self.pending.push_str(part.trim_end_matches('\r'));
        }
        if self.lines.len() > MAX_OUTPUT_LINES {
            let excess = self.lines.len() - MAX_OUTPUT_LINES;
            self.lines.drain(..excess);
        }
    }

    /// The last `n` lines, the unfinished one included.
    pub fn tail(&self, n: usize) -> Vec<&str> {
        let mut all: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        if !self.pending.is_empty() {
            all.push(self.pending.as_str());
        }
        all.split_off(all.len().saturating_sub(n))
    }
}

/// Verdict of the independent verifier, as published by `Event::Verification`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub passed: bool,
    pub issues: Vec<String>,
}

/// Everything the board draws for the selected project.
#[derive(Clone, Debug, Default)]
pub struct Board {
    pub run: RunState,
    pub tasks: Vec<Task>,
    pub leases: Vec<LeaseInfo>,
    output: HashMap<Uuid, OutputLog>,
    verdicts: HashMap<Uuid, Verdict>,
    errors: Vec<String>,
}

impl Board {
    pub fn new() -> Self {
        Self::default()
    }

    /// Show the tasks persisted in a project's `.ocean/tasks.json`; anything
    /// remembered from a previous project or run is dropped.
    pub fn load_persisted(&mut self, tasks: Vec<Task>) {
        *self = Self {
            tasks,
            ..Self::default()
        };
    }

    /// The authoritative state of a run: tasks, held leases and run state.
    /// Output and verdicts of tasks that no longer exist are forgotten.
    pub fn apply_snapshot(&mut self, snapshot: RunSnapshot) {
        self.run = snapshot.run;
        self.tasks = snapshot.tasks;
        self.leases = snapshot.leases;
        let live: HashSet<Uuid> = self.tasks.iter().map(|task| task.id).collect();
        self.output.retain(|id, _| live.contains(id));
        self.verdicts.retain(|id, _| live.contains(id));
    }

    /// Fold one event in. Events alone keep the board current for output,
    /// verdicts, task states and locks; snapshots correct the rest.
    pub fn apply_event(&mut self, event: Event) {
        match event {
            Event::TaskStateChanged { task_id, state } => {
                if let Some(task) = self.tasks.iter_mut().find(|task| task.id == task_id) {
                    task.set_state(state);
                }
            }
            Event::AgentOutput { task_id, chunk, .. } => {
                self.output.entry(task_id).or_default().push(&chunk);
            }
            Event::LockAcquired { task_id, paths } => {
                self.leases.retain(|lease| lease.task_id != task_id);
                self.leases.push(LeaseInfo {
                    task_id,
                    paths,
                    acquired_at: Utc::now(),
                });
            }
            Event::LockReleased { task_id } => {
                self.leases.retain(|lease| lease.task_id != task_id);
            }
            Event::Verification {
                task_id,
                passed,
                issues,
            } => {
                self.verdicts.insert(task_id, Verdict { passed, issues });
            }
            Event::ProjectUpdated { .. } => {}
            Event::Error { task_id, message } => {
                let owner = task_id
                    .and_then(|id| self.tasks.iter().find(|task| task.id == id))
                    .map(|task| format!("[{}] ", task.title))
                    .unwrap_or_default();
                self.errors.push(format!("{owner}{message}"));
                if self.errors.len() > MAX_ERRORS {
                    let excess = self.errors.len() - MAX_ERRORS;
                    self.errors.drain(..excess);
                }
            }
        }
    }

    pub fn output(&self, task_id: Uuid) -> Option<&OutputLog> {
        self.output.get(&task_id)
    }

    pub fn verdict(&self, task_id: Uuid) -> Option<&Verdict> {
        self.verdicts.get(&task_id)
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// `true` while the orchestrator is planning or executing.
    pub fn is_running(&self) -> bool {
        matches!(self.run, RunState::Planning | RunState::Running)
    }

    /// Title of a task, or a short placeholder for one that is already gone.
    pub fn task_title(&self, task_id: Uuid) -> String {
        self.tasks
            .iter()
            .find(|task| task.id == task_id)
            .map(|task| task.title.clone())
            .unwrap_or_else(|| "未知任务".to_string())
    }
}

/// Chinese label of a task state.
pub fn state_label(state: TaskState) -> &'static str {
    match state {
        TaskState::Pending => "待调度",
        TaskState::Queued => "排队中",
        TaskState::Running => "执行中",
        TaskState::AwaitingCompletion => "等待完成确认",
        TaskState::Verifying => "验证中",
        TaskState::Completed => "已完成",
        TaskState::Failed => "失败",
        TaskState::Cancelled => "已取消",
    }
}

/// Chinese label of a role.
pub fn role_label(role: Role) -> &'static str {
    match role {
        Role::Orchestrator => "主代理",
        Role::Coder => "编码",
        Role::Verifier => "验证",
        Role::Docs => "文档",
    }
}

/// Chinese label of a run state.
pub fn run_label(run: RunState) -> &'static str {
    match run {
        RunState::Idle => "空闲",
        RunState::Planning => "规划中",
        RunState::Running => "运行中",
        RunState::Cancelled => "已取消",
        RunState::Finished => "已结束",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(title: &str) -> Task {
        Task::new(title, "prompt", Role::Coder)
    }

    fn snapshot(tasks: Vec<Task>, leases: Vec<LeaseInfo>, run: RunState) -> RunSnapshot {
        RunSnapshot {
            project_id: Uuid::new_v4(),
            run,
            tasks,
            leases,
        }
    }

    #[test]
    fn output_joins_partial_chunks_into_lines() {
        let mut log = OutputLog::default();
        log.push("hello ");
        log.push("world\nsecond");
        log.push(" line\r\n");

        assert_eq!(
            log.tail(10),
            vec!["hello world", "second line"],
            "a chunk that stops mid-line must continue the next one"
        );
    }

    #[test]
    fn output_keeps_only_the_last_lines_and_tail_is_bounded() {
        let mut log = OutputLog::default();
        for index in 0..MAX_OUTPUT_LINES + 25 {
            log.push(&format!("line {index}\n"));
        }

        let tail = log.tail(OUTPUT_TAIL);
        assert_eq!(tail.len(), OUTPUT_TAIL);
        assert_eq!(tail[OUTPUT_TAIL - 1], format!("line {}", MAX_OUTPUT_LINES + 24));
        assert_eq!(log.tail(MAX_OUTPUT_LINES).len(), MAX_OUTPUT_LINES);
        assert!(!log.tail(MAX_OUTPUT_LINES).contains(&"line 0"));
    }

    #[test]
    fn a_state_change_event_moves_the_task() {
        let mut board = Board::new();
        let task = task("add parser");
        let id = task.id;
        board.load_persisted(vec![task]);

        board.apply_event(Event::TaskStateChanged {
            task_id: id,
            state: TaskState::Running,
        });

        assert_eq!(board.tasks[0].state, TaskState::Running);
    }

    #[test]
    fn output_chunks_are_kept_per_task() {
        let mut board = Board::new();
        let first = task("first");
        let second = task("second");
        let (first_id, second_id) = (first.id, second.id);
        board.load_persisted(vec![first, second]);

        board.apply_event(Event::AgentOutput {
            task_id: first_id,
            agent_id: "coder".to_string(),
            chunk: "one\n".to_string(),
        });
        board.apply_event(Event::AgentOutput {
            task_id: second_id,
            agent_id: "coder".to_string(),
            chunk: "two\n".to_string(),
        });

        assert_eq!(board.output(first_id).unwrap().tail(5), vec!["one"]);
        assert_eq!(board.output(second_id).unwrap().tail(5), vec!["two"]);
        assert!(board.output(Uuid::new_v4()).is_none());
    }

    #[test]
    fn a_verification_event_records_the_verdict() {
        let mut board = Board::new();
        let id = Uuid::new_v4();

        board.apply_event(Event::Verification {
            task_id: id,
            passed: false,
            issues: vec!["no test for empty input".to_string()],
        });

        let verdict = board.verdict(id).expect("verdict recorded");
        assert!(!verdict.passed);
        assert_eq!(verdict.issues, vec!["no test for empty input".to_string()]);
    }

    #[test]
    fn lock_events_add_and_release_a_lease() {
        let mut board = Board::new();
        let id = Uuid::new_v4();
        let paths = vec![std::path::PathBuf::from("src/lib.rs")];

        board.apply_event(Event::LockAcquired {
            task_id: id,
            paths: paths.clone(),
        });
        board.apply_event(Event::LockAcquired {
            task_id: id,
            paths: paths.clone(),
        });
        assert_eq!(board.leases.len(), 1, "one lease per task");
        assert_eq!(board.leases[0].paths, paths);

        board.apply_event(Event::LockReleased { task_id: id });
        assert!(board.leases.is_empty());
    }

    #[test]
    fn errors_name_their_task_and_are_capped() {
        let mut board = Board::new();
        let task = task("add parser");
        let id = task.id;
        board.load_persisted(vec![task]);

        board.apply_event(Event::Error {
            task_id: Some(id),
            message: "boom".to_string(),
        });
        board.apply_event(Event::Error {
            task_id: None,
            message: "planning failed".to_string(),
        });
        assert_eq!(board.errors(), ["[add parser] boom", "planning failed"]);

        for index in 0..MAX_ERRORS + 5 {
            board.apply_event(Event::Error {
                task_id: None,
                message: format!("error {index}"),
            });
        }

        assert_eq!(board.errors().len(), MAX_ERRORS);
        assert_eq!(
            board.errors().last().unwrap(),
            &format!("error {}", MAX_ERRORS + 4)
        );
        assert!(
            !board.errors().iter().any(|error| error.contains("boom")),
            "the oldest errors are dropped"
        );
    }

    #[test]
    fn a_snapshot_replaces_the_run_and_forgets_vanished_tasks() {
        let mut board = Board::new();
        let gone = task("gone");
        let kept = task("kept");
        let (gone_id, kept_id) = (gone.id, kept.id);
        board.load_persisted(vec![gone, kept]);
        board.apply_event(Event::AgentOutput {
            task_id: gone_id,
            agent_id: "coder".to_string(),
            chunk: "stale\n".to_string(),
        });
        board.apply_event(Event::AgentOutput {
            task_id: kept_id,
            agent_id: "coder".to_string(),
            chunk: "fresh\n".to_string(),
        });
        board.apply_event(Event::Verification {
            task_id: gone_id,
            passed: true,
            issues: Vec::new(),
        });

        let mut survivor = task("kept");
        survivor.id = kept_id;
        survivor.attempts = 2;
        board.apply_snapshot(snapshot(vec![survivor], Vec::new(), RunState::Running));

        assert_eq!(board.run, RunState::Running);
        assert_eq!(board.tasks.len(), 1);
        assert_eq!(board.tasks[0].attempts, 2);
        assert!(board.is_running());
        assert!(board.output(gone_id).is_none(), "output of a vanished task is dropped");
        assert!(board.verdict(gone_id).is_none());
        assert_eq!(board.output(kept_id).unwrap().tail(5), vec!["fresh"]);
    }

    #[test]
    fn loading_persisted_tasks_clears_the_previous_run() {
        let mut board = Board::new();
        let old = task("old");
        let old_id = old.id;
        board.load_persisted(vec![old]);
        board.apply_event(Event::AgentOutput {
            task_id: old_id,
            agent_id: "coder".to_string(),
            chunk: "output\n".to_string(),
        });
        board.apply_snapshot(snapshot(Vec::new(), Vec::new(), RunState::Finished));

        board.load_persisted(vec![task("new")]);

        assert_eq!(board.run, RunState::Idle);
        assert_eq!(board.tasks.len(), 1);
        assert_eq!(board.tasks[0].title, "new");
        assert!(board.errors().is_empty());
        assert!(board.output(old_id).is_none());
        assert!(!board.is_running());
    }

    #[test]
    fn a_lease_of_an_unknown_task_still_has_a_title() {
        let board = Board::new();
        assert_eq!(board.task_title(Uuid::new_v4()), "未知任务");
    }

    #[test]
    fn labels_are_chinese_and_distinct() {
        let states = [
            TaskState::Pending,
            TaskState::Queued,
            TaskState::Running,
            TaskState::AwaitingCompletion,
            TaskState::Verifying,
            TaskState::Completed,
            TaskState::Failed,
            TaskState::Cancelled,
        ];
        let mut labels: Vec<&str> = states.iter().map(|state| state_label(*state)).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), states.len(), "every state has its own label");

        assert_eq!(role_label(Role::Orchestrator), "主代理");
        assert_eq!(role_label(Role::Coder), "编码");
        assert_eq!(role_label(Role::Verifier), "验证");
        assert_eq!(role_label(Role::Docs), "文档");
        assert_eq!(run_label(RunState::Idle), "空闲");
        assert_eq!(run_label(RunState::Planning), "规划中");
        assert_eq!(run_label(RunState::Running), "运行中");
        assert_eq!(run_label(RunState::Cancelled), "已取消");
        assert_eq!(run_label(RunState::Finished), "已结束");
    }
}
