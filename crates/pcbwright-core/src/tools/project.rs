//! Project lifecycle tools: create, open, inspect, save, rename, snapshot.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use super::{get_bool, get_str, req_str, Ctx};
use pcbwright_sexp::schematic::Schematic;
use pcbwright_sexp::{board, Sexp};

pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        "create_project" => create_project(args),
        "open_project" => open_project(args, ctx),
        "get_project_info" => get_project_info(args),
        "save_project" => save_project(args, ctx),
        "rename_project" => rename_project(args),
        "snapshot_project" => snapshot_project(args),
        _ => return None,
    })
}

fn create_project(args: &Value) -> Result<Value> {
    let name = req_str(args, "name")?;
    let path = PathBuf::from(req_str(args, "path")?);
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        bail!("project name may only contain letters, digits, '_', '-' and '.'");
    }
    std::fs::create_dir_all(&path).with_context(|| format!("cannot create {}", path.display()))?;

    let pro = path.join(format!("{name}.kicad_pro"));
    let sch = path.join(format!("{name}.kicad_sch"));
    let pcb = path.join(format!("{name}.kicad_pcb"));

    for f in [&pro, &sch, &pcb] {
        if f.exists() {
            bail!("refusing to overwrite existing file {}", f.display());
        }
    }

    let sheet_uuid = pcbwright_sexp::uuid::new_uuid();
    let project = json!({
        "board": {
            "design_settings": {
                "defaults": {},
                "rules": {
                    "min_clearance": 0.2,
                    "min_track_width": 0.2,
                    "min_via_diameter": 0.6,
                    "min_via_annular_width": 0.1,
                    "min_through_hole_diameter": 0.3
                }
            }
        },
        "meta": { "filename": format!("{name}.kicad_pro"), "version": 3 },
        "net_settings": { "classes": [], "meta": { "version": 4 } },
        "sheets": [[sheet_uuid, ""]],
        "libraries": { "pinned_footprint_libs": [], "pinned_symbol_libs": [] },
        "schematic": { "legacy_lib_dir": "", "legacy_lib_list": [] },
        "text_variables": {}
    });
    pcbwright_sexp::atomic_write(&pro, &(serde_json::to_string_pretty(&project)? + "\n"))?;

    Schematic::create(&sch, Some(&name))?;
    board::create(&pcb)?;

    Ok(json!({
        "status": "created",
        "name": name,
        "directory": path.display().to_string(),
        "project": pro.display().to_string(),
        "schematic": sch.display().to_string(),
        "pcb": pcb.display().to_string(),
    }))
}

/// Locate the `.kicad_pro` for a directory or file argument.
pub fn resolve_project(path: Option<&str>, ctx: &Ctx) -> Result<PathBuf> {
    let candidate = path
        .map(PathBuf::from)
        .or_else(|| ctx.config.project_dir.clone())
        .context("no project given and no project_dir configured")?;

    if candidate.is_file() {
        if candidate.extension().and_then(|e| e.to_str()) == Some("kicad_pro") {
            return Ok(candidate);
        }
        return Err(anyhow::anyhow!(
            "{} is not a .kicad_pro file",
            candidate.display()
        ));
    }

    let mut found: Vec<PathBuf> = std::fs::read_dir(&candidate)
        .with_context(|| format!("cannot read {}", candidate.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("kicad_pro"))
        .collect();
    found.sort();
    match found.len() {
        0 => Err(anyhow::anyhow!(
            "no .kicad_pro found in {}",
            candidate.display()
        )),
        1 => Ok(found.remove(0)),
        _ => Err(anyhow::anyhow!(
            "{} projects found in {}; name one explicitly",
            found.len(),
            candidate.display()
        )),
    }
}

fn open_project(args: &Value, ctx: &Ctx) -> Result<Value> {
    let pro = resolve_project(get_str(args, "path").as_deref(), ctx)?;
    let info = read_project(&pro)?;
    Ok(json!({ "status": "opened", "project": info }))
}

fn read_project(pro: &Path) -> Result<Value> {
    let text =
        std::fs::read_to_string(pro).with_context(|| format!("cannot read {}", pro.display()))?;
    let parsed: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", pro.display()))?;
    let stem = pro
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("project")
        .to_string();
    let dir = pro.parent().unwrap_or(Path::new("."));

    let sch = dir.join(format!("{stem}.kicad_sch"));
    let pcb = dir.join(format!("{stem}.kicad_pcb"));

    let mut sch_info = Value::Null;
    if sch.exists() {
        if let Ok(s) = Schematic::load(&sch) {
            sch_info = json!({
                "path": sch.display().to_string(),
                "version": s.doc.version(),
                "generator": s.doc.generator(),
                "components": s.components().len(),
                "wires": s.wires().len(),
                "labels": s.labels().len(),
            });
        }
    }
    let mut pcb_info = Value::Null;
    if pcb.exists() {
        if let Ok(b) = board::Board::load(&pcb) {
            pcb_info = json!({
                "path": pcb.display().to_string(),
                "version": b.doc.version(),
                "footprints": b.footprints().len(),
                "tracks": b.tracks().len(),
                "copper_layers": b.copper_layers().len(),
            });
        }
    }

    Ok(json!({
        "name": stem,
        "path": pro.display().to_string(),
        "directory": dir.display().to_string(),
        "schematic": sch_info,
        "pcb": pcb_info,
        "meta": parsed.get("meta").cloned().unwrap_or(Value::Null),
        "sheet_count": parsed.get("sheets").and_then(|s| s.as_array()).map(|a| a.len()).unwrap_or(0),
    }))
}

fn get_project_info(args: &Value) -> Result<Value> {
    let path = req_str(args, "path")?;
    let pro = PathBuf::from(&path);
    let pro = if pro.is_dir() {
        let ctx = Ctx::new(crate::config::Config::default());
        resolve_project(Some(&path), &ctx)?
    } else {
        pro
    };
    read_project(&pro)
}

fn save_project(args: &Value, ctx: &Ctx) -> Result<Value> {
    // The catalog declares no parameters: this saves the project the server is
    // configured for. Every editing tool already writes atomically, so this is a
    // verification pass rather than a flush.
    let explicit = get_str(args, "project").or_else(|| get_str(args, "path"));
    let Some(pro) = explicit
        .as_deref()
        .map(|p| resolve_project(Some(p), ctx))
        .transpose()?
        .or_else(|| resolve_project(None, ctx).ok())
    else {
        return Ok(json!({
            "status": "nothing_to_save",
            "reason": "no project is configured and none was given",
            "detail": "every editing tool writes its file atomically, so there is no buffered state; \
                       pass project_dir in the config to make this tool verify a specific project",
        }));
    };

    let info = read_project(&pro)?;
    Ok(json!({
        "status": "saved",
        "project": info,
        "note": "all edits are written atomically as they happen; this verified the project on disk",
    }))
}

fn rename_project(args: &Value) -> Result<Value> {
    let new_name = req_str(args, "new_name")?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let ctx = Ctx::new(crate::config::Config::default());
    let pro = resolve_project(get_str(args, "project").as_deref(), &ctx)?;

    let old_stem = pro
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    if old_stem == new_name {
        bail!("new_name is the same as the current name");
    }
    let dir = pro.parent().unwrap_or(Path::new(".")).to_path_buf();
    let rename_dir = get_bool(args, "rename_directory").unwrap_or(false);

    let pairs = [
        (
            format!("{old_stem}.kicad_pro"),
            format!("{new_name}.kicad_pro"),
        ),
        (
            format!("{old_stem}.kicad_sch"),
            format!("{new_name}.kicad_sch"),
        ),
        (
            format!("{old_stem}.kicad_pcb"),
            format!("{new_name}.kicad_pcb"),
        ),
    ];

    let mut planned = Vec::new();
    for (from, to) in &pairs {
        let f = dir.join(from);
        if f.exists() {
            planned.push(json!({
                "from": f.display().to_string(),
                "to": dir.join(to).display().to_string(),
            }));
        }
    }
    if planned.is_empty() {
        bail!("no project files found for {old_stem}");
    }
    if dry_run {
        return Ok(json!({ "status": "dry_run", "changes": planned }));
    }

    for (from, to) in &pairs {
        let f = dir.join(from);
        if f.exists() {
            let t = dir.join(to);
            if t.exists() {
                bail!("refusing to overwrite {}", t.display());
            }
            std::fs::rename(&f, &t)?;
        }
    }

    // Point the project file at its new name.
    let new_pro = dir.join(format!("{new_name}.kicad_pro"));
    if let Ok(text) = std::fs::read_to_string(&new_pro) {
        if let Ok(mut v) = serde_json::from_str::<Value>(&text) {
            if let Some(meta) = v.get_mut("meta") {
                meta["filename"] = json!(format!("{new_name}.kicad_pro"));
            }
            pcbwright_sexp::atomic_write(&new_pro, &(serde_json::to_string_pretty(&v)? + "\n"))?;
        }
    }

    let mut new_dir = dir.clone();
    if rename_dir {
        let target = dir.parent().unwrap_or(Path::new(".")).join(&new_name);
        if target != dir {
            if target.exists() {
                bail!("directory {} already exists", target.display());
            }
            std::fs::rename(&dir, &target)?;
            new_dir = target;
        }
    }

    Ok(json!({
        "status": "renamed",
        "from": old_stem,
        "to": new_name,
        "directory": new_dir.display().to_string(),
        "changes": planned,
    }))
}

fn snapshot_project(args: &Value) -> Result<Value> {
    let sch = PathBuf::from(req_str(args, "schematic")?);
    let pcb = get_str(args, "pcb").map(PathBuf::from);
    let out_dir = PathBuf::from(req_str(args, "output_dir")?);
    let label = get_str(args, "label").unwrap_or_else(|| "snapshot".to_string());

    if !sch.exists() {
        bail!("schematic {} does not exist", sch.display());
    }
    std::fs::create_dir_all(&out_dir)?;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let stem = sch.file_stem().and_then(|s| s.to_str()).unwrap_or("sheet");
    let safe_label: String = label
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();

    let mut written = Vec::new();
    let sch_dest = out_dir.join(format!("{stem}.{safe_label}.{stamp}.kicad_sch"));
    std::fs::copy(&sch, &sch_dest)?;
    written.push(sch_dest.display().to_string());

    if let Some(p) = pcb {
        if p.exists() {
            let dest = out_dir.join(format!(
                "{}.{}.{}.kicad_pcb",
                p.file_stem().and_then(|s| s.to_str()).unwrap_or("board"),
                safe_label,
                stamp
            ));
            std::fs::copy(&p, &dest)?;
            written.push(dest.display().to_string());
        }
    }

    Ok(json!({
        "status": "snapshot",
        "label": safe_label,
        "files": written,
    }))
}

/// Count top-level items of a given head, used by review tools.
pub fn count_nodes(root: &Sexp, head: &str) -> usize {
    root.children(head).count()
}
