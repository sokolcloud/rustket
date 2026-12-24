//! Accounts without a connection, as the tray tells them: an account counts
//! after it has been without one for [`PATIENCE`] of the computer being
//! awake. The time starts anew after a sleep, since a connection needs a
//! moment to come back then.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::i18n::t;
use rustket_core::ServerId;
use rustket_core::session::watch::{MIN_SLEEP, Senses};

/// How long an account may be without a connection before the tray says so.
pub const PATIENCE: Duration = Duration::from_secs(60);
/// How often the time is looked at while an account is without a connection.
pub const TICK: Duration = Duration::from_secs(10);

/// The longest account name in the line, in characters.
const MAX_NAME: usize = 24;
/// The accounts named in the line; the rest is a number.
const MAX_NAMES: usize = 2;

/// A signed-in account as the app sees it now.
#[derive(Debug, Clone, Copy)]
pub struct Account<'a> {
    pub id: &'a ServerId,
    pub name: &'a str,
    pub connected: bool,
}

#[derive(Debug)]
struct Down {
    since: Instant,
    told: bool,
}

#[derive(Debug)]
pub struct Offline {
    senses: Senses,
    down: BTreeMap<ServerId, Down>,
    last_tick: Instant,
}

impl Default for Offline {
    fn default() -> Self {
        Self::new(Senses::system())
    }
}

impl Offline {
    fn new(senses: Senses) -> Self {
        Self {
            senses,
            down: BTreeMap::new(),
            last_tick: Instant::now(),
        }
    }

    /// Takes over which of the signed-in `accounts` are connected, and gives
    /// the line about those that have been without a connection for long.
    pub fn follow(&mut self, accounts: &[Account<'_>], now: Instant) -> Option<String> {
        let was_quiet = self.down.is_empty();
        self.down
            .retain(|id, _| accounts.iter().any(|a| a.id == id && !a.connected));
        for a in accounts.iter().filter(|a| !a.connected) {
            if !self.down.contains_key(a.id) {
                self.down.insert(
                    a.id.clone(),
                    Down {
                        since: now,
                        told: false,
                    },
                );
            }
        }
        if was_quiet && !self.down.is_empty() {
            // The ticks begin; an earlier sleep is not of this time.
            self.last_tick = now;
            let _ = (self.senses.slept)(Duration::ZERO);
        }
        let told = |id: &ServerId| self.down.get(id).is_some_and(|d| d.told);
        let names: Vec<&str> = accounts
            .iter()
            .filter(|a| told(a.id))
            .map(|a| a.name)
            .collect();
        line(&names, accounts.len())
    }

    /// Whether [`Self::tick`] is wanted every [`TICK`].
    pub fn wants_ticks(&self) -> bool {
        !self.down.is_empty()
    }

    /// Looks at the time.
    pub fn tick(&mut self, now: Instant) {
        let late = now.duration_since(self.last_tick).saturating_sub(TICK);
        self.last_tick = now;
        // Two clocks read one after the other differ a little, always.
        let slept = (self.senses.slept)(late) >= MIN_SLEEP;
        for d in self.down.values_mut() {
            if slept {
                d.since = now;
            }
            d.told = now.duration_since(d.since) >= PATIENCE;
        }
    }
}

/// The line: without names while there is only one account.
fn line(names: &[&str], accounts: usize) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    if accounts == 1 {
        return Some(t!("desktop.tray_offline").into_owned());
    }
    let mut servers = names
        .iter()
        .take(MAX_NAMES)
        .map(|n| short_name(n))
        .collect::<Vec<_>>()
        .join(", ");
    if names.len() > MAX_NAMES {
        servers.push_str(&format!(" +{}", names.len() - MAX_NAMES));
    }
    Some(t!("desktop.tray_offline_servers", servers = servers).into_owned())
}

/// A server's name in one short line. Some tray hosts read a tooltip as
/// markup, so no angle brackets.
fn short_name(name: &str) -> String {
    let mut chars = name.trim().chars().map(|c| match c {
        '<' => '‹',
        '>' => '›',
        c if c.is_control() => ' ',
        c => c,
    });
    let mut out: String = chars.by_ref().take(MAX_NAME).collect();
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    /// An [`Offline`] whose machine slept when the flag is set; else its
    /// clocks differ by as little as real ones do after a sleep.
    fn offline() -> (Offline, Arc<AtomicBool>) {
        let slept = Arc::new(AtomicBool::new(false));
        let flag = slept.clone();
        let senses = Senses {
            slept: Box::new(move |_| {
                if flag.swap(false, Ordering::Relaxed) {
                    Duration::from_secs(3600)
                } else {
                    Duration::from_nanos(50)
                }
            }),
            local: Box::new(|_, _| None),
        };
        (Offline::new(senses), slept)
    }

    fn account<'a>(id: &'a ServerId, connected: bool) -> Account<'a> {
        Account {
            id,
            name: &id.0,
            connected,
        }
    }

    /// Ticks for `secs` from `now` and returns the time after them.
    fn wait(o: &mut Offline, mut now: Instant, secs: u64) -> Instant {
        for _ in 0..secs / TICK.as_secs() {
            now += TICK;
            o.tick(now);
        }
        now
    }

    #[test]
    fn a_minute_without_a_connection_is_told_until_it_is_back() {
        rust_i18n::set_locale("en");
        let (mut o, _) = offline();
        let a = ServerId("a".into());
        let now = Instant::now();
        assert_eq!(o.follow(&[account(&a, true)], now), None);
        assert!(!o.wants_ticks());
        assert_eq!(o.follow(&[account(&a, false)], now), None);
        assert!(o.wants_ticks());
        let now = wait(&mut o, now, 50);
        assert_eq!(o.follow(&[account(&a, false)], now), None);
        let now = wait(&mut o, now, 10);
        assert_eq!(
            o.follow(&[account(&a, false)], now).as_deref(),
            Some("No connection")
        );
        assert_eq!(o.follow(&[account(&a, true)], now), None);
        assert!(!o.wants_ticks());
        // A new loss has its own minute.
        assert_eq!(o.follow(&[account(&a, false)], now), None);
        let now = wait(&mut o, now, 50);
        assert_eq!(o.follow(&[account(&a, false)], now), None);
        // Signed out: nothing to say.
        let now = wait(&mut o, now, 10);
        assert_eq!(o.follow(&[], now), None);
        assert!(!o.wants_ticks());
    }

    /// The minute counts from the wake-up, also for an account that was told
    /// before the sleep.
    #[test]
    fn a_sleep_starts_the_minute_anew() {
        let (mut o, slept) = offline();
        let a = ServerId("a".into());
        let gone = [account(&a, false)];
        let now = Instant::now();
        let _ = o.follow(&gone, now);
        let now = wait(&mut o, now, 50);
        slept.store(true, Ordering::Relaxed);
        let now = wait(&mut o, now + Duration::from_secs(3600), 60);
        assert_eq!(o.follow(&gone, now), None, "50 s awake");
        let now = wait(&mut o, now, 10);
        assert!(o.follow(&gone, now).is_some());
        slept.store(true, Ordering::Relaxed);
        let now = wait(&mut o, now, 10);
        assert_eq!(o.follow(&gone, now), None, "awake again");
        let now = wait(&mut o, now, 60);
        assert!(o.follow(&gone, now).is_some());
    }

    /// A sleep before the connection was lost is none of its minute.
    #[test]
    fn an_earlier_sleep_does_not_count() {
        let (mut o, slept) = offline();
        let a = ServerId("a".into());
        slept.store(true, Ordering::Relaxed);
        let now = Instant::now() + Duration::from_secs(9000);
        let _ = o.follow(&[account(&a, false)], now);
        let now = wait(&mut o, now, 60);
        assert!(o.follow(&[account(&a, false)], now).is_some());
    }

    #[test]
    fn several_accounts_are_named() {
        rust_i18n::set_locale("en");
        let ids: Vec<ServerId> = ["Work", "Club", "Family", "School"]
            .map(|s| ServerId(s.into()))
            .to_vec();
        let (mut o, _) = offline();
        let some = |down: usize| -> Vec<Account<'_>> {
            ids.iter()
                .enumerate()
                .map(|(i, id)| account(id, i >= down))
                .collect()
        };
        let mut now = Instant::now();
        for (down, want) in [
            (1, "No connection: Work"),
            (2, "No connection: Work, Club"),
            (4, "No connection: Work, Club +2"),
        ] {
            let _ = o.follow(&some(down), now);
            now = wait(&mut o, now, 60);
            assert_eq!(o.follow(&some(down), now).as_deref(), Some(want));
        }
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(short_name(" Work\nchat <b> "), "Work chat ‹b›");
        let long = short_name(&"я".repeat(300));
        assert_eq!(long.chars().count(), MAX_NAME);
        assert!(long.ends_with('…'));
        assert_eq!(short_name(&"я".repeat(MAX_NAME)), "я".repeat(MAX_NAME));
    }
}
