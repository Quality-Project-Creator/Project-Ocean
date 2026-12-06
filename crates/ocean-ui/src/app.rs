//! The window: projects on the left, the agent board in the middle and the
//! agent configuration on the right.

use std::path::{Path, PathBuf};

use gpui::{div, prelude::*, px, rgb, Context, Div, Entity, FontWeight, MouseButton, Window};
use ocean_core::context::ProjectStore;
use ocean_core::domain::{Project, Task, TaskState};
use ocean_core::projects::ProjectIndex;
use ocean_core::registry::AgentRegistry;
use ocean_core::verdict::Verdict;
use uuid::Uuid;

use crate::bridge::{Bridge, Message, Update};
use crate::forms::{create_project_in_index, project_agent, set_project_agent, AgentForm};
use crate::state::{
    report_lines, report_reason, role_label, run_label, state_label, verdict_text, Board,
    OUTPUT_TAIL,
};
use crate::text_field::TextField;

const BG: u32 = 0x14161a;
const PANEL: u32 = 0x1b1e24;
const BORDER: u32 = 0x23272e;
const RAISED: u32 = 0x2b303a;
const TEXT: u32 = 0xe6e8eb;
const MUTED: u32 = 0x8b93a1;
const ACCENT: u32 = 0x4c8dff;
const OK: u32 = 0x4caf7d;
const WARN: u32 = 0xd9a441;
const BAD: u32 = 0xe05c5c;

/// The whole application state, held by the root view.
pub struct OceanApp {
    index: ProjectIndex,
    projects: Vec<Project>,
    selected: Option<Uuid>,
    board: Board,
    registry: AgentRegistry,
    status: Option<String>,
    bridge: Bridge,
    new_project_name: Entity<TextField>,
    new_project_root: Entity<TextField>,
    goal: Entity<TextField>,
    agent_id: Entity<TextField>,
    agent_name: Entity<TextField>,
    agent_command: Entity<TextField>,
    agent_args: Entity<TextField>,
    agent_env: Entity<TextField>,
    agent_description: Entity<TextField>,
}

impl OceanApp {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let index = ProjectIndex::load_default().unwrap_or_default();
        let projects = index.projects();
        let (registry, status) = load_registry();
        let (bridge, mut messages) = Bridge::spawn();
        cx.spawn(async move |this, cx| {
            while let Some(message) = messages.recv().await {
                if this
                    .update(cx, |app, cx| app.on_message(message, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        Self {
            index,
            projects,
            selected: None,
            board: Board::new(),
            registry,
            status,
            bridge,
            new_project_name: cx.new(|cx| TextField::new("项目名称", cx)),
            new_project_root: cx.new(|cx| TextField::new("项目根目录，例如 /home/me/demo", cx)),
            goal: cx.new(|cx| TextField::new("目标，例如：给解析器补上空输入的测试", cx)),
            agent_id: cx.new(|cx| TextField::new("id，例如 my-agent", cx)),
            agent_name: cx.new(|cx| TextField::new("名称", cx)),
            agent_command: cx.new(|cx| TextField::new("命令，例如 my-agent", cx)),
            agent_args: cx.new(|cx| TextField::new("参数，用空格分隔", cx)),
            agent_env: cx.new(|cx| TextField::new("环境变量，KEY=VALUE，用逗号分隔", cx)),
            agent_description: cx.new(|cx| TextField::new("说明", cx)),
        }
    }

    // ----- actions ---------------------------------------------------------

    fn current_project(&self) -> Option<&Project> {
        let selected = self.selected?;
        self.projects.iter().find(|project| project.id == selected)
    }

    fn select_project(&mut self, id: Uuid, cx: &mut Context<Self>) {
        let Some(root) = self
            .projects
            .iter()
            .find(|project| project.id == id)
            .map(|project| project.root.clone())
        else {
            return;
        };
        let tasks = match ProjectStore::new(&root).load_tasks() {
            Ok(tasks) => tasks,
            Err(err) => {
                self.status = Some(format!("读取已保存的任务失败：{err:#}"));
                Vec::new()
            }
        };
        self.selected = Some(id);
        self.board.load_persisted(tasks);
        cx.notify();
    }

    fn create_project(&mut self, cx: &mut Context<Self>) {
        let name = self.new_project_name.read(cx).content().trim().to_string();
        let root = self.new_project_root.read(cx).content().trim().to_string();
        if root.is_empty() {
            self.status = Some("请填写项目根目录".to_string());
            cx.notify();
            return;
        }
        match create_project_in_index(&mut self.index, &name, Path::new(&root), Vec::new()) {
            Ok(project) => {
                self.status = Some(match self.index.save_default() {
                    Ok(()) => format!("已创建项目 {}", project.name),
                    Err(err) => format!("项目已创建，但保存索引失败：{err:#}"),
                });
                self.projects.push(project.clone());
                self.new_project_name
                    .update(cx, |field, cx| field.set_content("", cx));
                self.new_project_root
                    .update(cx, |field, cx| field.set_content("", cx));
                self.select_project(project.id, cx);
            }
            Err(err) => self.status = Some(format!("创建项目失败：{err:#}")),
        }
        cx.notify();
    }

    fn start_run(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.current_project().cloned() else {
            return;
        };
        let goal = self.goal.read(cx).content().trim().to_string();
        if goal.is_empty() {
            self.status = Some("请先输入目标".to_string());
        } else if self.board.is_running() {
            self.status = Some("已有运行在进行中".to_string());
        } else if let Some(agent) = project_agent(&project) {
            let agent_id = agent.id.clone();
            self.bridge
                .start(project, self.registry.clone(), agent_id, goal);
            self.status = Some("已提交运行".to_string());
        } else {
            self.status = Some("请先在右侧代理面板中为项目选择一个代理".to_string());
        }
        cx.notify();
    }

    fn cancel_run(&mut self, cx: &mut Context<Self>) {
        if self.board.is_running() {
            self.bridge.cancel();
            self.status = Some("已请求取消".to_string());
        } else {
            self.status = Some("当前没有运行中的任务".to_string());
        }
        cx.notify();
    }

    fn use_agent(&mut self, agent_id: &str, cx: &mut Context<Self>) {
        let Some(mut project) = self.current_project().cloned() else {
            self.status = Some("请先选择一个项目".to_string());
            cx.notify();
            return;
        };
        if let Err(err) = set_project_agent(&mut project, &self.registry, agent_id) {
            self.status = Some(format!("{err:#}"));
            cx.notify();
            return;
        }
        match ProjectStore::new(&project.root).save_project(&project) {
            Ok(()) => {
                self.status = Some(format!("项目已改用代理 {agent_id}"));
                if let Some(known) = self
                    .projects
                    .iter_mut()
                    .find(|known| known.id == project.id)
                {
                    *known = project;
                }
            }
            Err(err) => self.status = Some(format!("保存项目失败：{err:#}")),
        }
        cx.notify();
    }

    fn edit_agent(&mut self, agent_id: &str, cx: &mut Context<Self>) {
        let Some(agent) = self.registry.get(agent_id).cloned() else {
            return;
        };
        let form = AgentForm::from_agent(&agent);
        self.agent_id
            .update(cx, |field, cx| field.set_content(form.id, cx));
        self.agent_name
            .update(cx, |field, cx| field.set_content(form.name, cx));
        self.agent_command
            .update(cx, |field, cx| field.set_content(form.command, cx));
        self.agent_args
            .update(cx, |field, cx| field.set_content(form.args, cx));
        self.agent_env
            .update(cx, |field, cx| field.set_content(form.env, cx));
        self.agent_description
            .update(cx, |field, cx| field.set_content(form.description, cx));
        self.status = Some(format!("正在编辑代理 {agent_id}"));
        cx.notify();
    }

    fn clear_agent_form(&mut self, cx: &mut Context<Self>) {
        for field in [
            &self.agent_id,
            &self.agent_name,
            &self.agent_command,
            &self.agent_args,
            &self.agent_env,
            &self.agent_description,
        ] {
            field.update(cx, |field, cx| field.set_content("", cx));
        }
        cx.notify();
    }

    fn save_agent(&mut self, cx: &mut Context<Self>) {
        let form = AgentForm {
            id: self.agent_id.read(cx).content().to_string(),
            name: self.agent_name.read(cx).content().to_string(),
            command: self.agent_command.read(cx).content().to_string(),
            args: self.agent_args.read(cx).content().to_string(),
            env: self.agent_env.read(cx).content().to_string(),
            description: self.agent_description.read(cx).content().to_string(),
        };
        let saved = form.to_config().and_then(|config| {
            let id = config.id.clone();
            self.registry
                .upsert(config)
                .and_then(|()| self.registry.save())
                .map(|()| id)
        });
        self.status = Some(match saved {
            Ok(id) => format!("代理 {id} 已保存"),
            Err(err) => format!("保存代理失败：{err:#}"),
        });
        cx.notify();
    }

    fn on_message(&mut self, message: Message, cx: &mut Context<Self>) {
        if self.selected != Some(message.project_id) {
            return;
        }
        match message.update {
            Update::Event(event) => self.board.apply_event(event),
            Update::Snapshot(snapshot) => self.board.apply_snapshot(snapshot),
            Update::Finished(summary) => {
                let done = summary
                    .tasks
                    .iter()
                    .filter(|task| task.state == TaskState::Completed)
                    .count();
                self.status = Some(format!(
                    "运行结束：{done}/{} 个任务完成{}",
                    summary.tasks.len(),
                    if summary.cancelled {
                        "（已取消）"
                    } else {
                        ""
                    }
                ));
            }
            Update::Failed(reason) => self.status = Some(reason),
        }
        cx.notify();
    }

    // ----- views -----------------------------------------------------------

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        let mut projects = div().flex().flex_col().gap_1();
        for project in &self.projects {
            let id = project.id;
            let row = div()
                .flex()
                .flex_col()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(RAISED)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, _event, _window, cx| app.select_project(id, cx)),
                )
                .child(div().truncate().child(project.name.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(project.root.display().to_string()),
                );
            projects = projects.child(if self.selected == Some(id) {
                row.bg(rgb(RAISED))
            } else {
                row
            });
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .w(px(240.))
            .h_full()
            .p_3()
            .border_r_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("项目"),
            )
            .child(projects)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("新建项目"))
                    .child(self.new_project_name.clone())
                    .child(self.new_project_root.clone())
                    .child(button("创建项目", cx, |app, _window, cx| {
                        app.create_project(cx)
                    })),
            )
    }

    fn board_area(&self, cx: &mut Context<Self>) -> Div {
        let Some(project) = self.current_project() else {
            return div()
                .flex_1()
                .h_full()
                .p_6()
                .text_color(rgb(MUTED))
                .child("请在左侧选择或新建一个项目");
        };

        let agent = match project_agent(project) {
            Some(agent) => format!("代理：{}（{}）", agent.name, agent.id),
            None => "代理：未选择，请在右侧面板中点击一个代理".to_string(),
        };
        let column = div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(project.name.clone()),
                            )
                            .child(badge(run_label(self.board.run), ACCENT)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(project.root.display().to_string()),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child(agent)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(self.goal.clone()))
                    .child(button("开始", cx, |app, _window, cx| app.start_run(cx)))
                    .child(button("取消", cx, |app, _window, cx| app.cancel_run(cx))),
            )
            .child(self.task_list())
            .child(self.lease_list())
            .child(self.error_list());
        div().flex_1().h_full().child(
            div()
                .id("board-scroll")
                .size_full()
                .overflow_y_scroll()
                .child(column),
        )
    }

    fn task_list(&self) -> Div {
        let mut list = div().flex().flex_col().gap_2();
        if self.board.tasks.is_empty() {
            list = list.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("暂无任务：输入目标后点击「开始」"),
            );
        }
        for task in &self.board.tasks {
            list = list.child(self.task_card(task));
        }
        section("任务", list)
    }

    fn task_card(&self, task: &Task) -> Div {
        let mut card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(badge(role_label(task.role), RAISED))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(task.title.clone()),
                    )
                    .child(badge(state_label(task.state), state_color(task.state)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "批次 {} · 尝试 {}/{}",
                        task.batch, task.attempts, task.max_attempts
                    ))),
            );

        if let Some(verification) = task.verification.as_ref() {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(rgb(verdict_color(verification.verdict)))
                    .child(verdict_text(verification)),
            );
        }
        let report = self.board.report(task.id);
        if let Some(reason) = report.and_then(report_reason) {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(rgb(WARN))
                    .truncate()
                    .child(format!("终止原因：{reason}")),
            );
        }
        if let Some(report) = report {
            for line in report_lines(report) {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .truncate()
                        .child(line.to_string()),
                );
            }
        }
        if let Some(log) = self.board.output(task.id) {
            for line in log.tail(OUTPUT_TAIL) {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(rgb(0xaab2bf))
                        .truncate()
                        .child(line.to_string()),
                );
            }
        }
        card
    }

    fn lease_list(&self) -> Div {
        let mut list = div().flex().flex_col().gap_1();
        if self.board.leases.is_empty() {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("当前没有文件锁"),
            );
        }
        for lease in &self.board.leases {
            let paths = lease
                .paths
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join("、");
            list = list.child(div().text_xs().child(format!(
                "{} ← {paths}",
                self.board.task_title(lease.task_id)
            )));
        }
        section("文件锁", list)
    }

    fn error_list(&self) -> Div {
        let mut list = div().flex().flex_col().gap_1();
        for error in self.board.errors() {
            list = list.child(div().text_xs().text_color(rgb(BAD)).child(error.clone()));
        }
        section("错误", list)
    }

    fn agent_panel(&self, cx: &mut Context<Self>) -> Div {
        let in_use = self
            .current_project()
            .and_then(project_agent)
            .map(|agent| agent.id.clone());
        let mut agents = div().flex().flex_col().gap_1();
        for agent in self.registry.all() {
            let use_id = agent.id.clone();
            let edit_id = agent.id.clone();
            let row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(rgb(if in_use.as_deref() == Some(agent.id.as_str()) {
                    RAISED
                } else {
                    PANEL
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |app, _event, _window, cx| app.use_agent(&use_id, cx)),
                        )
                        .child(div().truncate().child(agent.name.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(MUTED))
                                .truncate()
                                .child(format!("{} · {}", agent.id, agent.command)),
                        ),
                )
                .child(badge(
                    if agent.builtin { "内置" } else { "自定义" },
                    if agent.builtin { 0x3a4150 } else { ACCENT },
                ))
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .text_xs()
                        .cursor_pointer()
                        .bg(rgb(RAISED))
                        .hover(|style| style.bg(rgb(0x3a4150)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |app, _event, _window, cx| {
                                app.edit_agent(&edit_id, cx)
                            }),
                        )
                        .child("编辑"),
                );
            agents = agents.child(row);
        }

        div()
            .w(px(340.))
            .h_full()
            .border_l_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .id("agent-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .p_3()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("代理"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(MUTED))
                                    .child("点击一个代理，当前项目即改用它"),
                            )
                            .child(agents)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(MUTED))
                                            .child("新增或编辑代理"),
                                    )
                                    .child(labelled("id", self.agent_id.clone()))
                                    .child(labelled("名称", self.agent_name.clone()))
                                    .child(labelled("命令", self.agent_command.clone()))
                                    .child(labelled("参数", self.agent_args.clone()))
                                    .child(labelled("环境变量", self.agent_env.clone()))
                                    .child(labelled("说明", self.agent_description.clone()))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .gap_2()
                                            .child(button(
                                                "保存代理",
                                                cx,
                                                |app, _window, cx| app.save_agent(cx),
                                            ))
                                            .child(button("清空", cx, |app, _window, cx| {
                                                app.clear_agent_form(cx)
                                            })),
                                    ),
                            ),
                    ),
            )
    }
}

impl Render for OceanApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(cx))
                    .child(self.board_area(cx))
                    .child(self.agent_panel(cx)),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .border_t_1()
                    .border_color(rgb(BORDER))
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(self.status.clone().unwrap_or_default()),
            )
    }
}

/// The registry, or only the built-ins when the user config cannot be read.
fn load_registry() -> (AgentRegistry, Option<String>) {
    match AgentRegistry::load(None) {
        Ok(registry) => (registry, None),
        Err(err) => {
            // ponytail: a broken user config must not keep the window from
            // opening, and the registry has no constructor for "built-ins
            // only"; a path that cannot exist loads exactly that.
            let registry = AgentRegistry::load(Some(PathBuf::from("/nonexistent/agents.toml")))
                .expect("the embedded presets are valid");
            (
                registry,
                Some(format!("读取代理配置失败，仅显示内置代理：{err:#}")),
            )
        }
    }
}

fn section(title: &'static str, body: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(title),
        )
        .child(body)
}

fn labelled(label: &'static str, field: Entity<TextField>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_xs().text_color(rgb(MUTED)).child(label))
        .child(field)
}

fn badge(text: &'static str, color: u32) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(color))
        .text_xs()
        .text_color(rgb(0xffffff))
        .child(text)
}

fn button(
    text: &'static str,
    cx: &mut Context<OceanApp>,
    on_click: impl Fn(&mut OceanApp, &mut Window, &mut Context<OceanApp>) + 'static,
) -> Div {
    div()
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(RAISED))
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(0x3a4150)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, _event, window, cx| on_click(app, window, cx)),
        )
        .child(text)
}

fn state_color(state: TaskState) -> u32 {
    match state {
        TaskState::Pending | TaskState::Cancelled => MUTED,
        TaskState::Queued => 0x6b7a8f,
        TaskState::Running => ACCENT,
        TaskState::AwaitingCompletion => WARN,
        TaskState::Verifying => 0x9b7fd4,
        TaskState::Completed => OK,
        TaskState::Failed => BAD,
    }
}

fn verdict_color(verdict: Verdict) -> u32 {
    match verdict {
        Verdict::Pass => OK,
        Verdict::Partial => WARN,
        Verdict::Fail => BAD,
        // Not a rejection of the work: the verifier never answered in the
        // grammar, so it gets its own colour instead of looking like a FAIL.
        Verdict::SchemaError => 0x9b7fd4,
    }
}
