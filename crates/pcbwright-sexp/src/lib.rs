//! S-expression engine for KiCad files.
//!
//! KiCad 10 stores schematics, boards, footprints, symbol libraries and project
//! worksheets as s-expressions. This crate provides a lossless tree, a parser,
//! a writer that produces files KiCad accepts, and typed views for the parts we
//! edit (schematic, board).
//!
//! Design rule: parsing keeps *everything*, including nodes we do not
//! understand, so writing a file back never drops data the user had.

use anyhow::{bail, Context, Result};
use std::fmt;
use std::path::{Path, PathBuf};

pub mod board;
pub mod geometry;
pub mod schematic;
pub mod symbols;
pub mod uuid;

pub use geometry::Point;

/// A KiCad s-expression node.
#[derive(Debug, Clone, PartialEq)]
pub enum Sexp {
    /// A bare token: `symbol`, `yes`, `1.27`, `Device:R`.
    Atom(String),
    /// A quoted string: `"Reference"`, `"R1"`.
    Str(String),
    /// A parenthesised list.
    List(Vec<Sexp>),
}

impl Sexp {
    pub fn atom(s: impl Into<String>) -> Sexp {
        Sexp::Atom(s.into())
    }

    pub fn string(s: impl Into<String>) -> Sexp {
        Sexp::Str(s.into())
    }

    pub fn list(items: impl IntoIterator<Item = Sexp>) -> Sexp {
        Sexp::List(items.into_iter().collect())
    }

    /// The list head, e.g. `symbol` for `(symbol "Device:R" ...)`.
    pub fn head(&self) -> Option<&str> {
        match self {
            Sexp::List(items) => items.first().and_then(|s| s.as_str()),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Sexp::Atom(s) | Sexp::Str(s) => Some(s),
            Sexp::List(_) => None,
        }
    }

    pub fn items(&self) -> &[Sexp] {
        match self {
            Sexp::List(items) => items,
            _ => &[],
        }
    }

    pub fn items_mut(&mut self) -> Option<&mut Vec<Sexp>> {
        match self {
            Sexp::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn is_list(&self) -> bool {
        matches!(self, Sexp::List(_))
    }

    /// First child list whose head equals `name`.
    pub fn child(&self, name: &str) -> Option<&Sexp> {
        self.items().iter().find(|s| s.head() == Some(name))
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Sexp> {
        match self {
            Sexp::List(items) => items.iter_mut().find(|s| s.head() == Some(name)),
            _ => None,
        }
    }

    /// All child lists whose head equals `name`.
    pub fn children<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Sexp> + 'a {
        self.items().iter().filter(move |s| s.head() == Some(name))
    }

    /// N-th atom argument of this list (0 = head).
    pub fn arg(&self, n: usize) -> Option<&str> {
        self.items().get(n).and_then(|s| s.as_str())
    }

    /// Value of `(name value ...)` child, as a string.
    pub fn value_of(&self, name: &str) -> Option<&str> {
        self.child(name).and_then(|c| c.arg(1))
    }

    /// Numeric value of `(name value ...)` child.
    pub fn number_of(&self, name: &str) -> Option<f64> {
        self.value_of(name).and_then(|v| v.parse().ok())
    }

    /// `(at x y [rot])` child as a point plus optional rotation.
    pub fn at(&self) -> Option<(Point, f64)> {
        let at = self.child("at")?;
        let x = at.arg(1)?.parse().ok()?;
        let y = at.arg(2)?.parse().ok()?;
        let rot = at.arg(3).and_then(|r| r.parse().ok()).unwrap_or(0.0);
        Some((Point::new(x, y), rot))
    }

    pub fn set_at(&mut self, p: Point, rot: Option<f64>) {
        if let Some(at) = self.child_mut("at") {
            if let Some(items) = at.items_mut() {
                if items.len() > 1 {
                    items[1] = Sexp::atom(fmt_num(p.x));
                }
                if items.len() > 2 {
                    items[2] = Sexp::atom(fmt_num(p.y));
                }
                if let Some(r) = rot {
                    if items.len() > 3 {
                        items[3] = Sexp::atom(fmt_num(r));
                    } else {
                        items.push(Sexp::atom(fmt_num(r)));
                    }
                }
            }
        }
    }

    pub fn push(&mut self, node: Sexp) {
        if let Sexp::List(items) = self {
            items.push(node);
        }
    }

    /// Replace the first child list with head `name`, or append it.
    pub fn set_child(&mut self, node: Sexp) {
        let name = match node.head() {
            Some(n) => n.to_string(),
            None => return,
        };
        if let Sexp::List(items) = self {
            if let Some(slot) = items.iter_mut().find(|s| s.head() == Some(name.as_str())) {
                *slot = node;
            } else {
                items.push(node);
            }
        }
    }

    pub fn remove_children(&mut self, name: &str) -> usize {
        match self {
            Sexp::List(items) => {
                let before = items.len();
                items.retain(|s| s.head() != Some(name));
                before - items.len()
            }
            _ => 0,
        }
    }
}

/// Format a float the way KiCad does: no exponent, no trailing zeros.
pub fn fmt_num(v: f64) -> String {
    if v == v.trunc() && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    let s = format!("{:.6}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    if s.is_empty() || s == "-" {
        "0".to_string()
    } else {
        s
    }
}

// ---------------------------------------------------------------------------
// parser
// ---------------------------------------------------------------------------

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() {
            match self.b[self.i] {
                b' ' | b'\t' | b'\r' | b'\n' => self.i += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn value(&mut self) -> Result<Sexp> {
        self.skip_ws();
        match self.peek() {
            Some(b'(') => self.list(),
            Some(b'"') => self.string(),
            Some(_) => self.atom(),
            None => bail!("unexpected end of input"),
        }
    }

    fn list(&mut self) -> Result<Sexp> {
        self.i += 1; // consume '('
        let mut out = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                Some(b')') => {
                    self.i += 1;
                    return Ok(Sexp::List(out));
                }
                Some(_) => out.push(self.value()?),
                None => bail!("unterminated list"),
            }
        }
    }

    fn string(&mut self) -> Result<Sexp> {
        self.i += 1; // consume '"'
        let mut s = String::new();
        while let Some(c) = self.peek() {
            self.i += 1;
            match c {
                b'"' => return Ok(Sexp::Str(s)),
                b'\\' => {
                    let e = self.peek().context("escape at end of string")?;
                    self.i += 1;
                    match e {
                        b'n' => s.push('\n'),
                        b'r' => s.push('\r'),
                        b't' => s.push('\t'),
                        b'\\' => s.push('\\'),
                        b'"' => s.push('"'),
                        other => {
                            // KiCad passes unknown escapes through verbatim.
                            s.push('\\');
                            s.push(other as char);
                        }
                    }
                }
                other => {
                    // Input is UTF-8; copy raw bytes through.
                    let start = self.i - 1;
                    let mut end = self.i;
                    while end < self.b.len() && (self.b[end] & 0xC0) == 0x80 {
                        end += 1;
                    }
                    self.i = end;
                    s.push_str(std::str::from_utf8(&self.b[start..end]).unwrap_or(""));
                    let _ = other;
                }
            }
        }
        bail!("unterminated string")
    }

    fn atom(&mut self) -> Result<Sexp> {
        let start = self.i;
        while let Some(c) = self.peek() {
            match c {
                b' ' | b'\t' | b'\r' | b'\n' | b'(' | b')' | b'"' => break,
                _ => self.i += 1,
            }
        }
        let s = std::str::from_utf8(&self.b[start..self.i])
            .context("atom is not valid UTF-8")?
            .to_string();
        Ok(Sexp::Atom(s))
    }
}

/// Parse one s-expression, requiring the whole input to be consumed.
pub fn parse(input: &str) -> Result<Sexp> {
    let mut p = Parser {
        b: input.as_bytes(),
        i: 0,
    };
    let v = p.value()?;
    p.skip_ws();
    if p.i != p.b.len() {
        bail!("trailing data at byte {}", p.i);
    }
    Ok(v)
}

/// Parse the first s-expression and ignore the rest.
pub fn parse_prefix(input: &str) -> Result<Sexp> {
    let mut p = Parser {
        b: input.as_bytes(),
        i: 0,
    };
    p.value()
}

// ---------------------------------------------------------------------------
// writer
// ---------------------------------------------------------------------------

impl fmt::Display for Sexp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&to_string(self))
    }
}

pub fn to_string(node: &Sexp) -> String {
    let mut out = String::new();
    write_node(node, &mut out, 0);
    out
}

fn write_node(node: &Sexp, out: &mut String, indent: usize) {
    match node {
        Sexp::Atom(a) => out.push_str(a),
        Sexp::Str(s) => {
            out.push('"');
            for c in s.chars() {
                match c {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c => out.push(c),
                }
            }
            out.push('"');
        }
        Sexp::List(items) => {
            if items.is_empty() {
                out.push_str("()");
                return;
            }
            // A list stays on one line unless it holds nested lists.
            let nested = items.iter().any(|s| s.is_list());
            out.push('(');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    if nested {
                        out.push('\n');
                        out.push_str(&"  ".repeat(indent + 1));
                    } else {
                        out.push(' ');
                    }
                }
                write_node(item, out, indent + 1);
            }
            if nested {
                out.push('\n');
                out.push_str(&"  ".repeat(indent));
            }
            out.push(')');
        }
    }
}

// ---------------------------------------------------------------------------
// document helpers
// ---------------------------------------------------------------------------

/// A parsed KiCad document bound to a path, written back atomically.
#[derive(Debug, Clone)]
pub struct Document {
    pub root: Sexp,
    pub path: PathBuf,
}

impl Document {
    pub fn load(path: impl AsRef<Path>) -> Result<Document> {
        let path = path.as_ref().to_path_buf();
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let root = parse(&text).with_context(|| format!("cannot parse {}", path.display()))?;
        Ok(Document { root, path })
    }

    /// Write via a temporary file plus rename, so a crash cannot truncate the
    /// user's schematic.
    pub fn save(&self) -> Result<()> {
        let text = to_string(&self.root);
        atomic_write(&self.path, &text)
    }

    pub fn save_as(&mut self, path: impl AsRef<Path>) -> Result<()> {
        self.path = path.as_ref().to_path_buf();
        self.save()
    }

    pub fn version(&self) -> Option<&str> {
        self.root.value_of("version")
    }

    pub fn generator(&self) -> Option<&str> {
        self.root.value_of("generator")
    }
}

pub fn atomic_write(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("kicad")
    ));
    std::fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}
