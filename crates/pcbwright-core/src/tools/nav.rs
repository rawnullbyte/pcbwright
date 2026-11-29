//! Editor navigation, viewer launching and the remaining schematic exports.
//!
//! The editor-navigation tools observe a live KiCad editor. Without one they
//! report that clearly rather than inventing state.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

use super::{get_bool, get_f64, get_str, req_str, Ctx};
use pcbwright_sexp::schematic::Schematic;

pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        "get_editor_state" => editor_state(args, ctx),
        "get_editor_selection" => editor_selection(args),
        "mutate_editor_selection" => mutate_selection(args),
        "resolve_navigation_target" => resolve_navigation(args),
        "resolve_cross_probe_target" => cross_probe(args),
        "check_kicad_ui" => check_ui(args, ctx),
        "launch_kicad_ui" => launch_ui(args, ctx),
        "open_schematic_viewer" => open_viewer(args),
        "export_netlist_summary" => netlist_summary(args),
        "render_schematic_png" => render_png(args, ctx),
        "fix_connectivity" => fix_connectivity(args),
        _ => return None,
    })
}

fn no_editor(tool: &str) -> Value {
    json!({
        "status": "no_editor",
        "tool": tool,
        "reason": "this tool observes or mutates a live KiCad editor session over the IPC API",
        "detail": "open the project in KiCad 10 with Preferences > Plugins > 'Enable KiCad API' turned on, then retry",
        "note": "file-backed tools edit the project on disk and do not need an editor",
    })
}

fn editor_state(args: &Value, ctx: &Ctx) -> Result<Value> {
    let _ = args;
    let socket = ctx.config.ipc_socket_path.clone().or_else(|| {
        std::env::var("KICAD_API_SOCKET")
            .ok()
            .map(std::path::PathBuf::from)
    });

    let reachable = socket.as_ref().map(|p| p.exists()).unwrap_or(false);
    Ok(json!({
        "editor_reachable": reachable,
        "socket": socket.map(|p| p.display().to_string()),
        "kicad_cli": crate::cli::find_cli(ctx.config.kicad_cli.as_deref()).map(|p| p.display().to_string()),
        "note": if reachable {
            "an IPC socket exists; the full editor state requires the IPC client, which this build does not ship"
        } else {
            "no KiCad IPC socket found, so no editor session is available"
        },
    }))
}

fn editor_selection(args: &Value) -> Result<Value> {
    let tool = get_str(args, "editor").unwrap_or_else(|| "pcb".into());
    let _ = tool;
    Ok(no_editor("get_editor_selection"))
}

fn mutate_selection(args: &Value) -> Result<Value> {
    let _ = args;
    Ok(no_editor("mutate_editor_selection"))
}

fn resolve_navigation(args: &Value) -> Result<Value> {
    // Navigation can be resolved from the files alone when a document is given.
    let doc = req_str(args, "document_path")?;
    if !Path::new(&doc).is_file() {
        bail!("{} does not exist", doc);
    }

    if doc.ends_with(".kicad_sch") {
        let sch = Schematic::load(&doc)?;
        if let Some(reference) = get_str(args, "human_reference") {
            if let Some(c) = sch.component(&reference) {
                return Ok(json!({
                    "resolved": true,
                    "kind": "schematic_component",
                    "reference": c.reference,
                    "lib_id": c.lib_id,
                    "x": c.position.x,
                    "y": c.position.y,
                }));
            }
            bail!("no component {reference} in {doc}");
        }
        if let Some(uuid) = get_str(args, "object_kiid") {
            for c in sch.components() {
                if c.uuid == uuid {
                    return Ok(json!({
                        "resolved": true,
                        "kind": "schematic_component",
                        "reference": c.reference,
                        "x": c.position.x,
                        "y": c.position.y,
                    }));
                }
            }
            bail!("no item with uuid {uuid}");
        }
    }

    Ok(json!({
        "resolved": false,
        "document": doc,
        "note": "pass human_reference or object_kiid to resolve a target",
    }))
}

fn cross_probe(args: &Value) -> Result<Value> {
    let sch_path = req_str(args, "schematic_document_path")?;
    let pcb_path = req_str(args, "pcb_document_path")?;
    let source = get_str(args, "source_editor").unwrap_or_else(|| "schematic".into());

    if source == "schematic" {
        let sch = Schematic::load(&sch_path)?;
        let reference = sch
            .components()
            .into_iter()
            .find(|c| c.uuid == get_str(args, "source_object_kiid").unwrap_or_default())
            .map(|c| c.reference);
        let Some(reference) = reference else {
            bail!("no schematic item with that uuid");
        };
        let board = pcbwright_sexp::board::Board::load(&pcb_path)?;
        let fp = board
            .footprints()
            .into_iter()
            .find(|f| f.reference == reference)
            .with_context(|| format!("no footprint {reference} on the board"))?;
        return Ok(json!({
            "resolved": true,
            "reference": reference,
            "target": "pcb",
            "x": fp.position.x,
            "y": fp.position.y,
            "layer": fp.layer,
        }));
    }

    Ok(json!({
        "resolved": false,
        "note": "cross-probing from the PCB needs the live editor for the schematic target",
    }))
}

fn check_ui(args: &Value, ctx: &Ctx) -> Result<Value> {
    let _ = args;
    let cli = crate::cli::find_cli(ctx.config.kicad_cli.as_deref());
    Ok(json!({
        "kicad_cli": cli.map(|p| p.display().to_string()),
        "ui_available": false,
        "note": "KiCad UI automation needs a live editor session; kicad-cli covers the batch operations",
    }))
}

/// GUI processes are only started when the caller opts in.
///
/// `PCBWRIGHT_NO_GUI=1` suppresses every window, which is what test harnesses and
/// headless CI want. Without it, launching still requires `confirm: true` so a
/// stray tool call cannot pop a window on someone's desktop.
fn gui_allowed(args: &Value) -> bool {
    if std::env::var("PCBWRIGHT_NO_GUI")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        return false;
    }
    get_bool(args, "confirm").unwrap_or(false)
}

fn suppressed(tool: &str, target: &str) -> Value {
    json!({
        "status": "suppressed",
        "tool": tool,
        "target": target,
        "reason": if std::env::var("PCBWRIGHT_NO_GUI").is_ok() {
            "PCBWRIGHT_NO_GUI is set, so no window was opened"
        } else {
            "launching a GUI window requires confirm: true"
        },
        "detail": "pass confirm: true (and unset PCBWRIGHT_NO_GUI) to open it",
    })
}

/// Spawn a GUI detached from this process so the server never blocks on it and
/// its pipes are not inherited.
fn spawn_detached(bin: &Path, args: &[&str]) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn().map(|_| ())
}

fn launch_ui(args: &Value, ctx: &Ctx) -> Result<Value> {
    let project = get_str(args, "project").or_else(|| {
        ctx.config
            .project_dir
            .as_ref()
            .map(|p| p.display().to_string())
    });
    let Some(project) = project else {
        bail!("pass 'project' or configure project_dir");
    };

    if !gui_allowed(args) {
        return Ok(suppressed("launch_kicad_ui", &project));
    }

    // Prefer the configured KiCad binary, then the usual names on PATH.
    let candidates: Vec<String> = ctx
        .config
        .kicad_binary
        .clone()
        .into_iter()
        .chain(["kicad", "kicad-cli-ui"].iter().map(|s| s.to_string()))
        .collect();

    for bin in candidates {
        if spawn_detached(Path::new(&bin), &[&project]).is_ok() {
            return Ok(json!({
                "status": "launched",
                "binary": bin,
                "project": project,
                "wait_ready": get_bool(args, "wait_ready").unwrap_or(false),
            }));
        }
    }

    Ok(json!({
        "status": "not_launched",
        "project": project,
        "reason": "no KiCad GUI binary found on PATH; set kicad_binary in the config",
    }))
}

fn open_viewer(args: &Value) -> Result<Value> {
    let schematic = req_str(args, "schematic")?;
    if !Path::new(&schematic).is_file() {
        bail!("{} does not exist", schematic);
    }

    if !gui_allowed(args) {
        return Ok(suppressed("open_schematic_viewer", &schematic));
    }

    // The viewer ships alongside the server in the plugin package.
    let exe = std::env::current_exe()?;
    let candidates = [
        exe.with_file_name("schematic-viewer"),
        exe.with_file_name("schematic-viewer.exe"),
    ];
    for bin in candidates {
        if bin.is_file() {
            spawn_detached(&bin, &[&schematic])?;
            return Ok(json!({
                "status": "launched",
                "binary": bin.display().to_string(),
                "schematic": schematic,
            }));
        }
    }

    Ok(json!({
        "status": "not_launched",
        "schematic": schematic,
        "reason": "schematic-viewer was not found next to the server binary; install the KiCad plugin package to get it",
    }))
}

fn netlist_summary(args: &Value) -> Result<Value> {
    let sch = Schematic::load(req_str(args, "schematic")?)?;
    let netlist = sch.netlist();

    let nets: Vec<Value> = netlist
        .nets
        .iter()
        .map(|n| json!({
            "name": n.name,
            "pin_count": n.pins.len(),
            "pins": n.pins.iter().map(|p| format!("{}.{}", p.reference, p.number)).collect::<Vec<_>>(),
        }))
        .collect();

    Ok(json!({
        "schematic": sch.path().display().to_string(),
        "components": sch.components().len(),
        "nets": nets.len(),
        "single_pin_nets": netlist.single_pin_nets().len(),
        "netlist": nets,
    }))
}

fn render_png(args: &Value, ctx: &Ctx) -> Result<Value> {
    let schematic = req_str(args, "schematic")?;
    let output = get_str(args, "output").unwrap_or_else(|| schematic.replace(".kicad_sch", ".png"));

    // kicad-cli renders SVG; a PNG needs a rasteriser, which the plugin package
    // ships as `schematic-viewer`. Fall back to SVG and say so.
    let cli = crate::cli::Cli::new(ctx.config.kicad_cli.as_deref())?;
    let svg_dir = Path::new(&output)
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let svg_out = svg_dir.display().to_string();

    crate::cli::export_schematic_svg(
        &cli,
        &json!({ "schematic": schematic, "output": svg_out, "black_and_white": get_bool(args, "monochrome").unwrap_or(false) }),
    )?;

    Ok(json!({
        "status": "rendered_svg",
        "output": output,
        "svg_directory": svg_out,
        "width_px": get_f64(args, "width_px"),
        "note": "kicad-cli produces SVG; convert to PNG with schematic-viewer or any rasteriser",
    }))
}

fn fix_connectivity(args: &Value) -> Result<Value> {
    let mut sch = Schematic::load(req_str(args, "schematic")?)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let tolerance = get_f64(args, "snap_tolerance").unwrap_or(0.01);

    // Snap wire endpoints onto nearby pins so the nets actually join.
    let mut pins = Vec::new();
    for c in sch.components() {
        if let Ok(p) = sch.pin_positions(&c.reference) {
            pins.extend(p.into_iter().map(|x| x.position));
        }
    }

    let wires = sch.wires();
    let mut fixes = Vec::new();
    for w in &wires {
        for (which, end) in [("start", w.a), ("end", w.b)] {
            let nearest = pins
                .iter()
                .map(|p| (p.distance(end), *p))
                .filter(|(d, _)| *d < tolerance && *d > 1e-9)
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
            if let Some((d, target)) = nearest {
                fixes.push(json!({
                    "wire": w.uuid, "end": which,
                    "from": { "x": end.x, "y": end.y },
                    "to": { "x": target.x, "y": target.y },
                    "moved_by": d,
                }));
            }
        }
    }

    if !dry_run && !fixes.is_empty() {
        for f in &fixes {
            let uuid = f["wire"].as_str().unwrap_or("");
            let which = f["end"].as_str().unwrap_or("start");
            let x = f["to"]["x"].as_f64().unwrap_or(0.0);
            let y = f["to"]["y"].as_f64().unwrap_or(0.0);
            if let Some(items) = sch.doc.root.items_mut() {
                for item in items.iter_mut() {
                    if item.head() == Some("wire") && item.value_of("uuid") == Some(uuid) {
                        if let Some(pts) = item.child_mut("pts") {
                            if let Some(xys) = pts.items_mut() {
                                let idx = if which == "start" { 1 } else { 2 };
                                if let Some(xy) = xys.get_mut(idx) {
                                    if let Some(parts) = xy.items_mut() {
                                        if parts.len() > 2 {
                                            parts[1] = pcbwright_sexp::Sexp::atom(
                                                pcbwright_sexp::fmt_num(x),
                                            );
                                            parts[2] = pcbwright_sexp::Sexp::atom(
                                                pcbwright_sexp::fmt_num(y),
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        sch.save()?;
    }

    Ok(json!({
        "status": if dry_run { "dry_run" } else { "fixed" },
        "fixes": fixes.len(),
        "details": fixes,
    }))
}
