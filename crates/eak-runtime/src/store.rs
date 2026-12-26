//! Project folder persistence: atomic project writes, append-only operation journal,
//! checkpoints, crash reconciliation and a project-scoped write lock.
//!
//! Layout of a project folder:
//! ```text
//! <name>.eak/
//!   project.eak.json   canonical EAK-IR (atomically replaced on every commit)
//!   journal.jsonl      operation journal (pending → committed/aborted records)
//!   checkpoints/       named full snapshots
//!   evidence/          verification reports bound to revisions
//!   outputs/           manufacturing packages
//!   .lock              project write lock (pid, host, program, work); see `inspect_lock`
//!   recovery.blocked   present while an UNKNOWN_OUTCOME recovery awaits acknowledgement
//! ```

use crate::delta::Change;
use eak_core::Project;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

pub const PROJECT_FILE: &str = "project.eak.json";
pub const JOURNAL_FILE: &str = "journal.jsonl";
/// Durable write block: survives process exit until the user acknowledges recovery.
pub const RECOVERY_BLOCK_FILE: &str = "recovery.blocked";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryState {
    Pending,
    Committed,
    Aborted,
    /// Outcome could not be determined during recovery (never silently replayed).
    UnknownOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Do,
    Undo,
    Redo,
    Restore,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalEntry {
    pub op_id: String,
    pub state: EntryState,
    pub kind: EntryKind,
    /// For undo/redo: the original operation being reversed/re-applied.
    #[serde(default)]
    pub target_op: Option<String>,
    pub revision_before: u64,
    pub revision_after: u64,
    pub actor: String,
    pub command: String,
    /// The commands inside a batch, each named once (ADR-0128); absent for any other operation
    /// and in journals written before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    #[serde(default)]
    pub changes: Vec<Change>,
    pub timestamp_ms: u128,
}

pub fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[derive(Debug)]
pub struct ProjectLock {
    path: PathBuf,
}

impl Drop for ProjectLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// What the project's `.lock` file means right now (ADR-0029). Locks are never deleted or overridden
/// automatically: only [`LockState::Interrupted`] may be taken over, and only on explicit request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LockState {
    /// No lock file: the project can be opened.
    Unlocked,
    /// A live process holds it (`this_app`: this very EAK process, e.g. a second window).
    OpenElsewhere { this_app: bool },
    /// The holder is provably gone (same host, process not running): a previous session ended
    /// without releasing. `pending_operations` is how many journalled operations will be reconciled
    /// on open (recovery available when non-zero). Takeover is safe.
    Interrupted { pending_operations: usize },
    /// A lock exists but its holder cannot be judged (other machine, unreadable or unknown
    /// format, liveness check unavailable). Never taken over automatically.
    Unverifiable { reason: String },
    /// The project folder cannot be inspected at all.
    Unavailable { reason: String },
}

/// Lock file content: `pid`, then optionally `host` and the name of the program (ADR-0104).
fn host_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        fs::read_to_string("/proc/sys/kernel/hostname")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var("COMPUTERNAME").ok().filter(|s| !s.is_empty())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        std::process::Command::new("hostname")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

/// `Some(true/false)` when the process table answers, `None` when it cannot be asked.
pub fn pid_alive(pid: u32) -> Option<bool> {
    if pid == std::process::id() {
        return Some(true);
    }
    #[cfg(target_os = "linux")]
    {
        Some(Path::new(&format!("/proc/{pid}")).exists())
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .ok()
            .map(|o| o.status.success())
    }
    #[cfg(windows)]
    {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\"")))
    }
}

/// The program a process id belongs to; `None` when it cannot be asked.
fn program_of(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let name = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        Some(name.trim().to_string()).filter(|s| !s.is_empty())
    }
    #[cfg(windows)]
    {
        // Asking the process table about ourselves would cost every call a child process.
        if pid == std::process::id() {
            let exe = std::env::current_exe().ok()?;
            return Some(exe.file_name()?.to_string_lossy().into_owned());
        }
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let line = text.lines().find(|l| l.contains(&format!("\"{pid}\"")))?;
        Some(line.trim_start_matches('"').split('"').next()?.to_string())
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = pid;
        None
    }
}

/// Journal operations still pending (not committed/aborted) that `recover` will reconcile.
pub fn pending_operations(dir: &Path) -> usize {
    let mut open: Vec<String> = vec![];
    for e in read_journal(dir) {
        match e.state {
            EntryState::Pending => open.push(e.op_id),
            _ => open.retain(|o| *o != e.op_id),
        }
    }
    open.len()
}

/// Read-only: classify the project's lock. A process id that now belongs to another program is a
/// holder that is gone. One reused by the same program looks alive, which errs on the safe side
/// (reported as open elsewhere, never as takeover-safe).
pub fn inspect_lock(dir: &Path) -> LockState {
    let path = dir.join(".lock");
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return if dir.is_dir() {
                LockState::Unlocked
            } else {
                LockState::Unavailable {
                    reason: "the project folder does not exist or is not a folder".into(),
                }
            };
        }
        Err(e) => {
            return LockState::Unavailable {
                reason: format!("the lock file cannot be read: {e}"),
            }
        }
    };
    let mut lines = text.lines();
    let Some(pid) = lines.next().and_then(|l| l.trim().parse::<u32>().ok()) else {
        // Empty or unparsable: a writer may be mid-write, or the file is foreign. Do not judge.
        return LockState::Unverifiable {
            reason: "the lock file does not name its holder".into(),
        };
    };
    if let Some(host) = lines.next().map(str::trim).filter(|h| !h.is_empty()) {
        if host_id().as_deref() != Some(host) {
            return LockState::Unverifiable {
                reason: "the lock was written on another computer".into(),
            };
        }
    } else if host_id().is_none() {
        return LockState::Unverifiable {
            reason: "this computer could not be identified".into(),
        };
    }
    let program = lines.next().map(str::trim).filter(|s| !s.is_empty());
    let reused = || match (program, program_of(pid)) {
        (Some(then), Some(now)) => !then.eq_ignore_ascii_case(&now),
        _ => false,
    };
    match pid_alive(pid).map(|alive| alive && !reused()) {
        Some(true) => LockState::OpenElsewhere {
            this_app: pid == std::process::id(),
        },
        Some(false) => LockState::Interrupted {
            pending_operations: pending_operations(dir),
        },
        None => LockState::Unverifiable {
            reason: "whether the holder is still running could not be checked".into(),
        },
    }
}

/// Plain wording for a refused open; the structured state is what the UI acts on.
fn lock_message(s: &LockState) -> String {
    match s {
        LockState::OpenElsewhere { this_app: true } => {
            "project is locked: it is already open in this EAK app".into()
        }
        LockState::OpenElsewhere { .. } => {
            "project is locked: it is open in another EAK window or process".into()
        }
        LockState::Interrupted { .. } => {
            "project is locked: the previous session was interrupted; recover and open to continue"
                .into()
        }
        LockState::Unverifiable { reason } => {
            format!("project is locked and cannot be taken over safely: {reason}")
        }
        LockState::Unlocked => "project lock could not be created".into(),
        LockState::Unavailable { reason } => format!("project access unavailable: {reason}"),
    }
}

/// Remove the lock of a holder that is gone. Two processes may find it at the same time; only one
/// may remove it, or the second would delete the lock the first has just taken.
fn remove_stale_lock(dir: &Path, path: &Path) -> Result<(), String> {
    let guard = dir.join(".lock.takeover");
    let old = |m: fs::Metadata| m.modified().ok()?.elapsed().ok();
    if fs::metadata(&guard)
        .ok()
        .and_then(old)
        .is_some_and(|age| age.as_secs() > 60)
    {
        let _ = fs::remove_file(&guard);
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&guard)
        .map_err(|_| "project is locked: another process is recovering it".to_string())?;
    // Look again: the other process may have finished in the meantime.
    let state = inspect_lock(dir);
    let result = match state {
        LockState::Interrupted { .. } => fs::remove_file(path).map_err(|e| e.to_string()),
        LockState::Unlocked => Ok(()),
        other => Err(lock_message(&other)),
    };
    let _ = fs::remove_file(&guard);
    result
}

/// Take the project write lock. `take_over` removes an existing lock only when [`inspect_lock`]
/// proves the previous holder is gone; a live or unverifiable holder is never overridden.
pub fn acquire_lock(dir: &Path, take_over: bool) -> Result<ProjectLock, String> {
    let path = dir.join(".lock");
    if take_over {
        match inspect_lock(dir) {
            LockState::Interrupted { .. } => remove_stale_lock(dir, &path)?,
            LockState::Unlocked => {}
            other => return Err(lock_message(&other)),
        }
    }
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut f) => {
            let _ = write!(f, "{}", std::process::id());
            if let Some(h) = host_id() {
                let _ = write!(f, "\n{h}");
                if let Some(program) = program_of(std::process::id()) {
                    let _ = write!(f, "\n{program}");
                }
            }
            Ok(ProjectLock { path })
        }
        Err(_) => Err(lock_message(&inspect_lock(dir))),
    }
}

/// First line-prefix of the lock file's note on what its holder is doing.
const WORK: &str = "work: ";

impl ProjectLock {
    /// Say in the lock file what the holder is doing, for whoever waits for it (ADR-0124). A note
    /// only: it plays no part in judging the lock.
    pub fn describe(&self, work: &str) {
        let known = fs::read_to_string(&self.path).unwrap_or_default();
        // The first three lines say who holds it, by position.
        let who: Vec<&str> = known.lines().take(3).collect();
        if who.len() < 3 {
            return;
        }
        let work: String = work.chars().filter(|c| !c.is_control()).collect();
        if let Ok(mut f) = OpenOptions::new().append(true).open(&self.path) {
            let _ = f.write_all(format!("\n{WORK}{work}").as_bytes());
        }
    }
}

/// What the holder of the project's lock says it is doing, if it says anything.
pub fn lock_work(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join(".lock")).ok()?;
    let work = text.lines().rev().find_map(|l| l.strip_prefix(WORK))?;
    Some(work.to_string())
}

/// Waits between the attempts of [`with_retry`]: about 2.5 seconds in all.
const RETRY_MS: [u64; 8] = [10, 20, 40, 80, 160, 320, 640, 1280];

/// Whether another program holding a file for a moment (a sync client, a virus scanner, an
/// indexer) causes this error. On Windows such a hold also shows as "access is denied", which a
/// folder that may not be written gives too: that one fails after the last attempt.
fn transient(e: &std::io::Error) -> bool {
    let code = e.raw_os_error();
    if cfg!(windows) {
        // ACCESS_DENIED, SHARING_VIOLATION, LOCK_VIOLATION, USER_MAPPED_FILE
        matches!(code, Some(5 | 32 | 33 | 1224))
    } else {
        e.kind() == std::io::ErrorKind::Interrupted
    }
}

fn retry_while<T>(
    passing: impl Fn(&std::io::Error) -> bool,
    mut attempt: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    for ms in RETRY_MS {
        match attempt() {
            Err(e) if passing(&e) => std::thread::sleep(Duration::from_millis(ms)),
            done => return done,
        }
    }
    attempt()
}

/// Run a file operation again, with growing pauses, while another program is in its way.
pub fn with_retry<T>(attempt: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    retry_while(transient, attempt)
}

fn replace(tmp: &Path, path: &Path, data: &[u8]) -> std::io::Result<()> {
    let written = with_retry(|| {
        let mut f = File::create(tmp)?;
        f.write_all(data)?;
        f.sync_all()
    });
    let done = written.and_then(|()| with_retry(|| fs::rename(tmp, path)));
    if done.is_err() {
        let _ = fs::remove_file(tmp);
    }
    done
}

/// Write file contents atomically: temp file + fsync + rename. Two threads or processes may write
/// the same file at once: each has its own temp file, and the last one stands.
pub fn atomic_write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let own = format!("{}-{n}.tmp", std::process::id());
    replace(&path.with_extension(own), path, data)
}

/// Append one line in a single write, so lines of several processes do not mix.
pub fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    let line = format!("{line}\n");
    with_retry(|| {
        let mut f = OpenOptions::new().create(true).append(true).open(path)?;
        f.write_all(line.as_bytes())
    })
}

/// Hold the small lock file `name` in `dir` while `work` reads, changes and writes back a record
/// that several processes keep together. The hold is short, so a file older than ten seconds is
/// from a process that died. Goes ahead without the lock after two seconds: these records are
/// never design data.
pub fn briefly_locked<T>(dir: &Path, name: &str, work: impl FnOnce() -> T) -> T {
    struct Held(Option<PathBuf>);
    impl Drop for Held {
        fn drop(&mut self) {
            if let Some(path) = &self.0 {
                let _ = fs::remove_file(path);
            }
        }
    }
    let path = dir.join(name);
    let mut held = Held(None);
    // A folder that may not be written refuses every time; a file that is just being deleted
    // refuses once or twice on Windows.
    let mut refused = 0;
    for _ in 0..200 {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => {
                held.0 = Some(path);
                break;
            }
            Err(e) => {
                match e.kind() {
                    std::io::ErrorKind::AlreadyExists => refused = 0,
                    _ => refused += 1,
                }
                if refused > 20 {
                    break;
                }
                let age = fs::metadata(&path).and_then(|m| m.modified()).ok();
                let age = age.and_then(|t| t.elapsed().ok());
                if age.is_some_and(|a| a > Duration::from_secs(10)) {
                    let _ = fs::remove_file(&path);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
    let result = work();
    drop(held);
    result
}

pub fn append_journal(dir: &Path, e: &JournalEntry) -> std::io::Result<()> {
    let path = dir.join(JOURNAL_FILE);
    // Only opening is tried again: a repeated write could leave the entry in the journal twice.
    let mut f = with_retry(|| OpenOptions::new().create(true).append(true).open(&path))?;
    let line = serde_json::to_string(e).expect("journal entry serialisable");
    writeln!(f, "{line}")?;
    f.sync_all()
}

pub fn read_journal(dir: &Path) -> Vec<JournalEntry> {
    let Ok(f) = File::open(dir.join(JOURNAL_FILE)) else {
        return vec![];
    };
    // A torn final line (crash mid-append) is skipped, not fatal.
    BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str(&l).ok())
        .collect()
}

/// Whether there is something to undo and to redo after the operations in the journal, at most
/// `most` of them undoable: what a read-only copy needs to know, without reading every change.
pub fn undo_state(dir: &Path, most: usize) -> (bool, bool) {
    #[derive(Deserialize)]
    struct Step {
        op_id: String,
        state: EntryState,
        kind: EntryKind,
    }
    let text = fs::read_to_string(dir.join(JOURNAL_FILE)).unwrap_or_default();
    let steps: Vec<Step> = text
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let committed: std::collections::BTreeSet<&str> = steps
        .iter()
        .filter(|s| s.state == EntryState::Committed)
        .map(|s| s.op_id.as_str())
        .collect();
    let (mut undo, mut redo) = (0usize, 0usize);
    let done = |s: &&Step| s.state == EntryState::Pending && committed.contains(s.op_id.as_str());
    for s in steps.iter().filter(done) {
        match s.kind {
            EntryKind::Do | EntryKind::Restore => (undo, redo) = (undo + 1, 0),
            EntryKind::Undo if undo > 0 => (undo, redo) = (undo - 1, redo + 1),
            EntryKind::Redo if redo > 0 => (undo, redo) = (undo + 1, redo - 1),
            _ => {}
        }
    }
    (undo.min(most) > 0, redo > 0)
}

/// The one writer of a project keeps the name of its temp file, so `recover` finds it.
pub fn write_project(dir: &Path, p: &Project) -> std::io::Result<()> {
    let path = dir.join(PROJECT_FILE);
    replace(
        &path.with_extension("tmp"),
        &path,
        eak_core::to_json(p).as_bytes(),
    )
}

pub fn read_project(dir: &Path) -> Result<Project, String> {
    let s = with_retry(|| fs::read_to_string(dir.join(PROJECT_FILE)))
        .map_err(|e| format!("cannot read project file: {e}"))?;
    eak_core::from_json(&s).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RecoveryReport {
    /// Operations found pending at open, and how each was reconciled.
    pub reconciled: Vec<(String, EntryState)>,
    pub torn_temp_file_removed: bool,
}

/// Reconcile interrupted operations against the actual on-disk revision.
pub fn recover(dir: &Path, project: &Project) -> std::io::Result<RecoveryReport> {
    let mut rep = RecoveryReport::default();
    let tmp = dir.join(PROJECT_FILE).with_extension("tmp");
    if tmp.exists() {
        fs::remove_file(&tmp)?;
        rep.torn_temp_file_removed = true;
    }
    let journal = read_journal(dir);
    let mut open: Vec<&JournalEntry> = vec![];
    for e in &journal {
        match e.state {
            EntryState::Pending => open.push(e),
            _ => open.retain(|o| o.op_id != e.op_id),
        }
    }
    for e in open {
        let state = if project.revision == e.revision_after {
            EntryState::Committed
        } else if project.revision == e.revision_before {
            EntryState::Aborted
        } else {
            EntryState::UnknownOutcome
        };
        let mut r = e.clone();
        r.state = state;
        r.changes.clear();
        r.timestamp_ms = now_ms();
        append_journal(dir, &r)?;
        rep.reconciled.push((e.op_id.clone(), state));
    }
    Ok(rep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eak-store-{name}-{}", eak_core::new_id("t")));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_short_hold_is_waited_out_and_a_lasting_error_is_reported() {
        let busy = || std::io::Error::from(std::io::ErrorKind::WouldBlock);
        let passing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::WouldBlock;
        let mut tries = 0;
        let r = retry_while(passing, || {
            tries += 1;
            if tries < 4 {
                Err(busy())
            } else {
                Ok(tries)
            }
        });
        assert_eq!(r.unwrap(), 4);
        let mut tries = 0;
        let r: std::io::Result<()> = retry_while(passing, || {
            tries += 1;
            Err(std::io::ErrorKind::NotFound.into())
        });
        assert_eq!(r.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert_eq!(tries, 1, "an error that will not pass is not tried again");
    }

    /// Regression: "Access is denied" on one write of a project in a synchronised folder.
    #[cfg(windows)]
    #[test]
    fn a_write_waits_for_a_program_that_holds_the_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = folder("held");
        let path = d.join("a.json");
        fs::write(&path, "old").unwrap();
        let held = OpenOptions::new().read(true).share_mode(0).open(&path);
        let held = held.unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        atomic_write(&path, b"new").unwrap();
        release.join().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        let _ = fs::remove_dir_all(d);
    }

    /// A hold that does not end is reported after a bounded time, and the old file stays whole.
    #[cfg(windows)]
    #[test]
    fn a_write_gives_up_on_a_file_that_stays_held() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = folder("kept");
        let path = d.join("a.json");
        fs::write(&path, "old").unwrap();
        let held = OpenOptions::new().read(true).share_mode(0).open(&path);
        let held = held.unwrap();
        let start = std::time::Instant::now();
        let e = atomic_write(&path, b"new").unwrap_err();
        let took = start.elapsed();
        assert!(transient(&e), "{e}");
        assert!(took >= Duration::from_secs(2), "{took:?}");
        assert!(took < Duration::from_secs(10), "{took:?}");
        drop(held);
        assert_eq!(fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1, "no temp file stays");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn writers_of_one_file_do_not_disturb_each_other() {
        let d = folder("race");
        let path = d.join("report.json");
        std::thread::scope(|s| {
            for n in 0..8u8 {
                let path = &path;
                s.spawn(move || {
                    for _ in 0..10 {
                        atomic_write(path, &[b'a' + n; 4000]).unwrap();
                    }
                });
            }
        });
        let text = fs::read(&path).unwrap();
        assert_eq!(text.len(), 4000);
        assert!(text.iter().all(|b| *b == text[0]), "one whole version");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1, "no temp file stays");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn a_shared_record_loses_no_update() {
        let d = folder("record");
        let file = d.join("n");
        fs::write(&file, "0").unwrap();
        std::thread::scope(|s| {
            for _ in 0..4 {
                let (d, file) = (&d, &file);
                s.spawn(move || {
                    for _ in 0..5 {
                        briefly_locked(d, ".n.lock", || {
                            let n: u32 = fs::read_to_string(file).unwrap().parse().unwrap();
                            std::thread::sleep(Duration::from_millis(1));
                            fs::write(file, (n + 1).to_string()).unwrap();
                        });
                    }
                });
            }
        });
        assert_eq!(fs::read_to_string(&file).unwrap(), "20");
        let _ = fs::remove_dir_all(d);
    }

    #[test]
    fn the_lock_says_what_its_holder_is_doing() {
        let d = folder("work");
        let lock = acquire_lock(&d, false).unwrap();
        assert_eq!(lock_work(&d), None);
        lock.describe("AutoRoute by agent-a");
        if fs::read_to_string(d.join(".lock")).unwrap().lines().count() > 3 {
            assert_eq!(lock_work(&d).as_deref(), Some("AutoRoute by agent-a"));
        }
        assert_eq!(
            inspect_lock(&d),
            LockState::OpenElsewhere { this_app: true },
            "the note does not change what the lock means"
        );
        drop(lock);
        let _ = fs::remove_dir_all(d);
    }
}
