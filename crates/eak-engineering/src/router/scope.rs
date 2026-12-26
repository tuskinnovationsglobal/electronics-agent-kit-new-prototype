//! What a routing run may touch and when it ends (ADR-0126): the region new copper stays in, the
//! clock every search looks at, and what the caller hands in from outside the project: a stop flag,
//! a place to save finished nets while the run goes on, and nets saved by a run that was killed.

use super::{RoutedTrack, RoutedVia};
use eak_core::geom::{point_in_polygon, segment_segment_distance};
use eak_core::{CopperLayer, Nm, Point, Rect};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The part of the board a run may route in: a rectangle or a polygon, on some layers or all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteRegion {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<Rect>,
    /// Corners of a polygon, in order; instead of `rect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<Vec<Point>>,
    /// Layers new tracks may use; unset = every layer the run may use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<CopperLayer>>,
}

impl RouteRegion {
    /// The region as a polygon, or what is wrong with it.
    pub fn ring(&self) -> Result<Vec<Point>, String> {
        let ring = match (&self.rect, &self.outline) {
            (Some(r), None) => {
                let (x0, x1) = (r.min.x.min(r.max.x), r.min.x.max(r.max.x));
                let (y0, y1) = (r.min.y.min(r.max.y), r.min.y.max(r.max.y));
                [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
                    .map(|(x, y)| Point::new(x, y))
                    .to_vec()
            }
            (None, Some(o)) if o.len() >= 3 => o.clone(),
            (None, Some(_)) => return Err("region.outline needs at least 3 points".into()),
            _ => return Err("region needs either rect or outline".into()),
        };
        let next = ring.iter().cycle().skip(1);
        let twice: i128 = ring
            .iter()
            .zip(next)
            .map(|(a, b)| i128::from(a.x) * i128::from(b.y) - i128::from(b.x) * i128::from(a.y))
            .sum();
        if twice == 0 {
            return Err("region has no area".into());
        }
        Ok(ring)
    }

    /// Whether a round of `radius` at `at` lies wholly inside.
    pub fn holds(&self, at: Point, radius: f64) -> bool {
        self.ring().is_ok_and(|r| holds(&r, (at, at), radius))
    }
}

/// Whether a round or bar of `radius` along `a`-`b` lies wholly inside `ring`.
pub(crate) fn holds(ring: &[Point], (a, b): (Point, Point), radius: f64) -> bool {
    point_in_polygon(a, ring)
        && point_in_polygon(b, ring)
        && super::ring_segments(ring)
            .all(|(p, q)| segment_segment_distance(a, b, p, q) >= radius - 1.0)
}

/// When a run ends. `soft`: no new negotiation, each net left gets one short try. `hard`: every
/// search stops where it is.
#[derive(Debug, Clone, Default)]
pub struct Clock {
    begun: Option<Instant>,
    pub(super) soft: Option<Instant>,
    hard: Option<Instant>,
    stop: Option<Arc<AtomicBool>>,
}

impl Clock {
    /// A run that began at `begun` and has `seconds`, of which the analysis of the finished board
    /// takes about `after`.
    pub(super) fn new(
        begun: Instant,
        seconds: u64,
        after: Duration,
        stop: Option<Arc<AtomicBool>>,
    ) -> Clock {
        /// Even a run without time tries every net once.
        const LEAST: Duration = Duration::from_secs(1);
        let all = Duration::from_secs(seconds);
        let search = all.saturating_sub(after.min(all / 2));
        Clock {
            begun: Some(begun),
            soft: begun.checked_add(search * 5 / 6),
            hard: begun.checked_add(search.max(LEAST)),
            stop,
        }
    }

    /// Milliseconds since the run began.
    pub(super) fn spent_ms(&self) -> u64 {
        self.begun.map_or(0, |t| t.elapsed().as_millis() as u64)
    }

    fn stopped(&self) -> bool {
        let flag = self.stop.as_ref();
        flag.is_some_and(|s| s.load(Ordering::Relaxed)) || eak_core::budget::stopping().is_some()
    }

    pub(super) fn late(&self) -> bool {
        self.stopped() || self.soft.is_some_and(|t| Instant::now() >= t)
    }

    pub(super) fn over(&self) -> bool {
        self.stopped() || self.hard.is_some_and(|t| Instant::now() >= t)
    }

    /// Declared pairs, which are routed first, may take this long: the rest is for other nets.
    pub(super) fn pairs_until(&self) -> Option<Instant> {
        let now = Instant::now();
        let left = self.soft?.saturating_duration_since(now);
        now.checked_add(left * 2 / 5)
    }
}

/// Nets a run has completed so far, free of conflicts with each other.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    pub nets: Vec<String>,
    pub tracks: Vec<RoutedTrack>,
    pub vias: Vec<RoutedVia>,
}

type Save = Arc<dyn Fn(&Checkpoint) + Send + Sync>;

/// What a caller hands to every run inside [`with_hooks`].
#[derive(Clone, Default)]
pub struct Hooks {
    /// Set to true: the run ends soon and returns what it has routed.
    pub stop: Option<Arc<AtomicBool>>,
    /// Called every few seconds with the nets completed so far.
    pub save: Option<Save>,
    /// Nets a run that was killed had completed: taken over where they still fit.
    pub seed: Option<Arc<Checkpoint>>,
    /// Time of the last save and the number of nets in it.
    #[doc(hidden)]
    pub last: Arc<Mutex<(Option<Instant>, usize)>>,
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hooks")
            .field("stop", &self.stop)
            .field("save", &self.save.is_some())
            .field("seed", &self.seed.as_ref().map(|s| s.nets.len()))
            .finish()
    }
}

/// Time between two saves.
const SAVE_EVERY: Duration = Duration::from_secs(2);

impl Hooks {
    pub(super) fn due(&self) -> bool {
        let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        self.save.is_some() && last.0.is_none_or(|t| t.elapsed() >= SAVE_EVERY)
    }

    /// Save `done`, unless an earlier save held more nets.
    pub(super) fn save(&self, done: &Checkpoint) {
        let Some(save) = &self.save else {
            return;
        };
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if done.nets.len() > last.1 {
            save(done);
            last.1 = done.nets.len();
        }
        last.0 = Some(Instant::now());
    }
}

thread_local! {
    static HOOKS: RefCell<Hooks> = RefCell::new(Hooks::default());
}

/// Run `f`; every routing run it starts on this thread uses `hooks`.
pub fn with_hooks<T>(hooks: Hooks, f: impl FnOnce() -> T) -> T {
    struct Restore(Hooks);
    impl Drop for Restore {
        fn drop(&mut self) {
            HOOKS.with(|h| *h.borrow_mut() = std::mem::take(&mut self.0));
        }
    }
    let _restore = Restore(HOOKS.with(|h| h.replace(hooks)));
    f()
}

/// What the caller of this thread's current work handed to [`with_hooks`].
pub fn hooks() -> Hooks {
    HOOKS.with(|h| h.borrow().clone())
}

/// The part of `board` a search has to cover: the box around `ring`, or all of it.
pub(super) fn field_box(board: Rect, ring: Option<&[Point]>) -> Rect {
    let Some(r) = ring.and_then(Rect::from_points) else {
        return board;
    };
    let cut = |lo: Nm, hi: Nm, v: Nm| v.clamp(lo, hi);
    Rect {
        min: Point::new(
            cut(board.min.x, board.max.x, r.min.x),
            cut(board.min.y, board.max.y, r.min.y),
        ),
        max: Point::new(
            cut(board.min.x, board.max.x, r.max.x),
            cut(board.min.y, board.max.y, r.max.y),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_is_a_rectangle_or_a_polygon_with_an_area() {
        let corner = |x, y| Point::mm(x, y);
        let rect = RouteRegion {
            rect: Some(Rect {
                min: corner(5.0, 6.0),
                max: corner(1.0, 2.0),
            }),
            ..Default::default()
        };
        let ring = rect.ring().unwrap();
        assert!(holds(&ring, (corner(2.0, 3.0), corner(4.0, 5.0)), 1e6));
        assert!(!holds(&ring, (corner(2.0, 3.0), corner(4.0, 5.0)), 1.1e6));
        assert!(!holds(&ring, (corner(2.0, 3.0), corner(6.0, 5.0)), 0.0));
        assert!(RouteRegion::default().ring().is_err());
        let line = RouteRegion {
            outline: Some(vec![corner(0.0, 0.0), corner(1.0, 1.0), corner(2.0, 2.0)]),
            ..Default::default()
        };
        assert!(line.ring().is_err());
    }

    #[test]
    fn hooks_end_with_the_call_they_were_given_to() {
        let stop = Arc::new(AtomicBool::new(true));
        let inside = Hooks {
            stop: Some(stop),
            ..Default::default()
        };
        with_hooks(inside, || assert!(hooks().stop.is_some()));
        assert!(hooks().stop.is_none());
    }

    #[test]
    fn a_clock_without_time_leaves_a_second_for_one_try() {
        let clock = Clock::new(Instant::now(), 0, Duration::ZERO, None);
        assert!(clock.late() && !clock.over());
        let stopped = Clock::new(
            Instant::now(),
            100,
            Duration::ZERO,
            Some(Arc::new(AtomicBool::new(true))),
        );
        assert!(stopped.late() && stopped.over());
    }
}
