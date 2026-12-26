//! The rules and the gate of a proxy's sign-in against a proxy that listens.
#![allow(clippy::unwrap_used)]

#[path = "../../meteor-ddp/tests/common/proxy.rs"]
mod proxy;

use std::time::Duration;

use futures::future::join_all;
use proxy::{Manner, TestProxy};
use rocketchat::proxy::{Entry, Pass, ProxyFailure, Rules, SignIn};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use url::Url;

const REFUSED: ProxyFailure = ProxyFailure::SignIn { refused: true };

fn basic(user: &str, password: &str) -> SignIn {
    SignIn::Basic {
        user: user.into(),
        password: password.into(),
    }
}

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

async fn ready(rules: &Rules, to: &str) -> Result<Pass, ProxyFailure> {
    let Entry::Via(via) = rules.entry(&url(to)) else {
        panic!("{to} is not proxied");
    };
    within(via.ready(&url(to), None, false)).await
}

async fn within<T>(f: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(60), f)
        .await
        .unwrap()
}

/// A web server that answers everything with "ok".
async fn server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(tcp.read_u8().await?);
                }
                tcp.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n")
                    .await?;
                // A question (HEAD) wants no body.
                if !head.starts_with(b"HEAD") {
                    tcp.write_all(b"ok").await?;
                }
                tcp.shutdown().await
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wrong_sign_in_is_sent_once() {
    // Over HTTP the first refusal may be one for that server alone.
    for (scheme, times) in [("http", 2), ("socks5", 1)] {
        let proxy = TestProxy::start(&[], Manner::SignIn("ann", "right")).await;
        let address = format!("{scheme}://127.0.0.1:{}", proxy.port);
        let rules = Rules::manual(&address, "", basic("ann", "wrong"));
        // Four at once, over clones, one of them for the live connection, and one after them.
        let four = (0..4).map(|n| {
            let rules = rules.clone();
            tokio::spawn(async move {
                if n == 0 {
                    let route = rules.route(&url("wss://chat.test/websocket"), None).await;
                    route.map(drop)
                } else {
                    ready(&rules, "https://chat.test/api").await.map(drop)
                }
            })
        });
        for answer in within(join_all(four)).await {
            assert_eq!(answer.unwrap(), Err(REFUSED), "{scheme}");
        }
        for other in ["https://b.test", "https://c.test", "https://b.test"] {
            assert_eq!(ready(&rules, other).await.unwrap_err(), REFUSED);
        }
        let wrong = ("ann".to_owned(), "wrong".to_owned());
        assert_eq!(proxy.signed(), vec![wrong; times], "{scheme}");

        // The one corrected in the settings is another.
        let rules = Rules::manual(&address, "", basic("ann", "right"));
        let route = within(rules.route(&url("wss://chat.test/websocket"), None)).await;
        assert!(route.unwrap().proxy.unwrap().sign_in == basic("ann", "right"));
    }
}

/// What the live connection is told reaches the gate: also that a proxy which let it pass without
/// a sign-in asks for one now, and that it takes Basic no more.
#[tokio::test]
async fn the_live_connection_tells_the_gate() {
    let proxy = TestProxy::start(&[], Manner::Pass).await;
    let address = format!("127.0.0.1:{}", proxy.port);
    let rules = Rules::manual(&address, "", basic("ann", "x"));
    let live = url("wss://chat.test/websocket");
    let route = || within(rules.route(&live, None));
    let first = route().await.unwrap();
    let Entry::Via(via) = rules.entry(&url("https://chat.test")) else {
        panic!("not proxied");
    };
    assert_eq!(first.id, via.id());
    assert!(first.proxy.unwrap().sign_in == SignIn::Withheld);
    proxy.set(Manner::SignIn("ann", "x"));
    first.told.unwrap()(REFUSED);
    let signed = route().await.unwrap();
    assert!(signed.proxy.unwrap().sign_in == basic("ann", "x"));
    let sent = proxy.signed().len();
    proxy.set(Manner::OnlyNtlm);
    signed.told.unwrap()(ProxyFailure::NoBasic);
    for _ in 0..3 {
        assert_eq!(route().await.unwrap_err(), ProxyFailure::NoBasic);
        let other = ready(&rules, "https://b.test").await.unwrap_err();
        assert_eq!(other, ProxyFailure::NoBasic);
    }
    assert_eq!(proxy.signed().len(), sent);
}

#[tokio::test]
async fn a_proxy_without_basic_gets_nothing() {
    let proxy = TestProxy::start(&[], Manner::OnlyNtlm).await;
    let address = format!("127.0.0.1:{}", proxy.port);
    let rules = Rules::manual(&address, "", basic("ann", "x"));
    for to in ["https://chat.test", "http://chat.test"] {
        assert_eq!(
            ready(&rules, to).await.unwrap_err(),
            ProxyFailure::NoBasic,
            "{to}"
        );
    }
    assert_eq!(proxy.signed(), []);

    let rules = Rules::manual(&address, "", SignIn::None);
    let pass = ready(&rules, "http://chat.test").await.unwrap();
    let failure = within(pass.asked_to_sign_in(None)).await;
    assert_eq!(failure, ProxyFailure::NoBasic);
}

/// reqwest sends what the rules' address says: name and password as typed, and none while the
/// proxy does not accept them.
#[tokio::test]
async fn reqwest_sends_the_sign_in_as_typed() {
    let port = server().await;
    for (user, password) in [
        ("ann", "p%41w"),
        ("ann", "100%"),
        ("ann", "a:b@c/d?e#f"),
        ("ann", "ü \"[]"),
        ("dom\\ann", ""),
    ] {
        let proxy = TestProxy::start(&[("chat.test", port)], Manner::SignIn(user, password)).await;
        let address = format!("127.0.0.1:{}", proxy.port);
        let rules = Rules::manual(&address, "", basic(user, password));
        let of_client = rules.clone();
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::custom(move |url| of_client.address(url)))
            .build()
            .unwrap();
        let get = || within(client.get("http://chat.test/x").send());
        assert_eq!(get().await.unwrap().status(), 407);
        assert_eq!(proxy.signed(), []);

        let pass = ready(&rules, "http://chat.test/x").await.unwrap();
        assert_eq!(get().await.unwrap().text().await.unwrap(), "ok");
        pass.told(REFUSED);
        assert_eq!(get().await.unwrap().status(), 407);
        // The question and one request.
        let sent = (user.to_owned(), password.to_owned());
        assert_eq!(proxy.signed(), [sent.clone(), sent]);
    }
}

#[tokio::test]
async fn an_address_that_cannot_be_used_is_not_gone_round() {
    let port = server().await;
    let rules = Rules::manual("http://proxy corp:80", "<-loopback>", SignIn::None);
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::custom(move |url| rules.address(url)))
        .build()
        .unwrap();
    let sent = within(client.get(format!("http://127.0.0.1:{port}")).send()).await;
    assert!(sent.unwrap_err().is_connect());
}
