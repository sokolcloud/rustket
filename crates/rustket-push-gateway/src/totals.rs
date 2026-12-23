//! What the log says in numbers: what became of the pushes, and reports held to one
//! line per interval.

use std::sync::Mutex;

use crate::limits::TOTALS_REPORT_SECS;

/// What became of one push request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// Firebase took it.
    Sent,
    /// Rocket.Chat's gateway took it.
    Relayed,
    /// Answered 406: the server deletes the token.
    TokenGone,
    /// Rocket.Chat's gateway answered something else.
    UpstreamRefused,
    /// No usable answer from Rocket.Chat's gateway, or not asked for that reason.
    UpstreamSilent,
    /// Firebase refused it, failed or was not asked.
    FirebaseFailed,
    /// Refused by the gateway: a body it cannot use, a foreign workspace.
    Refused,
    /// Too many requests at once, or the deadline.
    Overdue,
}

const FATES: usize = Fate::Overdue as usize + 1;

struct Counted {
    since: u64,
    by_fate: [u64; FATES],
}

/// Pushes by fate since the last line. The line comes with a push, so a quiet gateway
/// writes none.
pub struct Totals(Mutex<Counted>);

impl Totals {
    pub fn new(now: u64) -> Self {
        Self(Mutex::new(Counted {
            since: now,
            by_fate: [0; FATES],
        }))
    }

    pub fn note(&self, fate: Fate, now: u64) {
        let (seconds, n) = {
            let mut c = self.0.lock().unwrap_or_else(|p| p.into_inner());
            c.by_fate[fate as usize] += 1;
            let seconds = now.saturating_sub(c.since);
            if seconds < TOTALS_REPORT_SECS {
                return;
            }
            c.since = now;
            (seconds, std::mem::replace(&mut c.by_fate, [0; FATES]))
        };
        let of = |f: Fate| n[f as usize];
        tracing::info!(
            seconds,
            sent = of(Fate::Sent),
            relayed = of(Fate::Relayed),
            token_gone = of(Fate::TokenGone),
            upstream_refused = of(Fate::UpstreamRefused),
            upstream_silent = of(Fate::UpstreamSilent),
            firebase_failed = of(Fate::FirebaseFailed),
            refused = of(Fate::Refused),
            overdue = of(Fate::Overdue),
            "pushes since the last such line"
        );
    }
}

/// Holds a repeated report to one line per interval.
#[derive(Default)]
pub struct Throttle {
    last: Option<u64>,
    held: u64,
}

impl Throttle {
    /// Whether to write a line now: the number of reports held back since the last one.
    pub fn note(&mut self, now: u64, interval: u64) -> Option<u64> {
        if self.last.is_some_and(|t| now < t.saturating_add(interval)) {
            self.held += 1;
            return None;
        }
        self.last = Some(now);
        Some(std::mem::take(&mut self.held))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_throttle_counts_what_it_holds_back() {
        let mut t = Throttle::default();
        assert_eq!(t.note(5, 60), Some(0));
        assert_eq!(t.note(5, 60), None);
        assert_eq!(t.note(64, 60), None);
        assert_eq!(t.note(65, 60), Some(2));
        assert_eq!(t.note(125, 60), Some(0));
    }
}
