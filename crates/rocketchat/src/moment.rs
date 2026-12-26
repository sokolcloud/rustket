//! A moment by two clocks.

use std::time::{Duration, SystemTime};

use tokio::time::Instant;

/// A moment by both clocks: `awake` may stand still while the device sleeps,
/// `wall` may be set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub awake: Instant,
    pub wall: SystemTime,
}

impl Moment {
    pub fn now() -> Self {
        let wall = SystemTime::now();
        #[cfg(test)]
        let wall = wall + tests::AHEAD.get();
        Self {
            awake: Instant::now(),
            wall,
        }
    }

    /// The time until `now` by the clock that says more. A wall clock that was
    /// set back says nothing.
    pub fn until(self, now: Self) -> Duration {
        let wall = now.wall.duration_since(self.wall).unwrap_or_default();
        now.awake.saturating_duration_since(self.awake).max(wall)
    }

    /// Less than `span` has passed until `now` by both clocks; not if the wall
    /// clock is before this moment.
    pub fn within(self, span: Duration, now: Self) -> bool {
        now.wall >= self.wall && self.until(now) < span
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::Cell;

    use super::*;

    thread_local! {
        /// How far the wall clock of this test is ahead.
        pub(crate) static AHEAD: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }

    #[test]
    fn the_clock_that_says_more_counts() {
        let start = Moment::now();
        let secs = Duration::from_secs;
        for (awake, wall, passed) in [(0, 0, 0), (3, 9, 9), (9, 3, 9)] {
            let now = Moment {
                awake: start.awake + secs(awake),
                wall: start.wall + secs(wall),
            };
            assert_eq!(start.until(now), secs(passed));
            assert!(start.within(secs(passed + 1), now));
            assert!(!start.within(secs(passed), now));
        }
        // Set back by an hour.
        let now = Moment {
            awake: start.awake + secs(5),
            wall: start.wall - secs(3600),
        };
        assert_eq!(start.until(now), secs(5));
        assert!(!start.within(secs(6), now));
    }
}
