//! A time limit and a stop signal for long computations (ADR-0124).
//!
//! The caller runs work under a [`Budget`]; the work calls [`checkpoint`] where it can stop. When
//! the time is over or the budget is cancelled, the checkpoint leaves the work and [`run`] returns
//! why, so no half result can be taken for a whole one. Without a budget a checkpoint does nothing.

use std::cell::RefCell;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Why work ended before its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    TimeLimit,
    Cancelled,
}

/// Asked now and then with the current phase; `true` cancels the work.
type Watch = Box<dyn Fn(&str) -> bool + Send + Sync>;

struct Watched {
    ask: Watch,
    /// `None` until the first time, which is at the first checkpoint.
    last: Mutex<Option<Instant>>,
}

/// How often the watcher is asked at most: a checkpoint may come every microsecond.
const WATCH_EVERY: Duration = Duration::from_millis(250);

pub struct Budget {
    deadline: Option<Instant>,
    cancelled: AtomicBool,
    phase: Mutex<String>,
    watch: Option<Watched>,
}

impl Budget {
    pub fn new(limit: Option<Duration>) -> Arc<Budget> {
        Budget::with(limit, None)
    }

    /// A budget somebody else can cancel: `watch` hears the current phase and says when to stop.
    pub fn watched(
        limit: Option<Duration>,
        watch: impl Fn(&str) -> bool + Send + Sync + 'static,
    ) -> Arc<Budget> {
        let watch = Watched {
            ask: Box::new(watch),
            last: Mutex::new(None),
        };
        Budget::with(limit, Some(watch))
    }

    fn with(limit: Option<Duration>, watch: Option<Watched>) -> Arc<Budget> {
        Arc::new(Budget {
            deadline: limit.and_then(|l| Instant::now().checked_add(l)),
            cancelled: AtomicBool::new(false),
            phase: Mutex::default(),
            watch,
        })
    }

    fn ask_watcher(&self) {
        let Some(w) = &self.watch else {
            return;
        };
        let mut last = w.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|t| t.elapsed() >= WATCH_EVERY) {
            *last = Some(Instant::now());
            if (w.ask)(&self.phase()) {
                self.cancel();
            }
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    fn state(&self) -> Option<Stopped> {
        self.ask_watcher();
        if self.cancelled.load(Ordering::Relaxed) {
            return Some(Stopped::Cancelled);
        }
        let late = self.deadline.is_some_and(|d| Instant::now() >= d);
        late.then_some(Stopped::TimeLimit)
    }

    /// What the work was doing last, as it said with [`phase`].
    pub fn phase(&self) -> String {
        let phase = self.phase.lock();
        phase.unwrap_or_else(|e| e.into_inner()).clone()
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Arc<Budget>>> = const { RefCell::new(None) };
}

/// The payload a checkpoint leaves with. Private, so only this module can catch it.
struct Leave(Stopped);

/// Run `work` under `budget` on this thread.
pub fn run<T>(budget: &Arc<Budget>, work: impl FnOnce() -> T) -> Result<T, Stopped> {
    struct Restore(Option<Arc<Budget>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.set(self.0.take());
        }
    }
    let _restore = Restore(CURRENT.replace(Some(budget.clone())));
    part(work)
}

/// Run one part of the work under the current budget: a part that is stopped gives the reason,
/// and the parts finished before it stay.
pub fn part<T>(work: impl FnOnce() -> T) -> Result<T, Stopped> {
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(v) => Ok(v),
        Err(payload) => match payload.downcast::<Leave>() {
            Ok(leave) => Err(leave.0),
            Err(other) => resume_unwind(other),
        },
    }
}

/// Whether the current budget is used up, for work that ends by itself with what it has.
pub fn stopping() -> Option<Stopped> {
    CURRENT.with_borrow(|b| b.as_ref().and_then(|b| b.state()))
}

/// Leave the work here if the current budget is used up.
pub fn checkpoint() {
    if let Some(why) = stopping() {
        // Not a panic: the panic hook does not run and nothing is printed.
        resume_unwind(Box::new(Leave(why)));
    }
}

/// Say what is worked on now. Also a [`checkpoint`].
pub fn phase(name: &str) {
    checkpoint();
    CURRENT.with_borrow(|b| {
        if let Some(b) = b {
            *b.phase.lock().unwrap_or_else(|e| e.into_inner()) = name.into();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_without_a_budget_is_never_stopped() {
        checkpoint();
        phase("anything");
        assert_eq!(stopping(), None);
        assert_eq!(part(|| 3), Ok(3));
    }

    #[test]
    fn work_past_its_time_is_left_and_the_budget_goes_with_it() {
        let b = Budget::new(Some(Duration::ZERO));
        let r = run(&b, || {
            checkpoint();
            1
        });
        assert_eq!(r, Err(Stopped::TimeLimit));
        assert_eq!(stopping(), None);
    }

    #[test]
    fn finished_parts_stay_when_a_later_one_is_stopped() {
        let b = Budget::new(None);
        let r = run(&b, || {
            let first = part(|| 1);
            phase("second");
            b.cancel();
            let second = part(|| {
                checkpoint();
                2
            });
            (first, second)
        });
        assert_eq!(r, Ok((Ok(1), Err(Stopped::Cancelled))));
        assert_eq!(b.phase(), "second");
    }

    #[test]
    fn a_watcher_hears_the_phase_and_can_stop_the_work() {
        let b = Budget::watched(None, |phase| phase == "second");
        let r = run(&b, || {
            for name in ["first", "second"] {
                phase(name);
                let until = Instant::now() + 2 * WATCH_EVERY;
                while Instant::now() < until {
                    checkpoint();
                }
            }
        });
        assert_eq!(r, Err(Stopped::Cancelled));
        assert_eq!(b.phase(), "second");
    }

    #[test]
    fn a_real_panic_is_not_taken_for_a_stop() {
        let b = Budget::new(None);
        let r = catch_unwind(AssertUnwindSafe(|| run(&b, || resume_unwind(Box::new(5)))));
        let payload: Result<Result<(), Stopped>, _> = r;
        assert_eq!(payload.unwrap_err().downcast_ref::<i32>(), Some(&5));
    }
}
