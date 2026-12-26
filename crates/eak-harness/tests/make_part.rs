//! `make_part` (ADR-0103): a package name and a pin table become a usable library part.

use eak_core::Project;
use eak_harness::{handle, CallContext};
use eak_runtime::Engine;
use serde_json::{json, Value};

fn call(engine: &mut Engine, tool: &str, args: Value) -> Value {
    handle(engine, &CallContext::from_env(), "direct", tool, &args)
}

fn regulator(revision: u64) -> Value {
    let pin = |n: &str, name: &str, t: &str| json!({"number": n, "name": name, "type": t});
    json!({
        "expected_revision": revision, "component_id": "REG_X", "category": "Power",
        "package": {"name": "DFN-6 3x3 P0.65 EP1.6x2"},
        "pins": [
            pin("1", "IN", "power_in"), pin("2", "GND", "power_in"), pin("3", "EN", "input"),
            pin("4", "FB", "input"), pin("5", "NC", "no_connect"), pin("6", "OUT", "power_out"),
            pin("7", "EP", "passive")
        ],
        "ratings": [{"name": "vin max", "value": 5.5, "unit": "V"}]
    })
}

#[test]
fn a_part_is_made_and_its_assumptions_are_reported() {
    let mut e = Engine::in_memory(Project::new("t"));
    let revision = e.project().revision;
    let v = call(&mut e, "make_part", regulator(revision));
    assert_eq!(v["ok"], json!(true), "{v}");
    assert_eq!(
        v["result"]["part"]["thermal_vias"]["pad"],
        json!("7"),
        "{v}"
    );
    assert!(!v["result"]["part"]["assumptions"]
        .as_array()
        .unwrap()
        .is_empty());
    // The rating has a name no rule reads.
    assert!(v.to_string().contains("input_voltage_max"), "{v}");
    let def = &e.project().library["REG_X"];
    assert!(def.provenance.starts_with("unverified"));
    assert_eq!(def.footprint.pads.len(), 7);

    let again = call(&mut e, "make_part", regulator(revision + 1));
    assert!(again.to_string().contains("exists"), "{again}");
}

/// Regression: an import was refused because another agent had imported a part meanwhile.
#[test]
fn parts_made_in_turns_merge_and_a_name_taken_since_is_a_conflict() {
    let mut e = Engine::in_memory(Project::new("t"));
    let start = e.project().revision;
    let made = call(&mut e, "make_part", regulator(start));
    assert_eq!(made["ok"], json!(true), "{made}");
    let mut other = regulator(start);
    other["component_id"] = json!("REG_Y");
    let made = call(&mut e, "make_part", other);
    assert_eq!(made["ok"], json!(true), "{made}");
    assert_eq!(e.project().revision, start + 2);
    let taken = call(&mut e, "make_part", regulator(start));
    assert_eq!(taken["error"]["code"], json!("conflict"), "{taken}");
    let part = &taken["error"]["details"]["conflicts"][0];
    assert_eq!(part["id"], json!("REG_X"));
    assert_eq!(part["revision"], json!(start + 1));
}

#[test]
fn what_is_missing_is_named_and_nothing_changes() {
    let mut e = Engine::in_memory(Project::new("t"));
    let revision = e.project().revision;
    for (field, value, want) in [
        ("package", json!({"name": "DFN-6 3x3 P0.65"}), "exposed pad"),
        ("package", json!({"name": "FOO-6"}), "Known names"),
        (
            "package",
            json!({"name": "DFN-8 3x3 P0.5 EP1.6x2"}),
            "pads without a pin: 8",
        ),
        ("pins", json!([]), "list every pin"),
        ("pin_source", json!("engineer-verified"), "cannot be marked"),
        ("pads", json!([]), "unknown field"),
    ] {
        let mut args = regulator(revision);
        args[field] = value;
        let v = call(&mut e, "make_part", args);
        assert_eq!(v["ok"], json!(false), "{field}");
        assert!(v.to_string().contains(want), "{want}: {v}");
    }
    assert_eq!(e.project().revision, revision);
}

/// A shield can is drawn as a ring, so parts can stand inside it (ADR-0121).
#[test]
fn a_shield_can_is_a_ring_with_a_clear_height() {
    let mut e = Engine::in_memory(Project::new("t"));
    let can = |revision: u64, name: &str, id: &str| {
        json!({
            "expected_revision": revision, "component_id": id, "category": "Mechanical",
            "package": {"name": name},
            "pins": [{"number": "1", "name": "SHIELD", "type": "passive", "pads": ["1", "2", "3", "4"]}],
        })
    };
    let revision = e.project().revision;
    let v = call(
        &mut e,
        "make_part",
        can(revision, "SHIELD-20x15 W1 H6 C5.8", "CAN_A"),
    );
    assert_eq!(v["ok"], json!(true), "{v}");
    let f = &e.project().library["CAN_A"].footprint;
    assert_eq!(f.courtyard[0].holes.len(), 1);
    assert_eq!(
        f.body_cavity.as_ref().unwrap().clear_height,
        Some(5_800_000)
    );
    let v = call(
        &mut e,
        "make_part",
        can(revision + 1, "SHIELD-20x15 W1 H6", "CAN_B"),
    );
    assert!(v.to_string().contains("stays UNKNOWN"), "{v}");
    let v = call(
        &mut e,
        "make_part",
        can(revision + 2, "SHIELD-20x15 H6", "CAN_C"),
    );
    assert!(v.to_string().contains("wall land"), "{v}");
}
