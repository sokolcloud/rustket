//! Cloneable error wrapper for messages and user-facing error texts.

use std::fmt;
use std::sync::Arc;

use crate::i18n::t;

/// A `rocketchat::Error` that can travel inside a (cloneable) iced message.
#[derive(Clone)]
pub struct Failure(pub Arc<rocketchat::Error>);

impl Failure {
    pub fn error(&self) -> &rocketchat::Error {
        &self.0
    }

    /// Localised, user-facing text.
    pub fn user_text(&self) -> String {
        user_text(&self.0)
    }

    /// Why a message was not sent, for its row.
    pub fn send_text(&self) -> String {
        send_text(&self.0)
    }
}

impl From<rocketchat::Error> for Failure {
    fn from(e: rocketchat::Error) -> Self {
        Self(Arc::new(e))
    }
}

impl fmt::Debug for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&*self.0, f)
    }
}

pub type Res<T> = Result<T, Failure>;

/// The result of an action whose answer carries a record, where only its
/// success is read (a join, a team room change): a record the gate refused
/// (`Error::Refused`) came with a success answer, so the server acted and
/// it reads as done. Any other error stays. Not for calls whose record is
/// used (`im.create`, room creation).
pub fn acted(r: Res<()>) -> Res<()> {
    match r {
        Err(f) if matches!(f.error(), rocketchat::Error::Refused) => {
            tracing::debug!("action done; its answer's record was refused");
            Ok(())
        }
        r => r,
    }
}

/// The server was not reached, or the connection broke while the answer's
/// body was read.
fn is_network(e: &rocketchat::Error) -> bool {
    matches!(e, rocketchat::Error::Http(h) if e.is_transient() || h.is_body() || h.is_decode())
}

/// Whether this computer has a proxy setting that is not followed and may be
/// why `server` is not reached: it goes direct, and never got there so in this
/// run.
fn proxy_left_out(server: &url::Url) -> bool {
    use rocketchat::proxy::{Entry, current, reached_directly};
    let rules = &current().rules;
    rules.unsupported().is_some()
        && matches!(rules.entry(server), Entry::Direct)
        && !reached_directly(server)
}

/// No connection was made, for the reason `what`; with a proxy setting that is
/// left out it is said after it what may help.
fn unreached_text(what: String, left_out: bool) -> String {
    if left_out {
        t!("errors.proxy_unsupported", what = what).into_owned()
    } else {
        what
    }
}

/// What the proxy did, and what helps.
pub fn proxy_text(failure: rocketchat::proxy::ProxyFailure) -> String {
    use rocketchat::proxy::ProxyFailure as F;
    match failure {
        F::Unusable => t!("errors.proxy_unusable"),
        F::Unreachable => t!("errors.proxy_unreachable"),
        F::NoAnswer => t!("errors.proxy_no_answer"),
        F::Timeout => t!("errors.proxy_timeout"),
        F::SignIn { refused: false } => t!("errors.proxy_sign_in"),
        F::SignIn { refused: true } => t!("errors.proxy_sign_in_refused"),
        F::NoBasic => t!("errors.proxy_no_basic"),
        F::Refused => t!("errors.proxy_refused"),
        F::BadAnswer => t!("errors.proxy_bad_answer"),
    }
    .into_owned()
}

/// Maps a protocol error to a short localised sentence.
pub fn user_text(e: &rocketchat::Error) -> String {
    let server = match e {
        rocketchat::Error::Http(h) => h.url(),
        _ => None,
    };
    text_of(e, server.is_some_and(proxy_left_out))
}

/// [`user_text`], given whether a proxy setting is left out
/// ([`proxy_left_out`]).
fn text_of(e: &rocketchat::Error, left_out: bool) -> String {
    use rocketchat::Error as E;
    match e {
        E::Proxy(failure) => proxy_text(*failure),
        E::Unauthorized { code, .. } => match code.as_deref() {
            Some("error-login-blocked-for-user") | Some("error-login-blocked-for-ip") => {
                t!("errors.login_blocked").into_owned()
            }
            Some(rocketchat::SIGN_INS_REFUSED) => t!("errors.sign_ins_refused").into_owned(),
            _ => t!("errors.unauthorized").into_owned(),
        },
        E::TwoFactorInvalid(_) => t!("errors.two_factor_invalid").into_owned(),
        E::TwoFactorRequired(_) => t!("errors.two_factor_required").into_owned(),
        E::Certificate { host, .. } => {
            t!("errors.certificate", host = host.as_deref().unwrap_or("?")).into_owned()
        }
        E::Tls(m) => t!("errors.tls", reason = m).into_owned(),
        E::Timeout(_) => t!("errors.timeout").into_owned(),
        E::RateLimited { .. } => t!("errors.rate_limited").into_owned(),
        E::Url(m) => t!("errors.bad_url", reason = m).into_owned(),
        E::Destination => t!("errors.bad_url", reason = e).into_owned(),
        E::Http(h) if is_network(e) => unreached_text(
            t!("errors.network").into_owned(),
            left_out && h.is_connect(),
        ),
        E::Status { status: 404, .. } => t!("errors.not_rocketchat").into_owned(),
        E::Status { status, .. } => status_text(*status),
        E::BodyTooLarge => t!("errors.response_too_large").into_owned(),
        E::Refused | E::ServiceDataUnreadable => t!("errors.response_too_large").into_owned(),
        E::Api { message, error, .. } => message
            .clone()
            .or_else(|| error.clone())
            .unwrap_or_else(|| e.to_string()),
        _ => e.to_string(),
    }
}

/// An answer that is not Rocket.Chat's own, by its status. Its body (a
/// proxy's page) is never shown.
fn status_text(status: u16) -> String {
    if status >= 500 {
        t!("errors.websocket_unavailable", status = status).into_owned()
    } else {
        t!("errors.http_status", status = status).into_owned()
    }
}

/// Why `chat.sendMessage` failed, as a sentence for the message's row: the
/// server's bare codes (`validateRoomMessagePermissionsAsync`) in words, no
/// other error's own text. The row stays, so what passes is said of then.
pub fn send_text(e: &rocketchat::Error) -> String {
    use rocketchat::Error as E;
    match e {
        E::Unauthorized { .. } if e.is_not_logged_in() => t!("app.session_expired").into_owned(),
        E::Unauthorized { .. } => status_text(401),
        E::Status { status, .. } if *status >= 500 => {
            t!("errors.send_unavailable", status = status).into_owned()
        }
        E::Status { status, .. } => status_text(*status),
        E::RateLimited { .. } => t!("errors.send_rate_limited").into_owned(),
        E::Http(_) if is_network(e) => t!("errors.send_network").into_owned(),
        E::Api {
            message,
            error,
            error_type,
            ..
        } => {
            if error_type.as_deref() == Some("error-message-size-exceeded") {
                return t!("room_composer.cannot_send_too_long").into_owned();
            }
            match message.as_deref().or(error.as_deref()) {
                Some("room_is_archived") => t!("room_composer.block.archived"),
                Some("You_have_been_muted") => t!("room_composer.block.muted"),
                Some("room_is_blocked") => t!("room_composer.block.either"),
                Some("You can't send messages because the room is readonly.") => {
                    t!("room_composer.block.read_only")
                }
                Some("error-not-allowed" | "not-allowed [error-not-allowed]") => {
                    t!("room_composer.block.not_allowed")
                }
                _ => return user_text(e),
            }
            .into_owned()
        }
        E::Json(_) | E::Protocol(_) | E::Method(_) | E::Redirect { .. } => {
            t!("errors.unexpected_answer").into_owned()
        }
        _ => user_text(e),
    }
}

/// Why a session could not start (`ConnectionState::Reconnecting`), as a
/// short localised sentence: the `errors.*` texts of [`user_text`], and the
/// WebSocket handshake answered with an HTTP status.
pub fn connect_text(f: &rocketchat::ConnectFailure, server: &rocketchat::ServerUrl) -> String {
    failure_text(f, proxy_left_out(server.url()))
}

fn failure_text(f: &rocketchat::ConnectFailure, left_out: bool) -> String {
    use rocketchat::ConnectFailureKind as K;
    match f.kind {
        K::Network => unreached_text(t!("errors.network").into_owned(), left_out),
        K::Timeout => unreached_text(t!("errors.timeout").into_owned(), left_out),
        K::Proxy(failure) => proxy_text(failure),
        K::RateLimited => t!("errors.rate_limited").into_owned(),
        K::SignInsRefused => t!("errors.sign_ins_refused").into_owned(),
        // A server down behind its proxy; not the proxy's configuration.
        K::HttpStatus(status) if status >= 500 => {
            t!("errors.websocket_unavailable", status = status).into_owned()
        }
        K::HttpStatus(status) => t!("errors.websocket_status", status = status).into_owned(),
        K::Server | K::Other => t!("errors.unexpected_answer").into_owned(),
    }
}

/// The reason shown with the reconnecting state: from the second failed
/// attempt on, so that a one-off failure does not flash an error; one that
/// does not pass by itself at once.
pub fn reconnect_reason(
    attempt: u32,
    reason: Option<&rocketchat::ConnectFailure>,
    server: &rocketchat::ServerUrl,
) -> Option<String> {
    reason
        .filter(|f| attempt >= 2 || f.is_standing())
        .map(|f| connect_text(f, server))
}

/// The reconnecting strip's text, with the reason of the failed start from
/// the second attempt on, or at once ([`reconnect_reason`]).
pub fn reconnecting_text(
    attempt: u32,
    reason: Option<&rocketchat::ConnectFailure>,
    server: &rocketchat::ServerUrl,
) -> String {
    match reconnect_reason(attempt, reason, server) {
        Some(error) => t!(
            "connection.reconnecting_reason",
            error = error,
            attempt = attempt
        )
        .into_owned(),
        None => t!("connection.reconnecting", attempt = attempt).into_owned(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::{ConnectFailure, Error};

    use super::*;

    fn server() -> rocketchat::ServerUrl {
        rocketchat::ServerUrl::parse("https://chat.test").unwrap()
    }

    /// Whether the text goes on with the proxy settings after `what`.
    fn told_after(text: &str, what: &str) -> bool {
        text == t!("errors.proxy_unsupported", what = what) && text.starts_with(what)
    }

    /// A setting of the system that is not followed reaches the texts, in a process of its own.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_proxy_setting_that_is_left_out_is_told() {
        const CHILD: &str = "RUSTKET_TEST_PROXY_LEFT_OUT";
        let network = || ConnectFailure::of(&Error::Timeout("x"));
        if std::env::var_os(CHILD).is_some() {
            rocketchat::proxy::set(rocketchat::proxy::Choice::System);
            let began = std::time::Instant::now();
            while !proxy_left_out(server().url()) {
                assert!(began.elapsed().as_secs() < 30, "the settings are read");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let timeout = t!("errors.timeout");
            assert!(told_after(&connect_text(&network(), &server()), &timeout));
            // Not where something took too long on a connection that stood.
            assert_eq!(user_text(&Error::Timeout("x")), timeout);
            a_server_that_was_reached();
            return;
        }
        assert_eq!(connect_text(&network(), &server()), t!("errors.timeout"));
        let dir = tempfile::tempdir().unwrap();
        let settings = "[Proxy Settings]\nProxyType=2\nProxy Config Script=http://a.test/p.pac\n";
        std::fs::write(dir.path().join("kioslaverc"), settings).unwrap();
        let name = concat!(module_path!(), "::a_proxy_setting_that_is_left_out_is_told");
        let name = name.split_once("::").unwrap().1;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", name]).env(CHILD, "1");
        for var in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY"] {
            child.env_remove(var).env_remove(var.to_ascii_lowercase());
        }
        let out = child
            .env("XDG_CURRENT_DESKTOP", "KDE")
            .env("XDG_CONFIG_HOME", dir.path())
            .env("XDG_CONFIG_DIRS", dir.path().join("none"))
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{said}");
    }

    /// A server that is not there is told of with the setting; one that has
    /// answered in this run, and went away, without it.
    #[cfg(target_os = "linux")]
    fn a_server_that_was_reached() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let url = rocketchat::ServerUrl::parse(&format!("http://{address}")).unwrap();
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let rest = rocketchat::RestClient::new(url.clone(), &tls).unwrap();
        let network = t!("errors.network");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let gone = |listener: std::net::TcpListener| {
            drop(listener);
            user_text(&runtime.block_on(rest.info()).unwrap_err())
        };
        assert!(told_after(&gone(listener), &network), "never reached");
        let failed = ConnectFailure::of(&Error::Io(std::io::ErrorKind::ConnectionRefused.into()));
        assert!(told_after(&connect_text(&failed, &url), &network));

        let listener = std::net::TcpListener::bind(address).unwrap();
        let answers = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 503 x\r\ncontent-length: 0\r\n\r\n");
            listener
        });
        let _ = runtime.block_on(rest.info());
        assert_eq!(gone(answers.join().unwrap()), network, "was reached");
        assert_eq!(connect_text(&failed, &url), network);
    }

    /// A setting of the computer that is left out does not hide what happened.
    #[test]
    fn a_proxy_setting_left_out_does_not_hide_what_happened() {
        let mut hidden = Vec::new();
        for what in ["upload stalled", "app interaction"] {
            let said = text_of(&Error::Timeout(what), true);
            if !said.contains(&*t!("errors.timeout")) {
                hidden.push((what, said));
            }
        }
        let lost = ConnectFailure::of(&Error::Timeout("heartbeat"));
        let said = failure_text(&lost, true);
        if !said.contains(&*t!("errors.timeout")) {
            hidden.push(("connection", said));
        }
        assert_eq!(hidden, []);
    }

    /// A body past its size bound has its own localised text.
    #[test]
    fn a_response_too_large_is_said_so() {
        let shown = user_text(&Error::BodyTooLarge);
        assert_eq!(shown, t!("errors.response_too_large"));
        assert_ne!(shown, "errors.response_too_large", "a missing key");
        assert_eq!(user_text(&Error::Refused), t!("errors.response_too_large"));
    }

    /// A proxy's own page is never shown: only its status.
    #[test]
    fn a_proxys_page_is_not_shown() {
        let page = b"<html><head><title>403 Forbidden</title></head></html>";
        for status in [400, 401, 403, 404, 413, 502] {
            let e = Error::from_response(status, None, page);
            for shown in [user_text(&e), send_text(&e)] {
                assert!(!shown.contains('<'), "{status}: {shown}");
                assert!(!shown.starts_with("errors."), "a missing key: {shown}");
            }
            assert!(send_text(&e).contains(&status.to_string()), "{status}");
        }
        let gone = Error::from_response(
            401,
            None,
            br#"{"status":"error","message":"You must be logged in to do this."}"#,
        );
        assert_eq!(send_text(&gone), t!("app.session_expired"));
    }

    /// The server's bare codes for a refused message read as sentences; a
    /// sentence of the server stays.
    #[test]
    fn a_refused_message_says_why_in_words() {
        let shown = |body: serde_json::Value| {
            send_text(&Error::from_response(
                400,
                None,
                body.to_string().as_bytes(),
            ))
        };
        let code = |c: &str| shown(serde_json::json!({"success": false, "error": c}));
        for (c, key) in [
            ("room_is_archived", "room_composer.block.archived"),
            ("You_have_been_muted", "room_composer.block.muted"),
            ("room_is_blocked", "room_composer.block.either"),
            (
                "You can't send messages because the room is readonly.",
                "room_composer.block.read_only",
            ),
            ("error-not-allowed", "room_composer.block.not_allowed"),
        ] {
            assert_eq!(code(c), t!(key), "{c}");
            assert_ne!(code(c), key, "a missing key");
        }
        let both = |text: &str, code: &str| {
            let v = serde_json::json!({"success": false, "error": text, "errorType": code});
            shown(v)
        };
        assert_eq!(
            both("not-allowed [error-not-allowed]", "error-not-allowed"),
            t!("room_composer.block.not_allowed")
        );
        assert_eq!(
            both(
                "Message size exceeds Message_MaxAllowedSize [error-message-size-exceeded]",
                "error-message-size-exceeded"
            ),
            t!("room_composer.cannot_send_too_long")
        );
        assert_eq!(code("Something else."), "Something else.");
    }

    /// The row of an unsent message stays when the server is back: its reason
    /// says how it was, not how it is.
    #[test]
    fn a_passing_failure_is_told_of_then() {
        let of = |status| send_text(&Error::from_response(status, None, b"<html>"));
        assert_eq!(
            of(502),
            "The server was temporarily unavailable (HTTP 502)."
        );
        assert_eq!(of(429), "There were too many requests.");
    }

    /// A connection that breaks while the answer is read is the network's
    /// failure, not reqwest's text with the request's address.
    #[test]
    fn an_answer_cut_short_is_a_network_failure() {
        use std::io::{Read as _, Write as _};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 4096]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 100\r\n\r\n{");
        });
        let rest = rocketchat::RestClient::new(
            rocketchat::ServerUrl::parse(&url).unwrap(),
            &rocketchat::TlsConfig::new().build().unwrap(),
        )
        .unwrap();
        let e = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(rest.info())
            .unwrap_err();
        assert!(matches!(e, Error::Http(_)) && !e.is_transient(), "{e:?}");
        assert_eq!(user_text(&e), t!("errors.network"));
        assert_eq!(send_text(&e), "The server could not be reached.");
    }

    /// The reason shows from the second failed attempt on; a refused
    /// WebSocket handshake says so, with its status, and a network failure
    /// is the network text. Nothing of the error's own text gets through.
    #[test]
    fn reconnect_reason_from_the_second_attempt() {
        let handshake = ConnectFailure::of(&Error::Status {
            status: 404,
            body: "X-Auth-Token: SECRET".into(),
        });
        let refused = ConnectFailure::of(&Error::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "https://user:SECRET@example.org",
        )));
        assert_eq!(reconnect_reason(1, Some(&handshake), &server()), None);
        assert_eq!(reconnect_reason(2, None, &server()), None);
        let shown = reconnect_reason(2, Some(&handshake), &server()).unwrap();
        assert_eq!(shown, t!("errors.websocket_status", status = 404));
        assert!(shown.contains("404"), "{shown}");
        let shown = reconnect_reason(5, Some(&refused), &server()).unwrap();
        assert_eq!(shown, t!("errors.network"));
        // A server down behind its proxy is not blamed on the proxy.
        let down = ConnectFailure::of(&Error::Status {
            status: 502,
            body: String::new(),
        });
        let shown = reconnect_reason(2, Some(&down), &server()).unwrap();
        assert_eq!(shown, t!("errors.websocket_unavailable", status = 502));
        assert!(shown.contains("502"), "{shown}");
        // What does not pass by itself is said at once, with whom to turn to.
        let shut = ConnectFailure::of(&Error::Method(Box::new(rocketchat::MethodError {
            error: Some(rocketchat::SIGN_INS_REFUSED.into()),
            ..Default::default()
        })));
        let shown = reconnecting_text(1, Some(&shut), &server());
        assert!(shown.contains("administrator"), "{shown}");
        for f in [&handshake, &refused] {
            let text = reconnecting_text(3, Some(f), &server());
            assert!(text.contains(&connect_text(f, &server())), "{text}");
            assert!(!text.contains("SECRET"), "{text}");
            assert_eq!(
                reconnecting_text(1, Some(f), &server()),
                t!("connection.reconnecting", attempt = 1)
            );
        }
    }

    /// Each failure of a proxy has its own sentence, the same for a request
    /// and for the live connection, and one of its own where the computer's
    /// proxy setting is not followed.
    #[test]
    fn a_proxys_failure_is_said_in_words() {
        use rocketchat::proxy::ProxyFailure as F;
        let all = [
            F::Unusable,
            F::Unreachable,
            F::NoAnswer,
            F::Timeout,
            F::SignIn { refused: false },
            F::SignIn { refused: true },
            F::NoBasic,
            F::Refused,
            F::BadAnswer,
        ];
        let mut said = std::collections::HashSet::new();
        for failure in all {
            let e = Error::Proxy(failure);
            let shown = user_text(&e);
            assert!(!shown.starts_with("errors."), "a missing key: {shown}");
            assert_eq!(send_text(&e), shown);
            for left_out in [false, true] {
                assert_eq!(text_of(&e, left_out), shown);
                assert_eq!(failure_text(&ConnectFailure::of(&e), left_out), shown);
            }
            let strip = reconnecting_text(1, Some(&ConnectFailure::of(&e)), &server());
            let standing = matches!(failure, F::Unusable | F::SignIn { .. } | F::NoBasic);
            assert_eq!(strip.contains(&shown), standing, "{strip}");
            let strip = reconnecting_text(9, Some(&ConnectFailure::of(&e)), &server());
            assert!(strip.contains(&shown), "{strip}");
            assert!(said.insert(shown));
        }
        let e = Error::Timeout("the test");
        let timeout = t!("errors.timeout");
        assert_eq!(text_of(&e, false), timeout);
        assert_eq!(text_of(&e, true), timeout);
        assert!(told_after(
            &failure_text(&ConnectFailure::of(&e), true),
            &timeout
        ));
    }

    /// They also stand where there is no settings page yet: when the first workspace is added.
    #[test]
    fn a_proxys_failure_names_no_page() {
        for locale in ["en", "ru", "es", "th", "zh"] {
            let page = t!("settings.tab_general", locale = locale);
            for key in [
                "unusable",
                "sign_in",
                "sign_in_refused",
                "no_basic",
                "refused",
                "unsupported",
            ] {
                let key = format!("errors.proxy_{key}");
                let text = t!(&key, locale = locale);
                assert!(!text.is_empty() && !text.starts_with("errors."), "{key}");
                assert!(!text.contains(&*page), "{locale}: {text}");
            }
        }
    }
}
