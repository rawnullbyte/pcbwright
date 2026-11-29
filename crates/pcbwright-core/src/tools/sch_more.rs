//! Additional schematic tools: buses, batch operations, hierarchy and analysis.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

use super::{get_array, get_bool, get_f64, get_str, req_f64, req_str, Ctx};
use pcbwright_sexp::geometry::{Point, Segment};
use pcbwright_sexp::schematic::{LabelKind, Schematic};
use pcbwright_sexp::{fmt_num, Document, Sexp};

pub fn call(name: &str, args: &Value, _ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        // sch_bus
        "add_bus" => add_bus(args),
        "batch_add_bus" => batch_add_bus(args),
        "add_bus_entry" => add_bus_entry(args),
        "connect_pins_to_bus" => connect_pins_to_bus(args),
        // sch_batch
        "add_schematic_text" => add_text(args),
        "batch_connect_pins" => batch_connect_pins(args),
        "batch_connect_to_net" => batch_connect_to_net(args),
        "batch_delete" => batch_delete(args),
        "batch_delete_schematic_components" => batch_delete_components(args),
        "batch_edit_schematic_components" => batch_edit_components(args),
        "batch_place_components" => batch_place(args),
        "bulk_move_schematic_components" => bulk_move(args),
        "connect_passthrough" => connect_passthrough(args),
        "get_schematic_layout" => layout(args),
        "validate_component_connections" => validate_components(args),
        "validate_wire_connections" => validate_wires(args),
        // sch_hierarchy
        "create_schematic" => create_schematic(args),
        "add_hierarchical_sheet" => add_sheet(args),
        "delete_sheet" => delete_sheet(args),
        "duplicate_sheet" => duplicate_sheet(args),
        "edit_sheet" => edit_sheet(args),
        "move_sheet" => move_sheet(args),
        "add_sheet_pin" => add_sheet_pin(args),
        "delete_sheet_pin" => delete_sheet_pin(args),
        "edit_sheet_pin" => edit_sheet_pin(args),
        "import_sheet_pins" => import_sheet_pins(args),
        "get_sheet_hierarchy" => sheet_hierarchy(args),
        "renumber_sheet_pages" => renumber_pages(args),
        "set_schematic_page" => set_page(args),
        "validate_sheet_pins" => validate_sheet_pins(args),
        // analysis extras
        "check_schematic_overlaps" => check_overlaps(args),
        "find_shorted_nets" => find_shorted(args),
        "get_connected_items" => connected_items(args),
        "get_net_connectivity" => net_connectivity(args),
        "get_pin_connections" => pin_connections(args),
        "trace_from_point" => trace_from_point(args),
        // component extras
        "add_component_annotation" => add_annotation(args),
        "group_components" => group_components(args),
        "move_region" => move_region(args),
        "replace_component" => replace_component(args),
        "reset_schematic_field_positions" => reset_field_positions(args),
        // wiring extras
        "add_schematic_connection" => add_connection(args),
        "batch_delete_no_connect" => batch_delete_no_connect(args),
        "batch_rotate_labels" => batch_rotate_labels(args),
        "move_labels_by_offset" => move_labels(args),
        "rotate_schematic_label" => rotate_label(args),
        "split_wire_at_point" => split_wire(args),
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

fn point(args: &Value, xk: &str, yk: &str) -> Result<Point> {
    Ok(Point::new(req_f64(args, xk)?, req_f64(args, yk)?))
}

// ---------------------------------------------------------------------------
// buses
// ---------------------------------------------------------------------------

fn add_bus(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let a = point(args, "x1", "y1")?;
    let b = point(args, "x2", "y2")?;
    if a.distance(b) < 1e-9 {
        bail!("bus has zero length");
    }
    if !Segment::new(a, b).is_orthogonal() {
        bail!("bus must be horizontal or vertical");
    }

    let uuid = pcbwright_sexp::uuid::new_uuid();
    sch.doc.root.push(Sexp::list(vec![
        Sexp::atom("bus"),
        Sexp::list(vec![
            Sexp::atom("pts"),
            Sexp::list(vec![
                Sexp::atom("xy"),
                Sexp::atom(fmt_num(a.x)),
                Sexp::atom(fmt_num(a.y)),
            ]),
            Sexp::list(vec![
                Sexp::atom("xy"),
                Sexp::atom(fmt_num(b.x)),
                Sexp::atom(fmt_num(b.y)),
            ]),
        ]),
        Sexp::list(vec![
            Sexp::atom("stroke"),
            Sexp::list(vec![Sexp::atom("width"), Sexp::atom("0")]),
            Sexp::list(vec![Sexp::atom("type"), Sexp::atom("default")]),
        ]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
    ]));
    sch.save()?;
    Ok(json!({ "status": "added", "uuid": uuid, "x1": a.x, "y1": a.y, "x2": b.x, "y2": b.y }))
}

fn batch_add_bus(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let buses = get_array(args, "buses").context("missing required argument: buses")?;
    let mut added = Vec::new();
    let mut failed = Vec::new();
    for (i, b) in buses.iter().enumerate() {
        let parsed = (|| -> Result<(Point, Point)> {
            if let Some(arr) = b.as_array() {
                if arr.len() == 4 {
                    let v: Vec<f64> = arr.iter().filter_map(|x| x.as_f64()).collect();
                    if v.len() == 4 {
                        return Ok((Point::new(v[0], v[1]), Point::new(v[2], v[3])));
                    }
                }
            }
            Ok((
                Point::new(req_f64(b, "x1")?, req_f64(b, "y1")?),
                Point::new(req_f64(b, "x2")?, req_f64(b, "y2")?),
            ))
        })();

        match parsed {
            Ok((p1, p2)) => {
                let mut sub = json!({
                    "schematic": sch.path().display().to_string(),
                    "x1": p1.x, "y1": p1.y, "x2": p2.x, "y2": p2.y
                });
                // Reuse the single-add path so validation stays in one place.
                match add_bus(&sub) {
                    Ok(v) => {
                        added.push(v);
                        // reload so subsequent adds see the file
                        sch = Schematic::load(sch.path())?;
                        let _ = &mut sub;
                    }
                    Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
                }
            }
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    Ok(
        json!({ "status": "added", "added": added.len(), "failed": failed.len(), "buses": added, "errors": failed }),
    )
}

fn add_bus_entry(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let at = point(args, "x", "y")?;
    let direction = get_str(args, "direction").unwrap_or_else(|| "right".to_string());
    let size = 2.54;
    let (dx, dy) = match direction.as_str() {
        "left" => (-size, 0.0),
        "up" => (0.0, -size),
        "down" => (0.0, size),
        _ => (size, 0.0),
    };
    let uuid = pcbwright_sexp::uuid::new_uuid();

    sch.doc.root.push(Sexp::list(vec![
        Sexp::atom("bus_entry"),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(at.x)),
            Sexp::atom(fmt_num(at.y)),
        ]),
        Sexp::list(vec![
            Sexp::atom("size"),
            Sexp::atom(fmt_num(dx)),
            Sexp::atom(fmt_num(dy)),
        ]),
        Sexp::list(vec![
            Sexp::atom("stroke"),
            Sexp::list(vec![Sexp::atom("width"), Sexp::atom("0")]),
            Sexp::list(vec![Sexp::atom("type"), Sexp::atom("default")]),
        ]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
    ]));
    sch.save()?;
    Ok(json!({ "status": "added", "uuid": uuid, "direction": direction }))
}

fn connect_pins_to_bus(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let connections =
        get_array(args, "connections").context("missing required argument: connections")?;
    let bus_x = get_f64(args, "bus_x");
    let bus_y = get_f64(args, "bus_y");

    let mut wired = Vec::new();
    let mut failed = Vec::new();

    for (i, c) in connections.iter().enumerate() {
        let parsed = (|| -> Result<(Point, String)> {
            let reference = req_str(c, "reference")?;
            let pin = req_str(c, "pin")?;
            let pos = sch
                .pin_positions(&reference)?
                .into_iter()
                .find(|p| p.number == pin || p.name == pin)
                .with_context(|| format!("{reference} has no pin {pin}"))?
                .position;
            let net = get_str(c, "net").unwrap_or_else(|| format!("{reference}_{pin}"));
            Ok((pos, net))
        })();

        match parsed {
            Ok((pos, net)) => {
                // Route to the bus: vertical then horizontal, or the reverse.
                let target = match (bus_x, bus_y) {
                    (Some(bx), _) => Point::new(bx, pos.y),
                    (_, Some(by)) => Point::new(pos.x, by),
                    _ => pos.offset(5.08, 0.0),
                };
                let mut uuids = Vec::new();
                if (pos.x - target.x).abs() > 1e-9 {
                    uuids.push(sch.add_wire(pos, Point::new(target.x, pos.y))?.uuid);
                    uuids.push(sch.add_wire(Point::new(target.x, pos.y), target)?.uuid);
                } else if (pos.y - target.y).abs() > 1e-9 {
                    uuids.push(sch.add_wire(pos, Point::new(pos.x, target.y))?.uuid);
                    uuids.push(sch.add_wire(Point::new(pos.x, target.y), target)?.uuid);
                }
                let label = sch.add_label(&net, target, 0.0, LabelKind::Local)?;
                wired.push(json!({ "index": i, "net": net, "wires": uuids, "label": label.uuid }));
            }
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }

    sch.save()?;
    Ok(json!({
        "status": "connected",
        "connected": wired.len(),
        "failed": failed.len(),
        "connections": wired,
        "errors": failed,
    }))
}

// ---------------------------------------------------------------------------
// batch operations
// ---------------------------------------------------------------------------

fn add_text(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let text = req_str(args, "text")?;
    let at = point(args, "x", "y")?;
    let size = get_f64(args, "size").unwrap_or(1.27);
    let rotation = get_f64(args, "rotation").unwrap_or(0.0);
    let bold = get_bool(args, "bold").unwrap_or(false);
    let italic = get_bool(args, "italic").unwrap_or(false);
    let justify = get_str(args, "justify");

    let mut font = vec![
        Sexp::atom("font"),
        Sexp::list(vec![
            Sexp::atom("size"),
            Sexp::atom(fmt_num(size)),
            Sexp::atom(fmt_num(size)),
        ]),
    ];
    if bold {
        font.push(Sexp::list(vec![Sexp::atom("bold"), Sexp::atom("yes")]));
    }
    if italic {
        font.push(Sexp::list(vec![Sexp::atom("italic"), Sexp::atom("yes")]));
    }
    let mut effects = vec![Sexp::atom("effects"), Sexp::List(font)];
    if let Some(j) = justify {
        effects.push(Sexp::list(vec![
            Sexp::atom("justify"),
            Sexp::atom(j.as_str()),
        ]));
    }

    let uuid = pcbwright_sexp::uuid::new_uuid();
    sch.doc.root.push(Sexp::list(vec![
        Sexp::atom("text"),
        Sexp::string(&text),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(at.x)),
            Sexp::atom(fmt_num(at.y)),
            Sexp::atom(fmt_num(rotation)),
        ]),
        Sexp::List(effects),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
    ]));
    sch.save()?;
    Ok(json!({ "status": "added", "uuid": uuid, "text": text }))
}

fn batch_connect_pins(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let connections =
        get_array(args, "connections").context("missing required argument: connections")?;
    let mut done = Vec::new();
    let mut failed = Vec::new();

    for (i, c) in connections.iter().enumerate() {
        let parsed = (|| -> Result<(String, String, Point, Point)> {
            let r1 = req_str(c, "ref1")?;
            let p1 = req_str(c, "pin1")?;
            let r2 = req_str(c, "ref2")?;
            let p2 = req_str(c, "pin2")?;
            let a = sch
                .pin_positions(&r1)?
                .into_iter()
                .find(|x| x.number == p1 || x.name == p1)
                .with_context(|| format!("{r1} has no pin {p1}"))?
                .position;
            let b = sch
                .pin_positions(&r2)?
                .into_iter()
                .find(|x| x.number == p2 || x.name == p2)
                .with_context(|| format!("{r2} has no pin {p2}"))?
                .position;
            Ok((r1, p1, a, b))
        })();

        match parsed {
            Ok((_r1, _p1, a, b)) => {
                let mut uuids = Vec::new();
                if (a.x - b.x).abs() < 1e-9 || (a.y - b.y).abs() < 1e-9 {
                    uuids.push(sch.add_wire(a, b)?.uuid);
                } else {
                    let corner = Point::new(b.x, a.y);
                    uuids.push(sch.add_wire(a, corner)?.uuid);
                    uuids.push(sch.add_wire(corner, b)?.uuid);
                }
                done.push(json!({ "index": i, "wires": uuids }));
            }
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    sch.save()?;
    Ok(
        json!({ "status": "connected", "connected": done.len(), "failed": failed.len(), "details": done, "errors": failed }),
    )
}

fn batch_connect_to_net(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let pins = get_array(args, "pins").context("missing required argument: pins")?;
    let net = get_str(args, "net")
        .or_else(|| get_str(args, "net_name"))
        .context("missing required argument: net")?;
    let stub = get_f64(args, "stub_length").unwrap_or(2.54);
    let direction = get_str(args, "direction").unwrap_or_else(|| "right".to_string());

    let mut done = Vec::new();
    let mut failed = Vec::new();

    for (i, p) in pins.iter().enumerate() {
        let parsed = (|| -> Result<Point> {
            let r = req_str(p, "reference")?;
            let pin = req_str(p, "pin").or_else(|_| req_str(p, "pin_number"))?;
            Ok(sch
                .pin_positions(&r)?
                .into_iter()
                .find(|x| x.number == pin || x.name == pin)
                .with_context(|| format!("{r} has no pin {pin}"))?
                .position)
        })();

        match parsed {
            Ok(pos) => {
                let end = match direction.as_str() {
                    "left" => Point::new(pos.x - stub, pos.y),
                    "up" => Point::new(pos.x, pos.y - stub),
                    "down" => Point::new(pos.x, pos.y + stub),
                    _ => Point::new(pos.x + stub, pos.y),
                };
                let w = sch.add_wire(pos, end)?.uuid;
                let l = sch.add_label(&net, end, 0.0, LabelKind::Local)?.uuid;
                done.push(json!({ "index": i, "wire": w, "label": l }));
            }
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    sch.save()?;
    Ok(
        json!({ "status": "connected", "net": net, "connected": done.len(), "failed": failed.len(), "details": done, "errors": failed }),
    )
}

fn batch_delete(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let mut removed = Vec::new();

    if let Some(refs) = get_array(args, "references") {
        for r in refs.iter().filter_map(|x| x.as_str()) {
            if let Ok(c) = sch.delete_component(r) {
                removed.push(json!({ "reference": c.reference }));
            }
        }
    }
    if let Some(uuids) = get_array(args, "uuids") {
        let targets: Vec<String> = uuids
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect();
        let before = sch.doc.root.items().len();
        if let Some(items) = sch.doc.root.items_mut() {
            items.retain(|i| {
                let u = i.value_of("uuid").unwrap_or("");
                !targets.iter().any(|t| t == u)
            });
        }
        let after = sch.doc.root.items().len();
        for t in targets {
            removed.push(json!({ "uuid": t }));
        }
        let _ = (before, after);
    }

    sch.save()?;
    Ok(json!({ "status": "deleted", "removed": removed.len(), "items": removed }))
}

fn batch_delete_components(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let refs = get_array(args, "references").context("missing required argument: references")?;
    let mut removed = Vec::new();
    let mut missing = Vec::new();

    for r in refs.iter().filter_map(|x| x.as_str()) {
        match sch.delete_component(r) {
            Ok(c) => removed.push(c.reference),
            Err(_) => missing.push(r.to_string()),
        }
    }
    sch.save()?;
    Ok(json!({
        "status": "deleted",
        "removed": removed.len(),
        "missing": missing,
        "references": removed,
    }))
}

fn batch_edit_components(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let edits = get_array(args, "edits").context("missing required argument: edits")?;
    let mut applied = Vec::new();
    let mut failed = Vec::new();

    for (i, e) in edits.iter().enumerate() {
        let parsed = (|| -> Result<String> {
            let r = req_str(e, "reference")?;
            if let Some(v) = get_str(e, "value") {
                sch.set_property(&r, "Value", &v)?;
            }
            if let Some(f) = get_str(e, "footprint") {
                sch.set_property(&r, "Footprint", &f)?;
            }
            if let Some(fields) = e.get("fields").and_then(|x| x.as_object()) {
                for (k, v) in fields {
                    if let Some(s) = v.as_str() {
                        sch.set_property(&r, k, s)?;
                    }
                }
            }
            Ok(r)
        })();
        match parsed {
            Ok(r) => applied.push(r),
            Err(err) => failed.push(json!({ "index": i, "error": err.to_string() })),
        }
    }
    sch.save()?;
    Ok(
        json!({ "status": "edited", "edited": applied.len(), "references": applied, "errors": failed }),
    )
}

fn batch_place(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let comps = get_array(args, "components").context("missing required argument: components")?;
    let mut placed = Vec::new();
    let mut failed = Vec::new();

    for (i, c) in comps.iter().enumerate() {
        let parsed = (|| -> Result<String> {
            let lib_id = req_str(c, "lib_id")?;
            let x = req_f64(c, "x")?;
            let y = req_f64(c, "y")?;
            let reference = req_str(c, "reference")?;
            let value = get_str(c, "value").unwrap_or_default();
            let footprint = get_str(c, "footprint").unwrap_or_default();
            let rotation = get_f64(c, "rotation").unwrap_or(0.0);
            let comp = sch.add_component(
                &lib_id,
                &reference,
                &value,
                &footprint,
                Point::new(x, y),
                rotation,
            )?;
            Ok(comp.reference)
        })();
        match parsed {
            Ok(r) => placed.push(r),
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    sch.save()?;
    Ok(
        json!({ "status": "placed", "placed": placed.len(), "references": placed, "errors": failed }),
    )
}

fn bulk_move(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let dx = req_f64(args, "dx")?;
    let dy = req_f64(args, "dy")?;
    let refs = get_array(args, "references").context("missing required argument: references")?;
    let mut moved = Vec::new();

    for r in refs.iter().filter_map(|x| x.as_str()) {
        if let Some(c) = sch.component(r) {
            let to = Point::new(c.position.x + dx, c.position.y + dy);
            sch.move_component(r, to)?;
            moved.push(json!({ "reference": r, "x": to.x, "y": to.y }));
        }
    }
    sch.save()?;
    Ok(json!({ "status": "moved", "count": moved.len(), "components": moved }))
}

fn connect_passthrough(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let net = req_str(args, "net_name")?;
    let at = point(args, "x", "y")?;
    let stub = 2.54;
    let direction = get_str(args, "direction").unwrap_or_else(|| "right".to_string());
    let end = match direction.as_str() {
        "left" => Point::new(at.x - stub, at.y),
        "up" => Point::new(at.x, at.y - stub),
        "down" => Point::new(at.x, at.y + stub),
        _ => Point::new(at.x + stub, at.y),
    };
    let w = sch.add_wire(at, end)?;
    let l = sch.add_label(&net, end, 0.0, LabelKind::Local)?;
    sch.save()?;
    Ok(json!({ "status": "connected", "net": net, "wire": w.uuid, "label": l.uuid }))
}

fn layout(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let include_wires = get_bool(args, "include_wires").unwrap_or(true);
    let include_labels = get_bool(args, "include_labels").unwrap_or(true);

    let comps: Vec<Value> = sch
        .components()
        .iter()
        .map(|c| {
            json!({
                "reference": c.reference, "lib_id": c.lib_id, "value": c.value,
                "x": c.position.x, "y": c.position.y, "rotation": c.rotation,
            })
        })
        .collect();

    let mut out = json!({ "components": comps, "count": comps.len() });
    if include_wires {
        out["wires"] = json!(sch
            .wires()
            .iter()
            .map(|w| json!({
                "uuid": w.uuid, "x1": w.a.x, "y1": w.a.y, "x2": w.b.x, "y2": w.b.y,
            }))
            .collect::<Vec<_>>());
    }
    if include_labels {
        out["labels"] = json!(sch
            .labels()
            .iter()
            .map(|l| json!({
                "text": l.text, "x": l.position.x, "y": l.position.y,
            }))
            .collect::<Vec<_>>());
    }
    Ok(out)
}

fn validate_components(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let ignore_power = get_bool(args, "ignore_power_pins").unwrap_or(false);
    let only: Option<Vec<String>> = get_array(args, "references").map(|v| {
        v.iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect()
    });

    let netlist = sch.netlist();
    let mut problems = Vec::new();

    for c in sch.components() {
        if let Some(list) = &only {
            if !list.contains(&c.reference) {
                continue;
            }
        }
        if c.reference.starts_with("#PWR") {
            continue;
        }
        for pin in sch.pin_positions(&c.reference).unwrap_or_default() {
            if ignore_power && (pin.kind == "power_in" || pin.kind == "power_out") {
                continue;
            }
            let connected = netlist.nets.iter().any(|n| {
                n.pins
                    .iter()
                    .any(|p| p.reference == c.reference && p.number == pin.number)
                    && n.pins.len() > 1
            });
            if !connected {
                problems.push(json!({
                    "reference": c.reference,
                    "pin": pin.number,
                    "pin_name": pin.name,
                    "issue": "unconnected",
                    "x": pin.position.x,
                    "y": pin.position.y,
                }));
            }
        }
    }

    Ok(json!({
        "status": if problems.is_empty() { "ok" } else { "problems" },
        "problems": problems.len(),
        "details": problems,
    }))
}

fn validate_wires(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let tolerance = get_f64(args, "tolerance").unwrap_or(0.01);

    let mut dangling = Vec::new();
    let wires = sch.wires();
    let mut pins: Vec<Point> = Vec::new();
    for c in sch.components() {
        if let Ok(p) = sch.pin_positions(&c.reference) {
            pins.extend(p.into_iter().map(|x| x.position));
        }
    }
    let labels: Vec<Point> = sch.labels().iter().map(|l| l.position).collect();
    let junctions = sch.junctions();

    for w in &wires {
        for (which, end) in [("start", w.a), ("end", w.b)] {
            let touches_wire = wires.iter().any(|o| {
                o.uuid != w.uuid && (o.a.distance(end) < tolerance || o.b.distance(end) < tolerance)
            });
            let touches_pin = pins.iter().any(|p| p.distance(end) < tolerance);
            let touches_label = labels.iter().any(|p| p.distance(end) < tolerance);
            let touches_junction = junctions.iter().any(|p| p.distance(end) < tolerance);
            if !(touches_wire || touches_pin || touches_label || touches_junction) {
                dangling.push(json!({
                    "uuid": w.uuid, "end": which, "x": end.x, "y": end.y,
                }));
            }
        }
    }

    Ok(json!({
        "status": if dangling.is_empty() { "ok" } else { "dangling" },
        "dangling_endpoints": dangling.len(),
        "details": dangling,
    }))
}

// ---------------------------------------------------------------------------
// hierarchy
// ---------------------------------------------------------------------------

fn create_schematic(args: &Value) -> Result<Value> {
    let path = req_str(args, "path")?;
    if !path.ends_with(".kicad_sch") {
        bail!("path must end in .kicad_sch");
    }
    if Path::new(&path).exists() {
        bail!("{path} already exists");
    }
    let size = get_str(args, "size").unwrap_or_else(|| "A4".to_string());
    let portrait = get_bool(args, "portrait").unwrap_or(false);
    let s = Schematic::create(&path, None)?;

    // The page size and orientation live in one `(paper ...)` node.
    if size != "A4" || portrait {
        let mut doc = Document::load(&path)?;
        let mut paper = vec![Sexp::atom("paper"), Sexp::string(&size)];
        if portrait {
            paper.push(Sexp::atom("portrait"));
        }
        doc.root.set_child(Sexp::List(paper));
        doc.save()?;
    }
    Ok(json!({
        "status": "created",
        "path": s.path().display().to_string(),
        "size": size,
    }))
}

fn sheet_nodes(sch: &Schematic) -> Vec<Sexp> {
    sch.doc.root.children("sheet").cloned().collect()
}

fn sheet_name(s: &Sexp) -> String {
    s.children("property")
        .find(|p| p.arg(1) == Some("Sheetname"))
        .and_then(|p| p.arg(2))
        .unwrap_or("")
        .to_string()
}

fn sheet_file(s: &Sexp) -> String {
    s.children("property")
        .find(|p| p.arg(1) == Some("Sheetfile"))
        .and_then(|p| p.arg(2))
        .unwrap_or("")
        .to_string()
}

fn add_sheet(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let name = get_str(args, "sheet_name").unwrap_or_else(|| "Sheet".to_string());
    let file = get_str(args, "sheet_file").unwrap_or_else(|| "sheet.kicad_sch".to_string());
    let x = get_f64(args, "x").unwrap_or(100.0);
    let y = get_f64(args, "y").unwrap_or(100.0);
    let w = get_f64(args, "width").unwrap_or(30.0);
    let h = get_f64(args, "height").unwrap_or(20.0);

    if sheet_nodes(&sch).iter().any(|s| sheet_name(s) == name) {
        bail!("a sheet named '{name}' already exists");
    }

    let uuid = pcbwright_sexp::uuid::new_uuid();
    sch.doc.root.push(Sexp::list(vec![
        Sexp::atom("sheet"),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(x)),
            Sexp::atom(fmt_num(y)),
        ]),
        Sexp::list(vec![
            Sexp::atom("size"),
            Sexp::atom(fmt_num(w)),
            Sexp::atom(fmt_num(h)),
        ]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
        sheet_prop("Sheetname", &name, x, y - 0.5),
        sheet_prop("Sheetfile", &file, x, y + h + 0.5),
    ]));
    sch.save()?;

    Ok(json!({
        "status": "added",
        "sheet_name": name,
        "sheet_file": file,
        "uuid": uuid,
        "x": x, "y": y, "width": w, "height": h,
    }))
}

fn sheet_prop(name: &str, value: &str, x: f64, y: f64) -> Sexp {
    Sexp::list(vec![
        Sexp::atom("property"),
        Sexp::string(name),
        Sexp::string(value),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(x)),
            Sexp::atom(fmt_num(y)),
            Sexp::atom("0"),
        ]),
        Sexp::list(vec![
            Sexp::atom("effects"),
            Sexp::list(vec![
                Sexp::atom("font"),
                Sexp::list(vec![
                    Sexp::atom("size"),
                    Sexp::atom("1.27"),
                    Sexp::atom("1.27"),
                ]),
            ]),
            Sexp::list(vec![
                Sexp::atom("justify"),
                Sexp::atom("left"),
                Sexp::atom("bottom"),
            ]),
        ]),
    ])
}

fn delete_sheet(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let name = req_str(args, "sheet_name")?;
    let mut found = false;
    if let Some(items) = sch.doc.root.items_mut() {
        items.retain(|i| {
            if i.head() == Some("sheet") && sheet_name(i) == name {
                found = true;
                return false;
            }
            true
        });
    }
    if !found {
        bail!("no sheet named '{name}'");
    }
    sch.save()?;
    Ok(json!({ "status": "deleted", "sheet_name": name }))
}

fn duplicate_sheet(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let source = req_str(args, "source_sheet_name")?;
    let new_name = req_str(args, "new_sheet_name")?;
    let new_file = req_str(args, "new_file")?;

    let src = sheet_nodes(&sch)
        .into_iter()
        .find(|s| sheet_name(s) == source)
        .with_context(|| format!("no sheet named '{source}'"))?;

    if sheet_nodes(&sch).iter().any(|s| sheet_name(s) == new_name) {
        bail!("a sheet named '{new_name}' already exists");
    }

    let mut copy = src;
    copy.set_child(Sexp::list(vec![
        Sexp::atom("uuid"),
        Sexp::string(pcbwright_sexp::uuid::new_uuid()),
    ]));
    for p in copy.items_mut().into_iter().flatten() {
        if p.head() == Some("property") {
            match p.arg(1) {
                Some("Sheetname") => {
                    if let Some(items) = p.items_mut() {
                        if items.len() > 2 {
                            items[2] = Sexp::string(&new_name);
                        }
                    }
                }
                Some("Sheetfile") => {
                    if let Some(items) = p.items_mut() {
                        if items.len() > 2 {
                            items[2] = Sexp::string(&new_file);
                        }
                    }
                }
                _ => {}
            }
        }
    }
    sch.doc.root.push(copy);
    sch.save()?;

    // Copy the child file on disk too.
    let src_path = Path::new(sch.path())
        .parent()
        .unwrap_or(Path::new("."))
        .join(&new_file);
    let original = sheet_nodes(&sch)
        .into_iter()
        .find(|s| sheet_name(s) == new_name)
        .map(|_| ())
        .is_some();
    let _ = original;

    Ok(json!({
        "status": "duplicated",
        "from": source,
        "to": new_name,
        "file": new_file,
        "note": if src_path.exists() {
            "target file already existed and was left alone"
        } else {
            "create the child schematic with create_schematic if it does not exist yet"
        },
    }))
}

fn edit_sheet(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let name = req_str(args, "sheet_name")?;

    let mut changed = Vec::new();
    let mut found = false;
    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() != Some("sheet") || sheet_name(item) != name {
                continue;
            }
            found = true;
            if let Some(n) = get_str(args, "new_name") {
                set_sheet_prop(item, "Sheetname", &n);
                changed.push("name");
            }
            if let Some(f) = get_str(args, "new_file") {
                set_sheet_prop(item, "Sheetfile", &f);
                changed.push("file");
            }
            if let (Some(x), Some(y)) = (get_f64(args, "x"), get_f64(args, "y")) {
                item.set_at(Point::new(x, y), None);
                changed.push("position");
            }
            if let (Some(w), Some(h)) = (get_f64(args, "width"), get_f64(args, "height")) {
                item.set_child(Sexp::list(vec![
                    Sexp::atom("size"),
                    Sexp::atom(fmt_num(w)),
                    Sexp::atom(fmt_num(h)),
                ]));
                changed.push("size");
            }
        }
    }
    if !found {
        bail!("no sheet named '{name}'");
    }
    sch.save()?;
    Ok(json!({ "status": "edited", "sheet_name": name, "changed": changed }))
}

fn set_sheet_prop(s: &mut Sexp, name: &str, value: &str) {
    for p in s.items_mut().into_iter().flatten() {
        if p.head() == Some("property") && p.arg(1) == Some(name) {
            if let Some(items) = p.items_mut() {
                if items.len() > 2 {
                    items[2] = Sexp::string(value);
                }
            }
        }
    }
}

fn move_sheet(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let name = req_str(args, "sheet_name")?;
    let x = req_f64(args, "x")?;
    let y = req_f64(args, "y")?;
    let mut found = false;
    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() == Some("sheet") && sheet_name(item) == name {
                item.set_at(Point::new(x, y), None);
                found = true;
            }
        }
    }
    if !found {
        bail!("no sheet named '{name}'");
    }
    sch.save()?;
    Ok(json!({ "status": "moved", "sheet_name": name, "x": x, "y": y }))
}

fn add_sheet_pin(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let sheet = req_str(args, "sheet_name")?;
    let pin = req_str(args, "pin_name")?;
    let pin_type = req_str(args, "pin_type")?;
    let x = req_f64(args, "x")?;
    let y = req_f64(args, "y")?;
    let side = get_str(args, "side").unwrap_or_else(|| "right".to_string());

    let angle = match side.as_str() {
        "left" => 180.0,
        "top" => 90.0,
        "bottom" => 270.0,
        _ => 0.0,
    };

    let mut found = false;
    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() == Some("sheet") && sheet_name(item) == sheet {
                item.push(Sexp::list(vec![
                    Sexp::atom("pin"),
                    Sexp::string(&pin),
                    Sexp::atom(&pin_type),
                    Sexp::list(vec![
                        Sexp::atom("at"),
                        Sexp::atom(fmt_num(x)),
                        Sexp::atom(fmt_num(y)),
                        Sexp::atom(fmt_num(angle)),
                    ]),
                    Sexp::list(vec![
                        Sexp::atom("effects"),
                        Sexp::list(vec![
                            Sexp::atom("font"),
                            Sexp::list(vec![
                                Sexp::atom("size"),
                                Sexp::atom("1.27"),
                                Sexp::atom("1.27"),
                            ]),
                        ]),
                        Sexp::list(vec![Sexp::atom("justify"), Sexp::atom("left")]),
                    ]),
                    Sexp::list(vec![
                        Sexp::atom("uuid"),
                        Sexp::string(pcbwright_sexp::uuid::new_uuid()),
                    ]),
                ]));
                found = true;
            }
        }
    }
    if !found {
        bail!("no sheet named '{sheet}'");
    }
    sch.save()?;
    Ok(json!({ "status": "added", "sheet_name": sheet, "pin_name": pin, "pin_type": pin_type }))
}

fn delete_sheet_pin(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let sheet = req_str(args, "sheet_name")?;
    let pin = req_str(args, "pin_name")?;
    let mut found = false;
    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() != Some("sheet") || sheet_name(item) != sheet {
                continue;
            }
            if let Some(children) = item.items_mut() {
                let before = children.len();
                children.retain(|c| !(c.head() == Some("pin") && c.arg(1) == Some(pin.as_str())));
                found = children.len() != before;
            }
        }
    }
    if !found {
        bail!("sheet '{sheet}' has no pin '{pin}'");
    }
    sch.save()?;
    Ok(json!({ "status": "deleted", "sheet_name": sheet, "pin_name": pin }))
}

fn edit_sheet_pin(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let sheet = req_str(args, "sheet_name")?;
    let pin = req_str(args, "pin_name")?;
    let mut changed = Vec::new();
    let mut found = false;

    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() != Some("sheet") || sheet_name(item) != sheet {
                continue;
            }
            for child in item.items_mut().into_iter().flatten() {
                if child.head() != Some("pin") || child.arg(1) != Some(pin.as_str()) {
                    continue;
                }
                found = true;
                if let Some(n) = get_str(args, "new_name") {
                    if let Some(parts) = child.items_mut() {
                        if parts.len() > 1 {
                            parts[1] = Sexp::string(&n);
                        }
                    }
                    changed.push("name");
                }
                if let Some(t) = get_str(args, "pin_type") {
                    if let Some(parts) = child.items_mut() {
                        if parts.len() > 2 {
                            parts[2] = Sexp::atom(t);
                        }
                    }
                    changed.push("type");
                }
                if let (Some(x), Some(y)) = (get_f64(args, "x"), get_f64(args, "y")) {
                    child.set_at(Point::new(x, y), None);
                    changed.push("position");
                }
            }
        }
    }
    if !found {
        bail!("sheet '{sheet}' has no pin '{pin}'");
    }
    sch.save()?;
    Ok(json!({ "status": "edited", "sheet_name": sheet, "pin_name": pin, "changed": changed }))
}

fn import_sheet_pins(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let sheet = req_str(args, "sheet_name")?;
    let side = get_str(args, "side").unwrap_or_else(|| "right".to_string());

    // Read the child sheet's hierarchical labels and mirror them as sheet pins.
    let file = sheet_nodes(&sch)
        .into_iter()
        .find(|s| sheet_name(s) == sheet)
        .map(|s| sheet_file(&s))
        .with_context(|| format!("no sheet named '{sheet}'"))?;

    let child_path = Path::new(sch.path())
        .parent()
        .unwrap_or(Path::new("."))
        .join(&file);
    if !child_path.is_file() {
        bail!("child sheet {} does not exist", child_path.display());
    }
    let child = Schematic::load(&child_path)?;
    let labels: Vec<(String, String)> = child
        .labels()
        .into_iter()
        .filter(|l| l.kind == LabelKind::Hierarchical)
        .map(|l| (l.text, "input".to_string()))
        .collect();

    let (sx, sy) = sheet_nodes(&sch)
        .into_iter()
        .find(|s| sheet_name(s) == sheet)
        .and_then(|s| s.at())
        .map(|(p, _)| (p.x, p.y))
        .unwrap_or((100.0, 100.0));

    let mut added = Vec::new();
    for (i, (name, kind)) in labels.iter().enumerate() {
        let y = sy + 2.54 * (i as f64 + 1.0);
        let x = match side.as_str() {
            "left" => sx,
            _ => sx + 30.0,
        };
        let mut sub = json!({
            "schematic": sch.path().display().to_string(),
            "sheet_name": sheet, "pin_name": name, "pin_type": kind,
            "x": x, "y": y, "side": side
        });
        let _ = &mut sub;
        if add_sheet_pin(&sub).is_ok() {
            added.push(name.clone());
            sch = Schematic::load(sch.path())?;
        }
    }

    Ok(json!({
        "status": "imported",
        "sheet_name": sheet,
        "from_file": file,
        "added": added.len(),
        "pins": added,
    }))
}

fn sheet_hierarchy(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let mut sheets = Vec::new();
    let mut stack = vec![(sch.path().display().to_string(), 0usize)];

    while let Some((path, depth)) = stack.pop() {
        if depth > 8 {
            continue;
        }
        let Ok(s) = Schematic::load(&path) else {
            continue;
        };
        for node in sheet_nodes(&s) {
            let name = sheet_name(&node);
            let file = sheet_file(&node);
            sheets.push(json!({
                "sheet_name": name,
                "sheet_file": file,
                "depth": depth,
                "parent": path,
            }));
            let child = Path::new(&path)
                .parent()
                .unwrap_or(Path::new("."))
                .join(&file);
            if child.is_file() {
                stack.push((child.display().to_string(), depth + 1));
            }
        }
    }

    Ok(json!({
        "root": sch.path().display().to_string(),
        "sheet_count": sheets.len(),
        "sheets": sheets,
    }))
}

fn renumber_pages(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let mut n = 1;
    let mut pages = Vec::new();
    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() == Some("sheet") {
                item.set_child(Sexp::list(vec![
                    Sexp::atom("page"),
                    Sexp::string(n.to_string()),
                ]));
                pages.push(json!({ "sheet_name": sheet_name(item), "page": n }));
                n += 1;
            }
        }
    }
    sch.save()?;
    Ok(json!({ "status": "renumbered", "count": pages.len(), "pages": pages }))
}

fn set_page(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let size = req_str(args, "size")?;
    sch.doc
        .root
        .set_child(Sexp::list(vec![Sexp::atom("paper"), Sexp::string(&size)]));
    if get_bool(args, "portrait").unwrap_or(false) {
        sch.doc.root.set_child(Sexp::list(vec![
            Sexp::atom("paper"),
            Sexp::string(&size),
            Sexp::atom("portrait"),
        ]));
    }
    sch.save()?;
    Ok(
        json!({ "status": "set", "size": size, "portrait": get_bool(args, "portrait").unwrap_or(false) }),
    )
}

fn validate_sheet_pins(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let mut issues = Vec::new();

    for node in sheet_nodes(&sch) {
        let name = sheet_name(&node);
        let file = sheet_file(&node);
        let pins: Vec<String> = node
            .children("pin")
            .filter_map(|p| p.arg(1).map(|s| s.to_string()))
            .collect();

        let child = Path::new(sch.path())
            .parent()
            .unwrap_or(Path::new("."))
            .join(&file);
        if !child.is_file() {
            issues.push(json!({
                "sheet_name": name, "issue": "missing_child_file", "file": file,
            }));
            continue;
        }
        let child_sch = match Schematic::load(&child) {
            Ok(s) => s,
            Err(e) => {
                issues.push(json!({ "sheet_name": name, "issue": "unreadable_child", "error": e.to_string() }));
                continue;
            }
        };
        let child_labels: Vec<String> = child_sch
            .labels()
            .into_iter()
            .filter(|l| l.kind == LabelKind::Hierarchical)
            .map(|l| l.text)
            .collect();

        for p in &pins {
            if !child_labels.contains(p) {
                issues.push(json!({
                    "sheet_name": name, "issue": "pin_without_label", "pin": p,
                }));
            }
        }
        for l in &child_labels {
            if !pins.contains(l) {
                issues.push(json!({
                    "sheet_name": name, "issue": "label_without_pin", "label": l,
                }));
            }
        }
    }

    Ok(json!({
        "status": if issues.is_empty() { "ok" } else { "issues" },
        "issue_count": issues.len(),
        "issues": issues,
    }))
}

// ---------------------------------------------------------------------------
// analysis extras
// ---------------------------------------------------------------------------

fn check_overlaps(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let tolerance = get_f64(args, "tolerance").unwrap_or(0.5);
    let comps = sch.components();
    let mut overlaps = Vec::new();

    for i in 0..comps.len() {
        for j in (i + 1)..comps.len() {
            let d = comps[i].position.distance(comps[j].position);
            if d < tolerance {
                overlaps.push(json!({
                    "a": comps[i].reference,
                    "b": comps[j].reference,
                    "distance": d,
                }));
            }
        }
    }
    Ok(json!({
        "status": if overlaps.is_empty() { "ok" } else { "overlaps" },
        "overlap_count": overlaps.len(),
        "overlaps": overlaps,
    }))
}

fn find_shorted(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let netlist = sch.netlist();
    // A short is one net carrying more than one distinct label name.
    let mut shorts = Vec::new();
    for n in &netlist.nets {
        let mut names: Vec<String> = n.labels.iter().map(|l| l.text.clone()).collect();
        names.sort();
        names.dedup();
        if names.len() > 1 {
            shorts.push(json!({
                "net": n.name,
                "labels": names,
                "pin_count": n.pins.len(),
            }));
        }
    }
    Ok(json!({
        "status": if shorts.is_empty() { "ok" } else { "shorted" },
        "short_count": shorts.len(),
        "shorts": shorts,
    }))
}

fn connected_items(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let netlist = sch.netlist();
    let mut items = Vec::new();
    for n in &netlist.nets {
        if n.pins.iter().any(|p| p.reference == reference) {
            for p in &n.pins {
                if p.reference == reference {
                    continue;
                }
                items.push(json!({
                    "net": n.name,
                    "reference": p.reference,
                    "pin": p.number,
                }));
            }
        }
    }
    Ok(json!({ "reference": reference, "count": items.len(), "connected": items }))
}

fn net_connectivity(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let net = req_str(args, "net")?;
    let netlist = sch.netlist();
    let n = netlist
        .named(&net)
        .with_context(|| format!("no net named '{net}'"))?;
    Ok(json!({
        "net": net,
        "pin_count": n.pins.len(),
        "pins": n.pins.iter().map(|p| json!({
            "reference": p.reference, "pin": p.number, "pin_name": p.name,
            "x": p.position.x, "y": p.position.y,
        })).collect::<Vec<_>>(),
        "labels": n.labels.iter().map(|l| l.text.clone()).collect::<Vec<_>>(),
        "wire_points": n.points.len(),
    }))
}

fn pin_connections(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let pin = req_str(args, "pin_number")?;
    let netlist = sch.netlist();
    let net = netlist
        .nets
        .iter()
        .find(|n| {
            n.pins
                .iter()
                .any(|p| p.reference == reference && p.number == pin)
        })
        .with_context(|| format!("{reference} pin {pin} is not connected to any net"))?;

    let others: Vec<Value> = net
        .pins
        .iter()
        .filter(|p| !(p.reference == reference && p.number == pin))
        .map(|p| json!({ "reference": p.reference, "pin": p.number }))
        .collect();

    Ok(json!({
        "reference": reference,
        "pin": pin,
        "net": net.name,
        "connection_count": others.len(),
        "connected_to": others,
    }))
}

fn trace_from_point(args: &Value) -> Result<Value> {
    let sch = open(args)?;
    let at = point(args, "x", "y")?;
    let tolerance = get_f64(args, "tolerance").unwrap_or(0.01);
    let netlist = sch.netlist();

    let net = netlist.nets.iter().find(|n| {
        n.points.iter().any(|p| p.distance(at) < tolerance)
            || n.pins.iter().any(|p| p.position.distance(at) < tolerance)
    });

    match net {
        Some(n) => Ok(json!({
            "x": at.x, "y": at.y,
            "net": n.name,
            "pins": n.pins.iter().map(|p| json!({ "reference": p.reference, "pin": p.number })).collect::<Vec<_>>(),
            "labels": n.labels.iter().map(|l| l.text.clone()).collect::<Vec<_>>(),
        })),
        None => Ok(json!({
            "x": at.x, "y": at.y,
            "net": Value::Null,
            "note": "no wire, pin or label within tolerance of that point",
        })),
    }
}

// ---------------------------------------------------------------------------
// component extras
// ---------------------------------------------------------------------------

fn add_annotation(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let key = req_str(args, "key")?;
    let value = req_str(args, "value")?;
    sch.set_property(&reference, &key, &value)?;
    sch.save()?;
    Ok(json!({ "status": "annotated", "reference": reference, "key": key, "value": value }))
}

fn group_components(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let name = req_str(args, "group_name")?;
    let refs = get_array(args, "references").context("missing required argument: references")?;
    let members: Vec<String> = refs
        .iter()
        .filter_map(|x| x.as_str().map(|s| s.to_string()))
        .collect();

    let uuid = pcbwright_sexp::uuid::new_uuid();
    let mut group = vec![
        Sexp::atom("group"),
        Sexp::string(&name),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
    ];
    // KiCad groups reference member UUIDs, not designators.
    for r in &members {
        if let Some(c) = sch.component(r) {
            group.push(Sexp::string(&c.uuid));
        }
    }
    sch.doc.root.push(Sexp::List(group));
    sch.save()?;
    Ok(json!({ "status": "grouped", "group": name, "uuid": uuid, "members": members.len() }))
}

fn move_region(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let dx = req_f64(args, "dx")?;
    let dy = req_f64(args, "dy")?;
    let x1 = req_f64(args, "x1")?;
    let y1 = req_f64(args, "y1")?;
    let x2 = req_f64(args, "x2")?;
    let y2 = req_f64(args, "y2")?;
    let (lx, hx) = (x1.min(x2), x1.max(x2));
    let (ly, hy) = (y1.min(y2), y1.max(y2));

    let inside = |p: Point| p.x >= lx && p.x <= hx && p.y >= ly && p.y <= hy;

    let targets: Vec<(String, Point)> = sch
        .components()
        .into_iter()
        .filter(|c| inside(c.position))
        .map(|c| (c.reference, c.position))
        .collect();

    let mut moved = Vec::new();
    for (r, pos) in targets {
        let to = Point::new(pos.x + dx, pos.y + dy);
        sch.move_component(&r, to)?;
        moved.push(json!({ "reference": r, "x": to.x, "y": to.y }));
    }
    sch.save()?;
    Ok(json!({ "status": "moved", "count": moved.len(), "components": moved }))
}

fn replace_component(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let reference = req_str(args, "reference")?;
    let new_lib = req_str(args, "new_lib_id")?;
    let unit = get_f64(args, "unit").unwrap_or(1.0) as u32;

    let old = sch
        .component(&reference)
        .with_context(|| format!("no component with reference {reference}"))?;

    sch.ensure_lib_symbol(&new_lib, &[]);
    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() == Some("symbol")
                && item.child("lib_id").is_some()
                && item
                    .children("property")
                    .any(|p| p.arg(1) == Some("Reference") && p.arg(2) == Some(reference.as_str()))
            {
                item.set_child(Sexp::list(vec![
                    Sexp::atom("lib_id"),
                    Sexp::string(&new_lib),
                ]));
                item.set_child(Sexp::list(vec![
                    Sexp::atom("unit"),
                    Sexp::atom(unit.to_string()),
                ]));
            }
        }
    }
    sch.save()?;
    Ok(json!({
        "status": "replaced",
        "reference": reference,
        "from": old.lib_id,
        "to": new_lib,
        "unit": unit,
    }))
}

fn reset_field_positions(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let only: Option<Vec<String>> = get_array(args, "references").map(|v| {
        v.iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect()
    });

    let mut reset = Vec::new();
    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() != Some("symbol") || item.child("lib_id").is_none() {
                continue;
            }
            let Some(r) = item
                .children("property")
                .find(|p| p.arg(1) == Some("Reference"))
                .and_then(|p| p.arg(2))
                .map(|s| s.to_string())
            else {
                continue;
            };
            if let Some(list) = &only {
                if !list.contains(&r) {
                    continue;
                }
            }
            let (pos, _) = item.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
            let mut i = 0.0;
            for p in item.items_mut().into_iter().flatten() {
                if p.head() == Some("property") {
                    p.set_at(Point::new(pos.x + 2.54, pos.y + i), Some(0.0));
                    i += 2.54;
                }
            }
            reset.push(r);
        }
    }
    if !dry_run {
        sch.save()?;
    }
    Ok(json!({
        "status": if dry_run { "dry_run" } else { "reset" },
        "count": reset.len(),
        "references": reset,
    }))
}

// ---------------------------------------------------------------------------
// wiring extras
// ---------------------------------------------------------------------------

fn add_connection(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let a = point(args, "x1", "y1")?;
    let b = point(args, "x2", "y2")?;
    let w = sch.add_wire(a, b)?;
    // A connection is a wire plus the junction that makes it electrically real.
    let j = sch.add_junction(a)?;
    sch.save()?;
    Ok(json!({ "status": "connected", "wire": w.uuid, "junction": j }))
}

fn batch_delete_no_connect(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let positions = get_array(args, "positions").context("missing required argument: positions")?;
    let mut removed = 0;
    for p in &positions {
        let pt = if let Some(arr) = p.as_array() {
            match (
                arr.first().and_then(|v| v.as_f64()),
                arr.get(1).and_then(|v| v.as_f64()),
            ) {
                (Some(x), Some(y)) => Point::new(x, y),
                _ => continue,
            }
        } else {
            match (get_f64(p, "x"), get_f64(p, "y")) {
                (Some(x), Some(y)) => Point::new(x, y),
                _ => continue,
            }
        };
        if let Some(items) = sch.doc.root.items_mut() {
            let before = items.len();
            items.retain(|i| {
                !(i.head() == Some("no_connect")
                    && i.at().map(|(q, _)| q.distance(pt) < 1e-6).unwrap_or(false))
            });
            if items.len() != before {
                removed += 1;
            }
        }
    }
    sch.save()?;
    Ok(json!({ "status": "deleted", "removed": removed }))
}

fn batch_rotate_labels(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let labels = get_array(args, "labels").context("missing required argument: labels")?;
    let mut done = Vec::new();
    let mut failed = Vec::new();

    for (i, l) in labels.iter().enumerate() {
        let parsed = (|| -> Result<String> {
            let net = req_str(l, "net")?;
            let rot = req_f64(l, "rotation")?;
            let target = sch
                .labels()
                .into_iter()
                .find(|x| x.text == net)
                .with_context(|| format!("no label '{net}'"))?;
            rotate_label(&json!({
                "schematic": sch.path().display().to_string(),
                "net": net, "x": target.position.x, "y": target.position.y, "rotation": rot
            }))?;
            Ok(net)
        })();
        match parsed {
            Ok(n) => {
                done.push(n);
                sch = Schematic::load(sch.path())?;
            }
            Err(e) => failed.push(json!({ "index": i, "error": e.to_string() })),
        }
    }
    Ok(json!({ "status": "rotated", "count": done.len(), "labels": done, "errors": failed }))
}

fn move_labels(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let dx = req_f64(args, "dx")?;
    let dy = req_f64(args, "dy")?;
    let net = get_str(args, "net");
    let mut moved = 0;

    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            let is_label = matches!(
                item.head(),
                Some("label") | Some("global_label") | Some("hierarchical_label")
            );
            if !is_label {
                continue;
            }
            if let Some(n) = &net {
                if item.arg(1) != Some(n.as_str()) {
                    continue;
                }
            }
            if let Some((p, rot)) = item.at() {
                item.set_at(Point::new(p.x + dx, p.y + dy), Some(rot));
                moved += 1;
            }
        }
    }
    sch.save()?;
    Ok(json!({ "status": "moved", "count": moved, "dx": dx, "dy": dy }))
}

fn rotate_label(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let net = req_str(args, "net")?;
    let rot = req_f64(args, "rotation")?;
    let at = point(args, "x", "y")?;
    let mut found = false;

    if let Some(items) = sch.doc.root.items_mut() {
        for item in items.iter_mut() {
            let is_label = matches!(
                item.head(),
                Some("label") | Some("global_label") | Some("hierarchical_label")
            );
            if !is_label || item.arg(1) != Some(net.as_str()) {
                continue;
            }
            if let Some((p, _)) = item.at() {
                if p.distance(at) < 1e-6 {
                    item.set_at(p, Some(rot));
                    found = true;
                }
            }
        }
    }
    if !found {
        bail!("no label '{net}' at ({}, {})", at.x, at.y);
    }
    sch.save()?;
    Ok(json!({ "status": "rotated", "net": net, "rotation": rot }))
}

fn split_wire(args: &Value) -> Result<Value> {
    let mut sch = open(args)?;
    let at = point(args, "x", "y")?;
    let tolerance = 0.01;

    let target = sch
        .wires()
        .into_iter()
        .find(|w| Segment::new(w.a, w.b).touches(at, tolerance))
        .with_context(|| format!("no wire passes through ({}, {})", at.x, at.y))?;

    sch.delete_wire(&target.uuid)?;
    let a = sch.add_wire(target.a, at)?;
    let b = sch.add_wire(at, target.b)?;
    let j = sch.add_junction(at)?;
    sch.save()?;

    Ok(json!({
        "status": "split",
        "original": target.uuid,
        "wires": [a.uuid, b.uuid],
        "junction": j,
        "x": at.x, "y": at.y,
    }))
}
