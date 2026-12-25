//! M9.5: representative reference designs routed through EAK end to end, one per class:
//! embedded (the ATtiny85 sample board), power (an LMR33630 12 V to 5 V buck) and RF /
//! mixed-signal (an ESP32-C3 module with an SHT40 sensor and an antenna keep-out).
//!
//! Each design is built only through typed engine commands (schematic, sync, placement,
//! AutoRoute, pour), then checked (ERC, DRC, MECH, DFM), gated and compiled into a package that
//! is read back. What is asserted is the honesty of the result, not that a design is good:
//! - every rule names its source, and every rule that is not PASS says why (a reason, or
//!   findings of that rule);
//! - no check passes with a failing or unknown rule, and `required_passed` means every
//!   required gate passed;
//! - the package verifies against its own manifest and this exact revision, and stays DRAFT
//!   with its blocking reasons named;
//! - inputs this suite deliberately leaves undeclared come back UNKNOWN naming them.
//!
//! Net voltages and currents below are the requirements of these example designs, chosen for
//! the test; component data comes from the built-in library as it is. Written without running
//! (no local builds): CI decides.

use eak_core::geom::mm;
use eak_core::{CopperLayer, Id, LabelKind, Point, Project, RegionObject, Rotation, Side};
use eak_manufacturing::{compile, verify_package, verify_package_for, Manifest, PackageStatus};
use eak_runtime::command::Command as C;
use eak_runtime::engine::*;
use eak_runtime::fixtures;
use eak_validation::{dfm, drc, erc, gates, mech, CheckState, GateReport, GateState, Report};

fn try_run(e: &mut Engine, cmd: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command: cmd,
        approval: None,
    })
}

fn run(e: &mut Engine, cmd: C) -> CommandResponse {
    let name = cmd.name();
    let r = try_run(e, cmd);
    assert!(r.accepted, "{name}: {:?}", r.error);
    r
}

fn place(e: &mut Engine, comp: &str, value: Option<&str>) -> Id {
    // Rows of 13 parts stay on the A4 sheet.
    let n = e.project().schematic.symbols.len();
    let (column, row) = ((n % 13) as f64, (n / 13) as f64);
    let at = Point::mm(20.0 * (column + 1.0), 50.0 + 60.0 * row);
    run(
        e,
        C::PlaceSymbol {
            sheet_id: None,
            component_id: comp.into(),
            position: at,
            rotation: Rotation::R0,
            refdes: None,
            value: value.map(String::from),
            mirror: false,
            no_connects: vec![],
        },
    )
    .created[0]
        .clone()
}

/// Labels each (symbol, pin) with its net; supply and ground nets get power labels.
fn wire(e: &mut Engine, pins: &[(&Id, &str, &str)]) {
    for (sym, pin, net) in pins {
        let power = matches!(*net, "GND" | "VIN" | "+5V" | "+3V3");
        run(
            e,
            C::LabelPin {
                symbol_id: (*sym).clone(),
                pin: (*pin).into(),
                name: (*net).into(),
                kind: if power {
                    LabelKind::Power
                } else {
                    LabelKind::Net
                },
                scope: Default::default(),
                power_style: None,
            },
        );
    }
}

fn no_connect(e: &mut Engine, sym: &Id, pin: &str) {
    run(
        e,
        C::SetNoConnect {
            symbol_id: sym.clone(),
            pin: pin.into(),
        },
    );
}

fn outline(e: &mut Engine, w: f64, h: f64) {
    run(
        e,
        C::SetBoardOutline {
            points: vec![
                Point::mm(0.0, 0.0),
                Point::mm(w, 0.0),
                Point::mm(w, h),
                Point::mm(0.0, h),
            ],
        },
    );
}

/// The design's net requirements: (net, volts, amps).
fn declare(e: &mut Engine, nets: &[(&str, f64, f64)]) {
    for (net, volts, amps) in nets {
        run(
            e,
            C::SetNetVoltage {
                net: (*net).into(),
                volts: Some(*volts),
            },
        );
        run(
            e,
            C::SetNetCurrent {
                net: (*net).into(),
                amps: Some(*amps),
            },
        );
    }
}

fn auto_place(e: &mut Engine) {
    run(
        e,
        C::AutoPlace {
            grid: Some(1_000_000),
            only_unplaced: false,
            bottom_passives: false,
        },
    );
}

/// AutoRoute, then a bottom GND pour over the `w` x `h` mm board. A refused AutoRoute is a
/// result like any other (returned as its error): the unrouted connections must then show up
/// in DRC and keep the package DRAFT.
fn route_and_pour(e: &mut Engine, w: f64, h: f64) -> Option<String> {
    let route = C::AutoRoute {
        nets: None,
        options: Default::default(),
    };
    let routed = try_run(e, route);
    run(
        e,
        C::AddZone {
            layer: CopperLayer::Bottom,
            net: "GND".into(),
            outline: vec![
                Point::mm(0.5, 0.5),
                Point::mm(w - 0.5, 0.5),
                Point::mm(w - 0.5, h - 0.5),
                Point::mm(0.5, h - 0.5),
            ],
            clearance: Some(300_000),
        },
    );
    (!routed.accepted).then(|| format!("{:?}", routed.error))
}

struct Flow {
    reports: Vec<Report>,
    gates: GateReport,
    manifest: Manifest,
}

impl Flow {
    fn report(&self, check: &str) -> &Report {
        self.reports
            .iter()
            .find(|r| r.check == check)
            .unwrap_or_else(|| panic!("no {check} report"))
    }
    fn rule(&self, check: &str, id: &str) -> &eak_validation::RuleResult {
        self.report(check)
            .rule_results
            .iter()
            .find(|rr| rr.rule_id == id)
            .unwrap_or_else(|| panic!("{check} reports no state for {id}"))
    }
}

/// Checks, gates and package for the design as it stands, asserting what every design must
/// hold whatever its findings.
fn check_and_package(e: &Engine, tag: &str, autoroute_refused: Option<String>) -> Flow {
    let p = e.project();
    let reports = vec![
        erc::run(p),
        drc::run(p),
        mech::run(p),
        dfm::run(p, &dfm::fabricator_standard()),
    ];
    for r in &reports {
        for rule in &r.rules {
            assert!(
                !rule.source.trim().is_empty(),
                "{tag} {} {}: no source",
                r.check,
                rule.id
            );
        }
        for rr in &r.rule_results {
            let explained =
                !rr.reason.trim().is_empty() || r.findings.iter().any(|f| f.rule_id == rr.rule_id);
            assert!(
                matches!(rr.state, CheckState::Pass | CheckState::NotApplicable) || explained,
                "{tag} {} {} is {:?} with no reason and no finding",
                r.check,
                rr.rule_id,
                rr.state
            );
        }
        let open = r
            .rule_results
            .iter()
            .any(|rr| matches!(rr.state, CheckState::Fail | CheckState::Unknown));
        assert!(
            !(open && r.overall == CheckState::Pass),
            "{tag} {} passes with a failing or unknown rule",
            r.check
        );
    }
    if let Some(why) = &autoroute_refused {
        assert!(
            reports[1].findings.iter().any(|f| f.rule_id == "DRC-004"),
            "{tag}: AutoRoute refused ({why}) but DRC reports no unrouted connection"
        );
    }

    let g = gates::evaluate(p, None);
    let required: Vec<_> = g.gates.iter().filter(|g| g.required).collect();
    for gate in &required {
        assert!(
            gate.state == GateState::Pass || !gate.reasons.is_empty(),
            "{tag} gate {} is {:?} without a reason",
            gate.id,
            gate.state
        );
    }
    let all_pass = required.iter().all(|g| g.state == GateState::Pass);
    assert_eq!(g.required_passed, all_pass, "{tag}: required_passed");

    let dir = std::env::temp_dir().join(format!("eak-m95-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let refs: Vec<&Report> = reports.iter().collect();
    let manifest = compile(p, &refs, &dir).expect("compile");
    assert_eq!(manifest.revision, p.revision, "{tag}");
    assert_eq!(verify_package(&dir).unwrap(), Vec::<String>::new(), "{tag}");
    assert_eq!(
        verify_package_for(&dir, p).unwrap(),
        Vec::<String>::new(),
        "{tag}"
    );
    // Built-in footprints have no land-pattern table on record (ADR-0054): no reference design
    // reaches a release candidate in this suite, and the reasons are named.
    assert_eq!(manifest.status, PackageStatus::Draft, "{tag}");
    assert!(!manifest.blocking_reasons.is_empty(), "{tag}");
    assert!(
        manifest
            .blocking_reasons
            .iter()
            .all(|b| !b.trim().is_empty()),
        "{tag}"
    );
    assert!(
        manifest.statement.contains("DRAFT"),
        "{tag}: {}",
        manifest.statement
    );
    let _ = std::fs::remove_dir_all(&dir);
    Flow {
        reports,
        gates: g,
        manifest,
    }
}

#[test]
fn embedded_reference_board_end_to_end() {
    let mut e = Engine::in_memory(Project::new("m95 embedded"));
    fixtures::build_schematic(&mut e).unwrap();
    fixtures::build_pcb(&mut e).unwrap();
    fixtures::declare_check_inputs(&mut e).unwrap();
    let f = check_and_package(&e, "embedded", None);
    assert!(
        f.manifest
            .blocking_reasons
            .iter()
            .any(|b| b.starts_with("footprint ")),
        "{:?}",
        f.manifest.blocking_reasons
    );
}

#[test]
fn power_reference_board_end_to_end() {
    let mut e = Engine::in_memory(Project::new("m95 power"));
    let j1 = place(&mut e, "TERM_1x02_P5.08", Some("12V in"));
    let cin = place(&mut e, "C_1210", Some("10u"));
    let u1 = place(&mut e, "LMR33630_HSOIC-8", None);
    let cboot = place(&mut e, "C_0603", Some("100n"));
    let cvcc = place(&mut e, "C_0603", Some("1u"));
    let l1 = place(&mut e, "L_WE-PD_7345", None);
    let rtop = place(&mut e, "R_0603", Some("100k"));
    let rbot = place(&mut e, "R_0603", Some("24.9k"));
    let cout = place(&mut e, "C_1210", Some("22u"));
    let j2 = place(&mut e, "TERM_1x02_P5.08", Some("5V out"));
    wire(
        &mut e,
        &[
            (&j1, "1", "VIN"),
            (&j1, "2", "GND"),
            (&cin, "1", "VIN"),
            (&cin, "2", "GND"),
            (&u1, "1", "GND"),
            (&u1, "2", "VIN"),
            (&u1, "3", "VIN"),
            (&u1, "9", "GND"),
            (&u1, "8", "SW"),
            (&u1, "7", "BOOT"),
            (&cboot, "1", "BOOT"),
            (&cboot, "2", "SW"),
            (&u1, "6", "VCC"),
            (&cvcc, "1", "VCC"),
            (&cvcc, "2", "GND"),
            (&l1, "1", "SW"),
            (&l1, "2", "+5V"),
            (&cout, "1", "+5V"),
            (&cout, "2", "GND"),
            (&rtop, "1", "+5V"),
            (&rtop, "2", "FB"),
            (&rbot, "1", "FB"),
            (&rbot, "2", "GND"),
            (&u1, "5", "FB"),
            (&j2, "1", "+5V"),
            (&j2, "2", "GND"),
        ],
    );
    no_connect(&mut e, &u1, "4");
    let (w, h) = (45.0, 35.0);
    outline(&mut e, w, h);
    // This example's requirements: 12 V in, 5 V at 2 A out. Ambient temperature, via plating
    // and allowed drops are left undeclared on purpose.
    declare(
        &mut e,
        &[("VIN", 12.0, 1.0), ("+5V", 5.0, 2.0), ("GND", 0.0, 2.0)],
    );
    run(&mut e, C::SyncSchematicToPcb);
    auto_place(&mut e);
    let refused = route_and_pour(&mut e, w, h);
    let f = check_and_package(&e, "power", refused);

    let drop = f.rule("DRC", "DRC-028");
    assert_eq!(drop.state, CheckState::Unknown, "{drop:?}");
    assert!(drop.reason.contains("net_max_drop_v"), "{}", drop.reason);
    let ec = f
        .gates
        .gates
        .iter()
        .find(|g| g.id == "electrical_constraints")
        .expect("electrical_constraints gate");
    assert_ne!(ec.state, GateState::Pass, "{:?}", ec.reasons);
}

#[test]
fn rf_mixed_signal_reference_board_end_to_end() {
    let mut e = Engine::in_memory(Project::new("m95 rf"));
    let j1 = place(&mut e, "CONN_1x02_P2.54", Some("5V in"));
    let u1 = place(&mut e, "LDO_SOT-23-5", None);
    let c1 = place(&mut e, "C_0805", Some("10u"));
    let c2 = place(&mut e, "C_0805", Some("10u"));
    let u2 = place(&mut e, "ESP32-C3-MINI-1", None);
    let c3 = place(&mut e, "C_0603", Some("100n"));
    let ren = place(&mut e, "R_0603", Some("10k"));
    let u3 = place(&mut e, "SHT40_DFN-4", None);
    let c4 = place(&mut e, "C_0603", Some("100n"));
    let rsda = place(&mut e, "R_0603", Some("4.7k"));
    let rscl = place(&mut e, "R_0603", Some("4.7k"));
    wire(
        &mut e,
        &[
            (&j1, "1", "+5V"),
            (&j1, "2", "GND"),
            (&u1, "1", "+5V"),
            (&u1, "3", "+5V"),
            (&u1, "2", "GND"),
            (&u1, "5", "+3V3"),
            (&c1, "1", "+5V"),
            (&c1, "2", "GND"),
            (&c2, "1", "+3V3"),
            (&c2, "2", "GND"),
            (&u2, "3", "+3V3"),
            (&u2, "1", "GND"),
            (&c3, "1", "+3V3"),
            (&c3, "2", "GND"),
            (&ren, "1", "+3V3"),
            (&ren, "2", "EN"),
            (&u2, "8", "EN"),
            // I2C to the sensor on IO4/IO5, pulled up to 3V3.
            (&u2, "18", "SDA"),
            (&u2, "19", "SCL"),
            (&u3, "1", "SDA"),
            (&u3, "2", "SCL"),
            (&u3, "3", "+3V3"),
            (&u3, "4", "GND"),
            (&c4, "1", "+3V3"),
            (&c4, "2", "GND"),
            (&rsda, "1", "+3V3"),
            (&rsda, "2", "SDA"),
            (&rscl, "1", "+3V3"),
            (&rscl, "2", "SCL"),
        ],
    );
    no_connect(&mut e, &u1, "4");
    let (w, h) = (50.0, 45.0);
    outline(&mut e, w, h);
    declare(
        &mut e,
        &[("+5V", 5.0, 0.5), ("+3V3", 3.3, 0.35), ("GND", 0.0, 0.5)],
    );
    run(&mut e, C::SyncSchematicToPcb);

    // The module is fixed unrotated so the antenna end of its land pattern (+Y: the top 5.4 mm
    // of the 16.6 mm body, per the library provenance) has a known place. Other parts cannot
    // be placed there: the placer keeps courtyards apart.
    let module = e
        .project()
        .pcb
        .footprints
        .values()
        .find(|f| f.symbol_id == u2)
        .expect("module footprint")
        .id
        .clone();
    let at = Point::mm(15.0, 25.0);
    run(
        &mut e,
        C::MoveFootprint {
            footprint_id: module.clone(),
            position: at,
            rotation: Some(Rotation::R0),
            side: Some(Side::Top),
        },
    );
    run(
        &mut e,
        C::SetFootprintLocked {
            footprint_id: module,
            locked: true,
        },
    );
    let fp = eak_core::builtin::get("ESP32-C3-MINI-1").unwrap().footprint;
    // Antenna keep-out: from 2.9 mm above the module centre (8.3 mm half body - 5.4 mm; the
    // highest pad ends at 2.6 mm) to the courtyard edge, the full courtyard width, every layer.
    let (x0, x1) = (at.x - fp.courtyard_half_w, at.x + fp.courtyard_half_w);
    let (y0, y1) = (at.y + mm(2.9), at.y + fp.courtyard_half_h);
    run(
        &mut e,
        C::AddRegion {
            name: Some("antenna keep-out".into()),
            outline: vec![
                Point { x: x0, y: y0 },
                Point { x: x1, y: y0 },
                Point { x: x1, y: y1 },
                Point { x: x0, y: y1 },
            ],
            layers: vec![],
            forbid: vec![
                RegionObject::Tracks,
                RegionObject::Vias,
                RegionObject::Zones,
            ],
            min_track_width: None,
            max_track_width: None,
        },
    );
    auto_place(&mut e);
    let refused = route_and_pour(&mut e, w, h);
    let f = check_and_package(&e, "rf", refused);

    // No router copper under the antenna (track centre lines sampled, via centres), and DRC
    // agrees on the full copper shapes.
    let inside = |q: Point| q.x > x0 && q.x < x1 && q.y > y0 && q.y < y1;
    let p = e.project();
    for t in p.pcb.tracks.values() {
        for k in 0..=20 {
            let s = k as f64 / 20.0;
            let q = Point {
                x: t.a.x + ((t.b.x - t.a.x) as f64 * s) as i64,
                y: t.a.y + ((t.b.y - t.a.y) as f64 * s) as i64,
            };
            assert!(!inside(q), "track {} of {} under the antenna", t.id, t.net);
        }
    }
    for v in p.pcb.vias.values() {
        assert!(!inside(v.position), "via {} under the antenna", v.id);
    }
    let keepout: Vec<&str> = f
        .report("DRC")
        .findings
        .iter()
        .filter(|x| x.rule_id == "DRC-021")
        .map(|x| x.message.as_str())
        .collect();
    assert!(keepout.is_empty(), "{keepout:?}");
}
