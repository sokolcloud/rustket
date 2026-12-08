//! A caller that drops a call whose record body is parsed on a blocking
//! thread ends that parse and the connection. Its own test binary: it reads
//! the process-wide count of streamed parses.

#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{Chunks, serve_stream};
use rocketchat::rest::streamed_parses;
use rocketchat::{Credentials, RestClient, ServerUrl, TlsConfig};

async fn wait_for(what: &str, cond: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !cond() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{what}"));
}

#[tokio::test]
async fn a_dropped_caller_ends_the_streamed_parse() {
    // 9 MiB before the list, then a list that never ends.
    let (port, stats) = serve_stream(|_| {
        let head = std::iter::once(
            format!(r#"{{"skipped":"{}","messages":["#, "s".repeat(9 << 20)).into_bytes(),
        );
        let endless = std::iter::repeat(vec![b' '; 64 << 10]);
        let body: Chunks = Box::new(head.chain(endless));
        ("200 OK".into(), Vec::new(), body)
    })
    .await;
    let tls = TlsConfig::new().build().unwrap();
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let c = RestClient::new(url, &tls).unwrap();
    c.set_credentials(Some(Credentials::new("UID123", "SECRET-AUTH-TOKEN")));
    assert_eq!(streamed_parses(), (0, 0));
    let call = tokio::spawn(async move { c.get_pinned("R", 0, 10).await });
    wait_for("the parse never started", || streamed_parses() == (1, 1)).await;
    // The parse is running and the body keeps coming.
    let sent = stats.sent();
    wait_for("the body stopped", || stats.sent() > sent).await;
    assert_eq!(streamed_parses(), (1, 1));
    call.abort();
    assert!(call.await.unwrap_err().is_cancelled());
    wait_for("the parse outlived its caller", || {
        streamed_parses() == (1, 0)
    })
    .await;
    wait_for("the connection outlived its caller", || stats.closed() == 1).await;
}
