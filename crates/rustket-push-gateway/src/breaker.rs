//! A breaker per peer (Rocket.Chat's gateway, Google): when a peer gives no answer
//! several times in a row, it is not asked for a while, so that its silence does not
//! hold the few places the Rocket.Chat server has for requests to its gateway.

use std::sync::{Arc, Mutex, MutexGuard};

use crate::clock::Clock;
use crate::limits::{BREAKER_FAILURES, BREAKER_PAUSE_SECS};

#[derive(Default)]
struct State {
    /// Calls without an answer in a row, while closed.
    failures: u32,
    /// Open: no call but a trial from this monotonic time on.
    open: Option<u64>,
    /// While open: a trial is under way.
    trial: bool,
    /// Calls refused since it opened.
    refused: u64,
    /// Changes when it opens or closes: a call that began before counts no failure.
    epoch: u64,
}

pub struct Breaker {
    peer: &'static str,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

impl Breaker {
    /// `peer` names the other side in the log.
    pub fn new(peer: &'static str, clock: Arc<dyn Clock>) -> Self {
        Self {
            peer,
            clock,
            state: Mutex::new(State::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // Each critical section is a few assignments; a poisoned state is still whole.
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Leave for one call; `None` while the peer is not to be asked. An `urgent` call is
    /// let through all the same: a push that the server would not try again.
    pub fn enter(&self, urgent: bool) -> Option<Pass<'_>> {
        let now = self.clock.mono();
        let mut st = self.lock();
        let trial = match st.open {
            None => false,
            Some(until) if now >= until && !st.trial => {
                st.trial = true;
                true
            }
            Some(_) if urgent => false,
            Some(_) => {
                st.refused += 1;
                return None;
            }
        };
        Some(Pass {
            breaker: self,
            epoch: st.epoch,
            trial,
        })
    }

    /// The peer answered, whatever it said and whichever call it was.
    pub fn answered(&self) {
        let refused = {
            let mut st = self.lock();
            st.failures = 0;
            if st.open.take().is_none() {
                return;
            }
            st.trial = false;
            st.epoch += 1;
            std::mem::take(&mut st.refused)
        };
        tracing::info!(
            peer = self.peer,
            refused,
            "answers again; asking it as before"
        );
    }
}

/// One call to the peer. Dropped without a verdict it counts for nothing, and a trial
/// leaves its turn to the next call.
pub struct Pass<'a> {
    breaker: &'a Breaker,
    epoch: u64,
    trial: bool,
}

impl Pass<'_> {
    /// The peer answered, whatever it said.
    pub fn answered(self) {
        self.breaker.answered();
    }

    /// No answer: a failed connection, a network error or the end of the call's time.
    pub fn failed(self) {
        let now = self.breaker.clock.mono();
        {
            let mut st = self.breaker.lock();
            if st.epoch != self.epoch {
                return;
            }
            if st.open.is_some() {
                // Only the trial starts the pause anew, not an urgent call beside it.
                if self.trial {
                    st.open = Some(now.saturating_add(BREAKER_PAUSE_SECS));
                }
                return;
            }
            st.failures += 1;
            if st.failures < BREAKER_FAILURES {
                return;
            }
            st.failures = 0;
            st.open = Some(now.saturating_add(BREAKER_PAUSE_SECS));
            st.epoch += 1;
        }
        tracing::warn!(
            peer = self.breaker.peer,
            failures = BREAKER_FAILURES,
            pause_secs = BREAKER_PAUSE_SECS,
            "no answer several times in a row; asking it only now and then until it answers"
        );
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        if self.trial {
            let mut st = self.breaker.lock();
            if st.epoch == self.epoch {
                st.trial = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::ManualClock;

    fn breaker() -> (Arc<ManualClock>, Breaker) {
        let clock = Arc::new(ManualClock::new(0));
        (clock.clone(), Breaker::new("test", clock))
    }

    fn fail(b: &Breaker, times: u32) {
        for _ in 0..times {
            b.enter(false).expect("closed").failed();
        }
    }

    #[test]
    fn opens_after_ten_failures_in_a_row() {
        let (_c, b) = breaker();
        fail(&b, BREAKER_FAILURES - 1);
        b.enter(false).expect("closed").answered();
        fail(&b, BREAKER_FAILURES - 1);
        // no verdict changes nothing
        drop(b.enter(false).expect("closed"));
        b.enter(false).expect("closed").failed();
        assert!(b.enter(false).is_none());
    }

    #[test]
    fn one_trial_after_the_pause() {
        let (c, b) = breaker();
        fail(&b, BREAKER_FAILURES);
        c.advance(BREAKER_PAUSE_SECS - 1);
        assert!(b.enter(false).is_none());
        c.advance(1);
        let trial = b.enter(false).expect("trial");
        assert!(b.enter(false).is_none(), "one trial at a time");
        // a failed trial starts the pause anew
        trial.failed();
        assert!(b.enter(false).is_none());
        c.advance(BREAKER_PAUSE_SECS);
        // a trial without a verdict leaves its turn
        drop(b.enter(false).expect("trial"));
        b.enter(false).expect("trial").answered();
        let (x, y) = (b.enter(false), b.enter(false));
        assert!(x.is_some() && y.is_some(), "closed again");
        drop((x, y));
        fail(&b, BREAKER_FAILURES - 1);
        assert!(b.enter(false).is_some());
    }

    #[test]
    fn calls_from_before_a_change_count_no_failure() {
        let (c, b) = breaker();
        let old: Vec<Pass<'_>> = (0..30).map(|_| b.enter(false).expect("closed")).collect();
        fail(&b, BREAKER_FAILURES);
        c.advance(BREAKER_PAUSE_SECS);
        b.enter(false).expect("trial").answered();
        for p in old {
            p.failed();
        }
        assert!(b.enter(false).is_some());
        // but an answer to an old call says that the peer is there
        let old = b.enter(false).expect("closed");
        fail(&b, BREAKER_FAILURES);
        assert!(b.enter(false).is_none());
        old.answered();
        assert!(b.enter(false).is_some());
    }

    #[test]
    fn an_urgent_call_passes_and_moves_no_pause() {
        let (c, b) = breaker();
        fail(&b, BREAKER_FAILURES);
        c.advance(BREAKER_PAUSE_SECS - 1);
        b.enter(true).expect("urgent").failed();
        assert!(b.enter(false).is_none());
        c.advance(1);
        // the pause is over when it would have been
        let trial = b.enter(false).expect("trial");
        b.enter(true).expect("urgent beside the trial").failed();
        assert!(b.enter(false).is_none(), "still one trial");
        trial.failed();
        // its answer closes the breaker
        b.enter(true).expect("urgent").answered();
        assert!(b.enter(false).is_some());
    }
}
