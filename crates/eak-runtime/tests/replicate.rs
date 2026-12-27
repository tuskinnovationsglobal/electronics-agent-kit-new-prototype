//! `ReplicateLayout` (ADR-0135): the layout of one channel laid again for another one.

use eak_core::*;
use eak_engineering::copper;
use eak_runtime::engine::{Approval, Plan};
use eak_runtime::fixtures::parts_on_sheets;
use eak_runtime::replicate::{plan, ChannelAnchor, ChannelParts, LayoutKind, Replicate};
use eak_runtime::replicate::{Collision, Replication};
use eak_runtime::{
    Actor, Command as C, CommandError, CommandRequest, CommandResponse, Engine, OperationClass,
};
use std::io::Write;
use std::time::Instant;

fn exec(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

fn copy(e: &mut Engine, ask: Replicate) -> CommandResponse {
    exec(e, C::ReplicateLayout(Box::new(ask)))
}

/// Accepted, with its report.
fn done(e: &mut Engine, ask: Replicate) -> Replication {
    let r = copy(e, ask);
    assert!(r.accepted, "{:?}", r.error);
    *r.replication.expect("a report")
}

/// Refused with this reason, and nothing written.
fn refused(e: &mut Engine, ask: Replicate) -> String {
    let before = e.project().clone();
    let r = copy(e, ask);
    assert!(!r.accepted);
    assert_eq!(e.project(), &before);
    match r.error {
        Some(CommandError::Precondition(why) | CommandError::Invalid(why)) => why,
        other => panic!("{other:?}"),
    }
}

/// The names in channel `k`: amplifier, feedback resistor, resistor to ground, capacitor. The
/// numbers of the resistors run the other way round in every channel but the first.
fn names(k: usize) -> [String; 4] {
    let (top, low) = if k == 0 { (1, 2) } else { (40 * k + 1, 40 * k) };
    [
        format!("U{}", 9 * k + 1),
        format!("R{top}"),
        format!("R{low}"),
        format!("C{}", 2 * k + 1),
    ]
}

/// Feedback, output and input net of channel `k`.
fn nets(k: usize) -> [String; 3] {
    match k {
        0 => ["FB".into(), "OUT_A".into(), "IN_A".into()],
        _ => [format!("X{k}7"), format!("LINE{k}"), format!("AUX{k}")],
    }
}

fn add(p: &mut Project, sheet: &str, refdes: &str, part: &str, at: Point, pads: &[(&str, &str)]) {
    let def = builtin::get(part).expect("a built-in part");
    p.library.insert(part.into(), def);
    let mut symbol = p.schematic.symbols["sym0000"].clone();
    symbol.id = format!("sym_{refdes}");
    symbol.sheet_id = sheet.into();
    symbol.component_id = part.into();
    symbol.refdes = refdes.into();
    let fp = FootprintInstance {
        id: format!("fp_{refdes}"),
        symbol_id: symbol.id.clone(),
        component_id: part.into(),
        refdes: refdes.into(),
        position: at,
        rotation: Rotation::R0,
        side: Side::Top,
        pad_nets: pads
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        locked: false,
    };
    p.schematic.symbols.insert(symbol.id.clone(), symbol);
    p.pcb.footprints.insert(fp.id.clone(), fp);
}

fn pad(p: &Project, refdes: &str, number: &str) -> Point {
    let fp = &p.pcb.footprints[&format!("fp_{refdes}")];
    let pads = &p.library[&fp.component_id].footprint.pads;
    p.pad_position(fp, pads.iter().find(|x| x.number == number).unwrap())
}

fn track(p: &mut Project, net: &str, path: &[Point]) {
    for w in path.windows(2) {
        let id = format!("t{}", p.pcb.tracks.len());
        let t = Track {
            id: id.clone(),
            layer: CopperLayer::Top,
            width: 250_000,
            a: w[0],
            b: w[1],
            net: net.into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(id, t);
    }
}

fn via(p: &mut Project, net: &str, position: Point) {
    let id = format!("v{}", p.pcb.vias.len());
    let v = Via {
        id: id.clone(),
        position,
        drill: 300_000,
        diameter: 600_000,
        net: net.into(),
        from: CopperLayer::Top,
        to: CopperLayer::Bottom,
    };
    p.pcb.vias.insert(id, v);
}

fn pour(p: &mut Project, layer: CopperLayer, net: &str, min: Point, max: Point) {
    let id = format!("z{}", p.pcb.zones.len());
    let outline = vec![min, Point::new(max.x, min.y), max, Point::new(min.x, max.y)];
    let z = Zone {
        id: id.clone(),
        layer,
        net: net.into(),
        outline,
        clearance: 200_000,
    };
    p.pcb.zones.insert(id, z);
}

/// `n` amplifier channels on a 100 x 100 mm board with a ground pour below. The first one is
/// placed and routed; the parts of the others lie beside the board. Ground, supply, output and
/// input lead on to the rest of the board.
fn channels(n: usize) -> Project {
    let mut p = parts_on_sheets(1, n + 1, 100.0, 100.0);
    let connector = [("1", "OUT_A"), ("2", "IN_A"), ("3", "VCC"), ("4", "GND")];
    let at = Point::mm(80.0, 50.0);
    add(&mut p, "sheet0", "J1", "CONN_1x04_P2.54", at, &connector);
    for k in 0..n {
        let ([u, r1, r2, c], [fb, out, input]) = (names(k), nets(k));
        let sheet = format!("sheet{}", k + 1);
        let o = match k {
            0 => Point::mm(14.0, 85.0),
            _ => Point::mm(-40.0, 20.0 * k as f64),
        };
        let at = |x: f64, y: f64| o.plus(Point::mm(x, y));
        let amp = [
            ("1", &*fb),
            ("3", &*input),
            ("4", "GND"),
            ("5", &*out),
            ("8", "VCC"),
        ];
        add(&mut p, &sheet, &u, "ATTINY85_SOIC-8", at(0.0, 0.0), &amp);
        let ends = [("1", &*out), ("2", &*fb)];
        add(&mut p, &sheet, &r1, "R_0603", at(-6.0, 1.905), &ends);
        let ends = [("1", &*fb), ("2", "GND")];
        add(&mut p, &sheet, &r2, "R_0603", at(-6.0, -1.905), &ends);
        let ends = [("1", "VCC"), ("2", "GND")];
        add(&mut p, &sheet, &c, "C_0603", at(6.0, 2.705), &ends);
        let fp = p.pcb.footprints.get_mut(&format!("fp_{c}")).unwrap();
        fp.rotation = Rotation::R90;
    }
    let o = Point::mm(14.0, 85.0);
    let at = |x: f64, y: f64| o.plus(Point::mm(x, y));
    let (a, b) = (pad(&p, "R1", "2"), pad(&p, "U1", "1"));
    track(&mut p, "FB", &[a, b]);
    let low = pad(&p, "R2", "1");
    let path = [low, Point::new(low.x, o.y), Point::new(a.x, o.y), a];
    track(&mut p, "FB", &path);
    let (a, b) = (pad(&p, "R2", "2"), pad(&p, "U1", "4"));
    track(&mut p, "GND", &[a, b]);
    via(&mut p, "GND", at(-4.2, -1.905));
    let (a, b) = (pad(&p, "C1", "1"), pad(&p, "U1", "8"));
    track(&mut p, "VCC", &[a, b]);
    let a = pad(&p, "C1", "2");
    let hole = Point::new(a.x + 2_000_000, a.y);
    track(&mut p, "GND", &[a, hole]);
    via(&mut p, "GND", hole);
    // The ways out of the channel.
    track(&mut p, "GND", &[hole, Point::new(o.x + 26_000_000, hole.y)]);
    let a = pad(&p, "U1", "5");
    track(&mut p, "OUT_A", &[a, Point::new(o.x + 26_000_000, a.y)]);
    let (min, max) = (Point::mm(1.0, 1.0), Point::mm(99.0, 99.0));
    pour(&mut p, CopperLayer::Bottom, "GND", min, max);
    p
}

fn parts(k: usize) -> ChannelParts {
    ChannelParts {
        parts: Some(names(k).to_vec()),
        ..Default::default()
    }
}

/// Channel `k` 20 mm below channel `k - 1`.
fn below(k: usize) -> Replicate {
    Replicate {
        from: parts(0),
        to: parts(k),
        offset: Some(Point::mm(0.0, -20.0 * k as f64)),
        ..Default::default()
    }
}

fn placed(p: &Project, refdes: &str) -> (Point, Rotation, Side) {
    let fp = &p.pcb.footprints[&format!("fp_{refdes}")];
    (fp.position, fp.rotation, fp.side)
}

/// The feedback net of channel `k` is one piece of copper.
fn feedback_joined(p: &Project, k: usize) {
    let c = copper::analyse(p);
    assert_eq!(c.net_groups[&nets(k)[0]], 1, "{:?}", c.net_groups);
    assert!(c.shorts.is_empty(), "{:?}", c.shorts);
}

fn has(all: &[Collision], kind: &str, object: &str) -> bool {
    let named = |c: &&Collision| c.kind == kind && c.objects.iter().any(|o| o == object);
    all.iter().any(|c| named(&c))
}

#[test]
fn a_channel_with_other_names_gets_the_same_layout() {
    let mut e = Engine::in_memory(channels(2));
    let before = e.project().clone();
    let r = done(&mut e, below(1));
    let pairs: Vec<(&str, &str)> = r
        .mapping
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let want = [("C1", "C3"), ("R1", "R41"), ("R2", "R40"), ("U1", "U10")];
    assert_eq!(pairs, want);
    let p = e.project();
    for (a, b) in want {
        let (at, rotation, side) = placed(&before, a);
        let want = (at.plus(Point::mm(0.0, -20.0)), rotation, side);
        assert_eq!(placed(p, b), want, "{b}");
        assert_eq!(placed(p, a), placed(&before, a), "{a}");
    }
    feedback_joined(p, 1);
    // Everything that was there is still there, unchanged.
    let kept = |id: &String, t: &Track| p.pcb.tracks.get(id) == Some(t);
    assert!(before.pcb.tracks.iter().all(|(id, t)| kept(id, t)));
    assert_eq!(p.pcb.tracks.len(), before.pcb.tracks.len() + 7);
    assert_eq!(p.pcb.vias.len(), 4);
    let drc = r.drc.expect("the fast rules ran");
    assert!(drc.unrouted_after < drc.unrouted_before, "{drc:?}");
}

#[test]
fn shared_rails_get_the_local_copper_and_not_the_way_out() {
    let mut e = Engine::in_memory(channels(2));
    let r = done(&mut e, below(1));
    let row = |net: &str| r.nets.iter().find(|n| n.source == net).unwrap();
    let ground = row("GND");
    assert!(ground.shared && ground.target == "GND");
    assert_eq!((ground.tracks, ground.vias, ground.left_out), (2, 2, 1));
    assert!(ground.why.as_ref().unwrap().contains("shared"));
    let supply = row("VCC");
    assert!(supply.shared && supply.tracks == 1 && supply.left_out == 0);
    // The output leads on to the connector: that track belongs to the first channel alone.
    let out = row("OUT_A");
    assert_eq!((out.target.as_str(), out.shared), ("LINE1", false));
    assert_eq!((out.tracks, out.left_out), (0, 1));
    let p = e.project();
    assert!(p.pcb.tracks.values().all(|t| t.net != "LINE1"));
    // The pour is not copied, and the answer says so.
    assert_eq!(p.pcb.zones.len(), 1);
}

#[test]
fn an_extra_part_is_reported_and_a_mapping_leaves_it_alone() {
    let mut p = channels(2);
    let ends = [("1", "AUX1"), ("2", "GND")];
    let at = Point::mm(-60.0, 0.0);
    add(&mut p, "sheet2", "R77", "R_0603", at, &ends);
    let mut e = Engine::in_memory(p);
    let mut ask = below(1);
    ask.to = ChannelParts {
        sheet: Some("Function 3".into()),
        ..Default::default()
    };
    let found = plan(e.project(), &ask).unwrap();
    assert!(!found.ready);
    assert_eq!(found.mapping.len(), 4, "{:?}", found.mapping);
    assert!(found.unmatched_source.is_empty());
    assert_eq!(found.unmatched_target[0].refdes, "R77");
    let why = refused(&mut e, ask.clone());
    assert!(why.contains("R77") && why.contains("mapping"), "{why}");
    // With the parts that do correspond.
    ask.mapping = found.mapping;
    let r = done(&mut e, ask.clone());
    assert!(r.notes.iter().any(|n| n.contains("R77")), "{:?}", r.notes);
    assert_eq!(placed(e.project(), "R77").0, at);
    feedback_joined(e.project(), 1);
    // A mapping against the circuit is refused with the pad that contradicts it.
    ask.mapping.insert("R1".into(), "R40".into());
    ask.mapping.insert("R2".into(), "R41".into());
    let why = refused(&mut e, ask);
    assert!(why.contains("does not fit the circuit"), "{why}");
}

#[test]
fn a_mirrored_and_turned_channel_stands_on_the_other_side() {
    for rotation in [Rotation::R0, Rotation::R90, Rotation::R270] {
        let mut e = Engine::in_memory(channels(2));
        let goal = Point::mm(30.0, 40.0);
        let ask = Replicate {
            offset: None,
            anchor: Some(ChannelAnchor {
                part: "U10".into(),
                position: Some(goal),
            }),
            rotation: Some(rotation),
            mirror: true,
            ..below(1)
        };
        done(&mut e, ask);
        let p = e.project();
        assert_eq!(placed(p, "U10"), (goal, rotation, Side::Bottom));
        // The copper meets the pads only if parts and tracks went through the same motion.
        feedback_joined(p, 1);
        let on = |t: &&Track| t.net == "X17";
        let mut tracks = p.pcb.tracks.values().filter(on);
        assert!(tracks.all(|t| t.layer == CopperLayer::Bottom));
        let through = |v: &Via| (v.from, v.to) == (CopperLayer::Top, CopperLayer::Bottom);
        assert!(p.pcb.vias.values().all(through));
    }
}

#[test]
fn an_occupied_area_is_refused_with_what_is_there() {
    let mut p = channels(2);
    let ends = [("1", "P1"), ("2", "P2")];
    let at = Point::mm(14.0, 65.0);
    add(&mut p, "sheet0", "R99", "R_0603", at, &ends);
    // Across the feedback track of the new place.
    let foreign = p.pcb.tracks.len();
    let across = [Point::mm(9.8, 68.0), Point::mm(9.8, 66.0)];
    track(&mut p, "P3", &across);
    let mut e = Engine::in_memory(p);
    let mut ask = below(1);
    let found = plan(e.project(), &ask).unwrap();
    assert_eq!((found.ready, found.area_free), (false, Some(false)));
    let all = &found.collisions;
    assert!(has(all, "part", "fp_R99"), "{all:?}");
    assert!(has(all, "copper", &format!("t{foreign}")), "{all:?}");
    let why = refused(&mut e, ask.clone());
    assert!(why.contains("R99") && why.contains("not free"), "{why}");
    // Beside the board.
    ask.offset = Some(Point::mm(-12.0, -20.0));
    let why = refused(&mut e, ask.clone());
    assert!(why.contains("not be on the board"), "{why}");
    // A keep-out.
    let mut p = channels(2);
    let keepout = Region {
        id: "rgn1".into(),
        name: "antenna".into(),
        outline: vec![
            Point::mm(12.0, 64.0),
            Point::mm(16.0, 64.0),
            Point::mm(16.0, 68.0),
        ],
        layers: vec![],
        forbid: [RegionObject::Tracks, RegionObject::Components].into(),
        min_track_width: None,
        max_track_width: None,
    };
    p.pcb.regions.insert(keepout.id.clone(), keepout);
    let mut e = Engine::in_memory(p);
    let why = refused(&mut e, below(1));
    assert!(why.contains("antenna"), "{why}");
}

#[test]
fn a_second_run_finds_the_copper_of_the_first() {
    let mut e = Engine::in_memory(channels(2));
    done(&mut e, below(1));
    let why = refused(&mut e, below(1));
    assert!(why.contains("ClearRouting"), "{why}");
}

#[test]
fn one_undo_takes_everything_back() {
    let mut e = Engine::in_memory(channels(2));
    let before = e.project().pcb.clone();
    done(&mut e, below(1));
    assert_ne!(e.project().pcb, before);
    let revision = e.project().revision;
    assert!(e.undo(revision, &Actor::human()).accepted);
    assert_eq!(e.project().pcb, before);
}

#[test]
fn a_dry_run_says_the_same_and_writes_nothing() {
    let mut e = Engine::in_memory(channels(2));
    let before = e.project().clone();
    let mut ask = below(1);
    ask.dry_run = true;
    let r = copy(&mut e, ask);
    assert!(r.accepted && r.created.is_empty() && r.undo_ref.is_none());
    assert_eq!(e.project(), &before);
    let dry = *r.replication.unwrap();
    assert!(dry.dry_run && dry.ready, "{dry:?}");
    assert_eq!(dry.area_free, Some(true));
    let real = done(&mut e, below(1));
    assert_eq!((&dry.parts, &dry.nets), (&real.parts, &real.nets));
    let (dry, real) = (dry.drc.unwrap(), real.drc.unwrap());
    assert_eq!(dry.new_total, real.new_total);
    assert_eq!(dry.unrouted_after, real.unrouted_after);
    // Nothing the copy did not have at its source: no error that is not an open connection.
    let bad = |f: &&eak_validation::Finding| {
        f.severity == eak_validation::Severity::Error && f.rule_id != "DRC-004"
    };
    let bad: Vec<_> = dry.new.iter().filter(bad).collect();
    assert!(bad.is_empty(), "{bad:?}");
    // The matching alone needs no place.
    let mut ask = below(1);
    ask.offset = None;
    let found = plan(e.project(), &ask).unwrap();
    assert_eq!((found.mapping.len(), found.area_free), (4, None));
    let why = refused(&mut e, ask);
    assert!(why.contains("anchor"), "{why}");
}

#[test]
fn locked_parts_stay_and_only_what_is_included_is_copied() {
    let mut p = channels(2);
    p.pcb.footprints.get_mut("fp_U10").unwrap().locked = true;
    let mut e = Engine::in_memory(p);
    let why = refused(&mut e, below(1));
    assert!(why.contains("locked") && why.contains("U10"), "{why}");

    let mut p = channels(2);
    let (min, max) = (Point::mm(12.5, 84.0), Point::mm(15.5, 86.0));
    pour(&mut p, CopperLayer::Top, "GND", min, max);
    let text = PcbText {
        id: "txt1".into(),
        layer: DrawLayer::TopSilk,
        position: Point::mm(8.0, 88.5),
        text: "R1".into(),
        size: 1_000_000,
        stroke_width: 150_000,
        rotation: Rotation::R0,
    };
    p.pcb.texts.insert(text.id.clone(), text);
    let mut e = Engine::in_memory(p);
    // The parts first, without copper.
    let mut ask = below(1);
    ask.include = Some(vec![LayoutKind::Placement]);
    done(&mut e, ask.clone());
    assert_eq!(e.project().pcb.vias.len(), 2);
    // Then pour and text: the parts stand where they have to.
    ask.include = Some(vec![LayoutKind::Zones, LayoutKind::Silk]);
    let r = done(&mut e, ask);
    assert!(r.parts.iter().all(|x| !x.moves));
    let p = e.project();
    let copied = r.nets.iter().map(|n| n.zones).sum::<usize>();
    assert_eq!((copied, p.pcb.zones.len()), (1, 3));
    let first = Point::mm(12.5, 64.0);
    assert!(p.pcb.zones.values().any(|z| z.outline[0] == first));
    let mut texts = p.pcb.texts.values();
    assert!(texts.any(|t| t.text == "R41" && t.position == Point::mm(8.0, 68.5)));
}

/// A source part that somebody else moved after the plan was made (ADR-0125).
#[test]
fn a_plan_is_refused_when_the_source_changed_since() {
    let mut e = Engine::in_memory(channels(2));
    let made = e.project().revision;
    let send = |e: &mut Engine, name: &str, command: C, plan: Option<Plan>| {
        let request = CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::agent_in_session(name, name),
            command,
            approval: Some(Approval {
                approved_by: "test".into(),
                max_class: OperationClass::EngineeringImpacting,
                note: String::new(),
            }),
        };
        e.execute_planned(request, plan)
    };
    let away = C::MoveFootprint {
        footprint_id: "fp_C1".into(),
        position: Point::mm(20.0, 88.0),
        rotation: None,
        side: None,
    };
    assert!(send(&mut e, "a", away, None).accepted);
    let ask = C::ReplicateLayout(Box::new(below(1)));
    let r = send(&mut e, "b", ask, Some(Plan::at(made)));
    match r.error {
        Some(CommandError::Conflict { objects, .. }) => assert_eq!(objects[0].id, "fp_C1"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn four_channels_in_one_edit() {
    let mut e = Engine::in_memory(channels(4));
    let before = e.project().pcb.clone();
    let steps = (1..4).map(|k| C::ReplicateLayout(Box::new(below(k))));
    let batch = C::Batch {
        commands: steps.collect(),
        label: None,
        reject_if_new: vec!["DRC-002".into(), "DRC-003".into()],
    };
    let start = Instant::now();
    let r = exec(&mut e, batch);
    let took = start.elapsed();
    assert!(r.accepted, "{:?}", r.error);
    let _ = writeln!(std::io::stderr(), "three channels replicated in {took:?}");
    assert!(took.as_secs() < 120, "{took:?}");
    for k in 1..4 {
        feedback_joined(e.project(), k);
    }
    assert_eq!(e.project().pcb.tracks.len(), before.tracks.len() + 21);
    let revision = e.project().revision;
    assert!(e.undo(revision, &Actor::human()).accepted);
    assert_eq!(e.project().pcb, before);
}
