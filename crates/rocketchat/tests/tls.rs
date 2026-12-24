//! TLS trust: self-signed servers, host-bound pins, rejected chains.

#![allow(clippy::unwrap_used)]

mod common;

use common::{http_response, json_ok, self_signed, serve, serve_tls};
use rocketchat::tls::{fingerprint, probe_certificate};
use rocketchat::{Error, RestClient, ServerUrl, TlsConfig};

const INFO: &str = r#"{"version":"8.9","success":true}"#;

#[tokio::test]
async fn untrusted_then_pinned() {
    let (cert, key) = self_signed(&["localhost"]);
    let fp = fingerprint(&cert);
    let (port, _) = serve_tls(cert.clone(), key, |_| Some(json_ok(INFO))).await;
    let server = ServerUrl::parse(&format!("https://localhost:{port}")).unwrap();

    let tls = TlsConfig::new().build().unwrap();
    let c = RestClient::new(server.clone(), &tls).unwrap();
    let e = c.info().await.unwrap_err();
    match &e {
        Error::Certificate { host, .. } => assert_eq!(host.as_deref(), Some("localhost")),
        other => panic!("expected Certificate, got {other:?}"),
    }
    assert!(!e.is_transient());
    let chain = tls.take_rejected_chain("localhost").unwrap();
    assert_eq!(chain[0].sha256, fp);
    assert!(tls.take_rejected_chain("localhost").is_none(), "taken once");

    let probed = probe_certificate(&server).await.unwrap();
    assert_eq!(probed[0].sha256, fp);

    let pinned = TlsConfig::new().trust("localhost", fp).build().unwrap();
    let c = RestClient::new(server, &pinned).unwrap();
    assert_eq!(c.info().await.unwrap().version.as_deref(), Some("8.9"));
}

#[tokio::test]
async fn pin_is_bound_to_host() {
    let (cert, key) = self_signed(&["localhost", "127.0.0.1"]);
    let fp = fingerprint(&cert);
    let (port, _) = serve_tls(cert, key, |_| Some(json_ok(INFO))).await;
    // Pinned for "localhost" only; the same certificate presented as 127.0.0.1 is rejected.
    let tls = TlsConfig::new().trust("localhost", fp).build().unwrap();
    let ok = RestClient::new(
        ServerUrl::parse(&format!("https://localhost:{port}")).unwrap(),
        &tls,
    )
    .unwrap();
    ok.info().await.unwrap();
    let other = RestClient::new(
        ServerUrl::parse(&format!("https://127.0.0.1:{port}")).unwrap(),
        &tls,
    )
    .unwrap();
    let e = other.info().await.unwrap_err();
    assert!(e.is_certificate_error(), "{e:?}");
    assert!(tls.take_rejected_chain("127.0.0.1").is_some());
    assert!(tls.take_rejected_chain("localhost").is_none());
}

/// Two servers of one TLS context keep their chains apart.
#[tokio::test]
async fn rejected_chains_are_per_host() {
    let (cert_a, key_a) = self_signed(&["localhost"]);
    let (cert_b, key_b) = self_signed(&["127.0.0.1"]);
    let (pa, _) = serve_tls(cert_a.clone(), key_a, |_| Some(json_ok(INFO))).await;
    let (pb, _) = serve_tls(cert_b.clone(), key_b, |_| Some(json_ok(INFO))).await;
    let tls = TlsConfig::new().build().unwrap();
    for url in [
        format!("https://localhost:{pa}"),
        format!("https://127.0.0.1:{pb}"),
    ] {
        let c = RestClient::new(ServerUrl::parse(&url).unwrap(), &tls).unwrap();
        assert!(c.info().await.unwrap_err().is_certificate_error());
    }
    for (host, cert) in [("localhost", &cert_a), ("127.0.0.1", &cert_b)] {
        assert_eq!(
            tls.take_rejected_chain(host).unwrap()[0].sha256,
            fingerprint(cert)
        );
    }
}

/// A picture of a host that a message names fails for its certificate as
/// before, and its chain is not kept; the server's own chain, rejected
/// earlier, is still the one shown.
#[tokio::test]
async fn foreign_pictures_record_no_chain() {
    let (cert_a, key_a) = self_signed(&["localhost"]);
    let (cert_b, key_b) = self_signed(&["127.0.0.1"]);
    let (pa, _) = serve_tls(cert_a.clone(), key_a, |_| Some(json_ok(INFO))).await;
    let (pb, _) = serve_tls(cert_b, key_b, |_| Some(json_ok(INFO))).await;
    let tls = TlsConfig::new().build().unwrap();
    let c = RestClient::new(
        ServerUrl::parse(&format!("https://localhost:{pa}")).unwrap(),
        &tls,
    )
    .unwrap();
    assert!(c.info().await.unwrap_err().is_certificate_error());
    for _ in 0..3 {
        let e = c
            .download(&format!("https://127.0.0.1:{pb}/img.png"))
            .await
            .unwrap_err();
        assert!(e.is_certificate_error(), "{e:?}");
    }
    // New connections keep to the rule.
    c.renew();
    assert!(
        c.download(&format!("https://127.0.0.1:{pb}/img.png"))
            .await
            .is_err()
    );
    assert!(tls.take_rejected_chain("127.0.0.1").is_none());
    assert_eq!(
        tls.take_rejected_chain("localhost").unwrap()[0].sha256,
        fingerprint(&cert_a)
    );
}

/// The certificate offered for pinning is the one the server showed, also
/// after a picture of another service on the same host was refused.
#[tokio::test]
async fn the_login_still_offers_its_certificate() {
    let (cert_a, key_a) = self_signed(&["localhost"]);
    let (cert_b, key_b) = self_signed(&["localhost"]);
    let (pa, _) = serve_tls(cert_a.clone(), key_a, |_| Some(json_ok(INFO))).await;
    let (pb, _) = serve_tls(cert_b, key_b, |_| Some(json_ok(INFO))).await;
    let tls = TlsConfig::new().build().unwrap();
    let c = RestClient::new(
        ServerUrl::parse(&format!("https://localhost:{pa}")).unwrap(),
        &tls,
    )
    .unwrap();
    assert!(c.info().await.unwrap_err().is_certificate_error());
    let e = c
        .download(&format!("https://localhost:{pb}/img.png"))
        .await
        .unwrap_err();
    assert!(e.is_certificate_error(), "{e:?}");
    let offered = tls.take_rejected_chain("localhost").unwrap();
    assert_eq!(offered[0].sha256, fingerprint(&cert_a));
    let pinned = TlsConfig::new()
        .trust("localhost", offered[0].sha256)
        .build()
        .unwrap();
    let c = RestClient::new(
        ServerUrl::parse(&format!("https://localhost:{pa}")).unwrap(),
        &pinned,
    )
    .unwrap();
    c.info().await.unwrap();
}

#[tokio::test]
async fn download_redirect_https_to_http_is_refused() {
    let (pb, log_b) = serve(|_| Some(http_response("200 OK", &[], "x"))).await;
    let (cert, key) = self_signed(&["localhost"]);
    let fp = fingerprint(&cert);
    let location = format!("http://127.0.0.1:{pb}/x");
    let (pa, _) = serve_tls(cert, key, move |_| {
        Some(http_response("302 Found", &[("Location", &location)], ""))
    })
    .await;
    let tls = TlsConfig::new().trust("localhost", fp).build().unwrap();
    let c = RestClient::new(
        ServerUrl::parse(&format!("https://localhost:{pa}")).unwrap(),
        &tls,
    )
    .unwrap();
    let e = c.download("/file-upload/x").await.unwrap_err();
    assert!(matches!(e, Error::Redirect { .. }), "{e:?}");
    assert!(log_b.lock().unwrap().is_empty());
}

/// An HTTP/2 connection that goes silent with a request open is given up
/// after 10 s and another 10 s for the answer to a ping, long before the
/// 60 s of an API call.
#[tokio::test]
async fn a_silent_http2_connection_is_given_up() {
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::rustls::{self, pki_types};
    let (cert, key) = self_signed(&["localhost"]);
    let fp = fingerprint(&cert);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![pki_types::CertificateDer::from(cert)],
            pki_types::PrivateKeyDer::Pkcs8(pki_types::PrivatePkcs8KeyDer::from(key)),
        )
        .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (asked_tx, asked) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (s, _) = listener.accept().await.unwrap();
        let mut s = acceptor.accept(s).await.unwrap();
        // Empty SETTINGS, and the ACK of the client's.
        s.write_all(&[0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 4, 1, 0, 0, 0, 0])
            .await
            .unwrap();
        s.flush().await.unwrap();
        s.read_exact(&mut [0; 24]).await.unwrap();
        // Frames until the request's HEADERS (type 1); then nothing more.
        loop {
            let mut head = [0; 9];
            s.read_exact(&mut head).await.unwrap();
            let len = u32::from_be_bytes([0, head[0], head[1], head[2]]);
            s.read_exact(&mut vec![0; len as usize]).await.unwrap();
            if head[3] == 1 {
                break;
            }
        }
        asked_tx.send(()).unwrap();
        std::future::pending::<()>().await;
    });
    let tls = TlsConfig::new().trust("localhost", fp).build().unwrap();
    let server = ServerUrl::parse(&format!("https://localhost:{port}")).unwrap();
    let c = RestClient::new(server, &tls).unwrap();
    let call = tokio::spawn(async move { c.info().await });
    asked.await.unwrap();
    // The waiting passes in virtual time.
    tokio::time::pause();
    let t0 = tokio::time::Instant::now();
    let e = call.await.unwrap().unwrap_err();
    assert!(e.is_transient(), "{e:?}");
    let took = t0.elapsed();
    assert!(
        (Duration::from_secs(18)..Duration::from_secs(25)).contains(&took),
        "{took:?}"
    );
}
