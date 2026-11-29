//! Integration tools: the JLCPCB parts catalogue and datasheet lookups.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;

use super::{get_f64, get_str, req_str, Ctx};
use crate::jlcpcb::{self, Catalog};

pub fn call(name: &str, args: &Value, ctx: &Ctx) -> Option<Result<Value>> {
    Some(match name {
        "search_jlcpcb_parts" => search(args, ctx),
        "get_jlcpcb_part" => get_part(args, ctx),
        "suggest_jlcpcb_alternatives" => alternatives(args, ctx),
        "get_jlcpcb_database_stats" => stats(args, ctx),
        "download_jlcpcb_database" => download(args, ctx),
        "get_datasheet_url" => datasheet(args, ctx),
        "enrich_datasheets" => enrich(args, ctx),
        _ => return None,
    })
}

fn catalog(ctx: &Ctx) -> Result<Catalog> {
    Catalog::open(ctx.config.jlcpcb_db_path.as_deref())
}

fn search(args: &Value, ctx: &Ctx) -> Result<Value> {
    let query = req_str(args, "query")?;
    let limit = get_f64(args, "limit").unwrap_or(20.0) as usize;
    let package = get_str(args, "package");

    let cat = catalog(ctx)?;
    let parts = cat.search(&query, limit.max(1), package.as_deref())?;

    Ok(json!({
        "query": query,
        "count": parts.len(),
        "source": cat.source(),
        "parts": parts,
    }))
}

fn get_part(args: &Value, ctx: &Ctx) -> Result<Value> {
    let lcsc = match get_str(args, "lcsc_id").or_else(|| get_str(args, "lcsc")) {
        Some(v) => v,
        None => {
            // Allow lookup by MPN as well.
            let mpn = req_str(args, "mpn")?;
            let cat = catalog(ctx)?;
            let hits = cat.search(&mpn, 1, None)?;
            match hits.into_iter().next() {
                Some(p) => return Ok(json!({ "part": p, "source": cat.source() })),
                None => bail!("no part matches MPN '{mpn}'"),
            }
        }
    };

    let cat = catalog(ctx)?;
    match cat.get(&lcsc)? {
        Some(p) => Ok(json!({ "part": p, "source": cat.source() })),
        None => bail!("no part with LCSC id '{lcsc}'"),
    }
}

/// Suggest substitutes for a part by value and footprint, which is how the
/// original's schema is shaped (it takes `value` and `footprint`, not an LCSC id).
fn alternatives(args: &Value, ctx: &Ctx) -> Result<Value> {
    let value = req_str(args, "value")?;
    let footprint = req_str(args, "footprint")?;
    let limit = get_f64(args, "limit").unwrap_or(10.0) as usize;
    let prefer_basic = super::get_bool(args, "prefer_basic").unwrap_or(true);
    let max_price = get_f64(args, "max_price_usd");
    let min_stock = get_f64(args, "min_stock_count").unwrap_or(0.0) as i64;

    let cat = catalog(ctx)?;
    let mut hits = cat.search(&value, 200, Some(&footprint))?;
    hits.retain(|p| p.stock >= min_stock);
    if let Some(cap) = max_price {
        hits.retain(|p| p.price <= cap || p.price == 0.0);
    }
    if prefer_basic {
        hits.sort_by_key(|p| {
            let rank = if p.library_type.eq_ignore_ascii_case("basic") {
                0
            } else {
                1
            };
            (rank, p.lcsc.clone())
        });
    }
    hits.truncate(limit);

    Ok(json!({
        "value": value,
        "footprint": footprint,
        "count": hits.len(),
        "alternatives": hits,
        "prefer_basic": prefer_basic,
        "max_price_usd": max_price,
        "min_stock_count": min_stock,
        "source": cat.source(),
    }))
}

fn stats(args: &Value, ctx: &Ctx) -> Result<Value> {
    let _ = args;
    let cat = catalog(ctx)?;
    cat.stats()
}

fn download(args: &Value, ctx: &Ctx) -> Result<Value> {
    // The upstream feed ships as a zipped CSV. Accept either a local archive or
    // CSV path, and import it into the catalogue.
    let source = get_str(args, "source").or_else(|| get_str(args, "csv_path"));

    let db = jlcpcb::db_path(ctx.config.jlcpcb_db_path.as_deref());

    let Some(src) = source else {
        return Ok(json!({
            "status": "needs_source",
            "database": db.display().to_string(),
            "message": "Pass `source` with the path to the JLCPCB parts CSV or its zip archive. \
                        The upstream feed is a large download, so PCBwright does not fetch it \
                        automatically: download it once from JLCPCB or from the kicad-jlcpcb-tools \
                        releases, then point this tool at the file.",
            "expected_columns": [
                "LCSC Part", "MFR.Part", "Package", "Manufacturer",
                "Library Type", "Description", "Datasheet", "Price", "Stock"
            ],
            "builtin_catalogue": jlcpcb::Catalog::open(None)?.count().unwrap_or(0),
        }));
    };

    let path = PathBuf::from(&src);
    let csv_path = if path.extension().and_then(|e| e.to_str()) == Some("zip") {
        extract_zip_csv(&path)?
    } else {
        path.clone()
    };

    let result = jlcpcb::import_csv(&csv_path, &db)?;
    let check = jlcpcb::quick_check(&db).unwrap_or_else(|e| format!("unchecked: {e}"));
    Ok(json!({
        "status": "downloaded",
        "database": db.display().to_string(),
        "integrity": check,
        "import": result,
    }))
}

/// Pull the first CSV out of a zip archive into a sibling file.
fn extract_zip_csv(zip_path: &std::path::Path) -> Result<PathBuf> {
    let file = std::fs::File::open(zip_path)
        .with_context(|| format!("cannot open {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(file).context("not a valid zip archive")?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().to_string();
        if name.to_lowercase().ends_with(".csv") {
            let out = zip_path.with_file_name(
                std::path::Path::new(&name)
                    .file_name()
                    .unwrap_or(std::ffi::OsStr::new("jlcpcb.csv")),
            );
            let mut f = std::fs::File::create(&out)?;
            std::io::copy(&mut entry, &mut f)?;
            return Ok(out);
        }
    }
    bail!("zip archive contains no CSV file")
}

fn datasheet(args: &Value, ctx: &Ctx) -> Result<Value> {
    let lcsc = get_str(args, "lcsc_id");
    let mpn = get_str(args, "mpn");
    if lcsc.is_none() && mpn.is_none() {
        bail!("provide either 'mpn' or 'lcsc_id'");
    }

    // Prefer the URL stored in the catalogue; fall back to the LCSC detail page.
    let cat = catalog(ctx)?;
    let stored = lcsc
        .as_deref()
        .and_then(|id| cat.get(id).ok().flatten())
        .map(|p| p.datasheet)
        .filter(|u| !u.is_empty());

    let url = stored.unwrap_or_else(|| {
        jlcpcb::datasheet_url(lcsc.as_deref().unwrap_or(""), mpn.as_deref().unwrap_or(""))
    });

    Ok(json!({
        "url": url,
        "lcsc_id": lcsc,
        "mpn": mpn,
        "source": if stored_present(&cat, lcsc.as_deref()) { "local_catalog" } else { "constructed" },
    }))
}

fn stored_present(cat: &Catalog, lcsc: Option<&str>) -> bool {
    lcsc.and_then(|id| cat.get(id).ok().flatten())
        .map(|p| !p.datasheet.is_empty())
        .unwrap_or(false)
}

/// Fill in Datasheet properties on schematic symbols that are missing them.
fn enrich(args: &Value, ctx: &Ctx) -> Result<Value> {
    let schematic_path = req_str(args, "schematic")?;
    let dry_run = super::get_bool(args, "dry_run").unwrap_or(false);
    let mut sch = pcbwright_sexp::schematic::Schematic::load(&schematic_path)?;
    let cat = catalog(ctx)?;

    let mut updated = Vec::new();
    let mut missing = Vec::new();
    let mut unchanged = 0usize;

    for comp in sch.components() {
        // The LCSC number lives in a custom field named "LCSC".
        let lcsc = sch
            .component(&comp.reference)
            .and_then(|_| field_of(&sch, &comp.reference, "LCSC"));
        let Some(lcsc) = lcsc else {
            missing.push(json!({ "reference": comp.reference, "reason": "no LCSC field" }));
            continue;
        };

        match cat.get(&lcsc)? {
            Some(part) if !part.datasheet.is_empty() => {
                updated.push(json!({
                    "reference": comp.reference,
                    "lcsc": lcsc,
                    "datasheet": part.datasheet,
                }));
                if !dry_run {
                    sch.set_property(&comp.reference, "Datasheet", &part.datasheet)?;
                }
            }
            _ => unchanged += 1,
        }
    }

    if !dry_run && !updated.is_empty() {
        sch.save()?;
    }

    Ok(json!({
        "status": if dry_run { "dry_run" } else { "enriched" },
        "updated": updated.len(),
        "unchanged": unchanged,
        "missing_lcsc": missing.len(),
        "details": updated,
        "source": cat.source(),
    }))
}

fn field_of(
    sch: &pcbwright_sexp::schematic::Schematic,
    reference: &str,
    field: &str,
) -> Option<String> {
    // `set_property` writes arbitrary fields, so read them back the same way.
    let comp = sch.component(reference)?;
    let _ = comp;
    sch.property(reference, field)
}
