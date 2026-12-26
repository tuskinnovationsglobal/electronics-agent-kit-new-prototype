//! Long calls as jobs (ADR-0124). A long tool blocks until it has its result, as every tool does.
//! With `wait_s` it answers after that time at the latest: with the result, or with a `job_id` for
//! [`STATUS`] and [`CANCEL`].
//!
//! The worker of a job is one more client of the harness: it makes the same call and keeps the
//! answer in `jobs/` of the project's [cache folder](crate::cache), so a job runs in the app or beside it like any call, and
//! any process can ask about it. The worker is a thread of a server that lives on (`eak mcp`), and
//! a process of its own when the caller is a one-shot `eak`.

use crate::context::CallContext;
use crate::tools::{envelope_error, fail, props, str_schema, Category, ErrorCode, Fail};
use eak_core::budget::Budget;
use eak_runtime::store::{self, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub const STATUS: &str = "job_status";
pub const CANCEL: &str = "job_cancel";
/// The longest `wait_s`.
pub(crate) const MAX_WAIT: u64 = 570;
const KEPT: usize = 50;
const KEPT_FOR: Duration = Duration::from_secs(24 * 3600);

/// Set by a server that outlives the call: its jobs run on its own threads.
static LIVES_ON: AtomicBool = AtomicBool::new(false);

pub(crate) fn this_process_lives_on() {
    LIVES_ON.store(true, Ordering::Relaxed);
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    id: String,
    tool: String,
    args: Value,
    context: CallContext,
    pid: u32,
    started_ms: u64,
}

/// The files of one job.
struct Job {
    base: PathBuf,
}

impl Job {
    /// `None` for an id that is no job id: it becomes part of a path.
    fn of(project_id: &str, id: &str) -> Option<Job> {
        let hex = id.strip_prefix("job_")?;
        let valid = hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit());
        let base = folder(project_id).filter(|_| valid)?.join(id);
        Some(Job { base })
    }

    fn file(&self, what: &str) -> PathBuf {
        self.base.with_extension(what)
    }

    fn read(&self, what: &str) -> Option<Value> {
        let text = std::fs::read_to_string(self.file(what)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn record(&self) -> Option<Record> {
        serde_json::from_value(self.read("json")?).ok()
    }

    fn write(&self, what: &str, v: &impl Serialize) -> std::io::Result<()> {
        store::atomic_write(&self.file(what), &serde_json::to_vec(v)?)
    }
}

fn folder(project_id: &str) -> Option<PathBuf> {
    crate::cache::home(project_id).map(|d| d.join("jobs"))
}

/// Remove the jobs nobody asks about any more.
fn trim(dir: &Path) {
    let Ok(list) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = list
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    let mut jobs = std::collections::BTreeSet::new();
    for (at, path) in files {
        jobs.insert(path.file_stem().map(|s| s.to_os_string()));
        if jobs.len() > KEPT || at.elapsed().is_ok_and(|age| age > KEPT_FOR) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Run `tool` as a job and wait for it `wait` seconds.
pub(crate) fn start(ctx: &CallContext, tool: &str, args: &Value, wait: u64) -> Value {
    let refuse = |code: ErrorCode, why: String| envelope_error(tool, ctx, code, &why, Value::Null);
    let project = ctx.project.dir.clone().filter(|d| d.is_absolute());
    let known = project.and_then(|d| Some((crate::cache::project_id(&d)?, d)));
    let Some((project_id, project)) = known else {
        // The plain call says best what is wrong with the project.
        return crate::route::invoke(ctx, tool, args);
    };
    let id = eak_core::new_id("job");
    let (Some(jobs), Some(job)) = (folder(&project_id), Job::of(&project_id, &id)) else {
        let why = "there is no local data folder to keep a job in; call without wait_s";
        return refuse(ErrorCode::Storage, why.into());
    };
    let mut record = Record {
        id: id.clone(),
        tool: tool.into(),
        args: args.clone(),
        context: ctx.clone(),
        pid: std::process::id(),
        started_ms: now_ms() as u64,
    };
    let ready = std::fs::create_dir_all(&jobs).and_then(|()| job.write("json", &record));
    if let Err(e) = ready {
        return refuse(ErrorCode::Storage, format!("the job cannot be kept: {e}"));
    }
    trim(&jobs);
    if LIVES_ON.load(Ordering::Relaxed) {
        let (project, id) = (project.clone(), id.clone());
        std::thread::spawn(move || run(&project, &id));
    } else {
        match spawn(&project, &id) {
            Ok(pid) => {
                record.pid = pid;
                let _ = job.write("json", &record);
            }
            Err(e) => {
                return refuse(ErrorCode::Internal, format!("the job did not start: {e}"));
            }
        }
    }
    if let Some(answer) = wait_for(&job, wait) {
        return answer;
    }
    let status = json!({"job_id": id, "wait_s": 60});
    json!({
        "ok": true,
        "tool": tool,
        "category": crate::tools::find_spec(tool).map(|s| s.category),
        "session": {"id": ctx.session_id, "agent": ctx.agent},
        "project": {"dir": project, "id": ctx.project.id},
        "result": {
            "job_id": id,
            "state": "running",
            "partial": true,
            "complete": false,
            "errors": null,
            "summary": format!("{tool} is still running; this is not its result"),
            "next": format!("{STATUS} {status}"),
        },
    })
}

/// A process of its own that outlives this one.
fn spawn(project: &Path, id: &str) -> std::io::Result<u32> {
    use std::process::{Command, Stdio};
    let mut c = Command::new(std::env::current_exe()?);
    c.arg("--project").arg(project).args(["job-run", id]);
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    #[cfg(windows)]
    {
        const NEW_GROUP: u32 = 0x200;
        const NO_WINDOW: u32 = 0x0800_0000;
        keep_own_output();
        std::os::windows::process::CommandExt::creation_flags(&mut c, NEW_GROUP | NO_WINDOW);
    }
    Ok(c.spawn()?.id())
}

/// Windows gives a new process every handle marked as inheritable, also those not named for it. The
/// output pipe of a one-shot `eak` is one: the job would hold it open, and whoever reads the answer
/// of the call would wait for the end of the job.
#[cfg(windows)]
fn keep_own_output() {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    let own = [
        std::io::stdin().as_raw_handle(),
        std::io::stdout().as_raw_handle(),
        std::io::stderr().as_raw_handle(),
    ];
    for handle in own {
        // SAFETY: a standard handle of this process, valid or null; a refusal changes nothing.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
    }
}

/// The worker: make the call and keep the answer.
pub(crate) fn run(project: &Path, id: &str) -> i32 {
    let project_id = crate::cache::project_id(project);
    let Some(job) = project_id.and_then(|p| Job::of(&p, id)) else {
        return 2;
    };
    let Some(record) = job.record() else {
        return 1;
    };
    let mut ctx = record.context;
    ctx.job = Some(id.into());
    let answer = crate::route::invoke(&ctx, &record.tool, &record.args);
    i32::from(job.write("result", &answer).is_err())
}

fn wait_for(job: &Job, seconds: u64) -> Option<Value> {
    let end = Instant::now() + Duration::from_secs(seconds.min(MAX_WAIT));
    let mut pause = Duration::from_millis(10);
    loop {
        if let Some(v) = job.read("result") {
            return Some(v);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(200));
    }
}

/// The budget of a call: with a job behind it, one that can be cancelled and says how far it is.
pub(crate) fn budget(
    limit: Option<Duration>,
    project_id: Option<&str>,
    id: Option<&str>,
) -> Arc<Budget> {
    let Some(job) = project_id.zip(id).and_then(|(p, id)| Job::of(p, id)) else {
        return Budget::new(limit);
    };
    let said = Mutex::new(String::new());
    Budget::watched(limit, move |phase| {
        let mut said = said.lock().unwrap_or_else(|e| e.into_inner());
        if *said != phase {
            *said = phase.to_string();
            let _ = job.write("phase", &phase);
        }
        job.file("cancel").exists()
    })
}

pub(crate) fn tool_specs() -> [(&'static str, Category, &'static str, Value); 2] {
    let id = || str_schema("job_id a long tool returned");
    let wait = json!({"type": "integer", "minimum": 0, "maximum": MAX_WAIT, "default": 0,
        "description": "wait up to this many seconds for the job to end"});
    [
        (
            STATUS,
            Category::Task,
            "State of a job started by a long tool with wait_s: running with its phase, done with the tool's answer in `answer`, failed, cancelled, or lost when its process ended without one. Without job_id: the jobs of this project.",
            props(json!({"job_id": id(), "wait_s": wait}), &[]),
        ),
        (
            CANCEL,
            Category::Task,
            "Stop a running job. It ends at its next checkpoint and changes nothing. An AutoRoute job is an edit and cannot be cancelled: Undo it.",
            props(json!({"job_id": id()}), &["job_id"]),
        ),
    ]
}

fn state(r: &Record, answer: Option<&Value>) -> &'static str {
    let Some(a) = answer else {
        return match store::pid_alive(r.pid) {
            Some(false) => "lost",
            _ => "running",
        };
    };
    if a.pointer("/result/stopped_by") == Some(&json!("cancelled")) {
        "cancelled"
    } else if a["ok"] == json!(true) {
        "done"
    } else {
        "failed"
    }
}

fn describe(job: &Job, r: &Record, answer: Option<Value>) -> Value {
    let state = state(r, answer.as_ref());
    let mut v = json!({
        "job_id": r.id,
        "tool": r.tool,
        "state": state,
        "started_ms": r.started_ms,
        "progress": {"phase": job.read("phase")},
    });
    match state {
        "running" => {
            let elapsed = (now_ms() as u64).saturating_sub(r.started_ms) / 1000;
            v["elapsed_s"] = json!(elapsed);
            v["cancelling"] = json!(job.file("cancel").exists());
        }
        "lost" => {
            v["next"] = json!(format!(
                "the process of this job ended without an answer: call {} again",
                r.tool
            ));
        }
        _ => {}
    }
    v["answer"] = json!(answer);
    v
}

pub(crate) fn dispatch(project: Option<&str>, tool: &str, args: &Value) -> Result<Value, Fail> {
    let Some(project) = project else {
        return Err(fail(
            ErrorCode::Precondition,
            "jobs need a saved project folder",
        ));
    };
    let Some(id) = args.get("job_id").and_then(Value::as_str) else {
        return Ok(json!({ "jobs": list(project) }));
    };
    let unknown = || {
        Fail(
            ErrorCode::NotFound,
            format!("no job {id:?} in this project; finished jobs are kept for a day"),
            json!({"next": "job_status {} lists the jobs"}),
        )
    };
    let job = Job::of(project, id).ok_or_else(unknown)?;
    let record = job.record().ok_or_else(unknown)?;
    if tool == CANCEL {
        if job.read("result").is_none() {
            if !crate::tools::can_stop(&record.tool) {
                let why = format!("{} is an edit and runs to its end; use Undo", record.tool);
                return Err(fail(ErrorCode::Precondition, why));
            }
            job.write("cancel", &true)
                .map_err(|e| fail(ErrorCode::Storage, e.to_string()))?;
        }
        return Ok(describe(&job, &record, job.read("result")));
    }
    let wait = args.get("wait_s").and_then(Value::as_u64).unwrap_or(0);
    // Not longer than the worker lives: a lost job never gets an answer.
    let end = Instant::now() + Duration::from_secs(wait.min(MAX_WAIT));
    loop {
        let left = end.saturating_duration_since(Instant::now()).as_secs();
        let answer = wait_for(&job, left.min(5));
        if answer.is_some() || left == 0 || state(&record, None) == "lost" {
            // Look once more: it may have ended between the two questions.
            let answer = answer.or_else(|| job.read("result"));
            return Ok(describe(&job, &record, answer));
        }
    }
}

fn list(project: &str) -> Vec<Value> {
    let files = folder(project).and_then(|d| std::fs::read_dir(d).ok());
    let files = files.into_iter().flatten();
    let mut jobs: Vec<(u64, Value)> = files
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| {
            let stem = e.path().file_stem()?.to_str()?.to_string();
            let job = Job::of(project, &stem)?;
            let r = job.record()?;
            let answer = job.read("result");
            let state = state(&r, answer.as_ref());
            let line =
                json!({"job_id": r.id, "tool": r.tool, "state": state, "started_ms": r.started_ms});
            Some((r.started_ms, line))
        })
        .collect();
    jobs.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    jobs.into_iter().map(|(_, v)| v).collect()
}
