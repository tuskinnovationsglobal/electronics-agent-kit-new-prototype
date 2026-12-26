//! Where the time of a check goes: the stages of one run with their duration, for `eak-bench drc`
//! and the speed tests. A report never carries times: the same input gives the same report.

use std::time::{Duration, Instant};

pub struct Clock {
    last: Instant,
    pub laps: Vec<(&'static str, Duration)>,
}

impl Default for Clock {
    fn default() -> Clock {
        Clock {
            last: Instant::now(),
            laps: vec![],
        }
    }
}

impl Clock {
    /// Books the time since the last call to `stage`; a stage that comes back adds up. Between two
    /// stages is also where a check out of time stops (ADR-0124).
    pub fn lap(&mut self, stage: &'static str) {
        eak_core::budget::checkpoint();
        let now = Instant::now();
        let spent = now - self.last;
        self.last = now;
        match self.laps.iter_mut().find(|(s, _)| *s == stage) {
            Some((_, sum)) => *sum += spent,
            None => self.laps.push((stage, spent)),
        }
    }

    pub fn total(&self) -> Duration {
        self.laps.iter().map(|(_, d)| *d).sum()
    }
}
