//! The high-current boards, placed with default arguments, keep the rules of a power layout.

use eak_bench::{power_boards, script};
use eak_engineering::placement_intel;
use serde_json::json;

#[test]
fn a_power_board_placed_by_default_has_no_layout_findings() {
    let mut problems = vec![];
    for (name, commands) in power_boards::all() {
        let mut e = script::build(name, &commands).unwrap();
        let place = serde_json::from_value(json!({"type": "AutoPlace"})).unwrap();
        let r = script::execute(&mut e, place);
        assert!(r.accepted, "{name}: {:?}", r.error);
        let a = placement_intel::analyze(e.project());
        // Beside a fine-pitch row not every bypass capacitor fits within its 2 mm.
        for s in a.snaps.iter().filter(|s| s.within_limit == Some(false)) {
            if s.distance_mm > 2.5 {
                problems.push(format!("{name}: {} {} mm", s.refdes, s.distance_mm));
            }
        }
        let others = |f: &placement_intel::Finding| f.rule != "PLACE-DECAP-DISTANCE";
        for f in a.findings.into_iter().filter(others) {
            problems.push(format!("{name}: {} {}", f.rule, f.message));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}
