//! DRC-030: the power the declared rails bring onto the board, counted once per regulator chain.

use eak_core::{Point, Project, Rating};
use eak_runtime::{fixtures, Engine};
use eak_validation::{requirements, Finding};

/// The reference schematic (U1 AMS1117: +5V in, +3V3 out) with `amps` declared on both rails
/// and a 1 cm² outline, so the reported mW/cm² is the board power in mW.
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
fn an_ldo_load_is_counted_once_and_its_dissipation_is_the_dropped_voltage() {
    let f = density(&ldo_board(0.46));
    assert!((watts(&f) - 2.3).abs() < 1e-6, "{}", f.message);
    // (5 − 3.3) V × 0.46 A.
    assert!(f.message.contains("U1 0.78 W"), "{}", f.message);
}

#[test]
fn quiescent_current_and_loads_on_the_input_rail_are_included() {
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
    // 5 V × (0.46 + 0.01) A.
    let f = density(&p);
    assert!((watts(&f) - 2.35).abs() < 1e-6, "{}", f.message);
    // The declared 5 V current covers the regulator and the rail's other loads.
    p.constraints.net_currents_a.insert("+5V".into(), 1.0);
    let f = density(&p);
    assert!((watts(&f) - 5.0).abs() < 1e-6, "{}", f.message);
}

#[test]
fn rails_no_regulator_joins_are_added() {
    let mut p = ldo_board(0.46);
    p.schematic.symbols.retain(|_, s| s.refdes != "U1");
    let f = density(&p);
    assert!((watts(&f) - 3.818).abs() < 1e-6, "{}", f.message);
}
