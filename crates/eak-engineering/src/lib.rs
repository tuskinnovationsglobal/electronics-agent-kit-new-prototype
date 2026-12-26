//! # eak-engineering — deterministic engineering core
//!
//! * `ipc`     – trace ampacity, clearance, creepage, via current (provenance: DESK audit).
//! * `area_budget` – courtyard area the schematic's parts need against the board (ADR-0132).
//! * `calc`    – circuit calculations and engineering value parsing.
//! * `channels` – which part and net of one channel is which of another, by the circuit (ADR-0135).
//! * `circuit_blocks` – parametric application circuits (USB-C sink, LDO, MCU, I2C, LED, crystal,
//!   reset, divider) planned as parts, nets and computed values (ADR-0077).
//! * `insulation` – clearance and creepage between two nets: tables, insulation kinds (ADR-0110).
//! * `isolation` – barrier parts, isolation domains and derived voltages from the schematic.
//! * `netlist` – schematic connectivity → canonical nets.
//! * `board`   – the one derived board geometry (outline, copper, fills, holes, silk) that DRC,
//!   connectivity, the 3D scene and the desktop views all read (ADR-0052).
//! * `copper`  – PCB copper shapes, zone fill with thermal reliefs, physical connectivity.
//! * `decoupling` – which IC pin each decoupling capacitor serves, for layout and placement (ADR-0113).
//! * `domain`  – domain classification (archetypes and overlays) from the structured requirement
//!   record, with the evidence for and against each class (ADR-0060).
//! * `stitch`  – zone stitching: escape vias for orphan SMD pads, stitching vias for pour islands (DESK).
//! * `sinks`   – who draws and who delivers the current of a net, and what each track and via of it
//!   carries (ADR-0127).
//! * `silk`    – silkscreen legend: stroke-font reference designators, mask-opening clip.
//! * `router`  – EAK's native multilayer grid router (signal layers, through vias, passes, rip-up,
//!   congestion, pairs, per-layer widths, failure explanations; declared differential pairs
//!   routed coupled in `router::diffpair`).
//! * `routing_intel` – congestion, stagnation, differential pairs, width/via selection (DESK-derived).
//! * `route_rules` – what new copper must stay clear of (copper, holes, edges, cut-outs, regions),
//!   shared by the route tool and zone stitching.
//! * `fanout` – fan-out plan of a ball grid: via per ball, layers, blocked balls (ADR-0126).
//! * `hardware` – room for the screw heads and washers of mounting holes and bolted lugs.
//! * `interactive` – route-step API for the interactive PCB route tool (walkaround, 45/90, vias).
//! * `placer`  – constructive footprint placement.
//! * `length_plan` – swapped pairs and feasible length groups from the placement (ADR-0126).
//! * `netlen` – track length from driver to receiver (skew, DRC-024).
//! * `placement_intel` – placement mental models (roles, snaps, analysis) ported from DESK.
//! * `impedance` – microstrip, stripline (centred and offset) and edge-coupled differential Z0 from the stack-up (IPC-2141A, IPC-D-317A).
//! * `pair_rules` – width, gap, tolerance and skew limit of a pair declared by its impedance only.
//! * `power`   – unit-aware trace width, voltage drop, rail drop, return-path continuity.
//! * `power_path` – the parts and nets the load current runs through, and the switching nodes.
//! * `pathres` – DC path resistance of a net from its routed copper (tracks, via barrels).
//! * `protected` – pours and gaps under parts that tracks of other nets keep out of (DRC-041).
//! * `reference` – reference planes and return paths of controlled nets, return vias (DRC-039).
//! * `rating`  – part-rating names and derating facts (ERC-022..024, harness component checks).
//! * `scene3d` – board/component geometry for the 3D workspace and mechanical checks.
//! * `schematic_draw` – the one derived drawing of a schematic sheet (symbols, pins, ports, wires,
//!   text) that the SVG/PDF export draws and the readability report measures (ADR-0073).
//! * `verify`  – verification engines: typed inputs to PASS / FAIL / UNKNOWN / BLOCKED with sources.

pub mod area_budget;
pub mod board;
pub mod calc;
pub mod channels;
pub mod circuit_blocks;
pub mod clearance;
pub mod copper;
pub mod courtyards;
pub mod current;
pub mod decoupling;
pub mod domain;
pub mod fanout;
pub mod fill;
pub mod fill_view;
pub mod hardware;
pub mod impedance;
pub mod insulation;
pub mod interactive;
pub mod ipc;
pub mod isolation;
pub mod length_plan;
pub mod netlen;
pub mod netlist;
pub mod pad_via;
pub mod pair_rules;
pub mod pathres;
pub mod placement_intel;
pub mod placer;
pub mod power;
pub mod power_path;
pub mod power_pour;
pub mod priority;
pub mod protected;
pub mod rating;
pub mod reference;
pub mod route_rules;
pub mod router;
pub mod routing_intel;
pub mod scene3d;
pub mod schematic_draw;
pub mod silk;
pub mod sinks;
pub mod spatial;
pub mod specctra;
pub mod stitch;
pub mod verify;
pub mod via_in_pad;
