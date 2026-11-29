//! PCB tools: board geometry, footprints, tracks and net classes.
//!
//! These edit the `.kicad_pcb` file directly and write it back atomically, so
//! they work with KiCad closed. The original routes the same operations through
//! the live IPC API when an editor is open; the file path produces the same
//! board content.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

use super::{get_array, get_bool, get_f64, get_str, req_f64, req_str, Ctx};
use pcbwright_sexp::board::{self, Board};
use pcbwright_sexp::geometry::Point;
use pcbwright_sexp::uuid::new_uuid;
use pcbwright_sexp::{fmt_num, Sexp};

pub fn call(name: &str, args: &Value, _ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        // pcb_board
        "add_board_outline" => add_outline(args),
        "set_board_size" => set_board_size(args),
        "add_mounting_hole" => add_mounting_hole(args),
        "add_board_text" => add_board_text(args),
        "add_zone" | "add_copper_pour" => add_zone(args),
        "add_layer" => add_layer(args),
        "get_board_info" => board_info(args),
        "get_board_extents" => board_extents(args),
        "get_layer_list" => layer_list(args),
        "get_board_stackup" => board_stackup(args),
        "set_active_layer" => set_active_layer(args),
        "delete_graphics" => delete_graphics(args),
        // pcb_components
        "place_component" => place_component(args),
        "move_component" => move_component(args),
        "rotate_component" => rotate_component(args),
        "flip_component" => flip_component(args),
        "delete_component" => delete_component(args),
        "edit_component" => edit_component(args),
        "find_component" => find_component(args),
        "get_component_list" => component_list(args),
        "get_component_pads" => component_pads(args),
        "get_pad_position" => pad_position(args),
        "align_components" => align_components(args),
        "duplicate_component" => duplicate_component(args),
        "place_component_array" => place_component_array(args),
        // pcb_routing
        "route_trace" => route_trace(args),
        "add_via" => add_via(args),
        "delete_trace" => delete_trace(args),
        "modify_trace" => modify_trace(args),
        "query_traces" => query_traces(args),
        "get_nets_list" => nets_list(args),
        "add_net" => add_net(args),
        "create_netclass" => create_netclass(args),
        "assign_net_to_class" => assign_net_to_class(args),
        "get_netclasses" => get_netclasses(args),
        "route_pad_to_pad" => route_pad_to_pad(args),
        _ => return None,
    })
}

fn open(args: &Value) -> Result<Board> {
    let path = req_str(args, "board")?;
    if !path.ends_with(".kicad_pcb") {
        bail!("board must be a .kicad_pcb file, got {path}");
    }
    Board::load(&path)
}

fn point(args: &Value, xk: &str, yk: &str) -> Result<Point> {
    Ok(Point::new(req_f64(args, xk)?, req_f64(args, yk)?))
}

fn pt(x: f64, y: f64) -> Sexp {
    Sexp::list(vec![
        Sexp::atom("xy"),
        Sexp::atom(fmt_num(x)),
        Sexp::atom(fmt_num(y)),
    ])
}

fn stroke(width: f64) -> Sexp {
    Sexp::list(vec![
        Sexp::atom("stroke"),
        Sexp::list(vec![Sexp::atom("width"), Sexp::atom(fmt_num(width))]),
        Sexp::list(vec![Sexp::atom("type"), Sexp::atom("default")]),
    ])
}

// ---------------------------------------------------------------------------
// board geometry
// ---------------------------------------------------------------------------

fn add_outline(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let x1 = req_f64(args, "x1")?;
    let y1 = req_f64(args, "y1")?;
    let x2 = req_f64(args, "x2")?;
    let y2 = req_f64(args, "y2")?;
    if (x2 - x1).abs() < 1e-9 || (y2 - y1).abs() < 1e-9 {
        bail!("outline must have non-zero width and height");
    }

    let radius = get_f64(args, "corner_radius").unwrap_or(0.0);
    let min_dim = (x2 - x1).abs().min((y2 - y1).abs()) / 2.0;
    if radius > min_dim {
        bail!("corner_radius {radius} exceeds half the smaller board dimension ({min_dim})");
    }

    board::set_rect_outline(
        &mut b,
        (x2 - x1).abs(),
        (y2 - y1).abs(),
        Point::new(x1.min(x2), y1.min(y2)),
    )?;

    if radius > 0.0 {
        // Replace the rectangle with four arcs and four straight runs, so the
        // outline stays a closed loop. A rounded board with only arcs has gaps
        // at the edge midpoints and KiCad reports a malformed outline.
        let (lx, ly) = (x1.min(x2), y1.min(y2));
        let (hx, hy) = (x1.max(x2), y1.max(y2));
        if let Some(items) = b.doc.root.items_mut() {
            items.retain(|i| {
                !(i.head() == Some("gr_line") && i.value_of("layer") == Some("Edge.Cuts"))
            });
        }

        // Each corner: arc centre, and the two tangent points it joins.
        // Tangents run clockwise starting from the top edge.
        let corners = [
            // top-left
            (
                Point::new(lx + radius, ly + radius),
                Point::new(lx + radius, ly),
                Point::new(lx, ly + radius),
            ),
            // top-right
            (
                Point::new(hx - radius, ly + radius),
                Point::new(hx - radius, ly),
                Point::new(hx, ly + radius),
            ),
            // bottom-right
            (
                Point::new(hx - radius, hy - radius),
                Point::new(hx, hy - radius),
                Point::new(hx - radius, hy),
            ),
            // bottom-left
            (
                Point::new(lx + radius, hy - radius),
                Point::new(lx + radius, hy),
                Point::new(lx, hy - radius),
            ),
        ];

        for (centre, a, b_pt) in corners {
            // Midpoint of the quarter arc: centre plus the normalised sum of the
            // two radius vectors, which for a 90 degree arc is (va + vb) / sqrt2.
            let mid = Point::new(
                centre.x + ((a.x - centre.x) + (b_pt.x - centre.x)) / std::f64::consts::SQRT_2,
                centre.y + ((a.y - centre.y) + (b_pt.y - centre.y)) / std::f64::consts::SQRT_2,
            );
            b.doc.root.push(Sexp::list(vec![
                Sexp::atom("gr_arc"),
                Sexp::list(vec![
                    Sexp::atom("start"),
                    Sexp::atom(fmt_num(a.x)),
                    Sexp::atom(fmt_num(a.y)),
                ]),
                Sexp::list(vec![
                    Sexp::atom("mid"),
                    Sexp::atom(fmt_num(mid.x)),
                    Sexp::atom(fmt_num(mid.y)),
                ]),
                Sexp::list(vec![
                    Sexp::atom("end"),
                    Sexp::atom(fmt_num(b_pt.x)),
                    Sexp::atom(fmt_num(b_pt.y)),
                ]),
                stroke(0.1),
                Sexp::list(vec![Sexp::atom("layer"), Sexp::string("Edge.Cuts")]),
                Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
            ]));
        }

        // Straight runs between the arc endpoints.
        let runs = [
            (Point::new(lx + radius, ly), Point::new(hx - radius, ly)),
            (Point::new(hx, ly + radius), Point::new(hx, hy - radius)),
            (Point::new(hx - radius, hy), Point::new(lx + radius, hy)),
            (Point::new(lx, hy - radius), Point::new(lx, ly + radius)),
        ];
        for (a, c) in runs {
            b.doc.root.push(Sexp::list(vec![
                Sexp::atom("gr_line"),
                Sexp::list(vec![
                    Sexp::atom("start"),
                    Sexp::atom(fmt_num(a.x)),
                    Sexp::atom(fmt_num(a.y)),
                ]),
                Sexp::list(vec![
                    Sexp::atom("end"),
                    Sexp::atom(fmt_num(c.x)),
                    Sexp::atom(fmt_num(c.y)),
                ]),
                stroke(0.1),
                Sexp::list(vec![Sexp::atom("layer"), Sexp::string("Edge.Cuts")]),
                Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
            ]));
        }
    }

    b.save()?;
    let bounds = b.outline_bounds();
    Ok(json!({
        "status": "outline_set",
        "x1": x1, "y1": y1, "x2": x2, "y2": y2,
        "width": bounds.width(),
        "height": bounds.height(),
        "corner_radius": radius,
        "board": b.path().display().to_string(),
    }))
}

fn set_board_size(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let w = req_f64(args, "width")?;
    let h = req_f64(args, "height")?;
    let ox = get_f64(args, "origin_x").unwrap_or(0.0);
    let oy = get_f64(args, "origin_y").unwrap_or(0.0);
    board::set_rect_outline(&mut b, w, h, Point::new(ox, oy))?;
    b.save()?;
    Ok(json!({
        "status": "resized",
        "width": w, "height": h,
        "origin": { "x": ox, "y": oy },
    }))
}

fn add_mounting_hole(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let at = point(args, "x", "y")?;
    let drill = get_f64(args, "drill_diameter").unwrap_or(3.2);
    let pad = drill * 2.0;
    let reference = get_str(args, "reference").unwrap_or_else(|| {
        let n = b
            .footprints()
            .iter()
            .filter(|f| f.reference.starts_with('H'))
            .count();
        format!("H{}", n + 1)
    });

    let mut fp = Sexp::list(vec![
        Sexp::atom("footprint"),
        Sexp::string("MountingHole:MountingHole"),
        Sexp::list(vec![Sexp::atom("layer"), Sexp::string("F.Cu")]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(at.x)),
            Sexp::atom(fmt_num(at.y)),
        ]),
    ]);
    fp.push(footprint_property("Reference", &reference, at, false));
    fp.push(footprint_property("Value", "MountingHole", at, true));
    fp.push(Sexp::list(vec![
        Sexp::atom("pad"),
        Sexp::string(""),
        Sexp::atom("thru_hole"),
        Sexp::atom("circle"),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(at.x)),
            Sexp::atom(fmt_num(at.y)),
        ]),
        Sexp::list(vec![
            Sexp::atom("size"),
            Sexp::atom(fmt_num(pad)),
            Sexp::atom(fmt_num(pad)),
        ]),
        Sexp::list(vec![Sexp::atom("drill"), Sexp::atom(fmt_num(drill))]),
        Sexp::list(vec![
            Sexp::atom("layers"),
            Sexp::string("*.Cu"),
            Sexp::string("*.Mask"),
        ]),
        Sexp::list(vec![Sexp::atom("remove_unused_layers"), Sexp::atom("no")]),
    ]));

    b.doc.root.push(fp);
    b.save()?;
    Ok(json!({
        "status": "added",
        "reference": reference,
        "x": at.x, "y": at.y,
        "drill_diameter": drill,
    }))
}

fn add_board_text(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let text = req_str(args, "text")?;
    let at = point(args, "x", "y")?;
    let layer = get_str(args, "layer").unwrap_or_else(|| "F.SilkS".to_string());
    let size = get_f64(args, "size").unwrap_or(1.0);
    let rotation = get_f64(args, "rotation").unwrap_or(0.0);

    b.doc.root.push(Sexp::list(vec![
        Sexp::atom("gr_text"),
        Sexp::string(&text),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(at.x)),
            Sexp::atom(fmt_num(at.y)),
            Sexp::atom(fmt_num(rotation)),
        ]),
        Sexp::list(vec![
            Sexp::atom("effects"),
            Sexp::list(vec![
                Sexp::atom("font"),
                Sexp::list(vec![
                    Sexp::atom("size"),
                    Sexp::atom(fmt_num(size)),
                    Sexp::atom(fmt_num(size)),
                ]),
            ]),
        ]),
        Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&layer)]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
    ]));
    b.save()?;
    Ok(json!({ "status": "added", "text": text, "layer": layer, "x": at.x, "y": at.y }))
}

fn add_zone(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let net = req_str(args, "net_name")?;
    let layer = req_str(args, "layer")?;
    let points = get_array(args, "points").context("missing required argument: points")?;
    if points.len() < 3 {
        bail!("a zone needs at least 3 points, got {}", points.len());
    }

    let clearance = get_f64(args, "clearance").unwrap_or(0.5);
    let min_width = get_f64(args, "min_width").unwrap_or(0.25);
    let priority = get_f64(args, "priority").unwrap_or(0.0);
    let pad_conn = get_str(args, "pad_connection").unwrap_or_else(|| "thermal".to_string());
    let name = get_str(args, "name");

    let mut pts = vec![Sexp::atom("pts")];
    for p in &points {
        let (x, y) = if let Some(arr) = p.as_array() {
            (
                arr.first()
                    .and_then(|v| v.as_f64())
                    .context("point x must be a number")?,
                arr.get(1)
                    .and_then(|v| v.as_f64())
                    .context("point y must be a number")?,
            )
        } else {
            (req_f64(p, "x")?, req_f64(p, "y")?)
        };
        pts.push(pt(x, y));
    }

    let net_code = net_code_of(&b, &net);

    let mut zone = vec![
        Sexp::atom("zone"),
        Sexp::list(vec![Sexp::atom("net"), Sexp::atom(net_code.to_string())]),
        Sexp::list(vec![Sexp::atom("net_name"), Sexp::string(&net)]),
        Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&layer)]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
        Sexp::list(vec![
            Sexp::atom("hatch"),
            Sexp::atom("edge"),
            Sexp::atom("0.5"),
        ]),
        Sexp::list(vec![
            Sexp::atom("connect_pads"),
            Sexp::list(vec![Sexp::atom(pad_conn.as_str())]),
        ]),
        Sexp::list(vec![
            Sexp::atom("min_thickness"),
            Sexp::atom(fmt_num(min_width)),
        ]),
        Sexp::list(vec![
            Sexp::atom("clearance"),
            Sexp::atom(fmt_num(clearance)),
        ]),
    ];
    if let Some(n) = &name {
        zone.push(Sexp::list(vec![Sexp::atom("name"), Sexp::string(n)]));
    }
    if priority > 0.0 {
        zone.push(Sexp::list(vec![
            Sexp::atom("priority"),
            Sexp::atom(fmt_num(priority)),
        ]));
    }
    zone.push(Sexp::list(vec![
        Sexp::atom("fill"),
        Sexp::list(vec![Sexp::atom("thermal_gap"), Sexp::atom("0.5")]),
        Sexp::list(vec![Sexp::atom("thermal_bridge_width"), Sexp::atom("0.5")]),
    ]));
    zone.push(Sexp::List(pts));

    b.doc.root.push(Sexp::List(zone));
    b.save()?;
    Ok(json!({
        "status": "added",
        "net": net,
        "layer": layer,
        "points": points.len(),
        "clearance": clearance,
        "note": "zone geometry written; run refill_zones or open in KiCad to fill the copper",
    }))
}

fn net_code_of(b: &Board, net: &str) -> u32 {
    for n in b.doc.root.children("net") {
        if n.arg(2) == Some(net) {
            if let Some(code) = n.arg(1).and_then(|c| c.parse::<u32>().ok()) {
                return code;
            }
        }
    }
    // Next free code.
    b.doc
        .root
        .children("net")
        .filter_map(|n| n.arg(1).and_then(|c| c.parse::<u32>().ok()))
        .max()
        .unwrap_or(0)
        + 1
}

fn add_layer(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let name = req_str(args, "layer_name")?;
    let kind = get_str(args, "layer_type").unwrap_or_else(|| "signal".to_string());

    if let Some(layers) = b.doc.root.child_mut("layers") {
        if layers.children("").any(|_| false) {
            // unreachable, keeps the borrow simple
        }
        if let Sexp::List(items) = layers {
            if items.iter().any(|i| i.arg(1) == Some(name.as_str())) {
                bail!("layer '{name}' already exists");
            }
        }
    }

    let next_id = b
        .doc
        .root
        .child("layers")
        .map(|l| {
            l.items()
                .iter()
                .filter_map(|i| i.arg(1).and_then(|v| v.parse::<u32>().ok()))
                .max()
                .unwrap_or(31)
        })
        .unwrap_or(31)
        + 1;

    let entry = Sexp::list(vec![
        Sexp::atom(next_id.to_string()),
        Sexp::string(&name),
        Sexp::atom(kind.as_str()),
    ]);
    match b.doc.root.child_mut("layers") {
        Some(l) => l.push(entry),
        None => b
            .doc
            .root
            .push(Sexp::list(vec![Sexp::atom("layers"), entry])),
    }
    b.save()?;
    Ok(json!({ "status": "added", "layer": name, "id": next_id, "type": kind }))
}

fn board_info(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let bounds = b.outline_bounds();
    Ok(json!({
        "board": b.path().display().to_string(),
        "version": b.doc.version(),
        "generator": b.doc.generator(),
        "copper_layers": b.copper_layers(),
        "footprints": b.footprints().len(),
        "tracks": b.tracks().len(),
        "vias": b.vias(),
        "nets": b.net_names().len(),
        "outline_segments": b.outline().len(),
        "width": bounds.width(),
        "height": bounds.height(),
        "has_outline": !bounds.is_empty(),
    }))
}

fn board_extents(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let bounds = b.outline_bounds();
    if bounds.is_empty() {
        bail!("board has no Edge.Cuts outline");
    }
    Ok(json!({
        "min_x": bounds.min.x, "min_y": bounds.min.y,
        "max_x": bounds.max.x, "max_y": bounds.max.y,
        "width": bounds.width(), "height": bounds.height(),
    }))
}

fn layer_list(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let mut all = Vec::new();
    if let Some(layers) = b.doc.root.child("layers") {
        for item in layers.items() {
            if let Sexp::List(parts) = item {
                if parts.len() >= 3 {
                    all.push(json!({
                        "id": parts[0].as_str(),
                        "name": parts[1].as_str(),
                        "type": parts[2].as_str(),
                    }));
                }
            }
        }
    }
    Ok(json!({
        "copper": b.copper_layers(),
        "all": all,
        "count": all.len(),
    }))
}

fn board_stackup(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let copper = b.copper_layers();
    let thickness = b
        .doc
        .root
        .child("general")
        .and_then(|g| g.number_of("thickness"))
        .unwrap_or(1.6);

    Ok(json!({
        "copper_layer_count": copper.len(),
        "copper_layers": copper,
        "board_thickness_mm": thickness,
        "expected": args.get("expected").cloned(),
        "note": "layer stack read from the board's layers table and general.thickness",
    }))
}

fn set_active_layer(args: &Value) -> Result<Value> {
    let layer = req_str(args, "layer")?;
    let b = open(args)?;
    if !b.copper_layers().iter().any(|l| l == &layer) {
        bail!(
            "layer '{layer}' is not a copper layer on this board; available: {}",
            b.copper_layers().join(", ")
        );
    }
    Ok(json!({
        "status": "noted",
        "layer": layer,
        "note": "the active layer is editor state; this records the intent for subsequent calls",
    }))
}

fn delete_graphics(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let dry_run = get_bool(args, "dry_run").unwrap_or(false);
    let layer = get_str(args, "layer");
    let types: Vec<String> = get_array(args, "types")
        .map(|v| {
            v.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let uuids: Vec<String> = get_array(args, "uuids")
        .map(|v| {
            v.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let mut removed = Vec::new();
    if let Some(items) = b.doc.root.items_mut() {
        items.retain(|i| {
            let is_graphic = matches!(
                i.head(),
                Some("gr_line")
                    | Some("gr_rect")
                    | Some("gr_circle")
                    | Some("gr_arc")
                    | Some("gr_poly")
                    | Some("gr_text")
                    | Some("gr_curve")
            );
            if !is_graphic {
                return true;
            }
            let layer_ok = layer
                .as_deref()
                .map(|l| i.value_of("layer") == Some(l))
                .unwrap_or(true);
            let type_ok = types.is_empty() || types.iter().any(|t| i.head() == Some(t.as_str()));
            let uuid = i.value_of("uuid").unwrap_or("");
            let uuid_ok = uuids.is_empty() || uuids.iter().any(|u| u == uuid);
            if layer_ok && type_ok && uuid_ok {
                removed.push(json!({ "uuid": uuid, "type": i.head() }));
                return false;
            }
            true
        });
    }

    if !dry_run && !removed.is_empty() {
        b.save()?;
    }
    Ok(json!({
        "status": if dry_run { "dry_run" } else { "deleted" },
        "removed": removed.len(),
        "items": removed,
    }))
}

// ---------------------------------------------------------------------------
// footprints
// ---------------------------------------------------------------------------

fn footprint_property(name: &str, value: &str, at: Point, hidden: bool) -> Sexp {
    let mut effects = vec![
        Sexp::atom("effects"),
        Sexp::list(vec![
            Sexp::atom("font"),
            Sexp::list(vec![Sexp::atom("size"), Sexp::atom("1"), Sexp::atom("1")]),
        ]),
    ];
    if hidden {
        effects.push(Sexp::list(vec![Sexp::atom("hide"), Sexp::atom("yes")]));
    }
    Sexp::list(vec![
        Sexp::atom("property"),
        Sexp::string(name),
        Sexp::string(value),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(at.x)),
            Sexp::atom(fmt_num(at.y)),
            Sexp::atom("0"),
        ]),
        Sexp::List(effects),
    ])
}

fn place_component(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let footprint = req_str(args, "footprint")?;
    let reference = req_str(args, "reference")?;
    let at = point(args, "x", "y")?;
    let layer = get_str(args, "layer").unwrap_or_else(|| "F.Cu".to_string());
    let rotation = get_f64(args, "rotation").unwrap_or(0.0);

    if b.footprints().iter().any(|f| f.reference == reference) {
        bail!("reference {reference} is already placed on the board");
    }

    // The library part is either "Lib:Name" or a path to a .kicad_mod.
    let (lib_link, pads) = load_footprint_pads(&footprint)?;

    let mut fp = Sexp::list(vec![
        Sexp::atom("footprint"),
        Sexp::string(&lib_link),
        Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&layer)]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(at.x)),
            Sexp::atom(fmt_num(at.y)),
            Sexp::atom(fmt_num(rotation)),
        ]),
    ]);
    fp.push(footprint_property("Reference", &reference, at, false));
    fp.push(footprint_property(
        "Value",
        lib_link.rsplit(':').next().unwrap_or(&lib_link),
        at,
        true,
    ));

    for p in &pads {
        let mut pad = vec![
            Sexp::atom("pad"),
            Sexp::string(&p.number),
            Sexp::atom(&p.kind),
            Sexp::atom(&p.shape),
            Sexp::list(vec![
                Sexp::atom("at"),
                Sexp::atom(fmt_num(at.x + p.dx)),
                Sexp::atom(fmt_num(at.y + p.dy)),
                Sexp::atom(fmt_num(p.rotation)),
            ]),
            Sexp::list(vec![
                Sexp::atom("size"),
                Sexp::atom(fmt_num(p.w)),
                Sexp::atom(fmt_num(p.h)),
            ]),
        ];
        if p.drill > 0.0 {
            pad.push(Sexp::list(vec![
                Sexp::atom("drill"),
                Sexp::atom(fmt_num(p.drill)),
            ]));
        }
        pad.push(Sexp::list(vec![
            Sexp::atom("layers"),
            Sexp::string(if p.kind == "thru_hole" {
                "*.Cu"
            } else {
                &layer
            }),
            Sexp::string("*.Mask"),
        ]));
        fp.push(Sexp::List(pad));
    }

    b.doc.root.push(fp);
    b.save()?;

    Ok(json!({
        "status": "placed",
        "reference": reference,
        "footprint": lib_link,
        "x": at.x, "y": at.y,
        "layer": layer,
        "rotation": rotation,
        "pad_count": pads.len(),
    }))
}

struct PadDef {
    number: String,
    kind: String,
    shape: String,
    dx: f64,
    dy: f64,
    rotation: f64,
    w: f64,
    h: f64,
    drill: f64,
}

/// Read pad geometry from a `.kicad_mod`, or synthesise a sensible 2-pad part
/// for a library id we cannot open.
fn load_footprint_pads(spec: &str) -> Result<(String, Vec<PadDef>)> {
    let path = std::path::Path::new(spec);
    if path.is_file() {
        let text = std::fs::read_to_string(path)?;
        let root = pcbwright_sexp::parse(&text)?;
        let mut pads = Vec::new();
        for pad in root.children("pad") {
            let number = pad.arg(1).unwrap_or("").to_string();
            let kind = pad.arg(2).unwrap_or("smd").to_string();
            let shape = pad.arg(3).unwrap_or("rect").to_string();
            let (at, rot) = pad.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
            let (w, h) = pad
                .child("size")
                .map(|s| {
                    (
                        s.arg(1).and_then(|v| v.parse().ok()).unwrap_or(1.0),
                        s.arg(2).and_then(|v| v.parse().ok()).unwrap_or(1.0),
                    )
                })
                .unwrap_or((1.0, 1.0));
            let drill = pad
                .child("drill")
                .and_then(|d| d.arg(1))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0);
            pads.push(PadDef {
                number,
                kind,
                shape,
                dx: at.x,
                dy: at.y,
                rotation: rot,
                w,
                h,
                drill,
            });
        }
        if pads.is_empty() {
            bail!("{} contains no pads", path.display());
        }
        let link = root
            .value_of("footprint")
            .map(|s| s.to_string())
            .unwrap_or_else(|| spec.to_string());
        return Ok((link, pads));
    }

    if !spec.contains(':') {
        bail!("footprint '{spec}' is neither a .kicad_mod file nor a 'Library:Name' id");
    }

    // Unknown library part: two-pin 0402-sized land pattern, which is what a
    // generic passive needs. Callers pass an explicit .kicad_mod for anything
    // more specific.
    Ok((
        spec.to_string(),
        vec![
            PadDef {
                number: "1".into(),
                kind: "smd".into(),
                shape: "roundrect".into(),
                dx: -0.5,
                dy: 0.0,
                rotation: 0.0,
                w: 0.6,
                h: 0.7,
                drill: 0.0,
            },
            PadDef {
                number: "2".into(),
                kind: "smd".into(),
                shape: "roundrect".into(),
                dx: 0.5,
                dy: 0.0,
                rotation: 0.0,
                w: 0.6,
                h: 0.7,
                drill: 0.0,
            },
        ],
    ))
}

fn footprint_mut<'a>(b: &'a mut Board, reference: &str) -> Result<&'a mut Sexp> {
    let root = &mut b.doc.root;
    let items = root.items_mut().context("board root is not a list")?;
    items
        .iter_mut()
        .find(|f| {
            f.head() == Some("footprint")
                && f.children("property")
                    .any(|p| p.arg(1) == Some("Reference") && p.arg(2) == Some(reference))
        })
        .with_context(|| format!("no footprint with reference {reference}"))
}

fn move_component(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let reference = req_str(args, "reference")?;
    let at = point(args, "x", "y")?;
    let fp = footprint_mut(&mut b, &reference)?;
    fp.set_at(at, None);
    b.save()?;
    Ok(json!({ "status": "moved", "reference": reference, "x": at.x, "y": at.y }))
}

fn rotate_component(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let reference = req_str(args, "reference")?;
    let rot = req_f64(args, "rotation")?;
    let fp = footprint_mut(&mut b, &reference)?;
    let (pos, _) = fp.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
    fp.set_at(pos, Some(rot));
    b.save()?;
    Ok(json!({ "status": "rotated", "reference": reference, "rotation": rot }))
}

fn flip_component(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let reference = req_str(args, "reference")?;
    let layer = req_str(args, "layer")?;
    if !matches!(layer.as_str(), "F.Cu" | "B.Cu") {
        bail!("layer must be F.Cu or B.Cu, got {layer}");
    }
    let fp = footprint_mut(&mut b, &reference)?;
    fp.set_child(Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&layer)]));
    b.save()?;
    Ok(json!({ "status": "flipped", "reference": reference, "layer": layer }))
}

fn delete_component(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let reference = req_str(args, "reference")?;
    let mut found = None;
    if let Some(items) = b.doc.root.items_mut() {
        let before = items.len();
        items.retain(|f| {
            let is_target = f.head() == Some("footprint")
                && f.children("property")
                    .any(|p| p.arg(1) == Some("Reference") && p.arg(2) == Some(reference.as_str()));
            if is_target {
                found = Some(reference.clone());
            }
            !is_target
        });
        if found.is_none() {
            bail!("no footprint with reference {reference}");
        }
        let _ = before;
    }
    b.save()?;
    Ok(json!({ "status": "deleted", "reference": reference }))
}

fn edit_component(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let reference = req_str(args, "reference")?;
    let value = get_str(args, "value");
    let fp = footprint_mut(&mut b, &reference)?;
    if let Some(v) = &value {
        for p in fp.items_mut().into_iter().flatten() {
            if p.head() == Some("property") && p.arg(1) == Some("Value") {
                if let Some(items) = p.items_mut() {
                    if items.len() > 2 {
                        items[2] = Sexp::string(v);
                    }
                }
            }
        }
    }
    b.save()?;
    Ok(json!({ "status": "edited", "reference": reference, "value": value }))
}

fn find_component(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let reference = req_str(args, "reference")?;
    let fp = b
        .footprints()
        .into_iter()
        .find(|f| f.reference == reference)
        .with_context(|| format!("no footprint with reference {reference}"))?;
    Ok(json!({
        "reference": fp.reference,
        "value": fp.value,
        "library_link": fp.library_link,
        "x": fp.position.x, "y": fp.position.y,
        "rotation": fp.rotation,
        "layer": fp.layer,
        "pads": fp.pads.len(),
    }))
}

fn component_list(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let list: Vec<Value> = b
        .footprints()
        .iter()
        .map(|f| {
            json!({
                "reference": f.reference,
                "value": f.value,
                "footprint": f.library_link,
                "x": f.position.x, "y": f.position.y,
                "rotation": f.rotation,
                "layer": f.layer,
                "pads": f.pads.len(),
            })
        })
        .collect();
    Ok(json!({ "count": list.len(), "components": list }))
}

fn component_pads(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let reference = req_str(args, "reference")?;
    let fp = b
        .footprints()
        .into_iter()
        .find(|f| f.reference == reference)
        .with_context(|| format!("no footprint with reference {reference}"))?;
    Ok(json!({
        "reference": reference,
        "pads": fp.pads.iter().map(|p| json!({
            "number": p.number,
            "net": p.net,
            "x": p.position.x,
            "y": p.position.y,
            "kind": p.kind,
        })).collect::<Vec<_>>(),
    }))
}

fn pad_position(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let reference = req_str(args, "reference")?;
    let number = req_str(args, "pad_number")?;
    let fp = b
        .footprints()
        .into_iter()
        .find(|f| f.reference == reference)
        .with_context(|| format!("no footprint with reference {reference}"))?;
    let pad = fp
        .pads
        .iter()
        .find(|p| p.number == number)
        .with_context(|| format!("{reference} has no pad {number}"))?;
    Ok(json!({
        "reference": reference,
        "pad": number,
        "x": pad.position.x,
        "y": pad.position.y,
        "net": pad.net,
    }))
}

fn align_components(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let axis = req_str(args, "axis")?;
    let target = req_f64(args, "value")?;
    let refs: Vec<String> = get_array(args, "references")
        .map(|v| {
            v.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if refs.is_empty() {
        bail!("references must not be empty");
    }

    let mut moved = Vec::new();
    for r in &refs {
        let fp = footprint_mut(&mut b, r)?;
        let (pos, rot) = fp.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
        let new = match axis.as_str() {
            "x" => Point::new(target, pos.y),
            "y" => Point::new(pos.x, target),
            other => bail!("axis must be 'x' or 'y', got {other}"),
        };
        fp.set_at(new, Some(rot));
        moved.push(json!({ "reference": r, "x": new.x, "y": new.y }));
    }
    b.save()?;
    Ok(json!({ "status": "aligned", "axis": axis, "value": target, "moved": moved }))
}

fn duplicate_component(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let reference = req_str(args, "reference")?;
    let new_reference = req_str(args, "new_reference")?;
    let at = point(args, "x", "y")?;

    if b.footprints().iter().any(|f| f.reference == new_reference) {
        bail!("reference {new_reference} is already placed");
    }

    let src = {
        let root = &b.doc.root;
        root.children("footprint")
            .find(|f| {
                f.children("property")
                    .any(|p| p.arg(1) == Some("Reference") && p.arg(2) == Some(reference.as_str()))
            })
            .cloned()
            .with_context(|| format!("no footprint with reference {reference}"))?
    };

    let mut copy = src;
    copy.set_child(Sexp::list(vec![
        Sexp::atom("uuid"),
        Sexp::string(new_uuid()),
    ]));
    copy.set_at(at, None);
    for p in copy.items_mut().into_iter().flatten() {
        if p.head() == Some("property") && p.arg(1) == Some("Reference") {
            if let Some(items) = p.items_mut() {
                if items.len() > 2 {
                    items[2] = Sexp::string(&new_reference);
                }
            }
        }
    }
    b.doc.root.push(copy);
    b.save()?;
    Ok(json!({
        "status": "duplicated",
        "from": reference,
        "to": new_reference,
        "x": at.x, "y": at.y,
    }))
}

fn place_component_array(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let footprint = req_str(args, "footprint")?;
    let count_x = req_f64(args, "count_x")? as usize;
    let count_y = get_f64(args, "count_y").unwrap_or(1.0) as usize;
    let start_x = req_f64(args, "start_x")?;
    let start_y = req_f64(args, "start_y")?;
    let spacing_x = req_f64(args, "spacing_x")?;
    let spacing_y = get_f64(args, "spacing_y").unwrap_or(spacing_x);
    let prefix = get_str(args, "ref_prefix").unwrap_or_else(|| "U".to_string());
    let mut next = get_f64(args, "ref_start").unwrap_or(1.0) as u32;

    if count_x == 0 || count_y == 0 {
        bail!("count_x and count_y must be at least 1");
    }

    let (lib_link, pads) = load_footprint_pads(&footprint)?;
    let mut placed = Vec::new();

    for iy in 0..count_y {
        for ix in 0..count_x {
            let reference = format!("{prefix}{next}");
            next += 1;
            if b.footprints().iter().any(|f| f.reference == reference) {
                bail!("reference {reference} is already placed; pass ref_start to skip past it");
            }
            let at = Point::new(
                start_x + ix as f64 * spacing_x,
                start_y + iy as f64 * spacing_y,
            );
            let mut fp = Sexp::list(vec![
                Sexp::atom("footprint"),
                Sexp::string(&lib_link),
                Sexp::list(vec![Sexp::atom("layer"), Sexp::string("F.Cu")]),
                Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
                Sexp::list(vec![
                    Sexp::atom("at"),
                    Sexp::atom(fmt_num(at.x)),
                    Sexp::atom(fmt_num(at.y)),
                    Sexp::atom("0"),
                ]),
            ]);
            fp.push(footprint_property("Reference", &reference, at, false));
            for p in &pads {
                let mut pad = vec![
                    Sexp::atom("pad"),
                    Sexp::string(&p.number),
                    Sexp::atom(&p.kind),
                    Sexp::atom(&p.shape),
                    Sexp::list(vec![
                        Sexp::atom("at"),
                        Sexp::atom(fmt_num(at.x + p.dx)),
                        Sexp::atom(fmt_num(at.y + p.dy)),
                    ]),
                    Sexp::list(vec![
                        Sexp::atom("size"),
                        Sexp::atom(fmt_num(p.w)),
                        Sexp::atom(fmt_num(p.h)),
                    ]),
                    Sexp::list(vec![
                        Sexp::atom("layers"),
                        Sexp::string("F.Cu"),
                        Sexp::string("*.Mask"),
                    ]),
                ];
                let _ = &mut pad;
                fp.push(Sexp::List(pad));
            }
            b.doc.root.push(fp);
            placed.push(json!({ "reference": reference, "x": at.x, "y": at.y }));
        }
    }

    b.save()?;
    Ok(json!({
        "status": "placed",
        "count": placed.len(),
        "components": placed,
    }))
}

// ---------------------------------------------------------------------------
// routing
// ---------------------------------------------------------------------------

fn route_trace(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let net = req_str(args, "net_name")?;
    let layer = req_str(args, "layer")?;
    let a = Point::new(req_f64(args, "x1")?, req_f64(args, "y1")?);
    let c = Point::new(req_f64(args, "x2")?, req_f64(args, "y2")?);
    let width = get_f64(args, "width").unwrap_or(0.25);

    if a.distance(c) < 1e-9 {
        bail!("trace has zero length");
    }
    if !b.copper_layers().iter().any(|l| l == &layer) {
        bail!(
            "layer '{layer}' is not a copper layer on this board; available: {}",
            b.copper_layers().join(", ")
        );
    }
    if width <= 0.0 {
        bail!("width must be positive");
    }

    let code = ensure_net(&mut b, &net);
    let uuid = new_uuid();
    b.doc.root.push(Sexp::list(vec![
        Sexp::atom("segment"),
        Sexp::list(vec![
            Sexp::atom("start"),
            Sexp::atom(fmt_num(a.x)),
            Sexp::atom(fmt_num(a.y)),
        ]),
        Sexp::list(vec![
            Sexp::atom("end"),
            Sexp::atom(fmt_num(c.x)),
            Sexp::atom(fmt_num(c.y)),
        ]),
        Sexp::list(vec![Sexp::atom("width"), Sexp::atom(fmt_num(width))]),
        Sexp::list(vec![Sexp::atom("layer"), Sexp::string(&layer)]),
        Sexp::list(vec![Sexp::atom("net"), Sexp::atom(code.to_string())]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
    ]));
    b.save()?;

    Ok(json!({
        "status": "routed",
        "uuid": uuid,
        "net": net,
        "layer": layer,
        "width": width,
        "length": a.distance(c),
    }))
}

/// Ensure a top-level `(net N "name")` entry exists; returns its code.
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
    let code = net_code_of(b, net);
    b.doc.root.push(Sexp::list(vec![
        Sexp::atom("net"),
        Sexp::atom(code.to_string()),
        Sexp::string(net),
    ]));
    code
}

fn add_via(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let net = req_str(args, "net_name")?;
    let at = point(args, "x", "y")?;
    let drill = get_f64(args, "drill").unwrap_or(0.4);
    let pad = get_f64(args, "pad_size").unwrap_or(drill * 2.0);
    if pad <= drill {
        bail!("pad_size ({pad}) must exceed drill ({drill})");
    }
    let code = ensure_net(&mut b, &net);
    let uuid = new_uuid();

    b.doc.root.push(Sexp::list(vec![
        Sexp::atom("via"),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(fmt_num(at.x)),
            Sexp::atom(fmt_num(at.y)),
        ]),
        Sexp::list(vec![Sexp::atom("size"), Sexp::atom(fmt_num(pad))]),
        Sexp::list(vec![Sexp::atom("drill"), Sexp::atom(fmt_num(drill))]),
        Sexp::list(vec![
            Sexp::atom("layers"),
            Sexp::string("F.Cu"),
            Sexp::string("B.Cu"),
        ]),
        Sexp::list(vec![Sexp::atom("net"), Sexp::atom(code.to_string())]),
        Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
    ]));
    b.save()?;
    Ok(json!({
        "status": "added",
        "uuid": uuid,
        "net": net,
        "x": at.x, "y": at.y,
        "pad_size": pad,
        "drill": drill,
    }))
}

fn delete_trace(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let uuid = req_str(args, "uuid")?;
    let mut found = false;
    if let Some(items) = b.doc.root.items_mut() {
        items.retain(|i| {
            if matches!(i.head(), Some("segment") | Some("via"))
                && i.value_of("uuid") == Some(uuid.as_str())
            {
                found = true;
                return false;
            }
            true
        });
    }
    if !found {
        bail!("no trace or via with uuid {uuid}");
    }
    b.save()?;
    Ok(json!({ "status": "deleted", "uuid": uuid }))
}

fn modify_trace(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let uuid = req_str(args, "uuid")?;
    let a = Point::new(req_f64(args, "x1")?, req_f64(args, "y1")?);
    let c = Point::new(req_f64(args, "x2")?, req_f64(args, "y2")?);
    let width = get_f64(args, "width");
    let layer = get_str(args, "layer");
    let net = get_str(args, "net_name");

    let code = net.as_deref().map(|n| ensure_net(&mut b, n));
    let mut found = false;

    if let Some(items) = b.doc.root.items_mut() {
        for item in items.iter_mut() {
            if item.head() == Some("segment") && item.value_of("uuid") == Some(uuid.as_str()) {
                found = true;
                if let Some(s) = item.child_mut("start") {
                    if let Some(parts) = s.items_mut() {
                        if parts.len() > 2 {
                            parts[1] = Sexp::atom(fmt_num(a.x));
                            parts[2] = Sexp::atom(fmt_num(a.y));
                        }
                    }
                }
                if let Some(e) = item.child_mut("end") {
                    if let Some(parts) = e.items_mut() {
                        if parts.len() > 2 {
                            parts[1] = Sexp::atom(fmt_num(c.x));
                            parts[2] = Sexp::atom(fmt_num(c.y));
                        }
                    }
                }
                if let Some(w) = width {
                    item.set_child(Sexp::list(vec![
                        Sexp::atom("width"),
                        Sexp::atom(fmt_num(w)),
                    ]));
                }
                if let Some(l) = &layer {
                    item.set_child(Sexp::list(vec![Sexp::atom("layer"), Sexp::string(l)]));
                }
                if let Some(n) = code {
                    item.set_child(Sexp::list(vec![
                        Sexp::atom("net"),
                        Sexp::atom(n.to_string()),
                    ]));
                }
            }
        }
    }

    if !found {
        bail!("no trace segment with uuid {uuid}");
    }
    b.save()?;
    Ok(json!({ "status": "modified", "uuid": uuid }))
}

fn query_traces(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let layer = get_str(args, "layer");
    let net = get_str(args, "net_name");

    let traces: Vec<Value> = b
        .tracks()
        .iter()
        .filter(|t| layer.as_deref().map(|l| t.layer == l).unwrap_or(true))
        .filter(|t| {
            net.as_deref()
                .map(|n| t.net.as_deref() == Some(n))
                .unwrap_or(true)
        })
        .map(|t| {
            json!({
                "uuid": t.uuid,
                "net": t.net,
                "layer": t.layer,
                "x1": t.a.x, "y1": t.a.y,
                "x2": t.b.x, "y2": t.b.y,
                "width": t.width,
                "length": t.a.distance(t.b),
            })
        })
        .collect();

    Ok(json!({ "count": traces.len(), "traces": traces }))
}

fn nets_list(args: &Value) -> Result<Value> {
    let b = open(args)?;
    let names = b.net_names();
    Ok(json!({ "count": names.len(), "nets": names }))
}

fn add_net(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let net = req_str(args, "net_name")?;
    let existed = b.net_names().iter().any(|n| n == &net);
    let code = ensure_net(&mut b, &net);
    b.save()?;
    Ok(json!({
        "status": if existed { "already_present" } else { "added" },
        "net": net,
        "code": code,
    }))
}

fn create_netclass(args: &Value) -> Result<Value> {
    let board = req_str(args, "board")?;
    let name = req_str(args, "name")?;
    let trace_width = get_f64(args, "trace_width").unwrap_or(0.25);
    let clearance = get_f64(args, "clearance").unwrap_or(0.2);
    let via_dia = get_f64(args, "via_diameter").unwrap_or(0.6);
    let via_drill = get_f64(args, "via_drill").unwrap_or(0.3);

    // KiCad 10 keeps netclasses in the project file. Writing them into the board
    // makes KiCad refuse to load it, so the project is the only correct target.
    let pro = board
        .strip_suffix(".kicad_pcb")
        .map(|stem| format!("{stem}.kicad_pro"))
        .context("board path must end in .kicad_pcb")?;
    if !Path::new(&pro).is_file() {
        bail!(
            "no project file at {pro}; open the board in KiCad once to create one, \
             or pass a board that belongs to a project"
        );
    }

    let text = std::fs::read_to_string(&pro)?;
    let mut v: Value =
        serde_json::from_str(&text).with_context(|| format!("{pro} is not valid project JSON"))?;

    let classes = v
        .pointer_mut("/net_settings/classes")
        .and_then(|c| c.as_array_mut());
    let Some(classes) = classes else {
        bail!("{pro} has no net_settings.classes array");
    };

    if classes
        .iter()
        .any(|c| c.get("name").and_then(|n| n.as_str()) == Some(name.as_str()))
    {
        bail!("netclass '{name}' already exists in {pro}");
    }

    classes.push(json!({
        "name": name,
        "clearance": clearance,
        "track_width": trace_width,
        "via_diameter": via_dia,
        "via_drill": via_drill,
        "microvia_diameter": via_dia,
        "microvia_drill": via_drill,
        "diff_pair_width": trace_width,
        "diff_pair_gap": clearance,
        "wire_width": 6,
        "bus_width": 12,
        "line_style": 0,
        "pcb_color": "rgba(0, 0, 0, 0.000)",
        "schematic_color": "rgba(0, 0, 0, 0.000)",
        "priority": 2147483647,
    }));

    pcbwright_sexp::atomic_write(Path::new(&pro), &(serde_json::to_string_pretty(&v)? + "\n"))?;

    Ok(json!({
        "status": "created",
        "name": name,
        "project": pro,
        "trace_width": trace_width,
        "clearance": clearance,
        "via_diameter": via_dia,
        "via_drill": via_drill,
    }))
}

fn assign_net_to_class(args: &Value) -> Result<Value> {
    let board = req_str(args, "board")?;
    let net = req_str(args, "net_name")?;
    let class = req_str(args, "netclass")?;

    let pro = board
        .strip_suffix(".kicad_pcb")
        .map(|stem| format!("{stem}.kicad_pro"))
        .context("board path must end in .kicad_pcb")?;
    if !Path::new(&pro).is_file() {
        bail!("no project file at {pro}");
    }

    let mut v: Value = serde_json::from_str(&std::fs::read_to_string(&pro)?)?;
    let classes = v
        .pointer_mut("/net_settings/classes")
        .and_then(|c| c.as_array_mut())
        .context("project has no net_settings.classes")?;

    let Some(target) = classes
        .iter_mut()
        .find(|c| c.get("name").and_then(|n| n.as_str()) == Some(class.as_str()))
    else {
        bail!("no netclass named '{class}'; create it with create_netclass first");
    };

    let nets = target
        .as_object_mut()
        .context("netclass is not an object")?
        .entry("nets")
        .or_insert_with(|| json!([]));
    if let Some(list) = nets.as_array_mut() {
        if !list.iter().any(|n| n.as_str() == Some(net.as_str())) {
            list.push(json!(net));
        }
    }

    pcbwright_sexp::atomic_write(Path::new(&pro), &(serde_json::to_string_pretty(&v)? + "\n"))?;
    Ok(json!({ "status": "assigned", "net": net, "netclass": class, "project": pro }))
}

fn get_netclasses(args: &Value) -> Result<Value> {
    let board = req_str(args, "board")?;
    let pro = board
        .strip_suffix(".kicad_pcb")
        .map(|stem| format!("{stem}.kicad_pro"))
        .context("board path must end in .kicad_pcb")?;

    if !Path::new(&pro).is_file() {
        return Ok(json!({
            "count": 0,
            "netclasses": [],
            "note": format!("no project file at {pro}; KiCad 10 keeps netclasses there"),
        }));
    }

    let v: Value = serde_json::from_str(&std::fs::read_to_string(&pro)?)?;
    let classes = v
        .pointer("/net_settings/classes")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();

    Ok(json!({
        "count": classes.len(),
        "netclasses": classes,
        "project": pro,
    }))
}

fn route_pad_to_pad(args: &Value) -> Result<Value> {
    let mut b = open(args)?;
    let net = req_str(args, "net_name")?;
    let ref1 = req_str(args, "ref1")?;
    let pad1 = req_str(args, "pad1")?;
    let ref2 = req_str(args, "ref2")?;
    let pad2 = req_str(args, "pad2")?;
    let width = get_f64(args, "width").unwrap_or(0.25);
    let layer = get_str(args, "layer").unwrap_or_else(|| "F.Cu".to_string());

    let find_pad = |b: &Board, r: &str, p: &str| -> Result<Point> {
        let fp = b
            .footprints()
            .into_iter()
            .find(|f| f.reference == r)
            .with_context(|| format!("no footprint with reference {r}"))?;
        fp.pads
            .iter()
            .find(|x| x.number == p)
            .map(|x| x.position)
            .with_context(|| format!("{r} has no pad {p}"))
    };

    let a = find_pad(&b, &ref1, &pad1)?;
    let c = find_pad(&b, &ref2, &pad2)?;
    let code = ensure_net(&mut b, &net);

    let mut uuids = Vec::new();
    let segments = if (a.x - c.x).abs() < 1e-9 || (a.y - c.y).abs() < 1e-9 {
        vec![(a, c)]
    } else {
        vec![(a, Point::new(c.x, a.y)), (Point::new(c.x, a.y), c)]
    };

    for (s, e) in segments {
        let uuid = new_uuid();
        b.doc.root.push(Sexp::list(vec![
            Sexp::atom("segment"),
            Sexp::list(vec![
                Sexp::atom("start"),
                Sexp::atom(fmt_num(s.x)),
                Sexp::atom(fmt_num(s.y)),
            ]),
            Sexp::list(vec![
                Sexp::atom("end"),
                Sexp::atom(fmt_num(e.x)),
                Sexp::atom(fmt_num(e.y)),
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
        "net": net,
        "from": { "reference": ref1, "pad": pad1, "x": a.x, "y": a.y },
        "to": { "reference": ref2, "pad": pad2, "x": c.x, "y": c.y },
        "segments": uuids,
        "layer": layer,
        "width": width,
    }))
}

/// Set of copper layers, for callers that need validation.
pub fn copper_layers_of(b: &Board) -> BTreeSet<String> {
    b.copper_layers().into_iter().collect()
}
