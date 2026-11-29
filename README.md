# PCBwright

**An MCP server that lets an AI assistant design KiCad schematics and PCBs.**

PCBwright speaks the [Model Context Protocol](https://modelcontextprotocol.io) over
stdio or HTTP and exposes **232 tools** for schematic capture, PCB layout, routing,
design review, JLCPCB part sourcing, and manufacturing export. KiCad stays the
source of truth: everything it writes is an ordinary `.kicad_sch` / `.kicad_pcb`
file you can open and edit yourself.

```
AI assistant  ──MCP──▶  pcbwright  ──▶  .kicad_sch / .kicad_pcb
                            │
                            └──▶  kicad-cli  (Gerbers, DRC, ERC, 3D, …)
```

## Install

```bash
cargo build --release
./target/release/pcbwright --help
```

One binary. It serves MCP and hosts the live preview:

```bash
pcbwright serve            # MCP server (stdio or HTTP)
pcbwright viewer sheet.kicad_sch   # live preview in a browser
```

Requires Rust 1.75+ and KiCad 10 for the export and DRC/ERC tools. Schematic and
board *editing* works without KiCad running.

## Connect an AI client

Add to your MCP client config (Claude Desktop, Codex, or anything else that
speaks MCP):

```json
{
  "mcpServers": {
    "pcbwright": {
      "command": "/path/to/pcbwright",
      "args": ["serve"]
    }
  }
}
```

Or over HTTP:

```json
{
  "mcpServers": {
    "pcbwright": { "url": "http://127.0.0.1:3333/mcp" }
  }
}
```

Set `transport` to `"http"` or `"both"` in the config to enable the HTTP listener.

PCBwright also installs guidance for the assistant, so it knows KiCad conventions
without being told:

```bash
./target/release/pcbwright init --client claude   # skills, agents, hooks
./target/release/pcbwright init --client codex    # skills only
./target/release/pcbwright status --client claude
```

## What it can do

Tools load on demand in **21 toolsets**, so the model only sees the ones relevant
to the task. Call `list_toolboxes`, then `load_toolset(name)`.

| Toolset | Tools | What it covers |
|---|---|---|
| `project` | 7 | create, open, inspect, save, rename, snapshot projects |
| `config` | 7 | user and project preferences, design rules |
| `sch_components` | 18 | place, edit, move, rotate, annotate symbols |
| `sch_wiring` | 20 | wires, junctions, no-connects, labels, power symbols |
| `sch_bus` | 4 | buses, bus entries, fanning pins onto a bus |
| `sch_analysis` | 15 | netlist, connectivity, shorts, floating pins, orphans |
| `sch_batch` | 12 | bulk place/edit/move/delete, layout dumps, validation |
| `sch_export` | 10 | SVG, PDF, netlist, ERC, visual baselines |
| `sch_hierarchy` | 14 | sheets, sheet pins, hierarchy walk, page numbering |
| `pcb_board` | 13 | outline, mounting holes, text, zones, layers, stackup |
| `pcb_components` | 20 | place, move, rotate, flip, align, duplicate footprints |
| `pcb_routing` | 15 | tracks, vias, pours, netclasses, differential pairs |
| `placement` | 5 | placement scoring, auto-place, decoupling rows, fanout |
| `pcb_export` | 14 | Gerber, drill, PDF, SVG, 3D, DXF, IPC-2581, ODB++, DRC |
| `library` | 17 | read and write `.kicad_sym` / `.kicad_mod`, library tables |
| `integration` | 8 | JLCPCB parts database, search, alternatives, datasheets |
| `verification` | 9 | DRC, ERC, design rules, layer constraints, clearance |
| `design_review` | 6 | connections, decoupling, power rails, BOM health |
| `manufacturing` | 3 | fab validation, cost estimate, full fab package |
| `templates` | 4 | 6 reference circuits with pin-level wiring |
| `editor_navigation` | 3 | resolve editor targets and cross-probe locations |

## The JLCPCB catalogue

Parts live in a local SQLite database with a `components` table
(`LCSC, MFR_Part, Package, Manufacturer, Library_Type, Description, Datasheet,
Price, Stock, Category`), built from the JLCPCB parts feed.

```bash
# import the feed (CSV or its zip)
{"tool": "download_jlcpcb_database", "arguments": {"source": "/path/to/parts.csv"}}
```

Out of the box, before any download, part search serves a built-in catalogue of
30 real, orderable JLCPCB basic parts and says so in the response — so it is
useful immediately without pretending the full feed is loaded.

## Live preview

```bash
./target/release/pcbwright viewer board.kicad_sch
```

Renders the sheet to SVG through `kicad-cli`, serves it on a local port, and
re-renders within about 400 ms of the file changing. Opens your browser. Use
`--once` to render and exit, or `--no-open` to serve only. The
`open_schematic_viewer` tool starts the same thing.

## Configuration

Resolution order: project file overrides user file, and a file that exists but
cannot be parsed is **refused** rather than silently replaced with defaults.

| Path | Contents |
|---|---|
| `~/.config/pcbwright/config.json` | user preferences |
| `~/.config/pcbwright/rules.json` | user-level design rules |
| `<project>/.pcbwright/project.json` | per-project overrides |
| `<project>/.pcbwright/rules.json` | per-project design rules |

```json
{
  "kicad_cli": "/usr/bin/kicad-cli",
  "project_dir": "/home/you/boards/myboard",
  "transport": "stdio",
  "http_address": "127.0.0.1:3333",
  "jlcpcb_db_path": null
}
```

## Design notes

- **Lossless round-trip.** The parser keeps every node, including ones it does not
  understand, so saving a file never drops data.
- **Atomic writes.** Every save goes through a temp file and rename; a crash
  cannot truncate a schematic.
- **KiCad-valid output.** Wires must be orthogonal. Synthesised symbols use
  KiCad's real child-unit naming. Netclasses go in the `.kicad_pro`, where KiCad
  expects them — writing them into the board makes KiCad refuse to load it.
- **Real netlist.** Connectivity is a union-find over wire endpoints, junctions,
  pins, labels and power symbols.
- **No windows unless asked.** `launch_kicad_ui` and `open_schematic_viewer`
  require `confirm: true`; `PCBWRIGHT_NO_GUI=1` suppresses both entirely.

## Verification

```bash
cargo test --release --locked    # unit tests
python3 tests/smoke.py           # 39 end-to-end MCP checks
python3 tests/verify_all.py      # all 236 tools against a real project
```

`verify_all.py` builds a populated KiCad project, then calls every tool with
arguments derived from its own JSON schema, each against a fresh copy so
mutations cannot mask failures:

```
PASSED 232   FAILED 0   TOTAL 232
```

On a machine without `kicad-cli`, the export and DRC tools are reported as
`SKIPPED` rather than `FAILED` — they are implemented, they just cannot run
without KiCad. CI runs the same suites on Linux, macOS and Windows, plus a job
with a recent `kicad-cli` installed so the export and DRC paths are exercised
for real.

## What is deliberately absent

Four tools that could only ever report a missing external dependency are not
advertised at all, so no caller gets a tool that cannot do its job:

| Not offered | Would have needed |
|---|---|
| `route_specctra_dsn` | a Freerouting jar and a JRE |
| `get_editor_selection` | a live KiCad editor session over the IPC API |
| `mutate_editor_selection` | the same |
| `launch_kicad_ui` | a KiCad GUI binary on `PATH` |

Specctra autorouting still works end to end through the tools that remain:
`export_specctra_dsn` writes the DSN, you run Freerouting on it, then
`plan_specctra_ses_import` and `apply_specctra_ses` import the result.

Board edits are written to the file directly rather than through KiCad's IPC API,
so they do not join KiCad's undo history. If KiCad has the board open, save or
close it first.

## License

MIT. See [LICENSE](LICENSE).
