//! Sign-outs and other revocations on their way to a server: quitting waits a
//! moment for them, since a login they do not end stays valid there.

use std::future::Future;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::watch;

/// How long quitting waits. The window does not answer meanwhile.
const QUIT_REVOKE: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
struct Count {
    running: Mutex<usize>,
    ended: Condvar,
}

/// The revocations of one app that have not ended.
#[derive(Debug, Clone)]
pub(crate) struct Revocations {
    count: Arc<Count>,
    /// Set once the program ends.
    quit: Arc<watch::Sender<bool>>,
    /// [`QUIT_REVOKE`], but for tests.
    pub(crate) limit: Duration,
}

impl Default for Revocations {
    fn default() -> Self {
        Self {
            count: Arc::default(),
            quit: Arc::new(watch::Sender::new(false)),
            limit: QUIT_REVOKE,
        }
    }
}

/// One of them, until it is dropped.
struct Running(Arc<Count>);

impl Drop for Running {
    fn drop(&mut self) {
        let mut running = self
            .0
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *running -= 1;
        self.0.ended.notify_all();
    }
}

impl Revocations {
    /// `revocation`, counted from now (not from its first poll) until it has
    /// ended, also by a panic, or is dropped.
    pub(crate) fn track<F: Future>(
        &self,
        revocation: F,
    ) -> impl Future<Output = F::Output> + use<F> {
        let count = self.count.clone();
        *count.running.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        let running = Running(count);
        async move {
            let _running = running;
            revocation.await
        }
    }

    /// Ends when the program does ([`Self::wait`]): what may precede a
    /// revocation then leaves it its time.
    pub(super) fn quitting(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut quit = self.quit.subscribe();
        async move {
            let _ = quit.wait_for(|quit| *quit).await;
        }
    }

    /// Blocks until none is running, for [`Self::limit`] at most.
    pub(super) fn wait(&self) {
        self.quit.send_replace(true);
        let running = self.count.running.lock();
        let running = running.unwrap_or_else(PoisonError::into_inner);
        let (left, _) = self
            .count
            .ended
            .wait_timeout_while(running, self.limit, |n| *n > 0)
            .unwrap_or_else(PoisonError::into_inner);
        if *left > 0 {
            tracing::warn!(count = *left, "quitting before every sign-out has ended");
        }
    }

    #[cfg(test)]
    pub(crate) fn running(&self) -> usize {
        *self
            .count
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "revocations_tests.rs"]
mod tests;
