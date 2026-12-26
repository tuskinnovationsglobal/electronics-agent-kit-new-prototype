//! What the long tools cost on the measured board of about 650 parts, and that nobody waits for
//! them (ADR-0124). Slow without optimisation, so the benchmark workflow runs it:
//! `cargo test --release -p eak-bench --test long_calls -- --ignored --nocapture`.

use eak_harness::{handle, CallContext};
use eak_runtime::{store, Actor, Command, CommandRequest, Engine};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The board in a project folder, half of its tracks taken away so there is something to route.
fn project(name: &str, parked: usize) -> (PathBuf, Engine) {
    let root = std::env::temp_dir().join(format!("eak-{name}-{}", eak_core::new_id("t")));
    let dir = root.join("p.eak");
    drop(Engine::create(&dir, "Measured").unwrap());
    let mut p = eak_bench::big_board::build(parked);
    let mut n = 0;
    p.pcb.tracks.retain(|_, _| {
        n += 1;
        n % 2 == 0
    });
    let b = &p.pcb;
    println!(
        "{name}: {} parts ({parked} off the board), {} tracks, {} vias, {} zones",
        b.footprints.len(),
        b.tracks.len(),
        b.vias.len(),
        b.zones.len()
    );
    store::write_project(&dir, &p).unwrap();
    (root, Engine::open(&dir, false).unwrap())
}

fn call(e: &mut Engine, tool: &str, args: Value) -> (Value, Duration) {
    let mut ctx = CallContext::from_env();
    ctx.project = Default::default();
    let start = Instant::now();
    let v = handle(e, &ctx, "app", tool, &args);
    let took = start.elapsed();
    println!(
        "{tool} {args}: {:.2} s, cached {}",
        took.as_secs_f64(),
        v["cached"]
    );
    assert_eq!(v["ok"], true, "{v}");
    (v, took)
}

#[test]
#[ignore = "minutes without optimisation; run by the benchmark workflow"]
fn design_stage_is_quick_once_its_checks_are_known() {
    let (root, mut e) = project("stage", 150);
    let (first, took) = call(&mut e, "design_stage", json!({"max_seconds": 570}));
    assert!(first["result"]["partial"].is_null(), "{}", first["result"]);
    let (second, again) = call(&mut e, "design_stage", json!({}));
    assert_eq!(second["cached"], true);
    assert_eq!(second["result"]["gates"], first["result"]["gates"]);
    assert!(again < Duration::from_secs(5), "{again:?} after {took:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
#[ignore = "minutes without optimisation; run by the benchmark workflow"]
fn a_long_analysis_ends_in_time_and_nobody_waits_for_it() {
    let (root, mut e) = project("route", 0);
    let reader = e.reader();
    std::thread::scope(|s| {
        let long = s.spawn(|| {
            let mut view = reader.latest().unwrap();
            call(&mut view, "analyze_routing", json!({"max_seconds": 60}))
        });
        std::thread::sleep(Duration::from_secs(1));
        let mut view = reader.latest().unwrap();
        let (_, took) = call(&mut view, "project_info", json!({}));
        assert!(took < Duration::from_secs(2), "{took:?}");
        let start = Instant::now();
        let r = e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::human(),
            command: Command::AddRequirement {
                text: "while it runs".into(),
            },
            approval: None,
        });
        println!("an edit meanwhile: {:.2} s", start.elapsed().as_secs_f64());
        assert!(r.accepted, "{r:?}");
        assert!(!long.is_finished(), "the analysis was too short to tell");
        let (v, took) = long.join().unwrap();
        assert_eq!(v["result"]["revision"], json!(r.revision_before));
        println!("preview: {}", v["result"]["preview"]["time_limited"]);
        assert!(took < Duration::from_secs(90), "{took:?}");
    });
    let _ = std::fs::remove_dir_all(root);
}

#[test]
#[ignore = "minutes without optimisation; run by the benchmark workflow"]
fn a_check_out_of_time_says_what_it_did_not_cover() {
    let (root, mut e) = project("limit", 0);
    // Less than the time for the DRC of this board, more than for the others.
    let (v, took) = call(&mut e, "verify_routing", json!({"max_seconds": 1}));
    let r = &v["result"];
    if r["partial"] == json!(true) {
        assert_eq!(r["outcome"], "INCOMPLETE", "{r}");
        assert_eq!(r["errors"], Value::Null);
        assert_eq!(r["complete"], false);
        assert_eq!(r["not_covered"], json!(["verify_routing"]));
    } else {
        println!("finished within a second");
    }
    assert!(took < Duration::from_secs(20), "{took:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
#[ignore = "minutes without optimisation; run by the benchmark workflow"]
fn a_cancelled_job_ends_soon() {
    let (root, mut e) = project("cancel", 0);
    let id = "job_0123456789abcdef";
    let jobs = root
        .join("p.eak")
        .join(eak_harness::cache::DIR)
        .join("jobs");
    std::fs::create_dir_all(&jobs).unwrap();
    let mut ctx = CallContext::from_env();
    ctx.project = Default::default();
    ctx.job = Some(id.into());
    let cancel = jobs.join(format!("{id}.cancel"));
    let stop = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(1));
        std::fs::write(cancel, "true").unwrap();
    });
    let start = Instant::now();
    let args = json!({"max_seconds": 300});
    let v = handle(&mut e, &ctx, "app", "analyze_routing", &args);
    stop.join().unwrap();
    let took = start.elapsed();
    println!("cancelled after {:.2} s", took.as_secs_f64());
    assert!(took < Duration::from_secs(30), "{took:?}");
    assert_eq!(v["result"]["partial"], true, "{}", v["result"]);
    let _ = std::fs::remove_dir_all(root);
}
