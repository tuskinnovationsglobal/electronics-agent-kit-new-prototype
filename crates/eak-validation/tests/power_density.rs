//! DRC-030: heat on the board. Power that a rail only delivers is not heat.

use eak_core::{Point, Project, Rating};
use eak_runtime::{fixtures, Engine};
use eak_validation::{requirements, Finding};

/// The reference schematic (U1 AMS1117: +5V in, +3V3 out) with `amps` declared on both rails
/// and a 1 cm² outline, so the reported mW/cm² is the heat in mW.
fn ldo_board(amps: f64) -> Project {
    let mut e = Engine::in_memory(Project::new("density"));
    fixtures::build_schematic(&mut e).unwrap();
    let mut p = e.project().clone();
    p.pcb.board.outline = vec![
        Point::mm(0.0, 0.0),
        Point::mm(10.0, 0.0),
        Point::mm(10.0, 10.0),
        Point::mm(0.0, 10.0),
    ];
    let c = &mut p.constraints;
    c.net_voltages_v = [("+5V".into(), 5.0), ("+3V3".into(), 3.3)].into();
    c.net_currents_a = [("+5V".into(), amps), ("+3V3".into(), amps)].into();
    p
}

fn density(p: &Project) -> Finding {
    let mut f = vec![];
    assert!(requirements::thermal_power_density(p, &mut f).is_none());
    assert_eq!(f.len(), 1, "{f:?}");
    f.remove(0)
}

fn watts(f: &Finding) -> f64 {
    f.measured.as_ref().unwrap().value / 1000.0
}

/// Regression: 0.46 A through the LDO was reported as 5 × 0.46 + 3.3 × 0.46 = 3.82 W.
#[test]
fn an_ldo_heats_by_the_dropped_voltage() {
    let f = density(&ldo_board(0.46));
    // (5 − 3.3) V × 0.46 A.
    assert!((watts(&f) - 0.782).abs() < 1e-6, "{}", f.message);
    assert!(f.message.contains("U1 0.78 W"), "{}", f.message);
}

#[test]
fn quiescent_current_is_included() {
    let mut p = ldo_board(0.46);
    let u1 = p.schematic.symbols.values().find(|s| s.refdes == "U1");
    let id = u1.unwrap().component_id.clone();
    p.library.get_mut(&id).unwrap().ratings.push(Rating {
        name: "quiescent_current".into(),
        value: 0.01,
        unit: "A".into(),
        source: "test".into(),
        verified: false,
    });
    // 1.7 V × 0.46 A + 5 V × 0.01 A.
    let f = density(&p);
    assert!((watts(&f) - 0.832).abs() < 1e-6, "{}", f.message);
}

/// Regression: a 40 A battery board was reported with 2697 W of heat, volts times amps of its
/// rails, and declaring the real dissipation changed nothing.
#[test]
fn delivered_power_is_not_heat_and_declared_dissipation_counts() {
    let mut p = ldo_board(40.0);
    p.schematic.symbols.retain(|_, s| s.refdes != "U1");
    let mut f = vec![];
    let why = requirements::thermal_power_density(&p, &mut f).unwrap();
    assert!(f.is_empty(), "{f:?}");
    assert!(why.contains("part_dissipation_w"), "{why}");
    p.constraints.part_dissipation_w.insert("U2".into(), 0.1);
    assert!(requirements::thermal_power_density(&p, &mut f).is_none());
    assert!(f.is_empty(), "{f:?}");
    p.constraints.part_dissipation_w.insert("U2".into(), 4.0);
    assert!((watts(&density(&p)) - 4.0).abs() < 1e-6);
}
