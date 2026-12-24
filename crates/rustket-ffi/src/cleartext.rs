//! Cleartext servers only when the host allows them. A release build of an
//! app talks to its servers over HTTPS, except on the device itself
//! (loopback); a debug build turns the switch on (`Rustket.set_allow_cleartext`),
//! since the dev server is plain HTTP (`http://10.0.2.2:3000` from the Android
//! emulator). The platforms' own cleartext policies do not cover the core's
//! sockets.
//!
//! Every place where the facade turns a server address into traffic asks
//! [`check`] first, before anything is sent: `server_info` and the probe
//! (`server.rs`), every REST client of an account (`account::session::client`:
//! the login options, logins, two-factor rounds, browser-login polls, link
//! lookups, revokes, and the client the account keeps for history, sends,
//! read marks and assets), the start of a session (`account::session::start`,
//! also its REST client; a refused start and a suspension drop the client the
//! account kept) and `fetch_asset`. A browser login and a password login of such a server
//! are refused at their start. Redirects cannot leave HTTPS (API calls follow
//! only same-origin redirects, downloads refuse a downgrade), and the
//! downloads of a loopback `http://` server follow no redirect to another
//! origin while the switch is off ([`rest_config`]).
//!
//! Turned off while a session runs, the switch cuts nothing that already
//! runs: the session (its reconnects, history pages, sends and read marks
//! over the client made before, and a sign-out's revoke through the running
//! session) and a browser login's poll go on until they end; only
//! `fetch_asset` and a revoke without a session are checked at every call.

use std::sync::atomic::Ordering;

use rocketchat::rest::RestConfig;
use rocketchat::{ServerUrl, SessionOptions, bound};
use rustket_core::session::SessionConfig;
use url::Host;

use crate::{AppShared, FfiError, Rustket};

/// The reason of the refusal. Never the address: it may carry credentials.
const REFUSED: &str = "this app connects to servers over HTTPS only (http:// only on this device)";

/// Whether `url` names this device: `localhost` (exactly that name, not a
/// subdomain; `ServerUrl` has already dropped a trailing dot, so
/// `localhost.` is `localhost` and the traffic goes there), an address in
/// `127.0.0.0/8` in any form the URL parser accepts, `::1`, or an
/// IPv4-mapped IPv6 address in `127.0.0.0/8`. A name that merely resolves
/// to loopback does not count: the check never resolves names.
pub(crate) fn is_loopback(url: &ServerUrl) -> bool {
    match url.url().host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        None => false,
    }
}

/// `Ok` for `https://`, for a loopback address and, with `allowed`, for any
/// `http://` address; otherwise `CleartextNotAllowed`.
pub(crate) fn check(allowed: bool, url: &ServerUrl) -> Result<(), FfiError> {
    if allowed || url.is_https() || is_loopback(url) {
        return Ok(());
    }
    Err(FfiError::CleartextNotAllowed {
        reason: REFUSED.to_owned(),
    })
}

/// The REST settings of a client for `url`: a download from an `http://`
/// server, while cleartext is not allowed (so a loopback one), follows no
/// redirect to another origin (host or port), which could be a cleartext
/// address elsewhere. What a record and an answer may weigh are the phones'
/// bounds, for every server.
pub(crate) fn rest_config(allowed: bool, url: &ServerUrl) -> RestConfig {
    let mut config = RestConfig::default();
    if !allowed && !url.is_https() {
        config.max_foreign_redirects = 0;
    }
    config.element_weight_cap = bound::PHONE_ELEMENT_CAP;
    config.answer_kept_cap = bound::PHONE_ANSWER_KEPT_CAP;
    config
}

/// The settings of a session with `url`: its REST client's are
/// [`rest_config`]'s, and a frame, the unread frames together and the events
/// waiting for the account each weigh at most what a phone can hold.
pub(crate) fn session_config(allowed: bool, url: &ServerUrl) -> SessionConfig {
    SessionConfig {
        options: SessionOptions {
            max_frame_weight: bound::PHONE_ELEMENT_CAP as u64,
            event_weight_capacity: bound::PHONE_ELEMENT_CAP as u64,
            ..SessionOptions::default()
        },
        rest: rest_config(allowed, url),
    }
}

impl AppShared {
    pub(crate) fn cleartext_allowed(&self) -> bool {
        self.allow_cleartext.load(Ordering::SeqCst)
    }
}

#[uniffi::export]
impl Rustket {
    /// Allows `http://` servers that are not this device; off by default
    /// and not saved, so it holds only for this `Rustket`. Only a debug
    /// build turns it on, before `start` (a restored account connects at
    /// once). Off, the facade sends nothing over `http://` to a server that
    /// is not loopback (`localhost`, `127.0.0.0/8`, `::1`): `server_info`,
    /// `probe_server`, the login calls, `begin_browser_login`, the session
    /// and `fetch_asset` fail with `CleartextNotAllowed`. `https://` and
    /// loopback addresses are never affected. An account configured with
    /// such an address stays listed and removable: signed out, its
    /// `LoginScreen.options_error` is `CleartextNotAllowed` once the app is
    /// not suspended; signed in, its
    /// `connection` is `Failed` with that error. Turned on later, the
    /// account connects on `Account.reconnect()`. Turned off, a running
    /// session goes on and requests already sent finish, but nothing new
    /// starts.
    pub fn set_allow_cleartext(&self, allow: bool) {
        self.shared.allow_cleartext.store(allow, Ordering::SeqCst);
    }

    /// Whether `http://` servers that are not this device are allowed
    /// (`set_allow_cleartext`).
    pub fn allows_cleartext(&self) -> bool {
        self.shared.cleartext_allowed()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn url(s: &str) -> ServerUrl {
        ServerUrl::parse(s).unwrap()
    }

    #[test]
    fn loopback_is_this_device_only() {
        for s in [
            "http://localhost:3000",
            "http://LOCALHOST",
            // `ServerUrl` drops the dot: the requests go to `localhost`.
            "http://localhost.",
            "http://127.0.0.1:3000",
            "http://127.1.2.3",
            "http://2130706433",
            "http://0x7f.1",
            "http://[::1]:3000",
            "http://[0:0:0:0:0:0:0:1]",
            "http://[::ffff:127.0.0.1]",
        ] {
            assert!(is_loopback(&url(s)), "{s}");
        }
        for s in [
            "http://localhost.localdomain",
            "http://foo.localhost",
            "http://localhost.example.com",
            "http://127.0.0.1.nip.io",
            "http://10.0.2.2:3000",
            "http://192.168.1.10",
            "http://0.0.0.0",
            "http://[::]",
            "http://[::ffff:10.0.0.1]",
            "http://[fe80::1]",
            "http://chat.example.com",
        ] {
            assert!(!is_loopback(&url(s)), "{s}");
        }
    }

    #[test]
    fn only_cleartext_elsewhere_is_refused() {
        for s in [
            "https://chat.example.com",
            "https://10.0.2.2",
            "http://localhost:3000",
            "http://127.0.0.1:1",
            "http://[::1]",
        ] {
            assert_eq!(check(false, &url(s)), Ok(()), "{s}");
        }
        for s in [
            "http://chat.example.com",
            "http://10.0.2.2:3000",
            "http://localhost.localdomain",
        ] {
            assert!(
                matches!(
                    check(false, &url(s)),
                    Err(FfiError::CleartextNotAllowed { .. })
                ),
                "{s}"
            );
            assert_eq!(check(true, &url(s)), Ok(()), "{s}");
        }
        // A scheme-less address is https (`ServerUrl::parse`): never refused.
        assert_eq!(check(false, &url("chat.example.com:3000")), Ok(()));
    }

    /// The refusal's shape: its kind, a reason that names no address.
    #[test]
    fn refusal_names_no_address() {
        let e = check(false, &url("http://chat.example.com/sub")).unwrap_err();
        let FfiError::CleartextNotAllowed { reason } = &e else {
            panic!("{e:?}");
        };
        assert!(!reason.contains("example"), "{reason}");
        assert!(!e.to_string().contains("example"), "{e}");
        let info = crate::ErrorInfo::from(&e);
        assert_eq!(info.kind, crate::ErrorKind::CleartextNotAllowed);
        assert_eq!(info.reason.as_deref(), Some(REFUSED));
    }

    #[test]
    fn loopback_downloads_follow_no_foreign_redirect_while_refused() {
        let default = RestConfig::default().max_foreign_redirects;
        assert_eq!(
            rest_config(false, &url("http://127.0.0.1:1")).max_foreign_redirects,
            0
        );
        assert_eq!(
            rest_config(true, &url("http://127.0.0.1:1")).max_foreign_redirects,
            default
        );
        assert_eq!(
            rest_config(false, &url("https://chat.example.com")).max_foreign_redirects,
            default
        );
    }
}
