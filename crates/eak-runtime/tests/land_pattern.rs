//! A new land pattern that cannot work is refused by the engine; what is suspect or unknown is
//! said in the result (ADR-0103).

use eak_core::{builtin, ComponentDef, Project, Rating};
use eak_runtime::{Actor, Command, CommandRequest, CommandResponse, Engine};

fn upsert(e: &mut Engine, def: &ComponentDef) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command: Command::UpsertComponentDefinition {
            definition: Box::new(def.clone()),
        },
        approval: None,
    })
}

fn copy_of(id: &str) -> ComponentDef {
    let mut def = builtin::get(id).unwrap();
    def.id = "MINE".into();
    def
}

#[test]
fn wrong_land_patterns_do_not_enter_the_project() {
    let mut overlap = copy_of("R_0603");
    overlap.footprint.pads[1].position.x = overlap.footprint.pads[0].position.x;
    let mut small = copy_of("R_0603");
    small.footprint.courtyard_half_w = 100_000;
    let mut mirrored = copy_of("STM32F103CB_LQFP-48");
    for p in &mut mirrored.footprint.pads {
        p.position.x = -p.position.x;
    }
    let mut e = Engine::in_memory(Project::new("t"));
    for (def, words) in [
        (overlap, "overlap"),
        (small, "smaller than the pads"),
        (mirrored, "clockwise"),
    ] {
        let r = upsert(&mut e, &def);
        assert!(!r.accepted);
        let error = format!("{:?}", r.error);
        assert!(error.contains(words), "{error}");
        assert!(e.project().library.is_empty());
    }
}

#[test]
fn an_unreviewed_part_says_so_and_old_parts_stay_editable() {
    let mut e = Engine::in_memory(Project::new("t"));
    let mut def = copy_of("JST_PH_1x02_P2.00_THT");
    let r = upsert(&mut e, &def);
    assert!(r.accepted, "{:?}", r.error);
    let said = |r: &CommandResponse, w: &str| r.warnings.iter().any(|x| x.contains(w));
    assert!(said(&r, "UNVERIFIED"), "{:?}", r.warnings);
    assert!(said(&r, "not checked"), "{:?}", r.warnings);

    // A project made before this check may hold a pattern it refuses; a rating can still be added.
    let mut p = Project::new("old");
    def.footprint.courtyard_half_w = 100_000;
    p.library.insert(def.id.clone(), def.clone());
    let mut e = Engine::in_memory(p);
    def.ratings.push(Rating {
        name: "voltage".into(),
        value: 50.0,
        unit: "V".into(),
        source: "unverified".into(),
        verified: false,
    });
    let r = upsert(&mut e, &def);
    assert!(r.accepted, "{:?}", r.error);
    // A rating name no rule reads is pointed out.
    def.ratings[0].name = "rated voltage".into();
    let r = upsert(&mut e, &def);
    assert!(said(&r, "one of: voltage"), "{:?}", r.warnings);
    def.footprint.pads[0].size_x += 1000;
    assert!(!upsert(&mut e, &def).accepted);
}
