# Roadmap

Current direction, most important first. No dates and no promises. What works today is in
[STATUS.md](STATUS.md); open work is in the
[pull requests](https://github.com/tuskinnovationsglobal/electronics-agent-kit-new-prototype/pulls).

1. **Schematics people want to read, and agent "eyes".** Agents render a sheet, read the readability
   report (SCH rules) and correct the layout. Next: signal flow, grouping by function, fewer needless
   wire bends.
2. **Reference circuit blocks and library.** Reusable, reviewed blocks (regulators, USB, MCU support
   circuits) and parts with checked footprints, pin maps and datasheet sources, so that an agent starts
   from a known-good circuit.
3. **Design-review ERC.** Checks that find what an experienced reviewer would find, not only
   connection errors. A missing input stays UNKNOWN.
4. **Router and placement quality, measured.** A benchmark of fixed boards, scored by DRC and copper
   connectivity rather than by the router's own report. A change to routing or placement shows its
   effect on the benchmark.
5. **Stack-ups up to 16 layers.** The model accepts them today; planes, via spans, impedance and
   routing need to work well on them.
6. **Simple agent start.** Open the Agents panel, use the coding agent already installed and signed
   in, and review its plan and proposals before they change the design (the Traycer pattern).
7. **A simpler shell.** Fewer panels, buttons and rows; the canvas fills the window.
8. **Landing the open pull-request stacks.** Merge, renumber or close them, using
   [REGISTRY.md](docs/decisions/REGISTRY.md) for IDs. No new stacks on top of unmerged ones.

## Rules for this work
- Prefer removing something to adding a panel, document or process step.
- Connect existing code (STEP export, KiCad board and schematic import) to the app or CLI, or remove it, before
  writing more code of that kind.
- Nothing counts as done until CI is green on `main`.
