//! Configuration: user defaults, project overrides, and design rules.
//!
//! Mirrors the original resolution order: project file wins over the user file,
//! and a file that exists but cannot be parsed is refused rather than silently
//! replaced with defaults.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TransportMode {
    #[default]
    Stdio,
    Http,
    Both,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub kicad_cli: Option<String>,
    pub kicad_binary: Option<String>,
    pub project_dir: Option<PathBuf>,
    pub ipc_address: Option<String>,
    pub ipc_socket_path: Option<PathBuf>,
    pub transport: TransportMode,
    pub http_address: String,
    pub jlcpcb_db_path: Option<PathBuf>,
    pub log_level: String,
    pub auto_load_toolsets: bool,
    pub eager_toolsets: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            kicad_cli: None,
            kicad_binary: None,
            project_dir: None,
            ipc_address: None,
            ipc_socket_path: None,
            transport: TransportMode::Stdio,
            http_address: "127.0.0.1:3333".to_string(),
            jlcpcb_db_path: None,
            log_level: "info".to_string(),
            auto_load_toolsets: true,
            eager_toolsets: vec!["project".to_string(), "config".to_string()],
        }
    }
}

impl Config {
    /// Merge `over` on top of `self`, field by field, ignoring `None`.
    pub fn merge(&self, over: &Config) -> Config {
        Config {
            kicad_cli: over.kicad_cli.clone().or_else(|| self.kicad_cli.clone()),
            kicad_binary: over
                .kicad_binary
                .clone()
                .or_else(|| self.kicad_binary.clone()),
            project_dir: over
                .project_dir
                .clone()
                .or_else(|| self.project_dir.clone()),
            ipc_address: over
                .ipc_address
                .clone()
                .or_else(|| self.ipc_address.clone()),
            ipc_socket_path: over
                .ipc_socket_path
                .clone()
                .or_else(|| self.ipc_socket_path.clone()),
            transport: over.transport,
            http_address: if over.http_address.is_empty() {
                self.http_address.clone()
            } else {
                over.http_address.clone()
            },
            jlcpcb_db_path: over
                .jlcpcb_db_path
                .clone()
                .or_else(|| self.jlcpcb_db_path.clone()),
            log_level: if over.log_level.is_empty() {
                self.log_level.clone()
            } else {
                over.log_level.clone()
            },
            auto_load_toolsets: over.auto_load_toolsets,
            eager_toolsets: if over.eager_toolsets.is_empty() {
                self.eager_toolsets.clone()
            } else {
                over.eager_toolsets.clone()
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SourcedConfig {
    pub config: Config,
    pub user_source: SourceKind,
    pub project_source: SourceKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    File,
    Defaults,
    NotConfigured,
}

/// `~/.config/pcbwright/config.json` (or `$XDG_CONFIG_HOME`).
pub fn user_config_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("pcbwright").join("config.json");
        }
    }
    home_dir()
        .join(".config")
        .join("pcbwright")
        .join("config.json")
}

pub fn user_rules_path() -> PathBuf {
    user_config_path().with_file_name("rules.json")
}

pub fn project_config_path(project_dir: &Path) -> PathBuf {
    project_dir.join(".pcbwright").join("project.json")
}

pub fn project_rules_path(project_dir: &Path) -> PathBuf {
    project_dir.join(".pcbwright").join("rules.json")
}

pub fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/"))
}

fn read_config(path: &Path) -> Result<(Config, SourceKind)> {
    if !path.exists() {
        return Ok((Config::default(), SourceKind::Defaults));
    }
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let cfg: Config = serde_json::from_str(&text).with_context(|| {
        format!(
            "invalid_configuration: {} is not valid JSON",
            path.display()
        )
    })?;
    Ok((cfg, SourceKind::File))
}

pub fn load_user() -> Result<(Config, SourceKind)> {
    read_config(&user_config_path())
}

pub fn load_project(project_dir: &Path) -> Result<(Config, SourceKind)> {
    read_config(&project_config_path(project_dir))
}

/// User config overridden by project config.
pub fn effective(project_dir: Option<&Path>) -> Result<SourcedConfig> {
    let (user, user_source) = load_user()?;
    match project_dir {
        Some(dir) => {
            let (proj, project_source) = load_project(dir)?;
            Ok(SourcedConfig {
                config: user.merge(&proj),
                user_source,
                project_source,
            })
        }
        None => Ok(SourcedConfig {
            config: user,
            user_source,
            project_source: SourceKind::NotConfigured,
        }),
    }
}

pub fn save_user(cfg: &Config) -> Result<PathBuf> {
    let path = user_config_path();
    write_json(&path, cfg)?;
    Ok(path)
}

pub fn save_project(project_dir: &Path, cfg: &Config) -> Result<PathBuf> {
    let path = project_config_path(project_dir);
    write_json(&path, cfg)?;
    Ok(path)
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(value)?;
    pcbwright_sexp::atomic_write(path, &(text + "\n"))
}

// ---------------------------------------------------------------------------
// design rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesignRule {
    pub rule: String,
    pub scope: String,
    pub created: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuleSet {
    pub rules: Vec<DesignRule>,
}

impl RuleSet {
    pub fn add(&mut self, rule: &str, scope: &str) -> DesignRule {
        let r = DesignRule {
            rule: rule.to_string(),
            scope: scope.to_string(),
            created: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        self.rules.push(r.clone());
        r
    }
}

pub fn load_rules(path: &Path) -> Result<RuleSet> {
    if !path.exists() {
        return Ok(RuleSet::default());
    }
    let text = std::fs::read_to_string(path)?;
    serde_json::from_str(&text).with_context(|| {
        format!(
            "invalid_configuration: {} is not valid rules JSON",
            path.display()
        )
    })
}

pub fn add_rule(project_dir: Option<&Path>, rule: &str, scope: &str) -> Result<DesignRule> {
    if rule.trim().is_empty() {
        bail!("rule must not be empty");
    }
    match scope {
        "user" => {
            let path = user_rules_path();
            let mut set = load_rules(&path)?;
            let r = set.add(rule, "user");
            write_json(&path, &set)?;
            Ok(r)
        }
        "project" => {
            let dir = project_dir.context("project scope requires project_dir")?;
            let path = project_rules_path(dir);
            let mut set = load_rules(&path)?;
            let r = set.add(rule, "project");
            write_json(&path, &set)?;
            Ok(r)
        }
        other => bail!("scope must be 'user' or 'project', got {other}"),
    }
}

pub fn list_rules(project_dir: Option<&Path>) -> Result<Vec<DesignRule>> {
    let mut out = load_rules(&user_rules_path())?.rules;
    if let Some(dir) = project_dir {
        out.extend(load_rules(&project_rules_path(dir))?.rules);
    }
    Ok(out)
}
