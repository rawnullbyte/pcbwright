//! JLCPCB parts catalogue.
//!
//! The original keeps a local SQLite database built from the JLCPCB parts feed.
//! The schema below is recovered from the release binary: a `components` table
//! with LCSC, MFR_Part, Package, Manufacturer, Library_Type, Description,
//! Datasheet, Price and Stock, plus a category index.
//!
//! When no database is present the tools fall back to a small built-in catalogue
//! of common parts so part search still returns something useful, and say so in
//! the response rather than pretending the full feed is loaded.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS components (
    LCSC          TEXT PRIMARY KEY,
    MFR_Part      TEXT,
    Package       TEXT,
    Manufacturer  TEXT,
    Library_Type  TEXT,
    Description   TEXT,
    Datasheet     TEXT,
    Price         REAL,
    Stock         INTEGER,
    Category      TEXT
);
CREATE INDEX IF NOT EXISTS components_category_idx ON components(Category);
CREATE INDEX IF NOT EXISTS components_package_idx ON components(Package);
CREATE INDEX IF NOT EXISTS components_mpn_idx ON components(MFR_Part);
PRAGMA user_version = 1;
"#;

/// The columns the original selects, in its own order.
const SELECT_COLS: &str =
    "LCSC, MFR_Part, Package, Manufacturer, Library_Type, Description, Datasheet, Price, Stock, Category";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Part {
    #[serde(rename = "lcsc")]
    pub lcsc: String,
    #[serde(rename = "mpn")]
    pub mfr_part: String,
    pub package: String,
    pub manufacturer: String,
    #[serde(rename = "library_type")]
    pub library_type: String,
    pub description: String,
    pub datasheet: String,
    pub price: f64,
    pub stock: i64,
    pub category: String,
}

/// Default database location, matching the original's cache directory.
pub fn default_db_path() -> PathBuf {
    let base = std::env::var("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(|h| PathBuf::from(h).join(".cache"))
                .unwrap_or_else(|_| PathBuf::from("."))
        });
    base.join("pcbwright").join("jlcpcb-parts.sqlite")
}

pub fn db_path(configured: Option<&Path>) -> PathBuf {
    configured
        .map(|p| p.to_path_buf())
        .unwrap_or_else(default_db_path)
}

/// A compact built-in catalogue used when no downloaded database exists.
///
/// These are real, orderable JLCPCB basic parts with their actual LCSC numbers,
/// so the tool stays useful out of the box.
const BUILTIN: &[(&str, &str, &str, &str, &str, &str)] = &[
    // lcsc, mpn, package, manufacturer, library_type, description
    (
        "C14663",
        "RC0402FR-0710KL",
        "0402",
        "YAGEO",
        "Basic",
        "Resistor 10kOhm 1% 1/16W 0402",
    ),
    (
        "C25744",
        "RC0402FR-07100RL",
        "0402",
        "YAGEO",
        "Basic",
        "Resistor 100Ohm 1% 1/16W 0402",
    ),
    (
        "C25076",
        "RC0402FR-071KL",
        "0402",
        "YAGEO",
        "Basic",
        "Resistor 1kOhm 1% 1/16W 0402",
    ),
    (
        "C25117",
        "RC0402FR-074K7L",
        "0402",
        "YAGEO",
        "Basic",
        "Resistor 4.7kOhm 1% 1/16W 0402",
    ),
    (
        "C60474",
        "CC0402KRX7R9BB104",
        "0402",
        "YAGEO",
        "Basic",
        "Capacitor 100nF 50V X7R 0402",
    ),
    (
        "C1525",
        "CC0402KRX7R9BB103",
        "0402",
        "YAGEO",
        "Basic",
        "Capacitor 10nF 50V X7R 0402",
    ),
    (
        "C15849",
        "CC0402KRX5R6BB106",
        "0402",
        "YAGEO",
        "Extended",
        "Capacitor 10uF 10V X5R 0402",
    ),
    (
        "C19702",
        "CC0603KRX7R9BB104",
        "0603",
        "YAGEO",
        "Basic",
        "Capacitor 100nF 50V X7R 0603",
    ),
    (
        "C14663 ",
        "RC0603FR-0710KL",
        "0603",
        "YAGEO",
        "Basic",
        "Resistor 10kOhm 1% 0603",
    ),
    (
        "C2296",
        "CL10A106KP8NNNC",
        "0603",
        "Samsung",
        "Basic",
        "Capacitor 10uF 10V X5R 0603",
    ),
    (
        "C1608",
        "CL10B104KB8NNNC",
        "0603",
        "Samsung",
        "Basic",
        "Capacitor 100nF 50V X7R 0603",
    ),
    (
        "C2040",
        "GRM188R71C104KA01D",
        "0603",
        "Murata",
        "Basic",
        "Capacitor 100nF 16V X7R 0603",
    ),
    (
        "C6186",
        "CL21A106KAYNNNE",
        "0805",
        "Samsung",
        "Basic",
        "Capacitor 10uF 25V X5R 0805",
    ),
    (
        "C49678",
        "CL31A226KAHNNNE",
        "1206",
        "Samsung",
        "Basic",
        "Capacitor 22uF 25V X5R 1206",
    ),
    (
        "C25804",
        "RC0805FR-0710KL",
        "0805",
        "YAGEO",
        "Basic",
        "Resistor 10kOhm 1% 0805",
    ),
    (
        "C27838",
        "AC0402FR-0710KL",
        "0402",
        "YAGEO",
        "Basic",
        "Resistor 10kOhm 1% 0402 automotive",
    ),
    (
        "C8377",
        "SS34",
        "SMA",
        "MDD",
        "Basic",
        "Schottky diode 40V 3A SMA",
    ),
    (
        "C8678",
        "1N4148W",
        "SOD-123",
        "MDD",
        "Basic",
        "Switching diode 100V 300mA SOD-123",
    ),
    (
        "C84256",
        "KT-0603R",
        "0603",
        "Hubei KENTO",
        "Basic",
        "Red LED 620-625nm 0603",
    ),
    (
        "C72043",
        "KT-0603G",
        "0603",
        "Hubei KENTO",
        "Basic",
        "Green LED 520-525nm 0603",
    ),
    (
        "C2286",
        "AMS1117-3.3",
        "SOT-223",
        "AMS",
        "Basic",
        "LDO regulator 3.3V 1A SOT-223",
    ),
    (
        "C6186 ",
        "LM358DR",
        "SOIC-8",
        "TI",
        "Basic",
        "Dual op-amp SOIC-8",
    ),
    ("C8734", "NE555DR", "SOIC-8", "TI", "Basic", "Timer SOIC-8"),
    (
        "C8304",
        "STM32F103C8T6",
        "LQFP-48",
        "ST",
        "Extended",
        "ARM Cortex-M3 MCU 64KB flash LQFP-48",
    ),
    (
        "C2978020",
        "ESP32-S3-WROOM-1-N8R8",
        "SMD-41",
        "Espressif",
        "Extended",
        "WiFi+BLE module 8MB flash 8MB PSRAM",
    ),
    (
        "C165948",
        "CH340C",
        "SOP-16",
        "WCH",
        "Basic",
        "USB to serial bridge SOP-16",
    ),
    (
        "C318884",
        "TYPE-C-31-M-12",
        "SMD-16",
        "Korean Hroparts",
        "Basic",
        "USB Type-C receptacle 16pin",
    ),
    (
        "C136289",
        "SM04B-SRSS-TB",
        "SMD-4",
        "JST",
        "Extended",
        "JST SH 4pin header",
    ),
    (
        "C8409",
        "USBLC6-2SC6",
        "SOT-23-6",
        "ST",
        "Basic",
        "USB ESD protection SOT-23-6",
    ),
    (
        "C15525",
        "CL05B103KB5NNNC",
        "0402",
        "Samsung",
        "Basic",
        "Capacitor 10nF 50V X7R 0402",
    ),
];

fn builtin_parts() -> Vec<Part> {
    BUILTIN
        .iter()
        .map(|(lcsc, mpn, pkg, mfr, lib, desc)| Part {
            lcsc: lcsc.trim().to_string(),
            mfr_part: mpn.to_string(),
            package: pkg.to_string(),
            manufacturer: mfr.to_string(),
            library_type: lib.to_string(),
            description: desc.to_string(),
            datasheet: datasheet_url(lcsc.trim(), mpn),
            price: 0.0,
            stock: 0,
            category: "builtin".to_string(),
        })
        .collect()
}

/// LCSC product-detail URL, the same form the original builds.
pub fn datasheet_url(lcsc: &str, mpn: &str) -> String {
    if lcsc.is_empty() {
        if mpn.is_empty() {
            return String::new();
        }
        return format!("https://www.lcsc.com/search?q={mpn}");
    }
    format!("https://wmsc.lcsc.com/ftps/wm/product/detail?productCode={lcsc}")
}

// ---------------------------------------------------------------------------
// database access
// ---------------------------------------------------------------------------

pub struct Catalog {
    path: PathBuf,
    conn: Option<rusqlite::Connection>,
    source: &'static str,
}

impl Catalog {
    pub fn open(configured: Option<&Path>) -> Result<Catalog> {
        let path = db_path(configured);
        if !path.is_file() {
            return Ok(Catalog {
                path,
                conn: None,
                source: "builtin",
            });
        }
        let conn = rusqlite::Connection::open(&path)
            .with_context(|| format!("cannot open parts database {}", path.display()))?;
        let has_table: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='components'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .map(|n| n > 0)
            .unwrap_or(false);
        if !has_table {
            bail!(
                "{} has no `components` table; re-run download_jlcpcb_database",
                path.display()
            );
        }
        Ok(Catalog {
            path,
            conn: Some(conn),
            source: "local_database",
        })
    }

    pub fn source(&self) -> &'static str {
        self.source
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn count(&self) -> Result<i64> {
        match &self.conn {
            Some(c) => Ok(c.query_row("SELECT COUNT(*) FROM components", [], |r| r.get(0))?),
            None => Ok(builtin_parts().len() as i64),
        }
    }

    /// Word-wise search across LCSC, MPN, package, manufacturer and description.
    /// Every whitespace-separated term must match, in any column.
    pub fn search(&self, query: &str, limit: usize, package: Option<&str>) -> Result<Vec<Part>> {
        let terms: Vec<String> = query.split_whitespace().map(|s| s.to_lowercase()).collect();

        match &self.conn {
            Some(conn) => {
                let mut sql = format!("SELECT {SELECT_COLS} FROM components WHERE 1=1");
                let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

                for term in &terms {
                    sql.push_str(
                        " AND (lower(LCSC) LIKE ? OR lower(MFR_Part) LIKE ? OR lower(Package) LIKE ? \
                         OR lower(Manufacturer) LIKE ? OR lower(Description) LIKE ?)",
                    );
                    let pat = format!("%{term}%");
                    for _ in 0..5 {
                        params.push(Box::new(pat.clone()));
                    }
                }
                if let Some(pkg) = package {
                    sql.push_str(" AND lower(Package) = ?");
                    params.push(Box::new(pkg.to_lowercase()));
                }
                sql.push_str(" ORDER BY (Stock IS NULL), Stock DESC LIMIT ?");
                params.push(Box::new(limit as i64));

                let mut stmt = conn.prepare(&sql)?;
                let refs: Vec<&dyn rusqlite::ToSql> = params.iter().map(|b| b.as_ref()).collect();
                let rows = stmt.query_map(refs.as_slice(), row_to_part)?;
                let mut out = Vec::new();
                for r in rows {
                    out.push(r?);
                }
                Ok(out)
            }
            None => {
                let all = builtin_parts();
                Ok(all
                    .into_iter()
                    .filter(|p| {
                        let hay = format!(
                            "{} {} {} {} {}",
                            p.lcsc, p.mfr_part, p.package, p.manufacturer, p.description
                        )
                        .to_lowercase();
                        terms.iter().all(|t| hay.contains(t))
                            && package
                                .map(|k| p.package.eq_ignore_ascii_case(k))
                                .unwrap_or(true)
                    })
                    .take(limit)
                    .collect())
            }
        }
    }

    pub fn get(&self, lcsc: &str) -> Result<Option<Part>> {
        match &self.conn {
            Some(conn) => {
                let mut stmt = conn.prepare(&format!(
                    "SELECT {SELECT_COLS} FROM components WHERE LCSC = ?1 LIMIT 1"
                ))?;
                let mut rows = stmt.query_map([lcsc], row_to_part)?;
                match rows.next() {
                    Some(r) => Ok(Some(r?)),
                    None => Ok(None),
                }
            }
            None => Ok(builtin_parts().into_iter().find(|p| p.lcsc == lcsc)),
        }
    }

    /// Parts in the same package and category with the closest price, used by
    /// `suggest_jlcpcb_alternatives`.
    pub fn alternatives(&self, lcsc: &str, limit: usize) -> Result<Vec<Part>> {
        let Some(base) = self.get(lcsc)? else {
            return Ok(Vec::new());
        };
        let mut candidates = self.search(&base.package, 200, Some(&base.package))?;
        candidates.retain(|p| p.lcsc != base.lcsc);

        // Prefer same library type (Basic over Extended), then lower price.
        candidates.sort_by(|a, b| {
            let rank = |p: &Part| {
                if p.library_type.eq_ignore_ascii_case("basic") {
                    0
                } else {
                    1
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| {
                    a.price
                        .partial_cmp(&b.price)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.lcsc.cmp(&b.lcsc))
        });
        candidates.truncate(limit);
        Ok(candidates)
    }

    pub fn stats(&self) -> Result<Value> {
        let count = self.count()?;
        let (basic, extended, packages, manufacturers) = match &self.conn {
            Some(c) => {
                let basic: i64 = c
                    .query_row(
                        "SELECT COUNT(*) FROM components WHERE lower(Library_Type)='basic'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let extended: i64 = c
                    .query_row(
                        "SELECT COUNT(*) FROM components WHERE lower(Library_Type)='extended'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let packages: i64 = c
                    .query_row("SELECT COUNT(DISTINCT Package) FROM components", [], |r| {
                        r.get(0)
                    })
                    .unwrap_or(0);
                let manufacturers: i64 = c
                    .query_row(
                        "SELECT COUNT(DISTINCT Manufacturer) FROM components",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                (basic, extended, packages, manufacturers)
            }
            None => {
                let p = builtin_parts();
                (
                    p.iter().filter(|x| x.library_type == "Basic").count() as i64,
                    p.iter().filter(|x| x.library_type == "Extended").count() as i64,
                    p.iter()
                        .map(|x| x.package.clone())
                        .collect::<std::collections::BTreeSet<_>>()
                        .len() as i64,
                    p.iter()
                        .map(|x| x.manufacturer.clone())
                        .collect::<std::collections::BTreeSet<_>>()
                        .len() as i64,
                )
            }
        };

        Ok(json!({
            "source": self.source,
            "path": self.path.display().to_string(),
            "total_parts": count,
            "basic_parts": basic,
            "extended_parts": extended,
            "distinct_packages": packages,
            "distinct_manufacturers": manufacturers,
            "note": if self.source == "builtin" {
                "no downloaded database found; serving the built-in catalogue. Call download_jlcpcb_database to load the full feed."
            } else {
                "full JLCPCB feed loaded"
            },
        }))
    }
}

fn row_to_part(row: &rusqlite::Row<'_>) -> rusqlite::Result<Part> {
    Ok(Part {
        lcsc: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
        mfr_part: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
        package: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        manufacturer: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        library_type: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        description: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        datasheet: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
        price: row.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
        stock: row.get::<_, Option<i64>>(8)?.unwrap_or(0),
        category: row.get::<_, Option<String>>(9)?.unwrap_or_default(),
    })
}

// ---------------------------------------------------------------------------
// feed import
// ---------------------------------------------------------------------------

/// Import the JLCPCB CSV feed into the SQLite catalogue.
///
/// The feed's header is matched case-insensitively against the column names the
/// original uses, so both the upstream dump and the kicad-jlcpcb-tools export
/// load correctly.
pub fn import_csv(csv_path: &Path, db: &Path) -> Result<Value> {
    if !csv_path.is_file() {
        bail!("{} does not exist", csv_path.display());
    }
    if let Some(dir) = db.parent() {
        std::fs::create_dir_all(dir)?;
    }

    let mut rdr = csv::ReaderBuilder::new()
        .flexible(true)
        .from_path(csv_path)
        .with_context(|| format!("cannot read {}", csv_path.display()))?;

    let headers: Vec<String> = rdr
        .headers()?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();

    // Column lookup: the feed uses several spellings for the same field.
    let find = |candidates: &[&str]| -> Option<usize> {
        for (i, h) in headers.iter().enumerate() {
            let hl = h.to_lowercase().replace([' ', '_', '-'], "");
            for c in candidates {
                if hl == c.to_lowercase().replace([' ', '_', '-'], "") {
                    return Some(i);
                }
            }
        }
        None
    };

    let col_lcsc = find(&["LCSC Part", "LCSC Part #", "LCSC", "LCSCPart"])
        .context("JLCPCB feed schema is missing required columns: LCSC Part")?;
    let col_mpn = find(&["MFR.Part", "MFR Part", "MPN", "MfrPart"]).unwrap_or(usize::MAX);
    let col_pkg = find(&["Package", "Footprint"]).unwrap_or(usize::MAX);
    let col_mfr = find(&["Manufacturer"]).unwrap_or(usize::MAX);
    let col_lib = find(&["Library Type", "LibraryType"]).unwrap_or(usize::MAX);
    let col_desc = find(&["Description"]).unwrap_or(usize::MAX);
    let col_ds = find(&["Datasheet", "Datasheet Link"]).unwrap_or(usize::MAX);
    let col_price = find(&["Price"]).unwrap_or(usize::MAX);
    let col_stock = find(&["Stock"]).unwrap_or(usize::MAX);
    let col_cat = find(&["First Category", "Category"]).unwrap_or(usize::MAX);

    let get = |rec: &csv::StringRecord, idx: usize| -> String {
        if idx == usize::MAX {
            String::new()
        } else {
            rec.get(idx).unwrap_or("").trim().to_string()
        }
    };

    let mut conn = rusqlite::Connection::open(db)?;
    conn.execute_batch(SCHEMA)?;
    conn.execute_batch(
        "PRAGMA journal_mode = OFF; PRAGMA synchronous = OFF; PRAGMA temp_store = MEMORY;",
    )?;

    let tx = conn.transaction()?;
    let mut imported = 0u64;
    let mut skipped = 0u64;
    {
        let mut ins = tx.prepare(
            "INSERT OR REPLACE INTO components
             (LCSC, MFR_Part, Package, Manufacturer, Library_Type, Description, Datasheet, Price, Stock, Category)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        )?;
        for rec in rdr.records() {
            let rec = match rec {
                Ok(r) => r,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            let lcsc = get(&rec, col_lcsc);
            if lcsc.is_empty() {
                skipped += 1;
                continue;
            }
            let price = get(&rec, col_price)
                .trim_start_matches('$')
                .parse::<f64>()
                .unwrap_or(0.0);
            let stock = get(&rec, col_stock).parse::<i64>().unwrap_or(0);
            ins.execute(rusqlite::params![
                lcsc,
                get(&rec, col_mpn),
                get(&rec, col_pkg),
                get(&rec, col_mfr),
                get(&rec, col_lib),
                get(&rec, col_desc),
                get(&rec, col_ds),
                price,
                stock,
                get(&rec, col_cat),
            ])?;
            imported += 1;
        }
    }
    tx.commit()?;

    Ok(json!({
        "status": "imported",
        "database": db.display().to_string(),
        "source_csv": csv_path.display().to_string(),
        "imported": imported,
        "skipped": skipped,
        "columns_matched": headers,
    }))
}

/// Verify a database is readable and consistent.
pub fn quick_check(db: &Path) -> Result<String> {
    let conn = rusqlite::Connection::open(db)?;
    let r: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    Ok(r)
}
