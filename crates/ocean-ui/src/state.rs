//! Pure view-model of the agent board: what the UI draws, folded from the
//! orchestrator's events and snapshots. No gpui types here, so every part of it
//! is testable without a window.

use std::collections::{HashMap, HashSet};

use chrono::Utc;
use ocean_core::domain::{Attention, Role, Task, TaskState, VerificationResult};
use ocean_core::events::Event;
use ocean_core::lock::LeaseInfo;
use ocean_core::verdict::Verdict;
use ocean_orchestrator::{RunSnapshot, RunState};
use uuid::Uuid;

/// Output lines kept per task; older lines are dropped.
pub const MAX_OUTPUT_LINES: usize = 200;
/// Error messages kept on the board; older ones are dropped.
pub const MAX_ERRORS: usize = 20;
/// Output lines shown on one task card.
pub const OUTPUT_TAIL: usize = 8;
/// Parent report lines shown on one task card.
pub const REPORT_LINES: usize = 8;
/// Steps kept per task; older ones are dropped.
pub const MAX_STEPS: usize = 60;
/// Characters of one step row.
pub const STEP_CHARS: usize = 120;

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

/// One row of a task's steps list: what the agent did, folded from the event
/// stream and never persisted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// What happened, in a word.
    pub verb: &'static str,
    /// What it said or touched.
    pub detail: String,
    /// How many times in a row the same thing happened.
    pub repeat: u32,
}

/// One answered permission request, as the task's session log recorded it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionRow {
    /// The tool call's title, or its id when the agent sent no title.
    pub tool_call: String,
    /// The programmatic tool name the agent asked with, when it sent one.
    pub tool_name: Option<String>,
    /// The exact arguments the agent asked with, as JSON text and in full;
    /// `None` when the agent sent none.
    pub arguments: Option<String>,
    /// What the policy answered: `allow`, `deny` or `select`.
    pub decision: String,
    /// The option id sent to the agent, when one was.
    pub selected: Option<String>,
    /// Why the policy refused, when it had a reason to give.
    pub reason: Option<String>,
}

/// Everything the board draws for the selected project.
#[derive(Clone, Debug, Default)]
pub struct Board {
    pub run: RunState,
    pub tasks: Vec<Task>,
    pub leases: Vec<LeaseInfo>,
    output: HashMap<Uuid, OutputLog>,
    reports: HashMap<Uuid, String>,
    errors: Vec<String>,
    attentions: HashMap<Uuid, Attention>,
    steps: HashMap<Uuid, Vec<Step>>,
    permissions: HashMap<Uuid, Vec<PermissionRow>>,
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
    /// Output and reports of tasks that no longer exist are forgotten.
    pub fn apply_snapshot(&mut self, snapshot: RunSnapshot) {
        self.run = snapshot.run;
        self.tasks = snapshot.tasks;
        self.leases = snapshot.leases;
        let live: HashSet<Uuid> = self.tasks.iter().map(|task| task.id).collect();
        self.output.retain(|id, _| live.contains(id));
        self.reports.retain(|id, _| live.contains(id));
        self.attentions.retain(|id, _| live.contains(id));
        self.steps.retain(|id, _| live.contains(id));
        self.permissions.retain(|id, _| live.contains(id));
    }

    /// Fold one event in. Events alone keep the board current for output,
    /// parent reports, task states, locks, questions and the steps list;
    /// snapshots correct the rest.
    pub fn apply_event(&mut self, event: Event) {
        match event {
            Event::TaskStateChanged { task_id, state } => {
                if let Some(task) = self.tasks.iter_mut().find(|task| task.id == task_id) {
                    task.set_state(state);
                }
                if state != TaskState::AwaitingHuman {
                    self.attentions.remove(&task_id);
                }
                self.push_step(task_id, "状态", state_label(state).to_string());
            }
            Event::AgentOutput { task_id, chunk, .. } => {
                self.output.entry(task_id).or_default().push(&chunk);
                let line = chunk
                    .lines()
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or_default();
                if !line.is_empty() {
                    self.push_step(task_id, "输出", clip(line, STEP_CHARS));
                }
            }
            Event::LockAcquired { task_id, paths } => {
                let held = paths
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("、");
                self.leases.retain(|lease| lease.task_id != task_id);
                self.leases.push(LeaseInfo {
                    task_id,
                    paths,
                    acquired_at: Utc::now(),
                });
                self.push_step(task_id, "写租约", held);
            }
            Event::LockReleased { task_id } => {
                self.leases.retain(|lease| lease.task_id != task_id);
                self.push_step(task_id, "写租约", "已释放".to_string());
            }
            // The event carries only `passed` / `issues`; the verdict kind and
            // the gaps the card shows ride on the task of the snapshot that
            // follows it.
            Event::Verification {
                task_id,
                passed,
                issues,
            } => {
                let detail = if passed {
                    "通过".to_string()
                } else {
                    format!("未通过：{}", issues.join("；"))
                };
                self.push_step(task_id, "校验", detail);
            }
            Event::Attention {
                task_id,
                question,
                question_for,
            } => {
                self.push_step(task_id, "需要你", clip(&question, STEP_CHARS));
                self.attentions.insert(
                    task_id,
                    Attention {
                        task_id,
                        question,
                        question_for,
                    },
                );
            }
            Event::TaskReport { task_id, report } => {
                self.reports.insert(task_id, report);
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

    /// Append one step row, folding a row identical to the last one into a
    /// repeat count so a loop of the same thing reads as one line.
    fn push_step(&mut self, task_id: Uuid, verb: &'static str, detail: String) {
        let steps = self.steps.entry(task_id).or_default();
        if let Some(last) = steps
            .last_mut()
            .filter(|last| last.verb == verb && last.detail == detail)
        {
            last.repeat += 1;
            return;
        }
        steps.push(Step {
            verb,
            detail,
            repeat: 1,
        });
        if steps.len() > MAX_STEPS {
            let excess = steps.len() - MAX_STEPS;
            steps.drain(..excess);
        }
    }

    pub fn output(&self, task_id: Uuid) -> Option<&OutputLog> {
        self.output.get(&task_id)
    }

    /// The latest parent report of a task, as the `key: value` lines the
    /// orchestrator formatted.
    pub fn report(&self, task_id: Uuid) -> Option<&str> {
        self.reports.get(&task_id).map(String::as_str)
    }

    /// The question a parked task is waiting on, while it waits for a person.
    pub fn attention(&self, task_id: Uuid) -> Option<&Attention> {
        self.attentions.get(&task_id)
    }

    /// What the agent did, oldest first; empty for a task the board never saw
    /// work on.
    pub fn steps(&self, task_id: Uuid) -> &[Step] {
        self.steps.get(&task_id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The permission decisions a task's session log recorded, oldest first.
    pub fn permissions(&self, task_id: Uuid) -> &[PermissionRow] {
        self.permissions
            .get(&task_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Remember what a task's session log says about the permissions it asked
    /// for; the log is the only place the decisions are written.
    pub fn set_permissions(&mut self, task_id: Uuid, rows: Vec<PermissionRow>) {
        self.permissions.insert(task_id, rows);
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
        TaskState::AwaitingHuman => "等待你的回答",
        TaskState::Verifying => "验证中",
        TaskState::Completed => "已完成",
        TaskState::Failed => "失败",
        TaskState::Cancelled => "已取消",
    }
}

/// Chinese label of a terminal reason, or `None` for one this build does not
/// know, so an unknown reason is still shown as it was recorded.
pub fn reason_label(reason: &str) -> Option<&'static str> {
    if reason.starts_with("paused(no_substantive_progress)") {
        Some("没有实质进展")
    } else if reason.starts_with("paused(no_progress_after_completion_claim)") {
        Some("上报完成后没有进展")
    } else if reason.starts_with("paused(no_progress)") {
        Some("缺口反复未变")
    } else if reason.starts_with("drifted_from_objective") {
        Some("偏离目标")
    } else if reason.starts_with("blocked:") {
        Some("受阻")
    } else if reason.starts_with("role_mismatch:") {
        Some("角色不匹配")
    } else if reason.starts_with("dropped:") {
        Some("没有可做的事")
    } else {
        None
    }
}

/// The tasks that need a person, most urgent first: the ones waiting for an
/// answer, then the ones that failed, which is also how a blocked task ends.
pub fn needs_you(tasks: &[Task]) -> Vec<&Task> {
    let mut needing: Vec<&Task> = tasks
        .iter()
        .filter(|task| matches!(task.state, TaskState::AwaitingHuman | TaskState::Failed))
        .collect();
    needing.sort_by_key(|task| task.state != TaskState::AwaitingHuman);
    needing
}

/// The healthy tasks grouped by state, in lifecycle order, as the compact rows
/// the top of the board folds them into.
pub fn healthy_groups(tasks: &[Task]) -> Vec<(TaskState, usize)> {
    const ORDER: [TaskState; 7] = [
        TaskState::Pending,
        TaskState::Queued,
        TaskState::Running,
        TaskState::AwaitingCompletion,
        TaskState::Verifying,
        TaskState::Completed,
        TaskState::Cancelled,
    ];
    ORDER
        .iter()
        .filter_map(|state| {
            let count = tasks.iter().filter(|task| task.state == *state).count();
            (count > 0).then_some((*state, count))
        })
        .collect()
}

/// The permission decisions a task's session log recorded, oldest first.
pub fn permission_rows(session_log: &str) -> Vec<PermissionRow> {
    session_log
        .lines()
        .filter(|line| json_string_field(line, "kind").as_deref() == Some("permission"))
        .map(|line| PermissionRow {
            tool_call: json_string_field(line, "tool_call").unwrap_or_default(),
            tool_name: json_string_field(line, "tool_name"),
            arguments: json_string_field(line, "arguments"),
            decision: json_string_field(line, "decision").unwrap_or_default(),
            selected: json_string_field(line, "selected"),
            reason: json_string_field(line, "reason"),
        })
        .collect()
}

/// Characters of one permission row's arguments shown before it is expanded.
pub const ARGUMENT_CHARS: usize = 400;

/// The arguments as the row shows them: the full text when `expanded`, else cut
/// to [`ARGUMENT_CHARS`]. `None` when the agent sent no arguments.
pub fn argument_text(row: &PermissionRow, expanded: bool) -> Option<String> {
    let arguments = row.arguments.as_deref()?;
    Some(if expanded {
        arguments.to_string()
    } else {
        clip(arguments, ARGUMENT_CHARS)
    })
}

/// The value of one top-level string field of a JSON object line, or `None`
/// when the key is absent, `null` or not a string.
///
/// ponytail: `ocean-ui` has no `serde_json` dependency, and the session log's
/// entries are flat objects of strings, so reading one field is all this needs
/// to do. An escaped quote never matches a key, so a string value cannot
/// shadow one. Swap in `serde_json` when the dependency may be added.
fn json_string_field(line: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":");
    let value = line.get(line.find(&needle)? + needle.len()..)?.trim_start();
    let mut chars = value.strip_prefix('"')?.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                }
                other => out.push(other),
            },
            other => out.push(other),
        }
    }
    None
}

/// `text` cut to `max` characters, with an ellipsis when something was cut.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(max).collect();
    clipped.push('…');
    clipped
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

/// Chinese label of a verifier verdict. `SchemaError` is the host's own
/// outcome for a reply that carried no parseable `VERDICT:` statement, so it is
/// never shown as a pass.
pub fn verdict_label(verdict: Verdict) -> &'static str {
    match verdict {
        Verdict::Pass => "验证通过",
        Verdict::Fail => "验证未通过",
        Verdict::Partial => "部分达标",
        Verdict::SchemaError => "校验格式错误",
    }
}

/// The one-line verdict of a task card: the label, plus the gaps when the work
/// did not pass. A PASS may carry bullets too, so the gaps are only listed for
/// a verdict that is not a pass.
pub fn verdict_text(verification: &VerificationResult) -> String {
    let label = verdict_label(verification.verdict);
    let gaps = verification.gaps.join("；");
    if verification.verdict == Verdict::Pass || gaps.is_empty() {
        return label.to_string();
    }
    format!("{label}：{gaps}")
}

/// The report's lines, cut to [`REPORT_LINES`] while always keeping the
/// file-change limitations line: it is the sentence saying the observation is
/// not a security boundary, so it must stay visible whenever a report is.
pub fn report_lines(report: &str) -> Vec<&str> {
    let lines: Vec<&str> = report.lines().collect();
    let mut kept: Vec<&str> = lines.iter().copied().take(REPORT_LINES).collect();
    let limitations = lines
        .iter()
        .find(|line| line.starts_with("file_change_limitations:"));
    if let Some(limitations) = limitations {
        if !kept.contains(limitations) {
            kept.pop();
            kept.push(limitations);
        }
    }
    kept
}

/// The terminal reason a parent report recorded, e.g. `paused(no_progress)`,
/// `blocked: …` or `role_mismatch: …`.
///
/// ponytail: reads the `error_message:` line of the formatted report, so a
/// reason spanning several lines shows only its first.
pub fn report_reason(report: &str) -> Option<&str> {
    report
        .lines()
        .find_map(|line| line.strip_prefix("error_message: "))
        .filter(|reason| !reason.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocean_orchestrator::FILE_CHANGE_LIMITATIONS;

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
        assert_eq!(
            tail[OUTPUT_TAIL - 1],
            format!("line {}", MAX_OUTPUT_LINES + 24)
        );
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
    fn a_task_report_event_is_kept_per_task_and_the_latest_one_wins() {
        let mut board = Board::new();
        let id = Uuid::new_v4();

        board.apply_event(Event::TaskReport {
            task_id: id,
            report: "run_status: failed\n".to_string(),
        });
        board.apply_event(Event::TaskReport {
            task_id: id,
            report: "run_status: completed\n".to_string(),
        });

        assert_eq!(board.report(id), Some("run_status: completed\n"));
        assert!(board.report(Uuid::new_v4()).is_none());
    }

    #[test]
    fn the_card_verdict_branches_on_the_verdict_and_not_on_the_gaps() {
        let pass_with_bullets = VerificationResult::new(
            Verdict::Pass,
            vec!["a bullet the verifier mentioned".to_string()],
            "VERDICT: PASS".to_string(),
        );
        assert_eq!(verdict_text(&pass_with_bullets), "验证通过");

        let partial = VerificationResult::new(
            Verdict::Partial,
            vec!["evidence is missing".to_string()],
            "VERDICT: PARTIAL".to_string(),
        );
        assert_eq!(verdict_text(&partial), "部分达标：evidence is missing");

        let schema = VerificationResult::new(
            Verdict::SchemaError,
            Vec::new(),
            "looks fine to me".to_string(),
        );
        assert_eq!(verdict_text(&schema), "校验格式错误");
    }

    #[test]
    fn a_collapsed_report_still_shows_the_file_change_limitations() {
        let limitations = format!("file_change_limitations: {FILE_CHANGE_LIMITATIONS}");
        let short: Vec<String> = (0..4).map(|index| format!("key_{index}: value")).collect();
        let report = short.join("\n");
        assert_eq!(report_lines(&report), report.lines().collect::<Vec<_>>());

        let mut long: Vec<String> = (0..REPORT_LINES + 4)
            .map(|index| format!("key_{index}: value"))
            .collect();
        long.push(limitations.clone());
        let long = long.join("\n");
        let kept = report_lines(&long);
        assert_eq!(kept.len(), REPORT_LINES);
        assert!(kept.contains(&limitations.as_str()), "{kept:?}");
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
        board.apply_event(Event::TaskReport {
            task_id: gone_id,
            report: "run_status: completed\n".to_string(),
        });
        board.apply_event(Event::TaskReport {
            task_id: kept_id,
            report: "run_status: failed\n".to_string(),
        });

        let mut survivor = task("kept");
        survivor.id = kept_id;
        survivor.attempts = 2;
        board.apply_snapshot(snapshot(vec![survivor], Vec::new(), RunState::Running));

        assert_eq!(board.run, RunState::Running);
        assert_eq!(board.tasks.len(), 1);
        assert_eq!(board.tasks[0].attempts, 2);
        assert!(board.is_running());
        assert!(
            board.output(gone_id).is_none(),
            "output of a vanished task is dropped"
        );
        assert!(
            board.report(gone_id).is_none(),
            "report of a vanished task is dropped"
        );
        assert_eq!(board.report(kept_id), Some("run_status: failed\n"));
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
            TaskState::AwaitingHuman,
            TaskState::Verifying,
            TaskState::Completed,
            TaskState::Failed,
            TaskState::Cancelled,
        ];
        let mut labels: Vec<&str> = states.iter().map(|state| state_label(*state)).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), states.len(), "every state has its own label");
        assert_eq!(state_label(TaskState::AwaitingHuman), "等待你的回答");

        assert_eq!(role_label(Role::Orchestrator), "主代理");
        assert_eq!(role_label(Role::Coder), "编码");
        assert_eq!(role_label(Role::Verifier), "验证");
        assert_eq!(role_label(Role::Docs), "文档");
        assert_eq!(run_label(RunState::Idle), "空闲");
        assert_eq!(run_label(RunState::Planning), "规划中");
        assert_eq!(run_label(RunState::Running), "运行中");
        assert_eq!(run_label(RunState::Cancelled), "已取消");
        assert_eq!(run_label(RunState::Finished), "已结束");
        assert_eq!(verdict_label(Verdict::Pass), "验证通过");
        assert_eq!(verdict_label(Verdict::Fail), "验证未通过");
        assert_eq!(verdict_label(Verdict::Partial), "部分达标");
        assert_eq!(verdict_label(Verdict::SchemaError), "校验格式错误");
    }

    #[test]
    fn an_attention_event_is_folded_in_and_the_next_state_ends_the_question() {
        let mut board = Board::new();
        let task = task("needs a person");
        let id = task.id;
        board.load_persisted(vec![task]);

        board.apply_event(Event::Attention {
            task_id: id,
            question: "which database?".to_string(),
            question_for: Some("src/db.rs:42".to_string()),
        });
        let attention = board.attention(id).expect("the question is on the board");
        assert_eq!(attention.question, "which database?");
        assert_eq!(attention.question_for.as_deref(), Some("src/db.rs:42"));

        board.apply_event(Event::TaskStateChanged {
            task_id: id,
            state: TaskState::Queued,
        });
        assert!(
            board.attention(id).is_none(),
            "an answered task no longer asks anything"
        );
    }

    #[test]
    fn the_steps_list_is_derived_from_the_events_and_never_persisted() {
        let mut board = Board::new();
        let task = task("add parser");
        let id = task.id;
        board.load_persisted(vec![task]);
        assert!(
            board.steps(id).is_empty(),
            "nothing is remembered from a previous run"
        );

        for event in [
            Event::TaskStateChanged {
                task_id: id,
                state: TaskState::Running,
            },
            Event::LockAcquired {
                task_id: id,
                paths: vec![std::path::PathBuf::from("src/lib.rs")],
            },
            Event::AgentOutput {
                task_id: id,
                agent_id: "coder".to_string(),
                chunk: "writing the parser\n".to_string(),
            },
            Event::AgentOutput {
                task_id: id,
                agent_id: "coder".to_string(),
                chunk: "writing the parser\n".to_string(),
            },
            Event::Verification {
                task_id: id,
                passed: false,
                issues: vec!["no test for empty input".to_string()],
            },
            Event::LockReleased { task_id: id },
            Event::Attention {
                task_id: id,
                question: "which database?".to_string(),
                question_for: None,
            },
        ] {
            board.apply_event(event);
        }

        let steps = board.steps(id);
        let rows: Vec<(&str, &str, u32)> = steps
            .iter()
            .map(|step| (step.verb, step.detail.as_str(), step.repeat))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("状态", "执行中", 1),
                ("写租约", "src/lib.rs", 1),
                ("输出", "writing the parser", 2),
                ("校验", "未通过：no test for empty input", 1),
                ("写租约", "已释放", 1),
                ("需要你", "which database?", 1),
            ]
        );

        // Steps are a projection of the stream: a snapshot of another run's
        // tasks drops them together with the tasks.
        board.apply_snapshot(snapshot(Vec::new(), Vec::new(), RunState::Finished));
        assert!(board.steps(id).is_empty());
    }

    #[test]
    fn the_steps_list_keeps_only_the_last_rows() {
        let mut board = Board::new();
        let id = Uuid::new_v4();
        for index in 0..MAX_STEPS + 10 {
            board.apply_event(Event::AgentOutput {
                task_id: id,
                agent_id: "coder".to_string(),
                chunk: format!("line {index}\n"),
            });
        }

        let steps = board.steps(id);
        assert_eq!(steps.len(), MAX_STEPS);
        assert_eq!(steps[0].detail, "line 10");
        assert_eq!(
            steps[MAX_STEPS - 1].detail,
            format!("line {}", MAX_STEPS + 9)
        );
    }

    #[test]
    fn a_long_step_row_is_cut_to_the_row_budget() {
        let mut board = Board::new();
        let id = Uuid::new_v4();
        let long = "x".repeat(STEP_CHARS + 20);
        board.apply_event(Event::AgentOutput {
            task_id: id,
            agent_id: "coder".to_string(),
            chunk: format!("{long}\n"),
        });

        let step = &board.steps(id)[0];
        assert_eq!(step.detail.chars().count(), STEP_CHARS + 1);
        assert!(step.detail.ends_with('…'));
    }

    #[test]
    fn the_board_splits_what_needs_a_person_from_what_is_healthy() {
        let mut parked = task("parked");
        parked.set_state(TaskState::AwaitingHuman);
        let mut failed = task("failed");
        failed.set_state(TaskState::Failed);
        let mut running = task("running");
        running.set_state(TaskState::Running);
        let mut done = task("done");
        done.set_state(TaskState::Completed);
        let mut queued = task("queued");
        queued.set_state(TaskState::Queued);
        let tasks = vec![running, failed, done, parked, queued];

        let needing: Vec<&str> = needs_you(&tasks)
            .into_iter()
            .map(|task| task.title.as_str())
            .collect();
        assert_eq!(needing, vec!["parked", "failed"], "questions come first");

        assert_eq!(
            healthy_groups(&tasks),
            vec![
                (TaskState::Queued, 1),
                (TaskState::Running, 1),
                (TaskState::Completed, 1),
            ]
        );
        assert!(healthy_groups(&[]).is_empty());
    }

    #[test]
    fn the_new_terminal_reasons_have_their_own_labels() {
        assert_eq!(
            reason_label("paused(no_substantive_progress)"),
            Some("没有实质进展")
        );
        assert_eq!(reason_label("drifted_from_objective"), Some("偏离目标"));
        assert_eq!(reason_label("dropped: nothing to do"), Some("没有可做的事"));
        assert_eq!(
            reason_label("paused(no_progress_after_completion_claim)"),
            Some("上报完成后没有进展")
        );
        assert_eq!(reason_label("paused(no_progress)"), Some("缺口反复未变"));
        assert_eq!(reason_label("blocked: no credentials"), Some("受阻"));
        assert_eq!(reason_label("the run was cancelled"), None);
    }

    #[test]
    fn permission_rows_read_the_decisions_out_of_a_session_log() {
        let log = concat!(
            r#"{"kind":"prompt","text":"do it"}"#,
            "\n",
            r#"{"kind":"permission","agent_id":"coder","session_id":"s1","tool_call":"write src/a.rs","decision":"allow","selected":"allow_once","reason":null}"#,
            "\n",
            r#"{"kind":"permission","agent_id":"verifier","session_id":"s2","tool_call":"fs_write \"quoted\" \n path","tool_name":"fs_write","arguments":"{\"path\":\"src/a.rs\"}","decision":"deny","selected":"reject_once","reason":"role ceiling: verifier may not Write (tool: fs_write)"}"#,
            "\n",
            "not json at all\n",
        );

        let rows = permission_rows(log);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].tool_call, "write src/a.rs");
        assert_eq!(rows[0].decision, "allow");
        assert_eq!(rows[0].selected.as_deref(), Some("allow_once"));
        assert_eq!(rows[0].reason, None);
        assert_eq!(
            rows[0].tool_name, None,
            "an older entry carries no tool name"
        );
        assert_eq!(rows[0].arguments, None);
        assert_eq!(rows[1].tool_call, "fs_write \"quoted\" \n path");
        assert_eq!(rows[1].tool_name.as_deref(), Some("fs_write"));
        assert_eq!(rows[1].arguments.as_deref(), Some(r#"{"path":"src/a.rs"}"#));
        assert_eq!(rows[1].decision, "deny");
        assert_eq!(
            rows[1].reason.as_deref(),
            Some("role ceiling: verifier may not Write (tool: fs_write)")
        );
        assert!(permission_rows("").is_empty());
    }

    #[test]
    fn the_arguments_are_cut_until_the_row_is_expanded() {
        let row = PermissionRow {
            tool_call: "write src/a.rs".to_string(),
            tool_name: Some("fs_write".to_string()),
            arguments: Some("x".repeat(ARGUMENT_CHARS + 50)),
            decision: "deny".to_string(),
            selected: Some("reject_once".to_string()),
            reason: Some("role ceiling".to_string()),
        };

        let cut = argument_text(&row, false).expect("the row has arguments");
        assert_eq!(cut.chars().count(), ARGUMENT_CHARS + 1);
        assert!(cut.ends_with('…'));
        assert_eq!(
            argument_text(&row, true).as_deref(),
            row.arguments.as_deref(),
            "the expanded row shows the whole value"
        );
        assert_eq!(
            argument_text(
                &PermissionRow {
                    arguments: None,
                    ..row
                },
                false
            ),
            None,
            "a request without arguments shows none"
        );
    }

    #[test]
    fn permissions_are_kept_per_task_and_forgotten_with_it() {
        let mut board = Board::new();
        let id = Uuid::new_v4();
        let row = PermissionRow {
            tool_call: "write src/a.rs".to_string(),
            tool_name: None,
            arguments: None,
            decision: "deny".to_string(),
            selected: None,
            reason: Some("role ceiling".to_string()),
        };

        board.set_permissions(id, vec![row.clone()]);
        assert_eq!(board.permissions(id), std::slice::from_ref(&row));
        assert!(board.permissions(Uuid::new_v4()).is_empty());

        board.apply_snapshot(snapshot(Vec::new(), Vec::new(), RunState::Finished));
        assert!(board.permissions(id).is_empty());
    }
}
