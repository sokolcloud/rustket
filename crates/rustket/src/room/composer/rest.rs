//! Which press of Return, or of the button beside the field, counts. The same
//! press saves an edit and sends a message, and the end of an edit brings the
//! draft back at once: a second press meant for the save must not send it. The
//! phone apps have the rule in `mobile/rules/save-button.json`; here a change of
//! the text ends the rest, and a Return that may still be held down makes it
//! longer (the editor does not say that a press is a key's repeat).

use std::time::{Duration, Instant};

/// How long presses do not count after the field changed its owner or a
/// failure was said.
const REST: Duration = Duration::from_millis(800);
/// A key held down repeats itself first within this time, by the longest delay
/// of Windows (a second) and the usual ones elsewhere, and then within
/// [`REPEAT`]. One set to be slower than that outlasts the rest.
const FIRST_REPEAT: Duration = Duration::from_millis(1200);
const REPEAT: Duration = Duration::from_millis(600);

#[derive(Default)]
pub(super) struct Rest {
    /// Since when, and the text that stood in the field.
    since: Option<(Instant, String)>,
    /// Until when the next press may be the repeat of the last one.
    held: Option<Instant>,
}

impl Rest {
    pub(super) fn begin(&mut self, now: Instant, text: String) {
        self.since = Some((now, text));
    }

    /// The person used the field, which holds `text` now: when that is another
    /// one, the next press is meant for it.
    pub(super) fn typed(&mut self, text: impl FnOnce() -> String) {
        self.since.take_if(|(_, before)| *before != text());
    }

    #[cfg(test)]
    pub(super) fn end(&mut self) {
        self.since = None;
    }

    pub(super) fn counts(&mut self, now: Instant) -> bool {
        let resting = self.since.as_ref().is_some_and(|(since, _)| {
            now < *since + REST || self.held.is_some_and(|until| now < until)
        });
        if resting {
            self.held = self.held.max(Some(now + REPEAT));
        } else {
            self.since = None;
            self.held = Some(now + FIRST_REPEAT);
        }
        !resting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn begun(t: Instant) -> Rest {
        let mut rest = Rest::default();
        rest.begin(t, "draft".into());
        rest
    }

    #[test]
    fn a_press_counts_once_the_rest_is_over() {
        let t = Instant::now();
        assert!(Rest::default().counts(t), "nothing has changed yet");
        for (at, counts) in [(0, false), (400, false), (799, false), (800, true)] {
            assert_eq!(begun(t).counts(t + ms(at)), counts, "at {at}");
        }
    }

    #[test]
    fn only_another_text_ends_the_rest() {
        let t = Instant::now();
        let mut rest = begun(t);
        rest.typed(|| "draft".into());
        assert!(!rest.counts(t));
        rest.typed(|| "drafts".into());
        assert!(rest.counts(t));
    }

    /// The first repeat comes up to a second after the press, the others up to
    /// half a second after each other.
    #[test]
    fn a_key_held_down_does_not_outlast_the_rest() {
        let t = Instant::now();
        for (first, every) in [(250, 40), (660, 40), (1000, 40), (1000, 500)] {
            let mut rest = Rest::default();
            assert!(rest.counts(t));
            rest.begin(t, "draft".into());
            let mut last = 0;
            for n in (first..5_000).step_by(every) {
                assert!(!rest.counts(t + ms(n)), "{first}, {every}: at {n}");
                last = n;
            }
            assert!(rest.counts(t + ms(last + 600)));
        }
    }
}
