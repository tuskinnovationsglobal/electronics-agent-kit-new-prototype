//! Drill output of a board with a round plated hole, a round non-plated hole, a plated slot and a
//! non-plated slot (ADR-0079).

use eak_core::{
    CopperLayer, FootprintInstance, Nm, Point, Project, Rotation, Side, Slot, SlotAxis,
};
use eak_manufacturing::{compile, drill, file_stem, gerber, netlist_export};

fn place(p: &mut Project, id: &str, at: Point, plated: bool, drill: Nm, length: Option<Nm>) {
    let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
    def.id = format!("part_{id}");
    def.footprint.pads.truncate(1);
    let pad = &mut def.footprint.pads[0];
    pad.position = Point::default();
    pad.drill = Some(drill);
    pad.slot = length.map(|length| Slot {
        length,
        axis: SlotAxis::Y,
    });
    pad.plated = plated;
    let ring = if plated { 600_000 } else { 0 };
    pad.size_x = drill + ring;
    pad.size_y = length.unwrap_or(drill) + ring;
    p.pcb.footprints.insert(
        id.into(),
        FootprintInstance {
            id: id.into(),
            symbol_id: format!("sym_{id}"),
            component_id: def.id.clone(),
            refdes: id.into(),
            position: at,
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: Default::default(),
            locked: false,
        },
    );
    p.library.insert(def.id.clone(), def);
}

fn board() -> Project {
    let mut p = Project::new("slots");
    p.pcb.board.outline = vec![
        Point::mm(0.0, 0.0),
        Point::mm(20.0, 0.0),
        Point::mm(20.0, 20.0),
        Point::mm(0.0, 20.0),
    ];
    place(&mut p, "J1", Point::mm(5.0, 5.0), true, 1_000_000, None);
    let shell = Some(1_700_000);
    place(&mut p, "J2", Point::mm(10.0, 5.0), true, 600_000, shell);
    // The footprint is turned, so the slot drawn along Y lies along X on the board.
    p.pcb.footprints.get_mut("J2").unwrap().rotation = Rotation::R90;
    p
}

fn with_bare_holes() -> Project {
    let mut p = board();
    place(&mut p, "H1", Point::mm(5.0, 10.0), false, 650_000, None);
    let slot = Some(2_000_000);
    place(&mut p, "H2", Point::mm(10.0, 10.0), false, 1_000_000, slot);
    p
}

/// The lines after the header.
fn body(text: &str) -> Vec<&str> {
    let mut lines = text.lines().skip_while(|l| *l != "G05");
    lines.next();
    lines.collect()
}

#[test]
fn plated_and_non_plated_holes_and_slots_go_to_their_own_files() {
    let p = with_bare_holes();
    let pth = drill::excellon(&p);
    assert!(pth.contains("Plated,1,2,PTH"), "{pth}");
    assert!(
        pth.contains("T1C0.600\n") && pth.contains("T2C1.000\n"),
        "{pth}"
    );
    assert_eq!(
        body(&pth),
        [
            "T1",
            "X9.4500Y5.0000G85X10.5500Y5.0000",
            "T2",
            "X5.0000Y5.0000",
            "T0",
            "M30"
        ]
    );
    let npth = drill::excellon_npth(&p);
    assert!(npth.contains("NonPlated,1,2,NPTH"), "{npth}");
    assert!(
        npth.contains("T1C0.650\n") && npth.contains("T2C1.000\n"),
        "{npth}"
    );
    assert_eq!(
        body(&npth),
        [
            "T1",
            "X5.0000Y10.0000",
            "T2",
            "X10.0000Y9.5000G85X10.0000Y10.5000",
            "T0",
            "M30"
        ]
    );
    for text in [&pth, &npth] {
        let c = drill::validate(text);
        assert!(c.ok, "{:?}", c.problems);
        assert_eq!((c.tools, c.holes, c.slots), (2, 2, 1));
    }
    let broken = npth.replace("G85X10.0000Y10.5000", "G85X10.0000");
    assert!(!drill::validate(&broken).ok);
}

/// The built-in USB-C receptacle fits only with routed shell slots and bare peg holes.
#[test]
fn the_usb_c_receptacle_gets_routed_slots_and_non_plated_holes() {
    let def = eak_core::builtin::get("USB_C_Receptacle_USB2.0_16P").unwrap();
    let mut p = Project::new("usb");
    p.pcb.footprints.insert(
        "J1".into(),
        FootprintInstance {
            id: "J1".into(),
            symbol_id: "sym_J1".into(),
            component_id: def.id.clone(),
            refdes: "J1".into(),
            position: Point::mm(10.0, 10.0),
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: Default::default(),
            locked: false,
        },
    );
    p.library.insert(def.id.clone(), def);

    let pth = drill::excellon(&p);
    let c = drill::validate(&pth);
    assert!(c.ok, "{:?}", c.problems);
    assert_eq!((c.tools, c.holes, c.slots), (1, 4, 4), "{pth}");
    for slot in [
        "X5.6800Y12.1600G85X5.6800Y13.2600",
        "X14.3200Y12.1600G85X14.3200Y13.2600",
        "X5.6800Y8.2300G85X5.6800Y8.8300",
        "X14.3200Y8.2300G85X14.3200Y8.8300",
    ] {
        assert!(body(&pth).contains(&slot), "{slot}: {pth}");
    }
    let npth = drill::excellon_npth(&p);
    assert!(npth.contains("T1C0.650\n"), "{npth}");
    let pegs = ["T1", "X7.1100Y12.1800", "X12.8900Y12.1800", "T0", "M30"];
    assert_eq!(body(&npth), pegs);
}

#[test]
fn bare_holes_have_no_copper_and_are_marked_unplated_in_the_netlist() {
    let p = with_bare_holes();
    for layer in [CopperLayer::Top, CopperLayer::Bottom] {
        let flashes = gerber::copper_layer(&p, layer).matches("D03*").count();
        assert_eq!(flashes, 2, "{layer:?}: the two plated pads only");
        let openings = gerber::soldermask(&p, layer).matches("D03*").count();
        assert_eq!(openings, 4, "{layer:?}: every hole is open in the mask");
    }
    let net = netlist_export::ipc_d_356(&p, "DRAFT");
    assert!(net.contains("D0650U") && net.contains("D0600P"), "{net}");
}

#[test]
fn the_package_has_an_npth_file_only_when_there_are_bare_holes() {
    for (k, p) in [board(), with_bare_holes()].iter().enumerate() {
        let name = format!("eak-npth-{k}-{}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        let m = compile(p, &[], &dir).expect("compiles");
        let npth = format!("{}-NPTH.drl", file_stem(p));
        assert_eq!(m.files.iter().any(|f| f.name == npth), k == 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
