//! The WebSocket through a proxy.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/proxy.rs"]
mod proxy;

use std::sync::{Arc, Mutex};

use common::{MockServer, wait_connected, wait_state, within};
use futures::FutureExt;
use futures::future::BoxFuture;
use meteor_ddp::http::HeaderValue;
use meteor_ddp::{
    ConnectError, ConnectionState, Connector, DdpClient, DdpConfig, Proxy, ProxyFailure,
    ProxyScheme, ProxySource, Route, SignIn, ask,
};
use proxy::{Manner, TestProxy};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::crypto::aws_lc_rs::default_provider;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{ClientConfig, RootCertStore, ServerConfig};
use url::Url;

const BOTH: [ProxyScheme; 2] = [ProxyScheme::Http, ProxyScheme::Socks5];

/// Gives the same proxy with a new id each time, and keeps what it is told.
struct Source {
    proxy: Mutex<Result<Option<Proxy>, ProxyFailure>>,
    asked: Mutex<Vec<String>>,
    told: Arc<Mutex<Vec<ProxyFailure>>>,
}

impl Source {
    fn new(proxy: Result<Option<Proxy>, ProxyFailure>) -> Arc<Self> {
        Arc::new(Self {
            proxy: Mutex::new(proxy),
            asked: Mutex::default(),
            told: Arc::default(),
        })
    }

    fn told(&self) -> Vec<ProxyFailure> {
        self.told.lock().unwrap().clone()
    }
}

impl ProxySource for Source {
    fn route(&self, url: &Url) -> BoxFuture<'_, Result<Route, ProxyFailure>> {
        let mut asked = self.asked.lock().unwrap();
        asked.push(url.to_string());
        let id = asked.len() as u64;
        let told = Arc::clone(&self.told);
        let route = self.proxy.lock().unwrap().clone().map(|proxy| Route {
            id: if proxy.is_some() { id } else { 0 },
            proxy,
            told: Some(Box::new(move |failure| told.lock().unwrap().push(failure))),
        });
        async move { route }.boxed()
    }
}

fn at(scheme: ProxyScheme, port: u16, sign_in: SignIn) -> Proxy {
    Proxy {
        scheme,
        host: "127.0.0.1".into(),
        port,
        sign_in,
    }
}

fn basic(user: &str, password: &str) -> SignIn {
    SignIn::Basic {
        user: user.into(),
        password: password.into(),
    }
}

/// The failure of [`ask`] alone.
async fn asked(
    proxy: &Proxy,
    url: &Url,
    connector: Option<&Connector>,
) -> Result<(), ProxyFailure> {
    let asked = within(ask(proxy, url, connector)).await;
    asked.map_err(|ended| ended.failure)
}

/// The configuration of `server`'s tests for `url`, with `source`.
fn config(server: &MockServer, url: &str, source: &Arc<Source>) -> DdpConfig {
    let mut config = server.config().proxy(Arc::clone(source) as _);
    config.url = Url::parse(url).unwrap();
    config
        .headers
        .insert("user-agent", HeaderValue::from_static("Tester/1"));
    config
}

/// The failure of a first connection to `chat.test` through `proxy`, and what the source was told.
async fn failure(proxy: Result<Proxy, ProxyFailure>) -> (ProxyFailure, Vec<ProxyFailure>) {
    let server = MockServer::start().await;
    let source = Source::new(proxy.map(Some));
    let config = config(&server, "ws://chat.test/websocket", &source);
    match within(DdpClient::connect(config)).await {
        Err(ConnectError::Proxy(failure)) => (failure, source.told()),
        other => panic!("{other:?}"),
    }
}

/// `chat.test` is known to the proxy only, and the proxy is asked for at every attempt.
#[tokio::test]
async fn the_websocket_goes_through_the_proxy() {
    for scheme in BOTH {
        let mut server = MockServer::start().await;
        let proxy = TestProxy::start(&[("chat.test", server.port)], Manner::Pass).await;
        let source = Source::new(Ok(Some(at(scheme, proxy.port, SignIn::None))));
        let config = config(&server, "ws://chat.test/websocket", &source);
        let (client, conn) =
            tokio::join!(DdpClient::connect(config), server.accept_handshake("s1"));
        let client = client.unwrap();
        let head = match scheme {
            ProxyScheme::Socks5 => "SOCKS5 chat.test:80",
            _ => {
                "CONNECT chat.test:80 HTTP/1.1\r\nHost: chat.test:80\r\nUser-Agent: Tester/1\r\n\r\n"
            }
        };
        assert_eq!(proxy.heads(), [head]);
        let link = client.link().unwrap();
        assert_eq!((link.peer.port(), link.route), (proxy.port, 1));

        // The next connection asks again, and goes where the source says then.
        *source.proxy.lock().unwrap() = Ok(None);
        let mut state = client.watch_state();
        conn.kill();
        wait_state(&mut state, |s| !s.is_connected()).await;
        *source.proxy.lock().unwrap() = Ok(Some(at(scheme, proxy.port, basic("u", "p"))));
        let _conn = server.accept_handshake("s2").await;
        assert_eq!(wait_connected(&client).await, "s2");
        assert_eq!(proxy.heads().len(), 2);
        let asked = source.asked.lock().unwrap().clone();
        assert!(asked.len() >= 2 && asked.iter().all(|u| u == "ws://chat.test/websocket"));
        assert_eq!(client.link().unwrap().route, asked.len() as u64);
        assert_eq!(source.told(), []);
        client.close().await;
    }
}

/// A source that says "direct" changes nothing.
#[tokio::test]
async fn a_direct_route_is_the_connection_without_a_source() {
    let mut server = MockServer::start().await;
    let source = Source::new(Ok(None));
    let config = config(&server, server.url().as_str(), &source);
    let (client, _conn) = tokio::join!(DdpClient::connect(config), server.accept_handshake("s1"));
    let link = client.unwrap().link().unwrap();
    assert_eq!((link.peer.port(), link.route), (server.port, 0));
}

fn certified(name: &str) -> (CertificateDer<'static>, Arc<ServerConfig>) {
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec![name.to_owned()])
        .unwrap()
        .self_signed(&key)
        .unwrap();
    let der = cert.der().clone();
    let key = PrivateKeyDer::try_from(key.serialize_der()).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![der.clone()], key)
        .unwrap();
    (der, Arc::new(config))
}

fn trusting(certs: &[&CertificateDer<'static>]) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    for cert in certs {
        roots.add((*cert).clone()).unwrap();
    }
    ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth()
}

/// An `https://` proxy, and the server's own TLS inside of its TLS.
#[tokio::test]
async fn an_https_proxy_has_its_own_tls() {
    let mut server = MockServer::start().await;
    let (server_cert, tls) = certified("chat.test");
    let front = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (tls_port, plain_port) = (front.local_addr().unwrap().port(), server.port);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = front.accept().await {
            let mut inner = TlsAcceptor::from(Arc::clone(&tls))
                .accept(tcp)
                .await
                .unwrap();
            let mut plain = TcpStream::connect(("127.0.0.1", plain_port)).await.unwrap();
            tokio::spawn(async move {
                let _ = tokio::io::copy_bidirectional(&mut inner, &mut plain).await;
            });
        }
    });
    let (proxy_cert, tls) = certified("127.0.0.1");
    // Shares no protocol with the client's: only a client that names none gets in.
    let mut tls = ServerConfig::clone(&tls);
    tls.alpn_protocols = vec![b"other".to_vec()];
    let proxy = TestProxy::start_tls(&[("chat.test", tls_port)], Manner::Pass, Arc::new(tls)).await;
    let mut trusted = trusting(&[&server_cert, &proxy_cert]);
    trusted.alpn_protocols = vec![b"http/1.1".to_vec()];

    let through = at(ProxyScheme::Https, proxy.port, SignIn::None);
    let source = Source::new(Ok(Some(through.clone())));
    let url = "wss://chat.test/websocket";
    let connector = Connector::Rustls(Arc::new(trusted));
    let trusting_both = config(&server, url, &source).connector(connector.clone());
    let (client, _conn) = tokio::join!(
        DdpClient::connect(trusting_both),
        server.accept_handshake("s1")
    );
    let client = client.unwrap();
    assert!(proxy.heads()[0].starts_with("CONNECT chat.test:443 HTTP/1.1\r\n"));
    client.close().await;
    let https = Url::parse("https://chat.test/").unwrap();
    assert_eq!(asked(&through, &https, Some(&connector)).await, Ok(()));

    // A certificate nobody trusts, and no configuration for TLS.
    let only_server = Connector::Rustls(Arc::new(trusting(&[&server_cert])));
    for (connector, want) in [
        (Some(only_server), ProxyFailure::Unreachable),
        (Some(Connector::Plain), ProxyFailure::Unusable),
        (None, ProxyFailure::Unusable),
    ] {
        let mut config = config(&server, url, &source);
        config.connector = connector;
        match within(DdpClient::connect(config)).await {
            Err(ConnectError::Proxy(failure)) => assert_eq!(failure, want),
            other => panic!("{other:?}"),
        }
    }
}

/// Each failure as the error of a first connection and in the state of a running client; the
/// source is told of each that a proxy it chose ends in, also when no sign-in was sent. `NoAnswer` and `Timeout` need a paused
/// clock: `tunnel.rs`.
#[tokio::test]
async fn each_failure_has_its_name() {
    let asks = ProxyFailure::SignIn { refused: false };
    let withheld = ProxyFailure::SignIn { refused: true };
    let cases = [
        (Manner::SignIn("u", "p"), SignIn::None, asks, asks),
        (
            Manner::SignIn("u", "p"),
            SignIn::Withheld,
            withheld,
            withheld,
        ),
        (
            Manner::OnlyNtlm,
            SignIn::None,
            ProxyFailure::NoBasic,
            // SOCKS5 does not name what it would take.
            asks,
        ),
        (
            Manner::Status(403),
            SignIn::None,
            ProxyFailure::Refused,
            ProxyFailure::Refused,
        ),
        (
            Manner::Pass,
            SignIn::None,
            ProxyFailure::Refused,
            ProxyFailure::Refused,
        ),
    ];
    let bad = [
        Manner::Answer(b"SSH-2.0-x\r\n".to_vec()),
        Manner::Closes,
        Manner::Resets,
        Manner::LongHead,
        Manner::Early,
    ]
    .map(|m| {
        (
            m,
            SignIn::None,
            ProxyFailure::BadAnswer,
            ProxyFailure::BadAnswer,
        )
    });
    for (n, (manner, sign_in, http, socks)) in cases.into_iter().chain(bad).enumerate() {
        // It knows no name: `Pass` ends in its 502 and its reply 4.
        let proxy = TestProxy::start(&[], manner).await;
        for (scheme, want) in [(ProxyScheme::Http, http), (ProxyScheme::Socks5, socks)] {
            let got = failure(Ok(at(scheme, proxy.port, sign_in.clone()))).await;
            assert_eq!(got, (want, vec![want]), "case {n}, {scheme:?}");
        }
    }

    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let dead = at(ProxyScheme::Http, closed, basic("u", "p"));
    for (proxy, want) in [
        (Ok(dead), ProxyFailure::Unreachable),
        (Err(ProxyFailure::Unusable), ProxyFailure::Unusable),
    ] {
        let told = if proxy.is_ok() { vec![want] } else { vec![] };
        assert_eq!(failure(proxy.clone()).await, (want, told));
        let server = MockServer::start().await;
        let source = Source::new(proxy.map(Some));
        let client = DdpClient::spawn(config(&server, "ws://chat.test/websocket", &source));
        let mut state = client.watch_state();
        let lost = wait_state(&mut state, |s| {
            matches!(s, ConnectionState::Reconnecting { .. })
        })
        .await;
        let ConnectionState::Reconnecting { reason, proxy, .. } = lost else {
            unreachable!()
        };
        assert_eq!((proxy, reason), (Some(want), want.to_string()));
        client.close().await;
    }
}

/// The sign-in arrives as it was typed, whatever it is made of, and the source hears of a refused
/// one, once for each connection.
#[tokio::test]
async fn a_sign_in_arrives_as_typed_and_its_refusal_is_told() {
    for scheme in BOTH {
        for (user, password) in [
            ("user", "p%41w"),
            ("user", "100%"),
            ("user", "a:b@c"),
            ("ü \"[]", "ü \"[]"),
        ] {
            let mut server = MockServer::start().await;
            let names = [("chat.test", server.port)];
            let proxy = TestProxy::start(&names, Manner::SignIn(user, password)).await;
            let through = at(scheme, proxy.port, basic(user, password));
            let source = Source::new(Ok(Some(through)));
            let right = config(&server, "ws://chat.test/websocket", &source);
            let (client, _conn) =
                tokio::join!(DdpClient::connect(right), server.accept_handshake("s1"));
            client.unwrap().close().await;
            assert_eq!(proxy.signed(), [(user.to_owned(), password.to_owned())]);
            assert_eq!(source.told(), []);

            let refused = ProxyFailure::SignIn { refused: true };
            let wrong = at(scheme, proxy.port, basic(user, "other"));
            assert_eq!(failure(Ok(wrong)).await, (refused, vec![refused]));
            assert_eq!(proxy.signed().len(), 2);

            for (manner, want) in [
                (Manner::Status(502), ProxyFailure::Refused),
                (Manner::Closes, ProxyFailure::BadAnswer),
            ] {
                proxy.set(manner);
                let (got, told) = failure(Ok(at(scheme, proxy.port, basic(user, "x")))).await;
                assert_eq!(got, want);
                // SOCKS5 was closed before the sign-in was sent.
                let unsent = scheme == ProxyScheme::Socks5 && want == ProxyFailure::BadAnswer;
                assert_eq!(told, if unsent { vec![] } else { vec![got] });
            }
        }
    }
}

/// Its first colon ends a user name for an HTTP proxy, so one that has one is not sent: it would
/// be another's.
#[tokio::test]
async fn a_user_name_with_a_colon_is_for_socks_only() {
    let mut server = MockServer::start().await;
    let proxy = TestProxy::start(&[("chat.test", server.port)], Manner::SignIn("a:b", "p")).await;
    let refused = ProxyFailure::SignIn { refused: true };
    let https = Url::parse("https://chat.test/").unwrap();
    let http = at(ProxyScheme::Http, proxy.port, basic("a:b", "p"));
    assert_eq!(asked(&http, &https, None).await, Err(refused));
    assert_eq!(failure(Ok(http)).await.0, refused);
    assert_eq!(proxy.heads().len() + proxy.signed().len(), 0);

    let socks = at(ProxyScheme::Socks5, proxy.port, basic("a:b", "p"));
    assert_eq!(asked(&socks, &https, None).await, Ok(()));
    let config = config(&server, "ws://chat.test/", &Source::new(Ok(Some(socks))));
    let (client, _conn) = tokio::join!(DdpClient::connect(config), server.accept_handshake("s1"));
    client.unwrap().close().await;
}

/// A source that never answers ends at the limit for the proxy, not at that for all of it.
#[tokio::test(start_paused = true)]
async fn a_source_without_an_answer_ends_at_the_limit() {
    struct Never;
    impl ProxySource for Never {
        fn route(&self, _: &Url) -> BoxFuture<'_, Result<Route, ProxyFailure>> {
            std::future::pending().boxed()
        }
    }
    let url = Url::parse("ws://chat.test/websocket").unwrap();
    let ended = DdpClient::connect(DdpConfig::new(url).proxy(Arc::new(Never))).await;
    let late: Result<(), _> = Err(ConnectError::Proxy(ProxyFailure::Timeout));
    assert_eq!(format!("{:?}", ended.map(drop)), format!("{late:?}"));
}

/// `ask` looks at the sign-in alone: the proxy knows no name, so what it answers beside it is a
/// refusal.
#[tokio::test]
async fn ask_answers_for_the_sign_in_alone() {
    let refused = |refused| Err(ProxyFailure::SignIn { refused });
    for (scheme, url, head) in [
        (
            ProxyScheme::Http,
            "https://chat.test/a?b",
            "CONNECT chat.test:443 HTTP/1.1\r\nHost: chat.test:443\r\n\r\n",
        ),
        (
            ProxyScheme::Http,
            "http://chat.test:3000/a?b",
            "HEAD http://chat.test:3000/ HTTP/1.1\r\nHost: chat.test:3000\r\n\r\n",
        ),
        (ProxyScheme::Socks5, "https://chat.test/", ""),
    ] {
        let url = Url::parse(url).unwrap();
        let proxy = TestProxy::start(&[], Manner::SignIn("u", "p")).await;
        for (sign_in, want) in [
            (SignIn::None, refused(false)),
            (SignIn::Withheld, refused(true)),
            (basic("u", "x"), refused(true)),
            (basic("u", "p"), Ok(())),
        ] {
            let at = at(scheme, proxy.port, sign_in);
            assert_eq!(asked(&at, &url, None).await, want, "{at} {url}");
        }
        // The name of the server is not even said over SOCKS5.
        assert_eq!(proxy.heads().first().map_or("", |h| h), head);
        assert_eq!(proxy.signed().len(), 2);

        let at = at(scheme, proxy.port, SignIn::None);
        for (manner, want) in [
            (Manner::Pass, Ok(())),
            (Manner::Status(403), Ok(())),
            (
                Manner::OnlyNtlm,
                match scheme {
                    ProxyScheme::Socks5 => refused(false),
                    _ => Err(ProxyFailure::NoBasic),
                },
            ),
            (Manner::Closes, Err(ProxyFailure::BadAnswer)),
        ] {
            proxy.set(manner);
            assert_eq!(asked(&at, &url, None).await, want, "{at} {url}");
        }
    }
}
