//! ADR-0125: an edit planned at an older revision is accepted when nothing it rests on changed, and
//! otherwise refused with the objects that did; each actor undoes its own changes; library parts
//! merge.

use eak_core::{builtin, Point, Project};
use eak_engineering::board::holes;
use eak_engineering::clearance;
use eak_engineering::copper::{distance, object_class, obstacles, CopperItem};
use eak_runtime::command::Command;
use eak_runtime::conflict::Conflict;
use eak_runtime::engine::*;
use eak_runtime::{CommandError, OperationClass};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::Write;

fn who(name: &str) -> Actor {
    Actor::agent_in_session(name, &format!("session-{name}"))
}

fn send(e: &mut Engine, name: &str, command: Value, plan: Option<Plan>) -> CommandResponse {
    let command: Command = serde_json::from_value(command).unwrap();
    let request = CommandRequest {
        expected_revision: e.project().revision,
        actor: who(name),
        command,
        approval: Some(Approval {
            approved_by: "test".into(),
            max_class: OperationClass::Destructive,
            note: String::new(),
        }),
    };
    e.execute_planned(request, plan)
}

fn ok(e: &mut Engine, name: &str, command: Value) -> Vec<String> {
    let r = send(e, name, command.clone(), None);
    assert!(r.accepted, "{command}: {:?}", r.error);
    r.created
}

/// `command` planned at `revision`, which must be refused: the objects in its way.
fn conflicts(e: &mut Engine, name: &str, command: Value, revision: u64) -> Vec<Conflict> {
    let before = e.project().clone();
    let r = send(e, name, command.clone(), Some(Plan::at(revision)));
    assert_eq!(e.project(), &before);
    match r.error {
        Some(CommandError::Conflict {
            planned_at,
            actual,
            objects,
        }) => {
            assert_eq!((planned_at, actual), (revision, before.revision));
            objects
        }
        other => panic!("{command}: {other:?}"),
    }
}

fn accepted(e: &mut Engine, name: &str, command: Value, revision: u64) -> CommandResponse {
    let r = send(e, name, command.clone(), Some(Plan::at(revision)));
    assert!(r.accepted, "{command}: {:?}", r.error);
    r
}

fn mm(x: f64, y: f64) -> Value {
    json!(Point::mm(x, y))
}

fn track(net: &str, a: (f64, f64), b: (f64, f64)) -> Value {
    json!({"type": "AddTrack", "layer": "top", "net": net, "width": 250_000,
           "a": mm(a.0, a.1), "b": mm(b.0, b.1)})
}

fn via(net: &str, at: (f64, f64)) -> Value {
    json!({"type": "AddVia", "net": net, "position": mm(at.0, at.1),
           "drill": 300_000, "diameter": 600_000})
}

fn batch(steps: Vec<Value>) -> Value {
    json!({"type": "Batch", "commands": steps})
}

fn move_part(id: &str, at: (f64, f64)) -> Value {
    json!({"type": "MoveFootprint", "footprint_id": id, "position": mm(at.0, at.1)})
}

fn footprint(e: &Engine, refdes: &str) -> String {
    let mut all = e.project().pcb.footprints.values();
    let f = all.find(|f| f.refdes == refdes).unwrap();
    f.id.clone()
}

/// A 60 x 40 mm board with four resistors in a row at y = 35, each with two nets of its own
/// (`R1_1`, `R1_2`, ...).
fn board() -> Engine {
    let mut e = Engine::in_memory(Project::new("conflicts"));
    let corners = [(0.0, 0.0), (60.0, 0.0), (60.0, 40.0), (0.0, 40.0)];
    let points: Vec<Value> = corners.iter().map(|c| mm(c.0, c.1)).collect();
    ok(
        &mut e,
        "setup",
        json!({"type": "SetBoardOutline", "points": points}),
    );
    for k in 1..=4 {
        let place = json!({"type": "PlaceSymbol", "component_id": "R_0603",
                           "refdes": format!("R{k}"), "position": mm(50.8 * k as f64, 101.6)});
        let id = ok(&mut e, "setup", place)[0].clone();
        for pin in ["1", "2"] {
            let label = json!({"type": "LabelPin", "symbol_id": id, "pin": pin,
                               "name": format!("R{k}_{pin}")});
            ok(&mut e, "setup", label);
        }
    }
    ok(&mut e, "setup", json!({"type": "SyncSchematicToPcb"}));
    for k in 1..=4 {
        let id = footprint(&e, &format!("R{k}"));
        ok(&mut e, "setup", move_part(&id, (10.0 * k as f64, 35.0)));
    }
    e
}

/// The report's case: A plans a track, B adds a via on its path, A sends the track again with the
/// current revision filled in.
#[test]
fn a_track_planned_before_a_via_on_its_path_is_refused_and_names_the_via() {
    let mut e = board();
    let planned = e.project().revision;
    let id = ok(&mut e, "b", via("GND", (20.0, 10.0)))[0].clone();
    let line = track("SIG", (10.0, 10.0), (30.0, 10.0));
    let found = conflicts(&mut e, "a", line.clone(), planned);
    assert_eq!(found.len(), 1, "{found:?}");
    let c = &found[0];
    assert_eq!((c.kind.as_str(), &c.id), ("via", &id));
    assert_eq!(c.net.as_deref(), Some("GND"));
    assert_eq!(c.layer.as_deref(), Some("F.Cu"));
    assert_eq!(c.revision, planned + 1);
    assert_eq!(c.actor, who("b").label());
    assert!(c.why.contains("short between SIG and GND"), "{c}");
    let at = c.at.unwrap();
    assert!(at.dist(Point::mm(20.0, 10.0)) < 500_000.0, "{at:?}");
    // Reading the project again does not make the same copper fit.
    let read = Plan {
        made_at: planned,
        read_at: e.project().revision,
    };
    let r = send(&mut e, "a", line, Some(read));
    assert!(matches!(r.error, Some(CommandError::Conflict { .. })));
    // Round the via it does.
    accepted(
        &mut e,
        "a",
        track("SIG", (10.0, 12.0), (30.0, 12.0)),
        planned,
    );
}

/// Incident shape 1: a part is moved by somebody whose plan is older than its owner's move.
#[test]
fn a_part_its_owner_moved_since_is_not_moved_by_an_older_plan() {
    let mut e = board();
    let (r1, r2) = (footprint(&e, "R1"), footprint(&e, "R2"));
    let planned = e.project().revision;
    ok(&mut e, "owner", move_part(&r1, (12.0, 20.0)));
    let found = conflicts(&mut e, "a", move_part(&r1, (40.0, 20.0)), planned);
    assert_eq!(found[0].name.as_deref(), Some("R1"), "{found:?}");
    assert_eq!(found[0].actor, who("owner").label());
    // Another part may be moved, but not onto the place R1 has now.
    let found = conflicts(&mut e, "a", move_part(&r2, (12.0, 20.4)), planned);
    assert!(found.iter().any(|c| c.id == r1), "{found:?}");
    accepted(&mut e, "a", move_part(&r2, (40.0, 20.0)), planned);
}

/// Incident shape 2: tracks planned on an empty area where parts were placed since.
#[test]
fn tracks_planned_before_parts_were_placed_under_them_are_refused() {
    let mut e = board();
    let r3 = footprint(&e, "R3");
    let planned = e.project().revision;
    ok(&mut e, "b", move_part(&r3, (20.0, 10.0)));
    let steps = vec![
        track("SIG", (10.0, 10.0), (30.0, 10.0)),
        track("SIG2", (10.0, 20.0), (30.0, 20.0)),
    ];
    let found = conflicts(&mut e, "a", batch(steps.clone()), planned);
    assert!(found.iter().all(|c| c.id == r3), "{found:?}");
    assert_eq!(found[0].kind, "footprint");
    accepted(&mut e, "a", batch(steps[1..].to_vec()), planned);
}

/// A track that ends on a pad which has moved away connects nothing any more.
#[test]
fn a_track_to_a_pad_that_moved_away_is_refused() {
    let mut e = board();
    let r1 = footprint(&e, "R1");
    let pad = obstacles(e.project())
        .into_iter()
        .find(|i| i.object_id == r1 && i.net == "R1_1")
        .unwrap();
    let at = pad.shape.bbox().center();
    let end = (at.x as f64 / 1e6, at.y as f64 / 1e6);
    let planned = e.project().revision;
    ok(&mut e, "b", move_part(&r1, (50.0, 10.0)));
    let line = track("R1_1", (end.0, 25.0), end);
    let found = conflicts(&mut e, "a", line, planned);
    assert_eq!(found[0].id, r1, "{found:?}");
    assert!(found[0].why.contains("connects to"), "{found:?}");
}

/// Incident shape 3: a caller's own copper, laid after its plan was made, counts as well.
#[test]
fn own_stitching_vias_laid_since_stop_an_older_plan_too() {
    let mut e = board();
    let planned = e.project().revision;
    let vias = (1..=5)
        .map(|k| via("GND", (10.0 * k as f64, 15.0)))
        .collect();
    let ids = ok(&mut e, "a", batch(vias));
    let found = conflicts(
        &mut e,
        "a",
        track("SIG", (5.0, 15.0), (35.0, 15.0)),
        planned,
    );
    let hit: BTreeSet<&String> = found.iter().map(|c| &c.id).collect();
    assert_eq!(hit, ids[..3].iter().collect(), "{found:?}");
}

#[test]
fn drill_holes_and_keep_outs_added_since_are_respected() {
    let mut e = board();
    let planned = e.project().revision;
    ok(&mut e, "b", via("GND", (20.0, 10.0)));
    let area = [(40.0, 5.0), (50.0, 5.0), (50.0, 15.0), (40.0, 15.0)];
    let outline: Vec<Value> = area.iter().map(|c| mm(c.0, c.1)).collect();
    let region = json!({"type": "AddRegion", "name": "antenna", "outline": outline,
                        "forbid": ["tracks", "vias"]});
    ok(&mut e, "b", region);
    // The same net, so no copper rule: the drills would still run into each other.
    let found = conflicts(&mut e, "a", via("GND", (20.2, 10.0)), planned);
    assert!(found[0].why.contains("drill holes"), "{found:?}");
    let found = conflicts(
        &mut e,
        "a",
        track("SIG", (35.0, 10.0), (55.0, 10.0)),
        planned,
    );
    assert_eq!(found[0].kind, "region");
    assert!(found[0].why.contains("antenna"), "{found:?}");
}

#[test]
fn a_rule_changed_since_stops_copper_planned_to_the_old_one() {
    let mut e = board();
    let planned = e.project().revision;
    let current = |net: &str| json!({"type": "SetNetCurrent", "net": net, "amps": 4.0});
    ok(&mut e, "b", current("R1_1"));
    let of = |net: &str| track(net, (10.0, 10.0), (30.0, 10.0));
    let found = conflicts(&mut e, "a", of("R1_1"), planned);
    assert_eq!(found[0].kind, "rule", "{found:?}");
    accepted(&mut e, "a", of("R2_1"), planned);
}

#[test]
fn edits_that_do_not_touch_each_other_are_accepted_in_any_order() {
    let mut e = board();
    let planned = e.project().revision;
    for k in 0..5 {
        let y = 3.0 + 5.0 * k as f64;
        let name = ["a", "b", "c"][k % 3];
        let steps = vec![
            track(&format!("N{k}"), (5.0, y), (50.0, y)),
            via(&format!("N{k}"), (50.0, y)),
        ];
        let r = accepted(&mut e, name, batch(steps), planned);
        assert_eq!(r.revision_after, planned + 1 + k as u64);
    }
    assert_eq!(e.project().pcb.tracks.len(), 5);
    // Without a plan the strict check stands.
    let command = serde_json::from_value(track("N9", (5.0, 30.0), (9.0, 30.0))).unwrap();
    let r = e.execute(CommandRequest {
        expected_revision: planned,
        actor: Actor::human(),
        command,
        approval: None,
    });
    assert!(matches!(r.error, Some(CommandError::StaleRevision { .. })));
    // The same batch sent again after a lost answer is not laid twice.
    let steps = vec![track("N0", (5.0, 3.0), (50.0, 3.0))];
    let found = conflicts(&mut e, "a", batch(steps), planned);
    assert!(found[0].why.contains("already added"), "{found:?}");
    // Something that was added and undone again is not in the way.
    let planned = e.project().revision;
    ok(&mut e, "b", via("GND", (20.0, 28.0)));
    let now = e.project().revision;
    assert!(e.undo_own(now, &who("b")).accepted);
    accepted(
        &mut e,
        "a",
        track("SIG", (10.0, 28.0), (30.0, 28.0)),
        planned,
    );
}

// ---------------------------------------------------------------- the invariant

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % n
    }
    fn at(&mut self) -> (f64, f64) {
        (
            5.0 + self.below(500) as f64 / 10.0,
            5.0 + self.below(300) as f64 / 10.0,
        )
    }
    fn copper(&mut self, net: &str) -> Value {
        if self.below(3) == 0 {
            return via(net, self.at());
        }
        let mut t = track(net, self.at(), self.at());
        t["layer"] = json!(["top", "bottom"][self.below(2) as usize]);
        t
    }
}

/// Whether anything of `ours` is too close to anything of `theirs`: every pair, no short cuts.
fn collide(p: &Project, ours: &BTreeSet<String>, theirs: &BTreeSet<String>) -> bool {
    let of = |ids: &BTreeSet<String>| -> Vec<CopperItem> {
        let mut all = obstacles(p);
        all.retain(|i| ids.contains(&i.object_id));
        all
    };
    let c = &p.constraints;
    let (mine, others) = (of(ours), of(theirs));
    let copper = mine.iter().any(|a| {
        others.iter().any(|b| {
            let need = clearance::between(
                c,
                (&a.net, object_class(p, a)),
                (&b.net, object_class(p, b)),
                a.layer,
            );
            a.layer == b.layer && a.net != b.net && distance(&a.shape, &b.shape) < need - 1.0
        })
    });
    let all = holes(p);
    let drilled = all.iter().filter(|h| ours.contains(&h.object_id)).any(|a| {
        let near = |b: &&eak_engineering::board::Hole| {
            distance(&a.shape(), &b.shape()) < clearance::hole_to_hole(c) - 1.0
        };
        let mut b = all.iter().filter(|h| theirs.contains(&h.object_id));
        b.any(|h| near(&h))
    });
    copper || drilled
}

/// A plan is accepted exactly when its copper keeps its distance from everything changed since.
/// The answer is compared with a plain check of every pair on the board that would result.
#[test]
fn a_plan_is_accepted_only_when_its_geometry_fits_the_board_as_it_is_now() {
    let mut rng = Rng(125);
    let (mut fits, mut refused) = (0, 0);
    for _ in 0..250 {
        let mut e = board();
        let planned = e.project().revision;
        let steps: Vec<Value> = (0..1 + rng.below(3)).map(|_| rng.copper("MINE")).collect();
        let mut theirs = BTreeSet::new();
        for _ in 0..1 + rng.below(3) {
            let command = match rng.below(4) {
                0 => {
                    let id = footprint(&e, &format!("R{}", 1 + rng.below(4)));
                    theirs.insert(id.clone());
                    move_part(&id, rng.at())
                }
                _ => rng.copper("THEIRS"),
            };
            theirs.extend(ok(&mut e, "b", command));
        }
        let head = e.project().clone();
        // What the board would be, on a copy without a plan.
        let mut copy = Engine::in_memory(head.clone());
        let ours: BTreeSet<String> = ok(&mut copy, "a", batch(steps.clone()))
            .into_iter()
            .collect();
        let bad = collide(copy.project(), &ours, &theirs);
        let r = send(&mut e, "a", batch(steps.clone()), Some(Plan::at(planned)));
        assert_eq!(r.accepted, !bad, "{steps:?}: {:?}", r.error);
        if bad {
            assert_eq!(e.project(), &head);
            let Some(CommandError::Conflict { objects, .. }) = r.error else {
                panic!("{:?}", r.error);
            };
            assert!(
                objects.iter().all(|c| theirs.contains(&c.id)),
                "{objects:?}"
            );
            refused += 1;
        } else {
            fits += 1;
        }
    }
    assert!(fits > 20 && refused > 20, "{fits} fit, {refused} refused");
}

// ---------------------------------------------------------------- the schematic

fn wire(sheet: &str, a: (f64, f64), b: (f64, f64)) -> Value {
    json!({"type": "AddWire", "sheet_id": sheet, "a": mm(a.0, a.1), "b": mm(b.0, b.1)})
}

#[test]
fn schematic_edits_conflict_only_where_they_meet_on_one_sheet() {
    let mut e = Engine::in_memory(Project::new("sheets"));
    let mut sheet =
        |name: &str| ok(&mut e, "setup", json!({"type": "AddSheet", "name": name}))[0].clone();
    let (one, two) = (sheet("One"), sheet("Two"));
    let planned = e.project().revision;
    let ids = ok(&mut e, "b", wire(&one, (50.8, 50.8), (76.2, 50.8)));
    // The same place on the other sheet, and another place on the same sheet.
    accepted(
        &mut e,
        "a",
        wire(&two, (76.2, 50.8), (76.2, 101.6)),
        planned,
    );
    accepted(
        &mut e,
        "a",
        wire(&one, (50.8, 127.0), (76.2, 127.0)),
        planned,
    );
    // This one would join the net of b's wire.
    let found = conflicts(
        &mut e,
        "a",
        wire(&one, (76.2, 50.8), (76.2, 101.6)),
        planned,
    );
    assert_eq!((found.len(), &found[0].id), (1, &ids[0]), "{found:?}");
    assert_eq!(found[0].sheet_id.as_ref(), Some(&one));
    let label = json!({"type": "AddNetLabel", "sheet_id": one, "name": "SDA",
                       "position": mm(63.5, 50.8)});
    let found = conflicts(&mut e, "a", label.clone(), planned);
    assert_eq!(found[0].id, ids[0], "{found:?}");
    // With b's wire on the screen the label is meant.
    let now = e.project().revision;
    accepted(&mut e, "a", label, now);
}

#[test]
fn a_symbol_changed_since_is_a_conflict_and_its_neighbour_is_not() {
    let mut e = board();
    let id = |e: &Engine, refdes: &str| {
        let mut all = e.project().schematic.symbols.values();
        all.find(|s| s.refdes == refdes).unwrap().id.clone()
    };
    let (r1, r2) = (id(&e, "R1"), id(&e, "R2"));
    let value = |id: &str, v: &str| json!({"type": "SetSymbolValue", "symbol_id": id, "value": v});
    let planned = e.project().revision;
    ok(&mut e, "b", value(&r1, "47k"));
    let found = conflicts(&mut e, "a", value(&r1, "22k"), planned);
    assert_eq!(found[0].name.as_deref(), Some("R1"));
    accepted(&mut e, "a", value(&r2, "22k"), planned);
}

// ---------------------------------------------------------------- undo

fn undo(e: &mut Engine, name: &str) -> CommandResponse {
    let now = e.project().revision;
    e.undo_own(now, &who(name))
}

#[test]
fn undo_takes_back_the_callers_own_change_and_leaves_the_others() {
    let mut e = board();
    let mine = ok(&mut e, "a", track("SIG", (5.0, 5.0), (20.0, 5.0)))[0].clone();
    let before = e.project().revision;
    let theirs = ok(&mut e, "b", track("GND", (5.0, 10.0), (20.0, 10.0)))[0].clone();
    // An older revision is fine: a did nothing since.
    let r = e.undo_own(before, &who("a"));
    assert!(r.accepted, "{:?}", r.error);
    let tracks = &e.project().pcb.tracks;
    assert!(!tracks.contains_key(&mine) && tracks.contains_key(&theirs));
    // Sent a second time with that revision it would take back something else.
    let r = e.undo_own(before, &who("a"));
    assert!(matches!(r.error, Some(CommandError::StaleRevision { .. })));
    let r = undo(&mut e, "a");
    assert!(matches!(r.error, Some(CommandError::NothingTo(_))));
    // b cannot redo what a undid; a can.
    let now = e.project().revision;
    assert!(!e.redo_own(now, &who("b")).accepted);
    let r = e.redo_own(now, &who("a"));
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(e.project().pcb.tracks.len(), 2);
    // The editor's button still takes the latest change of anybody.
    let now = e.project().revision;
    assert!(e.undo(now, &Actor::human()).accepted);
    assert!(!e.project().pcb.tracks.contains_key(&mine));
}

#[test]
fn undo_is_refused_when_a_later_change_of_somebody_else_rests_on_it() {
    let mut e = board();
    let r1 = footprint(&e, "R1");
    ok(&mut e, "a", move_part(&r1, (20.0, 20.0)));
    ok(&mut e, "b", move_part(&r1, (25.0, 20.0)));
    let r = undo(&mut e, "a");
    let Some(CommandError::Conflict { objects, .. }) = r.error else {
        panic!("{:?}", r.error);
    };
    assert_eq!(objects[0].id, r1);
    assert_eq!(objects[0].actor, who("b").label());
    // What comes back must fit as well: b drew where a's track was.
    let mine = ok(&mut e, "a", track("SIG", (5.0, 5.0), (20.0, 5.0)))[0].clone();
    ok(
        &mut e,
        "a",
        json!({"type": "DeleteTrack", "track_id": mine}),
    );
    let theirs = ok(&mut e, "b", via("GND", (10.0, 5.0)))[0].clone();
    let r = undo(&mut e, "a");
    let Some(CommandError::Conflict { objects, .. }) = r.error else {
        panic!("{:?}", r.error);
    };
    assert_eq!(objects[0].id, theirs);
}

#[test]
fn undo_of_a_rule_keeps_the_rules_others_set_since_and_survives_a_restart() {
    let dir = std::env::temp_dir().join(format!("eak-conflicts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut e = Engine::create(&dir, "undo").unwrap();
    let amps = |net: &str, amps: f64| json!({"type": "SetNetCurrent", "net": net, "amps": amps});
    ok(&mut e, "a", amps("VIN", 1.0));
    ok(&mut e, "b", amps("VOUT", 2.0));
    drop(e);
    let mut e = Engine::open(&dir, false).unwrap();
    let r = undo(&mut e, "a");
    assert!(r.accepted, "{:?}", r.error);
    let left = json!(e.project().constraints.net_currents_a);
    assert_eq!(left, json!({"VOUT": 2.0}));
    // An earlier revision is worked out with the change that was undone, not the latest one.
    let earlier = |e: &Engine, r: u64| json!(e.project_at(r).unwrap().constraints.net_currents_a);
    assert_eq!(earlier(&e, 2), json!({"VIN": 1.0, "VOUT": 2.0}));
    assert_eq!(earlier(&e, 1), json!({"VIN": 1.0}));
    // The journal says who undid what, and a restart reads it the same way.
    let journal = eak_runtime::store::read_journal(&dir);
    let last = journal
        .iter()
        .rev()
        .find(|x| x.target_op.is_some())
        .unwrap();
    assert_eq!(last.actor, who("a").label());
    let first = journal
        .iter()
        .find(|x| x.command == "SetNetCurrent")
        .unwrap();
    assert_eq!(last.target_op.as_ref(), Some(&first.op_id));
    drop(e);
    let mut e = Engine::open(&dir, false).unwrap();
    let r = undo(&mut e, "b");
    assert!(r.accepted, "{:?}", r.error);
    assert!(e.project().constraints.net_currents_a.is_empty());
    let now = e.project().revision;
    assert!(e.redo_own(now, &who("a")).accepted);
    let left = json!(e.project().constraints.net_currents_a);
    assert_eq!(left, json!({"VIN": 1.0}));
    drop(e);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------- library

#[test]
fn library_parts_merge_and_a_name_taken_since_is_a_conflict() {
    let mut e = board();
    let part = |id: &str, name: &str| {
        let mut def = builtin::get("R_0603").unwrap();
        def.id = id.into();
        def.name = name.into();
        json!({"type": "UpsertComponentDefinition", "definition": def})
    };
    let planned = e.project().revision;
    let mut import = |name: &str, command: Value| {
        let command = serde_json::from_value(command).unwrap();
        e.execute(CommandRequest {
            expected_revision: planned,
            actor: who(name),
            command,
            approval: Some(Approval {
                approved_by: "test".into(),
                max_class: OperationClass::EngineeringImpacting,
                note: String::new(),
            }),
        })
    };
    // Two agents import in turns, both from the revision they first read.
    for k in 0..3 {
        for name in ["a", "b"] {
            let r = import(name, part(&format!("X_{name}{k}"), "test part"));
            assert!(r.accepted, "{:?}", r.error);
        }
    }
    let r = import("b", part("X_a0", "another part"));
    let Some(CommandError::Conflict { objects, .. }) = r.error else {
        panic!("{:?}", r.error);
    };
    assert_eq!(objects[0].kind, "part");
    assert_eq!(objects[0].id, "X_a0");
    assert_eq!(objects[0].actor, who("a").label());
    // A part does not stand in the way of a board edit either.
    accepted(&mut e, "a", track("SIG", (5.0, 5.0), (20.0, 5.0)), planned);
}

// ---------------------------------------------------------------- size

/// About 650 parts, 4000 tracks and 100 zones, with a batch of 1000 tracks laid since the plan.
#[test]
fn a_large_board_is_compared_quickly() {
    let small = board();
    let mut p = small.project().clone();
    let symbol = p.schematic.symbols.values().next().unwrap().clone();
    let part = p.pcb.footprints[&footprint(&small, "R1")].clone();
    for k in 0..646_i64 {
        let (mut s, mut f) = (symbol.clone(), part.clone());
        s.id = format!("sym-{k}");
        s.refdes = format!("R{}", 100 + k);
        s.position = Point::mm(50.8 * (k % 40) as f64, 200.0 + 50.8 * (k / 40) as f64);
        f.id = format!("fp-{k}");
        f.symbol_id = s.id.clone();
        f.refdes = s.refdes.clone();
        f.position = Point::mm(100.0 + 3.0 * (k % 40) as f64, 3.0 * (k / 40) as f64);
        p.schematic.symbols.insert(s.id.clone(), s);
        p.pcb.footprints.insert(f.id.clone(), f);
    }
    let mut e = Engine::in_memory(p);
    let rows = |from: usize, count: usize, net: &str| -> Value {
        let line = |k: usize| {
            let (x, y) = ((k % 50) as f64, 60.0 + 0.6 * (k / 50) as f64);
            track(net, (x, y), (x + 0.4, y))
        };
        batch((from..from + count).map(line).collect())
    };
    for k in 0..4 {
        ok(&mut e, "setup", rows(1000 * k, 1000, "OLD"));
    }
    let zone = |k: usize| {
        let (x, y) = (200.0 + 6.0 * (k % 10) as f64, 6.0 * (k / 10) as f64);
        let square = [(x, y), (x + 5.0, y), (x + 5.0, y + 5.0), (x, y + 5.0)];
        let outline: Vec<Value> = square.iter().map(|c| mm(c.0, c.1)).collect();
        json!({"type": "AddZone", "layer": "bottom", "net": "GND", "outline": outline})
    };
    ok(&mut e, "setup", batch((0..100).map(zone).collect()));
    let planned = e.project().revision;
    ok(&mut e, "b", rows(5000, 1000, "THEIRS"));
    let run = |e: &mut Engine, from: usize, plan: Option<Plan>| {
        let start = std::time::Instant::now();
        let r = send(e, "a", rows(from, 500, "MINE"), plan);
        assert!(r.accepted, "{:?}", r.error);
        start.elapsed()
    };
    let compared = run(&mut e, 7000, Some(Plan::at(planned)));
    let plain = run(&mut e, 8000, None);
    let start = std::time::Instant::now();
    let found = conflicts(&mut e, "a", rows(5000, 500, "MINE"), planned);
    let refused = start.elapsed();
    assert!(found.len() >= 500, "{}", found.len());
    let mut log = std::io::stderr();
    let _ = writeln!(
        log,
        "500 tracks on a large board: {plain:?} without a plan, {compared:?} compared with 1000 newer tracks, {refused:?} refused"
    );
    assert!(compared.as_secs() < 10 && refused.as_secs() < 10);
}
