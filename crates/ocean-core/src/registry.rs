//! ACP agent registry.
//!
//! The built-in presets live in `assets/agents.toml` and are embedded at
//! compile time; the user's own agents live in
//! `${XDG_CONFIG_HOME:-~/.config}/project-ocean/agents.toml`. A user entry
//! whose `id` matches a built-in replaces it entirely, so the user can point a
//! preset at a different binary or command line.
//!
//! The `builtin` flag is derived from the file an entry came from, never from
//! the file's contents: everything parsed from the user config, and everything
//! passed to [`AgentRegistry::upsert`], is a user entry.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::domain::AgentConfig;

/// Official ACP registry index, for refreshing the preset list later.
pub const ACP_REGISTRY_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";

const BUILTIN_AGENTS: &str = include_str!("../assets/agents.toml");
const BUILTIN_ORIGIN: &str = "assets/agents.toml";

/// One entry as it appears in a TOML file. `args`, `env`, `cwd` and `builtin`
/// are optional so a hand-written file stays short; `env` is declared last so
/// the table it serialises to never precedes a plain value.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cwd: Option<PathBuf>,
    /// Accepted for compatibility with hand-written files, never used.
    #[serde(default, skip_serializing)]
    #[allow(dead_code)]
    builtin: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    env: BTreeMap<String, String>,
}

impl Preset {
    fn into_config(self, builtin: bool) -> AgentConfig {
        AgentConfig {
            id: self.id,
            name: self.name,
            description: self.description,
            command: self.command,
            args: self.args,
            env: self.env,
            cwd: self.cwd,
            builtin,
        }
    }

    fn from_config(agent: &AgentConfig) -> Self {
        Self {
            id: agent.id.clone(),
            name: agent.name.clone(),
            description: agent.description.clone(),
            command: agent.command.clone(),
            args: agent.args.clone(),
            cwd: agent.cwd.clone(),
            builtin: false,
            env: agent.env.clone(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetsFile {
    #[serde(default)]
    agents: Vec<Preset>,
}

/// Built-in presets plus the user's own agents, merged by `id`.
#[derive(Clone, Debug)]
pub struct AgentRegistry {
    agents: Vec<AgentConfig>,
    user_config: Option<PathBuf>,
}

impl AgentRegistry {
    /// The embedded presets. Fails only if `assets/agents.toml` itself is
    /// malformed, which a test guards against.
    pub fn builtin() -> Result<Vec<AgentConfig>> {
        parse(BUILTIN_AGENTS, BUILTIN_ORIGIN, true)
    }

    /// Built-ins with `user_config` merged over them; `None` means
    /// [`default_user_config_path`](Self::default_user_config_path). A missing
    /// user config file is not an error.
    pub fn load(user_config: Option<PathBuf>) -> Result<Self> {
        let path = user_config.or_else(default_user_config_path);
        let mut agents = Self::builtin()?;
        if let Some(path) = &path {
            if let Some(raw) = read_optional(path)? {
                for user in parse(&raw, &path.display().to_string(), false)? {
                    match agents.iter_mut().find(|agent| agent.id == user.id) {
                        Some(builtin) => *builtin = user,
                        None => agents.push(user),
                    }
                }
            }
        }
        Ok(Self {
            agents,
            user_config: path,
        })
    }

    /// Every known agent, built-ins first.
    pub fn all(&self) -> &[AgentConfig] {
        &self.agents
    }

    pub fn get(&self, id: &str) -> Option<&AgentConfig> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    /// The entries that are not built-in, i.e. the ones `save` writes.
    pub fn user_entries(&self) -> Vec<AgentConfig> {
        self.agents
            .iter()
            .filter(|agent| !agent.builtin)
            .cloned()
            .collect()
    }

    /// Validate `agent`, then insert it or replace the entry with the same
    /// `id`. The stored entry is always a user entry (`builtin == false`).
    pub fn upsert(&mut self, mut agent: AgentConfig) -> Result<()> {
        validate(&agent)?;
        agent.builtin = false;
        match self.agents.iter_mut().find(|known| known.id == agent.id) {
            Some(known) => *known = agent,
            None => self.agents.push(agent),
        }
        Ok(())
    }

    /// Write the user entries back to the file they were loaded from, or to
    /// [`default_user_config_path`](Self::default_user_config_path).
    pub fn save(&self) -> Result<()> {
        let path = self
            .user_config
            .clone()
            .or_else(default_user_config_path)
            .context("no user config directory: set XDG_CONFIG_HOME or HOME")?;
        self.save_to(&path)
    }

    /// Write only the user entries to `path`, creating parent directories.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        let file = PresetsFile {
            agents: self
                .user_entries()
                .iter()
                .map(Preset::from_config)
                .collect(),
        };
        let raw = toml::to_string_pretty(&file)
            .with_context(|| format!("failed to serialize agents for {}", path.display()))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)
                .with_context(|| format!("failed to create {}", dir.display()))?;
        }
        write_atomic(path, &raw)
    }
}

/// `${XDG_CONFIG_HOME:-~/.config}/project-ocean/agents.toml`, or `None` when
/// neither variable names a directory.
pub fn default_user_config_path() -> Option<PathBuf> {
    user_config_path(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

/// The XDG rule on its own, so it can be tested without touching the
/// process environment.
fn user_config_path(xdg_config_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let base = xdg_config_home
        .map(PathBuf::from)
        // The XDG spec says a relative XDG_CONFIG_HOME must be ignored.
        .filter(|dir| dir.is_absolute())
        .or_else(|| home.map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("project-ocean").join("agents.toml"))
}

fn parse(source: &str, origin: &str, builtin: bool) -> Result<Vec<AgentConfig>> {
    let file: PresetsFile =
        toml::from_str(source).with_context(|| format!("failed to parse agents in {origin}"))?;
    let mut seen = HashSet::new();
    let mut agents = Vec::with_capacity(file.agents.len());
    for preset in file.agents {
        let agent = preset.into_config(builtin);
        validate(&agent).with_context(|| format!("invalid agent in {origin}"))?;
        if !seen.insert(agent.id.clone()) {
            bail!("duplicate agent id `{}` in {origin}", agent.id);
        }
        agents.push(agent);
    }
    Ok(agents)
}

fn validate(agent: &AgentConfig) -> Result<()> {
    if agent.id.is_empty() {
        bail!("agent id must not be empty");
    }
    if !is_slug(&agent.id) {
        bail!(
            "invalid agent id `{}`: ids must match [a-z0-9][a-z0-9_-]*",
            agent.id
        );
    }
    if agent.command.is_empty() {
        bail!("agent `{}` has an empty command", agent.id);
    }
    if agent.command.contains('\0') {
        bail!("agent `{}` has a command containing a NUL byte", agent.id);
    }
    Ok(())
}

fn is_slug(id: &str) -> bool {
    let mut chars = id.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn read_optional(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("failed to read {}", path.display())),
    }
}

/// Write through a uniquely named temporary sibling and rename, so a crash
/// cannot leave a half-written config behind.
fn write_atomic(path: &Path, contents: &str) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    fs::write(&tmp, contents).with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("failed to replace {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scratch directory under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("ocean-registry-{tag}-{}", Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn config(&self) -> PathBuf {
            self.0.join("agents.toml")
        }

        fn write_config(&self, contents: &str) -> PathBuf {
            let path = self.config();
            fs::write(&path, contents).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn user_toml(id: &str, command: &str) -> String {
        format!(
            "[[agents]]\nid = \"{id}\"\nname = \"Mine\"\ncommand = \"{command}\"\nargs = [\"acp\"]\n"
        )
    }

    #[test]
    fn embedded_presets_parse_and_cover_at_least_ten_agents() {
        let agents = AgentRegistry::builtin().unwrap();
        assert!(
            agents.len() >= 10,
            "only {} built-in presets are embedded",
            agents.len()
        );
    }

    #[test]
    fn every_builtin_entry_is_well_formed() {
        for agent in AgentRegistry::builtin().unwrap() {
            assert!(!agent.command.is_empty(), "{} has no command", agent.id);
            assert!(!agent.name.is_empty(), "{} has no name", agent.id);
            assert!(is_slug(&agent.id), "{} is not a slug", agent.id);
            assert!(agent.builtin, "{} must be a built-in", agent.id);
            assert!(
                agent.env.is_empty(),
                "{} must not ship environment variables",
                agent.id
            );
        }
    }

    #[test]
    fn builtin_ids_are_unique() {
        let agents = AgentRegistry::builtin().unwrap();
        let mut ids: Vec<&str> = agents.iter().map(|agent| agent.id.as_str()).collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "built-in ids repeat");
    }

    #[test]
    fn a_user_entry_replaces_the_builtin_with_the_same_id() {
        let tmp = TempDir::new("override");
        let path = tmp.write_config(&user_toml("gemini", "my-gemini"));

        let registry = AgentRegistry::load(Some(path)).unwrap();

        let gemini = registry.get("gemini").expect("the built-in id survives");
        assert_eq!(gemini.command, "my-gemini");
        assert!(!gemini.builtin, "an override is a user entry");
        assert_eq!(
            registry.all().len(),
            AgentRegistry::builtin().unwrap().len()
        );
        assert_eq!(registry.user_entries().len(), 1);
    }

    #[test]
    fn a_user_only_entry_is_added_after_the_builtins() {
        let tmp = TempDir::new("user-only");
        let path = tmp.write_config(&user_toml("my-agent", "my-agent"));

        let registry = AgentRegistry::load(Some(path)).unwrap();

        let added = registry.get("my-agent").expect("user entry is merged in");
        assert!(!added.builtin);
        assert_eq!(added.args, vec!["acp".to_string()]);
        assert_eq!(
            registry.all().len(),
            AgentRegistry::builtin().unwrap().len() + 1
        );
    }

    #[test]
    fn a_missing_user_config_yields_just_the_builtins() {
        let tmp = TempDir::new("missing");
        let registry = AgentRegistry::load(Some(tmp.config())).unwrap();

        assert_eq!(registry.all(), AgentRegistry::builtin().unwrap().as_slice());
        assert!(registry.user_entries().is_empty());
        assert!(registry.get("gemini").is_some());
        assert!(registry.get("nope").is_none());
    }

    #[test]
    fn malformed_toml_is_an_error_naming_the_file() {
        let tmp = TempDir::new("malformed");
        let path = tmp.write_config("[[agents]\nid = \"x\"\n");

        let err = AgentRegistry::load(Some(path)).unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("agents.toml"), "{message}");
    }

    #[test]
    fn a_duplicate_id_inside_one_file_is_an_error() {
        let tmp = TempDir::new("duplicate");
        let path = tmp.write_config(&format!(
            "{}{}",
            user_toml("twice", "one"),
            user_toml("twice", "two")
        ));

        let err = AgentRegistry::load(Some(path)).unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("twice"), "{message}");
        assert!(message.contains("duplicate"), "{message}");
    }

    #[test]
    fn an_entry_with_an_empty_command_is_an_error() {
        let tmp = TempDir::new("empty-command");
        let path = tmp.write_config(&user_toml("broken", ""));

        let err = AgentRegistry::load(Some(path)).unwrap_err();
        let message = format!("{err:#}");
        assert!(message.contains("broken"), "{message}");
        assert!(message.contains("empty command"), "{message}");
    }

    #[test]
    fn save_to_then_load_round_trips_user_entries_without_builtins() {
        let tmp = TempDir::new("round-trip");
        let path = tmp.0.join("nested").join("agents.toml");
        let mut registry = AgentRegistry::load(Some(path.clone())).unwrap();
        let mut agent = AgentConfig::new("mine", "Mine", "my-agent");
        agent.description = "hand written".to_string();
        agent.args = vec!["acp".to_string(), "--flag".to_string()];
        agent.env.insert("MODE".to_string(), "fast".to_string());
        agent.cwd = Some(PathBuf::from("/tmp/mine"));
        registry.upsert(agent.clone()).unwrap();

        registry.save_to(&path).unwrap();

        let raw = fs::read_to_string(&path).unwrap();
        for builtin in AgentRegistry::builtin().unwrap() {
            let id_line = format!("id = \"{}\"", builtin.id);
            assert!(
                !raw.contains(&id_line),
                "{} must not be saved: {raw}",
                builtin.id
            );
        }

        let reloaded = AgentRegistry::load(Some(path)).unwrap();
        assert_eq!(reloaded.user_entries(), vec![agent]);
        assert_eq!(
            reloaded.all().len(),
            AgentRegistry::builtin().unwrap().len() + 1
        );
    }

    #[test]
    fn upsert_rejects_an_invalid_id_and_an_empty_command() {
        let tmp = TempDir::new("upsert-invalid");
        let mut registry = AgentRegistry::load(Some(tmp.config())).unwrap();

        for id in ["", "Gemini", "-leading", "with space", "with/slash"] {
            let err = registry
                .upsert(AgentConfig::new(id, "Bad", "cmd"))
                .unwrap_err();
            assert!(format!("{err:#}").contains("id"), "{id}: {err:#}");
        }
        assert!(registry
            .upsert(AgentConfig::new("nul", "Nul", "cmd\0evil"))
            .is_err());

        let err = registry
            .upsert(AgentConfig::new("empty", "Empty", ""))
            .unwrap_err();
        assert!(format!("{err:#}").contains("empty command"), "{err:#}");

        assert_eq!(registry.all(), AgentRegistry::builtin().unwrap().as_slice());
    }

    #[test]
    fn upsert_replaces_an_entry_and_keeps_it_a_user_entry() {
        let tmp = TempDir::new("upsert-replace");
        let mut registry = AgentRegistry::load(Some(tmp.config())).unwrap();
        let mut builtin = registry.get("goose").unwrap().clone();
        assert!(builtin.builtin);

        builtin.command = "goose-dev".to_string();
        registry.upsert(builtin).unwrap();

        let goose = registry.get("goose").unwrap();
        assert_eq!(goose.command, "goose-dev");
        assert!(!goose.builtin);
        assert_eq!(
            registry.all().len(),
            AgentRegistry::builtin().unwrap().len()
        );
        assert_eq!(registry.user_entries().len(), 1);
    }

    #[test]
    fn the_user_config_path_follows_the_xdg_rules() {
        let xdg = |value: &str| Some(OsString::from(value));
        let expected = PathBuf::from("/cfg/project-ocean/agents.toml");
        assert_eq!(
            user_config_path(xdg("/cfg"), xdg("/home/me")),
            Some(expected.clone())
        );
        assert_eq!(
            user_config_path(None, xdg("/home/me")),
            Some(PathBuf::from("/home/me/.config/project-ocean/agents.toml"))
        );
        // A relative or empty XDG_CONFIG_HOME is ignored per the XDG spec.
        assert_eq!(
            user_config_path(xdg("relative"), xdg("/home/me")),
            Some(PathBuf::from("/home/me/.config/project-ocean/agents.toml"))
        );
        assert_eq!(
            user_config_path(xdg(""), xdg("/home/me")),
            Some(PathBuf::from("/home/me/.config/project-ocean/agents.toml"))
        );
        assert_eq!(user_config_path(None, None), None);
    }
}
