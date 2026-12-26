//! Fail-closed engineering gates (integration directive §3G).
//!
//! A gate is `PASS` only when executed evidence for this exact revision shows no violation.
//! A deterministic violation is `FAIL`; missing inputs or evidence are `UNKNOWN`; a gate whose
//! check was not executed is `NOT_RUN`. Only `PASS` counts as passing, and a stored gate report
//! for an older revision or input hash is stale ([`GateReport::is_current_for`]). AI
//! confidence has no input here: gates read the EAK-IR and the deterministic checks only.
//!
//! Knowledge source: the hard-gate lifecycle of DESK `desk/quality.py` (commit
//! 5ad8492c37a5dac919d97f4eccd8250780490e7a, MIT), re-implemented over EAK's own DRC, DFM and
//! copper engines. DESK's weighted quality score is deliberately not carried over: a score
//! can never override a gate, and EAK reports the gates alone.

use crate::dfm::{self, FabProfile};
use crate::drc;
use crate::erc;
use crate::mech;
use crate::report::{project_hash, Finding, Report, Severity};
use crate::state::CheckState;
use eak_core::{PinType, Project};
use eak_engineering::{copper, netlist, power};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GateState {
    Pass,
    Fail,
    Unknown,
    NotRun,
}

/// What a gate's state rests on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    /// `DRC`, `DFM`, `STACKUP`, `NETLIST`, `POWER` …
    pub source: String,
    pub rule_ids: Vec<String>,
    /// Ids of the findings that decided the gate (empty when it passed).
    pub finding_ids: Vec<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Gate {
    pub id: String,
    pub title: String,
    pub state: GateState,
    /// Required gates block release labels when not `PASS`; advisory gates are reported only.
    pub required: bool,
    pub reasons: Vec<String>,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateReport {
    pub project_id: String,
    pub revision: u64,
    pub input_sha256: String,
    pub tool: String,
    /// Fabrication profile the capability gate used, if any.
    pub fab_profile: Option<String>,
    pub gates: Vec<Gate>,
    /// True only when every required gate is `PASS`.
    pub required_passed: bool,
    /// One line per required gate that is not `PASS`.
    pub blocking: Vec<String>,
    pub statement: String,
}

impl GateReport {
    /// A gate report only speaks for the revision and canonical input it was computed from.
    pub fn is_current_for(&self, p: &Project) -> bool {
        self.project_id == p.id
            && self.revision == p.revision
            && self.input_sha256 == project_hash(p)
    }
}

/// Warnings that hold the PCB gate like errors: a net that goes nowhere, and a board nobody can
/// program (ADR-0105). They stay warnings while the schematic is being drawn.
pub const HOLDING: [&str; 2] = ["ERC-034", "ERC-035"];

/// The rules behind each gate that reads findings, with the severity from which one fails it.
const GATE_RULES: &[(&str, &[(&str, Severity)])] = &[
    (
        "no_shorts",
        &[("DRC-003", Severity::Error), ("DRC-032", Severity::Error)],
    ),
    (
        "required_pads_connected",
        &[("DRC-004", Severity::Error), ("DRC-011", Severity::Error)],
    ),
    (
        "net_connectivity",
        &[
            ("DRC-010", Severity::Error),
            ("DRC-012", Severity::Warning),
        ],
    ),
    (
        "clearances",
        &[
            ("DRC-002", Severity::Error),
            ("DRC-029", Severity::Error),
            ("DRC-018", Severity::Error),
            ("DRC-034", Severity::Error),
            ("DRC-005", Severity::Error),
            ("DRC-032", Severity::Error),
        ],
    ),
    (
        "annular_ring",
        &[
            ("DRC-006", Severity::Error),
            ("DRC-019", Severity::Error),
            ("DRC-035", Severity::Error),
        ],
    ),
    ("board_outline", &[("DRC-009", Severity::Error)]),
    (
        "stackup",
        &[
            ("DRC-016", Severity::Warning),
            ("DRC-017", Severity::Warning),
            ("DRC-033", Severity::Error),
        ],
    ),
    (
        "copper_continuity",
        &[
            ("DRC-013", Severity::Warning),
            ("DRC-014", Severity::Warning),
        ],
    ),
    (
        "electrical_constraints",
        &[
            ("DRC-008", Severity::Error),
            ("DRC-014", Severity::Error),
            ("DRC-028", Severity::Error),
        ],
    ),
    (
        "part_ratings",
        &[
            ("ERC-011", Severity::Error),
            ("ERC-022", Severity::Error),
            ("ERC-023", Severity::Error),
            ("ERC-024", Severity::Error),
        ],
    ),
    (
        "mechanical_fit",
        &[
            ("MECH-001", Severity::Error),
            ("MECH-002", Severity::Error),
            ("MECH-003", Severity::Error),
            ("MECH-004", Severity::Error),
            ("MECH-005", Severity::Error),
        ],
    ),
];

fn rules_of(gate: &str) -> &'static [(&'static str, Severity)] {
    GATE_RULES
        .iter()
        .find(|(id, _)| *id == gate)
        .map_or(&[], |(_, rules)| rules)
}

/// The gates a finding holds (ADR-0128): the stage gates `pcb_sync`, `routing` and `release`, and
/// the gates of [`evaluate`]. `severity` is the one at default settings.
pub fn blocked_by(rule: &str, severity: Severity) -> Vec<&'static str> {
    let error = severity == Severity::Error;
    let (erc, sch) = (rule.starts_with("ERC-"), rule.starts_with("SCH-"));
    let mut out = vec![];
    if (erc || sch) && (error || HOLDING.contains(&rule)) {
        out.push("pcb_sync");
    }
    if ["DRC-007", "DRC-010"].contains(&rule) {
        out.push("routing");
    }
    let hit = |(id, min): &(&str, Severity)| *id == rule && severity >= *min;
    let mut gates: Vec<&str> = GATE_RULES
        .iter()
        .filter(|(_, rules)| rules.iter().any(hit))
        .map(|(gate, _)| *gate)
        .collect();
    if error && rule.starts_with("DFM-") {
        gates.push("fabricator_capability");
    }
    if (error && !sch) || !gates.is_empty() {
        out.push("release");
    }
    out.extend(gates);
    out
}

fn short(hash: &str) -> &str {
    &hash[..hash.len().min(12)]
}

/// Gate over the findings `hits` selected from report `r` (`FAIL` when any).
fn gate_from(
    id: &str,
    title: &str,
    r: &Report,
    rule_ids: Vec<String>,
    hits: Vec<&Finding>,
    required: bool,
) -> Gate {
    let mut reasons: Vec<String> = hits
        .iter()
        .take(20)
        .map(|f| format!("{}: {}", f.rule_id, f.message))
        .collect();
    if hits.len() > 20 {
        reasons.push(format!("… and {} more", hits.len() - 20));
    }
    Gate {
        id: id.into(),
        title: title.into(),
        state: if hits.is_empty() {
            GateState::Pass
        } else {
            GateState::Fail
        },
        required,
        reasons,
        evidence: vec![Evidence {
            source: r.check.clone(),
            rule_ids,
            finding_ids: hits.iter().map(|f| f.id.clone()).collect(),
            detail: format!(
                "{} report, revision {}, input {}",
                r.check,
                r.revision,
                short(&r.input_sha256)
            ),
        }],
    }
}

/// Gate over report findings: `FAIL` when any finding of `rules` has at least the given severity.
fn from_findings(
    id: &str,
    title: &str,
    r: &Report,
    rules: &[(&str, Severity)],
    required: bool,
) -> Gate {
    let hits: Vec<&Finding> = r
        .findings
        .iter()
        .filter(|f| {
            rules
                .iter()
                .any(|(rule, min)| f.rule_id == *rule && f.severity >= *min)
        })
        .collect();
    let rule_ids = rules.iter().map(|(rule, _)| rule.to_string()).collect();
    gate_from(id, title, r, rule_ids, hits, required)
}

/// Required gate over its rules in `r`: `FAIL` on an error finding, else `UNKNOWN` when any of the
/// rules could not be evaluated.
fn rules_gate(id: &str, title: &str, r: &Report) -> Gate {
    let rules = rules_of(id);
    let mut g = from_findings(id, title, r, rules, true);
    for rr in &r.rule_results {
        if rules.iter().any(|(id, _)| rr.rule_id == *id) && rr.state == CheckState::Unknown {
            let why = format!("{} is UNKNOWN: {}", rr.rule_id, rr.reason);
            unknown_unless_failed(&mut g, why);
        }
    }
    g
}

/// `UNKNOWN` unless the gate already failed: a deterministic violation outranks missing data.
fn unknown_unless_failed(g: &mut Gate, reason: impl Into<String>) {
    if g.state != GateState::Fail {
        g.state = GateState::Unknown;
    }
    g.reasons.push(reason.into());
}

/// Non-reference nets that carry power by the schematic (a power-port label or a power pin).
pub fn power_nets(p: &Project) -> Vec<String> {
    netlist::build(p)
        .nets
        .values()
        .filter(|n| !power::is_reference_net(&n.name))
        .filter(|n| {
            n.has_power_port
                || n.pins
                    .iter()
                    .any(|r| matches!(r.electrical_type, PinType::PowerIn | PinType::PowerOut))
        })
        .map(|n| n.name.clone())
        .collect()
}

const FAB_TITLE: &str = "Board fits the fabricator's published capabilities";

fn fabricator_gate(p: &Project, fab: Option<&FabProfile>) -> Gate {
    let Some(fab) = fab else {
        return Gate {
            id: "fabricator_capability".into(),
            title: FAB_TITLE.into(),
            state: GateState::Unknown,
            required: true,
            reasons: vec!["no fabrication profile selected".into()],
            evidence: vec![],
        };
    };
    let r = dfm::run(p, fab);
    let hits: Vec<&Finding> = r
        .findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    let rule_ids = r.rules.iter().map(|x| x.id.clone()).collect();
    let mut g = gate_from("fabricator_capability", FAB_TITLE, &r, rule_ids, hits, true);
    if let Some(e) = g.evidence.first_mut() {
        e.detail = format!(
            "{}; profile {} ({}), source {}",
            e.detail, fab.id, fab.name, fab.source_url
        );
    }
    if !fab.verified {
        unknown_unless_failed(
            &mut g,
            format!("profile {} is unverified: {}", fab.id, fab.note),
        );
    }
    g
}

/// A gate any of whose rules the project disables is `NOT_RUN`, never `PASS` (ADR-0046, AD-8);
/// a gate with an overridden rule says that it used the default severity.
fn apply_rule_config(p: &Project, gates: &mut [Gate]) {
    let cfg = &p.constraints.rules;
    for g in gates {
        let ids: Vec<String> = g
            .evidence
            .iter()
            .flat_map(|e| e.rule_ids.iter().cloned())
            .collect();
        let disabled: Vec<&str> = ids
            .iter()
            .filter(|id| cfg.get(*id).is_some_and(|c| !c.enabled))
            .map(String::as_str)
            .collect();
        let overridden: Vec<&str> = ids
            .iter()
            .filter(|id| {
                cfg.get(*id)
                    .is_some_and(|c| c.enabled && c.severity.is_some())
            })
            .map(String::as_str)
            .collect();
        if !disabled.is_empty() {
            g.state = GateState::NotRun;
            g.reasons.insert(
                0,
                format!(
                    "{} disabled in the project's rule configuration: gate not run",
                    disabled.join(", ")
                ),
            );
        }
        if !overridden.is_empty() {
            g.reasons.push(format!(
                "severity of {} overridden in the project; this gate used the default severity",
                overridden.join(", ")
            ));
        }
    }
}

/// Evaluate every gate for the current revision. `fab` is the fabricator capability profile
/// the board is meant for; without one the capability gate is `UNKNOWN`.
pub fn evaluate(p: &Project, fab: Option<&FabProfile>) -> GateReport {
    // Gates run every rule at its default severity (ADR-0046): a severity override in the
    // project changes how findings are shown, never whether a gate passes.
    let at_defaults = {
        let mut d = p.clone();
        d.constraints.rules.clear();
        d
    };
    let drc = drc::run(&at_defaults);
    let has_copper = !copper::items(p).is_empty();
    let has_footprints = !p.pcb.footprints.is_empty();
    let mut gates = vec![];

    let mut g = from_findings(
        "no_shorts",
        "No short circuits between nets",
        &drc,
        rules_of("no_shorts"),
        true,
    );
    if !has_copper {
        unknown_unless_failed(&mut g, "no copper on the board: nothing to evaluate");
    }
    gates.push(g);

    let mut g = from_findings(
        "required_pads_connected",
        "Every required pad connected (no unrouted connections, no missing footprints)",
        &drc,
        rules_of("required_pads_connected"),
        true,
    );
    if !has_footprints {
        unknown_unless_failed(
            &mut g,
            "no footprints placed: pad connectivity not evaluated",
        );
    }
    gates.push(g);

    let mut g = from_findings(
        "net_connectivity",
        "Board connectivity matches the schematic; no dangling copper",
        &drc,
        rules_of("net_connectivity"),
        true,
    );
    if !has_footprints {
        unknown_unless_failed(
            &mut g,
            "no footprints placed: schematic/PCB consistency not evaluated",
        );
    }
    gates.push(g);

    let mut g = from_findings(
        "clearances",
        "Track, pad, via and zone clearances (net class, voltages, insulation, holes, board edge)",
        &drc,
        rules_of("clearances"),
        true,
    );
    if !has_copper {
        unknown_unless_failed(&mut g, "no copper on the board: nothing to evaluate");
    }
    // ADR-0048: DRC-002 UNKNOWN (a net with no declared voltage, or a configured clearance-matrix
    // cell no rule checks) means part of the clearance check did not run: never PASS.
    // The insulation distances of DRC-029 count the same way.
    for rr in drc.rule_results.iter().filter(|r| {
        ["DRC-002", "DRC-029"].contains(&r.rule_id.as_str())
            && r.state == crate::state::CheckState::Unknown
    }) {
        unknown_unless_failed(&mut g, format!("{} is UNKNOWN: {}", rr.rule_id, rr.reason));
    }
    // Net-class clearance applies to every net; the voltage part only to declared nets.
    let undeclared = drc::undeclared_nets_not_evaluated(p);
    let short = undeclared.iter().map(|t| crate::report::shortened(t));
    g.reasons.extend(short);
    gates.push(g);

    gates.push(from_findings(
        "annular_ring",
        "Drill sizes, slot dimensions, annular rings and hole spacing",
        &drc,
        rules_of("annular_ring"),
        true,
    ));

    gates.push(from_findings(
        "board_outline",
        "Closed, simple board outline",
        &drc,
        rules_of("board_outline"),
        true,
    ));

    let mut g = from_findings(
        "stackup",
        "Valid layer stackup, layer assignments and via spans",
        &drc,
        rules_of("stackup"),
        true,
    );
    let st_errors = p.pcb.board.stackup.validate();
    if !st_errors.is_empty() {
        g.state = GateState::Fail;
        g.reasons
            .extend(st_errors.iter().map(|e| format!("stackup: {e}")));
    }
    g.evidence.push(Evidence {
        source: "STACKUP".into(),
        rule_ids: vec!["Stackup::validate".into()],
        finding_ids: vec![],
        detail: format!("{} validation error(s)", st_errors.len()),
    });
    gates.push(g);

    gates.push(from_findings(
        "copper_continuity",
        "Copper zones: no isolated islands, thermal-relief spokes connect",
        &drc,
        rules_of("copper_continuity"),
        true,
    ));

    gates.push(fabricator_gate(&at_defaults, fab));

    // Electrical constraints: current capacity where declared; power nets without a declared
    // current or voltage are unknown, never passed.
    let mut g = from_findings(
        "electrical_constraints",
        "Declared electrical constraints met (track and relief current capacity, DC voltage drop)",
        &drc,
        rules_of("electrical_constraints"),
        true,
    );
    // A declared allowed drop the copper model could not evaluate is never passed.
    if drc.state_of("DRC-028") == CheckState::Unknown {
        let why = drc.rule_results.iter().find(|r| r.rule_id == "DRC-028");
        let why = why.map_or(String::new(), |r| r.reason.clone());
        unknown_unless_failed(&mut g, format!("DRC-028 is UNKNOWN: {why}"));
    }
    let c = &p.constraints;
    let pn = power_nets(p);
    let no_current: Vec<&str> = pn
        .iter()
        .filter(|n| !c.net_currents_a.contains_key(*n))
        .map(String::as_str)
        .collect();
    let no_voltage: Vec<&str> = pn
        .iter()
        .filter(|n| power::net_voltage(c, n).is_none())
        .map(String::as_str)
        .collect();
    if !no_current.is_empty() {
        unknown_unless_failed(
            &mut g,
            format!(
                "power nets without a declared current: {}",
                no_current.join(", ")
            ),
        );
    }
    if !no_voltage.is_empty() {
        unknown_unless_failed(
            &mut g,
            format!(
                "power nets without a declared voltage: {}",
                no_voltage.join(", ")
            ),
        );
    }
    let analysis = power::analyse(p);
    if !analysis.unrouted_declared_currents.is_empty() {
        let nets: Vec<&str> = analysis
            .unrouted_declared_currents
            .keys()
            .map(String::as_str)
            .collect();
        unknown_unless_failed(
            &mut g,
            format!("declared currents with no copper yet: {}", nets.join(", ")),
        );
    }
    g.evidence.push(Evidence {
        source: "NETLIST".into(),
        rule_ids: vec!["power nets: power-port label or power-in/out pin".into()],
        finding_ids: vec![],
        detail: format!("{} power net(s): {}", pn.len(), pn.join(", ")),
    });
    gates.push(g);

    // Part stress (ERC-011, ERC-022..024): an exceeded rating fails; a part that could not be
    // evaluated (no rating, an undeclared net, only an upper bound) leaves the gate UNKNOWN.
    gates.push(rules_gate(
        "part_ratings",
        "Part voltage, current and power ratings hold under the declared net conditions",
        &erc::run(&at_defaults),
    ));

    // Mechanical fit (MECH-001..005): height limits, body collisions, 3D data, the declared
    // enclosure mounting holes and bodies within the board outline; UNKNOWN when a limit, the
    // enclosure, the outline or body data is missing.
    gates.push(rules_gate(
        "mechanical_fit",
        "Part heights, body collisions and enclosure mounting holes within the declared limits",
        &mech::run(&at_defaults),
    ));

    // Return-path continuity: advisory (a signal-integrity concern, not a fabrication fault),
    // reported with the same fail-closed states.
    let rp = &analysis.return_path;
    let mut g = Gate {
        id: "return_path_continuity".into(),
        title:
            "Signal tracks have continuous adjacent reference copper; ground planes are not split"
                .into(),
        state: GateState::Pass,
        required: false,
        reasons: vec![],
        evidence: vec![Evidence {
            source: "POWER".into(),
            rule_ids: vec!["eak_engineering::power::return_path".into()],
            finding_ids: vec![],
            detail: format!(
                "reference nets {:?}; reported gaps ≥ {} mm",
                rp.reference_nets, rp.min_gap_mm
            ),
        }],
    };
    for s in &rp.plane_splits {
        g.state = GateState::Fail;
        g.reasons.push(format!(
            "zone {} ({} on {}) is split into {} islands",
            s.zone_id,
            s.net,
            s.layer.name(),
            s.islands
        ));
    }
    for gap in &rp.gaps {
        g.state = GateState::Fail;
        g.reasons.push(format!(
            "track {} ({}) crosses a {:.2} mm gap in {} on {}",
            gap.track_id,
            gap.net,
            gap.gap_length_mm,
            gap.reference_net,
            gap.reference_layer.name()
        ));
    }
    if let power::Status::Unknown(why) = &rp.status {
        unknown_unless_failed(&mut g, why.clone());
    }
    g.reasons
        .extend(rp.limitations.iter().map(|l| format!("limitation: {l}")));
    gates.push(g);
    apply_rule_config(p, &mut gates);

    let blocking: Vec<String> = gates
        .iter()
        .filter(|g| g.required && g.state != GateState::Pass)
        .map(|g| {
            format!(
                "{} is {:?}: {}",
                g.id,
                g.state,
                g.reasons.first().cloned().unwrap_or_default()
            )
        })
        .collect();
    GateReport {
        project_id: p.id.clone(),
        revision: p.revision,
        input_sha256: project_hash(p),
        tool: format!("eak-validation {} gates", env!("CARGO_PKG_VERSION")),
        fab_profile: fab.map(|f| f.id.clone()),
        required_passed: blocking.is_empty(),
        blocking,
        gates,
        statement: "Gates are necessary, not sufficient: all required gates passing means the implemented checks found no violation in this revision. It is not a manufacturing-ready claim; independent engineering review and fabricator DFM remain required.".into(),
    }
}

#[cfg(test)]
mod tests {
    // Written during the testing freeze; never compiled or run.
    use super::*;

    fn state(r: &GateReport, id: &str) -> GateState {
        r.gates.iter().find(|g| g.id == id).unwrap().state
    }

    #[test]
    fn empty_project_never_passes() {
        let p = Project::new("empty");
        let r = evaluate(&p, None);
        assert!(!r.required_passed);
        assert_eq!(state(&r, "no_shorts"), GateState::Unknown);
        assert_eq!(state(&r, "required_pads_connected"), GateState::Unknown);
        assert_eq!(state(&r, "fabricator_capability"), GateState::Unknown);
        assert_eq!(state(&r, "board_outline"), GateState::Fail);
        assert_eq!(state(&r, "return_path_continuity"), GateState::Unknown);
        assert!(r.is_current_for(&p));
    }

    #[test]
    fn report_goes_stale_on_new_revision() {
        let mut p = Project::new("x");
        let r = evaluate(&p, None);
        p.revision += 1;
        assert!(!r.is_current_for(&p));
    }

    #[test]
    fn unverified_fab_profile_is_never_pass() {
        let p = Project::new("x");
        let fab = dfm::fabricator_standard();
        let r = evaluate(&p, Some(&fab));
        if !fab.verified {
            assert_ne!(state(&r, "fabricator_capability"), GateState::Pass);
        }
    }

    /// 20 × 20 mm board with one THT pad of J1 on the signal net SIG (no schematic, so SIG is
    /// not a power net and the electrical_constraints gate does not see it).
    fn signal_pad_board() -> Project {
        use eak_core::{FootprintInstance, Point, Rotation, Side};
        let mut p = Project::new("sig");
        let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
        def.footprint.pads.truncate(1);
        def.footprint.pads[0].position = Point::default();
        p.library.insert(def.id.clone(), def.clone());
        p.pcb.board.outline = vec![
            Point::mm(0.0, 0.0),
            Point::mm(20.0, 0.0),
            Point::mm(20.0, 20.0),
            Point::mm(0.0, 20.0),
        ];
        p.pcb.footprints.insert(
            "fp".into(),
            FootprintInstance {
                id: "fp".into(),
                symbol_id: "sym".into(),
                component_id: def.id.clone(),
                refdes: "J1".into(),
                position: Point::mm(10.0, 10.0),
                rotation: Rotation::R0,
                side: Side::Top,
                pad_nets: [("1".to_string(), "SIG".to_string())].into(),
                locked: false,
            },
        );
        p
    }

    /// F1 / S1 regression (ADR-0048): DRC-002 degraded to UNKNOWN by a signal net with no
    /// declared voltage makes the clearances gate UNKNOWN, never PASS.
    #[test]
    fn undeclared_voltage_on_a_signal_net_leaves_clearances_unknown() {
        let mut p = signal_pad_board();
        let r = evaluate(&p, None);
        assert_eq!(state(&r, "clearances"), GateState::Unknown);
        let g = r.gates.iter().find(|g| g.id == "clearances").unwrap();
        assert!(
            g.reasons
                .iter()
                .any(|x| x.starts_with("DRC-002 is UNKNOWN") && x.contains("SIG")),
            "{:?}",
            g.reasons
        );
        assert!(!r.required_passed);
        p.constraints.net_voltages_v.insert("SIG".into(), 3.3);
        let r = evaluate(&p, None);
        assert_ne!(state(&r, "clearances"), GateState::Unknown);
    }
}
