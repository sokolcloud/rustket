//! The random spread of the waits before a request is asked again: clients
//! refused together (those behind one address share a rate limit) do not
//! come back together. It only adds: no wait gets shorter by it.

use std::time::Duration;

/// The most a wait grows by.
pub const MAX: Duration = Duration::from_secs(3);

/// A number of `0.0..=1.0` for [`after_limit`] and [`widen`], from the
/// source meteor-ddp's backoff uses. Tests give their own.
pub fn roll() -> f64 {
    rand::random_range(0.0..=1.0)
}

/// The wait for a rate limit that resets after `reset`: up to [`MAX`] more.
pub fn after_limit(reset: Duration, roll: f64) -> Duration {
    reset.saturating_add(MAX.mul_f64(roll.clamp(0.0, 1.0)))
}

/// Any other `delay`: up to half of it more, at most [`MAX`].
pub fn widen(delay: Duration, roll: f64) -> Duration {
    delay.saturating_add((delay / 2).min(MAX).mul_f64(roll.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spread_only_adds_and_is_bounded() {
        let secs = Duration::from_secs;
        assert_eq!(after_limit(secs(40), 0.0), secs(40));
        assert_eq!(after_limit(secs(40), 1.0), secs(43));
        assert_eq!(widen(secs(2), 0.0), secs(2));
        assert_eq!(widen(secs(2), 1.0), secs(3));
        assert_eq!(widen(secs(60), 0.5), Duration::from_millis(61_500));
        assert_eq!(widen(secs(60), 1.0), secs(63));
        assert_eq!(widen(secs(60), 7.0), secs(63));
        assert_eq!(after_limit(Duration::MAX, 1.0), Duration::MAX);
        let rolls: Vec<f64> = (0..200).map(|_| roll()).collect();
        assert!(rolls.iter().all(|r| (0.0..=1.0).contains(r)));
        assert!(rolls.iter().any(|r| *r != rolls[0]));
    }
}
