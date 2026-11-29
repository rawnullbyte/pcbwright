//! Schematic document model.
//!
//! Everything here operates on the real `.kicad_sch` tree, so a file written by
//! this module opens in KiCad 10 with its symbols, wires and labels intact.

use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::geometry::{point_on_segment, Point, Segment};
use crate::symbols;
use crate::uuid::new_uuid;
use crate::{fmt_num, Document, Sexp};

/// A symbol placed on a sheet.
#[derive(Debug, Clone)]
pub struct Component {
    pub reference: String,
    pub value: String,
    pub lib_id: String,
    pub footprint: String,
    pub unit: u32,
    pub position: Point,
    pub rotation: f64,
    pub uuid: String,
    pub dnp: bool,
    pub in_bom: bool,
    pub on_board: bool,
}

#[derive(Debug, Clone)]
pub struct Wire {
    pub uuid: String,
    pub a: Point,
    pub b: Point,
}

#[derive(Debug, Clone)]
pub struct Label {
    pub uuid: String,
    pub text: String,
    pub kind: LabelKind,
    pub position: Point,
    pub rotation: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelKind {
    Local,
    Global,
    Hierarchical,
}

impl LabelKind {
    pub fn node_name(self) -> &'static str {
        match self {
            LabelKind::Local => "label",
            LabelKind::Global => "global_label",
            LabelKind::Hierarchical => "hierarchical_label",
        }
    }

    pub fn parse(s: &str) -> LabelKind {
        match s {
            "global_label" => LabelKind::Global,
            "hierarchical_label" => LabelKind::Hierarchical,
            _ => LabelKind::Local,
        }
    }
}

/// A schematic file bound to disk.
pub struct Schematic {
    pub doc: Document,
}

impl Schematic {
    pub fn load(path: impl AsRef<Path>) -> Result<Schematic> {
        let doc = Document::load(path)?;
        if doc.root.head() != Some("kicad_sch") {
            bail!("{} is not a KiCad schematic", doc.path.display());
        }
        Ok(Schematic { doc })
    }

    pub fn path(&self) -> &PathBuf {
        &self.doc.path
    }

    pub fn save(&self) -> Result<()> {
        self.doc.save()
    }

    /// Create a new empty A4 schematic at `path`.
    pub fn create(path: impl AsRef<Path>, title: Option<&str>) -> Result<Schematic> {
        let path = path.as_ref().to_path_buf();
        let root = Sexp::list(vec![
            Sexp::atom("kicad_sch"),
            Sexp::list(vec![Sexp::atom("version"), Sexp::atom("20250114")]),
            Sexp::list(vec![Sexp::atom("generator"), Sexp::string("pcbwright")]),
            Sexp::list(vec![Sexp::atom("generator_version"), Sexp::string("10.0")]),
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
            Sexp::list(vec![Sexp::atom("paper"), Sexp::string("A4")]),
            Sexp::list(vec![Sexp::atom("lib_symbols")]),
        ]);
        let mut root = root;
        if let Some(t) = title {
            root.push(Sexp::list(vec![
                Sexp::atom("title_block"),
                Sexp::list(vec![Sexp::atom("title"), Sexp::string(t)]),
            ]));
        }
        root.push(Sexp::list(vec![
            Sexp::atom("sheet_instances"),
            Sexp::list(vec![
                Sexp::atom("path"),
                Sexp::string("/"),
                Sexp::list(vec![Sexp::atom("page"), Sexp::string("1")]),
            ]),
        ]));
        let doc = Document { root, path };
        let s = Schematic { doc };
        s.save()?;
        Ok(s)
    }

    // -- symbols ------------------------------------------------------------

    /// Ensure `lib_id` exists in this sheet's `lib_symbols` cache.
    pub fn ensure_lib_symbol(&mut self, lib_id: &str, pins: &[String]) -> bool {
        let exists = self
            .doc
            .root
            .child("lib_symbols")
            .map(|ls| ls.children("symbol").any(|s| s.arg(1) == Some(lib_id)))
            .unwrap_or(false);
        if exists {
            return false;
        }
        let def = symbols::definition_or_synthesize(lib_id, pins);
        match self.doc.root.child_mut("lib_symbols") {
            Some(ls) => ls.push(def),
            None => self
                .doc
                .root
                .push(Sexp::list(vec![Sexp::atom("lib_symbols"), def])),
        }
        true
    }

    pub fn components(&self) -> Vec<Component> {
        let mut out = Vec::new();
        for sym in self.doc.root.children("symbol") {
            if sym.child("lib_id").is_none() {
                continue;
            }
            let lib_id = sym.value_of("lib_id").unwrap_or("").to_string();
            let (position, rotation) = sym.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
            out.push(Component {
                reference: prop(sym, "Reference").unwrap_or_default(),
                value: prop(sym, "Value").unwrap_or_default(),
                footprint: prop(sym, "Footprint").unwrap_or_default(),
                lib_id,
                unit: sym.number_of("unit").unwrap_or(1.0) as u32,
                position,
                rotation,
                uuid: sym.value_of("uuid").unwrap_or("").to_string(),
                dnp: sym.value_of("dnp") == Some("yes"),
                in_bom: sym.value_of("in_bom") != Some("no"),
                on_board: sym.value_of("on_board") != Some("no"),
            });
        }
        out
    }

    pub fn component(&self, reference: &str) -> Option<Component> {
        self.components()
            .into_iter()
            .find(|c| c.reference == reference)
    }

    fn symbol_mut(&mut self, reference: &str) -> Option<&mut Sexp> {
        let root = &mut self.doc.root;
        let items = root.items_mut()?;
        items.iter_mut().find(|s| {
            s.head() == Some("symbol")
                && s.child("lib_id").is_some()
                && prop(s, "Reference").as_deref() == Some(reference)
        })
    }

    /// Add a placed symbol, creating its library entry when needed.
    pub fn add_component(
        &mut self,
        lib_id: &str,
        reference: &str,
        value: &str,
        footprint: &str,
        position: Point,
        rotation: f64,
    ) -> Result<Component> {
        self.place(ComponentSpec {
            lib_id,
            reference,
            value,
            footprint,
            position,
            rotation,
            pins: &[],
        })
    }

    /// Place a component described by a [`ComponentSpec`].
    ///
    /// `spec.pins` lets the caller name the pins of a synthesised symbol, which
    /// templates need: they know their parts' pin names even when there is no
    /// built-in definition for the part.
    pub fn place(&mut self, spec: ComponentSpec<'_>) -> Result<Component> {
        let ComponentSpec {
            lib_id,
            reference,
            value,
            footprint,
            position,
            rotation,
            pins: pin_names,
        } = spec;

        if lib_id.trim().is_empty() {
            bail!("lib_id must not be empty");
        }
        if self
            .components()
            .iter()
            .any(|c| c.reference == reference && !reference.ends_with('?'))
        {
            bail!("reference {reference} is already placed");
        }

        let def = symbols::definition_or_synthesize(lib_id, pin_names);
        let pin_table = symbols::pins_of(&def);
        self.ensure_lib_symbol(lib_id, pin_names);

        let mut sym = Sexp::list(vec![
            Sexp::atom("symbol"),
            Sexp::list(vec![Sexp::atom("lib_id"), Sexp::string(lib_id)]),
            Sexp::list(vec![
                Sexp::atom("at"),
                Sexp::atom(fmt_num(position.x)),
                Sexp::atom(fmt_num(position.y)),
                Sexp::atom(fmt_num(rotation)),
            ]),
            Sexp::list(vec![Sexp::atom("unit"), Sexp::atom("1")]),
            Sexp::list(vec![Sexp::atom("exclude_from_sim"), Sexp::atom("no")]),
            Sexp::list(vec![Sexp::atom("in_bom"), Sexp::atom("yes")]),
            Sexp::list(vec![Sexp::atom("on_board"), Sexp::atom("yes")]),
            Sexp::list(vec![Sexp::atom("dnp"), Sexp::atom("no")]),
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
        ]);

        let fields = [
            ("Reference", reference.to_string(), false),
            ("Value", value.to_string(), false),
            ("Footprint", footprint.to_string(), true),
            ("Datasheet", "~".to_string(), true),
        ];
        for (i, (name, val, hidden)) in fields.iter().enumerate() {
            let dy = if *hidden { 0.0 } else { i as f64 * 2.54 };
            sym.push(field_property(
                name,
                val,
                Point::new(position.x + 2.54, position.y + dy),
                *hidden,
            ));
        }
        for p in &pin_table {
            sym.push(Sexp::list(vec![
                Sexp::atom("pin"),
                Sexp::string(&p.number),
                Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(new_uuid())]),
            ]));
        }

        self.doc.root.push(sym);
        self.component(reference)
            .context("component vanished after insertion")
    }

    pub fn delete_component(&mut self, reference: &str) -> Result<Component> {
        let removed = self
            .component(reference)
            .with_context(|| format!("no component with reference {reference}"))?;
        if let Some(items) = self.doc.root.items_mut() {
            items.retain(|s| {
                !(s.head() == Some("symbol")
                    && s.child("lib_id").is_some()
                    && prop(s, "Reference").as_deref() == Some(reference))
            });
        }
        Ok(removed)
    }

    pub fn move_component(&mut self, reference: &str, to: Point) -> Result<Component> {
        let node = self
            .symbol_mut(reference)
            .with_context(|| format!("no component with reference {reference}"))?;
        node.set_at(to, None);
        // Keep the visible fields attached to the symbol.
        if let Some(items) = node.items_mut() {
            for item in items.iter_mut() {
                if item.head() == Some("property") {
                    let hidden = item
                        .child("effects")
                        .map(|e| e.child("hide").is_some())
                        .unwrap_or(false);
                    if !hidden {
                        if let Some((_, rot)) = item.at() {
                            item.set_at(Point::new(to.x + 2.54, to.y), Some(rot));
                        }
                    }
                }
            }
        }
        self.component(reference)
            .context("component vanished after move")
    }

    pub fn rotate_component(&mut self, reference: &str, delta: f64) -> Result<Component> {
        let node = self
            .symbol_mut(reference)
            .with_context(|| format!("no component with reference {reference}"))?;
        let (pos, rot) = node.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
        let new_rot = normalize_angle(rot + delta);
        node.set_at(pos, Some(new_rot));
        self.component(reference)
            .context("component vanished after rotate")
    }

    /// Read a symbol field by name, including custom fields such as `LCSC`.
    pub fn property(&self, reference: &str, name: &str) -> Option<String> {
        let root = &self.doc.root;
        root.children("symbol")
            .find(|s| {
                s.child("lib_id").is_some() && prop(s, "Reference").as_deref() == Some(reference)
            })
            .and_then(|s| prop(s, name))
    }

    pub fn set_property(&mut self, reference: &str, name: &str, value: &str) -> Result<()> {
        let node = self
            .symbol_mut(reference)
            .with_context(|| format!("no component with reference {reference}"))?;
        for item in node.items_mut().into_iter().flatten() {
            if item.head() == Some("property") && item.arg(1) == Some(name) {
                if let Some(items) = item.items_mut() {
                    if items.len() > 2 {
                        items[2] = Sexp::string(value);
                    }
                }
                return Ok(());
            }
        }
        let (pos, _) = node.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
        node.push(field_property(name, value, pos, true));
        Ok(())
    }

    /// Absolute positions of every pin of a placed symbol.
    pub fn pin_positions(&self, reference: &str) -> Result<Vec<PinPosition>> {
        let comp = self
            .component(reference)
            .with_context(|| format!("no component with reference {reference}"))?;
        let def = self
            .lib_symbol(lib_id_key(&comp.lib_id))
            .or_else(|| symbols::definition(&comp.lib_id))
            .unwrap_or_else(|| symbols::definition_or_synthesize(&comp.lib_id, &[]));
        let pins = symbols::pins_of(&def);
        Ok(pins
            .into_iter()
            .map(|p| {
                let rotated = crate::geometry::rotate(p.local, Point::new(0.0, 0.0), comp.rotation);
                PinPosition {
                    reference: comp.reference.clone(),
                    number: p.number.clone(),
                    name: p.name.clone(),
                    kind: p.kind.clone(),
                    position: Point::new(comp.position.x + rotated.x, comp.position.y - rotated.y),
                }
            })
            .collect())
    }

    fn lib_symbol(&self, key: &str) -> Option<Sexp> {
        self.doc
            .root
            .child("lib_symbols")?
            .children("symbol")
            .find(|s| s.arg(1) == Some(key))
            .cloned()
    }

    // -- wires --------------------------------------------------------------

    pub fn wires(&self) -> Vec<Wire> {
        let mut out = Vec::new();
        for w in self.doc.root.children("wire") {
            if let Some(seg) = wire_points(w) {
                out.push(Wire {
                    uuid: w.value_of("uuid").unwrap_or("").to_string(),
                    a: seg.a,
                    b: seg.b,
                });
            }
        }
        out
    }

    pub fn add_wire(&mut self, a: Point, b: Point) -> Result<Wire> {
        if a.distance(b) < 1e-9 {
            bail!("wire has zero length");
        }
        if !(Segment::new(a, b).is_orthogonal()) {
            bail!(
                "wire must be horizontal or vertical: ({}, {}) to ({}, {}) is diagonal",
                a.x,
                a.y,
                b.x,
                b.y
            );
        }
        let uuid = new_uuid();
        self.doc.root.push(Sexp::list(vec![
            Sexp::atom("wire"),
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
        Ok(Wire { uuid, a, b })
    }

    pub fn delete_wire(&mut self, uuid: &str) -> Result<Wire> {
        let found = self
            .wires()
            .into_iter()
            .find(|w| w.uuid == uuid)
            .with_context(|| format!("no wire with uuid {uuid}"))?;
        if let Some(items) = self.doc.root.items_mut() {
            items.retain(|s| !(s.head() == Some("wire") && s.value_of("uuid") == Some(uuid)));
        }
        Ok(found)
    }

    // -- labels -------------------------------------------------------------

    pub fn labels(&self) -> Vec<Label> {
        let mut out = Vec::new();
        for kind in [LabelKind::Local, LabelKind::Global, LabelKind::Hierarchical] {
            for l in self.doc.root.children(kind.node_name()) {
                let (pos, rot) = l.at().unwrap_or((Point::new(0.0, 0.0), 0.0));
                out.push(Label {
                    uuid: l.value_of("uuid").unwrap_or("").to_string(),
                    text: l.arg(1).unwrap_or("").to_string(),
                    kind,
                    position: pos,
                    rotation: rot,
                });
            }
        }
        out
    }

    pub fn add_label(
        &mut self,
        text: &str,
        position: Point,
        rotation: f64,
        kind: LabelKind,
    ) -> Result<Label> {
        if text.trim().is_empty() {
            bail!("label text must not be empty");
        }
        let uuid = new_uuid();
        let mut node = vec![
            Sexp::atom(kind.node_name()),
            Sexp::string(text),
            Sexp::list(vec![
                Sexp::atom("at"),
                Sexp::atom(fmt_num(position.x)),
                Sexp::atom(fmt_num(position.y)),
                Sexp::atom(fmt_num(rotation)),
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
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
        ];
        if kind == LabelKind::Global {
            node.insert(
                3,
                Sexp::list(vec![Sexp::atom("shape"), Sexp::atom("input")]),
            );
        }
        self.doc.root.push(Sexp::List(node));
        Ok(Label {
            uuid,
            text: text.to_string(),
            kind,
            position,
            rotation,
        })
    }

    pub fn delete_label(&mut self, uuid: &str) -> Result<Label> {
        let found = self
            .labels()
            .into_iter()
            .find(|l| l.uuid == uuid)
            .with_context(|| format!("no label with uuid {uuid}"))?;
        if let Some(items) = self.doc.root.items_mut() {
            items.retain(|s| {
                !(matches!(
                    s.head(),
                    Some("label") | Some("global_label") | Some("hierarchical_label")
                ) && s.value_of("uuid") == Some(uuid))
            });
        }
        Ok(found)
    }

    // -- junctions and no-connects -----------------------------------------

    pub fn add_junction(&mut self, at: Point) -> Result<String> {
        let uuid = new_uuid();
        self.doc.root.push(Sexp::list(vec![
            Sexp::atom("junction"),
            Sexp::list(vec![
                Sexp::atom("at"),
                Sexp::atom(fmt_num(at.x)),
                Sexp::atom(fmt_num(at.y)),
            ]),
            Sexp::list(vec![Sexp::atom("diameter"), Sexp::atom("0")]),
            Sexp::list(vec![
                Sexp::atom("color"),
                Sexp::atom("0"),
                Sexp::atom("0"),
                Sexp::atom("0"),
                Sexp::atom("0"),
            ]),
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
        ]));
        Ok(uuid)
    }

    pub fn add_no_connect(&mut self, at: Point) -> Result<String> {
        let uuid = new_uuid();
        self.doc.root.push(Sexp::list(vec![
            Sexp::atom("no_connect"),
            Sexp::list(vec![
                Sexp::atom("at"),
                Sexp::atom(fmt_num(at.x)),
                Sexp::atom(fmt_num(at.y)),
            ]),
            Sexp::list(vec![Sexp::atom("uuid"), Sexp::string(&uuid)]),
        ]));
        Ok(uuid)
    }

    pub fn junctions(&self) -> Vec<Point> {
        self.doc
            .root
            .children("junction")
            .filter_map(|j| j.at().map(|(p, _)| p))
            .collect()
    }

    pub fn no_connects(&self) -> Vec<Point> {
        self.doc
            .root
            .children("no_connect")
            .filter_map(|j| j.at().map(|(p, _)| p))
            .collect()
    }

    // -- connectivity -------------------------------------------------------

    /// Build the sheet's netlist from wires, labels and pin positions.
    pub fn netlist(&self) -> Netlist {
        let mut uf = UnionFind::new();
        let mut points: Vec<Point> = Vec::new();

        let key = |p: Point| -> (i64, i64) {
            ((p.x * 100.0).round() as i64, (p.y * 100.0).round() as i64)
        };

        let mut index = BTreeMap::new();
        let intern =
            |p: Point, points: &mut Vec<Point>, index: &mut BTreeMap<(i64, i64), usize>| {
                let k = key(p);
                *index.entry(k).or_insert_with(|| {
                    points.push(p);
                    points.len() - 1
                })
            };

        let wires = self.wires();
        for w in &wires {
            let ia = intern(w.a, &mut points, &mut index);
            let ib = intern(w.b, &mut points, &mut index);
            uf.union(ia, ib);
        }

        // A wire endpoint that lands on another wire joins that net; KiCad only
        // does this at a junction or a pin, so only merge when a junction or pin
        // sits exactly there.
        let mut attachment_points: Vec<Point> = Vec::new();
        attachment_points.extend(self.junctions());
        let mut pin_points: Vec<PinPosition> = Vec::new();
        for c in self.components() {
            if let Ok(pins) = self.pin_positions(&c.reference) {
                pin_points.extend(pins);
            }
        }
        attachment_points.extend(pin_points.iter().map(|p| p.position));
        attachment_points.extend(self.labels().iter().map(|l| l.position));

        for ap in &attachment_points {
            for w in &wires {
                if w.a.distance(*ap) < 1e-6 || w.b.distance(*ap) < 1e-6 {
                    continue;
                }
                if point_on_segment(*ap, w.a, w.b, 1e-6) {
                    let ia = intern(*ap, &mut points, &mut index);
                    let iw = intern(w.a, &mut points, &mut index);
                    uf.union(ia, iw);
                }
            }
        }

        for p in &pin_points {
            let i = intern(p.position, &mut points, &mut index);
            uf.find(i);
        }
        for l in self.labels() {
            let i = intern(l.position, &mut points, &mut index);
            uf.find(i);
        }

        let mut nets: BTreeMap<usize, Net> = BTreeMap::new();
        for (i, p) in points.iter().enumerate() {
            let root = uf.find(i);
            nets.entry(root).or_insert_with(|| Net {
                name: None,
                points: Vec::new(),
                pins: Vec::new(),
                labels: Vec::new(),
            });
            if let Some(n) = nets.get_mut(&root) {
                n.points.push(*p);
            }
        }
        for p in pin_points {
            let i = intern(p.position, &mut points, &mut index);
            let root = uf.find(i);
            if let Some(n) = nets.get_mut(&root) {
                n.pins.push(p);
            }
        }
        for l in self.labels() {
            let i = intern(l.position, &mut points, &mut index);
            let root = uf.find(i);
            if let Some(n) = nets.get_mut(&root) {
                if n.name.is_none() || l.kind == LabelKind::Global {
                    n.name = Some(l.text.clone());
                }
                n.labels.push(l);
            }
        }

        // Power symbols name their net globally, exactly as KiCad resolves them.
        for c in self.components() {
            if !c.lib_id.starts_with("power:") || c.value.is_empty() {
                continue;
            }
            if let Ok(pins) = self.pin_positions(&c.reference) {
                for p in pins {
                    let i = intern(p.position, &mut points, &mut index);
                    let root = uf.find(i);
                    if let Some(n) = nets.get_mut(&root) {
                        if n.name.is_none() {
                            n.name = Some(c.value.clone());
                        }
                    }
                }
            }
        }

        let mut out: Vec<Net> = nets.into_values().collect();
        for n in out.iter_mut() {
            if n.name.is_none() {
                n.name = Some(auto_net_name(n));
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Netlist { nets: out }
    }

    pub fn net_for_pin(&self, reference: &str, pin: &str) -> Option<String> {
        self.netlist()
            .nets
            .into_iter()
            .find(|n| {
                n.pins
                    .iter()
                    .any(|p| p.reference == reference && p.number == pin)
            })
            .and_then(|n| n.name)
    }

    pub fn nets_for_component(&self, reference: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for n in self.netlist().nets {
            for p in n.pins.iter().filter(|p| p.reference == reference) {
                out.push((p.number.clone(), n.name.clone().unwrap_or_default()));
            }
        }
        out
    }
}

fn auto_net_name(net: &Net) -> String {
    match net.pins.first() {
        Some(p) => format!("Net-({}-Pad{})", p.reference, p.number),
        None => "unconnected-".to_string() + &new_uuid()[..8],
    }
}

fn lib_id_key(lib_id: &str) -> &str {
    lib_id
}

fn prop(sym: &Sexp, name: &str) -> Option<String> {
    sym.children("property")
        .find(|p| p.arg(1) == Some(name))
        .and_then(|p| p.arg(2))
        .map(|s| s.to_string())
}

fn field_property(name: &str, value: &str, at: Point, hidden: bool) -> Sexp {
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
        Sexp::list(vec![Sexp::atom("justify"), Sexp::atom("left")]),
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

fn wire_points(w: &Sexp) -> Option<Segment> {
    let pts = w.child("pts")?;
    let xy: Vec<Point> = pts
        .children("xy")
        .filter_map(|p| {
            let x = p.arg(1)?.parse().ok()?;
            let y = p.arg(2)?.parse().ok()?;
            Some(Point::new(x, y))
        })
        .collect();
    if xy.len() < 2 {
        return None;
    }
    Some(Segment::new(xy[0], xy[1]))
}

fn normalize_angle(a: f64) -> f64 {
    let mut r = a % 360.0;
    if r < 0.0 {
        r += 360.0;
    }
    r
}

// ---------------------------------------------------------------------------

/// Everything needed to place one symbol on a sheet.
#[derive(Debug, Clone)]
pub struct ComponentSpec<'a> {
    pub lib_id: &'a str,
    pub reference: &'a str,
    pub value: &'a str,
    pub footprint: &'a str,
    pub position: Point,
    pub rotation: f64,
    /// Pin names for a synthesised symbol; empty uses the built-in definition.
    pub pins: &'a [String],
}

#[derive(Debug, Clone)]
pub struct PinPosition {
    pub reference: String,
    pub number: String,
    pub name: String,
    pub kind: String,
    pub position: Point,
}

#[derive(Debug, Clone)]
pub struct Net {
    pub name: Option<String>,
    pub points: Vec<Point>,
    pub pins: Vec<PinPosition>,
    pub labels: Vec<Label>,
}

#[derive(Debug, Clone)]
pub struct Netlist {
    pub nets: Vec<Net>,
}

impl Netlist {
    pub fn named(&self, name: &str) -> Option<&Net> {
        self.nets.iter().find(|n| n.name.as_deref() == Some(name))
    }

    pub fn pin_count(&self, name: &str) -> usize {
        self.named(name).map(|n| n.pins.len()).unwrap_or(0)
    }

    /// Nets with fewer than two pins, i.e. floating pins KiCad would flag.
    pub fn single_pin_nets(&self) -> Vec<&Net> {
        self.nets.iter().filter(|n| n.pins.len() == 1).collect()
    }
}

// ---------------------------------------------------------------------------

struct UnionFind {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl UnionFind {
    fn new() -> UnionFind {
        UnionFind {
            parent: Vec::new(),
            rank: Vec::new(),
        }
    }

    fn ensure(&mut self, i: usize) {
        while self.parent.len() <= i {
            self.parent.push(self.parent.len());
            self.rank.push(0);
        }
    }

    fn find(&mut self, i: usize) -> usize {
        self.ensure(i);
        let mut root = i;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        let mut cur = i;
        while self.parent[cur] != root {
            let next = self.parent[cur];
            self.parent[cur] = root;
            cur = next;
        }
        root
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return;
        }
        let (ra, rb) = if self.rank[ra] < self.rank[rb] {
            (rb, ra)
        } else {
            (ra, rb)
        };
        self.parent[rb] = ra;
        if self.rank[ra] == self.rank[rb] {
            self.rank[ra] += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!("pcbwright-test-{}-{}", name, std::process::id()));
        p
    }

    #[test]
    fn round_trip_preserves_unknown_nodes() {
        let src = "(kicad_sch (version 20250114) (unknown_node (foo bar)) (wire (pts (xy 0 0) (xy 10 0))))";
        let tree = crate::parse(src).unwrap();
        let out = crate::to_string(&tree);
        let reparsed = crate::parse(&out).unwrap();
        assert_eq!(tree, reparsed);
        assert!(out.contains("unknown_node"));
    }

    #[test]
    fn add_component_and_wire() {
        let path = temp_path("sch");
        let mut s = Schematic::create(&path, Some("t")).unwrap();
        let c = s
            .add_component(
                "Device:R",
                "R1",
                "10k",
                "Resistor_SMD:R_0402",
                Point::new(100.0, 100.0),
                0.0,
            )
            .unwrap();
        assert_eq!(c.reference, "R1");
        assert_eq!(s.components().len(), 1);
        let w = s
            .add_wire(Point::new(100.0, 103.81), Point::new(120.0, 103.81))
            .unwrap();
        assert!(!w.uuid.is_empty());
        s.save().unwrap();
        let re = Schematic::load(&path).unwrap();
        assert_eq!(re.components().len(), 1);
        assert_eq!(re.wires().len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn diagonal_wire_is_rejected() {
        let path = temp_path("diag");
        let mut s = Schematic::create(&path, None).unwrap();
        assert!(s
            .add_wire(Point::new(0.0, 0.0), Point::new(5.0, 5.0))
            .is_err());
        let _ = std::fs::remove_file(&path);
    }
}
