//! PCB document model: footprints, tracks, layers, nets, board outline.

use anyhow::{bail, Context, Result};
use std::path::Path;

use crate::geometry::{Bounds, Point};
use crate::{fmt_num, Document, Sexp};

#[derive(Debug, Clone)]
pub struct Footprint {
    pub reference: String,
    pub value: String,
    pub library_link: String,
    pub position: Point,
    pub rotation: f64,
    pub layer: String,
    pub uuid: String,
    pub pads: Vec<Pad>,
}

#[derive(Debug, Clone)]
pub struct Pad {
    pub number: String,
    pub net: Option<String>,
    pub position: Point,
    pub kind: String,
}

#[derive(Debug, Clone)]
pub struct Track {
    pub uuid: String,
    pub net: Option<String>,
    pub layer: String,
    pub a: Point,
    pub b: Point,
    pub width: f64,
}

pub struct Board {
    pub doc: Document,
}

impl Board {
    pub fn load(path: impl AsRef<Path>) -> Result<Board> {
        let doc = Document::load(path)?;
        if doc.root.head() != Some("kicad_pcb") {
            bail!("{} is not a KiCad board", doc.path.display());
        }
        Ok(Board { doc })
    }

    pub fn save(&self) -> Result<()> {
        self.doc.save()
    }

    pub fn path(&self) -> &std::path::PathBuf {
        &self.doc.path
    }

    pub fn copper_layers(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(layers) = self.doc.root.child("layers") {
            for l in layers.items() {
                if let Sexp::List(parts) = l {
                    // Layers are `(id "Name" type [user-name])`.
                    if let (Some(name), Some(kind)) = (parts.get(1), parts.get(2)) {
                        let name = name.as_str().unwrap_or("");
                        let kind = kind.as_str().unwrap_or("");
                        if kind.starts_with("signal") || kind == "power" || kind == "mixed" {
                            out.push(name.to_string());
                        }
                    }
                }
            }
        }
        out
    }

    pub fn footprints(&self) -> Vec<Footprint> {
        let mut out = Vec::new();
        for fp in self.doc.root.children("footprint") {
            let (position, rotation) = fp.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
            let mut pads = Vec::new();
            for pad in fp.children("pad") {
                let number = pad.arg(1).unwrap_or("").to_string();
                let kind = pad.arg(2).unwrap_or("").to_string();
                let (pos, _) = pad.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
                let net = pad
                    .child("net")
                    .and_then(|n| n.arg(2))
                    .map(|s| s.to_string());
                pads.push(Pad {
                    number,
                    net,
                    position: Point::new(position.x + pos.x, position.y + pos.y),
                    kind,
                });
            }
            out.push(Footprint {
                reference: prop(fp, "Reference").unwrap_or_default(),
                value: prop(fp, "Value").unwrap_or_default(),
                library_link: fp.value_of("library_link").unwrap_or("").to_string(),
                position,
                rotation,
                layer: fp.value_of("layer").unwrap_or("").to_string(),
                uuid: fp.value_of("uuid").unwrap_or("").to_string(),
                pads,
            });
        }
        out
    }

    pub fn tracks(&self) -> Vec<Track> {
        let mut out = Vec::new();
        for seg in self.doc.root.children("segment") {
            // Segments carry `(start x y)` and `(end x y)`, not `(at ...)`.
            let a = xy_of(seg, "start").unwrap_or(Point::new(0.0, 0.0));
            let b = xy_of(seg, "end").unwrap_or(a);
            out.push(Track {
                uuid: seg.value_of("uuid").unwrap_or("").to_string(),
                net: seg
                    .child("net")
                    .and_then(|n| n.arg(2))
                    .map(|s| s.to_string()),
                layer: seg.value_of("layer").unwrap_or("").to_string(),
                a,
                b,
                width: seg.number_of("width").unwrap_or(0.0),
            });
        }
        out
    }

    pub fn vias(&self) -> usize {
        self.doc.root.children("via").count()
    }

    /// Outline segments drawn on Edge.Cuts.
    pub fn outline(&self) -> Vec<(Point, Point)> {
        let mut out = Vec::new();
        for item in self.doc.root.items() {
            let on_edge = item.value_of("layer") == Some("Edge.Cuts");
            if !on_edge {
                continue;
            }
            match item.head() {
                Some("gr_line") => {
                    if let (Some(a), Some(b)) = (xy_of(item, "start"), xy_of(item, "end")) {
                        out.push((a, b));
                    }
                }
                Some("gr_rect") => {
                    if let (Some(a), Some(b)) = (xy_of(item, "start"), xy_of(item, "end")) {
                        out.push((a, Point::new(b.x, a.y)));
                        out.push((Point::new(b.x, a.y), b));
                        out.push((b, Point::new(a.x, b.y)));
                        out.push((Point::new(a.x, b.y), a));
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn outline_bounds(&self) -> Bounds {
        let mut b = Bounds::empty();
        for (a, c) in self.outline() {
            b.include(a);
            b.include(c);
        }
        b
    }

    pub fn net_names(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .doc
            .root
            .children("net")
            .filter_map(|n| n.arg(2).map(|s| s.to_string()))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

fn prop(fp: &Sexp, name: &str) -> Option<String> {
    fp.children("property")
        .find(|p| p.arg(1) == Some(name))
        .and_then(|p| p.arg(2))
        .map(|s| s.to_string())
}

fn xy_of(node: &Sexp, name: &str) -> Option<Point> {
    let c = node.child(name)?;
    let x = c.arg(1)?.parse().ok()?;
    let y = c.arg(2)?.parse().ok()?;
    Some(Point::new(x, y))
}

/// Minimal board used when a project has none yet.
pub fn create(path: impl AsRef<Path>) -> Result<Board> {
    let path = path.as_ref().to_path_buf();
    let root = Sexp::list(vec![
        Sexp::atom("kicad_pcb"),
        Sexp::list(vec![Sexp::atom("version"), Sexp::atom("20250114")]),
        Sexp::list(vec![Sexp::atom("generator"), Sexp::string("pcbwright")]),
        Sexp::list(vec![Sexp::atom("generator_version"), Sexp::string("10.0")]),
        Sexp::list(vec![
            Sexp::atom("general"),
            Sexp::list(vec![Sexp::atom("thickness"), Sexp::atom("1.6")]),
            Sexp::list(vec![Sexp::atom("legacy_teardrops"), Sexp::atom("no")]),
        ]),
        Sexp::list(vec![Sexp::atom("paper"), Sexp::string("A4")]),
        Sexp::list(vec![
            Sexp::atom("layers"),
            Sexp::list(vec![
                Sexp::atom("0"),
                Sexp::string("F.Cu"),
                Sexp::atom("signal"),
            ]),
            Sexp::list(vec![
                Sexp::atom("31"),
                Sexp::string("B.Cu"),
                Sexp::atom("signal"),
            ]),
            Sexp::list(vec![
                Sexp::atom("36"),
                Sexp::string("B.SilkS"),
                Sexp::atom("user"),
                Sexp::string("b.silkscreen"),
            ]),
            Sexp::list(vec![
                Sexp::atom("37"),
                Sexp::string("F.SilkS"),
                Sexp::atom("user"),
                Sexp::string("f.silkscreen"),
            ]),
            Sexp::list(vec![
                Sexp::atom("44"),
                Sexp::string("Edge.Cuts"),
                Sexp::atom("user"),
            ]),
        ]),
        Sexp::list(vec![
            Sexp::atom("setup"),
            Sexp::list(vec![Sexp::atom("pad_to_mask_clearance"), Sexp::atom("0")]),
        ]),
        Sexp::list(vec![Sexp::atom("net"), Sexp::atom("0"), Sexp::string("")]),
    ]);
    let doc = Document { root, path };
    let b = Board { doc };
    b.save()?;
    Ok(b)
}

/// Write a rectangular board outline, replacing any existing one.
pub fn set_rect_outline(board: &mut Board, width: f64, height: f64, origin: Point) -> Result<()> {
    if width <= 0.0 || height <= 0.0 {
        bail!("board width and height must be positive");
    }
    if let Some(items) = board.doc.root.items_mut() {
        items.retain(|i| {
            !(matches!(i.head(), Some("gr_line") | Some("gr_rect") | Some("gr_arc"))
                && i.value_of("layer") == Some("Edge.Cuts"))
        });
    }
    let corners = [
        (origin, Point::new(origin.x + width, origin.y)),
        (
            Point::new(origin.x + width, origin.y),
            Point::new(origin.x + width, origin.y + height),
        ),
        (
            Point::new(origin.x + width, origin.y + height),
            Point::new(origin.x, origin.y + height),
        ),
        (Point::new(origin.x, origin.y + height), origin),
    ];
    for (a, b) in corners {
        board.doc.root.push(Sexp::list(vec![
            Sexp::atom("gr_line"),
            Sexp::list(vec![
                Sexp::atom("start"),
                Sexp::atom(fmt_num(a.x)),
                Sexp::atom(fmt_num(a.y)),
            ]),
            Sexp::list(vec![
                Sexp::atom("end"),
                Sexp::atom(fmt_num(b.x)),
                Sexp::atom(fmt_num(b.y)),
            ]),
            Sexp::list(vec![
                Sexp::atom("stroke"),
                Sexp::list(vec![Sexp::atom("width"), Sexp::atom("0.1")]),
                Sexp::list(vec![Sexp::atom("type"), Sexp::atom("default")]),
            ]),
            Sexp::list(vec![Sexp::atom("layer"), Sexp::string("Edge.Cuts")]),
            Sexp::list(vec![
                Sexp::atom("uuid"),
                Sexp::string(crate::uuid::new_uuid()),
            ]),
        ]));
    }
    Ok(())
}

/// Read a board, mutate it, and write it back atomically.
pub fn with_board<T>(path: impl AsRef<Path>, f: impl FnOnce(&mut Board) -> Result<T>) -> Result<T> {
    let mut board = Board::load(path).context("cannot open board")?;
    let out = f(&mut board)?;
    board.save()?;
    Ok(out)
}
