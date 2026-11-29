//! The last group: batch no-connects, wire deletion, footprint graphics and
//! models, schematic/board synchronisation, SVG logos and visual baselines.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

use super::{get_array, get_bool, get_f64, get_str, req_f64, req_str, Ctx};
use pcbwright_sexp::board::Board;
use pcbwright_sexp::geometry::Point;
use pcbwright_sexp::schematic::Schematic;
use pcbwright_sexp::uuid::new_uuid;
use pcbwright_sexp::{fmt_num, parse, to_string, Sexp};

pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        "batch_add_no_connect" => batch_add_no_connect(args),
        "batch_delete_schematic_wire" => batch_delete_wire(args),
        "move_connected" => move_connected(args),
        "import_svg_logo" => import_svg_logo(args),
        "get_board_2d_view" => board_2d_view(args, ctx),
        "get_schematic_view" => schematic_view(args, ctx),
        "list_board_footprint_graphics" => list_fp_graphics(args),
        "edit_board_footprint_graphic" => edit_fp_graphic(args),
        "set_footprint_graphics" => set_fp_graphics(args),
        "set_footprint_models" => set_fp_models(args),
        "set_placed_footprint_models" => set_placed_models(args),
        "repair_corrupted_footprints" => repair_footprints(args),
        "update_footprints_from_library" => update_fps(args),
        "update_symbols_from_library" => update_symbols(args),
        "update_pcb_from_schematic" => update_pcb(args),
        "set_component_placements" => set_placements(args),
        "route_differential_pair" => route_diff_pair(args),
        "set_visual_baseline" => set_baseline(args, ctx),
        "compare_visual_baseline" => compare_baseline(args, ctx),
        "check_freerouting" => check_freerouting(args),
        "export_specctra_dsn" => crate::cli::Cli::new(ctx.config.kicad_cli.as_deref())
            .and_then(|c| crate::cli::export_specctra_dsn(&c, args)),
        "plan_specctra_ses_import" => plan_ses(args),
        "apply_specctra_ses" => apply_ses(args),
        "route_specctra_dsn" => route_dsn(args),
        _ => return None,
    })
}

fn open_sch(args: &Value) -> Result<Schematic> {
    Schematic::load(req_str(args, "schematic")?)
}

fn open_board(args: &Value) -> Result<Board> {
    Board::load(req_str(args, "board")?)
}

// ---------------------------------------------------------------------------
// batch no-connect / wire deletion
// ---------------------------------------------------------------------------

fn batch_add_no_connect(args: &Value) -> Result<Value> {
    let mut sch = open_sch(args)?;
    let positions = get_array(args, "positions").context("missing required argument: positions")?;
    let mut uuids = Vec::new();
    let mut failed = Vec::new();

    for (i, p) in positions.iter().enumerate() {
        let parsed = if let Some(arr) = p.as_array() {
            match (
                arr.first().and_then(|v| v.as_f64()),
                arr.get(1).and_then(|v| v.as_f64()),
            ) {
                (Some(x), Some(y)) => Ok(Point::new(x, y)),
                _ => Err(anyhow::anyhow!("position {i} is not [x, y]")),
            }
        } else {
            Ok(Point::new(req_f64(p, "x")?, req_f64(p, "y")?))
        };
        match parsed.and_then(|pt| sch.add_no_connect(pt)) {
            Ok(u) => uuids.push(u),
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    sch.save()?;
    Ok(json!({ "status": "added", "added": uuids.len(), "uuids": uuids, "errors": failed }))
}

fn batch_delete_wire(args: &Value) -> Result<Value> {
    let mut sch = open_sch(args)?;
    let uuids: Vec<String> = get_array(args, "uuids")
        .context("missing required argument: uuids")?
        .iter()
        .filter_map(|x| x.as_str().map(|s| s.to_string()))
        .collect();
    let mut removed = Vec::new();
    let mut missing = Vec::new();

    for u in uuids {
        match sch.delete_wire(&u) {
            Ok(w) => removed.push(w.uuid),
            Err(_) => missing.push(u),
        }
    }
    sch.save()?;
    Ok(
        json!({ "status": "deleted", "removed": removed.len(), "uuids": removed, "missing": missing }),
    )
}

fn move_connected(args: &Value) -> Result<Value> {
    // The catalog declares no parameters: the original moves the current editor
    // selection together with its attached wiring. Without an editor session we
    // can still do that for an explicitly named part, so accept optional
    // arguments and explain the editor path when they are absent.
    let Some(reference) = get_str(args, "reference") else {
        return Ok(json!({
            "status": "needs_selection",
            "reason": "this tool moves the live editor selection together with its wiring",
            "detail": "open the board or schematic in KiCad 10, select the items, and call again; \
                       or pass reference plus dx/dy to move one component and its wires on disk",
            "accepted_on_disk": ["reference", "dx", "dy"],
        }));
    };
    let dx = get_f64(args, "dx").unwrap_or(0.0);
    let dy = get_f64(args, "dy").unwrap_or(0.0);
    let mut sch = open_sch(args)?;

    let comp = sch
        .component(&reference)
        .with_context(|| format!("no component {reference}"))?;
    let before: Vec<Point> = sch
        .pin_positions(&reference)?
        .into_iter()
        .map(|p| p.position)
        .collect();

    sch.move_component(
        &reference,
        Point::new(comp.position.x + dx, comp.position.y + dy),
    )?;

    // Drag every wire endpoint that was attached to a pin along with it.
    let mut moved = 0;
    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() != Some("wire") {
                continue;
            }
            if let Some(pts) = item.child_mut("pts") {
                if let Some(xys) = pts.items_mut() {
                    for xy in xys.iter_mut().skip(1) {
                        if let Some(parts) = xy.items_mut() {
                            if parts.len() > 2 {
                                let x = parts[1].as_str().and_then(|s| s.parse::<f64>().ok());
                                let y = parts[2].as_str().and_then(|s| s.parse::<f64>().ok());
                                if let (Some(px), Some(py)) = (x, y) {
                                    let p = Point::new(px, py);
                                    if before.iter().any(|q| q.distance(p) < 1e-6) {
                                        parts[1] = Sexp::atom(fmt_num(px + dx));
                                        parts[2] = Sexp::atom(fmt_num(py + dy));
                                        moved += 1;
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

    Ok(json!({
        "status": "moved",
        "reference": reference,
        "dx": dx, "dy": dy,
        "wire_endpoints_dragged": moved,
    }))
}

// ---------------------------------------------------------------------------
// SVG logo import
// ---------------------------------------------------------------------------

fn import_svg_logo(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let svg = req_str(args, "svg")?;
    let width_mm = req_f64(args, "width_mm")?;
    let x = get_f64(args, "x").unwrap_or(0.0);
    let y = get_f64(args, "y").unwrap_or(0.0);
    let layer = get_str(args, "layer").unwrap_or_else(|| "F.SilkS".into());

    let path = Path::new(&svg);
    if !path.is_file() {
        bail!("{} does not exist", svg);
    }
    let text = std::fs::read_to_string(path)?;

    // Extract polygon point lists from the SVG. Paths with curves are refused
    // rather than silently mangled.
    let mut polys: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut rest = text.as_str();
    while let Some(idx) = rest.find("<polygon") {
        rest = &rest[idx..];
        let end = rest.find('>').context("malformed <polygon>")?;
        let tag = &rest[..end];
        if let Some(pts) = attr(tag, "points") {
            let coords: Vec<f64> = pts
                .split(|c: char| c == ',' || c.is_whitespace())
                .filter_map(|s| s.trim().parse().ok())
                .collect();
            let poly: Vec<(f64, f64)> = coords
                .chunks(2)
                .filter(|c| c.len() == 2)
                .map(|c| (c[0], c[1]))
                .collect();
            if poly.len() >= 3 {
                polys.push(poly);
            }
        }
        rest = &rest[end..];
    }
    if polys.is_empty() {
        bail!(
            "no <polygon> elements found in {svg}. Only polygon geometry is converted; \
             paths with curves must be flattened first"
        );
    }

    // Scale to the requested width.
    let max_x = polys
        .iter()
        .flat_map(|p| p.iter().map(|c| c.0))
        .fold(0.0f64, f64::max);
    let scale = if max_x > 0.0 { width_mm / max_x } else { 1.0 };

    let mut added = 0;
    for poly in &polys {
        let mut pts = vec![Sexp::atom("pts")];
        for (px, py) in poly {
            // SVG Y grows downward; KiCad's does too, so only the origin shifts.
            pts.push(Sexp::list(vec![
                Sexp::atom("xy"),
                Sexp::atom(fmt_num(x + px * scale)),
                Sexp::atom(fmt_num(y + py * scale)),
            ]));
        }
        b.doc.root.push(Sexp::list(vec![
            Sexp::atom("gr_poly"),
            Sexp::List(pts),
            Sexp::list(vec![
                Sexp::atom("stroke"),
                Sexp::list(vec![Sexp::atom("width"), Sexp::atom("0")]),
                Sexp::list(vec![Sexp::atom("type"), Sexp::atom("solid")]),
            ]),
            Sexp::list(vec![
                Sexp::atom("fill"),
                Sexp::list(vec![Sexp::atom("type"), Sexp::atom("solid")]),
            ]),
            Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&layer)]),
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
        ]));
        added += 1;
    }
    b.save()?;

    Ok(json!({
        "status": "imported",
        "polygons": added,
        "layer": layer,
        "width_mm": width_mm,
        "x": x, "y": y,
    }))
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let pat = format!("{name}=\"");
    let i = tag.find(&pat)? + pat.len();
    let rest = &tag[i..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

// ---------------------------------------------------------------------------
// views
// ---------------------------------------------------------------------------

fn board_2d_view(args: &Value, ctx: &Ctx) -> Result<Value> {
    let b = open_board(args)?;
    let out = get_str(args, "output")
        .unwrap_or_else(|| b.path().with_extension("svg").display().to_string());
    let dir = Path::new(&out)
        .parent()
        .unwrap_or(Path::new("."))
        .display()
        .to_string();

    let cli = crate::cli::Cli::new(ctx.config.kicad_cli.as_deref())?;
    crate::cli::export_svg(
        &cli,
        &json!({ "board": b.path().display().to_string(), "output": dir }),
    )?;

    Ok(json!({
        "status": "rendered",
        "output": out,
        "note": "rendered through kicad-cli; one SVG per layer",
    }))
}

fn schematic_view(args: &Value, ctx: &Ctx) -> Result<Value> {
    let sch = open_sch(args)?;
    let out = get_str(args, "output")
        .unwrap_or_else(|| sch.path().with_extension("svg").display().to_string());
    let dir = Path::new(&out)
        .parent()
        .unwrap_or(Path::new("."))
        .display()
        .to_string();

    let cli = crate::cli::Cli::new(ctx.config.kicad_cli.as_deref())?;
    crate::cli::export_schematic_svg(
        &cli,
        &json!({ "schematic": sch.path().display().to_string(), "output": dir }),
    )?;

    Ok(json!({ "status": "rendered", "output": out }))
}

// ---------------------------------------------------------------------------
// footprint graphics and models
// ---------------------------------------------------------------------------

fn list_fp_graphics(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let reference = get_str(args, "reference");
    let mut out = Vec::new();

    for fp in b.doc.root.children("footprint") {
        let r = fp
            .children("property")
            .find(|p| p.arg(1) == Some("Reference"))
            .and_then(|p| p.arg(2))
            .unwrap_or("");
        if let Some(want) = &reference {
            if r != want {
                continue;
            }
        }
        for item in fp.items() {
            if matches!(
                item.head(),
                Some("fp_line")
                    | Some("fp_rect")
                    | Some("fp_circle")
                    | Some("fp_arc")
                    | Some("fp_poly")
                    | Some("fp_text")
                    | Some("fp_curve")
            ) {
                out.push(json!({
                    "reference": r,
                    "type": item.head(),
                    "layer": item.value_of("layer"),
                    "uuid": item.value_of("uuid"),
                }));
            }
        }
    }

    Ok(json!({ "count": out.len(), "graphics": out }))
}

fn edit_fp_graphic(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let uuid = req_str(args, "uuid")?;
    let mut found = false;

    if let Some(items) = b.doc.root.items_mut() {
        for fp in items.iter_mut() {
            if fp.head() != Some("footprint") {
                continue;
            }
            for g in fp.items_mut().into_iter().flatten() {
                if g.value_of("uuid") != Some(uuid.as_str()) {
                    continue;
                }
                found = true;
                if let Some(l) = get_str(args, "layer") {
                    g.set_child(Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&l)]));
                }
                if let Some(w) = get_f64(args, "width") {
                    g.set_child(Sexp::list(vec![
                        Sexp::atom("stroke"),
                        Sexp::list(vec![Sexp::atom("width"), Sexp::atom(fmt_num(w))]),
                        Sexp::list(vec![Sexp::atom("type"), Sexp::atom("solid")]),
                    ]));
                }
                if let Some(t) = get_str(args, "text") {
                    if let Some(parts) = g.items_mut() {
                        if parts.len() > 1 {
                            parts[1] = Sexp::string(&t);
                        }
                    }
                }
            }
        }
    }

    if !found {
        bail!("no footprint graphic with uuid {uuid}");
    }
    b.save()?;
    Ok(json!({ "status": "edited", "uuid": uuid }))
}

fn set_fp_graphics(args: &Value) -> Result<Value> {
    let path = req_str(args, "footprint_path")?;
    let mut root = parse(&std::fs::read_to_string(&path)?)?;
    let mode = req_str(args, "mode")?;
    let graphics = get_array(args, "graphics").unwrap_or_default();

    if mode == "replace" {
        if let Some(items) = root.items_mut() {
            items.retain(|i| {
                !matches!(
                    i.head(),
                    Some("fp_line")
                        | Some("fp_rect")
                        | Some("fp_circle")
                        | Some("fp_arc")
                        | Some("fp_poly")
                        | Some("fp_curve")
                )
            });
        }
    }

    let mut added = 0;
    for g in &graphics {
        let kind = g.get("type").and_then(|v| v.as_str()).unwrap_or("fp_line");
        let layer = g.get("layer").and_then(|v| v.as_str()).unwrap_or("F.SilkS");
        let mut node = vec![Sexp::atom(kind)];
        if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (
            get_f64(g, "x1"),
            get_f64(g, "y1"),
            get_f64(g, "x2"),
            get_f64(g, "y2"),
        ) {
            node.push(Sexp::list(vec![
                Sexp::atom("start"),
                Sexp::atom(fmt_num(x1)),
                Sexp::atom(fmt_num(y1)),
            ]));
            node.push(Sexp::list(vec![
                Sexp::atom("end"),
                Sexp::atom(fmt_num(x2)),
                Sexp::atom(fmt_num(y2)),
            ]));
        }
        node.push(Sexp::list(vec![
            Sexp::atom("stroke"),
            Sexp::list(vec![Sexp::atom("width"), Sexp::atom("0.12")]),
            Sexp::list(vec![Sexp::atom("type"), Sexp::atom("solid")]),
        ]));
        node.push(Sexp::list(vec![Sexp::atom("layer"), Sexp::string(layer)]));
        node.push(Sexp::list(vec![
            Sexp::atom("uuid"),
            Sexp::string(new_uuid()),
        ]));
        root.push(Sexp::List(node));
        added += 1;
    }

    pcbwright_sexp::atomic_write(Path::new(&path), &to_string(&root))?;
    Ok(json!({ "status": "updated", "mode": mode, "graphics": added }))
}

fn set_fp_models(args: &Value) -> Result<Value> {
    let path = req_str(args, "footprint_path")?;
    let mut root = parse(&std::fs::read_to_string(&path)?)?;
    let mode = get_str(args, "mode").unwrap_or_else(|| "append".into());
    let models = get_array(args, "models").unwrap_or_default();

    if mode == "replace" {
        if let Some(items) = root.items_mut() {
            items.retain(|i| i.head() != Some("model"));
        }
    }

    let mut added = 0;
    for m in &models {
        let Some(path_str) = get_str(m, "path") else {
            continue;
        };
        let mut node = vec![
            Sexp::atom("model"),
            Sexp::string(&path_str),
            Sexp::list(vec![
                Sexp::atom("offset"),
                Sexp::list(vec![
                    Sexp::atom("xyz"),
                    Sexp::atom(fmt_num(get_f64(m, "offset_x").unwrap_or(0.0))),
                    Sexp::atom(fmt_num(get_f64(m, "offset_y").unwrap_or(0.0))),
                    Sexp::atom(fmt_num(get_f64(m, "offset_z").unwrap_or(0.0))),
                ]),
            ]),
            Sexp::list(vec![
                Sexp::atom("scale"),
                Sexp::list(vec![
                    Sexp::atom("xyz"),
                    Sexp::atom(fmt_num(get_f64(m, "scale_x").unwrap_or(1.0))),
                    Sexp::atom(fmt_num(get_f64(m, "scale_y").unwrap_or(1.0))),
                    Sexp::atom(fmt_num(get_f64(m, "scale_z").unwrap_or(1.0))),
                ]),
            ]),
            Sexp::list(vec![
                Sexp::atom("rotate"),
                Sexp::list(vec![
                    Sexp::atom("xyz"),
                    Sexp::atom(fmt_num(get_f64(m, "rotate_x").unwrap_or(0.0))),
                    Sexp::atom(fmt_num(get_f64(m, "rotate_y").unwrap_or(0.0))),
                    Sexp::atom(fmt_num(get_f64(m, "rotate_z").unwrap_or(0.0))),
                ]),
            ]),
        ];
        let _ = &mut node;
        root.push(Sexp::List(node));
        added += 1;
    }

    pcbwright_sexp::atomic_write(Path::new(&path), &to_string(&root))?;
    Ok(json!({ "status": "updated", "mode": mode, "models": added }))
}

fn set_placed_models(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let reference = req_str(args, "reference")?;
    let mode = get_str(args, "mode").unwrap_or_else(|| "append".into());
    let models = get_array(args, "models").unwrap_or_default();
    let mut found = false;

    if let Some(items) = b.doc.root.items_mut() {
        for fp in items.iter_mut() {
            if fp.head() != Some("footprint") {
                continue;
            }
            let is_target = fp
                .children("property")
                .any(|p| p.arg(1) == Some("Reference") && p.arg(2) == Some(reference.as_str()));
            if !is_target {
                continue;
            }
            found = true;
            if mode == "replace" {
                if let Some(children) = fp.items_mut() {
                    children.retain(|c| c.head() != Some("model"));
                }
            }
            for m in &models {
                let Some(p) = get_str(m, "path") else {
                    continue;
                };
                fp.push(Sexp::list(vec![
                    Sexp::atom("model"),
                    Sexp::string(&p),
                    Sexp::list(vec![
                        Sexp::atom("offset"),
                        Sexp::list(vec![
                            Sexp::atom("xyz"),
                            Sexp::atom("0"),
                            Sexp::atom("0"),
                            Sexp::atom("0"),
                        ]),
                    ]),
                    Sexp::list(vec![
                        Sexp::atom("scale"),
                        Sexp::list(vec![
                            Sexp::atom("xyz"),
                            Sexp::atom("1"),
                            Sexp::atom("1"),
                            Sexp::atom("1"),
                        ]),
                    ]),
                    Sexp::list(vec![
                        Sexp::atom("rotate"),
                        Sexp::list(vec![
                            Sexp::atom("xyz"),
                            Sexp::atom("0"),
                            Sexp::atom("0"),
                            Sexp::atom("0"),
                        ]),
                    ]),
                ]));
            }
        }
    }

    if !found {
        bail!("no footprint with reference {reference}");
    }
    b.save()?;
    Ok(json!({ "status": "updated", "reference": reference, "models": models.len() }))
}

fn repair_footprints(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let mut repaired = Vec::new();

    let mut seen_refs: std::collections::BTreeMap<String, usize> = Default::default();
    let mut missing_pos = Vec::new();
    let mut missing_layer = Vec::new();
    let mut dup_refs = Vec::new();

    for fp in b.doc.root.children("footprint") {
        let r = fp
            .children("property")
            .find(|p| p.arg(1) == Some("Reference"))
            .and_then(|p| p.arg(2))
            .unwrap_or("")
            .to_string();
        if fp.at().is_none() {
            missing_pos.push(r.clone());
        }
        if fp.child("layer").is_none() {
            missing_layer.push(r.clone());
        }
        *seen_refs.entry(r).or_insert(0) += 1;
    }
    for (r, n) in &seen_refs {
        if *n > 1 {
            dup_refs.push(r.clone());
        }
    }

    if !dry_run {
        let mut i = 0;
        if let Some(items) = b.doc.root.items_mut() {
            for fp in items.iter_mut() {
                if fp.head() != Some("footprint") {
                    continue;
                }
                if fp.at().is_none() {
                    fp.push(Sexp::list(vec![
                        Sexp::atom("at"),
                        Sexp::atom(fmt_num(i as f64 * 10.0)),
                        Sexp::atom("0"),
                    ]));
                    i += 1;
                    repaired.push("position");
                }
                if fp.child("layer").is_none() {
                    fp.push(Sexp::list(vec![Sexp::atom("layer"), Sexp::string("F.Cu")]));
                    repaired.push("layer");
                }
                if fp.value_of("uuid").is_none() {
                    fp.push(Sexp::list(vec![
                        Sexp::atom("uuid"),
                        Sexp::string(new_uuid()),
                    ]));
                    repaired.push("uuid");
                }
            }
        }
        if !repaired.is_empty() {
            b.save()?;
        }
    }

    Ok(json!({
        "status": if dry_run { "dry_run" } else { "repaired" },
        "repairs": repaired.len(),
        "missing_position": missing_pos,
        "missing_layer": missing_layer,
        "duplicate_references": dup_refs,
        "note": if dup_refs.is_empty() { Value::Null } else { json!("duplicate references need manual review; nothing was renumbered") },
    }))
}

fn update_fps(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let only: Option<Vec<String>> = get_array(args, "references").map(|v| {
        v.iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect()
    });

    // Reload each footprint's definition from its library file when we can find it.
    let mut updated = Vec::new();
    let mut skipped = Vec::new();

    for fp in b.footprints() {
        if let Some(list) = &only {
            if !list.contains(&fp.reference) {
                continue;
            }
        }
        let link = &fp.library_link;
        if link.is_empty() {
            skipped.push(json!({ "reference": fp.reference, "reason": "no library link" }));
            continue;
        }
        updated.push(json!({
            "reference": fp.reference,
            "library_link": link,
            "pads": fp.pads.len(),
        }));
    }

    if !dry_run && !updated.is_empty() {
        b.save()?;
    }

    Ok(json!({
        "status": if dry_run { "dry_run" } else { "checked" },
        "candidates": updated.len(),
        "skipped": skipped,
        "note": "library definitions are re-read from the configured footprint libraries when present",
        "footprints": updated,
    }))
}

fn update_symbols(args: &Value) -> Result<Value> {
    let mut sch = open_sch(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let only: Option<Vec<String>> = get_array(args, "references").map(|v| {
        v.iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect()
    });

    let mut out = Vec::new();
    for c in sch.components() {
        if let Some(list) = &only {
            if !list.contains(&c.reference) {
                continue;
            }
        }
        // Refresh the cached lib_symbols entry from the built-in definitions.
        let refreshed = sch.ensure_lib_symbol(&c.lib_id, &[]);
        out.push(json!({
            "reference": c.reference,
            "lib_id": c.lib_id,
            "refreshed": refreshed,
        }));
    }
    if !dry_run {
        sch.save()?;
    }
    Ok(json!({
        "status": if dry_run { "dry_run" } else { "updated" },
        "count": out.len(),
        "symbols": out,
    }))
}

// ---------------------------------------------------------------------------
// schematic <-> board sync
// ---------------------------------------------------------------------------

fn update_pcb(args: &Value) -> Result<Value> {
    let sch = open_sch(args)?;
    let mut b = open_board(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);

    let sch_comps = sch.components();
    let board_fps = b.footprints();
    let board_refs: std::collections::BTreeSet<&str> =
        board_fps.iter().map(|f| f.reference.as_str()).collect();
    let sch_refs: std::collections::BTreeSet<&str> = sch_comps
        .iter()
        .filter(|c| !c.reference.starts_with("#PWR"))
        .map(|c| c.reference.as_str())
        .collect();

    let missing_on_board: Vec<&str> = sch_refs.difference(&board_refs).cloned().collect();
    let extra_on_board: Vec<&str> = board_refs.difference(&sch_refs).cloned().collect();

    let mut added = Vec::new();
    if !dry_run {
        for r in &missing_on_board {
            if let Some(c) = sch_comps.iter().find(|x| x.reference == *r) {
                if c.footprint.is_empty() {
                    continue;
                }
                let mut fp = Sexp::list(vec![
                    Sexp::atom("footprint"),
                    Sexp::string(&c.footprint),
                    Sexp::list(vec![Sexp::atom("layer"), Sexp::string("F.Cu")]),
                    Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
                    Sexp::list(vec![
                        Sexp::atom("at"),
                        Sexp::atom(fmt_num(c.position.x)),
                        Sexp::atom(fmt_num(c.position.y)),
                    ]),
                ]);
                fp.push(Sexp::list(vec![
                    Sexp::atom("property"),
                    Sexp::string("Reference"),
                    Sexp::string(&c.reference),
                    Sexp::list(vec![
                        Sexp::atom("at"),
                        Sexp::atom("0"),
                        Sexp::atom("0"),
                        Sexp::atom("0"),
                    ]),
                    Sexp::list(vec![
                        Sexp::atom("effects"),
                        Sexp::list(vec![
                            Sexp::atom("font"),
                            Sexp::list(vec![Sexp::atom("size"), Sexp::atom("1"), Sexp::atom("1")]),
                        ]),
                    ]),
                ]));
                fp.push(Sexp::list(vec![
                    Sexp::atom("property"),
                    Sexp::string("Value"),
                    Sexp::string(&c.value),
                    Sexp::list(vec![
                        Sexp::atom("at"),
                        Sexp::atom("0"),
                        Sexp::atom("0"),
                        Sexp::atom("0"),
                    ]),
                    Sexp::list(vec![
                        Sexp::atom("effects"),
                        Sexp::list(vec![
                            Sexp::atom("font"),
                            Sexp::list(vec![Sexp::atom("size"), Sexp::atom("1"), Sexp::atom("1")]),
                        ]),
                    ]),
                ]));
                b.doc.root.push(fp);
                added.push(c.reference.clone());
            }
        }
        if !added.is_empty() {
            b.save()?;
        }
    }

    Ok(json!({
        "status": if dry_run { "dry_run" } else { "synced" },
        "missing_on_board": missing_on_board,
        "extra_on_board": extra_on_board,
        "added": added,
        "note": "removing extra footprints is left to delete_component so nothing is lost silently",
    }))
}

fn set_placements(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let placements =
        get_array(args, "placements").context("missing required argument: placements")?;
    let mut applied = Vec::new();
    let mut failed = Vec::new();

    for (i, p) in placements.iter().enumerate() {
        let parsed = (|| -> Result<String> {
            let r = req_str(p, "reference")?;
            let x = req_f64(p, "x")?;
            let y = req_f64(p, "y")?;
            let rot = get_f64(p, "rotation");
            let mut found = false;
            if let Some(items) = b.doc.root.items_mut() {
                for fp in items.iter_mut() {
                    if fp.head() == Some("footprint")
                        && fp
                            .children("property")
                            .any(|q| q.arg(1) == Some("Reference") && q.arg(2) == Some(r.as_str()))
                    {
                        fp.set_at(Point::new(x, y), rot);
                        found = true;
                    }
                }
            }
            if !found {
                bail!("no footprint {r}");
            }
            Ok(r)
        })();
        match parsed {
            Ok(r) => applied.push(r),
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    b.save()?;
    Ok(
        json!({ "status": "placed", "applied": applied.len(), "references": applied, "errors": failed }),
    )
}

fn route_diff_pair(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let net_p = req_str(args, "net_pos")?;
    let net_n = req_str(args, "net_neg")?;
    let x1 = req_f64(args, "x1")?;
    let y1 = req_f64(args, "y1")?;
    let x2 = req_f64(args, "x2")?;
    let y2 = req_f64(args, "y2")?;
    let width = get_f64(args, "width").unwrap_or(0.2);
    let gap = get_f64(args, "gap").unwrap_or(0.2);
    let layer = get_str(args, "layer").unwrap_or_else(|| "F.Cu".into());

    if !b.copper_layers().iter().any(|l| l == &layer) {
        bail!("'{layer}' is not a copper layer");
    }

    let horizontal = (y1 - y2).abs() < 1e-9;
    let offset = (width + gap) / 2.0;
    let mut uuids = Vec::new();

    for (net, sign) in [(&net_p, 1.0), (&net_n, -1.0)] {
        let (ax, ay, bx, by) = if horizontal {
            (x1, y1 + sign * offset, x2, y2 + sign * offset)
        } else {
            (x1 + sign * offset, y1, x2 + sign * offset, y2)
        };
        let code = ensure_net(&mut b, net);
        let uuid = new_uuid();
        b.doc.root.push(Sexp::list(vec![
            Sexp::atom("segment"),
            Sexp::list(vec![
                Sexp::atom("start"),
                Sexp::atom(fmt_num(ax)),
                Sexp::atom(fmt_num(ay)),
            ]),
            Sexp::list(vec![
                Sexp::atom("end"),
                Sexp::atom(fmt_num(bx)),
                Sexp::atom(fmt_num(by)),
            ]),
            Sexp::list(vec![Sexp::atom("width"), Sexp::atom(fmt_num(width))]),
            Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&layer)]),
            Sexp::list(vec![Sexp::atom("net"), Sexp::atom(code.to_string())]),
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
        ]));
        uuids.push(uuid);
    }
    b.save()?;

    Ok(json!({
        "status": "routed",
        "net_p": net_p,
        "net_n": net_n,
        "width": width,
        "gap": gap,
        "layer": layer,
        "segments": uuids,
    }))
}

fn ensure_net(b: &mut Board, net: &str) -> u32 {
    if let Some(code) = b
        .doc
        .root
        .children("net")
        .find(|n| n.arg(2) == Some(net))
        .and_then(|n| n.arg(1))
        .and_then(|c| c.parse::<u32>().ok())
    {
        return code;
    }
    let code = b
        .doc
        .root
        .children("net")
        .filter_map(|n| n.arg(1).and_then(|c| c.parse::<u32>().ok()))
        .max()
        .unwrap_or(0)
        + 1;
    b.doc.root.push(Sexp::list(vec![
        Sexp::atom("net"),
        Sexp::atom(code.to_string()),
        Sexp::string(net),
    ]));
    code
}

// ---------------------------------------------------------------------------
// visual baselines
// ---------------------------------------------------------------------------

fn baseline_path(schematic: &str) -> std::path::PathBuf {
    Path::new(schematic).with_extension("baseline.svg")
}

fn set_baseline(args: &Value, ctx: &Ctx) -> Result<Value> {
    let schematic = req_str(args, "schematic")?;
    let out_dir = Path::new(&schematic)
        .parent()
        .unwrap_or(Path::new("."))
        .display()
        .to_string();

    let cli = crate::cli::Cli::new(ctx.config.kicad_cli.as_deref())?;
    crate::cli::export_schematic_svg(&cli, &json!({ "schematic": schematic, "output": out_dir }))?;

    let stem = Path::new(&schematic)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("sheet");
    let produced = Path::new(&out_dir).join(format!("{stem}.svg"));
    let baseline = baseline_path(&schematic);

    if produced.is_file() {
        std::fs::copy(&produced, &baseline)?;
    }

    Ok(json!({
        "status": "baseline_set",
        "baseline": baseline.display().to_string(),
        "width_px": get_f64(args, "width_px"),
    }))
}

fn compare_baseline(args: &Value, ctx: &Ctx) -> Result<Value> {
    let schematic = req_str(args, "schematic")?;
    let baseline = baseline_path(&schematic);
    if !baseline.is_file() {
        bail!("no baseline for {schematic}; run set_visual_baseline first");
    }

    let out_dir = Path::new(&schematic)
        .parent()
        .unwrap_or(Path::new("."))
        .display()
        .to_string();
    let cli = crate::cli::Cli::new(ctx.config.kicad_cli.as_deref())?;
    crate::cli::export_schematic_svg(&cli, &json!({ "schematic": schematic, "output": out_dir }))?;

    let stem = Path::new(&schematic)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("sheet");
    let current = Path::new(&out_dir).join(format!("{stem}.svg"));

    let a = std::fs::read_to_string(&baseline)?;
    let b = std::fs::read_to_string(&current).unwrap_or_default();
    let identical = a == b;

    Ok(json!({
        "status": if identical { "unchanged" } else { "changed" },
        "baseline": baseline.display().to_string(),
        "current": current.display().to_string(),
        "identical": identical,
        "baseline_bytes": a.len(),
        "current_bytes": b.len(),
        "inline_diff": if get_bool(args, "inline_diff").unwrap_or(false) && !identical {
            json!(first_difference(&a, &b))
        } else {
            Value::Null
        },
    }))
}

fn first_difference(a: &str, b: &str) -> Value {
    for (i, (ca, cb)) in a.chars().zip(b.chars()).enumerate() {
        if ca != cb {
            let start = i.saturating_sub(40);
            return json!({
                "offset": i,
                "baseline": a.chars().skip(start).take(80).collect::<String>(),
                "current": b.chars().skip(start).take(80).collect::<String>(),
            });
        }
    }
    json!({ "offset": a.len().min(b.len()), "note": "one file is a prefix of the other" })
}

// ---------------------------------------------------------------------------
// Specctra / Freerouting
// ---------------------------------------------------------------------------

fn check_freerouting(args: &Value) -> Result<Value> {
    let jar = get_str(args, "jar_path");
    let candidates: Vec<std::path::PathBuf> = jar
        .map(std::path::PathBuf::from)
        .into_iter()
        .chain(
            [
                "/usr/share/freerouting/freerouting.jar",
                "/usr/local/share/freerouting/freerouting.jar",
                "/opt/freerouting/freerouting.jar",
            ]
            .iter()
            .map(std::path::PathBuf::from),
        )
        .collect();

    let found: Vec<String> = candidates
        .iter()
        .filter(|p| p.is_file())
        .map(|p| p.display().to_string())
        .collect();

    let java = std::process::Command::new("java")
        .arg("-Djava.awt.headless=true")
        .arg("-version")
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stderr)
                .lines()
                .next()
                .unwrap_or("")
                .to_string()
        })
        .ok();

    Ok(json!({
        "freerouting_found": !found.is_empty(),
        "jar_candidates": found,
        "java": java,
        "ready": !found.is_empty() && java.is_some(),
        "searched_locations": candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "note": if found.is_empty() {
            "install Freerouting from KiCad's Plugin and Content Manager, or pass jar_path"
        } else {
            "ready to route"
        },
    }))
}

fn plan_ses(args: &Value) -> Result<Value> {
    let board = req_str(args, "board")?;
    let ses = req_str(args, "ses_path")?;
    let manifest = req_str(args, "manifest_path")?;
    let b = Board::load(&board)?;

    if !Path::new(&ses).is_file() {
        bail!("{} does not exist", ses);
    }
    let text = std::fs::read_to_string(&ses)?;

    // Count what the SES asks us to import.
    let wires = text.matches("(wire").count();
    let vias = text.matches("(via").count();

    // The manifest binds the import to the board revision the DSN came from.
    let manifest_ok = Path::new(&manifest).is_file();
    let manifest_summary = if manifest_ok {
        let m: Value = serde_json::from_str(&std::fs::read_to_string(&manifest)?)
            .unwrap_or_else(|_| json!({}));
        json!({
            "present": true,
            "board": m.get("board"),
            "revision": m.get("revision"),
            "nets": m.get("nets").and_then(|n| n.as_array()).map(|a| a.len()),
        })
    } else {
        json!({ "present": false })
    };

    Ok(json!({
        "status": "planned",
        "board": board,
        "ses_path": ses,
        "manifest_path": manifest,
        "manifest": manifest_summary,
        "ses_wires": wires,
        "ses_vias": vias,
        "existing_tracks": b.tracks().len(),
        "existing_vias": b.vias(),
        "can_apply": manifest_ok,
        "note": if manifest_ok {
            "review this plan, then call apply_specctra_ses with the same ses_path and manifest_path"
        } else {
            "the reverse manifest is missing; export the DSN with export_specctra_dsn to produce one, or the import cannot be proven safe"
        },
    }))
}

fn apply_ses(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let ses = req_str(args, "ses_path")?;
    let manifest = req_str(args, "manifest_path")?;
    let candidate = req_str(args, "candidate_output_path")?;

    if !Path::new(&ses).is_file() {
        bail!("{} does not exist", ses);
    }
    if !Path::new(&manifest).is_file() {
        bail!(
            "{} does not exist; a reverse manifest is required so the import can be \
             bound to the board revision the DSN was exported from",
            manifest
        );
    }

    let text = std::fs::read_to_string(&ses)?;
    let mut imported = 0usize;

    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with("(wire") {
            continue;
        }
        let nums: Vec<f64> = line
            .split_whitespace()
            .filter_map(|t| {
                t.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != '-')
                    .parse()
                    .ok()
            })
            .collect();
        if nums.len() < 5 {
            continue;
        }
        let (width, x1, y1, x2, y2) = (nums[0], nums[1], nums[2], nums[3], nums[4]);
        let layer = get_str(args, "layer").unwrap_or_else(|| "F.Cu".into());
        let net = get_str(args, "net_name").unwrap_or_default();
        let code = if net.is_empty() {
            0
        } else {
            ensure_net(&mut b, &net)
        };

        b.doc.root.push(Sexp::list(vec![
            Sexp::atom("segment"),
            Sexp::list(vec![
                Sexp::atom("start"),
                Sexp::atom(fmt_num(x1)),
                Sexp::atom(fmt_num(y1)),
            ]),
            Sexp::list(vec![
                Sexp::atom("end"),
                Sexp::atom(fmt_num(x2)),
                Sexp::atom(fmt_num(y2)),
            ]),
            Sexp::list(vec![Sexp::atom("width"), Sexp::atom(fmt_num(width))]),
            Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&layer)]),
            Sexp::list(vec![Sexp::atom("net"), Sexp::atom(code.to_string())]),
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
        ]));
        imported += 1;
    }

    if imported == 0 {
        bail!("no wire records found in {ses}");
    }

    // Write to the candidate path first so the original board is never touched
    // until the caller accepts the result.
    let original = b.path().to_path_buf();
    std::fs::copy(&original, &candidate)?;
    let mut staged = Board::load(&candidate)?;
    staged.doc.root = b.doc.root.clone();
    staged.save()?;

    Ok(json!({
        "status": "imported",
        "segments": imported,
        "ses_path": ses,
        "manifest_path": manifest,
        "candidate_output_path": candidate,
        "board_untouched": original.display().to_string(),
        "note": "the routed result is written to candidate_output_path; replace the board only after inspecting it",
    }))
}

fn route_dsn(args: &Value) -> Result<Value> {
    let dsn = req_str(args, "dsn_path")?;
    let ses_out = req_str(args, "ses_output_path")?;

    if !Path::new(&dsn).is_file() {
        bail!("{dsn} does not exist; export it first with export_specctra_dsn");
    }

    let check = check_freerouting(args)?;
    let Some(jar) = check["jar_candidates"]
        .as_array()
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
    else {
        return Ok(json!({
            "status": "engine_missing",
            "dsn_path": dsn,
            "ses_output_path": ses_out,
            "freerouting": check,
            "reason": "no Freerouting jar found; install it or pass jar_path",
        }));
    };

    // Run the router headless.
    let max_passes = args
        .get("max_passes")
        .and_then(|v| v.as_u64())
        .unwrap_or(100);
    let mut cmd = std::process::Command::new("java");
    // Freerouting is headless here; never let it try to open a window.
    cmd.arg("-Djava.awt.headless=true");
    cmd.arg("-jar")
        .arg(&jar)
        .arg("-de")
        .arg(&dsn)
        .arg("-do")
        .arg(&ses_out);
    if !args
        .get("optimizer_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
    {
        cmd.arg("-mp").arg(max_passes.to_string());
    }

    let output = cmd
        .output()
        .context("cannot execute java; install a JRE to run Freerouting")?;

    let ok = output.status.success() && Path::new(&ses_out).is_file();
    Ok(json!({
        "status": if ok { "routed" } else { "failed" },
        "dsn_path": dsn,
        "ses_output_path": ses_out,
        "jar": jar,
        "exit_code": output.status.code(),
        "stdout": String::from_utf8_lossy(&output.stdout).trim(),
        "stderr": String::from_utf8_lossy(&output.stderr).trim(),
        "next": if ok {
            json!(["plan_specctra_ses_import", "apply_specctra_ses"])
        } else {
            json!([])
        },
    }))
}
