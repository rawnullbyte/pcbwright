//! Symbol and footprint library tools.
//!
//! KiCad keeps libraries as `.kicad_sym` files (symbols) and `.pretty`
//! directories of `.kicad_mod` files (footprints), registered through
//! `sym-lib-table` and `fp-lib-table`. These tools read and write those formats
//! directly.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use super::{get_array, get_bool, get_f64, get_str, req_str, Ctx};
use pcbwright_sexp::uuid::new_uuid;
use pcbwright_sexp::{fmt_num, parse, to_string, Sexp};

pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        "list_symbol_libraries" => list_symbol_libs(args, ctx),
        "list_footprint_libraries" => list_footprint_libs(args, ctx),
        "list_symbols_in_library" => list_symbols(args),
        "list_library_footprints" => list_footprints(args),
        "get_symbol_info" => symbol_info(args, ctx),
        "get_footprint_info" => footprint_info(args),
        "search_symbols" => search_symbols(args, ctx),
        "search_footprints" => search_footprints(args),
        "create_symbol" => create_symbol(args),
        "create_footprint" => create_footprint(args),
        "delete_symbol" => delete_symbol(args),
        "register_symbol_library" => register_lib(args, true),
        "register_footprint_library" => register_lib(args, false),
        "set_footprint_metadata" => set_footprint_metadata(args),
        "edit_footprint_pad" => edit_footprint_pad(args),
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// library tables
// ---------------------------------------------------------------------------

fn project_dir(args: &Value, ctx: &Ctx) -> Option<PathBuf> {
    get_str(args, "project")
        .map(PathBuf::from)
        .or_else(|| ctx.config.project_dir.clone())
}

/// Candidate locations for a lib table: the project, then the user's KiCad dir.
fn table_candidates(file: &str, args: &Value, ctx: &Ctx) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = project_dir(args, ctx) {
        out.push(p.join(file));
    }
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
    let config = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| home.join(".config"));
    out.push(config.join("kicad").join("10.0").join(file));
    out.push(config.join("kicad").join(file));
    out
}

fn read_table(path: &Path) -> Result<Vec<Value>> {
    let text = std::fs::read_to_string(path)?;
    let root = parse(&text)?;
    let mut out = Vec::new();
    for lib in root.children("lib") {
        out.push(json!({
            "nickname": lib.value_of("name"),
            "uri": lib.value_of("uri"),
            "type": lib.value_of("type"),
            "options": lib.value_of("options"),
            "description": lib.value_of("descr"),
        }));
    }
    Ok(out)
}

fn list_symbol_libs(args: &Value, ctx: &Ctx) -> Result<Value> {
    list_table("sym-lib-table", args, ctx, "symbol")
}

fn list_footprint_libs(args: &Value, ctx: &Ctx) -> Result<Value> {
    list_table("fp-lib-table", args, ctx, "footprint")
}

fn list_table(file: &str, args: &Value, ctx: &Ctx, kind: &str) -> Result<Value> {
    let mut found = Vec::new();
    let mut searched = Vec::new();
    for path in table_candidates(file, args, ctx) {
        searched.push(path.display().to_string());
        if path.is_file() {
            match read_table(&path) {
                Ok(libs) => {
                    found.push(json!({
                        "table": path.display().to_string(),
                        "libraries": libs,
                    }));
                    break;
                }
                Err(e) => found.push(json!({
                    "table": path.display().to_string(),
                    "error": e.to_string(),
                })),
            }
        }
    }

    Ok(json!({
        "kind": kind,
        "tables_found": found.len(),
        "tables": found,
        "searched_locations": searched,
    }))
}

fn list_symbols(args: &Value) -> Result<Value> {
    let path = PathBuf::from(req_str(args, "library_path")?);
    let limit = get_f64(args, "limit").unwrap_or(0.0) as usize;

    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    let root = parse(&std::fs::read_to_string(&path)?)?;
    let mut names: Vec<String> = root
        .children("symbol")
        .filter_map(|s| s.arg(1).map(|n| n.to_string()))
        .filter(|n| !n.contains('_')) // skip derived unit symbols
        .collect();
    names.sort();

    let total = names.len();
    if limit > 0 {
        names.truncate(limit);
    }
    Ok(json!({
        "library": path.display().to_string(),
        "count": total,
        "symbols": names,
    }))
}

fn list_footprints(args: &Value) -> Result<Value> {
    let path = PathBuf::from(req_str(args, "library_path")?);
    if !path.is_dir() {
        bail!("{} is not a .pretty directory", path.display());
    }
    let mut names = Vec::new();
    for e in std::fs::read_dir(&path)? {
        let p = e?.path();
        if p.extension().and_then(|x| x.to_str()) == Some("kicad_mod") {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                names.push(stem.to_string());
            }
        }
    }
    names.sort();
    Ok(json!({
        "library": path.display().to_string(),
        "count": names.len(),
        "footprints": names,
    }))
}

fn symbol_info(args: &Value, ctx: &Ctx) -> Result<Value> {
    let lib_id = req_str(args, "lib_id")?;
    let (lib_name, sym_name) = lib_id
        .split_once(':')
        .context("lib_id must look like 'Library:Symbol'")?;

    let mut tried = Vec::new();
    for table in table_candidates("sym-lib-table", args, ctx) {
        if !table.is_file() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&table) else {
            continue;
        };
        let Ok(root) = parse(&text) else { continue };
        for lib in root.children("lib") {
            if lib.value_of("name") != Some(lib_name) {
                continue;
            }
            let uri = lib.value_of("uri").unwrap_or("");
            let path = resolve_uri(uri, table.parent().unwrap_or(Path::new(".")));
            tried.push(path.display().to_string());
            if !path.is_file() {
                continue;
            }
            let sym_root = parse(&std::fs::read_to_string(&path)?)?;
            let found = sym_root
                .children("symbol")
                .find(|s| s.arg(1) == Some(sym_name))
                .cloned();
            if let Some(sym) = found {
                return Ok(json!({
                    "lib_id": lib_id,
                    "library_file": path.display().to_string(),
                    "properties": sym.children("property").map(|p| json!({
                        "name": p.arg(1), "value": p.arg(2),
                    })).collect::<Vec<_>>(),
                    "units": sym.children("symbol").count(),
                    "pins": count_pins(&sym),
                    "extends": sym.value_of("extends"),
                }));
            }
        }
    }

    Ok(json!({
        "lib_id": lib_id,
        "found": false,
        "searched_locations": tried,
        "note": "register the library with register_symbol_library, or pass project_dir",
    }))
}

fn count_pins(sym: &Sexp) -> usize {
    let mut n = 0;
    for unit in sym.children("symbol") {
        n += unit.children("pin").count();
    }
    n
}

fn resolve_uri(uri: &str, base: &Path) -> PathBuf {
    let uri = uri
        .trim_start_matches("${KIPRJMOD}/")
        .trim_start_matches("${KICAD10_SYMBOL_DIR}/");
    if uri.starts_with('/') {
        PathBuf::from(uri)
    } else {
        base.join(uri)
    }
}

fn footprint_info(args: &Value) -> Result<Value> {
    let path = PathBuf::from(req_str(args, "footprint_path")?);
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    let root = parse(&std::fs::read_to_string(&path)?)?;
    let include_pads = get_bool(args, "include_pads").unwrap_or(true);
    let include_graphics = get_bool(args, "include_graphics").unwrap_or(false);

    let pads: Vec<Value> =
        if include_pads {
            root.children("pad").map(|p| json!({
            "number": p.arg(1),
            "type": p.arg(2),
            "shape": p.arg(3),
            "at": p.at().map(|(pt, rot)| json!({ "x": pt.x, "y": pt.y, "rotation": rot })),
            "size": p.child("size").map(|s| json!({ "w": s.arg(1), "h": s.arg(2) })),
            "drill": p.child("drill").and_then(|d| d.arg(1)),
        })).collect()
        } else {
            Vec::new()
        };

    let graphics: Vec<Value> = if include_graphics {
        root.items()
            .iter()
            .filter(|i| {
                matches!(
                    i.head(),
                    Some("fp_line")
                        | Some("fp_rect")
                        | Some("fp_circle")
                        | Some("fp_arc")
                        | Some("fp_poly")
                        | Some("fp_text")
                )
            })
            .map(|i| json!({ "type": i.head(), "layer": i.value_of("layer") }))
            .collect()
    } else {
        Vec::new()
    };

    Ok(json!({
        "path": path.display().to_string(),
        "name": root.value_of("footprint"),
        "version": root.value_of("version"),
        "attributes": root.children("attr").filter_map(|a| a.arg(1)).collect::<Vec<_>>(),
        "pad_count": root.children("pad").count(),
        "pads": pads,
        "graphics": graphics,
        "properties": root.children("property").map(|p| json!({
            "name": p.arg(1), "value": p.arg(2),
        })).collect::<Vec<_>>(),
    }))
}

fn search_symbols(args: &Value, ctx: &Ctx) -> Result<Value> {
    let query = req_str(args, "query")?.to_lowercase();
    let limit = get_f64(args, "limit").unwrap_or(50.0) as usize;
    let mut hits = Vec::new();

    for table in table_candidates("sym-lib-table", args, ctx) {
        if !table.is_file() {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&table) else {
            continue;
        };
        let Ok(root) = parse(&text) else { continue };
        for lib in root.children("lib") {
            let nickname = lib.value_of("name").unwrap_or("");
            let uri = lib.value_of("uri").unwrap_or("");
            let path = resolve_uri(uri, table.parent().unwrap_or(Path::new(".")));
            if !path.is_file() {
                continue;
            }
            let Ok(sym_root) = parse(&std::fs::read_to_string(&path)?) else {
                continue;
            };
            for sym in sym_root.children("symbol") {
                let name = sym.arg(1).unwrap_or("");
                if name.contains('_') {
                    continue;
                }
                let desc = sym
                    .children("property")
                    .find(|p| p.arg(1) == Some("Description"))
                    .and_then(|p| p.arg(2))
                    .unwrap_or("");
                let hay = format!("{nickname}:{name} {desc}").to_lowercase();
                if hay.contains(&query) {
                    hits.push(json!({
                        "lib_id": format!("{nickname}:{name}"),
                        "description": desc,
                    }));
                    if hits.len() >= limit {
                        break;
                    }
                }
            }
        }
        if !hits.is_empty() {
            break;
        }
    }

    Ok(json!({ "query": query, "count": hits.len(), "symbols": hits }))
}

fn search_footprints(args: &Value) -> Result<Value> {
    let query = req_str(args, "query")?.to_lowercase();
    let limit = get_f64(args, "limit").unwrap_or(50.0) as usize;
    let mut hits = Vec::new();
    let mut searched = Vec::new();

    // Standard KiCad install locations, then any registered fp-lib-table.
    let mut roots: Vec<PathBuf> = [
        "/usr/share/kicad/footprints",
        "/usr/local/share/kicad/footprints",
        "/Applications/KiCad/KiCad.app/Contents/SharedSupport/footprints",
    ]
    .iter()
    .map(PathBuf::from)
    .collect();

    for table in table_candidates("fp-lib-table", args, ctx_dummy()) {
        if !table.is_file() {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&table) {
            if let Ok(root) = parse(&text) {
                for lib in root.children("lib") {
                    let uri = lib.value_of("uri").unwrap_or("");
                    let p = resolve_uri(uri, table.parent().unwrap_or(Path::new(".")));
                    if let Some(parent) = p.parent() {
                        roots.push(parent.to_path_buf());
                    }
                }
            }
        }
    }

    for root in &roots {
        let root = root.as_path();
        searched.push(root.display().to_string());
        if !root.is_dir() {
            continue;
        }
        for e in std::fs::read_dir(root)? {
            let dir = e?.path();
            if dir.extension().and_then(|x| x.to_str()) != Some("pretty") {
                continue;
            }
            let lib = dir.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            for f in std::fs::read_dir(&dir)? {
                let p = f?.path();
                if p.extension().and_then(|x| x.to_str()) != Some("kicad_mod") {
                    continue;
                }
                let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                let hay = format!("{lib}:{name}").to_lowercase();
                if hay.contains(&query) {
                    hits.push(json!({
                        "lib_id": format!("{lib}:{name}"),
                        "path": p.display().to_string(),
                    }));
                    if hits.len() >= limit {
                        break;
                    }
                }
            }
        }
    }

    Ok(json!({
        "query": query,
        "count": hits.len(),
        "footprints": hits,
        "searched_locations": searched,
        "note": if hits.is_empty() {
            "no matching footprint libraries found; install KiCad's footprint packages or register a library with register_footprint_library"
        } else {
            "results come from the installed KiCad footprint libraries and registered tables"
        },
    }))
}

// ---------------------------------------------------------------------------
// authoring
// ---------------------------------------------------------------------------

fn create_symbol(args: &Value) -> Result<Value> {
    let lib_path = PathBuf::from(req_str(args, "library_path")?);
    let name = req_str(args, "name")?;
    let prefix = req_str(args, "reference_prefix")?;
    let value = get_str(args, "value").unwrap_or_else(|| name.clone());
    let datasheet = get_str(args, "datasheet").unwrap_or_else(|| "~".into());
    let pin_names = get_array(args, "pins").unwrap_or_default();

    if !lib_path.exists() {
        // Start a fresh library.
        let root = Sexp::list(vec![
            Sexp::atom("kicad_symbol_lib"),
            Sexp::list(vec![Sexp::atom("version"), Sexp::atom("20241209")]),
            Sexp::list(vec![Sexp::atom("generator"), Sexp::string("pcbwright")]),
        ]);
        std::fs::write(&lib_path, to_string(&root))?;
    }

    let mut lib = parse(&std::fs::read_to_string(&lib_path)?)?;
    if lib
        .children("symbol")
        .any(|s| s.arg(1) == Some(name.as_str()))
    {
        bail!("symbol '{name}' already exists in {}", lib_path.display());
    }

    let pin_list: Vec<String> = pin_names
        .iter()
        .map(|p| {
            p.get("name")
                .and_then(|v| v.as_str())
                .or_else(|| p.get("number").and_then(|v| v.as_str()))
                .unwrap_or("~")
                .to_string()
        })
        .collect();

    let mut sym = Sexp::list(vec![
        Sexp::atom("symbol"),
        Sexp::string(&name),
        Sexp::list(vec![Sexp::atom("exclude_from_sim"), Sexp::atom("no")]),
        Sexp::list(vec![Sexp::atom("in_bom"), Sexp::atom("yes")]),
        Sexp::list(vec![Sexp::atom("on_board"), Sexp::atom("yes")]),
        symbol_property("Reference", &prefix, true),
        symbol_property("Value", &value, false),
        symbol_property("Footprint", "", true),
        symbol_property("Datasheet", &datasheet, true),
        symbol_property("Description", &name, true),
    ]);

    // Body: a rectangle sized to the pin count, with pins down both sides.
    let n = pin_list.len().max(2);
    let left = n.div_ceil(2);
    let rows = left as f64;
    let half_h = (rows + 1.0) * 1.27;
    let half_w = 7.62;

    let mut unit = Sexp::list(vec![
        Sexp::atom("symbol"),
        Sexp::string(format!("{name}_0_1")),
        Sexp::list(vec![
            Sexp::atom("rectangle"),
            Sexp::list(vec![
                Sexp::atom("start"),
                Sexp::atom(fmt_num(-half_w)),
                Sexp::atom(fmt_num(half_h)),
            ]),
            Sexp::list(vec![
                Sexp::atom("end"),
                Sexp::atom(fmt_num(half_w)),
                Sexp::atom(fmt_num(-half_h)),
            ]),
            Sexp::list(vec![
                Sexp::atom("stroke"),
                Sexp::list(vec![Sexp::atom("width"), Sexp::atom("0.254")]),
                Sexp::list(vec![Sexp::atom("type"), Sexp::atom("default")]),
            ]),
            Sexp::list(vec![
                Sexp::atom("fill"),
                Sexp::list(vec![Sexp::atom("type"), Sexp::atom("background")]),
            ]),
        ]),
    ]);
    let _ = &mut unit;

    let mut pins_unit = Sexp::list(vec![
        Sexp::atom("symbol"),
        Sexp::string(format!("{name}_1_1")),
    ]);
    for (i, pname) in pin_list.iter().enumerate() {
        let on_left = i < left;
        let row = if on_left { i } else { i - left };
        let y = half_h - 2.54 - row as f64 * 2.54;
        let (x, angle) = if on_left {
            (-half_w - 2.54, 0.0)
        } else {
            (half_w + 2.54, 180.0)
        };
        pins_unit.push(Sexp::list(vec![
            Sexp::atom("pin"),
            Sexp::atom("passive"),
            Sexp::atom("line"),
            Sexp::list(vec![
                Sexp::atom("at"),
                Sexp::atom(fmt_num(x)),
                Sexp::atom(fmt_num(y)),
                Sexp::atom(fmt_num(angle)),
            ]),
            Sexp::list(vec![Sexp::atom("length"), Sexp::atom("2.54")]),
            Sexp::list(vec![
                Sexp::atom("name"),
                Sexp::string(pname),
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
                ]),
            ]),
            Sexp::list(vec![
                Sexp::atom("number"),
                Sexp::string((i + 1).to_string()),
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
                ]),
            ]),
        ]));
    }

    sym.push(unit);
    sym.push(pins_unit);
    lib.push(sym);
    pcbwright_sexp::atomic_write(&lib_path, &to_string(&lib))?;

    Ok(json!({
        "status": "created",
        "library": lib_path.display().to_string(),
        "symbol": name,
        "reference_prefix": prefix,
        "pins": pin_list.len(),
    }))
}

fn symbol_property(name: &str, value: &str, hidden: bool) -> Sexp {
    let mut effects = vec![
        Sexp::atom("effects"),
        Sexp::list(vec![
            Sexp::atom("font"),
            Sexp::list(vec![
                Sexp::atom("size"),
                Sexp::atom("1.27"),
                Sexp::atom("1.27"),
            ]),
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
            Sexp::atom("0"),
            Sexp::atom("0"),
            Sexp::atom("0"),
        ]),
        Sexp::List(effects),
    ])
}

fn create_footprint(args: &Value) -> Result<Value> {
    let out = PathBuf::from(req_str(args, "output")?);
    let name = req_str(args, "name")?;
    let pads = get_array(args, "pads").unwrap_or_default();
    let body_w = get_f64(args, "body_width").unwrap_or(2.0);
    let body_h = get_f64(args, "body_height").unwrap_or(1.25);
    let description = get_str(args, "description").unwrap_or_default();

    if pads.is_empty() {
        bail!("at least one pad is required");
    }

    let mut root = Sexp::list(vec![
        Sexp::atom("footprint"),
        Sexp::string(&name),
        Sexp::list(vec![Sexp::atom("version"), Sexp::atom("20241209")]),
        Sexp::list(vec![Sexp::atom("generator"), Sexp::string("pcbwright")]),
        Sexp::list(vec![Sexp::atom("layer"), Sexp::string("F.Cu")]),
        Sexp::list(vec![Sexp::atom("descr"), Sexp::string(&description)]),
        Sexp::list(vec![Sexp::atom("attr"), Sexp::atom("smd")]),
        Sexp::list(vec![
            Sexp::atom("fp_rect"),
            Sexp::list(vec![
                Sexp::atom("start"),
                Sexp::atom(fmt_num(-body_w / 2.0)),
                Sexp::atom(fmt_num(-body_h / 2.0)),
            ]),
            Sexp::list(vec![
                Sexp::atom("end"),
                Sexp::atom(fmt_num(body_w / 2.0)),
                Sexp::atom(fmt_num(body_h / 2.0)),
            ]),
            Sexp::list(vec![
                Sexp::atom("stroke"),
                Sexp::list(vec![Sexp::atom("width"), Sexp::atom("0.1")]),
                Sexp::list(vec![Sexp::atom("type"), Sexp::atom("solid")]),
            ]),
            Sexp::list(vec![
                Sexp::atom("fill"),
                Sexp::list(vec![Sexp::atom("type"), Sexp::atom("none")]),
            ]),
            Sexp::list(vec![Sexp::atom("layer"), Sexp::string("F.SilkS")]),
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
        ]),
    ]);

    for (i, p) in pads.iter().enumerate() {
        let number = p
            .get("number")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| (i + 1).to_string());
        let x = get_f64(p, "x").unwrap_or(0.0);
        let y = get_f64(p, "y").unwrap_or(0.0);
        let w = get_f64(p, "width").unwrap_or(0.6);
        let h = get_f64(p, "height").unwrap_or(0.7);
        let shape = p
            .get("shape")
            .and_then(|v| v.as_str())
            .unwrap_or("roundrect")
            .to_string();
        let kind = p
            .get("type")
            .and_then(|v| v.as_str())
            .unwrap_or("smd")
            .to_string();
        let drill = get_f64(p, "drill").unwrap_or(0.0);

        let mut pad = vec![
            Sexp::atom("pad"),
            Sexp::string(&number),
            Sexp::atom(&kind),
            Sexp::atom(&shape),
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
        ];
        if drill > 0.0 {
            pad.push(Sexp::list(vec![
                Sexp::atom("drill"),
                Sexp::atom(fmt_num(drill)),
            ]));
        }
        pad.push(Sexp::list(vec![
            Sexp::atom("layers"),
            Sexp::string(if kind == "thru_hole" { "*.Cu" } else { "F.Cu" }),
            Sexp::string("*.Mask"),
        ]));
        pad.push(Sexp::list(vec![
            Sexp::atom("uuid"),
            Sexp::string(new_uuid()),
        ]));
        root.push(Sexp::List(pad));
    }

    pcbwright_sexp::atomic_write(&out, &to_string(&root))?;
    Ok(json!({
        "status": "created",
        "output": out.display().to_string(),
        "name": name,
        "pad_count": pads.len(),
    }))
}

fn delete_symbol(args: &Value) -> Result<Value> {
    let path = PathBuf::from(req_str(args, "library_path")?);
    let name = req_str(args, "symbol_name")?;
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    let mut lib = parse(&std::fs::read_to_string(&path)?)?;
    let mut removed = false;
    if let Some(items) = lib.items_mut() {
        let before = items.len();
        items.retain(|s| !(s.head() == Some("symbol") && s.arg(1) == Some(name.as_str())));
        removed = items.len() != before;
    }
    if !removed {
        bail!("no symbol '{name}' in {}", path.display());
    }
    pcbwright_sexp::atomic_write(&path, &to_string(&lib))?;
    Ok(json!({ "status": "deleted", "symbol": name }))
}

fn register_lib(args: &Value, symbol: bool) -> Result<Value> {
    let lib_path = req_str(args, "library_path")?;
    let nickname = req_str(args, "nickname")?;
    let table_name = if symbol {
        "sym-lib-table"
    } else {
        "fp-lib-table"
    };
    let kind = "KiCad";

    let dir = project_dir(args, ctx_dummy()).unwrap_or_else(|| PathBuf::from("."));
    let table_path = dir.join(table_name);

    let mut root = if table_path.is_file() {
        parse(&std::fs::read_to_string(&table_path)?)?
    } else {
        Sexp::list(vec![Sexp::atom(if symbol {
            "sym_lib_table"
        } else {
            "fp_lib_table"
        })])
    };

    let exists = root
        .children("lib")
        .any(|l| l.value_of("name") == Some(nickname.as_str()));
    if exists && !get_bool(args, "replace_existing").unwrap_or(false) {
        bail!(
            "library '{nickname}' is already registered in {}",
            table_path.display()
        );
    }

    if let Some(items) = root.items_mut() {
        items.retain(|l| {
            !(l.head() == Some("lib") && l.value_of("name") == Some(nickname.as_str()))
        });
    }
    root.push(Sexp::list(vec![
        Sexp::atom("lib"),
        Sexp::list(vec![Sexp::atom("name"), Sexp::string(&nickname)]),
        Sexp::list(vec![Sexp::atom("type"), Sexp::string(kind)]),
        Sexp::list(vec![Sexp::atom("uri"), Sexp::string(&lib_path)]),
        Sexp::list(vec![Sexp::atom("options"), Sexp::string("")]),
        Sexp::list(vec![Sexp::atom("descr"), Sexp::string("")]),
    ]));

    std::fs::create_dir_all(&dir)?;
    pcbwright_sexp::atomic_write(&table_path, &to_string(&root))?;

    Ok(json!({
        "status": "registered",
        "nickname": nickname,
        "library_path": lib_path,
        "table": table_path.display().to_string(),
        "replaced": exists,
    }))
}

/// `register_lib` does not take the request context; it resolves the project
/// from the arguments alone, which is what the caller supplies.
fn ctx_dummy() -> &'static Ctx {
    use std::sync::OnceLock;
    static DUMMY: OnceLock<Ctx> = OnceLock::new();
    DUMMY.get_or_init(|| Ctx::new(crate::config::Config::default()))
}

fn set_footprint_metadata(args: &Value) -> Result<Value> {
    let path = PathBuf::from(req_str(args, "footprint_path")?);
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    let mut root = parse(&std::fs::read_to_string(&path)?)?;
    let mut changed = Vec::new();

    if let Some(d) = get_str(args, "description") {
        root.set_child(Sexp::list(vec![Sexp::atom("descr"), Sexp::string(&d)]));
        changed.push("description");
    }
    if let Some(t) = get_str(args, "tags") {
        root.set_child(Sexp::list(vec![Sexp::atom("tags"), Sexp::string(&t)]));
        changed.push("tags");
    }
    if let Some(attrs) = get_array(args, "attributes") {
        let list: Vec<Sexp> = attrs
            .iter()
            .filter_map(|a| a.as_str().map(Sexp::atom))
            .collect();
        let mut attr = vec![Sexp::atom("attr")];
        attr.extend(list);
        root.set_child(Sexp::List(attr));
        changed.push("attributes");
    }

    pcbwright_sexp::atomic_write(&path, &to_string(&root))?;
    Ok(json!({ "status": "updated", "changed": changed, "path": path.display().to_string() }))
}

fn edit_footprint_pad(args: &Value) -> Result<Value> {
    let path = PathBuf::from(req_str(args, "footprint_path")?);
    let number = req_str(args, "pad_number")?;
    if !path.is_file() {
        bail!("{} does not exist", path.display());
    }
    let mut root = parse(&std::fs::read_to_string(&path)?)?;
    let match_all = get_bool(args, "match_all").unwrap_or(false);
    let mut edited = 0;

    for pad in root.items_mut().into_iter().flatten() {
        if pad.head() != Some("pad") {
            continue;
        }
        if !match_all && pad.arg(1) != Some(number.as_str()) {
            continue;
        }
        if let Some(w) = get_f64(args, "width") {
            let h = get_f64(args, "height").unwrap_or(w);
            pad.set_child(Sexp::list(vec![
                Sexp::atom("size"),
                Sexp::atom(fmt_num(w)),
                Sexp::atom(fmt_num(h)),
            ]));
        }
        if let (Some(x), Some(y)) = (get_f64(args, "x"), get_f64(args, "y")) {
            pad.set_at(pcbwright_sexp::Point::new(x, y), None);
        }
        if let Some(d) = get_f64(args, "drill") {
            pad.set_child(Sexp::list(vec![
                Sexp::atom("drill"),
                Sexp::atom(fmt_num(d)),
            ]));
        }
        if let Some(s) = get_str(args, "shape") {
            if let Some(items) = pad.items_mut() {
                if items.len() > 3 {
                    items[3] = Sexp::atom(&s);
                }
            }
        }
        if let Some(n) = get_str(args, "new_number") {
            if let Some(items) = pad.items_mut() {
                if items.len() > 1 {
                    items[1] = Sexp::string(&n);
                }
            }
        }
        edited += 1;
    }

    if edited == 0 {
        bail!("no pad '{number}' in {}", path.display());
    }
    pcbwright_sexp::atomic_write(&path, &to_string(&root))?;
    Ok(json!({ "status": "edited", "pads_changed": edited, "path": path.display().to_string() }))
}
