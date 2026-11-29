//! Schematic tools: components, wiring, and connectivity analysis.
//!
//! All of these edit the `.kicad_sch` file directly and write it back atomically,
//! so they work with KiCad closed.

use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};

use super::{get_array, get_f64, get_str, req_f64, req_str, Ctx};
use pcbwright_sexp::geometry::{Point, Segment};
use pcbwright_sexp::schematic::{LabelKind, Schematic};
use pcbwright_sexp::symbols;

pub fn call(name: &str, args: &Value, _ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        // components
        "add_schematic_component" => add_component(args),
        "delete_schematic_component" => delete_component(args),
        "edit_schematic_component" => edit_component(args),
        "get_schematic_component" => get_component(args),
        "list_schematic_components" => list_components(args),
        "move_schematic_component" => move_component(args),
        "rotate_schematic_component" => rotate_component(args),
        "annotate_schematic" => annotate(args),
        "get_schematic_pin_locations" => pin_locations(args),
        "batch_get_schematic_pin_locations" => batch_pin_locations(args),
        // wiring
        "add_wire" => add_wire(args),
        "batch_add_wire" => batch_add_wire(args),
        "delete_schematic_wire" => delete_wire(args),
        "add_junction" => add_junction(args),
        "batch_add_junction" => batch_add_junction(args),
        "add_no_connect" => add_no_connect(args),
        "delete_no_connect" => delete_no_connect(args),
        "add_schematic_net_label" => add_label(args),
        "delete_schematic_net_label" => delete_label(args),
        "add_power_symbol" => add_power(args),
        "connect_pins" => connect_pins(args),
        "connect_to_net" => connect_to_net(args),
        // analysis
        "list_schematic_wires" => list_wires(args),
        "list_schematic_nets" => list_nets(args),
        "list_schematic_labels" => list_labels(args),
        "get_component_nets" => component_nets(args),
        "get_net_components" => net_components(args),
        "get_net_connections" => net_connections(args),
        "get_pin_net_name" => pin_net_name(args),
        "find_single_pin_nets" => single_pin_nets(args),
        "find_orphan_items" => orphan_items(args),
        _ => return None,
    })
}

fn open(args: &Value) -> Result<Schematic> {
    let path = req_str(args, "schematic")?;
    if !path.ends_with(".kicad_sch") {
        bail!("schematic must be a .kicad_sch file, got {path}");
    }
    Schematic::load(&path)
}

fn point_from(args: &Value, xk: &str, yk: &str) -> Result<Point> {
    Ok(Point::new(req_f64(args, xk)?, req_f64(args, yk)?))
}

// ---------------------------------------------------------------------------
// components
// ---------------------------------------------------------------------------

fn reference_prefix(lib_id: &str) -> String {
    let tail = lib_id.rsplit(':').next().unwrap_or(lib_id);
    let alpha: String = tail
        .chars()
        .take_while(|c| c.is_ascii_alphabetic() || *c == '_')
        .collect();
    if alpha.is_empty() {
        "U".to_string()
    } else {
        alpha.to_uppercase()
    }
}

fn next_reference(sch: &Schematic, prefix: &str) -> String {
    let mut max = 0;
    for c in sch.components() {
        let rest = c.reference.strip_prefix(prefix).unwrap_or("");
        if rest.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty() {
            if let Ok(n) = rest.parse::<u32>() {
                max = max.max(n);
            }
        }
    }
    format!("{prefix}{}", max + 1)
}

fn add_component(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let lib_id = req_str(args, "lib_id")?;
    let at = point_from(args, "x", "y")?;
    let rotation = get_f64(args, "rotation").unwrap_or(0.0);
    let value = get_str(args, "value").unwrap_or_default();
    let footprint = get_str(args, "footprint").unwrap_or_default();

    let reference = match get_str(args, "reference") {
        Some(r) => r,
        None => next_reference(&sch, &reference_prefix(&lib_id)),
    };
    let value = if value.is_empty() {
        lib_id.rsplit(':').next().unwrap_or(&lib_id).to_string()
    } else {
        value
    };

    let comp = sch.add_component(&lib_id, &reference, &value, &footprint, at, rotation)?;
    sch.save()?;

    let pins = sch.pin_positions(&reference).unwrap_or_default();
    Ok(json!({
        "status": "added",
        "reference": comp.reference,
        "lib_id": comp.lib_id,
        "value": comp.value,
        "footprint": comp.footprint,
        "x": comp.position.x,
        "y": comp.position.y,
        "rotation": comp.rotation,
        "uuid": comp.uuid,
        "pins": pins.iter().map(|p| json!({
            "number": p.number, "name": p.name, "x": p.position.x, "y": p.position.y
        })).collect::<Vec<_>>(),
        "schematic": sch.path().display().to_string(),
    }))
}

fn delete_component(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let removed = sch.delete_component(&reference)?;
    sch.save()?;
    Ok(json!({
        "status": "deleted",
        "reference": removed.reference,
        "lib_id": removed.lib_id,
    }))
}

fn edit_component(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let reference = req_str(args, "reference")?;

    if let Some(v) = get_str(args, "value") {
        sch.set_property(&reference, "Value", &v)?;
    }
    if let Some(f) = get_str(args, "footprint") {
        sch.set_property(&reference, "Footprint", &f)?;
    }
    if let Some(d) = get_str(args, "datasheet") {
        sch.set_property(&reference, "Datasheet", &d)?;
    }
    if let Some(fields) = args.get("fields").and_then(|v| v.as_object()) {
        for (k, v) in fields {
            if let Some(s) = v.as_str() {
                sch.set_property(&reference, k, s)?;
            }
        }
    }
    if let Some(new_ref) = get_str(args, "new_reference") {
        if new_ref != reference {
            sch.set_property(&reference, "Reference", &new_ref)?;
        }
    }
    sch.save()?;

    let final_ref = get_str(args, "new_reference").unwrap_or(reference);
    let c = sch
        .component(&final_ref)
        .context("component missing after edit")?;
    Ok(json!({
        "status": "edited",
        "reference": c.reference,
        "value": c.value,
        "footprint": c.footprint,
        "lib_id": c.lib_id,
    }))
}

fn component_json(c: &pcbwright_sexp::schematic::Component) -> Value {
    json!({
        "reference": c.reference,
        "value": c.value,
        "lib_id": c.lib_id,
        "footprint": c.footprint,
        "unit": c.unit,
        "x": c.position.x,
        "y": c.position.y,
        "rotation": c.rotation,
        "uuid": c.uuid,
        "dnp": c.dnp,
        "in_bom": c.in_bom,
        "on_board": c.on_board,
    })
}

fn get_component(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let c = sch
        .component(&reference)
        .with_context(|| format!("no component with reference {reference}"))?;
    let mut out = component_json(&c);
    out["pins"] = json!(sch
        .pin_positions(&reference)?
        .iter()
        .map(|p| json!({
            "number": p.number, "name": p.name, "kind": p.kind,
            "x": p.position.x, "y": p.position.y
        }))
        .collect::<Vec<_>>());
    Ok(out)
}

fn list_components(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let list: Vec<Value> = sch.components().iter().map(component_json).collect();
    Ok(json!({
        "count": list.len(),
        "components": list,
    }))
}

fn move_component(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let to = point_from(args, "x", "y")?;
    let c = sch.move_component(&reference, to)?;
    sch.save()?;
    Ok(json!({
        "status": "moved",
        "reference": c.reference,
        "x": c.position.x,
        "y": c.position.y,
    }))
}

fn rotate_component(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let rotation = req_f64(args, "rotation")?;
    let c = sch.rotate_component(&reference, rotation)?;
    sch.save()?;
    Ok(json!({
        "status": "rotated",
        "reference": c.reference,
        "rotation": c.rotation,
    }))
}

fn annotate(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let dry_run = super::get_bool(args, "dry_run").unwrap_or(false);

    let mut counters: std::collections::BTreeMap<String, u32> = Default::default();
    // Existing numbers stay put unless duplicates are being resolved.
    for c in sch.components() {
        let prefix = reference_prefix(&c.lib_id);
        let rest = c.reference.strip_prefix(&prefix).unwrap_or("");
        if let Ok(n) = rest.parse::<u32>() {
            let e = counters.entry(prefix).or_insert(0);
            *e = (*e).max(n);
        }
    }

    let mut changes = Vec::new();
    let pending: Vec<(String, String)> = sch
        .components()
        .into_iter()
        .filter(|c| {
            c.reference.is_empty()
                || c.reference.ends_with('?')
                || !c
                    .reference
                    .chars()
                    .last()
                    .map(|ch| ch.is_ascii_digit())
                    .unwrap_or(false)
        })
        .map(|c| (c.reference.clone(), reference_prefix(&c.lib_id)))
        .collect();

    for (old, prefix) in pending {
        let n = counters.entry(prefix.clone()).or_insert(0);
        *n += 1;
        let new = format!("{prefix}{n}");
        changes.push(json!({ "from": old, "to": new }));
        if !dry_run {
            sch.set_property(&old, "Reference", &new)?;
        }
    }

    if !dry_run {
        sch.save()?;
    }
    Ok(json!({
        "status": if dry_run { "dry_run" } else { "annotated" },
        "changes": changes,
        "count": changes.len(),
    }))
}

fn pin_locations(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let pins = sch.pin_positions(&reference)?;
    Ok(json!({
        "reference": reference,
        "pins": pins.iter().map(|p| json!({
            "number": p.number, "name": p.name, "kind": p.kind,
            "x": p.position.x, "y": p.position.y
        })).collect::<Vec<_>>(),
    }))
}

fn batch_pin_locations(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let refs: Vec<String> = match get_array(args, "references") {
        Some(v) => v
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect(),
        None => sch.components().into_iter().map(|c| c.reference).collect(),
    };
    let mut out = Map::new();
    for r in refs {
        if let Ok(pins) = sch.pin_positions(&r) {
            out.insert(
                r.clone(),
                json!(pins
                    .iter()
                    .map(|p| json!({
                        "number": p.number, "name": p.name,
                        "x": p.position.x, "y": p.position.y
                    }))
                    .collect::<Vec<_>>()),
            );
        }
    }
    Ok(Value::Object(out))
}

// ---------------------------------------------------------------------------
// wiring
// ---------------------------------------------------------------------------

fn add_wire(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let a = Point::new(req_f64(args, "x1")?, req_f64(args, "y1")?);
    let b = Point::new(req_f64(args, "x2")?, req_f64(args, "y2")?);
    let w = sch.add_wire(a, b)?;
    sch.save()?;
    Ok(json!({
        "status": "added",
        "uuid": w.uuid,
        "x1": w.a.x, "y1": w.a.y, "x2": w.b.x, "y2": w.b.y,
        "length": Segment::new(w.a, w.b).length(),
    }))
}

fn batch_add_wire(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let wires = get_array(args, "wires").context("missing required argument: wires")?;
    let mut added = Vec::new();
    let mut failed = Vec::new();
    for (i, w) in wires.iter().enumerate() {
        let parsed = (|| -> Result<(Point, Point)> {
            if let Some(arr) = w.as_array() {
                if arr.len() == 4 {
                    let v: Vec<f64> = arr.iter().filter_map(|x| x.as_f64()).collect();
                    if v.len() == 4 {
                        return Ok((Point::new(v[0], v[1]), Point::new(v[2], v[3])));
                    }
                }
            }
            Ok((
                Point::new(req_f64(w, "x1")?, req_f64(w, "y1")?),
                Point::new(req_f64(w, "x2")?, req_f64(w, "y2")?),
            ))
        })();
        match parsed.and_then(|(a, b)| sch.add_wire(a, b)) {
            Ok(wire) => added.push(json!({ "uuid": wire.uuid, "index": i })),
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    sch.save()?;
    Ok(json!({
        "status": "added",
        "added": added.len(),
        "failed": failed.len(),
        "wires": added,
        "errors": failed,
    }))
}

fn delete_wire(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let uuid = match get_str(args, "uuid") {
        Some(u) => u,
        None => {
            let a = Point::new(req_f64(args, "x1")?, req_f64(args, "y1")?);
            let b = Point::new(req_f64(args, "x2")?, req_f64(args, "y2")?);
            sch.wires()
                .into_iter()
                .find(|w| {
                    (w.a.distance(a) < 1e-6 && w.b.distance(b) < 1e-6)
                        || (w.a.distance(b) < 1e-6 && w.b.distance(a) < 1e-6)
                })
                .map(|w| w.uuid)
                .context("no wire matches those coordinates")?
        }
    };
    let w = sch.delete_wire(&uuid)?;
    sch.save()?;
    Ok(json!({ "status": "deleted", "uuid": w.uuid }))
}

fn add_junction(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let at = point_from(args, "x", "y")?;
    let uuid = sch.add_junction(at)?;
    sch.save()?;
    Ok(json!({ "status": "added", "uuid": uuid, "x": at.x, "y": at.y }))
}

fn batch_add_junction(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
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
        match parsed.and_then(|pt| sch.add_junction(pt)) {
            Ok(u) => uuids.push(u),
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    sch.save()?;
    Ok(json!({ "status": "added", "added": uuids.len(), "uuids": uuids, "errors": failed }))
}

fn add_no_connect(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let at = point_from(args, "x", "y")?;
    let uuid = sch.add_no_connect(at)?;
    sch.save()?;
    Ok(json!({ "status": "added", "uuid": uuid }))
}

fn delete_no_connect(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let at = point_from(args, "x", "y")?;
    let before = sch.no_connects().len();
    let mut removed = 0;
    if let Some(items) = sch.doc.root.items_mut() {
        items.retain(|i| {
            if i.head() == Some("no_connect") {
                if let Some((p, _)) = i.at() {
                    if p.distance(at) < 1e-6 {
                        removed += 1;
                        return false;
                    }
                }
            }
            true
        });
    }
    if removed == 0 {
        bail!("no no-connect marker at ({}, {})", at.x, at.y);
    }
    sch.save()?;
    Ok(json!({ "status": "deleted", "removed": removed, "before": before }))
}

fn label_kind(args: &Value) -> LabelKind {
    match get_str(args, "label_type").as_deref() {
        Some("global") | Some("global_label") => LabelKind::Global,
        Some("hierarchical") | Some("hierarchical_label") => LabelKind::Hierarchical,
        _ => LabelKind::Local,
    }
}

fn add_label(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let net = req_str(args, "net")?;
    let at = point_from(args, "x", "y")?;
    let rotation = get_f64(args, "rotation").unwrap_or(0.0);
    let l = sch.add_label(&net, at, rotation, label_kind(args))?;
    sch.save()?;
    Ok(json!({
        "status": "added",
        "uuid": l.uuid,
        "net": l.text,
        "kind": format!("{:?}", l.kind).to_lowercase(),
        "x": l.position.x, "y": l.position.y,
    }))
}

fn delete_label(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let net = req_str(args, "net")?;
    let at = point_from(args, "x", "y")?;
    let target = sch
        .labels()
        .into_iter()
        .find(|l| l.text == net && l.position.distance(at) < 1e-6)
        .with_context(|| format!("no label '{net}' at ({}, {})", at.x, at.y))?;
    let l = sch.delete_label(&target.uuid)?;
    sch.save()?;
    Ok(json!({ "status": "deleted", "uuid": l.uuid, "net": l.text }))
}

fn add_power(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let net = req_str(args, "power_net")?;
    let at = point_from(args, "x", "y")?;
    let rotation = get_f64(args, "rotation").unwrap_or(0.0);

    let lib_id = if symbols::definition(&format!("power:{net}")).is_some() {
        format!("power:{net}")
    } else if net.eq_ignore_ascii_case("gnd") {
        "power:GND".to_string()
    } else {
        format!("power:{net}")
    };

    let reference = {
        let mut n = 0u32;
        for c in sch.components() {
            if let Some(rest) = c.reference.strip_prefix("#PWR") {
                if let Ok(v) = rest.parse::<u32>() {
                    n = n.max(v);
                }
            }
        }
        format!("#PWR{:02}", n + 1)
    };

    let c = sch.add_component(&lib_id, &reference, &net, "", at, rotation)?;
    sch.save()?;
    Ok(json!({
        "status": "added",
        "reference": c.reference,
        "lib_id": c.lib_id,
        "net": net,
        "x": c.position.x,
        "y": c.position.y,
    }))
}

fn connect_pins(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let ref1 = req_str(args, "ref1")?;
    let pin1 = req_str(args, "pin1")?;
    let ref2 = req_str(args, "ref2")?;
    let pin2 = req_str(args, "pin2")?;

    let p1 = sch
        .pin_positions(&ref1)?
        .into_iter()
        .find(|p| p.number == pin1 || p.name == pin1)
        .with_context(|| format!("{ref1} has no pin {pin1}"))?
        .position;
    let p2 = sch
        .pin_positions(&ref2)?
        .into_iter()
        .find(|p| p.number == pin2 || p.name == pin2)
        .with_context(|| format!("{ref2} has no pin {pin2}"))?
        .position;

    let mut segments = Vec::new();
    if (p1.x - p2.x).abs() < 1e-9 || (p1.y - p2.y).abs() < 1e-9 {
        segments.push((p1, p2));
    } else {
        // Route horizontally first, then vertically, so both wires are legal.
        let corner = Point::new(p2.x, p1.y);
        segments.push((p1, corner));
        segments.push((corner, p2));
    }

    let mut uuids = Vec::new();
    for (a, b) in segments {
        uuids.push(sch.add_wire(a, b)?.uuid);
    }
    sch.save()?;
    Ok(json!({
        "status": "connected",
        "from": { "reference": ref1, "pin": pin1, "x": p1.x, "y": p1.y },
        "to": { "reference": ref2, "pin": pin2, "x": p2.x, "y": p2.y },
        "wires": uuids,
    }))
}

fn connect_to_net(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let net = req_str(args, "net")?;
    let stub = get_f64(args, "stub_length").unwrap_or(2.54);

    let anchor =
        if let (Some(r), Some(p)) = (get_str(args, "reference"), get_str(args, "pin_number")) {
            sch.pin_positions(&r)?
                .into_iter()
                .find(|x| x.number == p || x.name == p)
                .with_context(|| format!("{r} has no pin {p}"))?
                .position
        } else if let (Some(x), Some(y)) = (get_f64(args, "pin_x"), get_f64(args, "pin_y")) {
            Point::new(x, y)
        } else {
            bail!("provide either reference+pin_number or pin_x+pin_y");
        };

    let direction = get_str(args, "direction").unwrap_or_else(|| "right".to_string());
    let end = match direction.as_str() {
        "left" => Point::new(anchor.x - stub, anchor.y),
        "up" => Point::new(anchor.x, anchor.y - stub),
        "down" => Point::new(anchor.x, anchor.y + stub),
        _ => Point::new(anchor.x + stub, anchor.y),
    };

    let w = sch.add_wire(anchor, end)?;
    let l = sch.add_label(&net, end, 0.0, label_kind(args))?;
    sch.save()?;
    Ok(json!({
        "status": "connected",
        "net": net,
        "wire": w.uuid,
        "label": l.uuid,
        "at": { "x": end.x, "y": end.y },
    }))
}

// ---------------------------------------------------------------------------
// analysis
// ---------------------------------------------------------------------------

fn list_wires(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let wires: Vec<Value> = sch
        .wires()
        .iter()
        .map(|w| {
            let seg = Segment::new(w.a, w.b);
            json!({
                "uuid": w.uuid,
                "x1": w.a.x, "y1": w.a.y, "x2": w.b.x, "y2": w.b.y,
                "length": seg.length(),
                "orientation": if seg.is_horizontal() { "horizontal" } else if seg.is_vertical() { "vertical" } else { "diagonal" },
            })
        })
        .collect();
    Ok(json!({ "count": wires.len(), "wires": wires }))
}

fn list_nets(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let netlist = sch.netlist();
    let nets: Vec<Value> = netlist
        .nets
        .iter()
        .map(|n| {
            json!({
                "name": n.name,
                "pin_count": n.pins.len(),
                "pins": n.pins.iter().map(|p| json!({
                    "reference": p.reference, "pin": p.number, "pin_name": p.name
                })).collect::<Vec<_>>(),
                "labels": n.labels.iter().map(|l| l.text.clone()).collect::<Vec<_>>(),
            })
        })
        .collect();
    Ok(json!({ "count": nets.len(), "nets": nets }))
}

fn list_labels(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let labels: Vec<Value> = sch
        .labels()
        .iter()
        .map(|l| {
            json!({
                "uuid": l.uuid,
                "text": l.text,
                "kind": format!("{:?}", l.kind).to_lowercase(),
                "x": l.position.x,
                "y": l.position.y,
                "rotation": l.rotation,
            })
        })
        .collect();
    Ok(json!({ "count": labels.len(), "labels": labels }))
}

fn component_nets(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let reference = req_str(args, "reference")?;
    if sch.component(&reference).is_none() {
        bail!("no component with reference {reference}");
    }
    let nets = sch.nets_for_component(&reference);
    Ok(json!({
        "reference": reference,
        "nets": nets.iter().map(|(pin, net)| json!({ "pin": pin, "net": net })).collect::<Vec<_>>(),
    }))
}

fn net_components(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let name = req_str(args, "net")?;
    let netlist = sch.netlist();
    let net = netlist
        .named(&name)
        .with_context(|| format!("no net named '{name}'"))?;
    let mut refs: Vec<String> = net.pins.iter().map(|p| p.reference.clone()).collect();
    refs.sort();
    refs.dedup();
    Ok(json!({ "net": name, "components": refs, "pin_count": net.pins.len() }))
}

fn net_connections(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let name = req_str(args, "net")?;
    let netlist = sch.netlist();
    let net = netlist
        .named(&name)
        .with_context(|| format!("no net named '{name}'"))?;
    Ok(json!({
        "net": name,
        "connections": net.pins.iter().map(|p| json!({
            "reference": p.reference, "pin": p.number, "pin_name": p.name,
            "x": p.position.x, "y": p.position.y,
        })).collect::<Vec<_>>(),
        "labels": net.labels.iter().map(|l| json!({
            "text": l.text, "x": l.position.x, "y": l.position.y
        })).collect::<Vec<_>>(),
    }))
}

fn pin_net_name(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let pin = req_str(args, "pin_number")?;
    let net = sch.net_for_pin(&reference, &pin);
    Ok(json!({
        "reference": reference,
        "pin": pin,
        "net": net,
        "connected": net.is_some(),
    }))
}

fn single_pin_nets(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let netlist = sch.netlist();
    let nets: Vec<Value> = netlist
        .single_pin_nets()
        .iter()
        .map(|n| {
            json!({
                "name": n.name,
                "pin": n.pins.first().map(|p| json!({
                    "reference": p.reference, "pin": p.number,
                    "x": p.position.x, "y": p.position.y
                })),
            })
        })
        .collect();
    Ok(json!({
        "count": nets.len(),
        "nets": nets,
        "hint": "single-pin nets are floating pins; connect them or add a no-connect marker",
    }))
}

fn orphan_items(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let tolerance = get_f64(args, "tolerance").unwrap_or(0.01);
    let wires = sch.wires();
    let mut endpoints: Vec<Point> = Vec::new();
    for w in &wires {
        endpoints.push(w.a);
        endpoints.push(w.b);
    }

    let mut pins = Vec::new();
    for c in sch.components() {
        if let Ok(p) = sch.pin_positions(&c.reference) {
            pins.extend(p);
        }
    }

    // Wires whose endpoints touch nothing else.
    let mut dangling = Vec::new();
    for w in &wires {
        let a_touches = endpoints
            .iter()
            .filter(|p| p.distance(w.a) < tolerance)
            .count()
            > 1
            || pins.iter().any(|p| p.position.distance(w.a) < tolerance);
        let b_touches = endpoints
            .iter()
            .filter(|p| p.distance(w.b) < tolerance)
            .count()
            > 1
            || pins.iter().any(|p| p.position.distance(w.b) < tolerance);
        if !a_touches || !b_touches {
            dangling.push(json!({
                "uuid": w.uuid,
                "x1": w.a.x, "y1": w.a.y, "x2": w.b.x, "y2": w.b.y,
                "dangling_end": if !a_touches { "start" } else { "end" },
            }));
        }
    }

    Ok(json!({
        "dangling_wires": dangling.len(),
        "wires": dangling,
        "note": "a wire end is dangling when it touches no pin and no other wire end",
    }))
}
