//! Global project index: remembers the project roots the user has created so
//! that the CLI and the UI can list and reopen them.

use crate::context::ProjectStore;
use crate::domain::{AgentConfig, Project};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// File name of the index inside the Project Ocean config directory.
const INDEX_FILE: &str = "projects.json";

/// A list of project root directories.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectIndex {
    #[serde(default)]
    roots: Vec<PathBuf>,
}

/// Resolve the Project Ocean config directory using the XDG rules: an absolute
/// `XDG_CONFIG_HOME` wins, otherwise `$HOME/.config`.
fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") {
        let path = PathBuf::from(dir);
        if path.is_absolute() {
            return Some(path.join("project-ocean"));
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".config").join("project-ocean"))
}

impl ProjectIndex {
    /// Default location of the index file, or `None` when neither
    /// `XDG_CONFIG_HOME` nor `HOME` is usable.
    pub fn default_path() -> Option<PathBuf> {
        config_dir().map(|dir| dir.join(INDEX_FILE))
    }

    /// Load the index from `path`. A missing file yields an empty index.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str(&raw)
                .with_context(|| format!("failed to parse project index {}", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => {
                Err(err).with_context(|| format!("failed to read project index {}", path.display()))
            }
        }
    }

    /// Load the index from [`ProjectIndex::default_path`], or an empty index
    /// when no config directory can be resolved.
    pub fn load_default() -> Result<Self> {
        match Self::default_path() {
            Some(path) => Self::load(&path),
            None => Ok(Self::default()),
        }
    }

    /// The remembered project roots, in insertion order.
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Add a project root. Duplicates (after lexical normalisation) are ignored.
    pub fn add(&mut self, root: &Path) {
        let normalised = normalise(root);
        if !self
            .roots
            .iter()
            .any(|existing| normalise(existing) == normalised)
        {
            self.roots.push(root.to_path_buf());
        }
    }

    /// Forget a project root. Returns whether it was present.
    pub fn remove(&mut self, root: &Path) -> bool {
        let normalised = normalise(root);
        let before = self.roots.len();
        self.roots
            .retain(|existing| normalise(existing) != normalised);
        self.roots.len() != before
    }

    /// Write the index to `path`, creating parent directories and replacing the
    /// file atomically.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let raw =
            serde_json::to_string_pretty(self).context("failed to serialise project index")?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, raw).with_context(|| format!("failed to write {}", tmp.display()))?;
        std::fs::rename(&tmp, path)
            .with_context(|| format!("failed to replace {}", path.display()))?;
        Ok(())
    }

    /// Write the index to [`ProjectIndex::default_path`].
    pub fn save_default(&self) -> Result<()> {
        let path = Self::default_path()
            .context("no config directory available: set XDG_CONFIG_HOME or HOME")?;
        self.save(&path)
    }

    /// Load every remembered project. Roots that no longer hold a readable
    /// project are skipped instead of failing the whole listing.
    pub fn projects(&self) -> Vec<Project> {
        self.roots
            .iter()
            .filter_map(|root| ProjectStore::new(root).load_project().ok())
            .collect()
    }
}

/// Create a project: make sure the root exists, build the `Project`, and
/// initialise its `.ocean/` context directory.
pub fn create_project(name: &str, root: &Path, agents: Vec<AgentConfig>) -> Result<Project> {
    if name.trim().is_empty() {
        bail!("project name must not be empty");
    }
    std::fs::create_dir_all(root)
        .with_context(|| format!("failed to create project root {}", root.display()))?;
    let mut project = Project::new(name.trim().to_string(), root.to_path_buf());
    project.agents = agents;
    ProjectStore::new(root)
        .init(&project)
        .with_context(|| format!("failed to initialise project context in {}", root.display()))?;
    Ok(project)
}

/// Lexically normalise a path for comparison: collapse `.`, resolve `..` where
/// possible and drop trailing separators. The filesystem is not consulted.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ocean-projects-{tag}-{nanos}"));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn create_project_initialises_context_and_round_trips() {
        let root = temp_dir("create").join("demo");
        let project = create_project("Demo", &root, Vec::new()).expect("create project");
        assert_eq!(project.name, "Demo");
        assert!(root.join(".ocean").join("project.json").is_file());

        let loaded = ProjectStore::new(&root)
            .load_project()
            .expect("load project");
        assert_eq!(loaded.id, project.id);
        assert_eq!(loaded.name, "Demo");
    }

    #[test]
    fn create_project_rejects_blank_name() {
        let root = temp_dir("blank");
        assert!(create_project("   ", &root, Vec::new()).is_err());
    }

    #[test]
    fn index_save_and_load_round_trip() {
        let dir = temp_dir("index");
        let path = dir.join("nested").join(INDEX_FILE);
        let mut index = ProjectIndex::default();
        index.add(&dir.join("a"));
        index.add(&dir.join("b"));
        index.save(&path).expect("save index");

        let loaded = ProjectIndex::load(&path).expect("load index");
        assert_eq!(loaded.roots().len(), 2);
        assert_eq!(loaded.roots()[0], dir.join("a"));
    }

    #[test]
    fn missing_index_file_is_empty_not_an_error() {
        let dir = temp_dir("missing");
        let index = ProjectIndex::load(&dir.join("nope.json")).expect("load index");
        assert!(index.roots().is_empty());
    }

    #[test]
    fn malformed_index_file_is_an_error() {
        let dir = temp_dir("malformed");
        let path = dir.join(INDEX_FILE);
        std::fs::write(&path, "{ not json").expect("write file");
        assert!(ProjectIndex::load(&path).is_err());
    }

    #[test]
    fn add_deduplicates_equivalent_paths_and_remove_works() {
        let dir = temp_dir("dedupe");
        let mut index = ProjectIndex::default();
        index.add(&dir.join("a"));
        index.add(&dir.join("a").join("..").join("a"));
        index.add(&dir.join("a").join("."));
        assert_eq!(index.roots().len(), 1);
        assert!(index.remove(&dir.join("a")));
        assert!(!index.remove(&dir.join("a")));
        assert!(index.roots().is_empty());
    }

    #[test]
    fn projects_skips_roots_without_a_readable_project() {
        let dir = temp_dir("projects");
        let good = dir.join("good");
        create_project("Good", &good, Vec::new()).expect("create project");

        let mut index = ProjectIndex::default();
        index.add(&good);
        index.add(&dir.join("ghost"));

        let projects = index.projects();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].name, "Good");
    }

    #[test]
    fn default_path_uses_xdg_config_home_when_absolute() {
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        std::env::set_var("XDG_CONFIG_HOME", "/tmp/ocean-xdg");
        let path = ProjectIndex::default_path().expect("default path");
        assert_eq!(
            path,
            PathBuf::from("/tmp/ocean-xdg/project-ocean").join(INDEX_FILE)
        );
        match previous {
            Some(value) => std::env::set_var("XDG_CONFIG_HOME", value),
            None => std::env::remove_var("XDG_CONFIG_HOME"),
        }
    }
}
