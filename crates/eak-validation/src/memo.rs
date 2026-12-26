//! Reports kept by the hash of their input (ADR-0124). A check is a function of the project and its
//! arguments, so the same input to the same engine gives the stored report instead of a new run.
//!
//! Off unless the caller opens a scope with [`scoped`]: a benchmark or a test measures and compares
//! real runs. Within a scope every check looks here first, however deep it is called, so a tool
//! that needs the DRC in three places runs it once. Nothing that was stopped is ever stored.

use crate::report::{project_hash, Report};
use eak_core::{budget, Project};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A stored result.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub key: String,
    /// How long the run took that made it.
    pub compute_ms: u64,
    pub computed_at_ms: u64,
    /// The result as JSON.
    pub text: String,
}

/// Where results outlive the process, for example a folder beside the project.
pub trait Shelf {
    fn load(&self, key: &str) -> Option<Entry>;
    fn store(&self, entry: &Entry);
}

/// One result asked for within a scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Use {
    pub what: String,
    pub cached: bool,
    pub compute_ms: u64,
    pub computed_at_ms: u64,
}

struct Scope {
    engine: String,
    shelf: Option<Arc<dyn Shelf>>,
    uses: Vec<Use>,
}

thread_local! {
    static SCOPE: RefCell<Option<Scope>> = const { RefCell::new(None) };
}

/// Results of this process, the last used at the end.
static MEMORY: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
const ENTRIES: usize = 64;
const BYTES: usize = 64 << 20;

/// Keys being computed now, so two callers of the same check do not run it twice.
static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
static FINISHED: Condvar = Condvar::new();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Run `work` with stored results of `engine` (the identity of this build) in use, and tell which
/// results it asked for. Without a `shelf` only results of this very process are used.
pub fn scoped<T>(
    engine: &str,
    shelf: Option<Arc<dyn Shelf>>,
    work: impl FnOnce() -> T,
) -> (T, Vec<Use>) {
    struct Restore(Option<Scope>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SCOPE.set(self.0.take());
        }
    }
    let scope = Scope {
        engine: engine.into(),
        shelf,
        uses: vec![],
    };
    let _restore = Restore(SCOPE.replace(Some(scope)));
    let result = work();
    let uses = SCOPE.with_borrow_mut(|s| s.as_mut().map(|s| std::mem::take(&mut s.uses)));
    (result, uses.unwrap_or_default())
}

/// The key of a result: what was run, by which engine, with which arguments, on which project.
fn key(what: &str, engine: &str, args: &str, p: &Project) -> String {
    let mut h = Sha256::new();
    for part in [what, engine, args, &project_hash(p)] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    format!("{:x}", h.finalize())
}

fn remembered(key: &str) -> Option<Entry> {
    let mut m = lock(&MEMORY);
    let i = m.iter().position(|e| e.key == key)?;
    let e = m.remove(i)?;
    m.push_back(e.clone());
    Some(e)
}

fn remember(e: Entry) {
    let mut m = lock(&MEMORY);
    m.retain(|x| x.key != e.key);
    m.push_back(e);
    while m.len() > ENTRIES || m.iter().map(|e| e.text.len()).sum::<usize>() > BYTES {
        m.pop_front();
    }
}

/// The right to compute one key; given back also when the run is stopped.
struct Turn(String);
impl Drop for Turn {
    fn drop(&mut self) {
        lock(&RUNNING).remove(&self.0);
        FINISHED.notify_all();
    }
}

fn wait_for_turn(key: &str) -> Turn {
    let mut running = lock(&RUNNING);
    while !running.insert(key.to_string()) {
        let waited = FINISHED.wait_timeout(running, Duration::from_millis(100));
        drop(waited.unwrap_or_else(|e| e.into_inner()));
        budget::checkpoint();
        running = lock(&RUNNING);
    }
    Turn(key.to_string())
}

/// The stored result of `what` for this project and these arguments, or a new one from `run`.
/// `args` must name everything besides the project that the result depends on.
pub fn result<T: Serialize + DeserializeOwned>(
    what: &str,
    args: &str,
    p: &Project,
    run: impl FnOnce() -> T,
) -> T {
    let scope = SCOPE.with_borrow(|s| s.as_ref().map(|s| (s.engine.clone(), s.shelf.clone())));
    let Some((engine, shelf)) = scope else {
        return run();
    };
    let key = key(what, &engine, args, p);
    let _turn = wait_for_turn(&key);
    let used = |cached: bool, e: &Entry| {
        let seen = Use {
            what: what.into(),
            cached,
            compute_ms: e.compute_ms,
            computed_at_ms: e.computed_at_ms,
        };
        SCOPE.with_borrow_mut(|s| {
            if let Some(s) = s {
                s.uses.push(seen);
            }
        });
    };
    // What comes from the shelf does not enter the memory: a scope without a shelf wants results
    // of this process only.
    let kept = || shelf.as_ref()?.load(&key).filter(|e| e.key == key);
    let stored = remembered(&key).or_else(kept);
    // A stored text this build cannot read is as good as none.
    if let Some(e) = stored {
        if let Ok(v) = serde_json::from_str(&e.text) {
            used(true, &e);
            return v;
        }
    }
    let start = Instant::now();
    let value = run();
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let entry = Entry {
        key,
        compute_ms: start.elapsed().as_millis() as u64,
        computed_at_ms: now.map_or(0, |d| d.as_millis() as u64),
        text: serde_json::to_string(&value).unwrap_or_default(),
    };
    used(false, &entry);
    if let Some(shelf) = shelf {
        shelf.store(&entry);
    }
    remember(entry);
    value
}

/// [`result`] for a report.
pub(crate) fn report(what: &str, args: &str, p: &Project, run: impl FnOnce() -> Report) -> Report {
    result(what, args, p, run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Box1(Mutex<BTreeMap<String, Entry>>);
    impl Shelf for Box1 {
        fn load(&self, key: &str) -> Option<Entry> {
            lock(&self.0).get(key).cloned()
        }
        fn store(&self, e: &Entry) {
            lock(&self.0).insert(e.key.clone(), e.clone());
        }
    }

    /// Runs a counted "check" and says what it gave and whether it was stored.
    fn ask(engine: &str, args: &str, p: &Project, answer: u32) -> (u32, bool) {
        let (v, uses) = scoped(engine, None, || result("test", args, p, || answer));
        (v, uses[0].cached)
    }

    #[test]
    fn a_result_is_reused_only_for_the_same_input_arguments_and_engine() {
        let p = Project::new("memo");
        assert_eq!(ask("e1", "a", &p, 1), (1, false));
        assert_eq!(ask("e1", "a", &p, 2), (1, true));
        assert_eq!(ask("e1", "b", &p, 3), (3, false), "other arguments");
        assert_eq!(ask("e2", "a", &p, 4), (4, false), "another engine");
        let mut q = p.clone();
        q.constraints.min_clearance += 1;
        assert_eq!(ask("e1", "a", &q, 5), (5, false), "another rule set");
        q = p.clone();
        q.revision += 1;
        assert_eq!(ask("e1", "a", &q, 6), (6, false), "another revision");
    }

    #[test]
    fn without_a_scope_every_run_is_real() {
        let p = Project::new("no scope");
        assert_eq!(result("test", "", &p, || 1), 1);
        assert_eq!(result("test", "", &p, || 2), 2);
    }

    #[test]
    fn a_stopped_run_is_not_stored() {
        let p = Project::new("stopped");
        let b = budget::Budget::new(Some(Duration::ZERO));
        let run = || {
            budget::checkpoint();
            1
        };
        let r = budget::run(&b, || scoped("e", None, || result("test", "", &p, run)));
        assert!(r.is_err());
        assert_eq!(ask("e", "", &p, 2), (2, false));
    }

    #[test]
    fn a_stored_check_equals_the_one_that_was_run() {
        let p = Project::new("equal");
        let shelf: Arc<dyn Shelf> = Arc::new(Box1::default());
        let run = || {
            lock(&MEMORY).retain(|e| !e.text.contains(&p.id));
            scoped("e", Some(shelf.clone()), || crate::erc::run(&p))
        };
        let ((a, first), (b, second)) = (run(), run());
        assert_eq!((first[0].cached, second[0].cached), (false, true));
        let json = |r: &Report| serde_json::to_string(r).unwrap();
        assert_eq!(json(&a), json(&b));
        assert_eq!(json(&a), json(&crate::erc::run(&p)));
    }

    #[test]
    fn two_callers_share_one_run() {
        let p = Project::new("shared");
        let runs = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    scoped("e", None, || {
                        result("test", "", &p, || {
                            std::thread::sleep(Duration::from_millis(50));
                            runs.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                        })
                    })
                });
            }
        });
        assert_eq!(runs.into_inner(), 1);
    }
}
