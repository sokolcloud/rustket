//! The one way an HTTP request goes out: [`RequestBuilder::send`], over the rules that its
//! client was built with. What went wrong at the proxy is told apart from what went wrong at the
//! server here, before anybody looks for a certificate in an error.

use std::cell::RefCell;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use meteor_ddp::{Connector, ProxyFailure, ProxyScheme, basic_offered};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, PROXY_AUTHENTICATE};
use reqwest::{IntoUrl, Method, Response, StatusCode};
use rustls::ClientConfig;
use serde::Serialize;
use tokio::task_local;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::http;
use url::Url;

use super::gate::{Pass, READY_WITHIN, Way};
use super::{Entry, Rules};
use crate::error::{Error, Result};

task_local! {
    /// The last address a request went to, and how, when it was through a proxy. An error of reqwest
    /// has the address that the request began with, whatever redirects came after it.
    static LAST: RefCell<Option<(Url, Option<Way>)>>;
}

/// An HTTP client and the rules it was built over. They stay together: a pooled direct
/// connection must not get what newer rules have for a proxy.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    ways: Arc<Ways>,
}

struct Ways {
    rules: Rules,
    /// The TLS configuration for an `https://` proxy that is asked about its sign-in.
    connector: Connector,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("rules", &self.ways.rules)
            .finish_non_exhaustive()
    }
}

impl Client {
    /// `builder`'s client over `rules`; a proxy that `builder` has, and the search reqwest does
    /// itself, are switched off. `tls` is for the question about a sign-in.
    pub(crate) fn build(
        builder: reqwest::ClientBuilder,
        rules: &Rules,
        tls: Arc<ClientConfig>,
    ) -> Result<Self> {
        let mut builder = builder.no_proxy();
        if !matches!(
            (rules.http(), rules.https()),
            (Entry::Direct, Entry::Direct)
        ) {
            let rules = rules.clone();
            builder = builder.proxy(reqwest::Proxy::custom(move |url| {
                let (address, way) = match rules.entry(url) {
                    Entry::Via(via) => {
                        let (address, way) = via.leave(url);
                        // Where there is no tunnel the sign-in is written before the connection
                        // is made, so the first word counts.
                        let first = via.tunnels(url) || !went_to(url);
                        (Some(address), first.then_some(Some(way)))
                    }
                    _ => (rules.address(url), Some(None)),
                };
                if let Some(way) = way {
                    let _ = LAST.try_with(|last| last.replace(Some((url.clone(), way))));
                }
                address
            }));
        }
        Ok(Self {
            http: builder.build()?,
            ways: Arc::new(Ways {
                rules: rules.clone(),
                connector: Connector::Rustls(tls),
            }),
        })
    }

    /// The rules it was built over.
    pub(crate) fn rules(&self) -> &Rules {
        &self.ways.rules
    }

    /// A request to `url`.
    pub fn request(&self, method: Method, url: impl IntoUrl) -> RequestBuilder {
        RequestBuilder {
            rb: self.http.request(method, url),
            ways: Arc::clone(&self.ways),
            foreign: false,
        }
    }

    /// `GET url`.
    pub fn get(&self, url: impl IntoUrl) -> RequestBuilder {
        self.request(Method::GET, url)
    }
}

/// A request of a [`Client`]. The methods are those of `reqwest::RequestBuilder`.
#[must_use = "nothing is sent before `send`"]
pub struct RequestBuilder {
    rb: reqwest::RequestBuilder,
    ways: Arc<Ways>,
    foreign: bool,
}

impl RequestBuilder {
    fn with(self, f: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder) -> Self {
        Self {
            rb: f(self.rb),
            ..self
        }
    }

    /// Whether the address comes from elsewhere ([`Via::ready`](super::Via::ready)).
    pub(crate) fn foreign(self, foreign: bool) -> Self {
        Self { foreign, ..self }
    }

    /// Adds a header.
    pub fn header<K, V>(self, name: K, value: V) -> Self
    where
        HeaderName: TryFrom<K>,
        <HeaderName as TryFrom<K>>::Error: Into<http::Error>,
        HeaderValue: TryFrom<V>,
        <HeaderValue as TryFrom<V>>::Error: Into<http::Error>,
    {
        self.with(|rb| rb.header(name, value))
    }

    /// The body as JSON.
    pub fn json<T: Serialize + ?Sized>(self, body: &T) -> Self {
        self.with(|rb| rb.json(body))
    }

    /// A multipart body.
    pub fn multipart(self, form: reqwest::multipart::Form) -> Self {
        self.with(|rb| rb.multipart(form))
    }

    /// The limit of the whole request, without the question about a proxy's sign-in before it.
    pub fn timeout(self, limit: Duration) -> Self {
        self.with(|rb| rb.timeout(limit))
    }

    /// Sends the request the way the client's rules have for its address: any answer of the
    /// server. [`Error::Proxy`] when it did not get there for the proxy's sake; the server then
    /// saw nothing of it. Waits first until it is known how the proxy may be asked
    /// ([`Via::ready`](super::Via::ready)).
    pub async fn send(self) -> Result<Response> {
        // On the heap: the futures of all callers hold it, nested in one another.
        Box::pin(self.sent()).await
    }

    async fn sent(self) -> Result<Response> {
        let Self { rb, ways, foreign } = self;
        let Ways { rules, connector } = &*ways;
        let (http, request) = rb.build_split();
        let request = request?;
        let url = request.url();
        match rules.entry(url) {
            Entry::Direct => {}
            Entry::Unusable => return Err(Error::Proxy(ProxyFailure::Unusable)),
            Entry::Via(via) => {
                let ready = via.ready(url, Some(connector), foreign).await;
                ready.map_err(Error::Proxy)?;
            }
        }
        let origin = url.origin();
        let (began, limit) = (Instant::now(), request.timeout().copied());
        let (sent, last) = LAST
            .scope(RefCell::default(), async {
                let sent = http.execute(request).await;
                (sent, LAST.with(RefCell::take))
            })
            .await;
        let (at, way) = last.unzip();
        let (seen, at) = match sent {
            Ok(resp) if asks_for_a_sign_in(rules, &resp) => {
                let seen = match basic_of(resp.headers()) {
                    None => Seen::SignIn,
                    Some(basic) => Seen::Kinds { basic },
                };
                (seen, resp.url().clone())
            }
            Ok(resp) => {
                if !foreign && matches!(rules.entry(resp.url()), Entry::Direct) {
                    super::note_reached(resp.url());
                }
                return Ok(resp);
            }
            // A proxy fails only a connection that was made for this request.
            Err(e) => match at.and_then(|at| Some((seen(rules, &e, &at)?, at))) {
                Some(seen) => seen,
                None => return Err(e.into()),
            },
        };
        let Entry::Via(via) = rules.entry(&at) else {
            return Err(Error::Proxy(ProxyFailure::BadAnswer));
        };
        let pass = Pass::gone(via, &at, way.flatten(), foreign, at.origin() != origin);
        let failure = match seen {
            Seen::Failure(failure) => {
                pass.told(failure);
                failure
            }
            Seen::Kinds { basic } => pass.answered(basic),
            Seen::SignIn => pass.asked_to_sign_in(Some(connector)).await,
        };
        let failure = match failure {
            ProxyFailure::SignIn { .. } if pass.left_out() => {
                let left = limit.map_or(READY_WITHIN, |l| l.saturating_sub(began.elapsed()));
                pass.ask_for_the_next(connector, left).await
            }
            failure => failure,
        };
        Err(Error::Proxy(failure))
    }
}

/// Whether the last word on this request was for `url`'s server.
fn went_to(url: &Url) -> bool {
    let same =
        |last: &Option<(Url, _)>| last.as_ref().is_some_and(|l| l.0.origin() == url.origin());
    LAST.try_with(|last| same(&last.borrow())).unwrap_or(false)
}

/// How a proxy ended a request.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Failure(ProxyFailure),
    /// It wants a sign-in, or another one; which kinds it takes is not known.
    SignIn,
    /// The same, and it named the kinds.
    Kinds {
        basic: bool,
    },
}

/// Whether `resp` is a proxy's 407. Inside a tunnel only the server speaks.
fn asks_for_a_sign_in(rules: &Rules, resp: &Response) -> bool {
    resp.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED
        && resp.url().scheme() == "http"
        && matches!(
            rules.entry(resp.url()),
            Entry::Via(via) if via.proxy().scheme != ProxyScheme::Socks5
        )
}

/// Whether Basic is among the kinds a 407 names; `None` when it names none.
fn basic_of(headers: &HeaderMap) -> Option<bool> {
    let values = headers.get_all(PROXY_AUTHENTICATE);
    basic_offered(values.iter().map(HeaderValue::as_bytes))
}

/// What `e` says about the proxy on the way to `url`; `None` when it is the server's, and for an
/// address that goes direct. hyper-util's types are private, so its texts tell:
/// `tests/proxy_errors.rs` provokes them.
fn seen(rules: &Rules, e: &reqwest::Error, url: &Url) -> Option<Seen> {
    use ProxyFailure as F;
    if !matches!(rules.entry(url), Entry::Via(_)) {
        return None;
    }
    if e.is_connect() && e.is_timeout() {
        return Some(Seen::Failure(F::Timeout));
    }
    let chain = std::iter::successors(std::error::Error::source(e), |e| e.source());
    for text in chain.map(ToString::to_string) {
        let failure = if let Some(what) = text.strip_prefix("tunnel error: ") {
            match what {
                "proxy authorization required" => return Some(Seen::SignIn),
                "failed to create underlying connection" => F::Unreachable,
                "unsuccessful" => F::Refused,
                _ => F::BadAnswer,
            }
        } else if let Some(what) = text.strip_prefix("SOCKS error: ") {
            match what {
                "credentials not accepted" | "server does not support user/pass authentication" => {
                    return Some(Seen::SignIn);
                }
                "failed to create underlying connection" => F::Unreachable,
                "io error during SOCKS handshake"
                | "failed parsing server response"
                | "server implements authentication incorrectly" => F::BadAnswer,
                _ => F::Refused,
            }
        } else {
            continue;
        };
        return Some(Seen::Failure(failure));
    }
    // The only connection made for an `http` address is the one to the proxy.
    (url.scheme() != "https" && e.is_connect()).then_some(Seen::Failure(F::Unreachable))
}
