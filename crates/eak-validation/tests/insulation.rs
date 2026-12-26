//! DRC-029, DRC-002 and ERC-012 on voltage and isolation (ADR-0110). The boards are modelled on
//! designs that were built with EAK and audited on 2026-12-26: mains relay contacts 0.2 mm from
//! logic ground passed every check, a 48 V converter could not pass at all, and joining both sides
//! of a PoE isolation barrier improved the ERC result.

use eak_core::geom::{segment_segment_distance, to_mm};
use eak_core::*;
use eak_engineering::board::BoardGeometry;
use eak_engineering::{copper, isolation, stitch};
use eak_runtime::{fixtures, Actor, Command as C, CommandRequest, CommandResponse, Engine};
use eak_validation::{drc, erc, gates, CheckState, Finding, GateState, Report, Severity};

const TOP: CopperLayer = CopperLayer::Top;

fn track(p: &mut Project, id: &str, net: &str, layer: CopperLayer, y: f64) {
    let t = Track {
        id: id.into(),
        layer,
        width: 1_000_000,
        a: Point::mm(10.0, y),
        b: Point::mm(50.0, y),
        net: net.into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert(id.into(), t);
}

fn board() -> Project {
    let mut p = Project::new("insulation");
    p.pcb.board.outline = vec![
        Point::mm(0.0, 0.0),
        Point::mm(60.0, 0.0),
        Point::mm(60.0, 40.0),
        Point::mm(0.0, 40.0),
    ];
    p.pcb.board.stackup = Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", 4.5);
    p.constraints.insulation = Some(Insulation {
        standard: InsulationStandard::Iec60664_1,
        pollution_degree: 2,
        material_group: "IIIa".into(),
        altitude_m: 2000.0,
        coated: false,
    });
    p
}

/// A 250 V AC contact net and logic ground, `gap` mm apart on `layer`.
fn mains(gap: f64, layer: CopperLayer, insulation: InsulationKind) -> Project {
    let mut p = board();
    let c = &mut p.constraints;
    for (net, v) in [("L_OUT", 354.0), ("GND", 0.0)] {
        c.net_voltages_v.insert(net.into(), v);
    }
    for (name, net, working_v_rms, ovc) in [("LOGIC", "GND", 5.0, 1), ("MAINS", "L_OUT", 250.0, 2)]
    {
        c.isolation_domains.push(IsolationDomain {
            name: name.into(),
            nets: vec![net.into()],
            working_v_rms,
            ovc,
            ground: None,
        });
    }
    c.isolation_barriers.push(IsolationBarrier {
        a: "LOGIC".into(),
        b: "MAINS".into(),
        insulation,
        test_v_rms: None,
    });
    track(&mut p, "t_mains", "L_OUT", layer, 10.0);
    track(&mut p, "t_logic", "GND", layer, 11.0 + gap);
    p
}

fn hits<'a>(r: &'a Report, rule: &str) -> Vec<&'a Finding> {
    let of_rule = r.findings.iter().filter(|f| f.rule_id == rule);
    of_rule.collect()
}

fn errors<'a>(r: &'a Report, rule: &str) -> Vec<&'a Finding> {
    let mut all = hits(r, rule);
    all.retain(|f| f.severity == Severity::Error);
    all
}

fn reason(r: &Report, rule: &str) -> String {
    let row = r.rule_results.iter().find(|x| x.rule_id == rule);
    row.unwrap().reason.clone()
}

fn figures(f: &Finding) -> (f64, f64) {
    let (have, need) = (f.measured.as_ref(), f.required.as_ref());
    (have.unwrap().value, need.unwrap().value)
}

/// Regression: this board was released.
#[test]
fn mains_beside_logic_ground_fails_on_every_layer_and_names_both_objects() {
    for layer in [TOP, CopperLayer::Inner(1), CopperLayer::Bottom] {
        let p = mains(0.2, layer, InsulationKind::Basic);
        let r = drc::run(&p);
        let found = errors(&r, "DRC-029");
        assert_eq!(found.len(), 1, "{found:?}");
        let f = found[0];
        let mut objects = f.objects.clone();
        objects.sort();
        assert_eq!(objects, ["t_logic", "t_mains"]);
        assert!(f.location.is_some());
        let (have, need) = figures(f);
        assert!((have - 0.2).abs() < 1e-6 && need == 2.5, "{have} {need}");
        for word in ["L_OUT", "GND", "basic", "250 V rms", &layer.name()] {
            assert!(f.message.contains(word), "{word}: {}", f.message);
        }
        assert_eq!(errors(&r, "DRC-002").len(), 1);
        let g = gates::evaluate(&p, None);
        let gate = g.gates.iter().find(|x| x.id == "clearances").unwrap();
        assert_eq!(gate.state, GateState::Fail);
    }
}

/// Regression: the honest board could not pass, because the rule compared a global minimum.
#[test]
fn an_honest_mains_board_passes_as_basic_and_fails_as_reinforced_with_the_measured_gap() {
    let r = drc::run(&mains(4.1, TOP, InsulationKind::Basic));
    let state = r.state_of("DRC-029");
    assert_eq!(state, CheckState::Pass, "{}", reason(&r, "DRC-029"));
    assert_eq!(r.state_of("DRC-002"), CheckState::Pass);

    let r = drc::run(&mains(4.1, TOP, InsulationKind::Reinforced));
    let found = errors(&r, "DRC-029");
    assert_eq!(found.len(), 1);
    let (have, need) = figures(found[0]);
    assert!((have - 4.1).abs() < 1e-6 && need == 5.0, "{have} {need}");
}

#[test]
fn an_undeclared_barrier_or_environment_is_said_and_never_a_silent_pass() {
    let mut p = mains(4.1, TOP, InsulationKind::Basic);
    p.constraints.isolation_barriers.clear();
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-029"), CheckState::Warning);
    assert!(hits(&r, "DRC-029")[0].message.contains("LOGIC / MAINS"));

    let mut p = mains(4.1, TOP, InsulationKind::Basic);
    p.constraints.insulation = None;
    assert_eq!(drc::run(&p).state_of("DRC-029"), CheckState::Unknown);

    // Pollution degree 3 is outside the creepage table.
    let mut p = mains(9.0, TOP, InsulationKind::Basic);
    p.constraints.insulation.as_mut().unwrap().pollution_degree = 3;
    assert_eq!(drc::run(&p).state_of("DRC-029"), CheckState::Unknown);

    // A net in no domain.
    let mut p = mains(4.1, TOP, InsulationKind::Basic);
    track(&mut p, "t_loose", "LOOSE", TOP, 30.0);
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-029"), CheckState::Unknown);
    assert!(reason(&r, "DRC-029").contains("LOOSE"));
}

/// Regression: a ground pour came to 0.2 mm from the mains net, and solid ground was poured under
/// the primary side of a PoE supply on every layer.
#[test]
fn pours_and_stitching_vias_keep_the_barrier_distance_on_every_layer() {
    let mut p = mains(8.0, TOP, InsulationKind::Reinforced);
    for (k, layer) in p.pcb.board.stackup.layer_ids().into_iter().enumerate() {
        let id = format!("z{k}");
        let zone = Zone {
            id: id.clone(),
            layer,
            net: "GND".into(),
            outline: p.pcb.board.outline.clone(),
            clearance: 200_000,
        };
        p.pcb.zones.insert(id, zone);
        track(&mut p, &format!("m{k}"), "L_OUT", layer, 10.0);
    }
    p.pcb.tracks.remove("t_mains");
    let r = drc::run(&p);
    assert!(
        errors(&r, "DRC-029").is_empty(),
        "{:?}",
        errors(&r, "DRC-029")
    );
    let copper = copper::items(&p);
    for zone in p.pcb.zones.keys() {
        let fill = copper::fill_zone_raw(&p, zone, &copper).unwrap();
        assert!(fill.filled_area_mm2() > 100.0, "{zone} still has copper");
        for (i, _) in fill.cells.iter().enumerate().filter(|x| *x.1 != 0) {
            let q = fill.cell_center(i % fill.cols, i / fill.cols);
            let (a, b) = (Point::mm(10.0, 10.0), Point::mm(50.0, 10.0));
            let gap = segment_segment_distance(q, q, a, b) / 1e6 - 0.5;
            assert!(gap >= 5.0, "{zone}: {gap} mm");
        }
    }
    let plan = stitch::plan(&p, Some("GND"));
    for v in &plan.vias {
        let (a, b) = (Point::mm(10.0, 10.0), Point::mm(50.0, 10.0));
        let q = v.position;
        let gap = segment_segment_distance(q, q, a, b) / 1e6 - 0.5 - to_mm(v.diameter) / 2.0;
        assert!(
            gap >= 5.0 - 1e-6,
            "stitching via {gap} mm from the mains net"
        );
    }
}

/// Regression: a 48 V converter with a 68 V surge rating needed 0.8 mm between all its nets.
#[test]
fn a_48_v_converter_is_judged_by_net_pair_and_by_its_coating() {
    let build = |gap: f64, coated: bool| {
        let mut p = board();
        let ins = p.constraints.insulation.as_mut().unwrap();
        ins.standard = InsulationStandard::Ipc2221b;
        ins.coated = coated;
        for (net, v) in [("VIN", 68.0), ("BOOT", 66.0), ("GND", 0.0), ("FB", 1.0)] {
            p.constraints.net_voltages_v.insert(net.into(), v);
        }
        track(&mut p, "vin", "VIN", TOP, 10.0);
        // Fine-pitch copper of nets with little voltage between them.
        track(&mut p, "boot", "BOOT", TOP, 8.8);
        track(&mut p, "gnd", "GND", TOP, 11.0 + gap);
        track(&mut p, "fb", "FB", TOP, 12.2 + gap);
        p
    };
    let r = drc::run(&build(0.65, false));
    assert_eq!(r.state_of("DRC-029"), CheckState::Pass, "{:?}", r.findings);
    assert!(errors(&r, "DRC-002").is_empty());

    let r = drc::run(&build(0.4, false));
    let found = errors(&r, "DRC-029");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].objects.len(), 2);
    assert_eq!(figures(found[0]).1, 0.6);
    let fix = found[0].suggested_fix.as_deref().unwrap();
    assert!(
        !fix.contains("Raise") && fix.contains("minimum clearance as it is"),
        "{fix}"
    );

    // The coating chooses another column of the table.
    let r = drc::run(&build(0.4, true));
    assert_eq!(r.state_of("DRC-029"), CheckState::Pass, "{:?}", r.findings);
}

/// Two pads of one ordinary part are judged by the termination columns of Table 6-1.
#[test]
fn pads_of_one_part_use_the_termination_columns() {
    let mut p = board();
    p.constraints.insulation.as_mut().unwrap().standard = InsulationStandard::Ipc2221b;
    let mut def = builtin::get("R_0603").unwrap();
    let pads = &mut def.footprint.pads;
    pads[0].position = Point::mm(0.0, 0.0);
    pads[1].position = Point::new(pads[0].size_x + 250_000, 0);
    p.library.insert(def.id.clone(), def.clone());
    let nets = [("1", "VIN"), ("2", "GND")];
    p.pcb.footprints.insert(
        "u1".into(),
        FootprintInstance {
            id: "u1".into(),
            symbol_id: "s1".into(),
            component_id: def.id.clone(),
            refdes: "U1".into(),
            position: Point::mm(30.0, 20.0),
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: nets.map(|(a, b)| (a.to_string(), b.to_string())).into(),
            locked: false,
        },
    );
    p.constraints.net_voltages_v.insert("VIN".into(), 68.0);
    p.constraints.net_voltages_v.insert("GND".into(), 0.0);
    let r = drc::run(&p);
    let found = errors(&r, "DRC-029");
    assert_eq!(found.len(), 1, "{:?}", r.findings);
    let (have, need) = figures(found[0]);
    assert!((have - 0.25).abs() < 1e-6 && need == 0.5, "{have} {need}");
    assert!(found[0].message.contains("A6"), "{}", found[0].message);
    p.constraints.insulation.as_mut().unwrap().coated = true;
    assert!(errors(&drc::run(&p), "DRC-029").is_empty());
}

fn run(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

fn accept(e: &mut Engine, command: C) -> CommandResponse {
    let name = command.name();
    let r = run(e, command);
    assert!(r.accepted, "{name}: {:?}", r.error);
    r
}

/// Places `def` with a label on each pin that has a net.
fn place(e: &mut Engine, def: &ComponentDef, x: f64, nets: &[&str]) -> Id {
    if !e.project().library.contains_key(&def.id) {
        let definition = Box::new(def.clone());
        accept(e, C::UpsertComponentDefinition { definition });
    }
    let r = accept(
        e,
        C::PlaceSymbol {
            sheet_id: None,
            component_id: def.id.clone(),
            position: Point::mm(x, 60.0),
            rotation: Rotation::R0,
            refdes: None,
            value: None,
            mirror: false,
            no_connects: vec![],
        },
    );
    let id = r.created[0].clone();
    for (pin, net) in def.symbol.pins.iter().zip(nets).filter(|x| !x.1.is_empty()) {
        accept(
            e,
            C::LabelPin {
                symbol_id: id.clone(),
                pin: pin.number.clone(),
                name: net.to_string(),
                kind: LabelKind::Power,
                scope: Default::default(),
                power_style: None,
            },
        );
    }
    id
}

/// A 4-pin library part with these pin names.
fn part(id: &str, category: &str, prefix: &str, pins: [&str; 4]) -> ComponentDef {
    let mut def = builtin::get("CONN_1x04_P2.54").unwrap();
    def.id = id.into();
    def.name = id.into();
    def.category = category.into();
    def.refdes_prefix = prefix.into();
    def.ratings.clear();
    for (pin, name) in def.symbol.pins.iter_mut().zip(pins) {
        pin.name = name.into();
        pin.electrical_type = PinType::Passive;
    }
    def
}

fn opto() -> ComponentDef {
    part("OPTO", "Optocoupler", "U", ["A", "K", "C", "E"])
}

/// Regression: renaming the primary ground to GND made the ERC result better.
#[test]
fn one_net_on_both_sides_of_an_isolating_part_is_an_error() {
    let check = |def: &ComponentDef, nets: [&str; 4]| {
        let mut e = Engine::in_memory(Project::new("iso"));
        place(&mut e, def, 50.0, &nets);
        let r = erc::run(e.project());
        let mut f = hits(&r, "ERC-012");
        f.retain(|f| f.message.contains("both sides"));
        f.len()
    };
    let flyback = part(
        "T13",
        "Transformer",
        "T",
        ["PRI_VIN", "PRI_SW", "SEC+", "SEC-"],
    );
    let relay = part("G5LE", "Relay", "K", ["COIL+", "COIL-", "COM", "NO"]);
    let mut y = builtin::get("C_0805").unwrap();
    (y.id, y.name) = ("CY".into(), "Safety capacitor Y1 2.2 nF".into());
    assert_eq!(check(&opto(), ["FB", "GND", "OUT", "GND"]), 1);
    assert_eq!(check(&opto(), ["FB", "RTN", "OUT", "GND"]), 0);
    assert_eq!(check(&flyback, ["VDD48", "GND", "5V", "GND"]), 1);
    assert_eq!(check(&relay, ["24V", "DRV", "24V", "OUT"]), 1);
    assert_eq!(check(&y, ["GND", "GND", "", ""]), 1);
    assert_eq!(check(&y, ["RTN", "GND", "", ""]), 0);
}

/// Regression: the fix text told the agent to rename the primary ground, which joins both sides.
#[test]
fn a_ground_pin_on_a_domain_ground_is_right_and_the_fix_never_suggests_merging() {
    let mut e = Engine::in_memory(Project::new("poe"));
    let pd = part("PD", "Power", "U", ["VDD", "VSS", "CTL", "DRV"]);
    place(&mut e, &pd, 50.0, &["VDD48", "VSS48", "CTL", "DRV"]);
    let r = erc::run(e.project());
    let found = hits(&r, "ERC-012");
    assert_eq!(found.len(), 1, "{found:?}");
    let fix = found[0].suggested_fix.as_deref().unwrap();
    assert!(!fix.contains("or rename the net"), "{fix}");
    assert!(
        fix.contains("SetIsolationDomain") && fix.contains("Never"),
        "{fix}"
    );
    let domain = IsolationDomain {
        name: "POE".into(),
        nets: vec!["VSS48".into()],
        working_v_rms: 57.0,
        ovc: 1,
        ground: Some("VSS48".into()),
    };
    accept(&mut e, C::SetIsolationDomain { domain });
    assert!(hits(&erc::run(e.project()), "ERC-012").is_empty());
}

#[test]
fn domains_spread_through_ordinary_parts_and_stop_at_the_barrier() {
    let mut e = Engine::in_memory(Project::new("spread"));
    let r = builtin::get("R_0603").unwrap();
    place(&mut e, &r, 40.0, &["L", "SENSE"]);
    place(&mut e, &opto(), 80.0, &["SENSE", "N", "ZC", "GND"]);
    place(&mut e, &r, 120.0, &["ZC", "3V3"]);
    // Barrier parts and no domains: DRC-029 cannot say anything.
    let report = drc::run(e.project());
    assert_eq!(report.state_of("DRC-029"), CheckState::Unknown);
    assert!(reason(&report, "DRC-029").contains("SetIsolationDomain"));

    for (name, net, working_v_rms) in [("LOGIC", "GND", 5.0), ("MAINS", "L", 230.0)] {
        let domain = IsolationDomain {
            name: name.into(),
            nets: vec![net.into()],
            working_v_rms,
            ovc: 2,
            ground: None,
        };
        accept(&mut e, C::SetIsolationDomain { domain });
    }
    let c = isolation::circuit(e.project());
    let of = |net: &str| c.domain_of.get(net).map(String::as_str);
    assert_eq!(of("SENSE"), Some("MAINS"));
    assert_eq!(
        of("ZC"),
        None,
        "nothing joins the collector to GND but the optocoupler"
    );
    assert!(c.bridges.is_empty());
    place(&mut e, &r, 160.0, &["SENSE", "GND"]);
    assert_eq!(isolation::circuit(e.project()).bridges.len(), 1);
}

#[test]
fn the_isolation_commands_are_checked_undoable_and_follow_a_rename() {
    let mut e = Engine::in_memory(Project::new("commands"));
    let domain = |name: &str, nets: &[&str]| C::SetIsolationDomain {
        domain: IsolationDomain {
            name: name.into(),
            nets: nets.iter().map(|n| n.to_string()).collect(),
            working_v_rms: 250.0,
            ovc: 2,
            ground: None,
        },
    };
    let barrier = |insulation| C::SetIsolationBarrier {
        a: "MAINS".into(),
        b: "LOGIC".into(),
        insulation,
        test_v_rms: None,
    };
    assert!(!run(&mut e, domain("MAINS", &[])).accepted);
    accept(&mut e, domain("MAINS", &["N", "L", "L"]));
    assert_eq!(
        e.project().constraints.isolation_domains[0].nets,
        ["L", "N"]
    );
    assert!(!run(&mut e, barrier(Some(InsulationKind::Basic))).accepted);
    assert!(
        !run(&mut e, domain("LOGIC", &["GND", "N"])).accepted,
        "N is taken"
    );
    accept(&mut e, domain("LOGIC", &["GND"]));
    accept(&mut e, barrier(Some(InsulationKind::Reinforced)));
    let b = e.project().constraints.isolation_barrier("MAINS", "LOGIC");
    assert_eq!(b.unwrap().insulation, InsulationKind::Reinforced);
    accept(&mut e, barrier(None));
    assert!(e.project().constraints.isolation_barriers.is_empty());
    accept(&mut e, barrier(Some(InsulationKind::Basic)));
    accept(&mut e, domain("MAINS", &[]));
    let c = &e.project().constraints;
    assert!(c.isolation_domains.len() == 1 && c.isolation_barriers.is_empty());
}

/// Logic nets take the supply of the parts on them, so they need no declaration of their own; the
/// report says where the voltage comes from.
#[test]
fn undeclared_logic_nets_take_the_supply_of_their_parts() {
    let mut e = Engine::in_memory(Project::new("logic"));
    fixtures::build_schematic(&mut e).unwrap();
    fixtures::build_pcb(&mut e).unwrap();
    let r = drc::run(e.project());
    assert_ne!(r.state_of("DRC-002"), CheckState::Unknown);
    let said = r.limitations.iter().find(|l| l.contains("0 to 3.3 V"));
    assert!(
        said.is_some_and(|l| l.contains("RESET")),
        "{:?}",
        r.limitations
    );
    // Without the supply voltage nothing is known about them.
    let mut p = e.project().clone();
    p.constraints.net_voltages_v.remove("+3V3");
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-002"), CheckState::Unknown);
    assert!(reason(&r, "DRC-002").contains("RESET"));
}

#[test]
fn a_mains_rated_connector_with_an_undeclared_net_is_unknown_and_names_the_command() {
    let mut e = Engine::in_memory(Project::new("terminal"));
    let mut def = part("TERM", "Connector", "J", ["P1", "P2", "P3", "P4"]);
    def.ratings.push(Rating {
        name: "voltage".into(),
        value: 320.0,
        unit: "V".into(),
        source: "test".into(),
        verified: false,
    });
    place(&mut e, &def, 50.0, &["OUT1", "OUT1", "GND", "GND"]);
    accept(&mut e, C::SyncSchematicToPcb);
    let mut p = e.project().clone();
    p.constraints.net_voltages_v.insert("GND".into(), 0.0);
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-029"), CheckState::Unknown);
    let why = reason(&r, "DRC-029");
    assert!(
        why.contains("OUT1") && why.contains("SetNetVoltage"),
        "{why}"
    );
    p.constraints.net_voltages_v.insert("OUT1".into(), 24.0);
    assert_ne!(drc::run(&p).state_of("DRC-029"), CheckState::Unknown);
}

/// Regression: pours came to 0.41 mm from the frame, against the project's own 1.5 mm pair rule, and
/// DRC-002 said nothing.
#[test]
fn a_fill_keeps_the_pair_rule_to_other_copper_and_drc_002_measures_it() {
    let mut p = board();
    track(&mut p, "frame", "FRAME", TOP, 10.0);
    track(&mut p, "own", "RTN", TOP, 25.0);
    let zone = Zone {
        id: "z".into(),
        layer: TOP,
        net: "RTN".into(),
        outline: p.pcb.board.outline.clone(),
        clearance: 400_000,
    };
    p.pcb.zones.insert("z".into(), zone);
    let before = BoardGeometry::build(&p);
    p.constraints.net_pair_rules.push(NetPairRule {
        net_a: "FRAME".into(),
        net_b: "RTN".into(),
        clearance: 1_500_000,
    });
    assert!(errors(&drc::run(&p), "DRC-002").is_empty());
    // The copper as it was filled without the rule.
    let r = drc::run_with(&p, &before);
    let found = errors(&r, "DRC-002");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].message.contains("net pair rule"),
        "{}",
        found[0].message
    );
    let (have, need) = figures(found[0]);
    assert!((0.4..0.7).contains(&have) && need == 1.5, "{have} {need}");
    // A clearance-matrix cell counts the same way.
    p.constraints.net_pair_rules.clear();
    p.constraints.clearance_matrix.push(ClearanceCell {
        a: ObjectClass::Track,
        b: ObjectClass::Zone,
        clearance: 2_000_000,
    });
    assert!(errors(&drc::run(&p), "DRC-002").is_empty());
    let r = drc::run_with(&p, &before);
    assert!(errors(&r, "DRC-002")[0]
        .message
        .contains("clearance matrix"));
}

#[test]
fn parts_across_a_tested_barrier_need_a_rating_or_a_safety_class() {
    let check = |rating: Option<f64>, plain_capacitor: bool| {
        let mut e = Engine::in_memory(Project::new("tested"));
        let mut def = opto();
        def.ratings.extend(rating.map(|value| Rating {
            name: "isolation_voltage".into(),
            value,
            unit: "V".into(),
            source: "test".into(),
            verified: false,
        }));
        place(&mut e, &def, 50.0, &["FB", "RTN", "OUT", "GND"]);
        if plain_capacitor {
            let c = builtin::get("C_0805").unwrap();
            place(&mut e, &c, 90.0, &["RTN", "GND"]);
        }
        for (name, net, working_v_rms) in [("SEC", "GND", 5.0), ("PRI", "RTN", 57.0)] {
            let domain = IsolationDomain {
                name: name.into(),
                nets: vec![net.into()],
                working_v_rms,
                ovc: 1,
                ground: Some(net.into()),
            };
            accept(&mut e, C::SetIsolationDomain { domain });
        }
        let barrier = C::SetIsolationBarrier {
            a: "PRI".into(),
            b: "SEC".into(),
            insulation: Some(InsulationKind::Basic),
            test_v_rms: Some(1500.0),
        };
        accept(&mut e, barrier);
        drc::run(e.project())
    };
    assert!(reason(&check(None, false), "DRC-029").contains("isolation_voltage"));
    let low = check(Some(1000.0), false);
    assert!(errors(&low, "DRC-029")[0]
        .message
        .contains("rated for 1000 V"));
    let good = check(Some(5000.0), false);
    assert!(errors(&good, "DRC-029").is_empty(), "{:?}", good.findings);
    assert!(!reason(&good, "DRC-029").contains("isolation_voltage"));
    assert_eq!(errors(&check(Some(5000.0), true), "DRC-029").len(), 1);
}

/// Names of two isolation domains on one net are a short; two grounds of one circuit are not.
#[test]
fn joining_two_domains_by_name_is_an_error() {
    let mut e = Engine::in_memory(Project::new("joined"));
    let r = builtin::get("R_0603").unwrap();
    place(&mut e, &r, 40.0, &["RTN", "GND"]);
    let mut p = e.project().clone();
    let labels = &mut p.schematic.labels;
    let mut second = labels.values().find(|l| l.name == "GND").unwrap().clone();
    (second.id, second.name) = ("second".into(), "AGND".into());
    labels.insert(second.id.clone(), second);
    let r = erc::run(&p);
    let found = hits(&r, "ERC-005");
    assert_eq!((found.len(), found[0].severity), (1, Severity::Warning));
    for (name, net) in [("ANALOG", "AGND"), ("LOGIC", "GND")] {
        p.constraints.isolation_domains.push(IsolationDomain {
            name: name.into(),
            nets: vec![net.into()],
            working_v_rms: 57.0,
            ovc: 1,
            ground: None,
        });
    }
    let r = erc::run(&p);
    let found = errors(&r, "ERC-005");
    assert_eq!(found.len(), 1);
    let said = &found[0].message;
    assert!(
        said.contains("isolation domains ANALOG and LOGIC"),
        "{said}"
    );
}
