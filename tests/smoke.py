#!/usr/bin/env python3
"""End-to-end smoke test: drive the built pcbwright binary over stdio like an MCP client."""
import json, os, shutil as _sh, subprocess, sys, tempfile

BIN = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                   "target", "release", "pcbwright")

class MCP:
    def __init__(self, path=BIN):
        self.p = subprocess.Popen([path, "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE, text=True, bufsize=1)
        self.n = 0
        self.rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {},
                                "clientInfo": {"name": "smoke", "version": "1"}})
        self.notify("notifications/initialized")

    def notify(self, method, params=None):
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": method, "params": params or {}}) + "\n")
        self.p.stdin.flush()

    def rpc(self, method, params=None):
        self.n += 1
        i = self.n
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": i, "method": method,
                                       "params": params or {}}) + "\n")
        self.p.stdin.flush()
        line = self.p.stdout.readline()
        if not line:
            raise SystemExit("server closed: " + self.p.stderr.read())
        return json.loads(line)

    def tool(self, tool_name, **args):
        r = self.rpc("tools/call", {"name": tool_name, "arguments": args})
        res = r.get("result", {})
        text = res.get("content", [{}])[0].get("text", "{}")
        try:
            return json.loads(text), res.get("isError", False)
        except Exception:
            return {"raw": text}, res.get("isError", False)


def main():
    ok = fail = 0
    def check(label, cond, extra=""):
        nonlocal ok, fail
        if cond:
            ok += 1
            print(f"  PASS  {label}")
        else:
            fail += 1
            print(f"  FAIL  {label} {extra}")

    m = MCP()

    print("\n[1] protocol")
    tb, err = m.tool("list_toolboxes")
    check("list_toolboxes returns 21 toolsets", len(tb.get("toolsets", [])) == 21)
    tl = m.rpc("tools/list")
    names = [t["name"] for t in tl["result"]["tools"]]
    check("starter kit exposes meta tools + project + config", len(names) > 20, f"got {len(names)}")

    print("\n[2] project lifecycle")
    tmp = tempfile.mkdtemp(prefix="pcbwright-smoke-")
    proj = os.path.join(tmp, "demo")
    r, e = m.tool("create_project", name="demo", path=proj)
    check("create_project", r.get("status") == "created", r)
    check("schematic file exists", os.path.exists(os.path.join(proj, "demo.kicad_sch")))
    check("pcb file exists", os.path.exists(os.path.join(proj, "demo.kicad_pcb")))
    r, e = m.tool("get_project_info", path=os.path.join(proj, "demo.kicad_pro"))
    check("get_project_info reads it back", r.get("name") == "demo", r)

    print("\n[3] toolsets gate tools")
    r, e = m.tool("add_wire", schematic=os.path.join(proj, "demo.kicad_sch"), x1=0, y1=0, x2=10, y2=0)
    check("unloaded toolset is refused", e and "not loaded" in json.dumps(r), r)
    r, e = m.tool("load_toolset", name="sch_components")
    check("load_toolset sch_components", not e and r.get("tools_added", 0) > 0, r)
    m.tool("load_toolset", name="sch_wiring")
    m.tool("load_toolset", name="sch_analysis")
    m.tool("load_toolset", name="templates")
    tl = m.rpc("tools/list")
    names = [t["name"] for t in tl["result"]["tools"]]
    check("add_wire now visible", "add_wire" in names)

    sch = os.path.join(proj, "demo.kicad_sch")
    print("\n[4] schematic editing")
    r, e = m.tool("add_schematic_component", schematic=sch, lib_id="Device:R", x=100, y=100,
                  reference="R1", value="1k", footprint="Resistor_SMD:R_0402")
    check("add resistor", r.get("reference") == "R1", r)
    check("resistor exposes 2 pins", len(r.get("pins", [])) == 2, r)

    r, e = m.tool("add_schematic_component", schematic=sch, lib_id="Device:LED", x=130, y=100,
                  reference="D1", value="LED_Green")
    check("add LED", r.get("reference") == "D1", r)

    r, e = m.tool("add_wire", schematic=sch, x1=100, y1=103.81, x2=120, y2=103.81)
    check("add horizontal wire", r.get("status") == "added", r)
    r, e = m.tool("add_wire", schematic=sch, x1=100, y1=103.81, x2=110, y2=110)
    check("diagonal wire rejected", e, r)

    r, e = m.tool("connect_pins", schematic=sch, ref1="R1", pin1="2", ref2="D1", pin2="2")
    check("connect_pins routes an L", r.get("status") == "connected" and len(r.get("wires", [])) == 2, r)

    r, e = m.tool("add_schematic_net_label", schematic=sch, net="GPIO", x=100, y=96.19, rotation=0)
    check("add net label", r.get("net") == "GPIO", r)

    r, e = m.tool("add_power_symbol", schematic=sch, power_net="GND", x=130, y=110, rotation=0)
    check("add power symbol", r.get("lib_id") == "power:GND", r)

    r, e = m.tool("list_schematic_components", schematic=sch)
    check("3 components listed", r.get("count") == 3, r)

    print("\n[5] connectivity")
    r, e = m.tool("list_schematic_nets", schematic=sch)
    check("netlist produced", r.get("count", 0) >= 1, r)
    nets = {n["name"] for n in r.get("nets", [])}
    check("GND net present", any("GND" in n for n in nets), nets)
    r, e = m.tool("get_component_nets", schematic=sch, reference="R1")
    check("R1 has 2 pin nets", len(r.get("nets", [])) == 2, r)

    print("\n[6] templates")
    r, e = m.tool("list_template_categories")
    check("6 templates", r.get("total_templates") == 6, r)
    r, e = m.tool("search_templates", query="led")
    check("search finds led", r.get("count", 0) >= 1, r)
    r, e = m.tool("get_template", template_id="ldo_3v3")
    check("get_template ldo_3v3", r.get("id") == "ldo_3v3", r)

    sch2 = os.path.join(proj, "tpl.kicad_sch")
    import shutil
    shutil.copy(sch, sch2)
    r, e = m.tool("apply_template", schematic=sch2, template_id="ldo_3v3",
                  position_x=50, position_y=50, ref_start=10)
    check("apply_template places parts", len(r.get("components", [])) >= 2, r)
    check("apply_template resolves every connection", r.get("unresolved") == [], r)
    check("apply_template attaches power/labels", len(r.get("labels", [])) >= 1, r)

    sch3 = os.path.join(proj, "led.kicad_sch")
    shutil.copy(sch, sch3)
    r, e = m.tool("apply_template", schematic=sch3, template_id="led_indicator",
                  position_x=150, position_y=50)
    check("led template wires pin to pin", len(r.get("wires", [])) >= 1, r)
    check("led template has no unresolved pins", r.get("unresolved") == [], r)

    print("\n[7] config + rules")
    r, e = m.tool("get_effective_config")
    check("effective config", "config" in r, r)
    r, e = m.tool("add_design_rule", rule="Use 100nF X7R for decoupling", scope="project", project_dir=proj)
    check("add_design_rule", r.get("status") == "added", r)
    r, e = m.tool("list_design_rules", project_dir=proj)
    check("list_design_rules", r.get("count") == 1, r)

    print("\n[8] real DRC through kicad-cli")
    m.tool("load_toolset", name="verification")
    if _sh.which("kicad-cli"):
        r, e = m.tool("run_drc", board=os.path.join(proj, "demo.kicad_pcb"))
        check("run_drc ran a real check", r.get("status") == "checked", r)
        check("run_drc reports violations", isinstance(r.get("violation_count"), int), r)
    else:
        print("  SKIP  kicad-cli not installed")

    print("\n[9] KiCad accepts the generated files")
    if _sh.which("kicad-cli"):
        for name, path in (("demo", sch), ("led template", sch3), ("ldo template", sch2)):
            out = os.path.join(tmp, f"svg-{name.replace(' ', '_')}")
            r = subprocess.run(["kicad-cli", "sch", "export", "svg", path, "-o", out],
                               capture_output=True, text=True, timeout=180)
            check(f"kicad-cli parses {name}", r.returncode == 0,
                  (r.stdout + r.stderr).strip()[-200:])
    else:
        print("  SKIP  kicad-cli not installed")

    print("\n[10] observability")
    r, e = m.tool("get_recent_calls", limit=5)
    check("call log recorded", len(r.get("calls", [])) == 5, r)
    r, e = m.tool("server_stats")
    check("server_stats totals", r.get("total_calls", 0) > 0, r)

    m.p.terminate()
    print(f"\n{ok} passed, {fail} failed")
    print(f"artifacts in {proj}")
    return 0 if fail == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
