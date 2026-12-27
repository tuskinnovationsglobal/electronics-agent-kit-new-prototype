//! Read-only tools (Spec §6.1 "Read-only: inspect netlist, run report"): design inspection,
//! verification reports and deterministic calculators. None of them mutates the project.
//! Engineering numbers come from `eak-engineering`, never from the model (Execution
//! Instructions §9.1); reports come from `eak-validation` and carry their own
//! `not_implemented` and `limitations` lists.

use super::parts;
use super::schema::*;
use crate::message::ToolSpec;
use eak_core::Project;
use eak_engineering::circuit_blocks::{CircuitBlock, CATALOGUE};
use eak_engineering::{calc, decoupling, ipc, netlist};
use eak_runtime::{plan_circuit_block, Command};
use eak_validation::memo;
use serde_json::{json, Value};

pub struct ReadTool {
    pub spec: ToolSpec,
    /// Whether the result reflects the current project revision.
    pub reads_project: bool,
}

fn tool(name: &str, description: &str, input_schema: Value, reads_project: bool) -> ReadTool {
    ReadTool {
        spec: ToolSpec {
            name: name.into(),
            description: format!("{description} [read-only]"),
            input_schema,
        },
        reads_project,
    }
}

/// What `run_erc` and `run_drc` can be asked to show (ADR-0128). Owner and origin need the
/// journal, which these tools do not read.
fn report_args() -> Value {
    let one = |what: &str| nullable(string(what));
    let rules = array(string("rule id, like DRC-007"), "only these rules");
    obj(
        &[
            ("cause", one("every finding of this cause (C-...)")),
            ("rules", nullable(rules)),
            ("net", one("only findings on this net")),
            ("zone", one("only findings of this schematic sheet")),
            (
                "not_evaluated",
                one("a rule id: what it could not judge, in full"),
            ),
            ("full", nullable(boolean("every finding and list"))),
        ],
        &[],
    )
}

fn report(r: &eak_validation::Report, args: &Value) -> Result<Value, String> {
    let query = eak_validation::digest::Query::from_args(args)?;
    Ok(eak_validation::digest::report(r, &query))
}

pub fn read_tools() -> Vec<ReadTool> {
    vec![
        tool(
            "get_design_summary",
            "Current project revision, sheets (id and name, in order; the id is the sheet_id other tools take), symbols, footprints, board outline, stackup, constraints and routing counts, with object ids.",
            obj(&[], &[]),
            true,
        ),
        tool(
            "get_requirements",
            "The structured requirement record (schema v11) and its deterministic evaluation: every catalogue field with value, unit, status (UNKNOWN / NEEDS_CONFIRMATION / CONFIRMED / DERIVED / NOT_APPLICABLE), source, owner and the revision that set it; rails and interfaces; completeness per section; per downstream operation the missing values that block it (`blocked_by`) and, apart from them, the recorded values a person has not confirmed (`unconfirmed`: a warning, not a block); targeted questions for missing values that change architecture or safety; and the field catalogue with its paths and units. A missing value is never zero. A value in conflict (`conflicts` on an entry) counts as missing until a person resolves it. `classification` is the deterministic domain classifier's live result (archetypes and overlays, each with its evidence for and against; `recorded_up_to_date` says whether the stored domain.* entries match it). Edit with SetRequirementField (a different value is recorded as a conflict unless supersede), ClearRequirementField, ResolveRequirementConflict (a person only), ClassifyDomain, UpsertRequirementItem and DeleteRequirementItem.",
            obj(&[], &[]),
            true,
        ),
        tool(
            "classify_domain",
            "Classify the current design against the 100 DESK domain classes (deterministic, no model). Returns ranked classes with reasons, DESK maturity labels and ceilings, overlays, missing information and the list of checks not implemented. A classification is a hypothesis, never a certification.",
            obj(&[], &[]),
            true,
        ),
        tool(
            "analyze_placement",
            "Placement intelligence (DESK-derived mental models, deterministic): infers each footprint's role, finds which pin each decoupling, crystal, ESD and pull part serves with measured pad distances, functional clusters per IC, total and longest airwire length (MST), a rationale per part, and findings (decap > 2 mm from its IC pad or nearer to another IC, connector or antenna not at the board edge facing out, parts in an antenna keep-out, heat-generating parts too close), the parts not placed yet, and the area budget: courtyard area per sheet against the board. Lists what it does not evaluate; never a certification. AutoPlace applies the same rules.",
            obj(&[], &[]),
            true,
        ),
        tool(
            "analyze_routing",
            "Routing intelligence (DESK-derived, deterministic, nothing is placed): unrouted connections in routing-priority order, differential pairs (declared ones are routed coupled where they fit, and length matched), per-net track width and via chosen from net class and declared current (IPC-2221) with reasons, and by default a dry-run of the native router (passes, rip-ups, stagnation, congestion hotspots, failures with causes). Heuristic; never a certification: call verify_routing after AutoRoute.",
            obj(
                &[(
                    "preview",
                    json!({"type": "boolean", "description": "dry-run the router (default true); false returns only the analysis"}),
                )],
                &[],
            ),
            true,
        ),
        tool(
            "analyze_unrouted",
            "Why each open connection is open, without routing or writing anything, at any stage: every net is tried alone against the copper on the board. Per net: routed (true = it finds a way alone, with the length and vias it takes), or for each connection the reason (blocked_by_routes with the nets whose tracks are in the way, pad_not_escapable, no_path, layer_not_allowed, budget_exhausted, pour_needed), the place and the obstacle. Nets the time did not reach are in not_evaluated, not counted as blocked. AutoRoute with dry_run says what a whole run would do.",
            obj(
                &[
                    ("nets", nullable(array(string("net name"), "only these nets"))),
                    ("region", nullable(route_region())),
                    ("layers", nullable(array(copper_layer(), "signal layers to route on"))),
                    ("max_seconds", nullable(integer("seconds it may take; default 30"))),
                ],
                &[],
            ),
            true,
        ),
        tool(
            "analyze_length_matching",
            "What the placement means for pairs and length groups, before routing; nothing is written. Every declared differential pair with the two parts it runs between and whether its members arrive swapped (they would have to cross). Every length group with the length of each net (from pin positions, or along its tracks once routed), the length each has to gain, the area that takes against the free room round the pins, and feasibility: likely, tight, unlikely, or unknown with what is missing. Estimates, no check: move parts while it is cheap.",
            obj(&[], &[]),
            true,
        ),
        tool(
            "plan_fanout",
            "Fan-out plan of a ball grid, before or after placement is fixed; nothing is written. Per connected ball: its ring, how it escapes (on its own layer, by a via beside it, by a via in it), the exact via position and the layer it leaves on, in routing order. Also how many tracks fit per channel and layer, and every ball that cannot escape with the pads or tracks in the way, which includes parts on the other side. When parts under the grid block balls, `suggestion` gives a placement of them and the via shift that lets more out, checked by planning again. ApplyFanout lays the plan.",
            obj(&fanout_fields(), &["footprint_id"]),
            true,
        ),
        tool(
            "plan_replication",
            "What ReplicateLayout would do; nothing is written. Which part and net of one channel is which of the other, found from the circuit, and what does not match, with the reason. With offset or anchor also the new place of each part, the copper to copy per net, whether the area is free and what is in the way, and what the fast DRC rules find. When nothing is in the way, `call` holds the arguments for ReplicateLayout.",
            obj(&replicate_fields(), &["from", "to"]),
            true,
        ),
        tool(
            "verify_routing",
            "Independent check of the routed board with eak-validation: physical connectivity (unrouted connections, shorts) plus the whole DRC. That covers declared pairs (DRC-024 to 026, DRC-037), length groups (DRC-040), impedance of net classes (DRC-031) and return paths (DRC-039), as estimates and only for nets declared so. `not_judged` lists each rule that could not be judged and why, `not_implemented` what EAK does not check. 'No errors' never means manufacturing-ready.",
            obj(&[], &[]),
            true,
        ),
        tool(
            "list_library_components",
            "Components available for placement (built-in and project library). Pins are listed for project parts only; use search_parts to find a part and describe_part for the pins and pads of any part.",
            obj(&[], &[]),
            true,
        ),
        tool(
            "list_circuit_blocks",
            "The circuits add_circuit_block can draw: kinds, purpose, required parameters, ports and parts needed.",
            obj(&[], &[]),
            false,
        ),
        tool(
            "describe_circuit_block",
            "One circuit block in full: every parameter with type, unit and default, the ports with their default nets, a working example, and what that example computes in this project (parts, nets, values with formulas, assumptions, cited basis) or why it cannot be drawn.",
            obj(&[("kind", string("block kind from list_circuit_blocks"))], &["kind"]),
            true,
        ),
        tool(
            "search_parts",
            "Find library parts (project and built-in) by words, category, package and rating ranges. Returns id, package, value, manufacturer, MPN and ratings of each hit, and what its footprint cannot express. partial_match = true means no part had every word. Ratings with verified = false have not been compared with a datasheet by a person.",
            parts::search_schema(),
            true,
        ),
        tool(
            "describe_part",
            "One library part in full: pins with their pads, pad geometry, ratings with sources, provenance, verification status and the results of the pin-map and pin-pad checks.",
            parts::describe_schema(),
            true,
        ),
        tool(
            "get_netlist",
            "Resolved schematic nets (pins per net, power ports, label conflicts, declared or inferred voltage, dangling wires).",
            obj(&[("net", nullable(string("only this net")))], &[]),
            true,
        ),
        tool(
            "run_erc",
            "Run the electrical rules check on the current revision. It starts with the causes behind the findings and shows the first findings of each. The report lists checks not implemented; no errors does not prove the design correct.",
            report_args(),
            true,
        ),
        tool(
            "schematic_readability",
            "Geometric neatness of the schematic: typed findings SCH-001..SCH-021 with severity, objects, location and fix, metrics per sheet, a 0-100 score and `neat`. Says nothing about electrical correctness: run ERC for that.",
            obj(&[], &[]),
            true,
        ),
        tool(
            "run_drc",
            "Run the design rules check on the current revision. It starts with the causes behind the findings and shows the first findings of each. The report lists checks not implemented; no errors does not prove the design correct.",
            report_args(),
            true,
        ),
        tool(
            "calc_trace_width",
            "IPC-2221 external/internal trace width for a current. Defaults: project temperature rise and outer copper weight.",
            obj(
                &[
                    ("current_a", number("continuous current, A")),
                    ("temp_rise_c", nullable(number("allowed temperature rise, °C"))),
                    ("copper_oz", nullable(number("copper weight, oz/ft²"))),
                    ("internal", nullable(boolean("internal layer"))),
                ],
                &["current_a"],
            ),
            false,
        ),
        tool(
            "calc_conductor_clearance",
            "IPC-2221B Table 6-1 minimum conductor spacing for a peak voltage.",
            obj(
                &[
                    ("voltage_v", number("peak working voltage, V")),
                    (
                        "condition",
                        enumeration(
                            &["B1", "B2", "B3", "B4", "A5", "A6", "A7"],
                            "B1 internal; B2 external uncoated ≤3050 m; B3 >3050 m; B4 coated; A5-A7 component leads",
                        ),
                    ),
                ],
                &["voltage_v", "condition"],
            ),
            false,
        ),
        tool(
            "calc_impedance",
            "Characteristic and differential impedance on the signal layers of the project's stack-up, before anything is routed: the value for a width (and gap), or the width (and gap) for a target. Every value names its formula; on an inner layer between a core and a prepreg it comes with the range the two permittivities allow. A layer without a model says what is missing. Lengths in mm.",
            obj(
                &[
                    ("layer", nullable(copper_layer())),
                    ("width_mm", nullable(number("track width, mm"))),
                    ("gap_mm", nullable(number("edge-to-edge gap of a pair, mm"))),
                    ("target_z0_ohm", nullable(number("single-ended impedance to size a width for, ohm"))),
                    ("target_zdiff_ohm", nullable(number("differential impedance to size a pair for, ohm; width_mm or gap_mm fix that figure"))),
                ],
                &[],
            ),
            true,
        ),
        tool(
            "calc_led_resistor",
            "Series resistor R = (Vs − Vf) / If and its dissipation.",
            obj(
                &[
                    ("supply_v", num_or_value("supply voltage, V")),
                    ("forward_v", num_or_value("LED forward voltage, V")),
                    ("current_a", num_or_value("LED current, A")),
                ],
                &["supply_v", "forward_v", "current_a"],
            ),
            false,
        ),
        tool(
            "calc_voltage_divider",
            "Unloaded divider output Vout = Vin·R2/(R1+R2).",
            obj(
                &[
                    ("vin_v", num_or_value("input voltage, V")),
                    ("r1_ohm", num_or_value("top resistor, Ω")),
                    ("r2_ohm", num_or_value("bottom resistor, Ω")),
                ],
                &["vin_v", "r1_ohm", "r2_ohm"],
            ),
            false,
        ),
        tool(
            "calc_linear_regulator",
            "Linear regulator dissipation (Vin−Vout)·Iout + Vin·Iq, and junction temperature when θJA is given.",
            obj(
                &[
                    ("vin_v", num_or_value("input voltage, V")),
                    ("vout_v", num_or_value("output voltage, V")),
                    ("iout_a", num_or_value("output current, A")),
                    ("iq_a", nullable(num_or_value("quiescent current, A"))),
                    ("ambient_c", nullable(number("ambient temperature, °C (default 25)"))),
                    ("theta_ja_c_per_w", nullable(number("junction-to-ambient θJA, °C/W"))),
                ],
                &["vin_v", "vout_v", "iout_a"],
            ),
            false,
        ),
        tool(
            "calc_rc_time_constant",
            "RC time constant τ = R·C.",
            obj(
                &[
                    ("r_ohm", num_or_value("resistance, Ω")),
                    ("c_f", num_or_value("capacitance, F")),
                ],
                &["r_ohm", "c_f"],
            ),
            false,
        ),
    ]
}

fn arg_num(args: &Value, key: &str) -> Result<Option<f64>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => Ok(n.as_f64()),
        Some(Value::String(s)) => calc::parse_value(s)
            .map(Some)
            .ok_or_else(|| format!("{key}: cannot parse value {s:?}")),
        Some(other) => Err(format!("{key}: expected a number, got {other}")),
    }
}

fn req_num(args: &Value, key: &str) -> Result<f64, String> {
    arg_num(args, key)?.ok_or_else(|| format!("missing required argument {key}"))
}

const CALC_NOTE: &str = "computed by eak-engineering (deterministic); not a design verification";

/// The requirement record, its evaluation (`eak_core::requirements::evaluate`, pure and
/// deterministic) and the catalogue an agent needs to address fields (ADR-0057).
fn requirements(p: &Project) -> Value {
    use eak_core::requirements as rq;
    use eak_engineering::domain;
    let classification = domain::classify(&p.requirement_set);
    let changes = domain::plan(&p.requirement_set, &classification, 0, 0);
    let units: Vec<Value> = eak_core::ReqUnit::ALL
        .iter()
        .map(|u| json!({"symbol": u.symbol(), "measures": u.measure()}))
        .collect();
    json!({
        "revision": p.revision,
        "record": p.requirement_set,
        "report": rq::evaluate(&p.requirement_set),
        "classification": classification,
        "recorded_up_to_date": changes.is_empty(),
        "catalogue": {
            "domain_classes": rq::DOMAIN_CLASSES,
            "fields": rq::FIELDS,
            "rail_fields": rq::RAIL_FIELDS,
            "interface_fields": rq::INTERFACE_FIELDS,
            "operations": rq::OPERATIONS,
            "units": units,
            "paths": "a project field is its key (supply.input_voltage); a rail or interface field is <item id>/<field> (rail_1a2b/voltage)",
        },
    })
}

fn summary(p: &Project) -> Value {
    let served = decoupling::served_pins(p, &netlist::build(p));
    json!({
        "project_id": p.id,
        "name": p.name,
        "revision": p.revision,
        "requirements": p.requirements,
        "sheets": p.sheets_in_order().iter().map(|s| json!({"id": s.id, "name": s.name})).collect::<Vec<_>>(),
        "symbols": p.schematic.symbols.values().map(|s| {
            let pins: Vec<Value> = p
                .library
                .get(&s.component_id)
                .map(|def| {
                    def.symbol
                        .pins
                        .iter()
                        .map(|pin| {
                            let wp = s.place(pin.position);
                            json!({ "pin": pin.number, "name": pin.name, "position": wp })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "id": s.id, "refdes": s.refdes, "component_id": s.component_id, "value": s.value,
                "sheet_id": s.sheet_id, "position": s.position, "rotation": s.rotation,
                "pins": pins, "serves": served.get(&s.id), "tolerance_pct": s.tolerance_pct,
                "pin_uses": s.pin_uses, "converter_output": s.converter_output,
            })
        }).collect::<Vec<_>>(),
        "wires": p.schematic.wires.len(),
        "labels": p.schematic.labels.values().map(|l| json!({"id": l.id, "name": l.name, "kind": l.kind})).collect::<Vec<_>>(),
        "footprints": p.pcb.footprints.values().map(|f| json!({
            "id": f.id, "refdes": f.refdes, "symbol_id": f.symbol_id, "position": f.position,
            "rotation": f.rotation, "side": f.side, "locked": f.locked,
        })).collect::<Vec<_>>(),
        "board_outline": p.pcb.board.outline,
        "stackup": p.pcb.board.stackup,
        "tracks": p.pcb.tracks.len(),
        "vias": p.pcb.vias.len(),
        "zones": p.pcb.zones.values().map(|z| json!({"id": z.id, "net": z.net, "layer": z.layer})).collect::<Vec<_>>(),
        "constraints": p.constraints,
        "manufacturing": p.manufacturing,
        "library": p.library.keys().collect::<Vec<_>>(),
        "units": "lengths are integer nanometres (1 mm = 1000000); x points right and y points up",
    })
}

/// Every usable part. Pins are listed for project parts only: with them for each built-in part
/// the answer would be too long to be useful (ADR-0078).
fn library(p: &Project) -> Value {
    let row = |(d, in_project): (eak_core::ComponentDef, bool)| {
        let mut v = json!({
            "id": d.id, "name": d.name, "category": d.category,
            "refdes_prefix": d.refdes_prefix, "default_value": d.default_value,
            "in_project": in_project, "pin_count": d.symbol.pins.len(),
        });
        if in_project {
            let pin = |pin: &eak_core::SymbolPin| {
                json!({
                    "number": pin.number, "name": pin.name, "type": pin.electrical_type,
                    "offset": pin.position,
                })
            };
            v["pins"] = d.symbol.pins.iter().map(pin).collect();
        }
        v
    };
    parts::all_parts(p).into_iter().map(row).collect()
}

fn circuit_blocks() -> Value {
    let blocks: Vec<Value> = CATALOGUE
        .iter()
        .map(|b| {
            let required: Vec<&str> = b
                .params
                .iter()
                .filter(|x| x.required)
                .map(|x| x.name)
                .collect();
            json!({
                "kind": b.kind, "title": b.title, "summary": b.summary,
                "required_params": required,
                "ports": b.ports.iter().map(|x| x.name).collect::<Vec<_>>(),
                "parts": b.parts,
            })
        })
        .collect();
    json!({"blocks": blocks, "next": "describe_circuit_block for the parameters of a kind, then add_circuit_block"})
}

fn describe_circuit_block(p: &Project, args: &Value) -> Result<Value, String> {
    let kind = args.get("kind").and_then(Value::as_str).unwrap_or("");
    let example = CircuitBlock::examples()
        .into_iter()
        .find(|b| b.kind() == kind)
        .ok_or_else(|| {
            let known: Vec<&str> = CATALOGUE.iter().map(|b| b.kind).collect();
            format!("no circuit block {kind:?}; kinds: {}", known.join(", "))
        })?;
    let info = example.info();
    let command = Command::AddCircuitBlock {
        sheet_id: None,
        block: Box::new(example.clone()),
        net_bindings: Default::default(),
        position: None,
        passive_size: None,
    };
    let preview = match plan_circuit_block(p, &command) {
        Some(Ok(plan)) => json!({"ok": true, "plan": plan}),
        Some(Err(e)) => json!({"ok": false, "why": e.to_string()}),
        None => Value::Null,
    };
    Ok(json!({
        "revision": p.revision,
        "kind": info.kind,
        "title": info.title,
        "summary": info.summary,
        "ports": info.ports,
        "parts": info.parts,
        "block_schema": circuit_block_kind(info),
        "default_nets": "an empty default_net means: a supply is named from its voltage (3V3, 5V), a signal <main part>_<PORT>",
        "example": example,
        "example_preview": preview,
        "note": CALC_NOTE,
    }))
}

fn nets(p: &Project, only: Option<&str>) -> Value {
    let nl = netlist::build(p);
    let derived = eak_engineering::isolation::circuit(p).derived;
    let nets: Vec<Value> = nl
        .nets
        .values()
        .filter(|n| only.is_none_or(|o| o == n.name))
        .map(|n| {
            json!({
                "name": n.name,
                "pins": n.pins.iter().map(|r| json!({
                    "symbol_id": r.symbol_id, "refdes": r.refdes, "pin": r.pin,
                    "pin_name": r.pin_name, "type": r.electrical_type,
                })).collect::<Vec<_>>(),
                "has_power_port": n.has_power_port,
                "label_names": n.label_names,
                "voltage_v": eak_engineering::power::net_voltage(&p.constraints, &n.name),
                "inferred_voltage": derived.get(&n.name).map(|d| json!({
                    "low_v": d.low, "high_v": d.high, "from": d.from,
                })),
            })
        })
        .collect();
    json!({
        "revision": p.revision,
        "nets": nets,
        "voltage_note": "inferred_voltage is a bound from the supplies of the parts on a net nobody declared (voltage_v null). It is not a declaration: a spacing that falls short on it is UNKNOWN until SetNetVoltage states the voltage",
        "dangling_wire_ends": nl.dangling_wire_ends.iter().map(|(id, pt)| json!({"wire_id": id, "at": pt})).collect::<Vec<_>>(),
    })
}

/// `calc_impedance`: estimates from the stack-up of the project, per signal layer.
fn calc_impedance(p: &Project, args: &Value) -> Result<Value, String> {
    use eak_core::{CopperLayer, LayerKind};
    use eak_engineering::impedance::{self as z, Estimate, PairLimits};
    use eak_engineering::pair_rules::MIN_SIZED_GAP;
    let positive = |key: &str| -> Result<Option<f64>, String> {
        match arg_num(args, key)? {
            Some(v) if !(v.is_finite() && v > 0.0) => {
                Err(format!("{key}: must be above 0, got {v}"))
            }
            v => Ok(v),
        }
    };
    let nm = |v: Option<f64>| v.map(|mm| (mm * 1e6).round() as eak_core::Nm);
    let mm = |v: eak_core::Nm| v as f64 / 1e6;
    let (width, gap) = (nm(positive("width_mm")?), nm(positive("gap_mm")?));
    let (z0, zdiff) = (positive("target_z0_ohm")?, positive("target_zdiff_ohm")?);
    if width.is_none() && z0.is_none() && zdiff.is_none() {
        return Err("give width_mm (with gap_mm for a pair), target_z0_ohm or target_zdiff_ohm, e.g. {\"target_zdiff_ohm\": 100}".into());
    }
    let stack = &p.pcb.board.stackup;
    let only: Option<CopperLayer> = match args.get("layer") {
        None | Some(Value::Null) => None,
        Some(v) => Some(serde_json::from_value(v.clone()).map_err(|e| format!("layer: {e}"))?),
    };
    if let Some(l) = only {
        match stack.kind_of(l) {
            Some(LayerKind::Signal) => {}
            Some(_) => {
                return Err(format!(
                    "layer: {} is a plane; tracks run on signal layers",
                    l.name()
                ))
            }
            None => {
                let have: Vec<String> = stack.layer_ids().iter().map(|l| l.name()).collect();
                return Err(format!(
                    "layer: {} is not in this stack-up; it has {}",
                    l.name(),
                    have.join(", ")
                ));
            }
        }
    }
    let signal = stack.layers.iter().filter(|l| l.kind == LayerKind::Signal);
    let wanted = signal.filter(|l| only.is_none_or(|o| o == l.layer));
    let rows: Vec<Value> = wanted
        .map(|l| {
            let geometry = z::geometry(stack, l.layer);
            let estimate = |f: &dyn Fn(z::Geometry) -> Estimate| match &geometry {
                Ok(g) => f(*g),
                Err(missing) => Estimate::Unknown {
                    missing: missing.clone(),
                },
            };
            let mut row = json!({"layer": l.layer, "name": l.layer.name()});
            if let Some(w) = width {
                row["z0"] = json!(estimate(&|g| z::z0(g, w)));
                if let Some(s) = gap {
                    row["zdiff"] = json!(estimate(&|g| z::zdiff(g, w, s)));
                }
            }
            if let Some(ohm) = z0 {
                row["width_for_target_z0"] = match z::width_for(stack, l.layer, ohm) {
                    z::Sizing::Known {
                        value,
                        achieved_ohm,
                        formula,
                        range_ohm,
                        ..
                    } => json!({
                        "state": "known", "width_mm": mm(value), "achieved_ohm": achieved_ohm,
                        "range_ohm": range_ohm, "formula": formula,
                        "below_board_minimum": value < p.constraints.min_track_width,
                    }),
                    z::Sizing::Unknown { missing } => {
                        json!({"state": "unknown", "missing": missing})
                    }
                };
            }
            if let Some(ohm) = zdiff {
                let limits = PairLimits {
                    width,
                    gap,
                    min_width: p.constraints.min_track_width,
                    min_gap: gap.unwrap_or(p.constraints.min_clearance.max(MIN_SIZED_GAP)),
                    prefer_width: width.unwrap_or(p.constraints.min_track_width),
                };
                // With both figures given there is nothing to size: say what they give.
                row["pair_for_target_zdiff"] = match (width, gap) {
                    (Some(w), Some(s)) => json!(estimate(&|g| z::zdiff(g, w, s))),
                    _ => match z::pair_for(stack, l.layer, ohm, &limits) {
                        Ok(size) => json!({
                            "state": "known", "width_mm": mm(size.width), "gap_mm": mm(size.gap),
                            "achieved_ohm": size.achieved_ohm, "formula": size.formula,
                            "range_ohm": z::geometry(stack, l.layer).ok().and_then(|g| {
                                match z::zdiff(g, size.width, size.gap) {
                                    Estimate::Known { range_ohm, .. } => range_ohm,
                                    Estimate::Unknown { .. } => None,
                                }
                            }),
                        }),
                        Err(missing) => json!({"state": "unknown", "missing": missing}),
                    },
                };
            }
            row
        })
        .collect();
    Ok(json!({
        "revision": p.revision,
        "layers": rows,
        "tolerance": "closed-form estimates, typically within 10 % of a field solver inside the validity range each formula names; range_ohm is what the permittivities of a mixed dielectric allow, without that tolerance",
        "not_modelled": ["solder mask", "plating and etch taper of outer tracks", "crosstalk from other tracks", "a pair over one plane on an inner layer"],
        "note": "the fabricator's controlled-impedance stack-up is authoritative",
    }))
}

/// Execute a read-only tool. `Ok(None)` means `name` is not a read-only tool.
pub fn run(name: &str, args: &Value, p: &Project) -> Option<Result<Value, String>> {
    let r = match name {
        "get_design_summary" => Ok(summary(p)),
        "get_requirements" => Ok(requirements(p)),
        "classify_domain" => {
            serde_json::to_value(crate::domain::classify_project(p)).map_err(|e| e.to_string())
        }
        "analyze_placement" => {
            let mut v = memo::result(name, "", p, || {
                json!(eak_engineering::placement_intel::analyze(p))
            });
            v["revision"] = json!(p.revision);
            v["area_budget"] = json!(eak_engineering::area_budget::budget(p));
            Ok(v)
        }
        "analyze_routing" => {
            let preview = args.get("preview").and_then(Value::as_bool);
            let preview = preview.unwrap_or(true);
            // The rest of the time is for the analysis around the dry run.
            let limit = args.get("max_seconds").and_then(Value::as_u64);
            let seconds = limit.map_or(DRY_RUN_S, |s| (s / 2).max(1));
            // A run that hit its limit answers the question for that limit only.
            let key = format!("preview {preview}, {seconds} s");
            Ok(memo::result(name, &key, p, || {
                analyze_routing(p, preview, seconds)
            }))
        }
        "analyze_unrouted" => analyze_unrouted(p, args),
        "plan_fanout" => plan_fanout(p, args),
        "plan_replication" => plan_replication(p, args),
        "analyze_length_matching" => {
            let plan = eak_engineering::length_plan::analyze(p);
            serde_json::to_value(&plan)
                .map(|mut v| {
                    v["revision"] = json!(p.revision);
                    v
                })
                .map_err(|e| e.to_string())
        }
        "verify_routing" => Ok(memo::result(name, "", p, || verify_routing(p))),
        "search_parts" => parts::search(args, p),
        "describe_part" => parts::describe(args, p),
        "list_library_components" => Ok(json!({"revision": p.revision, "components": library(p)})),
        "list_circuit_blocks" => Ok(circuit_blocks()),
        "describe_circuit_block" => describe_circuit_block(p, args),
        "get_netlist" => Ok(nets(p, args.get("net").and_then(Value::as_str))),
        "run_erc" => report(&eak_validation::erc::run(p), args),
        "schematic_readability" => serde_json::to_value(eak_validation::readability::run(p, None))
            .map_err(|e| e.to_string()),
        "run_drc" => report(&eak_validation::drc::run(p), args),
        "calc_trace_width" => (|| {
            let current = req_num(args, "current_a")?;
            let rise = arg_num(args, "temp_rise_c")?.unwrap_or(p.constraints.temp_rise_c);
            // From the argument or the project's own top-layer copper; never a silent 1 oz.
            let oz = match arg_num(args, "copper_oz")? {
                Some(v) => v,
                None => p
                    .pcb
                    .board
                    .stackup
                    .copper_oz(eak_core::CopperLayer::Top)
                    .ok_or("copper_oz is required: the stackup has no top copper layer")?,
            };
            let internal = args
                .get("internal")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mm = ipc::trace_width_mm(current, internal, oz, rise).map_err(|e| e.to_string())?;
            Ok(json!({
                "width_mm": mm, "width_mil": mm * ipc::MIL_PER_MM,
                "inputs": {"current_a": current, "temp_rise_c": rise, "copper_oz": oz, "internal": internal},
                "method": "IPC-2221 I = k·ΔT^0.44·A^0.725",
                "verified_against_standard": ipc::VERIFIED_AGAINST_STANDARD,
                "note": CALC_NOTE,
            }))
        })(),
        "calc_conductor_clearance" => (|| {
            let v = req_num(args, "voltage_v")?;
            let cond: ipc::ClearanceCondition =
                serde_json::from_value(args.get("condition").cloned().unwrap_or(Value::Null))
                    .map_err(|e| format!("condition: {e}"))?;
            Ok(json!({
                "clearance_mm": ipc::clearance_mm(v, cond), "voltage_v": v, "condition": cond,
                "method": "IPC-2221B Table 6-1",
                "verified_against_standard": ipc::VERIFIED_AGAINST_STANDARD,
                "note": CALC_NOTE,
            }))
        })(),
        "calc_impedance" => calc_impedance(p, args),
        "calc_led_resistor" => (|| {
            let (vs, vf, i) = (
                req_num(args, "supply_v")?,
                req_num(args, "forward_v")?,
                req_num(args, "current_a")?,
            );
            let r = calc::led_resistor_ohm(vs, vf, i).map_err(|e| e.to_string())?;
            let pw = calc::resistor_power_w(i, r).map_err(|e| e.to_string())?;
            Ok(json!({"resistance_ohm": r, "resistor_power_w": pw, "note": CALC_NOTE}))
        })(),
        "calc_voltage_divider" => (|| {
            let vout = calc::divider_vout(
                req_num(args, "vin_v")?,
                req_num(args, "r1_ohm")?,
                req_num(args, "r2_ohm")?,
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({"vout_v": vout, "note": CALC_NOTE}))
        })(),
        "calc_linear_regulator" => (|| {
            let pd = calc::linear_reg_dissipation_w(
                req_num(args, "vin_v")?,
                req_num(args, "vout_v")?,
                req_num(args, "iout_a")?,
                arg_num(args, "iq_a")?.unwrap_or(0.0),
            )
            .map_err(|e| e.to_string())?;
            let tj = match arg_num(args, "theta_ja_c_per_w")? {
                Some(theta) => Some(
                    calc::junction_temp_c(arg_num(args, "ambient_c")?.unwrap_or(25.0), pd, theta)
                        .map_err(|e| e.to_string())?,
                ),
                None => None,
            };
            Ok(json!({"dissipation_w": pd, "junction_temp_c": tj, "note": CALC_NOTE}))
        })(),
        "calc_rc_time_constant" => (|| {
            let tau = calc::rc_time_constant_s(req_num(args, "r_ohm")?, req_num(args, "c_f")?)
                .map_err(|e| e.to_string())?;
            Ok(json!({"tau_s": tau, "note": CALC_NOTE}))
        })(),
        _ => return None,
    };
    Some(r)
}

fn plan_fanout(p: &Project, args: &Value) -> Result<Value, String> {
    let take = |key: &str| args.get(key).cloned().unwrap_or(Value::Null);
    let bad = |e: serde_json::Error| e.to_string();
    let nets: Option<Vec<String>> = serde_json::from_value(take("priority_nets")).map_err(bad)?;
    let footprint = args.get("footprint_id").and_then(Value::as_str);
    let footprint = footprint.ok_or("missing required argument footprint_id")?;
    let ask = eak_runtime::command::fanout_request(
        p,
        &footprint.to_string(),
        serde_json::from_value(take("layers")).map_err(bad)?,
        serde_json::from_value(take("via")).map_err(bad)?,
        nets.unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    let plan = eak_engineering::fanout::plan(p, &ask)?;
    let mut out = serde_json::to_value(&plan).map_err(bad)?;
    out["revision"] = json!(p.revision);
    Ok(out)
}

fn plan_replication(p: &Project, args: &Value) -> Result<Value, String> {
    use eak_runtime::replicate::{plan, Replicate};
    let ask: Replicate = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
    let found = plan(p, &ask).map_err(|e| e.to_string())?;
    let mut out = serde_json::to_value(&found).map_err(|e| e.to_string())?;
    out["revision"] = json!(p.revision);
    if found.ready {
        let arguments = serde_json::to_value(&ask).map_err(|e| e.to_string())?;
        out["call"] = json!({"tool": "ReplicateLayout", "arguments": arguments});
    }
    Ok(out)
}

/// Per-net diagnosis of the open connections, on the board as it is.
fn analyze_unrouted(p: &Project, args: &Value) -> Result<Value, String> {
    use eak_runtime::command::{route_options, AutoRouteOptions};
    if p.pcb.board.outline.len() < 3 {
        return Ok(json!({
            "revision": p.revision,
            "not_evaluated": "the board has no outline yet; draw it with SetBoardOutline",
        }));
    }
    let take = |key: &str| args.get(key).cloned().unwrap_or(Value::Null);
    let bad = |e: serde_json::Error| e.to_string();
    let nets: Option<Vec<String>> = serde_json::from_value(take("nets")).map_err(bad)?;
    let options = AutoRouteOptions {
        region: serde_json::from_value(take("region")).map_err(bad)?,
        layers: serde_json::from_value(take("layers")).map_err(bad)?,
        max_seconds: serde_json::from_value(take("max_seconds")).map_err(bad)?,
        ..Default::default()
    };
    let options = route_options(p, &nets, &options).map_err(|e| e.to_string())?;
    let board = eak_engineering::placement_intel::with_part_keepouts(p);
    let found = eak_engineering::router::diagnose(&board, &options);
    let mut out = serde_json::to_value(&found).map_err(bad)?;
    out["revision"] = json!(p.revision);
    out["note"] = json!("each net was tried alone: nets that are routable here can still get in each other's way in one run. Nothing was written, and this is no check of the board");
    Ok(out)
}

/// Time of the dry run unless the caller sets one. AutoRoute, which keeps its result, may take
/// longer: 0.4 s for every pad made this analysis run for 15 minutes on a board of 650 parts.
const DRY_RUN_S: u64 = 60;

/// Routing analysis: priority order, pairs, per-net width/via, and (optionally) a dry-run route of
/// at most `seconds`.
fn analyze_routing(p: &Project, preview: bool, seconds: u64) -> Value {
    use eak_engineering::{copper, priority, router, routing_intel as ri};
    let conn = copper::analyse(p);
    let mut todo = conn.ratsnest.clone();
    priority::order_connections(p, &mut todo);
    let nets: std::collections::BTreeSet<String> = todo.iter().map(|(n, _, _)| n.clone()).collect();
    let terminals = priority::terminal_counts(p);
    let fast = priority::high_speed_nets(p);
    let order: Vec<Value> = todo
        .iter()
        .take(40)
        .map(|(n, a, b)| {
            json!({
                "net": n,
                "priority": priority::net_priority(
                    n,
                    terminals.get(n).copied().unwrap_or(2),
                    p.constraints.net_currents_a.get(n).copied(),
                    fast.contains(n),
                ),
                "length_mm": (a.dist(*b) / 1e3).round() / 1e3,
            })
        })
        .collect();
    let specs: Vec<ri::NetSpec> = nets.iter().map(|n| ri::net_spec(p, n)).collect();
    let mut out = json!({
        "revision": p.revision,
        "unrouted_connections": todo.len(),
        "priority_order": order,
        "differential_pairs": ri::diff_pairs(&nets),
        "net_specs": specs,
        "shorts": conn.shorts.len(),
        "limitations": [
            "only pairs declared with SetDiffPair are routed coupled where both members fit, and length matched to max_skew (DRC-037 reports a mostly uncoupled one); with a target impedance alone, width and gap are worked out from the stack-up; a pair listed here by net name alone is routed as two nets",
            "the router routes on every signal layer with through vias, and blind/buried vias only of a span the board allows (SetViaSpans); plane layers are not routed on, pads of a plane's net are joined to it with a via; differential pairs change layers with through vias only",
            "widths are IPC-2221 current sizing only; lengths are matched within declared pairs and declared length groups (SetLengthGroup) only",
            "a dry run is not applied: run AutoRoute, then verify_routing",
        ],
    });
    if !preview {
        return out;
    }
    if p.pcb.board.outline.len() < 3 {
        out["preview"] = json!({"skipped": "set a board outline before routing"});
        return out;
    }
    let options = router::RouterOptions {
        max_seconds: Some(seconds),
        ..Default::default()
    };
    eak_core::budget::phase("routing dry run");
    let start = std::time::Instant::now();
    let res = router::route(p, &options);
    // The router ends by itself when the call is stopped; what it has then is no answer to keep.
    eak_core::budget::checkpoint();
    let took = start.elapsed().as_secs_f64();
    let limited = res.time_limited || took >= seconds as f64;
    out["preview"] = json!({
        "routed_connections": res.routed_connections,
        "failed_connections": res.failed_connections.iter().take(20).map(|(net, a, b, why)| {
            json!({"net": net, "from": a, "to": b, "why": why})
        }).collect::<Vec<_>>(),
        "tracks": res.tracks.len(),
        "vias": res.vias.len(),
        "passes": res.passes,
        "ripups": res.ripups,
        "stagnated": res.stagnated,
        "congestion_hotspots": res.congestion,
        "outcomes": res.outcomes,
        "effort_exhausted": res.effort_exhausted,
        "pairs": res.pairs,
        "pair_outcomes": res.pair_outcomes,
        "notes": res.notes,
        "grid_pitch_nm": res.grid_pitch,
        "applied": false,
        "seconds": (took * 10.0).round() / 10.0,
        "time_limit_s": seconds,
        "time_limited": limited,
    });
    if limited {
        out["partial"] = json!(true);
        out["complete"] = json!(false);
        out["covered"] = json!(["priority_order", "differential_pairs", "net_specs"]);
        out["not_covered"] = json!([format!(
            "the dry run stopped at its limit of {seconds} s: a connection it lists as failed may only have had no turn; raise max_seconds, or run AutoRoute"
        )]);
    }
    out
}

/// Independent verification of the routed board: connectivity plus DRC, never a certification.
fn verify_routing(p: &Project) -> Value {
    let conn = eak_engineering::copper::analyse(p);
    let drc = eak_validation::drc::run(p);
    let split: Vec<Value> = conn
        .net_groups
        .iter()
        .filter(|(_, g)| **g > 1)
        .map(|(n, g)| json!({"net": n, "copper_groups": g}))
        .collect();
    let drc_errors: Vec<Value> = drc
        .findings
        .iter()
        .filter(|f| f.severity == eak_validation::Severity::Error)
        .take(30)
        .map(|f| json!({"rule_id": f.rule_id, "message": f.message, "objects": f.objects}))
        .collect();
    let clean = conn.ratsnest.is_empty() && conn.shorts.is_empty() && drc.errors == 0;
    let mut not_implemented = drc.not_implemented.clone();
    not_implemented.extend(
        [
            "length matching of nets in no declared pair or length group (SetDiffPair, SetLengthGroup)",
            "impedance and return path of nets in no declared pair and no net class with a target impedance",
            "board temperature: DRC-008 and DRC-027 compare each track and via with a current formula, not with a thermal simulation",
        ]
        .map(String::from),
    );
    json!({
        "revision": p.revision,
        "outcome": if clean { "NO_ERRORS_IN_IMPLEMENTED_CHECKS" } else { "ERRORS" },
        "unrouted_connections": conn.ratsnest.len(),
        "nets_with_split_copper": split,
        "shorts": conn.shorts.iter().map(|(a, b, ia, ib)| json!({"net_a": a, "net_b": b, "item_a": ia, "item_b": ib})).collect::<Vec<_>>(),
        "drc_errors": drc.errors,
        "drc_warnings": drc.warnings,
        "drc_error_findings": drc_errors,
        "not_judged": drc.not_evaluated,
        "not_implemented": not_implemented,
        "limitations": drc.limitations,
        "note": "no errors in implemented checks does not mean the board is correct or manufacturing-ready",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The router ends by itself when its caller is stopped: such a run must not be kept as whole.
    #[test]
    fn a_stopped_routing_analysis_gives_no_result() {
        use eak_core::budget::{run as limited, Budget, Stopped};
        let mut p = Project::new("stopped");
        let corners = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];
        p.pcb.board.outline = corners.map(|(x, y)| eak_core::Point::mm(x, y)).to_vec();
        let over = Budget::new(Some(std::time::Duration::ZERO));
        let r = limited(&over, || run("analyze_routing", &json!({}), &p));
        assert_eq!(r.err(), Some(Stopped::TimeLimit));
    }

    #[test]
    fn routing_tools_work_on_an_empty_project() {
        let p = Project::new("t");
        let a = run("analyze_routing", &json!({}), &p).unwrap().unwrap();
        assert_eq!(a["unrouted_connections"], json!(0));
        assert!(a["preview"]["skipped"].is_string());
        let u = run("analyze_unrouted", &json!({}), &p).unwrap().unwrap();
        assert!(u["not_evaluated"].is_string(), "{u}");
        let v = run("verify_routing", &json!({}), &p).unwrap().unwrap();
        assert!(v["not_implemented"].as_array().unwrap().len() >= 4);
    }

    /// Regression: DRC checks declared groups, impedance and return paths, but this tool said that
    /// nobody does, and it did not say which rules were left open on the board at hand.
    #[test]
    fn verify_routing_says_what_the_drc_judged_and_what_it_left_open() {
        let mut p = Project::new("t");
        p.constraints.length_groups.push(eak_core::LengthGroupRule {
            name: "BUS".into(),
            nets: vec!["A0".into(), "A1".into()],
            ..Default::default()
        });
        let v = run("verify_routing", &json!({}), &p).unwrap().unwrap();
        let open = v["not_judged"].as_array().unwrap();
        assert!(open.iter().any(|r| r["rule_id"] == "DRC-040"), "{v}");
        let missing = v["not_implemented"].to_string();
        for wrong in ["\"controlled impedance\"", "return-path analysis"] {
            assert!(!missing.contains(wrong), "{missing}");
        }
    }

    #[test]
    fn the_routing_preview_lists_declared_pairs() {
        let mut p = Project::new("t");
        let corners = [(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)];
        p.pcb.board.outline = corners.map(|(x, y)| eak_core::Point::mm(x, y)).to_vec();
        p.constraints.diff_pairs.push(eak_core::DiffPairRule {
            positive: "D_P".into(),
            negative: "D_N".into(),
            width: None,
            gap: Some(150_000),
            target_zdiff_ohm: None,
            zdiff_tolerance_pct: None,
            max_skew: Some(100_000),
        });
        let a = run("analyze_routing", &json!({}), &p).unwrap().unwrap();
        let pair = &a["preview"]["pair_outcomes"][0];
        assert_eq!(pair["fully_routed"], json!(false));
        assert_eq!(pair["not_evaluated"], json!(["skew", "coupling"]));
    }

    #[test]
    fn requirements_tool_reports_unknown_never_zero() {
        let p = Project::new("t");
        let r = run("get_requirements", &json!({}), &p).unwrap().unwrap();
        assert_eq!(r["revision"], 0);
        let c = &r["report"]["completeness"];
        assert!(c["total"].as_u64().unwrap() > 0);
        assert_eq!(c["unknown"], c["total"]);
        assert_eq!(c["percent_firm"], 0);
        let fields = r["report"]["fields"].as_array().unwrap();
        assert!(fields
            .iter()
            .all(|f| f["status"] == "UNKNOWN" && f.get("value").is_none()));
        assert!(r["report"]["operations"]
            .as_array()
            .unwrap()
            .iter()
            .all(|o| o["ready"] == false));
        assert!(r["report"]["not_implemented"].is_array());
        assert!(r["catalogue"]["fields"].as_array().unwrap().len() > 40);
    }

    #[test]
    fn every_listed_tool_dispatches_and_names_are_unique() {
        let p = Project::new("t");
        let tools = read_tools();
        let mut names: Vec<_> = tools.iter().map(|t| t.spec.name.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), tools.len());
        for t in &tools {
            assert!(
                run(&t.spec.name, &json!({}), &p).is_some(),
                "{} not dispatched",
                t.spec.name
            );
        }
        assert!(run("PlaceSymbol", &json!({}), &p).is_none());
    }

    #[test]
    fn calculators_match_the_engineering_core() {
        let p = Project::new("t");
        let r = run(
            "calc_led_resistor",
            &json!({"supply_v": 5, "forward_v": "2", "current_a": "10m"}),
            &p,
        )
        .unwrap()
        .unwrap();
        assert!((r["resistance_ohm"].as_f64().unwrap() - 300.0).abs() < 1e-9);
        let w = run("calc_trace_width", &json!({"current_a": 1.0}), &p)
            .unwrap()
            .unwrap();
        let expect = ipc::trace_width_mm(1.0, false, 1.0, 10.0).unwrap();
        assert!((w["width_mm"].as_f64().unwrap() - expect).abs() < 1e-12);
        assert_eq!(w["verified_against_standard"], false);
        let reg = run(
            "calc_linear_regulator",
            &json!({"vin_v": 5, "vout_v": 3.3, "iout_a": 0.5, "theta_ja_c_per_w": 90}),
            &p,
        )
        .unwrap()
        .unwrap();
        assert!((reg["junction_temp_c"].as_f64().unwrap() - 101.5).abs() < 1e-9);
        // Non-physical inputs are refused, never guessed.
        assert!(run(
            "calc_led_resistor",
            &json!({"supply_v": 3, "forward_v": 3.3, "current_a": 0.01}),
            &p
        )
        .unwrap()
        .is_err());
        assert!(run(
            "calc_conductor_clearance",
            &json!({"voltage_v": 50, "condition": "Z9"}),
            &p
        )
        .unwrap()
        .is_err());
    }

    /// The impedance of a layer is there before routing, and a missing model names what it lacks.
    #[test]
    fn calc_impedance_answers_for_the_layers_of_the_stack_up() {
        let mut p = Project::new("t");
        let ask = |p: &Project, args: Value| run("calc_impedance", &args, p).unwrap();
        // The two-layer default has no plane.
        let v = ask(&p, json!({"target_zdiff_ohm": 100})).unwrap();
        let bare = &v["layers"][0]["pair_for_target_zdiff"];
        assert_eq!(bare["state"], "unknown", "{v}");
        assert!(bare["missing"].as_str().unwrap().contains("plane"), "{v}");
        let mut st = eak_core::Stackup::multilayer(6, 1_600_000, 1.0, 0.5, "FR-4", 4.5);
        st.layers[3].kind = eak_core::LayerKind::Plane;
        for i in [0, 2, 4] {
            st.layers[i].er = 4.3;
        }
        p.pcb.board.stackup = st;
        let args = json!({"layer": {"inner": 2}, "target_zdiff_ohm": 100, "target_z0_ohm": 55});
        let v = ask(&p, args).unwrap();
        assert_eq!(v["layers"].as_array().unwrap().len(), 1, "{v}");
        let pair = &v["layers"][0]["pair_for_target_zdiff"];
        assert_eq!(pair["state"], "known", "{v}");
        assert!((pair["achieved_ohm"].as_f64().unwrap() - 100.0).abs() < 3.0);
        assert!(pair["range_ohm"][0].as_f64() < pair["range_ohm"][1].as_f64());
        assert_eq!(
            v["layers"][0]["width_for_target_z0"]["state"], "known",
            "{v}"
        );
        let (w, s) = (&pair["width_mm"], &pair["gap_mm"]);
        let again = ask(
            &p,
            json!({"layer": {"inner": 2}, "width_mm": w, "gap_mm": s}),
        )
        .unwrap();
        assert_eq!(again["layers"][0]["zdiff"]["ohm"], pair["achieved_ohm"]);
        for bad in [
            json!({}),
            json!({"width_mm": -1}),
            json!({"layer": {"inner": 1}, "width_mm": 0.2}),
            json!({"layer": {"inner": 9}, "width_mm": 0.2}),
        ] {
            assert!(ask(&p, bad.clone()).is_err(), "{bad}");
        }
    }

    #[test]
    fn reports_carry_not_implemented_lists() {
        let p = Project::new("t");
        for t in ["run_erc", "run_drc"] {
            let r = run(t, &json!({}), &p).unwrap().unwrap();
            assert_eq!(r["revision"], 0);
            assert!(r["not_implemented"].is_array());
            assert!(r["limitations"].is_array());
        }
    }
}
