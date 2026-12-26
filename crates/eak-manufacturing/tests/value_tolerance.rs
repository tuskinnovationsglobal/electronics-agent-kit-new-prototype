//! The tolerance of a value reaches the parts list (ADR-0130).

use eak_core::{Point, Project, Rating};
use eak_manufacturing::{bom, bom_csv};
use eak_runtime::{Actor, Command, CommandRequest, Engine};

fn board(values: &[&str]) -> Project {
    let mut e = Engine::in_memory(Project::new("tolerance"));
    for (i, value) in values.iter().enumerate() {
        let r = e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::human(),
            command: Command::PlaceSymbol {
                sheet_id: None,
                component_id: "R_0603".into(),
                position: Point::mm(40.0 + 20.0 * i as f64, 60.0),
                rotation: Default::default(),
                refdes: None,
                value: Some(value.to_string()),
                mirror: false,
                no_connects: vec![],
            },
            approval: None,
        });
        assert!(r.accepted, "{:?}", r.error);
    }
    e.project().clone()
}

#[test]
fn parts_of_another_tolerance_are_another_line() {
    let mut p = board(&["10k 1%", "10k 1%", "10k"]);
    let lines = bom::build(&p, &[]);
    let rows: Vec<(&str, usize)> = lines
        .iter()
        .map(|l| (l.value.as_str(), l.quantity))
        .collect();
    assert_eq!(rows, [("10k", 1), ("10k 1%", 2)]);
    assert!(bom_csv(&p).contains("\"10k 1%\",\"R1,R2\""));

    // A library part that is not as good as the circuit asks is named.
    let asks = |p: &Project| {
        let lines = bom::build(p, &[]);
        let mut issues = lines.iter().flat_map(|l| &l.issues);
        issues.any(|i| i.contains("asks for 1%"))
    };
    assert!(!asks(&p));
    let ratings = &mut p.library.get_mut("R_0603").unwrap().ratings;
    ratings.retain(|r| r.name != "tolerance");
    ratings.push(Rating {
        name: "tolerance".into(),
        value: 5.0,
        unit: "%".into(),
        source: "test".into(),
        verified: false,
    });
    assert!(asks(&p));
}
