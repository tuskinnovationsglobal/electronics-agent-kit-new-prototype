//! `eak-bench`: run the routing benchmark. See `docs/qa/ROUTING_BENCHMARK.md`.

use eak_bench::boards::{self, Board, Set};
use eak_bench::report::{self, Results, RESULTS_VERSION};
use eak_bench::score::{run_case, CaseResult, Mode, Status};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const USAGE: &str = "\
eak-bench list
eak-bench run [--set tuning|held-out|all] [--board NAME]... [--skip NAME]...
              [--mode given|autoplace|both] [--jobs N] [--out DIR] [--baseline FILE] [--export]
eak-bench report RESULTS.json [--baseline FILE]
eak-bench schematics DIR
eak-bench power DIR

`run` uses the tuning set unless told otherwise. It exits with 1 on a crash, a board that does
not build, or a new kind of inconsistency; never on a low score or a timeout.";

struct Options {
    set: Option<Set>,
    boards: Vec<String>,
    skip: Vec<String>,
    modes: Vec<Mode>,
    jobs: usize,
    out: PathBuf,
    baseline: Option<PathBuf>,
    export: bool,
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        set: Some(Set::Tuning),
        boards: vec![],
        skip: vec![],
        modes: Mode::BOTH.to_vec(),
        jobs: 1,
        out: PathBuf::from("target/eak-bench"),
        baseline: None,
        export: false,
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if flag == "--export" {
            o.export = true;
            continue;
        }
        let value = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match (flag.as_str(), value.as_str()) {
            ("--set", "tuning") => o.set = Some(Set::Tuning),
            ("--set", "held-out") => o.set = Some(Set::HeldOut),
            ("--set", "all") => o.set = None,
            ("--board", name) => o.boards.push(name.into()),
            ("--skip", name) => o.skip.push(name.into()),
            ("--mode", "given") => o.modes = vec![Mode::Given],
            ("--mode", "autoplace") => o.modes = vec![Mode::Autoplace],
            ("--mode", "both") => o.modes = Mode::BOTH.to_vec(),
            ("--jobs", n) => o.jobs = n.parse().map_err(|_| format!("--jobs {n}"))?,
            ("--out", dir) => o.out = dir.into(),
            ("--baseline", file) => o.baseline = Some(file.into()),
            _ => return Err(format!("unknown option: {flag} {value}")),
        }
    }
    Ok(o)
}

/// Write through a temporary file, so a killed process never leaves half a result.
fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    let part = path.with_extension("part");
    std::fs::write(&part, text + "\n")
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn read_case(path: &Path) -> Option<CaseResult> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Child process: `case BOARD MODE RESULT_FILE [EXPORT_DIR]`.
fn case_command(args: &[String]) -> Result<(), String> {
    let [name, mode, file, export @ ..] = args else {
        return Err("case BOARD MODE RESULT_FILE [EXPORT_DIR]".into());
    };
    let board = boards::get(name).ok_or_else(|| format!("no board {name}"))?;
    let mode = if mode == Mode::Given.label() {
        Mode::Given
    } else {
        Mode::Autoplace
    };
    let file = Path::new(file);
    // The case's log says where the time goes.
    static BEGUN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    BEGUN.get_or_init(Instant::now);
    eak_engineering::router::on_progress(|line| {
        let at = BEGUN.get().map_or(0.0, |t| t.elapsed().as_secs_f64());
        eprintln!("{at:8.1} s  {line}");
    });
    let (result, project) = run_case(&board, mode, |so_far| {
        if let Err(e) = write_json(file, so_far) {
            eprintln!("{e}");
        }
    });
    write_json(file, &result)?;
    if let (Some(dir), Some(p)) = (export.first(), project) {
        eak_bench::export::write(Path::new(dir), &p, &board.script())?;
    }
    Ok(())
}

/// Run one case in its own process: a panic, an abort or a hang there costs only that case.
fn supervise(o: &Options, board: &Board, mode: Mode) -> CaseResult {
    let tag = format!("{}-{}", board.name, mode.label());
    let file = o.out.join("cases").join(format!("{tag}.json"));
    let log = o.out.join("cases").join(format!("{tag}.log"));
    let _ = std::fs::remove_file(&file);
    let failed = |why: String| CaseResult::empty(board, mode, Status::Crash, &why);
    let stderr = match std::fs::File::create(&log) {
        Ok(f) => f,
        Err(e) => return failed(format!("{}: {e}", log.display())),
    };
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return failed(format!("own executable not found: {e}")),
    };
    let mut command = Command::new(exe);
    command.args(["case", board.name, mode.label()]).arg(&file);
    if o.export {
        command.arg(o.out.join("export").join(board.set.label()).join(&tag));
    }
    let started = Instant::now();
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return failed(format!("could not start the case: {e}")),
    };
    let budget = Duration::from_secs(board.budget_s);
    let exit = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < budget => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Err(e) => return failed(format!("lost the case process: {e}")),
        }
    };
    let written = read_case(&file);
    match exit {
        Some(status) if status.success() => {
            written.unwrap_or_else(|| failed("the case wrote no result".into()))
        }
        Some(status) => {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            let lines: Vec<&str> = text.lines().take(6).collect();
            let why = format!("{status}: {}", lines.join(" / "));
            let mut r = written.unwrap_or_else(|| failed(String::new()));
            r.status = Status::Crash;
            r.detail = why;
            r
        }
        // The case may have been scored already and only its export cut short.
        None => {
            let limit = format!("stopped after its {} s budget", board.budget_s);
            let mut r = written.unwrap_or_else(|| failed(String::new()));
            if r.status != Status::Ok {
                r.status = Status::Timeout;
                r.detail = limit;
            }
            r
        }
    }
}

fn run(o: &Options) -> Result<bool, String> {
    let mut cases: Vec<(Board, Mode)> = vec![];
    for name in o.boards.iter().chain(&o.skip) {
        boards::get(name).ok_or_else(|| format!("no board {name} (see `eak-bench list`)"))?;
    }
    for mode in &o.modes {
        for board in boards::all() {
            let chosen = if o.boards.is_empty() {
                o.set.is_none_or(|s| s == board.set)
            } else {
                o.boards.iter().any(|n| n == board.name)
            };
            if chosen && !o.skip.iter().any(|n| n == board.name) {
                cases.push((board, *mode));
            }
        }
    }
    // Longest budgets first, so the big boards do not queue up at the end.
    cases.sort_by_key(|(b, m)| (std::cmp::Reverse(b.budget_s), b.name, *m));
    let dir = o.out.join("cases");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;

    let next = Mutex::new(cases.iter());
    let done = Mutex::new(Vec::<CaseResult>::new());
    let take = || next.lock().ok().and_then(|mut i| i.next());
    std::thread::scope(|scope| {
        for _ in 0..o.jobs.max(1) {
            scope.spawn(|| {
                while let Some((board, mode)) = take() {
                    let started = Instant::now();
                    let r = supervise(o, board, *mode);
                    eprintln!(
                        "{:<20} {:<9} {:?} {}/{} routed, {:.1} s",
                        r.board,
                        r.mode.label(),
                        r.status,
                        r.routed,
                        r.connections,
                        started.elapsed().as_secs_f64()
                    );
                    if let Ok(mut d) = done.lock() {
                        d.push(r);
                    }
                }
            });
        }
    });
    let mut measured = done.into_inner().map_err(|e| e.to_string())?;
    let order: Vec<&str> = boards::all().iter().map(|b| b.name).collect();
    measured.sort_by_key(|r| (order.iter().position(|n| *n == r.board), r.mode));
    let results = Results {
        version: RESULTS_VERSION,
        commit: std::env::var("GITHUB_SHA").unwrap_or_default(),
        cases: measured,
    };
    write_json(&o.out.join("results.json"), &results)?;
    let baseline = o.baseline.as_deref().and_then(load_baseline);
    let table = report::markdown(&results, baseline.as_ref());
    std::fs::write(o.out.join("results.md"), &table).map_err(|e| e.to_string())?;
    println!("{table}");
    let problems = report::gate(&results, baseline.as_ref());
    for p in &problems {
        eprintln!("FAIL {p}");
    }
    Ok(problems.is_empty())
}

/// A missing or older baseline only means there is nothing to compare with.
fn load_baseline(path: &Path) -> Option<Results> {
    match Results::read(path) {
        Ok(r) => Some(r),
        Err(e) => {
            eprintln!("no baseline: {e}");
            None
        }
    }
}

fn dispatch(args: &[String]) -> Result<bool, String> {
    let (command, rest) = args.split_first().ok_or(USAGE)?;
    match command.as_str() {
        "list" => {
            for b in boards::all() {
                println!(
                    "{:<20} {:<9} {} {}",
                    b.name,
                    b.set.label(),
                    b.level,
                    b.summary
                );
            }
            Ok(true)
        }
        "run" => run(&parse(rest)?),
        "case" => case_command(rest).map(|()| true),
        "report" => {
            let (file, options) = rest.split_first().ok_or(USAGE)?;
            let results = Results::read(Path::new(file))?;
            let baseline = parse(options)?.baseline;
            let baseline = baseline.as_deref().and_then(load_baseline);
            println!("{}", report::markdown(&results, baseline.as_ref()));
            Ok(true)
        }
        "schematics" => {
            let dir = rest.first().ok_or(USAGE)?;
            eak_bench::schematics::write(Path::new(dir)).map(|()| true)
        }
        "power" => {
            let dir = rest.first().ok_or(USAGE)?;
            eak_bench::power_boards::write(Path::new(dir)).map(|()| true)
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
