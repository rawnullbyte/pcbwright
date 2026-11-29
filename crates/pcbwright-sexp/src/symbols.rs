//! Embedded symbol library.
//!
//! A KiCad schematic is only valid if every `lib_id` it references also exists in
//! the sheet's `(lib_symbols ...)` cache. This module supplies real KiCad-format
//! definitions for the common parts, and synthesises a correct placeholder for
//! anything else so a generated schematic always opens in KiCad.

use crate::uuid::new_uuid;
use crate::{parse, Sexp};

/// Definitions copied from the standard KiCad symbol libraries, in the exact
/// shape KiCad writes into a sheet's `lib_symbols` block.
const BUILTIN: &[(&str, &str)] = &[
    (
        "Device:R",
        r##"(symbol "Device:R" (pin_numbers (hide yes)) (pin_names (offset 0)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "R" (at 2.032 0 90) (effects (font (size 1.27 1.27))))
  (property "Value" "R" (at 0 0 90) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at -1.778 0 90) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "~" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Resistor" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "R_0_1"
    (rectangle (start -1.016 -2.54) (end 1.016 2.54) (stroke (width 0.254) (type default)) (fill (type none))))
  (symbol "R_1_1"
    (pin passive line (at 0 3.81 270) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    (pin passive line (at 0 -3.81 90) (length 1.27) (name "~" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))))"##,
    ),
    (
        "Device:C",
        r##"(symbol "Device:C" (pin_numbers (hide yes)) (pin_names (offset 0.254)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "C" (at 0.635 2.54 0) (effects (font (size 1.27 1.27)) (justify left)))
  (property "Value" "C" (at 0.635 -2.54 0) (effects (font (size 1.27 1.27)) (justify left)))
  (property "Footprint" "" (at 0.9652 -3.81 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "~" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Unpolarized capacitor" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "C_0_1"
    (polyline (pts (xy -2.032 -0.762) (xy 2.032 -0.762)) (stroke (width 0.508) (type default)) (fill (type none)))
    (polyline (pts (xy -2.032 0.762) (xy 2.032 0.762)) (stroke (width 0.508) (type default)) (fill (type none))))
  (symbol "C_1_1"
    (pin passive line (at 0 3.81 270) (length 2.794) (name "~" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    (pin passive line (at 0 -3.81 90) (length 2.794) (name "~" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))))"##,
    ),
    (
        "Device:L",
        r##"(symbol "Device:L" (pin_numbers (hide yes)) (pin_names (offset 1.016) (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "L" (at -1.27 0 90) (effects (font (size 1.27 1.27))))
  (property "Value" "L" (at 1.905 0 90) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "~" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Inductor" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "L_0_1"
    (arc (start 0 -2.54) (mid 0.6323 -1.905) (end 0 -1.27) (stroke (width 0) (type default)) (fill (type none)))
    (arc (start 0 -1.27) (mid 0.6323 -0.635) (end 0 0) (stroke (width 0) (type default)) (fill (type none)))
    (arc (start 0 0) (mid 0.6323 0.635) (end 0 1.27) (stroke (width 0) (type default)) (fill (type none)))
    (arc (start 0 1.27) (mid 0.6323 1.905) (end 0 2.54) (stroke (width 0) (type default)) (fill (type none))))
  (symbol "L_1_1"
    (pin passive line (at 0 3.81 270) (length 1.27) (name "1" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    (pin passive line (at 0 -3.81 90) (length 1.27) (name "2" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))))"##,
    ),
    (
        "Device:D",
        r##"(symbol "Device:D" (pin_numbers (hide yes)) (pin_names (offset 1.016) (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "D" (at 0 2.54 0) (effects (font (size 1.27 1.27))))
  (property "Value" "D" (at 0 -2.54 0) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "~" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Diode" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "D_0_1"
    (polyline (pts (xy -1.27 1.27) (xy -1.27 -1.27)) (stroke (width 0.254) (type default)) (fill (type none)))
    (polyline (pts (xy 1.27 1.27) (xy 1.27 -1.27) (xy -1.27 0) (xy 1.27 1.27)) (stroke (width 0.254) (type default)) (fill (type none))))
  (symbol "D_1_1"
    (pin passive line (at -3.81 0 0) (length 2.54) (name "K" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    (pin passive line (at 3.81 0 180) (length 2.54) (name "A" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))))"##,
    ),
    (
        "Device:LED",
        r##"(symbol "Device:LED" (pin_numbers (hide yes)) (pin_names (offset 1.016) (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "D" (at 0 2.54 0) (effects (font (size 1.27 1.27))))
  (property "Value" "LED" (at 0 -2.54 0) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "~" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Light emitting diode" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "LED_0_1"
    (polyline (pts (xy -1.27 -1.27) (xy -1.27 1.27)) (stroke (width 0.254) (type default)) (fill (type none)))
    (polyline (pts (xy -1.27 0) (xy 1.27 0)) (stroke (width 0) (type default)) (fill (type none)))
    (polyline (pts (xy 1.27 -1.27) (xy 1.27 1.27) (xy -1.27 0) (xy 1.27 -1.27)) (stroke (width 0.254) (type default)) (fill (type none)))
    (polyline (pts (xy -3.048 -0.762) (xy -4.572 -2.286) (xy -3.81 -2.286) (xy -4.572 -2.286) (xy -4.572 -1.524)) (stroke (width 0) (type default)) (fill (type none)))
    (polyline (pts (xy -1.778 -0.762) (xy -3.302 -2.286) (xy -2.54 -2.286) (xy -3.302 -2.286) (xy -3.302 -1.524)) (stroke (width 0) (type default)) (fill (type none))))
  (symbol "LED_1_1"
    (pin passive line (at -3.81 0 0) (length 2.54) (name "K" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    (pin passive line (at 3.81 0 180) (length 2.54) (name "A" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))))"##,
    ),
    (
        "power:GND",
        r##"(symbol "power:GND" (power) (pin_numbers (hide yes)) (pin_names (offset 0)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "#PWR" (at 0 -6.35 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Value" "GND" (at 0 -3.81 0) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Power symbol creates a global label with name \"GND\" , ground" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "GND_0_1"
    (polyline (pts (xy 0 0) (xy 0 -1.27) (xy 1.27 -1.27) (xy 0 -2.54) (xy -1.27 -1.27) (xy 0 -1.27)) (stroke (width 0) (type default)) (fill (type none))))
  (symbol "GND_1_1"
    (pin power_in line (at 0 0 270) (length 0) (name "GND" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))))"##,
    ),
    (
        "power:+3V3",
        r##"(symbol "power:+3V3" (power) (pin_numbers (hide yes)) (pin_names (offset 0)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "#PWR" (at 0 -3.81 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Value" "+3V3" (at 0 3.556 0) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Power symbol creates a global label with name \"+3V3\"" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "+3V3_0_1"
    (polyline (pts (xy -0.762 1.27) (xy 0 2.54)) (stroke (width 0) (type default)) (fill (type none)))
    (polyline (pts (xy 0 0) (xy 0 2.54)) (stroke (width 0) (type default)) (fill (type none)))
    (polyline (pts (xy 0 2.54) (xy 0.762 1.27)) (stroke (width 0) (type default)) (fill (type none))))
  (symbol "+3V3_1_1"
    (pin power_in line (at 0 0 90) (length 0) (name "+3V3" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))))"##,
    ),
    (
        "power:+5V",
        r##"(symbol "power:+5V" (power) (pin_numbers (hide yes)) (pin_names (offset 0)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "#PWR" (at 0 -3.81 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Value" "+5V" (at 0 3.556 0) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Power symbol creates a global label with name \"+5V\"" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "+5V_0_1"
    (polyline (pts (xy -0.762 1.27) (xy 0 2.54)) (stroke (width 0) (type default)) (fill (type none)))
    (polyline (pts (xy 0 0) (xy 0 2.54)) (stroke (width 0) (type default)) (fill (type none)))
    (polyline (pts (xy 0 2.54) (xy 0.762 1.27)) (stroke (width 0) (type default)) (fill (type none))))
  (symbol "+5V_1_1"
    (pin power_in line (at 0 0 90) (length 0) (name "+5V" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))))"##,
    ),
    (
        "Switch:SW_Push",
        r##"(symbol "Switch:SW_Push" (pin_numbers (hide yes)) (pin_names (offset 1.016) (hide yes)) (exclude_from_sim no) (in_bom yes) (on_board yes)
  (property "Reference" "SW" (at 1.27 2.54 0) (effects (font (size 1.27 1.27)) (justify left)))
  (property "Value" "SW_Push" (at 0 -1.524 0) (effects (font (size 1.27 1.27))))
  (property "Footprint" "" (at 0 5.08 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Datasheet" "~" (at 0 5.08 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (property "Description" "Push button switch, generic, two pins" (at 0 0 0) (effects (font (size 1.27 1.27)) (hide yes)))
  (symbol "SW_Push_0_1"
    (circle (center -2.032 0) (radius 0.508) (stroke (width 0) (type default)) (fill (type none)))
    (circle (center 2.032 0) (radius 0.508) (stroke (width 0) (type default)) (fill (type none)))
    (polyline (pts (xy 0 1.27) (xy 0 3.048)) (stroke (width 0) (type default)) (fill (type none)))
    (polyline (pts (xy 2.54 1.27) (xy -2.54 1.27)) (stroke (width 0) (type default)) (fill (type none))))
  (symbol "SW_Push_1_1"
    (pin passive line (at -5.08 0 0) (length 2.54) (name "1" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
    (pin passive line (at 5.08 0 180) (length 2.54) (name "2" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))))"##,
    ),
];

/// The `lib_id`s with a real embedded definition.
pub fn builtin_ids() -> Vec<&'static str> {
    BUILTIN.iter().map(|(k, _)| *k).collect()
}

/// Look up a definition, parsing the embedded text.
pub fn definition(lib_id: &str) -> Option<Sexp> {
    BUILTIN
        .iter()
        .find(|(k, _)| *k == lib_id)
        .and_then(|(_, text)| parse(text).ok())
}

/// Definition for `lib_id`, synthesising a valid placeholder when unknown.
///
/// `pin_names` gives the pin names in order; when empty the part is treated as a
/// two-pin device. The synthesised symbol is a rectangle with pins down the left
/// and right sides, which is exactly how KiCad draws generic parts.
pub fn definition_or_synthesize(lib_id: &str, pin_names: &[String]) -> Sexp {
    if let Some(d) = definition(lib_id) {
        return d;
    }
    synthesize(lib_id, pin_names)
}

fn synthesize(lib_id: &str, pin_names: &[String]) -> Sexp {
    let names: Vec<String> = if pin_names.is_empty() {
        vec!["1".into(), "2".into()]
    } else {
        pin_names.to_vec()
    };
    let n = names.len();
    let left = n.div_ceil(2);
    let right = n - left;
    let rows = left.max(right) as f64;
    let height = (rows + 1.0) * 2.54;
    let half_h = height / 2.0;
    let half_w = 7.62;

    let short = lib_id.rsplit(':').next().unwrap_or(lib_id);
    let mut sym = Sexp::list(vec![
        Sexp::atom("symbol"),
        Sexp::string(lib_id),
        Sexp::list(vec![
            Sexp::atom("pin_names"),
            Sexp::list(vec![Sexp::atom("offset"), Sexp::atom("1.016")]),
        ]),
        Sexp::list(vec![Sexp::atom("exclude_from_sim"), Sexp::atom("no")]),
        Sexp::list(vec![Sexp::atom("in_bom"), Sexp::atom("yes")]),
        Sexp::list(vec![Sexp::atom("on_board"), Sexp::atom("yes")]),
    ]);

    sym.push(property("Reference", "U", 0.0, -(half_h + 2.54), false));
    sym.push(property("Value", short, 0.0, half_h + 2.54, false));
    sym.push(property("Footprint", "", 0.0, 0.0, true));
    sym.push(property("Datasheet", "~", 0.0, 0.0, true));
    sym.push(property("Description", lib_id, 0.0, 0.0, true));

    let mut graphics = Sexp::list(vec![
        Sexp::atom("symbol"),
        Sexp::string(format!("{short}_0_1")),
        Sexp::list(vec![
            Sexp::atom("rectangle"),
            Sexp::list(vec![
                Sexp::atom("start"),
                Sexp::atom(crate::fmt_num(-half_w)),
                Sexp::atom(crate::fmt_num(half_h)),
            ]),
            Sexp::list(vec![
                Sexp::atom("end"),
                Sexp::atom(crate::fmt_num(half_w)),
                Sexp::atom(crate::fmt_num(-half_h)),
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
    let _ = &mut graphics;

    let mut pins = Sexp::list(vec![
        Sexp::atom("symbol"),
        Sexp::string(format!("{short}_1_1")),
    ]);
    for (i, name) in names.iter().enumerate() {
        let on_left = i < left;
        let row = if on_left { i } else { i - left };
        let y = half_h - 2.54 - row as f64 * 2.54;
        let (x, angle) = if on_left {
            (-half_w - 2.54, 0.0)
        } else {
            (half_w + 2.54, 180.0)
        };
        pins.push(pin("passive", x, y, angle, name, &(i + 1).to_string()));
    }
    // The graphics unit and the pin unit must be siblings, as in a real library.
    sym.push(graphics);
    sym.push(pins);
    sym
}

fn property(name: &str, value: &str, x: f64, y: f64, hidden: bool) -> Sexp {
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
            Sexp::atom(crate::fmt_num(x)),
            Sexp::atom(crate::fmt_num(y)),
            Sexp::atom("0"),
        ]),
        Sexp::List(effects),
    ])
}

fn pin(kind: &str, x: f64, y: f64, angle: f64, name: &str, number: &str) -> Sexp {
    Sexp::list(vec![
        Sexp::atom("pin"),
        Sexp::atom(kind),
        Sexp::atom("line"),
        Sexp::list(vec![
            Sexp::atom("at"),
            Sexp::atom(crate::fmt_num(x)),
            Sexp::atom(crate::fmt_num(y)),
            Sexp::atom(crate::fmt_num(angle)),
        ]),
        Sexp::list(vec![Sexp::atom("length"), Sexp::atom("2.54")]),
        Sexp::list(vec![
            Sexp::atom("name"),
            Sexp::string(name),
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
            Sexp::string(number),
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
    ])
}

/// Pin table of a symbol definition: `(number, name, x, y, angle, kind)`.
///
/// Coordinates are symbol-local; the schematic places them by adding the
/// instance position and applying its rotation.
pub fn pins_of(definition: &Sexp) -> Vec<Pin> {
    let mut out = Vec::new();
    for unit in definition.children("symbol") {
        for p in unit.children("pin") {
            let number = p
                .child("number")
                .and_then(|n| n.arg(1))
                .unwrap_or("?")
                .to_string();
            let name = p
                .child("name")
                .and_then(|n| n.arg(1))
                .unwrap_or("~")
                .to_string();
            let kind = p.arg(1).unwrap_or("passive").to_string();
            let (pos, angle) = p.at().unwrap_or((crate::Point::new(0.0, 0.0), 0.0));
            out.push(Pin {
                number,
                name,
                kind,
                local: pos,
                angle,
            });
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct Pin {
    pub number: String,
    pub name: String,
    pub kind: String,
    /// Position in symbol-local coordinates.
    pub local: crate::Point,
    pub angle: f64,
}

/// A symbol definition assembled at runtime, used when a template names a part
/// we have no built-in definition for.
pub fn template_symbol(lib_id: &str, pins: &[String]) -> Sexp {
    let _ = new_uuid();
    synthesize(lib_id, pins)
}
