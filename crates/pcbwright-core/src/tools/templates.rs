//! Reference-circuit templates.
//!
//! The six templates are the ones the release binary ships, embedded verbatim.
//! `apply_template` places the parts and wires them according to the template's
//! connection map, which is what makes it usable rather than decorative.

use anyhow::{Context, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

use super::{get_f64, get_str, req_str, Ctx};
use pcbwright_sexp::geometry::Point;
use pcbwright_sexp::schematic::Schematic;

pub const TEMPLATES_JSON: &str = include_str!("../templates.json");

static TEMPLATES: OnceLock<BTreeMap<String, Value>> = OnceLock::new();

pub fn templates() -> &'static BTreeMap<String, Value> {
    TEMPLATES.get_or_init(|| {
        serde_json::from_str(TEMPLATES_JSON).expect("embedded templates are malformed")
    })
}

pub fn call(name: &str, args: &Value, _ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        "list_template_categories" => list_categories(),
        "search_templates" => search(args),
        "get_template" => get(args),
        "apply_template" => apply(args),
        _ => return None,
    })
}

fn list_categories() -> Result<Value> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for t in templates().values() {
        let cat = t
            .get("category")
            .and_then(|c| c.as_str())
            .unwrap_or("uncategorised");
        *counts.entry(cat.to_string()).or_insert(0) += 1;
    }
    Ok(json!({
        "total_templates": templates().len(),
        "categories": counts
            .iter()
            .map(|(c, n)| json!({ "category": c, "count": n }))
            .collect::<Vec<_>>(),
    }))
}

fn search(args: &Value) -> Result<Value> {
    let query = req_str(args, "query")?.to_lowercase();
    let category = get_str(args, "category").map(|c| c.to_lowercase());

    let mut hits = Vec::new();
    for (id, t) in templates() {
        let cat = t.get("category").and_then(|c| c.as_str()).unwrap_or("");
        if let Some(ref want) = category {
            if !cat.to_lowercase().contains(want) {
                continue;
            }
        }
        let haystack = format!(
            "{} {} {} {} {}",
            id,
            t.get("name").and_then(|v| v.as_str()).unwrap_or(""),
            t.get("description").and_then(|v| v.as_str()).unwrap_or(""),
            t.get("category").and_then(|v| v.as_str()).unwrap_or(""),
            t.get("tags")
                .and_then(|v| v.as_array())
                .map(|a| a
                    .iter()
                    .filter_map(|x| x.as_str())
                    .collect::<Vec<_>>()
                    .join(" "))
                .unwrap_or_default()
        )
        .to_lowercase();

        let matches =
            query.is_empty() || query.split_whitespace().all(|word| haystack.contains(word));
        if matches {
            hits.push(json!({
                "id": id,
                "name": t.get("name"),
                "category": cat,
                "description": t.get("description"),
                "component_count": t.get("components").and_then(|c| c.as_array()).map(|a| a.len()).unwrap_or(0),
            }));
        }
    }
    Ok(json!({ "count": hits.len(), "templates": hits }))
}

fn get(args: &Value) -> Result<Value> {
    let id = req_str(args, "template_id")?;
    let t = templates()
        .get(&id)
        .with_context(|| format!("unknown template '{id}'"))?;
    Ok(t.clone())
}

fn apply(args: &Value) -> Result<Value> {
    let mut sch = Schematic::load(req_str(args, "schematic")?)?;
    let id = req_str(args, "template_id")?;
    let t = templates()
        .get(&id)
        .with_context(|| format!("unknown template '{id}'"))?
        .clone();

    let base_x = get_f64(args, "position_x").unwrap_or(100.0);
    let base_y = get_f64(args, "position_y").unwrap_or(100.0);
    let mut ref_start = get_f64(args, "ref_start").map(|v| v as u32).unwrap_or(1);
    let mappings: BTreeMap<String, String> = args
        .get("net_mappings")
        .and_then(|v| v.as_object())
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();

    let components = t
        .get("components")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();

    // Templates name pins by prefix (`U.VIN`). Collect those so synthesised
    // symbols get the right pin names instead of "1"/"2".
    let mut pins_by_prefix: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(conns) = t.get("connections").and_then(|c| c.as_array()) {
        for conn in conns {
            for key in ["from", "to"] {
                let Some(token) = conn.get(key).and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some((prefix, pin)) = token.split_once('.') else {
                    continue;
                };
                if prefix.chars().all(|c| c.is_ascii_alphabetic()) {
                    let entry = pins_by_prefix.entry(prefix.to_string()).or_default();
                    if !entry.iter().any(|p| p == pin) {
                        entry.push(pin.to_string());
                    }
                }
            }
        }
    }

    // Place one component per row, expanding `quantity`.
    let mut placed: Vec<Map<String, Value>> = Vec::new();
    let mut row = 0usize;

    // Skip past references the sheet already uses, so a template can be applied
    // into a populated schematic without colliding.
    let existing: std::collections::BTreeSet<String> =
        sch.components().into_iter().map(|c| c.reference).collect();
    let prefixes: Vec<String> = components
        .iter()
        .filter_map(|c| {
            c.get("ref_prefix")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .collect();
    let total_slots: u32 = components
        .iter()
        .map(|c| c.get("quantity").and_then(|v| v.as_u64()).unwrap_or(1) as u32)
        .sum();
    while prefixes
        .iter()
        .any(|p| (0..total_slots).any(|i| existing.contains(&format!("{p}{}", ref_start + i))))
    {
        ref_start += 1;
    }
    let delta = ref_start.saturating_sub(1);

    let mut counters: BTreeMap<String, u32> = BTreeMap::new();

    for comp in &components {
        let lib_id = comp
            .get("lib_id")
            .and_then(|v| v.as_str())
            .context("template component is missing lib_id")?;
        let prefix = comp
            .get("ref_prefix")
            .and_then(|v| v.as_str())
            .unwrap_or("U")
            .to_string();
        let value = comp.get("value").and_then(|v| v.as_str()).unwrap_or("");
        let package = comp.get("package").and_then(|v| v.as_str()).unwrap_or("");
        let quantity = comp.get("quantity").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
        let pin_names = pins_by_prefix.get(&prefix).cloned().unwrap_or_default();

        for _ in 0..quantity {
            // Each prefix numbers independently: the first R is R<n>, the first
            // D is D<n>, which is how the templates name their connections.
            let n = counters.entry(prefix.clone()).or_insert(ref_start);
            let reference = format!("{prefix}{n}");
            *n += 1;

            let at = Point::new(base_x, base_y + row as f64 * 25.4);
            let footprint = if package.is_empty() {
                String::new()
            } else {
                format!("{lib_id}:{package}")
            };
            let c = sch.place(pcbwright_sexp::schematic::ComponentSpec {
                lib_id,
                reference: &reference,
                value,
                footprint: &footprint,
                position: at,
                rotation: 0.0,
                pins: &pin_names,
            })?;
            let mut m = Map::new();
            m.insert("reference".into(), json!(c.reference));
            m.insert("lib_id".into(), json!(c.lib_id));
            m.insert("value".into(), json!(c.value));
            m.insert("x".into(), json!(c.position.x));
            m.insert("y".into(), json!(c.position.y));
            placed.push(m);
            row += 1;
        }
    }

    // Wire per connection map.
    let connections = t
        .get("connections")
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();

    let mut wires = Vec::new();
    let mut labels = Vec::new();
    let mut unresolved = Vec::new();
    let mut power_count = 0usize;

    for conn in &connections {
        let from = conn.get("from").and_then(|v| v.as_str()).unwrap_or("");
        let to = conn.get("to").and_then(|v| v.as_str());
        let to_net = conn.get("to_net").and_then(|v| v.as_str());

        let from_end = resolve_end(&sch, from, delta, &mappings);
        let to_end = to.map(|s| resolve_end(&sch, s, delta, &mappings));

        let mut attach = |sch: &mut Schematic, p: Point, net: &str| -> Result<()> {
            let net = mappings
                .get(net)
                .cloned()
                .unwrap_or_else(|| net.to_string());
            if is_power_net(&net) {
                power_count += 1;
                sch.add_component(
                    &format!("power:{}", power_lib(&net)),
                    &format!("#PWR{:02}", 90 + power_count),
                    &net,
                    "",
                    p,
                    0.0,
                )?;
            } else {
                labels.push(
                    sch.add_label(&net, p, 0.0, pcbwright_sexp::schematic::LabelKind::Local)?
                        .uuid,
                );
            }
            Ok(())
        };

        match (&from_end, &to_end, to_net) {
            (Ok(End::Pin(p1)), Some(Ok(End::Pin(p2))), _) => {
                wires.extend(route(&mut sch, *p1, *p2)?);
            }
            (Ok(End::Pin(p1)), Some(Ok(End::Net(n))), _) => {
                attach(&mut sch, *p1, n)?;
            }
            (Ok(End::Net(n)), Some(Ok(End::Pin(p2))), _) => {
                attach(&mut sch, *p2, n)?;
            }
            (Ok(End::Pin(p1)), None, Some(net)) => {
                attach(&mut sch, *p1, net)?;
            }
            (Ok(_), Some(Ok(End::Net(_))), _) | (Ok(End::Net(_)), None, _) => {
                // Net-to-net or net-only: nothing to draw.
            }
            (Err(e), _, _) | (_, Some(Err(e)), _) => {
                unresolved.push(json!({ "connection": conn, "error": e.to_string() }));
            }
            _ => {}
        }
    }

    sch.save()?;

    Ok(json!({
        "status": "applied",
        "template_id": id,
        "name": t.get("name"),
        "components": placed,
        "wires": wires,
        "labels": labels,
        "unresolved": unresolved,
        "design_notes": t.get("design_notes"),
        "schematic": sch.path().display().to_string(),
    }))
}

fn shift_reference(reference: &str, delta: u32) -> String {
    if delta == 0 {
        return reference.to_string();
    }
    let split = reference
        .char_indices()
        .find(|(_, c)| c.is_ascii_digit())
        .map(|(i, _)| i)
        .unwrap_or(reference.len());
    let (prefix, digits) = reference.split_at(split);
    match digits.parse::<u32>() {
        Ok(n) => format!("{prefix}{}", n + delta),
        Err(_) => reference.to_string(),
    }
}

/// Resolve `R1.2` or `D1.A` to a pin position.
///
/// Templates also use a bare prefix (`U.VIN`) meaning "the U part"; that is
/// resolved to the single component carrying the prefix.
enum End {
    Pin(Point),
    Net(String),
}

/// Decide whether a template token is a pin (`R1.2`) or a net name (`GND`).
fn resolve_end(
    sch: &Schematic,
    token: &str,
    delta: u32,
    mappings: &BTreeMap<String, String>,
) -> Result<End> {
    match token.split_once('.') {
        Some((reference, pin))
            if !reference.is_empty()
                && !pin.is_empty()
                && reference.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            Ok(End::Pin(resolve_pin(sch, reference, pin, delta)?))
        }
        _ => Ok(End::Net(
            mappings
                .get(token)
                .cloned()
                .unwrap_or_else(|| token.to_string()),
        )),
    }
}

fn resolve_pin(sch: &Schematic, reference: &str, pin: &str, delta: u32) -> Result<Point> {
    let actual = if reference.chars().any(|c| c.is_ascii_digit()) {
        // Template references are written as if numbering starts at 1; shift
        // them by the offset this placement actually used.
        shift_reference(reference, delta)
    } else {
        let mut matches: Vec<String> = sch
            .components()
            .into_iter()
            .filter(|c| {
                c.reference.starts_with(reference)
                    && c.reference[reference.len()..]
                        .chars()
                        .all(|c| c.is_ascii_digit())
            })
            .map(|c| c.reference)
            .collect();
        matches.sort();
        matches
            .into_iter()
            .next()
            .with_context(|| format!("no component with prefix {reference}"))?
    };

    sch.pin_positions(&actual)?
        .into_iter()
        .find(|p| p.number == pin || p.name == pin)
        .map(|p| p.position)
        .with_context(|| format!("{actual} has no pin {pin}"))
}

fn route(sch: &mut Schematic, a: Point, b: Point) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if (a.x - b.x).abs() < 1e-9 || (a.y - b.y).abs() < 1e-9 {
        out.push(sch.add_wire(a, b)?.uuid);
    } else {
        let corner = Point::new(b.x, a.y);
        out.push(sch.add_wire(a, corner)?.uuid);
        out.push(sch.add_wire(corner, b)?.uuid);
    }
    Ok(out)
}

fn is_power_net(net: &str) -> bool {
    matches!(net, "GND" | "VCC" | "VDD" | "+3V3" | "+5V" | "+12V") || net.starts_with('+')
}

fn power_lib(net: &str) -> &str {
    match net {
        "GND" => "GND",
        "VCC" | "VDD" => "+3V3",
        other => other,
    }
}

/// Names of the template library, for the `templates` toolset docs.
pub fn template_ids() -> Vec<&'static str> {
    templates().keys().map(|s| s.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_six_templates_present() {
        assert_eq!(templates().len(), 6);
        for id in [
            "usb_c_5v_sink",
            "ldo_3v3",
            "buck_converter",
            "stm32_minimal",
            "i2c_pullups",
            "led_indicator",
        ] {
            assert!(templates().contains_key(id), "missing {id}");
        }
    }

    #[test]
    fn every_template_component_has_a_usable_symbol() {
        use pcbwright_sexp::symbols;
        for (id, t) in templates() {
            for c in t
                .get("components")
                .and_then(|v| v.as_array())
                .unwrap()
                .iter()
            {
                let lib_id = c.get("lib_id").and_then(|v| v.as_str()).unwrap();
                let def = symbols::definition_or_synthesize(lib_id, &[]);
                assert!(def.is_list(), "{id}: {lib_id} produced no symbol");
            }
        }
    }
}
