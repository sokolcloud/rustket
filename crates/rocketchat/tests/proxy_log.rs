//! Nothing of a proxy's sign-in is logged. Alone in its program, as the log is the process's.
#![allow(clippy::unwrap_used)]

#[path = "../../meteor-ddp/tests/common/proxy.rs"]
mod proxy;

use std::fmt::Write;
use std::sync::{Arc, Mutex};

use proxy::{Manner, TestProxy};
use rocketchat::proxy::{Entry, Rules, SignIn};
use rocketchat::{Credentials, RestClient, ServerUrl, Session, SessionOptions, TlsConfig};
use url::Url;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<String>>);

impl tracing::field::Visit for Log {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        writeln!(self.0.lock().unwrap(), "{field}={value:?}").unwrap();
    }
}

impl tracing::Subscriber for Log {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        span.record(&mut self.clone());
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, values: &tracing::span::Record<'_>) {
        values.record(&mut self.clone());
    }
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        event.record(&mut self.clone());
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test]
async fn no_proxy_secret_in_the_log() {
    let log = Log::default();
    tracing::subscriber::set_global_default(log.clone()).unwrap();
    let to = Url::parse("https://chat.test/private-path").unwrap();
    let mut port = 0;
    for manner in [
        Manner::Pass,
        Manner::SignIn("odd user", "pa%ss\"wrd"),
        Manner::SignIn("odd user", "another"),
        Manner::OnlyNtlm,
        Manner::Status(502),
        Manner::Closes,
        Manner::Answer(b"HTTP/1.1 407 pa%ss\"wrd\r\n\r\n".to_vec()),
    ] {
        for scheme in ["http", "socks5"] {
            let proxy = TestProxy::start(&[], manner.clone()).await;
            port = proxy.port;
            let sign_in = SignIn::Basic {
                user: "odd user".into(),
                password: "pa%ss\"wrd".into(),
            };
            let rules = Rules::manual(&format!("{scheme}://127.0.0.1:{port}"), "", sign_in);
            let Entry::Via(via) = rules.entry(&to) else {
                panic!("not proxied");
            };
            let ready = via.ready(&to, None, false).await;
            tracing::info!(?ready, ?rules, "of the test");
            if let Err(failure) = ready {
                tracing::info!(%failure, "of the test");
            }
            // A request and the live connection, of an `https` and an `http` server.
            let tls = TlsConfig::new().proxy(rules).build().unwrap();
            for server in ["https://chat.test", "http://chat.test"] {
                let server = ServerUrl::parse(server).unwrap();
                let c = RestClient::new(server.clone(), &tls).unwrap();
                let e = c.info().await.unwrap_err();
                tracing::info!(%e, ?e, "of the test");
                let options = SessionOptions::default();
                let credentials = Credentials::new("u", "t");
                let Err(e) = Session::start(server, &tls, credentials, options).await else {
                    panic!("connected");
                };
                let told = rocketchat::ConnectFailure::of(&e);
                tracing::info!(%e, ?e, ?told, "of the test");
            }
        }
    }
    let log = log.0.lock().unwrap();
    assert!(log.contains("refused the sign-in") && log.contains(&format!("127.0.0.1:{port}")));
    // The last one is the Base64 of "odd".
    for secret in ["odd", "pa%", "wrd", "pa%25", "private-path", "b2Rk"] {
        assert!(!log.contains(secret), "{secret}");
    }
}
