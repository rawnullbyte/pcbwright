//! Geometry primitives used by schematic and board editing.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    pub fn distance(self, other: Point) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }

    pub fn snapped(self, grid: f64) -> Point {
        if grid <= 0.0 {
            return self;
        }
        Point::new(
            (self.x / grid).round() * grid,
            (self.y / grid).round() * grid,
        )
    }

    pub fn midpoint(self, other: Point) -> Point {
        Point::new((self.x + other.x) / 2.0, (self.y + other.y) / 2.0)
    }

    pub fn offset(self, dx: f64, dy: f64) -> Point {
        Point::new(self.x + dx, self.y + dy)
    }
}

impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Bounds {
    pub fn new(min: Point, max: Point) -> Bounds {
        Bounds { min, max }
    }

    pub fn empty() -> Bounds {
        Bounds {
            min: Point::new(f64::INFINITY, f64::INFINITY),
            max: Point::new(f64::NEG_INFINITY, f64::NEG_INFINITY),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x || self.min.y > self.max.y
    }

    pub fn include(&mut self, p: Point) {
        self.min.x = self.min.x.min(p.x);
        self.min.y = self.min.y.min(p.y);
        self.max.x = self.max.x.max(p.x);
        self.max.y = self.max.y.max(p.y);
    }

    pub fn width(&self) -> f64 {
        if self.is_empty() {
            0.0
        } else {
            self.max.x - self.min.x
        }
    }

    pub fn height(&self) -> f64 {
        if self.is_empty() {
            0.0
        } else {
            self.max.y - self.min.y
        }
    }
}

/// A straight segment, used for wires, buses and board tracks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub a: Point,
    pub b: Point,
}

impl Segment {
    pub fn new(a: Point, b: Point) -> Segment {
        Segment { a, b }
    }

    pub fn is_horizontal(&self) -> bool {
        (self.a.y - self.b.y).abs() < 1e-9
    }

    pub fn is_vertical(&self) -> bool {
        (self.a.x - self.b.x).abs() < 1e-9
    }

    pub fn length(&self) -> f64 {
        self.a.distance(self.b)
    }

    /// True when the segment is axis aligned, which KiCad wires must be.
    pub fn is_orthogonal(&self) -> bool {
        self.is_horizontal() || self.is_vertical()
    }

    pub fn touches(&self, p: Point, tolerance: f64) -> bool {
        point_on_segment(p, self.a, self.b, tolerance)
    }
}

pub fn point_on_segment(p: Point, a: Point, b: Point, tolerance: f64) -> bool {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let apx = p.x - a.x;
    let apy = p.y - a.y;
    let cross = abx * apy - aby * apx;
    let len = (abx * abx + aby * aby).sqrt();
    if len < 1e-12 {
        return a.distance(p) <= tolerance;
    }
    if cross.abs() / len > tolerance {
        return false;
    }
    let dot = apx * abx + apy * aby;
    dot >= -tolerance && dot <= len * len + tolerance
}

/// Rotate a point around an origin by a KiCad rotation in degrees.
pub fn rotate(p: Point, origin: Point, degrees: f64) -> Point {
    let rad = degrees.to_radians();
    let (sin, cos) = rad.sin_cos();
    let dx = p.x - origin.x;
    let dy = p.y - origin.y;
    Point::new(
        origin.x + dx * cos - dy * sin,
        origin.y + dx * sin + dy * cos,
    )
}

/// Mirror a point across an axis, as KiCad does for flipped footprints.
pub fn mirror(p: Point, origin: Point, horizontal: bool) -> Point {
    if horizontal {
        Point::new(p.x, origin.y - (p.y - origin.y))
    } else {
        Point::new(origin.x - (p.x - origin.x), p.y)
    }
}
