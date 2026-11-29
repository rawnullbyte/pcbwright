//! `kicad-cli` subprocess wrappers.
//!
//! Every export, DRC and ERC tool in the catalog is a thin, faithful wrapper
//! around the KiCad CLI. This module owns process invocation, output capture and
//! the mapping from tool arguments to CLI flags.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Resolve the `kicad-cli` binary: explicit config, then `KICAD_CLI`, then PATH.
pub fn find_cli(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(p) = std::env::var("KICAD_CLI") {
        let p = PathBuf::from(p);
        if p.is_file() {
            return Some(p);
        }
    }
    let path = std::env::var("PATH").unwrap_or_default();
    for dir in path.split(':') {
        for name in ["kicad-cli", "kicad-cli.exe"] {
            let candidate = Path::new(dir).join(name);
            if candidate.is_file() {
                return Some(candidate);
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
            return Some(PathBuf::from(p));
        }
    }
    None
}

pub struct Cli {
    bin: PathBuf,
}

pub struct RunResult {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

impl RunResult {
    pub fn ok(&self) -> bool {
        self.status == 0
    }

    pub fn combined(&self) -> String {
        let mut s = self.stdout.trim().to_string();
        let e = self.stderr.trim();
        if !e.is_empty() {
            if !s.is_empty() {
                s.push('\n');
            }
            s.push_str(e);
        }
        s
    }
}

impl Cli {
    pub fn new(configured: Option<&str>) -> Result<Cli> {
        let bin = find_cli(configured).context(
            "kicad-cli not found. Install KiCad 10, or set kicad_cli in the PCBwright config.",
        )?;
        Ok(Cli { bin })
    }

    pub fn version(&self) -> Result<String> {
        let out = self.run(&["--version".to_string()])?;
        Ok(out.combined())
    }

    pub fn run(&self, args: &[String]) -> Result<RunResult> {
        let output = Command::new(&self.bin)
            .args(args)
            .output()
            .with_context(|| format!("cannot execute {}", self.bin.display()))?;
        Ok(RunResult {
            status: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        })
    }

    /// Run and fail the tool call when the CLI reports an error.
    fn run_checked(&self, args: &[String]) -> Result<RunResult> {
        let r = self.run(args)?;
        if !r.ok() {
            let msg = r.combined();
            bail!("kicad-cli failed ({}): {}", r.status, msg.trim());
        }
        Ok(r)
    }
}

fn flag(args: &mut Vec<String>, name: &str, value: Option<&str>) {
    if let Some(v) = value {
        if !v.is_empty() {
            args.push(name.to_string());
            args.push(v.to_string());
        }
    }
}

fn switch(args: &mut Vec<String>, name: &str, on: bool) {
    if on {
        args.push(name.to_string());
    }
}

fn ensure_parent(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("cannot create {}", dir.display()))?;
        }
    }
    Ok(())
}

fn collect_dir(dir: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if dir.is_dir() {
        for e in std::fs::read_dir(dir)? {
            let p = e?.path();
            if p.is_file() {
                out.push(p.display().to_string());
            }
        }
    }
    out.sort();
    Ok(out)
}

fn require_board(args: &Value) -> Result<String> {
    let b = args
        .get("board")
        .and_then(|v| v.as_str())
        .context("missing required argument: board")?;
    if !b.ends_with(".kicad_pcb") {
        bail!("board must be a .kicad_pcb file, got {b}");
    }
    if !Path::new(b).is_file() {
        bail!("board {} does not exist", b);
    }
    Ok(b.to_string())
}

fn require_schematic(args: &Value) -> Result<String> {
    let s = args
        .get("schematic")
        .and_then(|v| v.as_str())
        .context("missing required argument: schematic")?;
    if !s.ends_with(".kicad_sch") {
        bail!("schematic must be a .kicad_sch file, got {s}");
    }
    if !Path::new(s).is_file() {
        bail!("schematic {} does not exist", s);
    }
    Ok(s.to_string())
}

/// Layer lists arrive as arrays (`["F.Cu","Edge.Cuts"]`) but kicad-cli wants a
/// comma-separated string. Accept either form.
fn opt_layers(args: &Value, key: &str) -> Option<String> {
    match args.get(key) {
        Some(Value::Array(items)) => {
            let names: Vec<String> = items
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect();
            if names.is_empty() {
                None
            } else {
                Some(names.join(","))
            }
        }
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn opt_str(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn opt_bool(args: &Value, key: &str) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
}

// ---------------------------------------------------------------------------
// PCB exports
// ---------------------------------------------------------------------------

pub fn export_gerber(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let out_dir = opt_str(args, "output_dir").unwrap_or_else(|| "gerbers".to_string());
    std::fs::create_dir_all(&out_dir)?;

    let mut a = vec!["pcb".into(), "export".into(), "gerbers".into()];
    flag(&mut a, "-o", Some(&out_dir));
    if let Some(l) = opt_layers(args, "layers") {
        flag(&mut a, "-l", Some(&l));
    }
    a.push(board.clone());

    let r = cli.run_checked(&a)?;
    let files = collect_dir(Path::new(&out_dir))?;

    // Drill files belong in the same package for fabrication.
    let mut drill_args = vec![
        "pcb".into(),
        "export".into(),
        "drill".into(),
        "-o".into(),
        out_dir.clone(),
    ];
    if opt_bool(args, "drill_file") || args.get("drill_file").is_none() {
        drill_args.push("--generate-map".into());
    }
    drill_args.push(board.clone());
    let drill = cli.run(&drill_args)?;

    Ok(json!({
        "status": "exported",
        "output_dir": out_dir,
        "files": files,
        "count": files.len(),
        "drill_generated": drill.ok(),
        "drill_message": drill.combined(),
        "cli_output": r.combined(),
    }))
}

pub fn export_position_file(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;

    let format = opt_str(args, "format").unwrap_or_else(|| "csv".into());
    let side = opt_str(args, "side").unwrap_or_else(|| "both".into());
    let units = opt_str(args, "units").unwrap_or_else(|| "mm".into());

    let mut a = vec!["pcb".into(), "export".into(), "pos".into()];
    flag(&mut a, "-o", Some(&output));
    flag(&mut a, "--format", Some(&format));
    flag(&mut a, "--side", Some(&side));
    flag(&mut a, "--units", Some(&units));
    a.push(board);

    let r = cli.run_checked(&a)?;
    Ok(json!({
        "status": "exported",
        "output": output,
        "format": format,
        "side": side,
        "units": units,
        "cli_output": r.combined(),
    }))
}

pub fn export_pdf(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;

    let mut a = vec!["pcb".into(), "export".into(), "pdf".into()];
    flag(&mut a, "-o", Some(&output));
    // KiCad requires at least one layer; default to the fab + silkscreen set.
    let layers = opt_layers(args, "layers")
        .unwrap_or_else(|| "F.Cu,B.Cu,F.SilkS,B.SilkS,F.Mask,B.Mask,Edge.Cuts".to_string());
    flag(&mut a, "-l", Some(&layers));
    switch(
        &mut a,
        "--black-and-white",
        opt_bool(args, "black_and_white"),
    );
    a.push(board);

    let r = cli.run_checked(&a)?;
    Ok(json!({ "status": "exported", "output": output, "cli_output": r.combined() }))
}

pub fn export_svg(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    let out_dir = Path::new(&output);
    std::fs::create_dir_all(out_dir)?;

    let mut a = vec!["pcb".into(), "export".into(), "svg".into()];
    flag(&mut a, "-o", Some(&output));
    let layers = opt_layers(args, "layers")
        .unwrap_or_else(|| "F.Cu,B.Cu,F.SilkS,B.SilkS,Edge.Cuts".to_string());
    flag(&mut a, "-l", Some(&layers));
    switch(
        &mut a,
        "--black-and-white",
        opt_bool(args, "black_and_white"),
    );
    // KiCad 9+ requires an explicit multi/single mode; multi emits one file per
    // layer, which is what a caller listing several layers expects.
    a.push("--mode-multi".into());
    a.push("--page-size-mode".into());
    a.push("2".into());
    a.push(board);

    let r = cli.run_checked(&a)?;
    let files = collect_dir(out_dir)?;
    Ok(json!({
        "status": "exported",
        "output_dir": output,
        "files": files,
        "cli_output": r.combined(),
    }))
}

pub fn export_3d(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;

    let format = opt_str(args, "format").unwrap_or_else(|| "step".into());
    let sub = match format.as_str() {
        "step" | "stp" => "step",
        "glb" => "glb",
        "brep" => "brep",
        "xao" => "xao",
        "ply" => "ply",
        "stl" => "stl",
        "u3d" => "u3d",
        "vrml" | "wrl" => "vrml",
        "stpz" => "stpz",
        other => bail!("unsupported 3D format '{other}'"),
    };

    let mut a = vec!["pcb".into(), "export".into(), sub.to_string()];
    flag(&mut a, "-o", Some(&output));
    if opt_bool(args, "include_unspecified") {
        switch(&mut a, "--include-unspecified", true);
    }
    a.push(board);

    let r = cli.run_checked(&a)?;
    Ok(json!({
        "status": "exported",
        "output": output,
        "format": format,
        "cli_output": r.combined(),
    }))
}

pub fn export_dxf(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let out_dir = opt_str(args, "output_dir").context("missing required argument: output_dir")?;
    std::fs::create_dir_all(&out_dir)?;
    let layers = opt_layers(args, "layers").context("missing required argument: layers")?;

    let mut a = vec!["pcb".into(), "export".into(), "dxf".into()];
    flag(&mut a, "-o", Some(&out_dir));
    flag(&mut a, "-l", Some(&layers));
    a.push(board);

    let r = cli.run_checked(&a)?;
    let files = collect_dir(Path::new(&out_dir))?;
    Ok(json!({
        "status": "exported",
        "output_dir": out_dir,
        "layers": layers,
        "files": files,
        "cli_output": r.combined(),
    }))
}

pub fn export_gencad(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;

    let mut a = vec!["pcb".into(), "export".into(), "gencad".into()];
    flag(&mut a, "-o", Some(&output));
    a.push(board);

    let r = cli.run_checked(&a)?;
    Ok(json!({ "status": "exported", "output": output, "cli_output": r.combined() }))
}

pub fn export_ipc2581(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;

    let mut a = vec!["pcb".into(), "export".into(), "ipc2581".into()];
    flag(&mut a, "-o", Some(&output));
    if let Some(u) = opt_str(args, "units") {
        flag(&mut a, "--units", Some(&u));
    }
    switch(&mut a, "--compress", opt_bool(args, "compress"));
    a.push(board);

    let r = cli.run_checked(&a)?;
    Ok(json!({ "status": "exported", "output": output, "cli_output": r.combined() }))
}

pub fn export_odb(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    // ODB++ output is an archive file (zip by default), not a directory.
    ensure_parent(Path::new(&output))?;
    if Path::new(&output).is_dir() {
        bail!(
            "output {} is a directory; ODB++ writes a single archive, so pass a file path",
            output
        );
    }

    let mut a = vec!["pcb".into(), "export".into(), "odb".into()];
    flag(&mut a, "-o", Some(&output));
    if let Some(u) = opt_str(args, "units") {
        flag(&mut a, "--units", Some(&u));
    }
    if let Some(c) = opt_str(args, "compression") {
        flag(&mut a, "--compression", Some(&c));
    }
    a.push(board);

    let r = cli.run_checked(&a)?;
    let size = std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0);
    Ok(json!({
        "status": "exported",
        "output": output,
        "bytes": size,
        "cli_output": r.combined(),
    }))
}

pub fn export_netlist(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;
    let format = opt_str(args, "format").unwrap_or_else(|| "kicadsexpr".into());

    let mut a = vec!["pcb".into(), "export".into(), "netlist".into()];
    flag(&mut a, "-o", Some(&output));
    flag(&mut a, "--format", Some(&format));
    a.push(board.clone());

    let r = cli.run(&a)?;
    if !r.ok() {
        // KiCad exposes netlist export from the schematic side, not the board.
        let sch = Path::new(&board).with_extension("kicad_sch");
        if sch.is_file() {
            let mut s = vec!["sch".into(), "export".into(), "netlist".into()];
            flag(&mut s, "-o", Some(&output));
            flag(&mut s, "--format", Some(&format));
            s.push(sch.display().to_string());
            let sr = cli.run_checked(&s)?;
            return Ok(json!({
                "status": "exported",
                "output": output,
                "format": format,
                "source": "schematic",
                "cli_output": sr.combined(),
            }));
        }
        bail!("kicad-cli netlist export failed: {}", r.combined());
    }
    Ok(
        json!({ "status": "exported", "output": output, "format": format, "cli_output": r.combined() }),
    )
}

pub fn export_specctra_dsn(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;

    let mut a = vec!["pcb".into(), "export".into(), "specctra".into()];
    flag(&mut a, "-o", Some(&output));
    a.push(board);

    let r = cli.run_checked(&a)?;
    Ok(json!({ "status": "exported", "output": output, "cli_output": r.combined() }))
}

pub fn export_bom(cli: &Cli, args: &Value) -> Result<Value> {
    let schematic = require_schematic(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;

    let mut a = vec!["sch".into(), "export".into(), "bom".into()];
    flag(&mut a, "-o", Some(&output));
    if let Some(f) = opt_str(args, "fields") {
        flag(&mut a, "--fields", Some(&f));
    }
    if let Some(l) = opt_str(args, "labels") {
        flag(&mut a, "--labels", Some(&l));
    }
    if let Some(g) = opt_str(args, "group_by") {
        flag(&mut a, "--group-by", Some(&g));
    }
    if opt_bool(args, "exclude_dnp") {
        switch(&mut a, "--exclude-dnp", true);
    }
    a.push(schematic);

    let r = cli.run_checked(&a)?;
    Ok(json!({
        "status": "exported",
        "output": output,
        "format": opt_str(args, "format").unwrap_or_else(|| "csv".into()),
        "cli_output": r.combined(),
    }))
}

// ---------------------------------------------------------------------------
// schematic exports
// ---------------------------------------------------------------------------

pub fn export_schematic_svg(cli: &Cli, args: &Value) -> Result<Value> {
    let schematic = require_schematic(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    let out_dir = Path::new(&output);
    std::fs::create_dir_all(out_dir)?;

    let mut a = vec!["sch".into(), "export".into(), "svg".into()];
    flag(&mut a, "-o", Some(&output));
    if let Some(l) = opt_layers(args, "layers") {
        flag(&mut a, "-l", Some(&l));
    }
    switch(
        &mut a,
        "--black-and-white",
        opt_bool(args, "black_and_white"),
    );
    a.push(schematic);

    let r = cli.run_checked(&a)?;
    let files = collect_dir(out_dir)?;
    Ok(json!({
        "status": "exported",
        "output_dir": output,
        "files": files,
        "cli_output": r.combined(),
    }))
}

pub fn export_schematic_pdf(cli: &Cli, args: &Value) -> Result<Value> {
    let schematic = require_schematic(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;

    let mut a = vec!["sch".into(), "export".into(), "pdf".into()];
    flag(&mut a, "-o", Some(&output));
    if let Some(l) = opt_layers(args, "layers") {
        flag(&mut a, "-l", Some(&l));
    }
    switch(
        &mut a,
        "--black-and-white",
        opt_bool(args, "black_and_white"),
    );
    a.push(schematic);

    let r = cli.run_checked(&a)?;
    Ok(json!({ "status": "exported", "output": output, "cli_output": r.combined() }))
}

pub fn generate_netlist(cli: &Cli, args: &Value) -> Result<Value> {
    let schematic = require_schematic(args)?;
    let output = opt_str(args, "output").context("missing required argument: output")?;
    ensure_parent(Path::new(&output))?;
    let format = opt_str(args, "format").unwrap_or_else(|| "kicadsexpr".into());

    let mut a = vec!["sch".into(), "export".into(), "netlist".into()];
    flag(&mut a, "-o", Some(&output));
    flag(&mut a, "--format", Some(&format));
    a.push(schematic);

    let r = cli.run_checked(&a)?;
    Ok(json!({
        "status": "exported",
        "output": output,
        "format": format,
        "cli_output": r.combined(),
    }))
}

// ---------------------------------------------------------------------------
// DRC / ERC
// ---------------------------------------------------------------------------

/// Parse the JSON report KiCad writes next to a DRC/ERC run.
fn read_report(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn run_drc(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    let output = opt_str(args, "output").unwrap_or_else(|| default_report_path(&board, "drc"));
    ensure_parent(Path::new(&output))?;

    let mut a = vec!["pcb".into(), "drc".into()];
    flag(&mut a, "-o", Some(&output));
    flag(&mut a, "--format", Some("json"));
    if let Some(s) = opt_str(args, "severity") {
        flag(&mut a, "--severity", Some(&s));
    }
    switch(&mut a, "--refill-zones", opt_bool(args, "refill_zones"));
    a.push(board.clone());

    let r = cli.run(&a)?;
    let report = read_report(Path::new(&output));

    let (violations, unconnected) = match &report {
        Some(v) => (
            v.get("violations")
                .and_then(|x| x.as_array())
                .cloned()
                .unwrap_or_default(),
            v.get("unconnected_items")
                .and_then(|x| x.as_array())
                .map(|a| a.len())
                .unwrap_or(0),
        ),
        None => (Vec::new(), 0),
    };

    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(violations.len() as u64) as usize;

    let shown: Vec<Value> = violations.iter().take(limit).cloned().collect();

    Ok(json!({
        "status": if r.ok() { "checked" } else { "check_failed" },
        "board": board,
        "report": output,
        "violation_count": violations.len(),
        "unconnected_items": unconnected,
        "violations": shown,
        "truncated": violations.len() > limit,
        "cli_output": r.combined(),
    }))
}

pub fn get_drc_violations(cli: &Cli, args: &Value) -> Result<Value> {
    let mut v = run_drc(cli, args)?;
    if let Some(obj) = v.as_object_mut() {
        // This tool returns the violations themselves, not a run summary.
        let violations = obj.remove("violations").unwrap_or(json!([]));
        let count = obj.get("violation_count").cloned().unwrap_or(json!(0));
        return Ok(json!({
            "count": count,
            "violations": violations,
            "report": obj.get("report").cloned(),
            "cli_output": obj.get("cli_output").cloned(),
        }));
    }
    Ok(v)
}

pub fn run_erc(cli: &Cli, args: &Value) -> Result<Value> {
    let schematic = require_schematic(args)?;
    let output = opt_str(args, "output").unwrap_or_else(|| default_report_path(&schematic, "erc"));
    ensure_parent(Path::new(&output))?;

    let mut a = vec!["sch".into(), "erc".into()];
    flag(&mut a, "-o", Some(&output));
    flag(&mut a, "--format", Some("json"));
    if let Some(s) = opt_str(args, "severity") {
        flag(&mut a, "--severity", Some(&s));
    }
    a.push(schematic.clone());

    let r = cli.run(&a)?;
    let report = read_report(Path::new(&output));
    let violations = report
        .as_ref()
        .and_then(|v| v.get("violations"))
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();

    Ok(json!({
        "status": if r.ok() { "checked" } else { "check_failed" },
        "schematic": schematic,
        "report": output,
        "violation_count": violations.len(),
        "violations": violations,
        "cli_output": r.combined(),
    }))
}

fn default_report_path(source: &str, kind: &str) -> String {
    let p = Path::new(source);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("report");
    let dir = p.parent().unwrap_or(Path::new("."));
    dir.join(format!("{stem}-{kind}.json"))
        .display()
        .to_string()
}

pub fn refill_zones(cli: &Cli, args: &Value) -> Result<Value> {
    let board = require_board(args)?;
    // kicad-cli refills zones as part of DRC; there is no standalone command.
    let report = default_report_path(&board, "refill");
    let mut a = vec!["pcb".into(), "drc".into()];
    flag(&mut a, "-o", Some(&report));
    flag(&mut a, "--format", Some("json"));
    switch(&mut a, "--refill-zones", true);
    a.push(board.clone());

    let r = cli.run(&a)?;
    Ok(json!({
        "status": if r.ok() { "refilled" } else { "failed" },
        "board": board,
        "note": "zone refill runs as part of the DRC pass; the board file itself is not rewritten by kicad-cli",
        "cli_output": r.combined(),
    }))
}
