//! Installing the bundled guidance: skills, agents and Claude hook wiring.
//!
//! Mirrors `pcbwright init` from the release binary: Claude gets skills, agents and
//! hooks; Codex gets the same skills under `~/.agents/skills`.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

use crate::assets_gen;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Client {
    Claude,
    Codex,
}

impl Client {
    pub fn parse(s: &str) -> Result<Client> {
        match s {
            "claude" => Ok(Client::Claude),
            "codex" => Ok(Client::Codex),
            other => bail!("unknown client '{other}'; expected 'claude' or 'codex'"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Client::Claude => "claude",
            Client::Codex => "codex",
        }
    }

    fn root(self) -> PathBuf {
        let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
        match self {
            Client::Claude => home.join(".claude"),
            Client::Codex => home.join(".agents"),
        }
    }
}

pub struct InstallReport {
    pub skills: Vec<String>,
    pub agents: Vec<String>,
    pub hooks: usize,
    pub root: PathBuf,
}

pub fn install(client: Client) -> Result<InstallReport> {
    let root = client.root();
    let mut skills = Vec::new();
    let mut agents = Vec::new();
    let mut hook_count = 0;

    for (path, contents) in assets_gen::FILES {
        if let Some(rest) = path.strip_prefix("skills/") {
            let dest = root.join("skills").join(rest);
            write_file(&dest, contents)?;
            if rest.ends_with("/SKILL.md") {
                skills.push(rest.trim_end_matches("/SKILL.md").to_string());
            }
        } else if let Some(rest) = path.strip_prefix("agents/") {
            if client == Client::Claude {
                let dest = root.join("agents").join(rest);
                write_file(&dest, contents)?;
                agents.push(rest.to_string());
            }
        }
    }

    if client == Client::Claude {
        hook_count = patch_settings(&root, &std::env::current_exe()?)?;
    }

    // Record that this client was installed, as the original does.
    let marker = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".pcbwright")
        .join(format!(".installed-{}", client.name()));
    write_file(&marker, env!("CARGO_PKG_VERSION"))?;

    Ok(InstallReport {
        skills,
        agents,
        hooks: hook_count,
        root,
    })
}

fn write_file(path: &Path, contents: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    pcbwright_sexp::atomic_write(path, contents)
}

/// The four PreToolUse hooks, with the tool matchers the release binary installs.
const HOOKS: &[(&str, &str)] = &[
    (
        "pre-pcb-ipc",
        "add_via|align_components|apply_specctra_ses|delete_component|delete_trace|duplicate_component|edit_board_footprint_graphic|edit_component|find_component|get_board_stackup|get_component_list|get_nets_list|list_board_footprint_graphics|modify_trace|place_component_array|plan_specctra_ses_import|query_traces|repair_corrupted_footprints|route_differential_pair|route_pad_to_pad|route_trace|set_placed_footprint_models|update_footprints_from_library|update_pcb_from_schematic",
    ),
    (
        "pre-pcb-fallback",
        "add_board_outline|add_board_text|add_copper_pour|add_mounting_hole|add_zone|delete_graphics|flip_component|get_board_extents|get_component_pads|get_layer_list|get_netclasses|get_pad_position|import_svg_logo|move_component|place_component|rotate_component|set_board_size|set_component_placements",
    ),
    ("pre-pcb-closed", "add_layer"),
    (
        "pre-pcb-conditional",
        "auto_place_from_schematic|place_decoupling_caps|plan_bga_fanout|refine_placement_force_directed",
    ),
];

fn patch_settings(root: &Path, exe: &Path) -> Result<usize> {
    let path = root.join("settings.json");
    let mut settings: serde_json::Value = if path.exists() {
        serde_json::from_str(&std::fs::read_to_string(&path)?)
            .unwrap_or_else(|_| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };

    let exe = exe.display().to_string();
    let hooks: Vec<serde_json::Value> = HOOKS
        .iter()
        .map(|(name, matcher)| {
            serde_json::json!({
                "matcher": format!("mcp__pcbwright__({matcher})"),
                "hooks": [{
                    "type": "command",
                    "command": format!("'{exe}' hook '{name}'"),
                }],
            })
        })
        .collect();

    let count = hooks.len();
    settings["hooks"] = serde_json::json!({ "PreToolUse": hooks });
    write_file(&path, &(serde_json::to_string_pretty(&settings)? + "\n"))?;
    Ok(count)
}

pub fn uninstall(client: Client) -> Result<Vec<PathBuf>> {
    let root = client.root();
    let mut removed = Vec::new();

    let skills_dir = root.join("skills");
    for (path, _) in assets_gen::FILES {
        if let Some(rest) = path.strip_prefix("skills/") {
            let dest = skills_dir.join(rest);
            if dest.exists() {
                std::fs::remove_file(&dest)?;
                removed.push(dest);
            }
        } else if let Some(rest) = path.strip_prefix("agents/") {
            if client == Client::Claude {
                let dest = root.join("agents").join(rest);
                if dest.exists() {
                    std::fs::remove_file(&dest)?;
                    removed.push(dest);
                }
            }
        }
    }

    // Strip our hook entries but leave anything else the user had.
    if client == Client::Claude {
        let path = root.join("settings.json");
        if path.exists() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(hooks) = v.get_mut("hooks") {
                        hooks["PreToolUse"] = serde_json::json!([]);
                    }
                    write_file(&path, &(serde_json::to_string_pretty(&v)? + "\n"))?;
                    removed.push(path);
                }
            }
        }
    }

    let marker = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".pcbwright")
        .join(format!(".installed-{}", client.name()));
    if marker.exists() {
        std::fs::remove_file(&marker)?;
        removed.push(marker);
    }

    Ok(removed)
}

pub struct StatusReport {
    pub client: Client,
    pub installed: bool,
    pub skills: Vec<String>,
    pub missing: Vec<String>,
    pub kicad_cli: Option<String>,
}

pub fn status(client: Client) -> StatusReport {
    let root = client.root();
    let mut skills = Vec::new();
    let mut missing = Vec::new();

    for (path, _) in assets_gen::FILES {
        if let Some(rest) = path.strip_prefix("skills/") {
            if !rest.ends_with("/SKILL.md") {
                continue;
            }
            let name = rest.trim_end_matches("/SKILL.md");
            if root.join("skills").join(rest).exists() {
                skills.push(name.to_string());
            } else {
                missing.push(name.to_string());
            }
        }
    }

    let marker = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".pcbwright")
        .join(format!(".installed-{}", client.name()));

    StatusReport {
        client,
        installed: marker.exists(),
        skills,
        missing,
        kicad_cli: find_kicad_cli(),
    }
}

/// Best-effort `kicad-cli` discovery, matching the original's PATH probe.
pub fn find_kicad_cli() -> Option<String> {
    if let Ok(p) = std::env::var("KICAD_CLI") {
        if Path::new(&p).exists() {
            return Some(p);
        }
    }
    let path = std::env::var("PATH").unwrap_or_default();
    for dir in path.split(':') {
        for name in ["kicad-cli", "kicad-cli.exe"] {
            let candidate = Path::new(dir).join(name);
            if candidate.is_file() {
                return Some(candidate.display().to_string());
            }
        }
    }
    for p in [
        "/usr/bin/kicad-cli",
        "/usr/local/bin/kicad-cli",
        "/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli",
        "C:\\Program Files\\KiCad\\10.0\\bin\\kicad-cli.exe",
    ] {
        if Path::new(p).is_file() {
            return Some(p.to_string());
        }
    }
    None
}

/// Content of one bundled skill or hook, for the `skill` / `hook` subcommands.
pub fn asset(path: &str) -> Option<&'static str> {
    assets_gen::get(path)
}

pub fn skill_names() -> Vec<&'static str> {
    assets_gen::FILES
        .iter()
        .filter_map(|(p, _)| p.strip_prefix("skills/"))
        .filter_map(|p| p.strip_suffix("/SKILL.md"))
        .collect()
}
