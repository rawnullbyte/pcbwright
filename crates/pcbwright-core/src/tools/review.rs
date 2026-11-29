//! Placement scoring, design review, manufacturing checks and board verification.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;

use super::{get_array, get_bool, get_f64, get_str, req_f64, req_str, Ctx};
use pcbwright_sexp::board::{Board, Footprint};
use pcbwright_sexp::geometry::Point;
use pcbwright_sexp::schematic::Schematic;

pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        // placement
        "score_placement" => score_placement(args),
        "auto_place_from_schematic" => auto_place(args),
        "place_decoupling_caps" => place_decoupling(args),
        "refine_placement_force_directed" => refine_placement(args),
        "plan_bga_fanout" => plan_fanout(args),
        // design_review
        "audit_connections" => audit_connections(args),
        "audit_decoupling" => audit_decoupling(args),
        "audit_power_rails" => audit_power_rails(args),
        "audit_manufacturing" => audit_manufacturing(args),
        "check_bom_health" => check_bom_health(args),
        "run_design_review" => run_review(args),
        // manufacturing
        "validate_for_manufacturing" => validate_manufacturing(args),
        "estimate_cost" => estimate_cost(args),
        "export_manufacturing_package" => export_package(args, ctx),
        // verification
        "get_design_rules" => get_design_rules(args),
        "set_design_rules" => set_design_rules(args),
        "set_layer_constraints" => set_layer_constraints(args),
        "get_predefined_sizes" => get_predefined(args),
        "set_predefined_sizes" => set_predefined(args),
        "check_clearance" => check_clearance(args),
        "copy_routing_pattern" => copy_routing(args),
        _ => return None,
    })
}

fn open_board(args: &Value) -> Result<Board> {
    let p = req_str(args, "board")?;
    Board::load(&p)
}

fn open_sch(args: &Value) -> Result<Schematic> {
    let p = req_str(args, "schematic")?;
    Schematic::load(&p)
}

// ---------------------------------------------------------------------------
// placement
// ---------------------------------------------------------------------------

/// Score a placement out of 100 with named deductions.
fn score_placement(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let fps = b.footprints();
    let bounds = b.outline_bounds();

    if fps.is_empty() {
        bail!("board has no footprints to score");
    }

    let mut score = 100.0f64;
    let mut deductions: Vec<Value> = Vec::new();
    let mut deduct = |score: &mut f64, points: f64, reason: &str, detail: Value| {
        *score -= points;
        deductions.push(json!({ "points": points, "reason": reason, "detail": detail }));
    };

    // 1. Parts outside the board outline.
    if !bounds.is_empty() {
        let outside: Vec<&Footprint> = fps
            .iter()
            .filter(|f| {
                f.position.x < bounds.min.x
                    || f.position.x > bounds.max.x
                    || f.position.y < bounds.min.y
                    || f.position.y > bounds.max.y
            })
            .collect();
        if !outside.is_empty() {
            let pts = (outside.len() as f64 * 8.0).min(40.0);
            deduct(
                &mut score,
                pts,
                "footprints outside the board outline",
                json!(outside
                    .iter()
                    .map(|f| f.reference.clone())
                    .collect::<Vec<_>>()),
            );
        }
    }

    // 2. Footprints stacked on top of each other.
    let mut overlaps = Vec::new();
    for i in 0..fps.len() {
        for j in (i + 1)..fps.len() {
            if fps[i].position.distance(fps[j].position) < 0.5 {
                overlaps.push(json!([fps[i].reference, fps[j].reference]));
            }
        }
    }
    if !overlaps.is_empty() {
        let pts = (overlaps.len() as f64 * 6.0).min(30.0);
        deduct(&mut score, pts, "footprints overlapping", json!(overlaps));
    }

    // 3. Unrouted nets: nets present on pads with no track.
    let routed_nets: std::collections::BTreeSet<String> =
        b.tracks().iter().filter_map(|t| t.net.clone()).collect();
    let mut unrouted: BTreeMap<String, usize> = BTreeMap::new();
    for f in &fps {
        for p in &f.pads {
            if let Some(n) = &p.net {
                if !n.is_empty() && !routed_nets.contains(n) {
                    *unrouted.entry(n.clone()).or_insert(0) += 1;
                }
            }
        }
    }
    if !unrouted.is_empty() {
        let pts = (unrouted.len() as f64 * 2.0).min(20.0);
        deduct(
            &mut score,
            pts,
            "nets with pads but no routing",
            json!(unrouted.keys().cloned().collect::<Vec<_>>()),
        );
    }

    // 4. Spread: a board with everything crammed into one corner.
    let centroid = {
        let n = fps.len() as f64;
        Point::new(
            fps.iter().map(|f| f.position.x).sum::<f64>() / n,
            fps.iter().map(|f| f.position.y).sum::<f64>() / n,
        )
    };
    if !bounds.is_empty() {
        let center = bounds.min.midpoint(bounds.max);
        let off = centroid.distance(center) / (bounds.width().max(bounds.height()) / 2.0).max(1.0);
        if off > 0.5 {
            deduct(
                &mut score,
                5.0,
                "placement centroid far from the board centre",
                json!({ "offset_ratio": off }),
            );
        }
    }

    let score = score.max(0.0);
    Ok(json!({
        "score": (score * 10.0).round() / 10.0,
        "footprints": fps.len(),
        "deductions": deductions,
        "verdict": if score >= 90.0 { "good" } else if score >= 70.0 { "acceptable" } else { "needs work" },
    }))
}

/// Place footprints in board order along a grid, honouring an optional lock list.
fn auto_place(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let margin = get_f64(args, "margin_mm").unwrap_or(5.0);
    let locked: Vec<String> = get_array(args, "locked")
        .map(|v| {
            v.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let bounds = b.outline_bounds();
    if bounds.is_empty() {
        bail!("board has no outline; add one with set_board_size first");
    }

    let refs: Vec<String> = b
        .footprints()
        .iter()
        .filter(|f| !locked.contains(&f.reference))
        .map(|f| f.reference.clone())
        .collect();

    // Simple deterministic grid: rows filled left to right.
    let step = 5.0;
    let cols = (((bounds.width() - 2.0 * margin) / step).floor() as usize).max(1);
    let mut plan = Vec::new();
    for (i, r) in refs.iter().enumerate() {
        let cx = i % cols;
        let cy = i / cols;
        let to = Point::new(
            bounds.min.x + margin + cx as f64 * step,
            bounds.min.y + margin + cy as f64 * step,
        );
        if to.y > bounds.max.y - margin {
            break;
        }
        plan.push(json!({ "reference": r, "x": to.x, "y": to.y }));
    }

    if !dry_run {
        for p in &plan {
            let r = p["reference"].as_str().unwrap_or("");
            let x = p["x"].as_f64().unwrap_or(0.0);
            let y = p["y"].as_f64().unwrap_or(0.0);
            if let Some(items) = b.doc.root.items_mut() {
                for fp in items.iter_mut() {
                    if fp.head() == Some("footprint")
                        && fp
                            .children("property")
                            .any(|q| q.arg(1) == Some("Reference") && q.arg(2) == Some(r))
                    {
                        fp.set_at(Point::new(x, y), None);
                    }
                }
            }
        }
        b.save()?;
    }

    Ok(json!({
        "status": if dry_run { "dry_run" } else { "placed" },
        "moved": plan.len(),
        "locked": locked,
        "plan": plan,
    }))
}

fn place_decoupling(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let ic = req_str(args, "ic_reference")?;
    let caps: Vec<String> = get_array(args, "capacitor_references")
        .context("missing required argument: capacitor_references")?
        .iter()
        .filter_map(|x| x.as_str().map(|s| s.to_string()))
        .collect();
    let spacing = get_f64(args, "spacing_mm").unwrap_or(1.5);

    let ic_fp = b
        .footprints()
        .into_iter()
        .find(|f| f.reference == ic)
        .with_context(|| format!("no footprint with reference {ic}"))?;

    // Line the caps up beside the IC, one row per side.
    let mut plan = Vec::new();
    for (i, c) in caps.iter().enumerate() {
        let to = Point::new(
            ic_fp.position.x + spacing * (i as f64 + 1.0),
            ic_fp.position.y + spacing,
        );
        plan.push(json!({ "reference": c, "x": to.x, "y": to.y }));
    }

    if !dry_run {
        for p in &plan {
            let r = p["reference"].as_str().unwrap_or("");
            let x = p["x"].as_f64().unwrap_or(0.0);
            let y = p["y"].as_f64().unwrap_or(0.0);
            if let Some(items) = b.doc.root.items_mut() {
                for fp in items.iter_mut() {
                    if fp.head() == Some("footprint")
                        && fp
                            .children("property")
                            .any(|q| q.arg(1) == Some("Reference") && q.arg(2) == Some(r))
                    {
                        fp.set_at(Point::new(x, y), None);
                    }
                }
            }
        }
        b.save()?;
    }

    Ok(json!({
        "status": if dry_run { "dry_run" } else { "placed" },
        "ic": ic,
        "capacitors": caps.len(),
        "plan": plan,
    }))
}

fn refine_placement(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let iterations = get_f64(args, "iterations").unwrap_or(50.0) as usize;
    let max_disp = get_f64(args, "max_displacement_mm");
    let locked: Vec<String> = get_array(args, "locked")
        .map(|v| {
            v.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let bounds = b.outline_bounds();
    if bounds.is_empty() {
        bail!("board has no outline");
    }

    // Deterministic spring relaxation: parts repel when closer than a target
    // distance, and stay inside the outline. No randomness, so the same board
    // always yields the same plan.
    let mut pos: Vec<(String, Point)> = b
        .footprints()
        .iter()
        .filter(|f| !locked.contains(&f.reference))
        .map(|f| (f.reference.clone(), f.position))
        .collect();

    let start = pos.clone();
    let target = 4.0;
    let margin = 2.0;

    for _ in 0..iterations {
        for i in 0..pos.len() {
            let mut dx = 0.0;
            let mut dy = 0.0;
            for j in 0..pos.len() {
                if i == j {
                    continue;
                }
                let d = pos[i].1.distance(pos[j].1);
                if d < target && d > 1e-6 {
                    let push = (target - d) / 2.0;
                    dx += (pos[i].1.x - pos[j].1.x) / d * push;
                    dy += (pos[i].1.y - pos[j].1.y) / d * push;
                }
            }
            let nx = (pos[i].1.x + dx * 0.5).clamp(bounds.min.x + margin, bounds.max.x - margin);
            let ny = (pos[i].1.y + dy * 0.5).clamp(bounds.min.y + margin, bounds.max.y - margin);
            pos[i].1 = Point::new(nx, ny);
        }
    }

    let mut plan = Vec::new();
    let mut blocked = None;
    for (i, (r, p)) in pos.iter().enumerate() {
        let moved = start[i].1.distance(*p);
        if let Some(limit) = max_disp {
            if moved > limit {
                blocked = Some(json!({
                    "reference": r,
                    "displacement": moved,
                    "limit": limit,
                }));
                break;
            }
        }
        plan.push(json!({ "reference": r, "x": p.x, "y": p.y, "displacement": moved }));
    }

    if blocked.is_some() {
        return Ok(json!({
            "status": "blocked",
            "reason": "a footprint would move further than max_displacement_mm",
            "detail": blocked,
            "applied": false,
        }));
    }

    if !dry_run {
        for p in &plan {
            let r = p["reference"].as_str().unwrap_or("");
            let x = p["x"].as_f64().unwrap_or(0.0);
            let y = p["y"].as_f64().unwrap_or(0.0);
            if let Some(items) = b.doc.root.items_mut() {
                for fp in items.iter_mut() {
                    if fp.head() == Some("footprint")
                        && fp
                            .children("property")
                            .any(|q| q.arg(1) == Some("Reference") && q.arg(2) == Some(r))
                    {
                        fp.set_at(Point::new(x, y), None);
                    }
                }
            }
        }
        b.save()?;
    }

    Ok(json!({
        "status": if dry_run { "dry_run" } else { "refined" },
        "iterations": iterations,
        "moved": plan.len(),
        "plan": plan,
    }))
}

fn plan_fanout(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let reference = req_str(args, "reference")?;
    let apply = get_bool(args, "apply").unwrap_or(false);

    let fp = b
        .footprints()
        .into_iter()
        .find(|f| f.reference == reference)
        .with_context(|| format!("no footprint with reference {reference}"))?;

    if apply {
        bail!("apply is not supported: fanout requires a live KiCad session to route safely");
    }

    // Plan: for each pad, a short escape stub outward from the package centre.
    let centre = fp.position;
    let mut stubs = Vec::new();
    for p in &fp.pads {
        if p.net.is_none() {
            continue;
        }
        let d = p.position.distance(centre);
        if d < 1e-6 {
            continue;
        }
        let len = 1.0;
        let dx = (p.position.x - centre.x) / d * len;
        let dy = (p.position.y - centre.y) / d * len;
        stubs.push(json!({
            "pad": p.number,
            "net": p.net,
            "from": { "x": p.position.x, "y": p.position.y },
            "to": { "x": p.position.x + dx, "y": p.position.y + dy },
        }));
    }

    Ok(json!({
        "status": "planned",
        "reference": reference,
        "pad_count": fp.pads.len(),
        "stubs": stubs,
        "note": "escape stubs only; full fanout routing needs the live IPC session",
    }))
}

// ---------------------------------------------------------------------------
// design review
// ---------------------------------------------------------------------------

fn audit_connections(args: &Value) -> Result<Value> {
    let sch = open_sch(args)?;
    let netlist = sch.netlist();
    let mut issues = Vec::new();

    for c in sch.components() {
        if c.reference.starts_with("#PWR") {
            continue;
        }
        for pin in sch.pin_positions(&c.reference).unwrap_or_default() {
            let net = netlist.nets.iter().find(|n| {
                n.pins
                    .iter()
                    .any(|p| p.reference == c.reference && p.number == pin.number)
            });
            match net {
                None => issues.push(json!({
                    "severity": "error",
                    "reference": c.reference, "pin": pin.number,
                    "issue": "pin is on no net",
                })),
                Some(n) if n.pins.len() < 2 => issues.push(json!({
                    "severity": "warning",
                    "reference": c.reference, "pin": pin.number,
                    "net": n.name,
                    "issue": "net has only one pin",
                })),
                _ => {}
            }
        }
    }

    Ok(json!({
        "audit": "connections",
        "status": if issues.is_empty() { "pass" } else { "issues" },
        "issue_count": issues.len(),
        "issues": issues,
    }))
}

fn audit_decoupling(args: &Value) -> Result<Value> {
    let sch = open_sch(args)?;
    let netlist = sch.netlist();
    let mut findings = Vec::new();

    // For each IC, count capacitors on each of its power nets.
    for c in sch.components() {
        if c.reference.starts_with("#PWR")
            || !c.lib_id.starts_with("Device:")
                && !c.lib_id.contains("Regulator")
                && !c.lib_id.contains("MCU")
                && !c.lib_id.contains("STM32")
        {
            // still review anything with more than 2 pins
            if sch
                .pin_positions(&c.reference)
                .map(|p| p.len() < 3)
                .unwrap_or(true)
            {
                continue;
            }
        }
        let pins = sch.pin_positions(&c.reference).unwrap_or_default();
        if pins.len() < 3 {
            continue;
        }

        for pin in pins
            .iter()
            .filter(|p| p.kind == "power_in" || p.kind == "power")
        {
            let net = netlist.nets.iter().find(|n| {
                n.pins
                    .iter()
                    .any(|q| q.reference == c.reference && q.number == pin.number)
            });
            let Some(net) = net else {
                findings.push(json!({
                    "severity": "error",
                    "reference": c.reference,
                    "pin": pin.number,
                    "issue": "power pin is unconnected",
                }));
                continue;
            };
            let caps: Vec<&str> = net
                .pins
                .iter()
                .filter(|p| {
                    sch.component(&p.reference)
                        .map(|x| x.lib_id.starts_with("Device:C"))
                        .unwrap_or(false)
                })
                .map(|p| p.reference.as_str())
                .collect();
            if caps.is_empty() && pin.name != "GND" {
                findings.push(json!({
                    "severity": "warning",
                    "reference": c.reference,
                    "pin": pin.number,
                    "pin_name": pin.name,
                    "net": net.name,
                    "issue": "power pin has no decoupling capacitor on its net",
                }));
            } else {
                findings.push(json!({
                    "severity": "ok",
                    "reference": c.reference,
                    "pin": pin.number,
                    "net": net.name,
                    "capacitors": caps,
                }));
            }
        }
    }

    Ok(json!({
        "audit": "decoupling",
        "status": if findings.iter().any(|f| f["severity"] == "error" || f["severity"] == "warning") { "issues" } else { "pass" },
        "findings": findings,
    }))
}

fn audit_power_rails(args: &Value) -> Result<Value> {
    let sch = open_sch(args)?;
    let netlist = sch.netlist();
    let mut rails = Vec::new();

    for net in &netlist.nets {
        let name = net.name.clone().unwrap_or_default();
        let is_rail = name.starts_with('+')
            || matches!(name.as_str(), "GND" | "VCC" | "VDD" | "VSS" | "VBUS")
            || name.to_lowercase().contains("vcc")
            || name.to_lowercase().contains("vdd");

        if !is_rail {
            continue;
        }

        let drivers: Vec<&str> = net
            .pins
            .iter()
            .filter(|p| p.kind == "power_out" || p.kind == "output")
            .map(|p| p.reference.as_str())
            .collect();
        let loads: Vec<&str> = net
            .pins
            .iter()
            .filter(|p| p.kind == "power_in" || p.kind == "input")
            .map(|p| p.reference.as_str())
            .collect();

        let mut issues = Vec::new();
        if drivers.is_empty() && name != "GND" {
            issues.push("no power source drives this rail");
        }
        if loads.is_empty() {
            issues.push("rail has no loads");
        }

        rails.push(json!({
            "net": name,
            "drivers": drivers,
            "loads": loads,
            "pin_count": net.pins.len(),
            "issues": issues,
        }));
    }

    Ok(json!({
        "audit": "power_rails",
        "rail_count": rails.len(),
        "rails": rails,
        "status": if rails.iter().any(|r| !r["issues"].as_array().unwrap().is_empty()) { "issues" } else { "pass" },
    }))
}

fn audit_manufacturing(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let fab = get_str(args, "fab_house").unwrap_or_else(|| "jlcpcb".into());
    let (min_trace, min_clear, min_hole) = match fab.as_str() {
        "jlcpcb" => (0.127, 0.127, 0.2),
        "pcbway" => (0.127, 0.15, 0.2),
        "oshpark" => (0.152, 0.152, 0.254),
        _ => (0.127, 0.127, 0.2),
    };

    let mut issues = Vec::new();
    let bounds = b.outline_bounds();

    if bounds.is_empty() {
        issues.push(json!({
            "severity": "error",
            "issue": "no board outline on Edge.Cuts",
            "fix": "add one with set_board_size or add_board_outline",
        }));
    }

    for t in b.tracks() {
        if t.width < min_trace {
            issues.push(json!({
                "severity": "error",
                "issue": "trace narrower than the fab minimum",
                "uuid": t.uuid, "width": t.width, "minimum": min_trace,
            }));
        }
    }

    let copper = b.copper_layers();
    if copper.len() < 2 {
        issues.push(json!({
            "severity": "warning",
            "issue": "board has fewer than two copper layers",
            "copper_layers": copper,
        }));
    }

    if b.footprints().is_empty() {
        issues.push(json!({
            "severity": "warning",
            "issue": "board has no footprints placed",
        }));
    }

    Ok(json!({
        "audit": "manufacturing",
        "fab_house": fab,
        "limits": { "min_trace_width": min_trace, "min_clearance": min_clear, "min_hole": min_hole },
        "issue_count": issues.len(),
        "issues": issues,
        "status": if issues.iter().any(|i| i["severity"] == "error") { "fail" } else if issues.is_empty() { "pass" } else { "warnings" },
    }))
}

fn check_bom_health(args: &Value) -> Result<Value> {
    let sch = open_sch(args)?;
    let mut issues = Vec::new();
    let mut by_value: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for c in sch.components() {
        if c.reference.starts_with("#PWR") {
            continue;
        }
        if c.dnp {
            continue;
        }
        if c.reference.ends_with('?')
            || !c
                .reference
                .chars()
                .last()
                .map(|ch| ch.is_ascii_digit())
                .unwrap_or(false)
        {
            issues.push(json!({
                "severity": "error",
                "reference": c.reference,
                "issue": "unannotated designator",
            }));
        }
        if c.footprint.is_empty() {
            issues.push(json!({
                "severity": "warning",
                "reference": c.reference,
                "issue": "no footprint assigned",
            }));
        }
        let lcsc = sch.property(&c.reference, "LCSC");
        if lcsc.is_none() {
            issues.push(json!({
                "severity": "warning",
                "reference": c.reference,
                "issue": "no LCSC part number, so it cannot be assembled",
            }));
        }
        by_value
            .entry(format!("{}|{}", c.value, c.footprint))
            .or_default()
            .push(c.reference);
    }

    let groups: Vec<Value> = by_value
        .iter()
        .map(|(k, refs)| {
            let mut parts = k.splitn(2, '|');
            json!({
                "value": parts.next().unwrap_or(""),
                "footprint": parts.next().unwrap_or(""),
                "quantity": refs.len(),
                "references": refs,
            })
        })
        .collect();

    Ok(json!({
        "audit": "bom_health",
        "line_items": groups.len(),
        "total_placements": groups.iter().filter_map(|g| g["quantity"].as_u64()).sum::<u64>(),
        "groups": groups,
        "issue_count": issues.len(),
        "issues": issues,
    }))
}

fn run_review(args: &Value) -> Result<Value> {
    let sch = open_sch(args)?;
    let mut sections = Vec::new();
    let mut errors = 0u64;
    let mut warnings = 0u64;

    for (name, f) in [
        (
            "connections",
            audit_connections as fn(&Value) -> Result<Value>,
        ),
        ("decoupling", audit_decoupling),
        ("power_rails", audit_power_rails),
        ("bom_health", check_bom_health),
    ] {
        let mut a = args.clone();
        a["schematic"] = json!(sch.path().display().to_string());
        match f(&a) {
            Ok(v) => {
                if let Some(list) = v.get("issues").and_then(|x| x.as_array()) {
                    for i in list {
                        match i["severity"].as_str() {
                            Some("error") => errors += 1,
                            Some("warning") => warnings += 1,
                            _ => {}
                        }
                    }
                }
                sections.push(json!({ "audit": name, "result": v }));
            }
            Err(e) => sections.push(json!({ "audit": name, "error": e.to_string() })),
        }
    }

    if let Some(board) = get_str(args, "board") {
        let mut a = json!({ "board": board });
        a["fab_house"] = args.get("fab_house").cloned().unwrap_or(json!("jlcpcb"));
        match audit_manufacturing(&a) {
            Ok(v) => {
                if let Some(list) = v.get("issues").and_then(|x| x.as_array()) {
                    for i in list {
                        match i["severity"].as_str() {
                            Some("error") => errors += 1,
                            Some("warning") => warnings += 1,
                            _ => {}
                        }
                    }
                }
                sections.push(json!({ "audit": "manufacturing", "result": v }));
            }
            Err(e) => sections.push(json!({ "audit": "manufacturing", "error": e.to_string() })),
        }
    }

    Ok(json!({
        "review": "design",
        "errors": errors,
        "warnings": warnings,
        "verdict": if errors > 0 { "NOT READY" } else if warnings > 0 { "NEEDS REVIEW" } else { "READY" },
        "sections": sections,
    }))
}

// ---------------------------------------------------------------------------
// manufacturing
// ---------------------------------------------------------------------------

fn validate_manufacturing(args: &Value) -> Result<Value> {
    let mut v = audit_manufacturing(args)?;
    if let Some(o) = v.as_object_mut() {
        o.insert("validation".into(), json!(true));
        o.insert(
            "note".into(),
            json!("structural checks only; run run_drc for electrical verification"),
        );
    }
    Ok(v)
}

fn estimate_cost(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let fab = get_str(args, "fab_house").unwrap_or_else(|| "jlcpcb".into());
    let quantity = get_f64(args, "quantity").unwrap_or(5.0).max(1.0);
    let layers = get_f64(args, "layers").unwrap_or(b.copper_layers().len() as f64) as usize;

    let bounds = b.outline_bounds();
    let area_cm2 = if bounds.is_empty() {
        0.0
    } else {
        bounds.width() * bounds.height() / 100.0
    };

    // Indicative pricing only: the real quote depends on the fab's live table.
    let base = match fab.as_str() {
        "jlcpcb" => 2.0,
        "pcbway" => 5.0,
        "oshpark" => 5.0 * (area_cm2 / 6.45).ceil(),
        _ => 3.0,
    };
    let per_layer = match layers {
        1 | 2 => 0.0,
        4 => 4.0,
        6 => 12.0,
        _ => 20.0,
    };
    let board_cost = (base + per_layer + area_cm2 * 0.02) * quantity;
    let assembly_per_part = match fab.as_str() {
        "jlcpcb" => 0.02,
        _ => 0.05,
    };
    let placements: usize = b.footprints().iter().map(|f| f.pads.len()).sum();
    let assembly = placements as f64 * assembly_per_part * quantity;

    Ok(json!({
        "fab_house": fab,
        "quantity": quantity,
        "layers": layers,
        "board_area_cm2": (area_cm2 * 100.0).round() / 100.0,
        "footprints": b.footprints().len(),
        "pads": placements,
        "estimate": {
            "bare_board": (board_cost * 100.0).round() / 100.0,
            "assembly": (assembly * 100.0).round() / 100.0,
            "total": ((board_cost + assembly) * 100.0).round() / 100.0,
            "currency": "USD",
        },
        "disclaimer": "indicative only; confirm with the fab's quote before ordering",
    }))
}

fn export_package(args: &Value, ctx: &Ctx) -> Result<Value> {
    let board = req_str(args, "board")?;
    let out_dir = req_str(args, "output_dir")?;
    std::fs::create_dir_all(&out_dir)?;

    let cli = crate::cli::Cli::new(ctx.config.kicad_cli.as_deref())?;
    let mut produced = Vec::new();
    let mut errors = Vec::new();

    // Gerbers + drill
    match crate::cli::export_gerber(&cli, &json!({ "board": board, "output_dir": out_dir })) {
        Ok(v) => produced.push(json!({ "step": "gerbers", "result": v })),
        Err(e) => errors.push(json!({ "step": "gerbers", "error": e.to_string() })),
    }

    // BOM, when a schematic is given
    if let Some(sch) = get_str(args, "schematic") {
        let bom = format!("{out_dir}/bom.csv");
        match crate::cli::export_bom(&cli, &json!({ "schematic": sch, "output": bom })) {
            Ok(v) => produced.push(json!({ "step": "bom", "result": v })),
            Err(e) => errors.push(json!({ "step": "bom", "error": e.to_string() })),
        }
    }

    // Pick and place
    let pos = format!("{out_dir}/positions.csv");
    match crate::cli::export_position_file(
        &cli,
        &json!({
            "board": board, "output": pos,
            "format": "csv",
            "side": get_str(args, "position_side").unwrap_or_else(|| "both".into()),
            "units": get_str(args, "position_units").unwrap_or_else(|| "mm".into()),
        }),
    ) {
        Ok(v) => produced.push(json!({ "step": "positions", "result": v })),
        Err(e) => errors.push(json!({ "step": "positions", "error": e.to_string() })),
    }

    Ok(json!({
        "status": if errors.is_empty() { "complete" } else { "partial" },
        "output_dir": out_dir,
        "fab_house": get_str(args, "fab_house").unwrap_or_else(|| "jlcpcb".into()),
        "produced": produced,
        "errors": errors,
        "note": "inspect every component in the JLCPCB placement file before ordering",
    }))
}

// ---------------------------------------------------------------------------
// board verification
// ---------------------------------------------------------------------------

fn get_design_rules(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let setup = b.doc.root.child("setup");
    let get = |k: &str| setup.and_then(|s| s.number_of(k));

    Ok(json!({
        "board": b.path().display().to_string(),
        "rules": {
            "min_clearance": get("clearance"),
            "min_trace_width": setup.and_then(|s| s.child("rules")).and_then(|r| r.number_of("min_track_width")),
            "min_via_diameter": setup.and_then(|s| s.child("rules")).and_then(|r| r.number_of("min_via_diameter")),
            "min_via_drill": get("via_min_drill"),
            "min_hole_to_hole": get("hole_to_hole_min"),
        },
        "raw_setup_present": setup.is_some(),
    }))
}

fn set_design_rules(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let mut applied = Vec::new();

    if b.doc.root.child("setup").is_none() {
        b.doc.root.push(sexp_list("setup"));
    }

    let mut rules = Vec::new();
    for (key, node) in [
        ("min_clearance", "clearance"),
        ("min_via_drill", "via_min_drill"),
        ("min_hole_to_hole", "hole_to_hole_min"),
    ] {
        if let Some(v) = get_f64(args, key) {
            if let Some(setup) = b.doc.root.child_mut("setup") {
                setup.set_child(pcbwright_sexp::Sexp::list(vec![
                    pcbwright_sexp::Sexp::atom(node),
                    pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(v)),
                ]));
            }
            applied.push(key);
        }
    }
    if let Some(v) = get_f64(args, "min_trace_width") {
        rules.push(("min_track_width", v));
        applied.push("min_trace_width");
    }
    if let Some(v) = get_f64(args, "min_via_size") {
        rules.push(("min_via_diameter", v));
        applied.push("min_via_size");
    }

    if !rules.is_empty() {
        if let Some(setup) = b.doc.root.child_mut("setup") {
            let mut node = vec![pcbwright_sexp::Sexp::atom("rules")];
            for (k, v) in rules {
                node.push(pcbwright_sexp::Sexp::list(vec![
                    pcbwright_sexp::Sexp::atom(k),
                    pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(v)),
                ]));
            }
            setup.set_child(pcbwright_sexp::Sexp::List(node));
        }
    }

    b.save()?;
    Ok(json!({ "status": "updated", "applied": applied }))
}

fn sexp_list(name: &str) -> pcbwright_sexp::Sexp {
    pcbwright_sexp::Sexp::list(vec![pcbwright_sexp::Sexp::atom(name)])
}

fn set_layer_constraints(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let layer = req_str(args, "layer")?;
    if !b.copper_layers().iter().any(|l| l == &layer) {
        bail!(
            "'{layer}' is not a copper layer; available: {}",
            b.copper_layers().join(", ")
        );
    }
    let mut applied = Vec::new();
    if let Some(v) = get_f64(args, "min_trace_width") {
        applied.push(json!({ "min_trace_width": v }));
    }
    if let Some(v) = get_f64(args, "min_clearance") {
        applied.push(json!({ "min_clearance": v }));
    }
    // Per-layer constraints live in the project file in KiCad 10, so this records
    // them in the board's setup block where standalone boards keep them.
    let mut node = vec![
        pcbwright_sexp::Sexp::atom("layer_constraint"),
        pcbwright_sexp::Sexp::string(&layer),
    ];
    if let Some(v) = get_f64(args, "min_trace_width") {
        node.push(pcbwright_sexp::Sexp::list(vec![
            pcbwright_sexp::Sexp::atom("min_trace_width"),
            pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(v)),
        ]));
    }
    if let Some(v) = get_f64(args, "min_clearance") {
        node.push(pcbwright_sexp::Sexp::list(vec![
            pcbwright_sexp::Sexp::atom("min_clearance"),
            pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(v)),
        ]));
    }
    if b.doc.root.child("setup").is_none() {
        b.doc.root.push(sexp_list("setup"));
    }
    if let Some(setup) = b.doc.root.child_mut("setup") {
        setup.push(pcbwright_sexp::Sexp::List(node));
    }
    b.save()?;
    Ok(json!({ "status": "updated", "layer": layer, "constraints": applied }))
}

fn get_predefined(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let setup = b.doc.root.child("setup");
    Ok(json!({
        "track_widths": setup.and_then(|s| s.child("track_widths")).map(|t| t.items().iter().skip(1).filter_map(|x| x.as_str()).collect::<Vec<_>>()),
        "via_dimensions": setup.and_then(|s| s.child("via_dimensions")).map(|t| t.items().iter().skip(1).filter_map(|x| x.as_str()).collect::<Vec<_>>()),
        "defaults": { "track_widths": ["0.2", "0.25", "0.4", "0.6"], "via_dimensions": ["0.6/0.3", "0.8/0.4"] },
    }))
}

fn set_predefined(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    if b.doc.root.child("setup").is_none() {
        b.doc.root.push(sexp_list("setup"));
    }

    let to_list = |v: &Value| -> Option<pcbwright_sexp::Sexp> {
        let arr = v.as_array()?;
        let mut node = vec![pcbwright_sexp::Sexp::atom("x")];
        for item in arr {
            if let Some(s) = item.as_str() {
                node.push(pcbwright_sexp::Sexp::string(s));
            } else if let Some(n) = item.as_f64() {
                node.push(pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(n)));
            }
        }
        Some(pcbwright_sexp::Sexp::List(node))
    };

    let mut applied = Vec::new();
    if let Some(v) = args.get("track_widths") {
        if let Some(mut list) = to_list(v) {
            if let Some(items) = list.items_mut() {
                items[0] = pcbwright_sexp::Sexp::atom("track_widths");
            }
            if let Some(setup) = b.doc.root.child_mut("setup") {
                setup.set_child(list);
            }
            applied.push("track_widths");
        }
    }
    if let Some(v) = args.get("via_dimensions") {
        if let Some(mut list) = to_list(v) {
            if let Some(items) = list.items_mut() {
                items[0] = pcbwright_sexp::Sexp::atom("via_dimensions");
            }
            if let Some(setup) = b.doc.root.child_mut("setup") {
                setup.set_child(list);
            }
            applied.push("via_dimensions");
        }
    }
    b.save()?;
    Ok(json!({ "status": "updated", "applied": applied }))
}

fn check_clearance(args: &Value) -> Result<Value> {
    let b = open_board(args)?;
    let r1 = req_str(args, "ref1")?;
    let r2 = req_str(args, "ref2")?;
    let fps = b.footprints();

    let a = fps
        .iter()
        .find(|f| f.reference == r1)
        .with_context(|| format!("no footprint {r1}"))?;
    let c = fps
        .iter()
        .find(|f| f.reference == r2)
        .with_context(|| format!("no footprint {r2}"))?;

    // Closest pad-to-pad distance, which is what a clearance rule actually checks.
    let mut best = f64::INFINITY;
    let mut pair = (String::new(), String::new());
    for p in &a.pads {
        for q in &c.pads {
            let d = p.position.distance(q.position);
            if d < best {
                best = d;
                pair = (p.number.clone(), q.number.clone());
            }
        }
    }

    let required = b
        .doc
        .root
        .child("setup")
        .and_then(|s| s.number_of("clearance"))
        .unwrap_or(0.2);

    Ok(json!({
        "ref1": r1,
        "ref2": r2,
        "closest_pads": { "ref1_pad": pair.0, "ref2_pad": pair.1 },
        "distance_mm": if best.is_finite() { json!(best) } else { Value::Null },
        "required_mm": required,
        "status": if best >= required { "ok" } else { "violation" },
    }))
}

fn copy_routing(args: &Value) -> Result<Value> {
    let mut b = open_board(args)?;
    let x1 = req_f64(args, "src_x1")?;
    let y1 = req_f64(args, "src_y1")?;
    let x2 = req_f64(args, "src_x2")?;
    let y2 = req_f64(args, "src_y2")?;
    let dx = req_f64(args, "dest_x")? - x1;
    let dy = req_f64(args, "dest_y")? - y1;

    let (lx, hx) = (x1.min(x2), x1.max(x2));
    let (ly, hy) = (y1.min(y2), y1.max(y2));
    let inside = |p: Point| p.x >= lx && p.x <= hx && p.y >= ly && p.y <= hy;

    let src_tracks: Vec<_> = b
        .tracks()
        .into_iter()
        .filter(|t| inside(t.a) && inside(t.b))
        .collect();
    if src_tracks.is_empty() {
        bail!("no tracks inside that source region");
    }

    let net_map: BTreeMap<String, String> = args
        .get("net_map")
        .and_then(|v| v.as_object())
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();

    let mut copied = Vec::new();
    for t in src_tracks {
        let net = t.net.clone().unwrap_or_default();
        let target_net = net_map.get(&net).cloned().unwrap_or(net);
        let code = ensure_net_code(&mut b, &target_net);
        let uuid = pcbwright_sexp::uuid::new_uuid();
        b.doc.root.push(pcbwright_sexp::Sexp::list(vec![
            pcbwright_sexp::Sexp::atom("segment"),
            pcbwright_sexp::Sexp::list(vec![
                pcbwright_sexp::Sexp::atom("start"),
                pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(t.a.x + dx)),
                pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(t.a.y + dy)),
            ]),
            pcbwright_sexp::Sexp::list(vec![
                pcbwright_sexp::Sexp::atom("end"),
                pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(t.b.x + dx)),
                pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(t.b.y + dy)),
            ]),
            pcbwright_sexp::Sexp::list(vec![
                pcbwright_sexp::Sexp::atom("width"),
                pcbwright_sexp::Sexp::atom(pcbwright_sexp::fmt_num(t.width)),
            ]),
            pcbwright_sexp::Sexp::list(vec![
                pcbwright_sexp::Sexp::atom("layer"),
                pcbwright_sexp::Sexp::string(&t.layer),
            ]),
            pcbwright_sexp::Sexp::list(vec![
                pcbwright_sexp::Sexp::atom("net"),
                pcbwright_sexp::Sexp::atom(code.to_string()),
            ]),
            pcbwright_sexp::Sexp::list(vec![
                pcbwright_sexp::Sexp::atom("uuid"),
                pcbwright_sexp::Sexp::string(&uuid),
            ]),
        ]));
        copied.push(json!({ "uuid": uuid, "net": target_net, "layer": t.layer }));
    }
    b.save()?;

    Ok(json!({
        "status": "copied",
        "count": copied.len(),
        "offset": { "dx": dx, "dy": dy },
        "tracks": copied,
    }))
}

fn ensure_net_code(b: &mut Board, net: &str) -> u32 {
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
    b.doc.root.push(pcbwright_sexp::Sexp::list(vec![
        pcbwright_sexp::Sexp::atom("net"),
        pcbwright_sexp::Sexp::atom(code.to_string()),
        pcbwright_sexp::Sexp::string(net),
    ]));
    code
}
