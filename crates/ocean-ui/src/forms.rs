//! What the project form and the agent form submit. No gpui types here, so it
//! is testable without a window.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{bail, Context, Result};
use ocean_core::domain::{AgentConfig, Project};
use ocean_core::projects::{create_project, ProjectIndex};
use ocean_core::registry::AgentRegistry;

/// Create the project, initialise its `.ocean/` context and remember its root.
/// The caller saves the index.
pub fn create_project_in_index(
    index: &mut ProjectIndex,
    name: &str,
    root: &Path,
    agents: Vec<AgentConfig>,
) -> Result<Project> {
    let project = create_project(name, root, agents)?;
    index.add(&project.root);
    Ok(project)
}

/// The agent a project runs on: its own first entry, which is what
/// `AgentAssignment::for_project` uses.
pub fn project_agent(project: &Project) -> Option<&AgentConfig> {
    project.agents.first()
}

/// Point the project at `agent_id`, taken from its own agents or the registry.
/// The project's list is replaced, so the chosen agent is the first entry.
pub fn set_project_agent(
    project: &mut Project,
    registry: &AgentRegistry,
    agent_id: &str,
) -> Result<()> {
    let agent = project
        .agents
        .iter()
        .find(|agent| agent.id == agent_id)
        .cloned()
        .or_else(|| registry.get(agent_id).cloned())
        .with_context(|| format!("未找到代理 `{agent_id}`"))?;
    project.agents = vec![agent];
    Ok(())
}

/// The agent editor's fields, exactly as typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentForm {
    pub id: String,
    pub name: String,
    pub command: String,
    pub args: String,
    pub env: String,
    pub description: String,
}

impl AgentForm {
    /// The fields of an existing agent, ready to edit.
    pub fn from_agent(agent: &AgentConfig) -> Self {
        Self {
            id: agent.id.clone(),
            name: agent.name.clone(),
            command: agent.command.clone(),
            args: agent.args.join(" "),
            env: agent
                .env
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join(", "),
            description: agent.description.clone(),
        }
    }

    /// The config to upsert into the registry.
    ///
    /// ponytail: `args` is split on whitespace and `env` on commas, so neither
    /// understands quoting; an argument or value containing a space has to be
    /// written in `agents.toml`. Switch to `shell-words` if that bites.
    pub fn to_config(&self) -> Result<AgentConfig> {
        let id = self.id.trim();
        let command = self.command.trim();
        if id.is_empty() {
            bail!("代理 id 不能为空");
        }
        if command.is_empty() {
            bail!("命令不能为空");
        }
        let mut env = BTreeMap::new();
        for pair in self
            .env
            .split(',')
            .map(str::trim)
            .filter(|pair| !pair.is_empty())
        {
            let (key, value) = pair
                .split_once('=')
                .with_context(|| format!("环境变量 `{pair}` 应写成 KEY=VALUE"))?;
            env.insert(key.trim().to_string(), value.trim().to_string());
        }
        let name = self.name.trim();
        Ok(AgentConfig {
            id: id.to_string(),
            name: if name.is_empty() {
                id.to_string()
            } else {
                name.to_string()
            },
            description: self.description.trim().to_string(),
            command: command.to_string(),
            args: self.args.split_whitespace().map(str::to_string).collect(),
            env,
            cwd: None,
            builtin: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use uuid::Uuid;

    /// Scratch directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ocean-ui-{tag}-{}", Uuid::new_v4()));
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

    fn registry(tmp: &TempDir) -> AgentRegistry {
        AgentRegistry::load(Some(tmp.path().join("agents.toml"))).unwrap()
    }

    #[test]
    fn creating_a_project_initialises_it_and_indexes_its_root() {
        let tmp = TempDir::new("create");
        let root = tmp.path().join("demo");
        let mut index = ProjectIndex::default();

        let project = create_project_in_index(&mut index, "Demo", &root, Vec::new()).unwrap();

        assert_eq!(project.name, "Demo");
        assert!(root.join(".ocean").join("project.json").is_file());
        assert_eq!(index.roots(), &[root]);
    }

    #[test]
    fn a_blank_name_or_a_missing_root_is_reported() {
        let tmp = TempDir::new("blank");
        let mut index = ProjectIndex::default();
        assert!(
            create_project_in_index(&mut index, "  ", &tmp.path().join("x"), Vec::new()).is_err()
        );
        assert!(index.roots().is_empty());
    }

    #[test]
    fn choosing_an_agent_makes_it_the_projects_first_entry() {
        let tmp = TempDir::new("agent");
        let registry = registry(&tmp);
        let mut project = Project::new("Demo", tmp.path());

        assert!(
            project_agent(&project).is_none(),
            "a new project runs on no agent"
        );
        set_project_agent(&mut project, &registry, "gemini").unwrap();

        let agent = project_agent(&project).expect("the chosen agent");
        assert_eq!(agent.id, "gemini");
        assert_eq!(agent.command, "gemini");
        assert_eq!(project.agents.len(), 1);
    }

    #[test]
    fn an_unknown_agent_is_an_error_and_leaves_the_project_alone() {
        let tmp = TempDir::new("unknown");
        let registry = registry(&tmp);
        let mut project = Project::new("Demo", tmp.path());
        set_project_agent(&mut project, &registry, "gemini").unwrap();

        let err = set_project_agent(&mut project, &registry, "nope").unwrap_err();

        assert!(format!("{err:#}").contains("nope"), "{err:#}");
        assert_eq!(project_agent(&project).unwrap().id, "gemini");
    }

    #[test]
    fn the_form_parses_arguments_and_environment() {
        let form = AgentForm {
            id: " mine ".to_string(),
            name: " Mine ".to_string(),
            command: " my-agent ".to_string(),
            args: "acp  --flag".to_string(),
            env: "KEY=value, OTHER=two ".to_string(),
            description: " hand written ".to_string(),
        };

        let config = form.to_config().unwrap();

        assert_eq!(config.id, "mine");
        assert_eq!(config.name, "Mine");
        assert_eq!(config.command, "my-agent");
        assert_eq!(config.args, vec!["acp".to_string(), "--flag".to_string()]);
        assert_eq!(config.env.get("KEY").map(String::as_str), Some("value"));
        assert_eq!(config.env.get("OTHER").map(String::as_str), Some("two"));
        assert_eq!(config.description, "hand written");
        assert!(!config.builtin);
    }

    #[test]
    fn an_empty_name_falls_back_to_the_id_and_empty_lists_stay_empty() {
        let form = AgentForm {
            id: "mine".to_string(),
            command: "my-agent".to_string(),
            ..AgentForm::default()
        };

        let config = form.to_config().unwrap();

        assert_eq!(config.name, "mine");
        assert!(config.args.is_empty());
        assert!(config.env.is_empty());
    }

    #[test]
    fn a_missing_id_command_or_env_separator_is_rejected() {
        let base = AgentForm {
            id: "mine".to_string(),
            command: "my-agent".to_string(),
            ..AgentForm::default()
        };

        let blank_id = AgentForm {
            id: "  ".to_string(),
            ..base.clone()
        };
        assert!(blank_id.to_config().is_err());

        let blank_command = AgentForm {
            command: String::new(),
            ..base.clone()
        };
        assert!(blank_command.to_config().is_err());

        let bad_env = AgentForm {
            env: "KEY".to_string(),
            ..base
        };
        let err = bad_env.to_config().unwrap_err();
        assert!(format!("{err:#}").contains("KEY=VALUE"), "{err:#}");
    }

    #[test]
    fn an_edited_agent_round_trips_through_the_form() {
        let tmp = TempDir::new("round-trip");
        let mut registry = registry(&tmp);
        let mut agent = AgentConfig::new("mine", "Mine", "my-agent");
        agent.args = vec!["acp".to_string(), "--flag".to_string()];
        agent.env.insert("MODE".to_string(), "fast".to_string());
        registry.upsert(agent.clone()).unwrap();

        let form = AgentForm::from_agent(&agent);
        assert_eq!(form.args, "acp --flag");
        assert_eq!(form.env, "MODE=fast");
        assert_eq!(form.to_config().unwrap(), agent);
    }
}
