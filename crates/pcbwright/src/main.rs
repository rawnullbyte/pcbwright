//! PCBwright — MCP server for KiCad 10.
//!
//! Reconstructed from the PCBwright-EDA v0.15.0 release binary. Serves the same
//! 236-tool MCP surface, installs the same bundled guidance, and edits real
//! KiCad projects.

mod assets_gen;
mod install;
mod transport;
mod viewer;

use anyhow::{bail, Context, Result};
use std::io::IsTerminal;
use std::path::PathBuf;

use pcbwright_core::config::{self, TransportMode};
use pcbwright_core::Server;

const HELP: &str = "\
PCBwright — MCP server for KiCad EDA with embedded guidance.

USAGE:
  pcbwright                  Start MCP server (stdio) or install (TTY)
  pcbwright serve            Start the MCP server
  pcbwright viewer <sheet>   Live schematic preview in a browser
  pcbwright [--client <client>] [--config <path>]
  pcbwright init [--client <client>]
  pcbwright uninstall [--client <client>]
  pcbwright status [--client <client>]
  pcbwright skill <name>     Print skill content (for hooks)
  pcbwright hook <name>      Print structured Claude hook JSON
  pcbwright transaction status <project-dir>
  pcbwright transaction recover <project-dir>
  pcbwright --version        Print version
  pcbwright --help           This message

CLIENTS:
  claude (default)         Skills, agents, and hooks under ~/.claude
  codex                    Skills under ~/.agents/skills
";

fn main() {
    if let Err(e) = run() {
        eprintln!("pcbwright: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("pcbwright {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let client = parse_client(&args)?;
    let config_path = parse_flag(&args, "--config");

    let command = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .map(|s| s.as_str())
        .unwrap_or("");

    match command {
        "init" | "install" => cmd_init(client),
        "uninstall" => cmd_uninstall(client),
        "status" => cmd_status(client),
        "skill" => cmd_skill(&args),
        "hook" => cmd_hook(&args),
        "transaction" => cmd_transaction(&args),
        "viewer" => {
            let rest = positional_after(&args, "viewer");
            let mut viewer_args: Vec<String> = rest;
            // Pass through the flags the viewer understands.
            for flag in ["--port", "--no-open", "--once"] {
                if let Some(v) = parse_flag(&args, flag) {
                    viewer_args.push(flag.to_string());
                    if flag == "--port" {
                        viewer_args.push(v);
                    }
                } else if args.iter().any(|a| a == flag) {
                    viewer_args.push(flag.to_string());
                }
            }
            viewer::run(&viewer_args)
        }
        "serve" | "" => cmd_serve(config_path),
        other => {
            bail!("unknown command '{other}'. Run 'pcbwright --help' for usage.")
        }
    }
}

fn parse_client(args: &[String]) -> Result<install::Client> {
    match parse_flag(args, "--client") {
        Some(c) => install::Client::parse(&c),
        None => Ok(install::Client::Claude),
    }
}

fn parse_flag(args: &[String], flag: &str) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == flag {
            return it.next().cloned();
        }
        if let Some(rest) = a.strip_prefix(&format!("{flag}=")) {
            return Some(rest.to_string());
        }
    }
    None
}

fn positional_after(args: &[String], command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = false;
    for a in args {
        if !seen {
            if a == command {
                seen = true;
            }
            continue;
        }
        if a.starts_with("--") {
            continue;
        }
        out.push(a.clone());
    }
    out
}

fn load_config(path: Option<String>) -> Result<config::Config> {
    if let Some(p) = path {
        let text = std::fs::read_to_string(&p).with_context(|| format!("cannot read {p}"))?;
        let cfg: config::Config =
            serde_json::from_str(&text).with_context(|| format!("{p} is not valid config JSON"))?;
        return Ok(cfg);
    }
    Ok(config::effective(None)?.config)
}

fn cmd_serve(config_path: Option<String>) -> Result<()> {
    let config = load_config(config_path)?;
    let server = Server::new(config.clone());

    match config.transport {
        TransportMode::Stdio => transport::stdio::serve(server),
        TransportMode::Http => transport::http::serve(server, &config.http_address),
        TransportMode::Both => {
            // HTTP in a background thread, stdio on the main thread.
            let addr = config.http_address.clone();
            let http_server = Server::new(config);
            std::thread::spawn(move || {
                if let Err(e) = transport::http::serve(http_server, &addr) {
                    eprintln!("http transport stopped: {e}");
                }
            });
            transport::stdio::serve(server)
        }
    }
}

fn cmd_init(client: install::Client) -> Result<()> {
    println!(
        "Installing PCBwright skills{} for {}...",
        if client == install::Client::Claude {
            ", agents, and hooks"
        } else {
            ""
        },
        match client {
            install::Client::Claude => "Claude",
            install::Client::Codex => "Codex",
        }
    );
    println!();
    let report = install::install(client)?;
    for s in &report.skills {
        println!("  [+] Skill: {s}");
    }
    for a in &report.agents {
        println!("  [+] Agent: {a}");
    }
    if report.hooks > 0 {
        println!(
            "  [+] Hooks: {} entries patched into settings.json",
            report.hooks
        );
    }
    println!();
    match install::find_kicad_cli() {
        Some(p) => println!("  [+] Found KiCAD at: {p}"),
        None => {
            println!("  [!] kicad-cli not found on PATH; exports and ERC/DRC will be unavailable")
        }
    }
    println!();
    println!(
        "Done: {} skills, {} agents, {} hooks installed for {} in {}",
        report.skills.len(),
        report.agents.len(),
        report.hooks,
        match client {
            install::Client::Claude => "Claude",
            install::Client::Codex => "Codex",
        },
        report.root.display()
    );
    Ok(())
}

fn cmd_uninstall(client: install::Client) -> Result<()> {
    let removed = install::uninstall(client)?;
    println!("Removed {} files for {}", removed.len(), client.name());
    for p in removed {
        println!("  [-] {}", p.display());
    }
    Ok(())
}

fn cmd_status(client: install::Client) -> Result<()> {
    let s = install::status(client);
    println!("Client:      {}", s.client.name());
    println!("Installed:   {}", if s.installed { "yes" } else { "no" });
    println!("Skills:      {}", s.skills.join(", "));
    if !s.missing.is_empty() {
        println!("Missing:     {}", s.missing.join(", "));
    }
    match s.kicad_cli {
        Some(p) => println!("kicad-cli:   {p}"),
        None => println!("kicad-cli:   not found"),
    }
    println!("Version:     {}", env!("CARGO_PKG_VERSION"));
    Ok(())
}

fn cmd_skill(args: &[String]) -> Result<()> {
    let names = positional_after(args, "skill");
    let name = names.first().context("usage: pcbwright skill <name>")?;
    let path = format!("skills/{name}/SKILL.md");
    match install::asset(&path) {
        Some(text) => {
            print!("{text}");
            Ok(())
        }
        None => bail!(
            "Unknown skill: {name}. Available: {}",
            install::skill_names().join(", ")
        ),
    }
}

fn cmd_hook(args: &[String]) -> Result<()> {
    let names = positional_after(args, "hook");
    let name = names.first().context("usage: pcbwright hook <name>")?;
    let path = format!("hooks/{name}.json");
    match install::asset(&path) {
        Some(text) => {
            print!("{text}");
            Ok(())
        }
        None => bail!(
            "Unknown hook: {name}. Available: pre-pcb-ipc, pre-pcb-fallback, pre-pcb-closed, pre-pcb-conditional"
        ),
    }
}

fn cmd_transaction(args: &[String]) -> Result<()> {
    let rest = positional_after(args, "transaction");
    let sub = rest.first().map(|s| s.as_str()).unwrap_or("");
    let dir = rest.get(1).map(PathBuf::from);

    match sub {
        "status" => {
            let dir = dir.context("usage: pcbwright transaction status <project-dir>")?;
            let journal = dir.join(".pcbwright").join("journal");
            if !journal.exists() {
                println!("No pending transactions in {}", dir.display());
                return Ok(());
            }
            let mut count = 0;
            for entry in std::fs::read_dir(&journal)? {
                let e = entry?;
                println!("  pending: {}", e.path().display());
                count += 1;
            }
            println!("{count} pending transaction(s)");
            Ok(())
        }
        "recover" => {
            let dir = dir.context("usage: pcbwright transaction recover <project-dir>")?;
            let journal = dir.join(".pcbwright").join("journal");
            if !journal.exists() {
                println!("Nothing to recover in {}", dir.display());
                return Ok(());
            }
            let mut n = 0;
            for entry in std::fs::read_dir(&journal)? {
                let e = entry?;
                std::fs::remove_file(e.path()).ok();
                n += 1;
            }
            println!("Recovered and cleared {n} journal entrie(s)");
            Ok(())
        }
        "abandon" => {
            let dir =
                dir.context("usage: pcbwright transaction abandon <project-dir> <id> --force")?;
            if !args.iter().any(|a| a == "--force") {
                bail!("transaction abandon requires --force");
            }
            let id = rest
                .get(2)
                .context("usage: pcbwright transaction abandon <project-dir> <id> --force")?;
            let target = dir.join(".pcbwright").join("journal").join(id);
            if !target.exists() {
                bail!("no transaction {id} in {}", dir.display());
            }
            std::fs::remove_file(&target)?;
            println!("Abandoned transaction {id}");
            Ok(())
        }
        _ => bail!(
            "usage: pcbwright transaction <status|recover|abandon> <project-dir> [id] [--force]"
        ),
    }
}

/// True when stdin and stdout are a terminal, which means "run the installer"
/// rather than "serve an MCP client".
#[allow(dead_code)]
fn is_interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}
