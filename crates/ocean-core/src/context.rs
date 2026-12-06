//! Project context on disk: the `.ocean/` directory holding the project record,
//! the task snapshot, per-task session logs and the project `AGENTS.md`.
//!
//! Layout inside a project root:
//!
//! ```text
//! .ocean/
//!   project.json        Project record
//!   tasks.json          Vec<Task> snapshot
//!   sessions/<id>.jsonl one JSON object per line, appended per task
//!   AGENTS.md           agent-facing project context
//! ```
//!
//! Every fallible operation returns `anyhow::Result`; malformed or unreadable
//! files surface as an error with the offending path, never a panic.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Serialize;
use uuid::Uuid;

use crate::domain::{Project, Task};

/// Name of the context directory inside a project root.
pub const OCEAN_DIR: &str = ".ocean";

const AGENTS_MD_TEMPLATE: &str = "\
# AGENTS.md

Project context for Project Ocean sub-agents. This is a placeholder written
when the project was initialized; replace it with a real map of the project
(architecture, entry points, conventions) as work proceeds.
";

/// Read/write access to the `.ocean/` context directory of one project.
#[derive(Clone, Debug)]
pub struct ProjectStore {
    root: PathBuf,
}

impl ProjectStore {
    /// Store for the project rooted at `root`; nothing is touched until a
    /// method that writes is called.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn ocean_dir(&self) -> PathBuf {
        self.root.join(OCEAN_DIR)
    }

    pub fn project_path(&self) -> PathBuf {
        self.ocean_dir().join("project.json")
    }

    pub fn tasks_path(&self) -> PathBuf {
        self.ocean_dir().join("tasks.json")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.ocean_dir().join("sessions")
    }

    pub fn session_path(&self, task_id: Uuid) -> PathBuf {
        self.sessions_dir().join(format!("{task_id}.jsonl"))
    }

    pub fn agents_md_path(&self) -> PathBuf {
        self.ocean_dir().join("AGENTS.md")
    }

    /// Create the `.ocean/` layout. Idempotent: `project.json` is rewritten
    /// with `project`, while an existing `tasks.json` or `AGENTS.md` is kept so
    /// re-initializing never destroys work.
    pub fn init(&self, project: &Project) -> Result<()> {
        fs::create_dir_all(self.sessions_dir())
            .with_context(|| format!("failed to create {}", self.sessions_dir().display()))?;
        self.save_project(project)?;
        if !self.tasks_path().exists() {
            write_atomic(&self.tasks_path(), "[]")?;
        }
        if !self.agents_md_path().exists() {
            write_atomic(&self.agents_md_path(), AGENTS_MD_TEMPLATE)?;
        }
        Ok(())
    }

    pub fn save_project(&self, project: &Project) -> Result<()> {
        write_json(&self.project_path(), project)
    }

    /// Errors if `project.json` is missing or malformed.
    pub fn load_project(&self) -> Result<Project> {
        read_json(&self.project_path())
    }

    pub fn save_tasks(&self, tasks: &[Task]) -> Result<()> {
        write_json(&self.tasks_path(), tasks)
    }

    /// Errors if `tasks.json` is missing or malformed.
    pub fn load_tasks(&self) -> Result<Vec<Task>> {
        read_json(&self.tasks_path())
    }

    /// Append one JSON line to `sessions/<task_id>.jsonl`, creating the file
    /// and its parent directory if needed.
    pub fn append_session<T: Serialize>(&self, task_id: Uuid, entry: &T) -> Result<()> {
        let path = self.session_path(task_id);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .with_context(|| format!("failed to create {}", dir.display()))?;
        }
        let mut line = serde_json::to_string(entry)
            .with_context(|| format!("failed to serialize session entry for {task_id}"))?;
        line.push('\n');
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("failed to open {}", path.display()))?;
        file.write_all(line.as_bytes())
            .with_context(|| format!("failed to append to {}", path.display()))?;
        Ok(())
    }

    /// Project `AGENTS.md` content, or `None` when the file does not exist.
    pub fn read_agents_md(&self) -> Result<Option<String>> {
        read_optional(&self.agents_md_path())
    }

    /// `INDEX.md` of the module at `relative` (relative to the project root),
    /// or `None` when it does not exist.
    pub fn read_module_index(&self, relative: impl AsRef<Path>) -> Result<Option<String>> {
        read_optional(&self.root.join(relative).join("INDEX.md"))
    }
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to read {}", path.display())),
    }
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&raw).with_context(|| format!("failed to parse {}", path.display()))
}

fn write_json<T: Serialize + ?Sized>(path: &Path, value: &T) -> Result<()> {
    let raw = serde_json::to_string_pretty(value)
        .with_context(|| format!("failed to serialize {}", path.display()))?;
    write_atomic(path, &raw)
}

/// Write through a uniquely named temporary sibling and rename, so a crash or a
/// concurrent writer cannot leave a half-written file behind.
fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    fs::write(&tmp, contents).with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("failed to replace {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{AgentConfig, Role, TaskState};

    fn sample_agent() -> AgentConfig {
        let mut agent = AgentConfig::new("custom", "Custom agent", "my-agent --acp");
        agent.args = vec!["--flag".to_string()];
        agent.env.insert("KEY".to_string(), "value".to_string());
        agent
    }

    /// Scratch directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ocean-core-{tag}-{}", Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn store(tag: &str) -> (TempDir, ProjectStore) {
        let tmp = TempDir::new(tag);
        let store = ProjectStore::new(tmp.path());
        (tmp, store)
    }

    #[test]
    fn init_creates_the_ocean_layout() {
        let (tmp, store) = store("init");
        let project = Project::new("Demo", tmp.path());

        store.init(&project).unwrap();

        assert!(store.ocean_dir().is_dir());
        assert!(store.sessions_dir().is_dir());
        assert!(store.project_path().is_file());
        assert!(store.tasks_path().is_file());
        assert!(store.agents_md_path().is_file());
        assert!(store
            .read_agents_md()
            .unwrap()
            .unwrap()
            .contains("AGENTS.md"));
        assert_eq!(store.load_tasks().unwrap(), Vec::<Task>::new());
    }

    #[test]
    fn init_keeps_existing_agents_md_and_tasks() {
        let (tmp, store) = store("init-idempotent");
        let project = Project::new("Demo", tmp.path());
        store.init(&project).unwrap();

        fs::write(store.agents_md_path(), "hand written").unwrap();
        store
            .save_tasks(&[Task::new("t", "p", Role::Coder)])
            .unwrap();
        store.init(&project).unwrap();

        assert_eq!(store.read_agents_md().unwrap().unwrap(), "hand written");
        assert_eq!(store.load_tasks().unwrap().len(), 1);
    }

    #[test]
    fn project_round_trips_through_disk() {
        let (tmp, store) = store("project");
        let mut project = Project::new("Demo", tmp.path());
        project.agents.push(sample_agent());
        store.init(&project).unwrap();

        let loaded = store.load_project().unwrap();
        assert_eq!(loaded, project);
        assert_eq!(loaded.agents.len(), 1);
    }

    #[test]
    fn tasks_round_trip_through_disk() {
        let (tmp, store) = store("tasks");
        let project = Project::new("Demo", tmp.path());
        store.init(&project).unwrap();

        let mut first = Task::new("first", "do the first thing", Role::Coder);
        first.write_paths = vec![PathBuf::from("src/lib.rs")];
        first.set_state(TaskState::Running);
        let second = Task::new("second", "verify", Role::Verifier);
        let tasks = vec![first, second];

        store.save_tasks(&tasks).unwrap();
        assert_eq!(store.load_tasks().unwrap(), tasks);
    }

    #[test]
    fn session_append_writes_one_json_object_per_line() {
        let (_tmp, store) = store("session");
        let task_id = Uuid::new_v4();

        store
            .append_session(
                task_id,
                &serde_json::json!({"kind": "chunk", "text": "a\nb"}),
            )
            .unwrap();
        store
            .append_session(task_id, &serde_json::json!({"kind": "probe", "n": 1}))
            .unwrap();

        let raw = fs::read_to_string(store.session_path(task_id)).unwrap();
        let lines: Vec<&str> = raw.lines().collect();
        assert_eq!(lines.len(), 2);
        for line in &lines {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert!(value.is_object(), "line is not a JSON object: {line}");
        }
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(lines[0]).unwrap()["text"],
            "a\nb"
        );
    }

    #[test]
    fn missing_agents_md_and_module_index_read_as_none() {
        let (tmp, store) = store("missing");
        assert!(store.read_agents_md().unwrap().is_none());
        assert!(store
            .read_module_index("crates/ocean-core")
            .unwrap()
            .is_none());

        fs::create_dir_all(tmp.path().join("crates/ocean-core")).unwrap();
        fs::write(tmp.path().join("crates/ocean-core/INDEX.md"), "# index").unwrap();
        assert_eq!(
            store
                .read_module_index("crates/ocean-core")
                .unwrap()
                .unwrap(),
            "# index"
        );
        assert!(store.read_module_index("").unwrap().is_none());
    }

    #[test]
    fn malformed_files_are_errors_not_panics() {
        let (tmp, store) = store("malformed");
        let project = Project::new("Demo", tmp.path());
        store.init(&project).unwrap();

        fs::write(store.project_path(), "{ not json").unwrap();
        let err = store.load_project().unwrap_err();
        assert!(
            format!("{err:#}").contains("project.json"),
            "error should name the file: {err:#}"
        );

        fs::write(store.tasks_path(), "[{\"id\": 1}]").unwrap();
        assert!(store.load_tasks().is_err());

        let empty = ProjectStore::new(tmp.path().join("nowhere"));
        assert!(empty.load_project().is_err());
    }
}
