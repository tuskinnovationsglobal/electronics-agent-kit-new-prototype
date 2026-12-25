//! ADR-0068 (M8.7): a fabrication profile is checked before it is used, and a DFM report names
//! the exact profile by hash. A malformed profile leaves every DFM rule UNKNOWN, never a pass.

use eak_core::Project;
use eak_validation::{dfm, CheckState};

#[test]
fn the_built_in_profile_is_usable_and_named_by_hash() {
    let fab = dfm::fabricator_standard();
    assert_eq!(fab.problems(), Vec::<String>::new());
    assert!(!fab.verified, "transcribed values are never verified");
    let hash = fab.sha256();
    assert_eq!(hash.len(), 64);
    let r = dfm::run(&Project::new("fab"), &fab);
    assert!(
        r.limitations.iter().any(|l| l.contains(&hash)),
        "{:?}",
        r.limitations
    );
    // Any change to a limit changes the hash.
    let mut other = fab.clone();
    other.min_drill_mm = 0.2;
    assert_ne!(other.sha256(), hash);
}

#[test]
fn a_malformed_profile_checks_nothing() {
    let mut fab = dfm::fabricator_standard();
    fab.min_drill_mm = 7.0; // above max_drill_mm
    fab.min_clearance_mm = f64::NAN;
    fab.source_url.clear();
    let problems = fab.problems().join("\n");
    assert!(
        problems.contains("drill: minimum 7 is above maximum"),
        "{problems}"
    );
    assert!(
        problems.contains("min_clearance_mm must be a positive number"),
        "{problems}"
    );
    assert!(problems.contains("source_url is empty"), "{problems}");
    let r = dfm::run(&Project::new("fab"), &fab);
    for rule in &r.rules {
        let state = r.state_of(&rule.id);
        assert!(
            matches!(state, CheckState::Unknown | CheckState::Fail),
            "{} is {state:?}",
            rule.id
        );
    }
    assert!(!r.overall.certifies());
}
