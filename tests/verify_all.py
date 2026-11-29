#!/usr/bin/env python3
"""
Exhaustive verification of every advertised tool.

Each tool is called against its own freshly-copied project, so mutations from one
tool cannot make the next one fail. Arguments are derived from the tool's own
JSON schema, with orthogonal coordinates and the prerequisites each tool needs.

A tool passes only if it returns a non-error result.
"""
import json, os, shutil, subprocess, sys, tempfile, uuid


def uuid4():
    return str(uuid.uuid4())

HERE = os.path.dirname(os.path.abspath(__file__))
RUNNABLE = os.path.dirname(HERE)
BIN = os.path.join(RUNNABLE, "target", "release", "pcbwright")

# Test runs must never open a GUI window.
os.environ["PCBWRIGHT_NO_GUI"] = "1"
CATALOG = os.path.join(RUNNABLE, "crates", "pcbwright-core", "src", "catalog.json")


class MCP:
    def __init__(self, path):
        self.p = subprocess.Popen([path, "serve"], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                  text=True, bufsize=1)
        self.n = 0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                "clientInfo": {"name": "verify", "version": "1"}})
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0",
                                       "method": "notifications/initialized",
                                       "params": {}}) + "\n")
        self.p.stdin.flush()

    def rpc(self, method, params=None):
        self.n += 1
        i = self.n
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": i, "method": method,
                                       "params": params or {}}) + "\n")
        self.p.stdin.flush()
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise SystemExit("server closed")
            d = json.loads(line)
            if d.get("id") == i:
                return d

    def call(self, name, args):
        r = self.rpc("tools/call", {"name": name, "arguments": args})
        res = r.get("result", {})
        text = res.get("content", [{}])[0].get("text", "")
        try:
            parsed = json.loads(text)
        except Exception:
            parsed = {"__raw__": text}
        return res.get("isError", False), parsed

    def load_all(self):
        _, tb = self.call("list_toolboxes", {})
        for ts in tb.get("toolsets", []):
            self.call("load_toolset", {"name": ts["name"]})

    def close(self):
        self.p.terminate()



KICAD_TOOLS = {
    "export_gerber", "export_position_file", "export_pdf", "export_svg",
    "export_3d", "export_dxf", "export_gencad", "export_ipc2581",
    "export_odb", "export_netlist", "export_specctra_dsn", "export_bom",
    "get_drc_violations", "refill_zones", "export_schematic_svg",
    "export_schematic_pdf", "generate_netlist", "run_drc", "run_erc",
    "get_schematic_view", "render_schematic_png", "set_visual_baseline",
    "compare_visual_baseline", "get_board_2d_view",
    "export_manufacturing_package",
}

# The board format written here is the KiCad 10 one. KiCad 8 and 9 both refuse
# to load it ("Failed to load board"), so 10 is the real floor.
MIN_KICAD_MAJOR = 10


def kicad_cli_status():
    """(available, version_string, major) for the kicad-cli this project uses.

    Mirrors the binary's own resolution order: KICAD_CLI first, then PATH.
    """
    exe = os.environ.get("KICAD_CLI") or shutil.which("kicad-cli")
    if not exe or not os.path.isfile(exe):
        return False, None, None
    try:
        out = subprocess.run([exe, "--version"], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return False, None, None
    text = (out.stdout or out.stderr).strip().splitlines()
    version = text[0].strip() if text else ""
    major = None
    for token in version.replace("-", ".").split("."):
        if token.isdigit():
            major = int(token)
            break
    return True, version, major


def build_template(root):
    """One populated project, used as the template every test copies."""
    m = MCP(BIN)
    m.load_all()

    proj = os.path.join(root, "proj")
    _, r = m.call("create_project", {"name": "proj", "path": proj})
    assert r.get("status") == "created", r
    sch = os.path.join(proj, "proj.kicad_sch")
    pcb = os.path.join(proj, "proj.kicad_pcb")

    m.call("set_board_size", {"board": pcb, "width": 60, "height": 50})

    # Schematic: two resistors, a capacitor and an LED, all orthogonal.
    for ref, lib, x, y, val in [
        ("R1", "Device:R", 100.0, 100.0, "10k"),
        ("R2", "Device:R", 100.0, 130.0, "4k7"),
        ("C1", "Device:C", 140.0, 100.0, "100n"),
        ("D1", "Device:LED", 140.0, 130.0, "LED_Green"),
    ]:
        m.call("add_schematic_component",
               {"schematic": sch, "lib_id": lib, "x": x, "y": y,
                "reference": ref, "value": val, "footprint": "Resistor_SMD:R_0402"})

    # Orthogonal wiring between pins.
    m.call("connect_pins", {"schematic": sch, "ref1": "R1", "pin1": "2",
                            "ref2": "R2", "pin2": "1"})
    m.call("add_wire", {"schematic": sch, "x1": 100.0, "y1": 103.81,
                        "x2": 120.0, "y2": 103.81})
    m.call("add_power_symbol", {"schematic": sch, "power_net": "GND",
                                "x": 140.0, "y": 120.0})
    m.call("add_schematic_net_label", {"schematic": sch, "net": "GPIO",
                                       "x": 100.0, "y": 96.0})
    m.call("add_junction", {"schematic": sch, "x": 100.0, "y": 103.81})

    # Board: three footprints and a routed net.
    for ref, x, y in [("R1", 20.0, 20.0), ("R2", 35.0, 20.0), ("C1", 50.0, 20.0)]:
        m.call("place_component", {"board": pcb, "footprint": "Resistor_SMD:R_0402",
                                   "reference": ref, "x": x, "y": y})
    m.call("route_trace", {"board": pcb, "net_name": "GND", "layer": "F.Cu",
                           "x1": 20.0, "y1": 20.0, "x2": 35.0, "y2": 20.0})
    m.call("add_via", {"board": pcb, "net_name": "GND", "x": 35.0, "y": 20.0})
    m.call("create_netclass", {"board": pcb, "name": "Default",
                               "trace_width": 0.25, "clearance": 0.2})
    m.call("add_hierarchical_sheet", {"schematic": sch, "sheet_name": "Sheet1",
                                      "sheet_file": "sheet1.kicad_sch",
                                      "x": 200.0, "y": 100.0})
    m.call("add_sheet_pin", {"schematic": sch, "sheet_name": "Sheet1",
                             "pin_name": "CLK", "pin_type": "input",
                             "x": 200.0, "y": 105.0, "side": "left"})

    # Library artefacts.
    lib_sym = os.path.join(root, "test.kicad_sym")
    m.call("create_symbol", {"library_path": lib_sym, "name": "TestPart",
                             "reference_prefix": "U",
                             "pins": [{"name": "VCC"}, {"name": "GND"}]})
    fp = os.path.join(root, "test.kicad_mod")
    m.call("create_footprint", {"output": fp, "name": "TestFP",
                                "pads": [{"number": "1", "x": -0.5, "y": 0.0},
                                         {"number": "2", "x": 0.5, "y": 0.0}]})

    svg = os.path.join(root, "logo.svg")
    with open(svg, "w") as f:
        f.write('<svg><polygon points="0,0 10,0 10,10 0,10"/></svg>')

    # A visual baseline so compare_visual_baseline has something to compare to.
    m.call("set_visual_baseline", {"schematic": sch})

    # Items the delete/edit tools need to find.
    m.call("add_no_connect", {"schematic": sch, "x": 160.0, "y": 140.0})
    child = os.path.join(proj, "sheet1.kicad_sch")
    m.call("create_schematic", {"path": child})
    if os.path.isfile(child):
        m.call("add_schematic_net_label", {"schematic": child, "net": "CLK",
                                           "x": 100.0, "y": 100.0,
                                           "label_type": "hierarchical"})
    m.call("set_footprint_graphics", {"footprint_path": fp, "mode": "append",
                                      "graphics": [{"type": "fp_line", "layer": "F.SilkS",
                                                    "x1": -1.0, "y1": -1.0,
                                                    "x2": 1.0, "y2": 1.0}]})

    # Give a placed footprint a silkscreen line so the graphic-editing tool has
    # something to act on (place_component writes pads only). The line goes just
    # before the footprint's closing paren so the block stays well-formed.
    board_text = open(pcb).read()
    fp_start = board_text.find("(footprint")
    if fp_start > 0:
        depth, i = 0, fp_start
        while i < len(board_text):
            if board_text[i] == "(":
                depth += 1
            elif board_text[i] == ")":
                depth -= 1
                if depth == 0:
                    break
            i += 1
        fp_line = ('  (fp_line (start -1 -1) (end 1 1) '
                   '(stroke (width 0.12) (type solid)) (layer "F.SilkS") '
                   f'(uuid "{uuid4()}"))\n')
        board_text = board_text[:i] + fp_line + board_text[i:]
        open(pcb, "w").write(board_text)

    # Artefacts the Specctra and library tools expect to exist.
    dsn = os.path.join(root, "board.dsn")
    with open(dsn, "w") as f:
        f.write("(pcb board.dsn (parser (host_cad \"kicad\")))\n")
    ses = os.path.join(root, "board.ses")
    with open(ses, "w") as f:
        f.write("(session board.ses\n  (routes\n    (wire (path F.Cu 250 20000 20000 30000 20000))\n  )\n)\n")
    manifest = os.path.join(root, "manifest.json")
    with open(manifest, "w") as f:
        json.dump({"board": pcb, "revision": 1, "nets": ["GND"]}, f)
    ses_out = os.path.join(root, "routed.ses")
    candidate = os.path.join(proj, "routed.kicad_pcb")
    pretty = os.path.join(root, "test.pretty")
    os.makedirs(pretty, exist_ok=True)
    jar = os.path.join(root, "freerouting.jar")

    m.close()
    return {"proj": proj, "sch": sch, "pcb": pcb,
            "pro": os.path.join(proj, "proj.kicad_pro"),
            "lib_sym": lib_sym, "fp": fp, "svg": svg,
            "dsn": dsn, "ses": ses, "manifest": manifest,
            "ses_out": ses_out, "candidate": candidate,
            "pretty": pretty, "jar": jar}


# ---------------------------------------------------------------------------
# argument synthesis
# ---------------------------------------------------------------------------

PATHS = {
    "board": "pcb", "schematic": "sch", "path": "pro", "project": "proj",
    "project_dir": "proj", "library_path": "lib_sym", "footprint_path": "fp",
    "svg": "svg", "document_path": "pcb", "schematic_document_path": "sch",
    "pcb_document_path": "pcb", "project_path": "proj",
    "dsn_path": "dsn", "ses_path": "ses", "manifest_path": "manifest",
    "ses_output_path": "ses_out", "candidate_output_path": "candidate",
    "footprint": "fp", "jar_path": "jar",
}

# Numbers chosen so generated geometry is orthogonal and inside the board.
NUMBERS = {
    "x": 20.0, "y": 20.0, "x1": 20.0, "y1": 20.0, "x2": 30.0, "y2": 20.0,
    "width": 50.0, "height": 40.0, "size": 1.27, "rotation": 90.0,
    "limit": 10, "quantity": 5, "layers": 2, "count_x": 2, "count_y": 1,
    "spacing_x": 5.0, "spacing_y": 5.0, "start_x": 10.0, "start_y": 10.0,
    "dx": 1.0, "dy": 1.0, "drill": 0.4, "pad_size": 0.8,
    "corner_radius": 0.0, "margin_mm": 3.0, "iterations": 5,
    "width_px": 1000, "timeout_seconds": 5, "ref_start": 10,
    "origin_x": 0.0, "origin_y": 0.0, "priority": 1, "clearance": 0.2,
    "min_width": 0.25, "trace_width": 0.25, "via_diameter": 0.6,
    "via_drill": 0.3, "tolerance": 0.01, "stub_length": 2.54,
    "snap_tolerance": 0.01, "min_clearance": 0.2, "min_trace_width": 0.2,
    "min_via_size": 0.6, "min_via_drill": 0.3, "min_hole_to_hole": 0.5,
    "width_mm": 10.0, "gap": 0.2, "offset_x": 0.0, "offset_y": 0.0,
    "offset_z": 0.0, "scale_x": 1.0, "scale_y": 1.0, "scale_z": 1.0,
    "rotate_x": 0.0, "rotate_y": 0.0, "rotate_z": 0.0,
}

STRINGS = {
    "reference": "R1", "ref1": "R1", "ref2": "R2",
    "lib_id": "Device:R", "new_lib_id": "Device:C",
    "value": "10k", "net": "GND", "net_name": "GND",
    "net_p": "DP", "net_n": "DN", "netclass": "Default",
    "name": "Test", "new_name": "Renamed", "nickname": "TestLib",
    "text": "HELLO", "query": "10k", "lcsc_id": "C14663",
    "mpn": "RC0402FR-0710KL", "template_id": "led_indicator",
    "label": "v1", "reference_prefix": "U", "key_path": "log_level",
    "scope": "project", "rule": "Use 100nF decoupling",
    "layer": "F.Cu", "layers": "F.Cu,B.Cu", "side": "both",
    "format": "kicadsexpr", "units": "mm", "severity": "all", "axis": "x",
    "editor": "pcb", "source_editor": "schematic",
    "human_reference": "R1", "project_name": "proj",
    "sheet_name": "Sheet1", "sheet_file": "sheet1.kicad_sch",
    "source_sheet_name": "Sheet1", "new_sheet_name": "Sheet2",
    "new_file": "sheet2.kicad_sch", "pin_name": "CLK",
    "pin_type": "input", "new_number": "3", "pad_number": "1",
    "pin_number": "1", "pin": "1", "pin1": "1", "pin2": "2",
    "pad1": "1", "pad2": "1", "fab_house": "jlcpcb",
    "group_name": "G1", "type": "fp_line", "mode": "append",
    "selector": "all", "direction": "right", "label_type": "local",
    "layer_name": "In1.Cu", "layer_type": "signal",
    "new_reference": "R8", "ref_prefix": "R",
    "justify": "left", "strategy": "grid", "compression": "none",
    "position_side": "both", "position_units": "mm",
    "bom_fields": "Reference,Value,Footprint", "bom_group_by": "Value",
    "bom_labels": "", "gerber_layers": "",
    "jlcpcb_cpl_corrections_path": "", "sheet_path_human_readable": "/",
    "sheet_instance_path": "/", "output": "out.dat",
    "output_dir": "outdir", "report": "report.json", "ses_file": "routed.ses",
    "jar_path": "", "source": "", "csv_path": "",
}

# Prerequisites some tools need before they can succeed.
PREREQS = {
    "assign_net_to_class": [("create_netclass", {"name": "Default"})],
    "unload_toolset": None,          # handled specially: loads then unloads
    "reload_server": None,           # handled specially: needs confirm=true
}


def synth_value(prop, key, fx, tmp):
    t = prop.get("type", "string")
    if isinstance(t, list):
        t = next((x for x in t if x != "null"), "string")
    if "enum" in prop:
        return prop["enum"][0]
    if "default" in prop:
        return prop["default"]

    if t == "boolean":
        return False
    if t in ("integer", "number"):
        return NUMBERS.get(key, 1)
    if t == "string":
        if key in PATHS:
            return fx[PATHS[key]]
        if key in ("output", "output_dir", "report"):
            base = os.path.join(tmp, key)
            return base
        if key in STRINGS:
            return STRINGS[key]
        return "x"
    if t == "array":
        return []
    if t == "object":
        return {}
    return None


CREATE_TOOLS = {
    "place_component": "R9",
    "duplicate_component": "R8",
    "replace_component": "R1",
}

OVERRIDES = {
    # --- placement / creation: use a designator the template does not occupy ---
    "place_component": {"footprint": "Resistor_SMD:R_0402", "reference": "R9",
                        "x": 45.0, "y": 35.0},
    "place_component_array": {"footprint": "Resistor_SMD:R_0402", "ref_prefix": "U"},
    "place_decoupling_caps": {"ic_reference": "R1", "capacitor_references": ["C1"]},
    "add_schematic_component": {"lib_id": "Device:R", "reference": "R7",
                                "x": 210.0, "y": 160.0},
    "create_project": {"name": "fresh", "path": "@freshproj@"},
    "create_schematic": {"path": "@freshsch@"},
    "create_footprint": {"pads": [{"number": "1", "x": -0.5, "y": 0.0},
                                  {"number": "2", "x": 0.5, "y": 0.0}]},
    "create_symbol": {"pins": [{"name": "VCC"}, {"name": "GND"}]},

    # --- exports: real formats, layer arrays, file vs directory outputs ---
    "export_netlist": {"format": "kicadsexpr"},
    "generate_netlist": {"format": "kicadsexpr"},
    "export_position_file": {"format": "csv", "side": "both", "units": "mm"},
    "export_dxf": {"layers": ["F.Cu", "Edge.Cuts"]},
    "export_gerber": {"layers": ["F.Cu", "B.Cu", "Edge.Cuts"]},
    "export_svg": {"layers": ["F.Cu", "Edge.Cuts"]},
    "export_pdf": {"layers": ["F.Cu", "Edge.Cuts"]},
    "export_odb": {"compression": "zip", "units": "mm"},

    # --- JLCPCB ---
    "get_datasheet_url": {"lcsc_id": "C14663"},
    "get_jlcpcb_part": {"lcsc_id": "C14663"},
    "suggest_jlcpcb_alternatives": {"value": "10k", "footprint": "0402"},

    # --- schematic edits that must find a real item ---
    "delete_no_connect": {"x": 160.0, "y": 140.0},
    "delete_schematic_net_label": {"net": "GPIO", "x": 100.0, "y": 96.0},
    "delete_schematic_wire": {"uuid": "@wire@"},
    "delete_schematic_component": {"reference": "D1"},
    "batch_delete_schematic_components": {"references": ["D1"]},
    "rotate_schematic_label": {"net": "GPIO", "x": 100.0, "y": 96.0, "rotation": 90.0},
    "split_wire_at_point": {"x": 110.0, "y": 103.81},

    # --- board edits ---
    "add_board_outline": {"x1": 5.0, "y1": 5.0, "x2": 55.0, "y2": 45.0},
    "delete_trace": {"uuid": "@trace@"},
    "modify_trace": {"uuid": "@trace@"},
    "edit_board_footprint_graphic": {"uuid": "@fpgraphic@", "reference": "R1",
                                     "points": [[-1.0, -1.0], [1.0, 1.0]]},
    "copy_routing_pattern": {"src_x1": 19.0, "src_y1": 19.0, "src_x2": 36.0,
                             "src_y2": 21.0, "dest_x": 40.0, "dest_y": 30.0},
    "check_clearance": {"ref1": "R1", "ref2": "R2"},
    "route_differential_pair": {"net_pos": "DP", "net_neg": "DN",
                                "x1": 10.0, "y1": 10.0, "x2": 40.0, "y2": 10.0},

    # --- library ---
    "list_library_footprints": {"library_path": "@pretty@"},
    "delete_symbol": {"symbol_name": "TestPart"},

    # --- hierarchy ---
    "add_hierarchical_sheet": {"sheet_name": "Sheet3", "sheet_file": "sheet3.kicad_sch"},
    "duplicate_sheet": {"source_sheet_name": "Sheet1", "new_sheet_name": "Sheet9",
                        "new_file": "sheet9.kicad_sch"},
    "edit_sheet": {"sheet_name": "Sheet1"},
    "move_sheet": {"sheet_name": "Sheet1", "x": 210.0, "y": 110.0},
    "delete_sheet": {"sheet_name": "Sheet1"},
    "add_sheet_pin": {"sheet_name": "Sheet1", "pin_name": "DATA",
                      "pin_type": "input", "x": 200.0, "y": 108.0},
    "edit_sheet_pin": {"sheet_name": "Sheet1", "pin_name": "CLK"},
    "delete_sheet_pin": {"sheet_name": "Sheet1", "pin_name": "CLK"},
    "import_sheet_pins": {"sheet_name": "Sheet1"},

    # --- toolsets and cross-probe ---
    "load_toolset": {"name": "templates"},
    "unload_toolset": {"name": "templates"},
    "resolve_cross_probe_target": {"source_object_kiid": "@comp@"},
    "resolve_navigation_target": {"object_kiid": "@comp@"},
    "batch_connect_to_net": {"net": "GND", "stub_length": 2.54,
                             "pins": [{"reference": "R1", "pin": "1"}]},
}


def synth_args(schema, fx, tmp):
    args = {}
    for key, prop in schema.get("properties", {}).items():
        v = synth_value(prop, key, fx, tmp)
        if v is not None:
            args[key] = v
    return shape_compound(args, fx)


def shape_compound(a, fx):
    """Give compound-argument tools a shape their handler can consume."""
    if "points" in a:
        a["points"] = [[10, 10], [50, 10], [50, 40], [10, 40]]
    if "wires" in a:
        a["wires"] = [[20, 30, 40, 30]]
    if "positions" in a:
        a["positions"] = [[25, 30], [30, 35]]
    if "buses" in a:
        a["buses"] = [[20, 40, 40, 40]]
    if "connections" in a:
        a["connections"] = [{"ref1": "R1", "pin1": "1", "ref2": "R2", "pin2": "2"}]
    if "pins" in a:
        a["pins"] = [{"reference": "R1", "pin": "1"}]
    if "components" in a:
        a["components"] = [{"lib_id": "Device:R", "reference": "R7",
                            "x": 200.0, "y": 150.0, "value": "1k"}]
    if "edits" in a:
        a["edits"] = [{"reference": "R1", "value": "22k"}]
    if "placements" in a:
        a["placements"] = [{"reference": "R1", "x": 25.0, "y": 25.0}]
    if "labels" in a:
        a["labels"] = [{"net": "GPIO", "rotation": 90.0}]
    if "graphics" in a:
        a["graphics"] = [{"type": "fp_line", "layer": "F.SilkS",
                          "x1": -1.0, "y1": -1.0, "x2": 1.0, "y2": 1.0}]
    if "models" in a:
        a["models"] = [{"path": "${KICAD10_3DMODEL_DIR}/test.step"}]
    if "pads" in a:
        a["pads"] = [{"number": "1", "x": -0.5, "y": 0.0},
                     {"number": "2", "x": 0.5, "y": 0.0}]
    if "attributes" in a:
        a["attributes"] = ["smd"]
    if "track_widths" in a:
        a["track_widths"] = ["0.2", "0.4"]
    if "via_dimensions" in a:
        a["via_dimensions"] = ["0.6/0.3"]
    if "types" in a:
        a["types"] = ["gr_text"]
    if "expected" in a:
        a["expected"] = 2
    if "references" in a and isinstance(a["references"], list):
        a["references"] = ["R1"]
    if "uuids" in a:
        a["uuids"] = []
    if "net_mappings" in a:
        a["net_mappings"] = {"VUSB": "VBUS"}
    return a


def first_uuid_after(path, marker):
    """First uuid following `marker` in a KiCad file."""
    try:
        text = open(path).read()
    except OSError:
        return ""
    i = text.find(marker)
    if i < 0:
        return ""
    j = text.find('(uuid "', i)
    if j < 0:
        return ""
    start = j + len('(uuid "')
    end = text.find('"', start)
    return text[start:end] if end > start else ""


def first_trace_uuid(pcb_path):
    """The uuid of the first routed segment on the board, for trace tools."""
    try:
        text = open(pcb_path).read()
    except OSError:
        return ""
    i = text.find("(segment")
    if i < 0:
        return ""
    j = text.find('(uuid "', i)
    if j < 0:
        return ""
    start = j + len('(uuid "')
    end = text.find('"', start)
    return text[start:end] if end > start else ""


def run_tool(name, schema, fx, tmp, template):
    """Copy the template, call the tool once, report the outcome."""
    work = os.path.join(tmp, "w")
    if os.path.exists(work):
        shutil.rmtree(work)
    shutil.copytree(template, work)

    # Re-point every fixture path at this copy.
    local = {k: v.replace(template, work) for k, v in fx.items()}
    args = synth_args(schema, local, work)
    args.update(OVERRIDES.get(name, {}))
    # Re-point any overridden paths at this copy.
    for k, v in list(args.items()):
        if isinstance(v, str) and template in v:
            args[k] = v.replace(template, work)

    # Resolve placeholder tokens that need live values from the copy.
    fresh_proj = os.path.join(work, "fresh")
    fresh_sch = os.path.join(work, "fresh.kicad_sch")
    for k, v in list(args.items()):
        if v == "@pretty@":
            args[k] = local["pretty"]
        elif v == "@trace@":
            args[k] = first_trace_uuid(local["pcb"])
        elif v == "@wire@":
            args[k] = first_uuid_after(local["sch"], "(wire")
        elif v == "@fpgraphic@":
            # The tool edits graphics on a placed footprint, so read the uuid
            # from the board, not from the standalone .kicad_mod.
            args[k] = first_uuid_after(local["pcb"], "fp_line")
        elif v == "@comp@":
            args[k] = first_uuid_after(local["sch"], "(symbol")
        elif v == "@freshproj@":
            args[k] = fresh_proj
        elif v == "@freshsch@":
            args[k] = fresh_sch

    m = MCP(BIN)
    m.load_all()
    try:
        if name == "unload_toolset":
            m.call("load_toolset", {"name": "templates"})
            args = {"name": "templates"}
        elif name == "reload_server":
            args = {"confirm": True}
        elif name == "assign_net_to_class":
            m.call("create_netclass", {"board": local["pcb"], "name": "Default"})
            args = {"board": local["pcb"], "net_name": "GND", "netclass": "Default"}
        is_err, out = m.call(name, args)
    finally:
        m.close()

    if is_err:
        reason = out.get("error") if isinstance(out, dict) else str(out)
        return False, str(reason)[:160], args
    return True, "", args


def main():
    if not os.path.isfile(BIN):
        print(f"missing binary: {BIN}\nbuild it with: cargo build --release")
        return 1

    tmp = tempfile.mkdtemp(prefix="pcbwright-verify-")
    template = os.path.join(tmp, "template")
    os.makedirs(template, exist_ok=True)
    print("building template project...")
    fx = build_template(template)
    print(f"  {fx['proj']}")

    catalog = json.load(open(CATALOG))
    names = sorted(catalog["tools"])

    have_cli, cli_version, cli_major = kicad_cli_status()
    cli_usable = have_cli and cli_major is not None and cli_major >= MIN_KICAD_MAJOR
    if have_cli and not cli_usable:
        print(
            f"kicad-cli {cli_version} is older than {MIN_KICAD_MAJOR}.x; "
            f"tools that need it will be reported as skipped"
        )
    elif not have_cli:
        print("kicad-cli not found; tools that need it will be reported as skipped")

    passed, failed, skipped = [], [], []
    for i, name in enumerate(names, 1):
        if name in KICAD_TOOLS and not cli_usable:
            skipped.append((name, "needs kicad-cli >= %d.x" % MIN_KICAD_MAJOR))
            print(
                f"\r  {i}/{len(names)}  pass={len(passed)} fail={len(failed)} skip={len(skipped)}",
                end="",
                flush=True,
            )
            continue

        schema = catalog["tools"][name].get("inputSchema", {})
        ok, reason, args = run_tool(name, schema, fx, tmp, template)
        if ok:
            passed.append(name)
        elif not cli_usable and "kicad-cli" in reason:
            # The tool is implemented; it just cannot run without KiCad here.
            skipped.append((name, "needs kicad-cli"))
        else:
            failed.append((name, reason, args))
        print(
            f"\r  {i}/{len(names)}  pass={len(passed)} fail={len(failed)} skip={len(skipped)}",
            end="",
            flush=True,
        )

    print(f"\n\n{'=' * 72}")
    print(
        f"PASSED {len(passed)}   FAILED {len(failed)}   SKIPPED {len(skipped)}"
        f"   TOTAL {len(passed) + len(failed) + len(skipped)}"
    )
    print(f"{'=' * 72}")

    if skipped:
        print(f"\nSkipped ({len(skipped)} tools need a usable kicad-cli):")
        for name, why in skipped:
            print(f"  {name}: {why}")

    if failed:
        print("\nFailures:\n")
        for name, reason, args in failed:
            print(f"  {name}\n    {reason}")
        path = os.path.join(tmp, "failures.json")
        with open(path, "w") as f:
            json.dump([{"tool": n, "reason": r, "args": a} for n, r, a in failed], f, indent=2)
        print(f"\ndetail: {path}")

    return 0 if not failed else 1


if __name__ == "__main__":
    sys.exit(main())
