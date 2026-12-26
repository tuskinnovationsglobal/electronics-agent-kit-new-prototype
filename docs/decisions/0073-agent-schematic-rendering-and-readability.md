# ADR-0073: Agent schematic rendering and the readability report (SCH-001..SCH-015)
- **Date:** 2026-12-25
- **Context:** Agents draw schematics through the CLI and MCP without seeing them. Stored agent runs
  had 30 symbols, 143 labels and no wire, with 12 of the 30 symbols outside the A4 sheet, and ERC
  reported nothing. The harness had no schematic export, the SVG/PDF writer drew every part as a
  plain rectangle, and nothing measured neatness.
- **Options considered:**
  1. Render through the desktop canvas. Rejected: it needs the app and a browser engine, and the CLI
     and MCP server run without either.
  2. Give the exporter and the readability check their own geometry. Rejected: the check would then
     report overlaps that are not in the picture, and miss ones that are.
  3. Add an SVG rasteriser for PNG output. Rejected for now: none is in the dependency tree.
  4. **Chosen:** one derived sheet drawing in `eak-engineering`, used by both.
- **Decision:**
  - `eak_engineering::schematic_draw` turns a sheet into vector shapes tagged with object id and
    role, from the library symbol graphics in the IR. Shapes the IR does not store (box symbols,
    power-port glyphs, off-page outlines, junction dots) follow the desktop canvas's rules and are
    synthesised only there. It is derived data and is never stored, so EAK-IR stays the one design
    representation.
  - `schematic_doc` adds the border, zones and title block of the sheet's `DrawingFormat` and writes
    SVG and PDF.
  - `eak_validation::readability` measures the same shapes and returns the shared `Report` plus
    per-sheet metrics, a `score` and `neat`. `neat` is true only when every rule was evaluated and
    none reported a warning or an error.
  - Harness tools `render_schematic` (category `read`; writes only `output/schematic-rev-N/`) and
    `schematic_readability` (category `validation`; evidence `sch-rNNNNNN.json`).
- **Added on 2026-12-26:** SCH-016, an error: a pin line, port drawing or label point is closer than
  0.2 mm to a wire, pin or port of another net, so the drawing shows a connection the netlist does not
  have; or a wire of another net crosses the box around a port or label and its name. The sheet metrics
  count it as `false_connections`. Like every error of this report it holds the PCB gate for agents
  (ADR-0083).
  SCH-013 also accepts, inside a schematic group, a larger part of the group as the one a capacitor
  serves (the bulk capacitor of a connector).
- **Consequences:**
  - New rule family `SCH`. It is not in `RULE_FAMILIES`, so `SetRuleConfig` cannot disable or
    re-grade it, and the release gate, `run_check` and `run_gates` do not include it. A later sprint
    may gate on `neat` once a layout engine can fix what it reports.
  - Schematic pages in the output package change appearance: real symbols, pin names, and text moved
    off its own symbol.
  - No EAK-IR, schema, `Command`, IPC or envelope change.
  - Not covered: PNG output, a board render (the board is drawn only by the desktop canvas), and the
    checks the report lists under `not_implemented`.
- **Source requirement:** product spec, verification with explicit limits; AGENTS.md ("unknown or
  unimplemented checks are never reported as passing").
