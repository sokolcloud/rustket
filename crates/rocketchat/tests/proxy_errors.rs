//! What a proxy does to a request and to the live connection, as the error of both. reqwest
//! tells most of it in texts only: a release with other texts fails here.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "../../meteor-ddp/tests/common/proxy.rs"]
mod proxy;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use common::{http_response, json_ok, self_signed, serve, serve_tls};
use proxy::{Manner, TestProxy};
use rocketchat::proxy::{ProxyFailure as F, Rules, SignIn};
use rocketchat::rest::RestConfig;
use rocketchat::{
    Credentials, Error, RestClient, ServerUrl, Session, SessionOptions, TlsConfig, TlsContext,
};

const ASKS: F = F::SignIn { refused: false };
const REFUSED: F = F::SignIn { refused: true };

fn over(address: &str, sign_in: SignIn) -> TlsContext {
    let rules = Rules::manual(address, "", sign_in);
    TlsConfig::new().proxy(rules).build().unwrap()
}

fn basic(user: &str, password: &str) -> SignIn {
    SignIn::Basic {
        user: user.into(),
        password: password.into(),
    }
}

async fn asked(server: &str, tls: &TlsContext) -> Error {
    let c = RestClient::new(ServerUrl::parse(server).unwrap(), tls).unwrap();
    c.info().await.unwrap_err()
}

async fn connected(server: &str, tls: &TlsContext) -> Error {
    let server = ServerUrl::parse(server).unwrap();
    let start = Session::start(
        server,
        tls,
        Credentials::new("u", "t"),
        SessionOptions::default(),
    );
    match start.await {
        Err(e) => e,
        Ok(_) => panic!("connected"),
    }
}

fn failure(e: &Error) -> Option<F> {
    match e {
        Error::Proxy(failure) => {
            assert!(e.is_transient() && !e.may_have_arrived() && !e.is_unauthorized());
            Some(*failure)
        }
        _ => None,
    }
}

/// For an `https` server a proxy's failure is the same for a request and for the live
/// connection. For an `http` one a request has no tunnel: what is not the proxy's own refusal is
/// an answer like any other.
#[tokio::test]
async fn a_proxys_failure_has_one_name() {
    let none = || SignIn::None;
    let set = || basic("ann", "x");
    let sign_in = Manner::SignIn("ann", "right");
    let garbage = Manner::Answer(b"SSH-2.0-x\r\n\r\n".to_vec());
    // Manner, sign-in, over CONNECT, over SOCKS5, a request to an `http` server.
    let cases = [
        (sign_in.clone(), none(), ASKS, ASKS, Some(ASKS)),
        (sign_in, set(), REFUSED, REFUSED, Some(REFUSED)),
        (Manner::OnlyNtlm, none(), F::NoBasic, ASKS, Some(F::NoBasic)),
        (
            Manner::OnlyNtlm,
            set(),
            F::NoBasic,
            REFUSED,
            Some(F::NoBasic),
        ),
        (Manner::Status(403), none(), F::Refused, F::Refused, None),
        // It does not know the server.
        (Manner::Pass, none(), F::Refused, F::Refused, None),
        (Manner::Pass, set(), F::Refused, F::Refused, None),
        (garbage, none(), F::BadAnswer, F::BadAnswer, None),
        (Manner::Closes, none(), F::BadAnswer, F::BadAnswer, None),
        (Manner::Resets, none(), F::BadAnswer, F::BadAnswer, None),
        (Manner::LongHead, none(), F::BadAnswer, F::BadAnswer, None),
    ];
    for (n, (manner, sign_in, http, socks, plain)) in cases.into_iter().enumerate() {
        for scheme in ["http", "socks5"] {
            let proxy = TestProxy::start(&[], manner.clone()).await;
            let tls = over(
                &format!("{scheme}://127.0.0.1:{}", proxy.port),
                sign_in.clone(),
            );
            let what = format!("case {n}, {scheme}");
            let want = if scheme == "http" { http } else { socks };
            for server in ["https://chat.test", "http://chat.test"] {
                let e = asked(server, &tls).await;
                let tunnel = scheme == "socks5" || server.starts_with("https");
                let want = match manner {
                    _ if !tunnel => plain,
                    // hyper-util does not tell it from a refusal.
                    Manner::Answer(_) if scheme == "http" => Some(F::Refused),
                    _ => Some(want),
                };
                assert_eq!(failure(&e), want, "{what}, REST, {server}: {e:?}");
                let e = connected(server, &tls).await;
                let of_socket = if scheme == "http" { http } else { socks };
                assert_eq!(failure(&e), Some(of_socket), "{what}, live, {server}");
            }
            // One that is refused, or whose kind the proxy does not take, is not repeated.
            let sent = proxy.signed().len();
            match (&manner, &sign_in) {
                (Manner::OnlyNtlm, _) | (_, SignIn::None) => assert_eq!(sent, 0, "{what}"),
                // Over HTTP each of the two servers may have a word of its own.
                (Manner::SignIn(..), _) if scheme == "http" => assert_eq!(sent, 2, "{what}"),
                (Manner::SignIn(..), _) => assert_eq!(sent, 1, "{what}"),
                _ => {}
            }
        }
    }
}

#[tokio::test]
async fn a_proxy_that_is_not_there_is_named() {
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    for scheme in ["http", "https", "socks5"] {
        for sign_in in [SignIn::None, basic("ann", "x")] {
            let tls = over(&format!("{scheme}://127.0.0.1:{closed}"), sign_in);
            for server in ["https://chat.test", "http://chat.test"] {
                let e = asked(server, &tls).await;
                assert_eq!(failure(&e), Some(F::Unreachable), "{scheme}, {server}");
                let e = connected(server, &tls).await;
                assert_eq!(failure(&e), Some(F::Unreachable), "{scheme}, {server}");
            }
        }
    }
}

/// A silent proxy ends a request at the limit for connecting; with a server it reaches, silence
/// afterwards is the server's.
#[tokio::test]
async fn silence_before_the_tunnel_is_the_proxys() {
    let (port, log) = serve(|_| None).await;
    for scheme in ["http", "socks5"] {
        let proxy = TestProxy::start(&[("chat.test", port)], Manner::Silent).await;
        let tls = over(
            &format!("{scheme}://127.0.0.1:{}", proxy.port),
            SignIn::None,
        );
        let call = tokio::spawn(async move { asked("https://chat.test", &tls).await });
        until(|| !proxy.heads().is_empty()).await;
        tokio::time::pause();
        let e = call.await.unwrap();
        tokio::time::resume();
        assert_eq!(failure(&e), Some(F::Timeout), "{scheme}: {e:?}");

        proxy.set(Manner::Pass);
        let tls = over(
            &format!("{scheme}://127.0.0.1:{}", proxy.port),
            SignIn::None,
        );
        let config = RestConfig {
            api_timeout: Duration::from_millis(500),
            ..RestConfig::default()
        };
        let server = ServerUrl::parse("http://chat.test").unwrap();
        let c = RestClient::with_config(server, &tls, config).unwrap();
        let e = c.info().await.unwrap_err();
        assert!(matches!(&e, Error::Http(h) if h.is_timeout()), "{e:?}");
        assert!(e.may_have_arrived());
    }
    assert_eq!(log.lock().unwrap().len(), 2);
}

async fn until(holds: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(60), async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
}

/// A 407 is the proxy's only where the proxy answers itself.
#[tokio::test]
async fn a_407_of_the_server_is_the_servers() {
    let (port, _) = serve(|_| {
        Some(common::http_response(
            "407 Who",
            &[("Proxy-Authenticate", "Basic realm=\"x\"")],
            "",
        ))
    })
    .await;
    let proxy = TestProxy::start(&[("chat.test", port)], Manner::Pass).await;
    let tls = over(&format!("socks5://127.0.0.1:{}", proxy.port), SignIn::None);
    let through = asked("http://chat.test", &tls).await;
    let direct = TlsConfig::new().proxy(Rules::direct()).build().unwrap();
    let past = asked(&format!("http://127.0.0.1:{port}"), &direct).await;
    for e in [through, past] {
        assert!(matches!(e, Error::Status { status: 407, .. }), "{e:?}");
    }
}

/// Inside a tunnel the server speaks for itself, and nothing it says holds the sign-in back.
#[tokio::test]
async fn a_407_through_a_tunnel_is_the_servers() {
    let (cert, key) = self_signed(&["chat.test"]);
    let fp = rocketchat::tls::fingerprint(&cert);
    let who = [("Proxy-Authenticate", "Basic realm=\"x\"")];
    let (port, _) = serve_tls(cert, key, move |_| Some(http_response("407 Who", &who, ""))).await;
    let proxy = TestProxy::start(&[("chat.test", port)], Manner::SignIn("ann", "x")).await;
    let address = format!("127.0.0.1:{}", proxy.port);
    let tls = TlsConfig::new()
        .proxy(Rules::manual(&address, "", basic("ann", "x")))
        .trust("chat.test", fp)
        .build()
        .unwrap();
    for _ in 0..2 {
        let e = asked("https://chat.test", &tls).await;
        assert!(matches!(e, Error::Status { status: 407, .. }), "{e:?}");
    }
}

/// The server's name with a final dot is another one to reqwest, which leaves the sign-in out
/// there: that request fails, but not with a word about the sign-in, which is as good as before.
#[tokio::test]
async fn a_redirect_to_the_final_dot_holds_nothing_back() {
    let (port, _) = serve(|head| {
        Some(if head.contains(" /api/info ") {
            http_response(
                "302 Found",
                &[("Location", "http://chat.test./api/info")],
                "",
            )
        } else {
            json_ok(r#"{"settings":[],"total":0,"success":true}"#)
        })
    })
    .await;
    let names = [("chat.test", port), ("chat.test.", port)];
    let proxy = TestProxy::start(&names, Manner::SignIn("ann", "x")).await;
    let tls = over(&format!("127.0.0.1:{}", proxy.port), basic("ann", "x"));
    let c = RestClient::new(ServerUrl::parse("http://chat.test").unwrap(), &tls).unwrap();
    for _ in 0..3 {
        assert_eq!(failure(&c.info().await.unwrap_err()), Some(F::BadAnswer));
        assert!(c.settings_public(0, 1).await.is_ok());
    }
    // A sign-in that is refused where it was sent is held back.
    proxy.set(Manner::SignIn("ann", "y"));
    let sent = proxy.signed().len();
    for _ in 0..3 {
        assert_eq!(failure(&c.info().await.unwrap_err()), Some(REFUSED));
    }
    assert_eq!(proxy.signed().len(), sent + 1);
}

/// A client that follows redirects to other servers, as the updater's: what the proxy says on the
/// way to the second one is not remembered of the first.
#[tokio::test]
async fn a_refusal_after_a_redirect_is_the_second_servers() {
    let (cert, key) = self_signed(&["one.test", "two.test"]);
    let fp = rocketchat::tls::fingerprint(&cert);
    let proxy = Arc::new(OnceLock::<TestProxy>::new());
    let of_server = Arc::clone(&proxy);
    let (port, _) = serve_tls(cert, key, move |head| {
        if !head.contains(" /moved ") {
            return Some(json_ok("{}"));
        }
        let proxy = of_server.get().unwrap();
        proxy.set(Manner::SignIn("ann", "y"));
        let to = [("Location", "https://two.test/")];
        Some(http_response("302 Found", &to, ""))
    })
    .await;
    let names = [("one.test", port), ("two.test", port)];
    let started = TestProxy::start(&names, Manner::SignIn("ann", "x")).await;
    let proxy = proxy.get_or_init(|| started);
    let tls = TlsConfig::new()
        .proxy(Rules::manual(
            &format!("127.0.0.1:{}", proxy.port),
            "",
            basic("ann", "x"),
        ))
        .trust("one.test", fp)
        .trust("two.test", fp)
        .build()
        .unwrap();
    let limited = reqwest::redirect::Policy::limited(3);
    let c = tls.client(&tls.ways().rules, |b| b.redirect(limited));
    let c = c.unwrap();
    let e = c.get("https://one.test/moved").send().await.unwrap_err();
    assert_eq!(failure(&e), Some(REFUSED), "{e:?}");
    // The question, the first server, the second one.
    assert_eq!(proxy.signed().len(), 3);
    let e = c.get("https://two.test/").send().await.unwrap_err();
    assert_eq!(failure(&e), Some(REFUSED));
    assert_eq!(proxy.signed().len(), 3, "it is held back there");
    proxy.set(Manner::SignIn("ann", "x"));
    assert!(c.get("https://one.test/").send().await.is_ok());
}

/// A client that follows redirects, over `rules`; `one.test` and `two.test` are trusted.
fn following(rules: Rules, trusted: rocketchat::tls::Fingerprint) -> rocketchat::proxy::Client {
    let tls = TlsConfig::new()
        .proxy(rules)
        .trust("one.test", trusted)
        .trust("two.test", trusted)
        .build()
        .unwrap();
    let limited = reqwest::redirect::Policy::limited(3);
    let c = tls.client(&tls.ways().rules, |b| {
        b.redirect(limited).pool_max_idle_per_host(0)
    });
    c.unwrap()
}

/// A server that sends `/moved` on to `two.test`, and calls `before` then.
async fn sends_on(
    before: impl Fn() + Send + Sync + 'static,
) -> (u16, rocketchat::tls::Fingerprint) {
    let (cert, key) = self_signed(&["one.test", "two.test"]);
    let trusted = rocketchat::tls::fingerprint(&cert);
    let (port, _) = serve_tls(cert, key, move |head| {
        Some(if head.contains(" /moved ") {
            before();
            http_response("302 Found", &[("Location", "https://two.test/")], "")
        } else {
            json_ok("{}")
        })
    })
    .await;
    (port, trusted)
}

/// The clock goes on by `span`; what is under way on a socket is not waited for.
async fn later(span: Duration) {
    tokio::time::pause();
    tokio::time::advance(span).await;
    tokio::time::resume();
}

/// As the updater's download: the proxy fails once on the way to the second server. A minute
/// later the download works, though nobody ever asks for the second server itself.
#[tokio::test]
async fn one_failure_after_a_redirect_costs_a_minute() {
    for (once, want) in [
        (Manner::Closes, F::BadAnswer),
        (Manner::SignIn("ann", "other"), REFUSED),
    ] {
        let proxy = Arc::new(OnceLock::<TestProxy>::new());
        let next = Arc::new(Mutex::new(None));
        let (of_server, taken) = (Arc::clone(&proxy), Arc::clone(&next));
        let (port, trusted) = sends_on(move || {
            if let Some(manner) = taken.lock().unwrap().take() {
                of_server.get().unwrap().set(manner);
            }
        })
        .await;
        let names = [("one.test", port), ("two.test", port)];
        let started = TestProxy::start(&names, Manner::SignIn("ann", "x")).await;
        let proxy = proxy.get_or_init(|| started);
        let address = format!("127.0.0.1:{}", proxy.port);
        let c = following(Rules::manual(&address, "", basic("ann", "x")), trusted);
        let get = async || c.get("https://one.test/moved").send().await;
        assert!(get().await.is_ok());
        *next.lock().unwrap() = Some(once);
        assert_eq!(failure(&get().await.unwrap_err()), Some(want));
        proxy.set(Manner::SignIn("ann", "x"));
        // Before its time it goes to the first server only: the question and the request.
        let sent = proxy.signed().len();
        assert_eq!(failure(&get().await.unwrap_err()), Some(want));
        assert_eq!(proxy.signed().len(), sent + 2);
        later(Duration::from_secs(61)).await;
        for _ in 0..2 {
            let again = get().await;
            assert!(again.is_ok(), "{want:?}: {again:?}");
        }
    }
}

/// The proxy lets everybody pass to the first server and wants the sign-in for the second one.
#[tokio::test]
async fn a_redirect_to_where_the_sign_in_is_wanted_works_the_second_time() {
    let proxy = Arc::new(OnceLock::<TestProxy>::new());
    let of_server = Arc::clone(&proxy);
    let (port, trusted) = sends_on(move || {
        let proxy = of_server.get().unwrap();
        proxy.set(Manner::SignIn("ann", "x"));
    })
    .await;
    let names = [("one.test", port), ("two.test", port)];
    let started = TestProxy::start(&names, Manner::Pass).await;
    let proxy = proxy.get_or_init(|| started);
    let address = format!("127.0.0.1:{}", proxy.port);
    let get = async |c: &rocketchat::proxy::Client| {
        proxy.set(Manner::Pass);
        c.get("https://one.test/moved").send().await
    };
    let c = following(Rules::manual(&address, "", basic("ann", "x")), trusted);
    let e = get(&c).await.unwrap_err();
    assert_eq!(
        failure(&e),
        Some(F::BadAnswer),
        "no word about the settings"
    );
    assert_eq!(proxy.signed().len(), 1, "the question");
    for _ in 0..2 {
        assert!(get(&c).await.is_ok());
    }
    // A wrong one is named so, and sent once.
    let sent = proxy.signed().len();
    let c = following(Rules::manual(&address, "", basic("ann", "y")), trusted);
    for _ in 0..3 {
        assert_eq!(failure(&get(&c).await.unwrap_err()), Some(REFUSED));
    }
    assert_eq!(proxy.signed().len(), sent + 1);
}

/// After a redirect the proxy that answered counts, not the one the request began with, which may
/// be none.
#[tokio::test]
async fn a_redirect_may_lead_to_another_proxy() {
    let (port, trusted) = sends_on(|| {}).await;
    let (first, _) = serve(|_| {
        let to = [("Location", "https://two.test/")];
        Some(http_response("302 Found", &to, ""))
    })
    .await;
    for (password, want) in [("x", F::BadAnswer), ("y", REFUSED)] {
        for begins in [
            "http://one.test/".to_owned(),
            format!("http://127.0.0.1:{first}/"),
        ] {
            let one = TestProxy::start(&[("one.test", first)], Manner::Pass).await;
            let two = TestProxy::start(&[("two.test", port)], Manner::SignIn("ann", "x")).await;
            let rules = Rules::from_environment(|name| match name {
                "HTTP_PROXY" => Some(format!("ann:{password}@127.0.0.1:{}", one.port)),
                "HTTPS_PROXY" => Some(format!("ann:{password}@127.0.0.1:{}", two.port)),
                _ => None,
            });
            let c = following(rules, trusted);
            let get = async || c.get(&begins).send().await;
            let e = get().await.unwrap_err();
            assert_eq!(failure(&e), Some(want), "{begins}");
            assert_eq!((one.signed().len(), two.signed().len()), (0, 1), "{begins}");
            assert_eq!(get().await.is_ok(), password == "x", "{begins}");
            assert_eq!(one.signed().len(), 0, "{begins}");
        }
    }
}

/// The question for the next try takes no longer than the request itself may.
#[tokio::test]
async fn the_question_for_the_next_try_ends_with_the_request() {
    let (first, _) = serve(|_| {
        let to = [("Location", "https://two.test/")];
        Some(http_response("302 Found", &to, ""))
    })
    .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        let mut kept = Vec::new();
        while let Ok((mut tcp, _)) = listener.accept().await {
            // Only the first one gets an answer.
            if kept.is_empty() {
                common::read_request(&mut tcp).await;
                let asks = "HTTP/1.1 407 Who\r\nContent-Length: 0\r\n\r\n";
                tcp.write_all(asks.as_bytes()).await.unwrap();
            }
            kept.push(tcp);
        }
    });
    let (_, trusted) = sends_on(|| {}).await;
    let rules = Rules::manual(&format!("127.0.0.1:{port}"), "", basic("ann", "x"));
    let c = following(rules, trusted);
    let request = c.get(format!("http://127.0.0.1:{first}/"));
    let began = std::time::Instant::now();
    let e = request.timeout(Duration::from_secs(2)).send().await;
    assert_eq!(failure(&e.unwrap_err()), Some(F::BadAnswer));
    // A question ends after 15 seconds by itself.
    assert!(began.elapsed() < Duration::from_secs(10));
}

/// A SOCKS5 proxy that closes or is silent before it got the sign-in has said nothing about it:
/// once it works again, so does the next request.
#[tokio::test]
async fn a_proxy_that_ends_before_the_sign_in_holds_nothing_back() {
    let (port, _) = serve(|_| Some(json_ok(r#"{"version":"8.9","success":true}"#))).await;
    for scheme in ["http", "socks5"] {
        for (manner, want) in [
            (Manner::Closes, F::BadAnswer),
            (Manner::Silent, F::NoAnswer),
        ] {
            let proxy = TestProxy::start(&[("chat.test", port)], manner).await;
            let address = format!("{scheme}://127.0.0.1:{}", proxy.port);
            let tls = over(&address, basic("ann", "x"));
            let server = ServerUrl::parse("http://chat.test").unwrap();
            let c = RestClient::new(server, &tls).unwrap();
            let of_call = c.clone();
            let call = tokio::spawn(async move { of_call.info().await.unwrap_err() });
            until(|| !proxy.heads().is_empty()).await;
            tokio::time::pause();
            let e = call.await.unwrap();
            tokio::time::resume();
            assert_eq!(failure(&e), Some(want), "{scheme}");
            assert_eq!(proxy.signed().len(), 0, "{scheme}");
            proxy.set(Manner::SignIn("ann", "x"));
            let again = c.info().await;
            assert!(again.is_ok(), "{scheme}, {want:?}: {again:?}");
        }
    }
}

/// What the proxy refuses to one request it would refuse to the next: the settings are not asked
/// for in pages as well.
#[tokio::test]
async fn the_settings_are_asked_for_once() {
    let proxy = TestProxy::start(&[], Manner::Status(403)).await;
    let tls = over(&format!("127.0.0.1:{}", proxy.port), SignIn::None);
    let c = RestClient::new(ServerUrl::parse("https://chat.test").unwrap(), &tls).unwrap();
    let e = c.settings_public_all().await.unwrap_err();
    assert_eq!(failure(&e), Some(F::Refused));
    assert_eq!(proxy.heads().len(), 1);
}

/// The sign-in arrives as it was typed, from a request and from the live connection.
#[tokio::test]
async fn both_send_the_same_sign_in() {
    let (port, _) = serve(|_| Some(json_ok(r#"{"version":"8.9","success":true}"#))).await;
    for scheme in ["http", "socks5"] {
        for password in ["p%41w", "100%", "a:b@c", "ü \"[]"] {
            let proxy =
                TestProxy::start(&[("chat.test", port)], Manner::SignIn("ann", password)).await;
            let address = format!("{scheme}://127.0.0.1:{}", proxy.port);
            let tls = over(&address, basic("ann", password));
            let server = ServerUrl::parse("http://chat.test").unwrap();
            let c = RestClient::new(server, &tls).unwrap();
            assert!(c.info().await.is_ok(), "{scheme} {password}");
            let _ = connected("http://chat.test", &tls).await;
            let sent = proxy.signed();
            // The question, the request, the live connection.
            assert_eq!(sent.len(), 3, "{scheme} {password}");
            assert!(sent.iter().all(|s| *s == ("ann".into(), password.into())));
        }
    }
}

/// The address of a picture may be anybody's: over `http` it goes without the sign-in until the
/// workspace has proved it, and the proxy's 407 fails it alone. The workspace's own pictures wait
/// for nothing.
#[tokio::test]
async fn a_picture_is_not_the_first_to_send_the_sign_in() {
    let (port, _) = serve(|_| Some(json_ok(r#"{"version":"8.9","success":true}"#))).await;
    let names = [("chat.test", port), ("cdn.test", port)];
    for own in ["/api/info", "/other/a.png"] {
        let proxy = TestProxy::start(&names, Manner::SignIn("ann", "x")).await;
        let tls = over(&format!("127.0.0.1:{}", proxy.port), basic("ann", "x"));
        let server = ServerUrl::parse("http://chat.test").unwrap();
        let c = RestClient::new(server, &tls).unwrap();
        let picture = async || c.download("http://cdn.test/a.png").await.map(drop);
        for asked in 1..3 {
            assert_eq!(failure(&picture().await.unwrap_err()), Some(REFUSED));
            assert_eq!(proxy.heads().len(), asked);
        }
        assert!(proxy.signed().is_empty());
        assert!(c.download(own).await.is_ok(), "{own}");
        assert!(picture().await.is_ok());
        assert_eq!(proxy.signed().len(), 3);
    }
}

/// A proxy that never asks for the sign-in there is serves the pictures, over HTTP and SOCKS5.
#[tokio::test]
async fn a_picture_needs_no_sign_in_where_none_is_asked() {
    let (port, _) = serve(|_| Some(json_ok("{}"))).await;
    for scheme in ["http", "socks5"] {
        let proxy = TestProxy::start(&[("cdn.test", port)], Manner::Pass).await;
        let address = format!("{scheme}://127.0.0.1:{}", proxy.port);
        let tls = over(&address, basic("ann", "x"));
        let c = RestClient::new(ServerUrl::parse("http://chat.test").unwrap(), &tls).unwrap();
        for _ in 0..2 {
            assert!(
                c.download("http://cdn.test/a.png").await.is_ok(),
                "{scheme}"
            );
        }
        assert_eq!((proxy.heads().len(), proxy.signed().len()), (2, 0));
    }
}

/// A proxy that ends the connection of a request with a sign-in does not get it again at once.
#[tokio::test]
async fn a_closed_request_holds_the_sign_in_back() {
    let proxy = TestProxy::start(&[], Manner::SignIn("ann", "x")).await;
    let tls = over(&format!("127.0.0.1:{}", proxy.port), basic("ann", "x"));
    let server = ServerUrl::parse("https://chat.test").unwrap();
    let c = RestClient::new(server, &tls).unwrap();
    // It takes the sign-in, and does not know the server.
    assert_eq!(failure(&c.info().await.unwrap_err()), Some(F::Refused));
    proxy.set(Manner::Closes);
    assert_eq!(failure(&c.info().await.unwrap_err()), Some(F::BadAnswer));
    let sent = proxy.signed().len();
    proxy.set(Manner::SignIn("ann", "x"));
    assert_eq!(failure(&c.info().await.unwrap_err()), Some(F::BadAnswer));
    assert_eq!(proxy.signed().len(), sent);
}

/// A sign-in that the proxy no longer takes goes out once in a start, not from the live connection
/// and from the request for the user at the same time.
#[tokio::test]
async fn a_start_sends_a_refused_sign_in_once() {
    let (port, _) = serve(|_| Some(json_ok(r#"{"version":"8.9","success":true}"#))).await;
    for scheme in ["http", "socks5"] {
        for server in ["http://chat.test", "https://chat.test"] {
            let proxy =
                TestProxy::start(&[("chat.test", port)], Manner::SignIn("ann", "right")).await;
            let address = format!("{scheme}://127.0.0.1:{}", proxy.port);
            let tls = over(&address, basic("ann", "right"));
            let c = RestClient::new(ServerUrl::parse(server).unwrap(), &tls).unwrap();
            let _ = c.info().await;
            let mut sent = proxy.signed().len();
            assert!(sent > 0, "{scheme} {server}");
            proxy.set(Manner::SignIn("ann", "changed"));
            for n in 1..=3 {
                let e = connected(server, &tls).await;
                assert_eq!(failure(&e), Some(REFUSED), "{scheme} {server}, start {n}");
                let now = proxy.signed().len();
                assert!(
                    now <= sent + 1,
                    "{scheme} {server}, start {n}: {}",
                    now - sent
                );
                sent = now;
            }
        }
    }
}
