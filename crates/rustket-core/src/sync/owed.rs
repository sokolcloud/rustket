//! The parts of a sync that may fail, or be late, without failing it. Such a
//! part leaves what the workspace knew as it was and is owed: the workspace
//! keeps the set ([`Workspace::owed`]), the next sync asks it again, and
//! until one does [`OwedDriver`] says when to ask the owed parts alone (not
//! those the server refused: they wait for the next sync).

use std::time::Duration;

use rocketchat::{RcDate, spread};

use crate::Workspace;

/// First delay before the owed parts are asked again (doubles per attempt).
pub const OWED_RETRY_MIN: Duration = Duration::from_secs(30);
/// Upper bound of that delay, the server's own `retry_after` included, before
/// its spread ([`spread`]).
pub const OWED_RETRY_MAX: Duration = Duration::from_secs(600);
/// Lower bound of a server's `retry_after` (computed from its clock).
const RETRY_AFTER_MIN: Duration = Duration::from_secs(5);

/// A set of optional parts of a sync.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Parts(u8);

impl Parts {
    pub const NONE: Self = Self(0);
    pub const ME: Self = Self(1);
    pub const SERVER_INFO: Self = Self(1 << 1);
    pub const SETTINGS: Self = Self(1 << 2);
    pub const PERMISSIONS: Self = Self(1 << 3);
    pub const ROLES: Self = Self(1 << 4);
    pub const CUSTOM_EMOJI: Self = Self(1 << 5);
    pub const CUSTOM_STATUSES: Self = Self(1 << 6);
    pub const PRESENCE: Self = Self(1 << 7);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub(crate) fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl std::ops::BitOr for Parts {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// What a sync did not bring.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Owed {
    pub parts: Parts,
    /// Those of `parts` worth asking again before the next sync: the server
    /// was not reached, failed, was late or limited the request.
    pub retry: Parts,
    /// The longest wait a rate limiter of the server asked for.
    pub retry_after: Option<Duration>,
    /// The presence of everyone was asked and did not come (a long list on a
    /// slow link): asked alone, only that of the DM partners is, and of them
    /// only those that did not come yet (`Workspace::partners_owed`).
    pub partners_only: bool,
}

impl Owed {
    /// `part` came another way.
    pub(crate) fn settle(&mut self, part: Parts) {
        self.parts = self.parts.without(part);
        self.retry = self.retry.without(part);
    }

    /// `part` is still owed, worth asking again.
    pub(crate) fn owe(&mut self, part: Parts) {
        self.parts = self.parts | part;
        self.retry = self.retry | part;
    }

    pub(super) fn note(&mut self, part: Parts, error: &rocketchat::Error) {
        self.parts = self.parts | part;
        if !is_final(error) {
            self.retry = self.retry | part;
        }
        if let rocketchat::Error::RateLimited { retry_after, .. } = error {
            self.retry_after = self.retry_after.max(*retry_after);
        }
    }
}

/// The same request would be answered the same way: refused by the server,
/// or an answer past the client's bounds.
fn is_final(error: &rocketchat::Error) -> bool {
    use rocketchat::Error;
    match error {
        Error::Status { status, .. } | Error::Api { status, .. } => {
            (400..500).contains(status) && *status != 408
        }
        // A gateway's page is no answer of the server.
        Error::Unauthorized { code, .. } => code.is_some() || error.is_not_logged_in(),
        Error::Refused | Error::BodyTooLarge => true,
        _ => false,
    }
}

/// From where a sync asks: rooms, subscriptions and presence from `since`;
/// permissions and custom emoji each from its own last success, in full
/// (`None`) until it had one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncSince {
    pub since: RcDate,
    pub permissions: Option<RcDate>,
    pub custom_emoji: Option<RcDate>,
    /// What the last sync did not bring ([`Workspace::owed`]): a presence is
    /// asked in full, the server's info at all only when it is owed.
    pub owed: Parts,
    /// The DM partners, when only their presence is asked
    /// ([`Owed::partners_only`]).
    pub partners: Option<Vec<String>>,
}

/// Everything from `since`, nothing owed.
impl From<RcDate> for SyncSince {
    fn from(since: RcDate) -> Self {
        Self {
            since,
            permissions: Some(since),
            custom_emoji: Some(since),
            owed: Parts::NONE,
            partners: None,
        }
    }
}

impl SyncSince {
    /// A delta of `ws` from `since` ([`super::Fetch::Delta`]).
    pub fn of(ws: &Workspace, since: RcDate) -> Self {
        let (permissions, custom_emoji) = ws.part_sinces();
        Self {
            since,
            permissions,
            custom_emoji,
            owed: ws.owed().parts,
            partners: None,
        }
    }

    /// The parts to ask alone now ([`Owed::retry`]), for
    /// [`super::fetch_owed`]; `None` when there is none, or nothing was
    /// loaded yet (the full load comes first).
    pub fn owed_by(ws: &Workspace) -> Option<Self> {
        let since = ws.last_sync()?;
        let owed = ws.owed().retry;
        let partners = owed.contains(Parts::PRESENCE) && ws.owed().partners_only;
        (!owed.is_empty()).then(|| Self {
            owed,
            partners: partners.then(|| ws.partners_owed()),
            ..Self::of(ws, since)
        })
    }
}

/// When to ask the owed parts again: `seq` names the retry, so that a timer
/// or an answer that comes after a newer sync started does nothing
/// ([`OwedDriver::is_current`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwedRetry {
    pub seq: u64,
    pub delay: Duration,
}

/// The retries of the owed parts of one server session, beside its
/// [`super::SyncDriver`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OwedDriver {
    /// Retries scheduled since the last sync, or since nothing was owed.
    attempt: u32,
    seq: u64,
}

impl OwedDriver {
    /// A sync starts, which asks the owed parts itself, or the session ends:
    /// a scheduled or running retry counts no more.
    pub fn cancel(&mut self) {
        self.attempt = 0;
        self.seq += 1;
    }

    /// After a sync or a retry was applied and no other sync runs: the next
    /// retry, if any part is worth one.
    pub fn schedule(&mut self, owed: Owed) -> Option<OwedRetry> {
        self.schedule_with(owed, spread::roll())
    }

    /// [`Self::schedule`] with the `roll` of the delay's spread.
    fn schedule_with(&mut self, owed: Owed, roll: f64) -> Option<OwedRetry> {
        self.seq += 1;
        if owed.retry.is_empty() {
            self.attempt = 0;
            return None;
        }
        self.attempt = self.attempt.saturating_add(1);
        Some(OwedRetry {
            seq: self.seq,
            delay: match owed.retry_after {
                Some(_) => spread::after_limit(delay(self.attempt, owed.retry_after), roll),
                None => spread::widen(delay(self.attempt, None), roll),
            },
        })
    }

    pub fn is_current(&self, seq: u64) -> bool {
        self.seq == seq
    }
}

/// The server's `retry_after` first; when it does not help, or there is
/// none, a doubling delay from [`OWED_RETRY_MIN`].
fn delay(attempt: u32, retry_after: Option<Duration>) -> Duration {
    let backoff = |n: u32| match n {
        0 => RETRY_AFTER_MIN,
        n => OWED_RETRY_MIN.saturating_mul(1 << (n - 1).min(8)),
    };
    match retry_after {
        Some(after) => after.max(backoff(attempt.saturating_sub(1))),
        None => backoff(attempt),
    }
    .min(OWED_RETRY_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn delays() {
        let plain: Vec<u64> = (1..=7).map(|a| delay(a, None).as_secs()).collect();
        assert_eq!(plain, [30, 60, 120, 240, 480, 600, 600]);
        assert_eq!(delay(u32::MAX, None), OWED_RETRY_MAX);
        // The server's word first, never in a tight loop, never for hours.
        assert_eq!(delay(1, Some(secs(12))), secs(12));
        assert_eq!(delay(1, Some(Duration::ZERO)), RETRY_AFTER_MIN);
        assert_eq!(delay(2, Some(Duration::ZERO)), secs(30));
        assert_eq!(delay(3, Some(secs(12))), secs(60));
        assert_eq!(delay(1, Some(secs(86_400))), OWED_RETRY_MAX);
    }

    #[test]
    fn a_retry_ends_with_a_newer_sync_and_with_the_success() {
        let owed = Owed {
            parts: Parts::PERMISSIONS,
            retry: Parts::PERMISSIONS,
            ..Owed::default()
        };
        let mut d = OwedDriver::default();
        assert_eq!(d.schedule(Owed::default()), None);
        let first = d.schedule_with(owed, 0.0).map(|r| (r.seq, r.delay));
        let Some((seq, delay)) = first else {
            panic!("nothing scheduled");
        };
        assert_eq!(delay, secs(30));
        assert!(d.is_current(seq));
        assert_eq!(d.schedule_with(owed, 0.0).map(|r| r.delay), Some(secs(60)));
        assert!(!d.is_current(seq));
        d.cancel();
        assert_eq!(d.schedule_with(owed, 0.0).map(|r| r.delay), Some(secs(30)));
        assert_eq!(d.schedule(Owed::default()), None);
        assert_eq!(d.schedule_with(owed, 0.0).map(|r| r.delay), Some(secs(30)));
    }

    #[test]
    fn a_retry_is_spread() {
        let retry = |retry_after, roll| {
            let owed = Owed {
                parts: Parts::ROLES,
                retry: Parts::ROLES,
                retry_after,
                ..Owed::default()
            };
            let retry = OwedDriver::default().schedule_with(owed, roll);
            retry.map(|r| r.delay)
        };
        assert_eq!(retry(None, 0.0), Some(secs(30)));
        assert_eq!(retry(None, 1.0), Some(secs(33)));
        assert_eq!(retry(Some(secs(12)), 0.0), Some(secs(12)));
        assert_eq!(retry(Some(secs(12)), 1.0), Some(secs(15)));
    }

    #[test]
    fn owed_keeps_the_longest_wait() {
        let limited = |s| rocketchat::Error::RateLimited {
            retry_after: Some(secs(s)),
            message: None,
        };
        let mut owed = Owed::default();
        owed.note(Parts::ROLES, &limited(9));
        owed.note(Parts::SETTINGS, &limited(40));
        owed.note(Parts::ME, &rocketchat::Error::Timeout("test"));
        assert_eq!(owed.retry_after, Some(secs(40)));
        assert!(owed.parts.contains(Parts::ROLES | Parts::SETTINGS));
        assert!(owed.parts.contains(Parts::ME));
        assert!(!owed.parts.contains(Parts::PRESENCE));
        assert_eq!(owed.retry, owed.parts);
    }

    /// What the server refuses is owed to the next sync, not asked again and
    /// again until then.
    #[test]
    fn refused_parts_are_not_retried_alone() {
        use rocketchat::Error;
        let status = |status| Error::Status {
            status,
            body: String::new(),
        };
        let retried = |e: &Error| {
            let mut owed = Owed::default();
            owed.note(Parts::ROLES, e);
            assert_eq!(owed.parts, Parts::ROLES, "{e:?}");
            !owed.retry.is_empty()
        };
        for e in [
            status(403),
            status(404),
            Error::Refused,
            Error::BodyTooLarge,
            // Rocket.Chat's own 401: without a session, without a permission.
            Error::from_response(
                401,
                None,
                br#"{"message":"You must be logged in to do this."}"#,
            ),
            Error::from_response(401, None, br#"{"error":"unauthorized"}"#),
        ] {
            assert!(!retried(&e), "{e:?}");
        }
        for e in [
            status(408),
            status(500),
            status(502),
            Error::Timeout("test"),
            // A gateway's.
            Error::from_response(401, None, b"<html>sign in</html>"),
            Error::from_response(401, None, b""),
        ] {
            assert!(retried(&e), "{e:?}");
        }
    }
}
