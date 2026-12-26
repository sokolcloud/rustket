//! Clients that live on while the rules of the process change. Alone in its program, as the
//! rules are the process's.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "../../meteor-ddp/tests/common/proxy.rs"]
mod proxy;

use std::sync::{Arc, Mutex};

use proxy::{Manner, TestProxy};
use rocketchat::proxy::{Choice, ProxyFailure, SignIn};
use rocketchat::{Credentials, Error, RestClient, ServerUrl, TlsConfig};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

type Heads = Arc<Mutex<Vec<(usize, String)>>>;

/// Keeps its connections open. Every request, with the number of its connection.
async fn server() -> (u16, Heads) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heads = Heads::default();
    let log = Arc::clone(&heads);
    tokio::spawn(async move {
        let mut number = 0;
        while let Ok((mut tcp, _)) = listener.accept().await {
            number += 1;
            let log = Arc::clone(&log);
            tokio::spawn(async move {
                loop {
                    let head = common::read_request(&mut tcp).await;
                    if head.is_empty() {
                        return;
                    }
                    log.lock().unwrap().push((number, head));
                    let answer = "HTTP/1.1 200 OK\r\nContent-Length: 16\r\n\r\n{\"success\":true}";
                    if tcp.write_all(answer.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, heads)
}

/// The clients: calls, uploads, credentialed and anonymous downloads.
const WAYS: [&str; 4] = ["call", "upload", "/file-upload/f/a.png", "/other/a.png"];

/// One request of one client.
async fn one_way(c: &RestClient, way: &str) {
    match way {
        "call" => drop(c.info().await.unwrap()),
        "upload" => c
            .users_set_avatar("a.png", "image/png", vec![1])
            .await
            .unwrap(),
        path => {
            let file = c.download(path).await.unwrap();
            assert_eq!(futures::StreamExt::count(file.stream()).await, 1);
        }
    }
}

/// One request of each client.
async fn all_ways(c: &RestClient) {
    for way in WAYS {
        one_way(c, way).await;
    }
}

/// Another choice counts from the next request on, for every client, and nothing that is meant
/// for the proxy goes to the server over a connection from before.
#[tokio::test]
async fn a_new_choice_counts_for_the_next_request() {
    let (port, heads) = server().await;
    let taken = || std::mem::take(&mut *heads.lock().unwrap());
    let proxy = TestProxy::start(&[], Manner::SignIn("ann", "secret")).await;
    let by_hand = |password: &str| Choice::Manual {
        address: format!("127.0.0.1:{}", proxy.port),
        bypass: "<-loopback>".into(),
        sign_in: SignIn::Basic {
            user: "ann".into(),
            password: password.into(),
        },
    };
    let tls = TlsConfig::new().build().unwrap();
    let url = format!("http://127.0.0.1:{port}");
    rocketchat::proxy::set(Choice::None);
    let c = RestClient::new(ServerUrl::parse(&url).unwrap(), &tls).unwrap();
    c.set_credentials(Some(Credentials::new("u", "t")));
    all_ways(&c).await;
    all_ways(&c).await;
    let last = taken().iter().map(|(n, _)| *n).max().unwrap();
    assert_eq!(last, 4, "one connection each");
    assert!(proxy.heads().is_empty());
    let kept = c.http();

    rocketchat::proxy::set(by_hand("secret"));
    all_ways(&c).await;
    let through = taken();
    assert!(through.iter().all(|(n, _)| *n > last), "new connections");
    let requests = |heads: Vec<String>| {
        let requests = heads.into_iter().filter(|h| !h.starts_with("CONNECT "));
        requests.count()
    };
    // The question is a HEAD of its own or a request; the four are there in any case.
    assert!(requests(proxy.heads()) >= 4);
    // A client taken before goes the way it was built for, and has nothing for the proxy.
    let before = proxy.heads().len();
    kept.get(format!("{url}/kept")).send().await.unwrap();
    assert_eq!(proxy.heads().len(), before);
    let kept = taken();
    assert_eq!(kept.len(), 1);
    for (_, head) in through.iter().chain(&kept) {
        assert!(!head.to_ascii_lowercase().contains("proxy-authorization"));
    }

    // Each client sees the change by itself, whichever is the first to be used after it.
    for way in WAYS {
        let requests = || {
            proxy
                .heads()
                .iter()
                .filter(|h| !h.starts_with("HEAD"))
                .count()
        };
        for (choice, more) in [(Choice::None, 0), (by_hand("secret"), 1), (Choice::None, 0)] {
            rocketchat::proxy::set(choice);
            let before = requests();
            one_way(&c, way).await;
            assert_eq!(requests() - before, more, "{way}");
        }
    }
    taken();

    // A wrong one is tried once, until somebody asks for another try.
    rocketchat::proxy::set(by_hand("wrong"));
    let refused = ProxyFailure::SignIn { refused: true };
    let signed = || proxy.signed().iter().filter(|(_, p)| p == "wrong").count();
    for tries in [1, 1, 2] {
        if tries == 2 {
            rocketchat::proxy::retry_sign_in();
        }
        for _ in 0..3 {
            let e = c.info().await.unwrap_err();
            assert!(matches!(e, Error::Proxy(f) if f == refused), "{e:?}");
        }
        assert_eq!(signed(), tries);
    }
    assert!(taken().is_empty());

    // Whether an answer still counts for the pictures is not changed by it.
    c.end_waits();
    rocketchat::proxy::set(Choice::None);
    c.info().await.unwrap();
    assert!(!c.expects_answers());
    c.renew();
    assert!(c.expects_answers());
    assert_eq!(taken().len(), 1);
}
