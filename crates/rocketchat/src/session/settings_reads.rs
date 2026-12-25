//! When the settings a session goes by are read again after a lag.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// Reads in a row that may fail; then the next lag asks again.
const TRIES: u32 = 5;
/// After a read, or the last of [`TRIES`], the next one is not before this:
/// the server's default is ten requests of a kind a minute.
const PAUSE: Duration = Duration::from_secs(30);

/// Lags that no read has answered yet. At most one task reads.
#[derive(Debug, Default)]
pub(super) struct SettingsReads(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// A task runs [`SettingsReads::run`].
    running: bool,
    /// A lag came since the last read started.
    due: bool,
}

impl SettingsReads {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Events were dropped. `true`: the caller starts [`Self::run`].
    pub(super) fn missed(&self) -> bool {
        let mut s = self.state();
        s.due = true;
        !std::mem::replace(&mut s.running, true)
    }

    /// Reads (`read` answers whether it worked) a moment after the lag, a
    /// failed read again after longer and longer, until no lag is left.
    pub(super) async fn run<F>(&self, read: impl Fn() -> F)
    where
        F: Future<Output = bool>,
    {
        loop {
            for attempt in 0..TRIES {
                tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                self.state().due = false;
                if read().await {
                    break;
                }
            }
            tokio::time::sleep(PAUSE).await;
            let mut s = self.state();
            if !s.due {
                s.running = false;
                return;
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::time::Instant;

    use super::*;

    /// When each read started, with a lag every 20 ms for `lagging`, over
    /// ten minutes; the first `failing` reads fail. At most one task runs.
    async fn reads(lagging: Duration, failing: usize) -> Vec<Duration> {
        let start = Instant::now();
        let due = Arc::new(SettingsReads::default());
        let at = Arc::new(Mutex::new(Vec::new()));
        let running = Arc::new(AtomicUsize::new(0));
        while start.elapsed() < Duration::from_secs(600) {
            if start.elapsed() < lagging && due.missed() {
                assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0, "two tasks");
                let (due, at, running) = (due.clone(), at.clone(), running.clone());
                tokio::spawn(async move {
                    let read = || {
                        let mut at = at.lock().unwrap();
                        at.push(start.elapsed());
                        let works = at.len() > failing;
                        async move {
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            works
                        }
                    };
                    due.run(read).await;
                    running.fetch_sub(1, Ordering::SeqCst);
                });
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(running.load(Ordering::SeqCst), 0, "a task without a lag");
        let at = at.lock().unwrap();
        at.clone()
    }

    fn most_in_a_minute(at: &[Duration]) -> usize {
        let within = |from: &Duration| {
            let end = *from + Duration::from_secs(60);
            at.iter().filter(|t| *t >= from && **t < end).count()
        };
        at.iter().map(within).max().unwrap_or(0)
    }

    /// Lags without end and reads that fail: the requests do not add up.
    /// Seen red with a lag during a read starting a second task.
    #[tokio::test(start_paused = true)]
    async fn failing_reads_under_constant_lag_stay_few() {
        let at = reads(Duration::from_secs(500), usize::MAX).await;
        assert!(most_in_a_minute(&at) <= 6, "{at:?}");
        assert!(at.len() >= 30, "given up: {at:?}");
    }

    /// Lags without end and reads that work: one every half minute. Seen red
    /// without the pause.
    #[tokio::test(start_paused = true)]
    async fn good_reads_under_constant_lag_are_half_a_minute_apart() {
        let at = reads(Duration::from_secs(500), 0).await;
        assert!(at.windows(2).all(|w| w[1] - w[0] >= PAUSE), "{at:?}");
        assert!((15..=18).contains(&at.len()), "{at:?}");
    }

    /// A lag after a read is remembered and read after the pause; one lag
    /// is read once, and again only while the read fails.
    #[tokio::test(start_paused = true)]
    async fn a_lag_after_a_read_is_read_later() {
        let one = reads(Duration::from_millis(10), 0).await;
        assert_eq!(one.len(), 1, "{one:?}");
        let failed_twice = reads(Duration::from_millis(10), 2).await;
        assert_eq!(failed_twice.len(), 3, "{failed_twice:?}");
        let later = reads(Duration::from_secs(2), 0).await;
        assert_eq!(later.len(), 2, "{later:?}");
    }
}
