//! Pads on the far side of an edge connector in the fabrication outputs (ADR-0121).

use eak_core::{CopperLayer, FootprintInstance, PadSide, Point, Project, Rotation, Side};
use eak_manufacturing::gerber;

fn board() -> Project {
    let mut p = Project::new("edge");
    let at = Point::mm;
    p.pcb.board.outline = vec![at(0.0, 0.0), at(20.0, 0.0), at(20.0, 20.0), at(0.0, 20.0)];
    let mut def = eak_core::builtin::get("R_0603").unwrap();
    def.id = "EDGE".into();
    let pads = &mut def.footprint.pads;
    pads[1] = pads[0].clone();
    pads[1].number = "2".into();
    // Different widths, so the apertures tell the pads apart.
    (pads[0].size_x, pads[1].size_x) = (1_230_000, 1_470_000);
    pads[1].side = PadSide::Back;
    p.library.insert(def.id.clone(), def);
    let fp = FootprintInstance {
        id: "j".into(),
        symbol_id: "sym".into(),
        component_id: "EDGE".into(),
        refdes: "J1".into(),
        position: at(10.0, 10.0),
        rotation: Rotation::R0,
        side: Side::Top,
        locked: false,
        pad_nets: [("1", "SIG"), ("2", "GND")]
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .into(),
    };
    p.pcb.footprints.insert("j".into(), fp);
    p
}

#[test]
fn each_pad_is_made_on_its_own_side() {
    let p = board();
    let (near, far) = ("R,1.230000X", "R,1.470000X");
    let top = gerber::copper_layer(&p, CopperLayer::Top);
    let bottom = gerber::copper_layer(&p, CopperLayer::Bottom);
    assert!(top.contains(near) && !top.contains(far), "{top}");
    assert!(bottom.contains(far) && !bottom.contains(near), "{bottom}");
    let (top, bottom) = (
        gerber::paste(&p, CopperLayer::Top),
        gerber::paste(&p, CopperLayer::Bottom),
    );
    assert!(top.contains(near) && !top.contains(far), "{top}");
    assert!(bottom.contains(far) && !bottom.contains(near), "{bottom}");
}

#[test]
fn a_shield_can_is_a_hollow_solid() {
    let mut p = board();
    let solids = |p: &Project| {
        let step = eak_manufacturing::step::export_step(p).unwrap();
        step.step_text.matches("MANIFOLD_SOLID_BREP").count()
    };
    let before = solids(&p);
    let f = &mut p.library.get_mut("EDGE").unwrap().footprint;
    f.body_height = Some(3_000_000);
    let outer = f.courtyard_box();
    f.courtyard = vec![eak_core::CourtyardRegion {
        outline: eak_core::CourtyardLoop::rect(outer),
        holes: vec![eak_core::CourtyardLoop::rect(outer.inflate(-200_000))],
    }];
    f.body_cavity = Some(eak_core::BodyCavity {
        clear_height: Some(2_500_000),
        ..Default::default()
    });
    // Four walls and a lid in place of one block.
    assert_eq!(solids(&p), before + 4);
}
