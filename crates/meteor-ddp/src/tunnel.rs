//! A connection through a proxy: which one ([`ProxySource`]), and the handshake with it
//! (CONNECT, SOCKS5). What the proxy says is never logged, but for the number of its HTTP status.

use std::fmt;
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use futures::future::BoxFuture;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout_at};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::ClientConfig;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_tungstenite::Connector;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tracing::info;
use url::{Host, Url};

use crate::driver::connect_any;

/// Limit over the choice of the proxy, the lookup of its name, the TCP connect and the handshake.
pub(crate) const PROXY_WITHIN: Duration = Duration::from_secs(15);
/// Longest head of a proxy's answer that is read.
const MAX_HEAD: usize = 8 * 1024;

/// How a [`Proxy`] is spoken to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProxyScheme {
    /// HTTP (CONNECT) over plain TCP.
    Http,
    /// HTTP (CONNECT) over TLS.
    Https,
    /// SOCKS5; the proxy looks up the server's name.
    Socks5,
}

/// What a [`Proxy`] is told about who asks. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub enum SignIn {
    /// None is known.
    None,
    /// There is one, but it is held back: it is not sent.
    Withheld,
    /// User name and password, as typed (not encoded).
    Basic {
        /// User name.
        user: String,
        /// Password.
        password: String,
    },
}

impl fmt::Debug for SignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::None => "None",
            Self::Withheld => "Withheld",
            Self::Basic { .. } => "Basic(..)",
        })
    }
}

/// A proxy server. `Debug` and `Display` write `scheme://host:port`, never the sign-in.
#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    /// How it is spoken to.
    pub scheme: ProxyScheme,
    /// Its name or IP address (IPv6 with or without brackets).
    pub host: String,
    /// Its port.
    pub port: u16,
    /// What it is told about who asks.
    pub sign_in: SignIn,
}

impl Proxy {
    fn bare_host(&self) -> &str {
        self.host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(&self.host)
    }

    fn asks_again(&self) -> ProxyFailure {
        ProxyFailure::SignIn {
            refused: self.sign_in != SignIn::None,
        }
    }
}

impl fmt::Display for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = match self.scheme {
            ProxyScheme::Http => "http",
            ProxyScheme::Https => "https",
            ProxyScheme::Socks5 => "socks5",
        };
        let host = self.bare_host();
        if host.contains(':') {
            write!(f, "{scheme}://[{host}]:{}", self.port)
        } else {
            write!(f, "{scheme}://{host}:{}", self.port)
        }
    }
}

impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Why no connection came about through a proxy. The texts are fixed: nothing in them comes from
/// the proxy or from the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ProxyFailure {
    /// The proxy's address, or a part of its settings, cannot be used.
    #[error("the proxy address cannot be used")]
    Unusable,
    /// No connection to the proxy (its name, TCP, or TLS with an `https://` proxy).
    #[error("the proxy cannot be reached")]
    Unreachable,
    /// Connected, then silent.
    #[error("the proxy did not answer in time")]
    NoAnswer,
    /// Nothing came in time; whether the proxy or the server was silent is not known.
    #[error("no answer came through the proxy in time")]
    Timeout,
    /// The proxy wants a user name and a password.
    #[error("{}", if *.refused {
        "the proxy did not accept the user name or password"
    } else {
        "the proxy asks for a user name and password"
    })]
    SignIn {
        /// The proxy has a sign-in, sent or [`Withheld`](SignIn::Withheld).
        refused: bool,
    },
    /// The proxy wants a sign-in, and Basic is not among the kinds it names.
    #[error("the proxy asks for a kind of sign-in that is not supported")]
    NoBasic,
    /// The proxy did not connect to the server.
    #[error("the proxy did not connect to the server")]
    Refused,
    /// The answer is none of HTTP or SOCKS5, is too long or ended early.
    #[error("the proxy gave an unexpected answer")]
    BadAnswer,
}

/// Why a question to a proxy, or a connection through it, came to nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    /// What went wrong.
    pub failure: ProxyFailure,
    /// The proxy has a sign-in and did not get it, so `failure` says nothing about it.
    pub unsent: bool,
}

impl From<ProxyFailure> for Ended {
    fn from(failure: ProxyFailure) -> Self {
        Self {
            failure,
            unsent: false,
        }
    }
}

/// What came of a way to `proxy`. `sent`: something with the sign-in went out.
fn ended<T>(result: Result<T, ProxyFailure>, proxy: &Proxy, sent: bool) -> Result<T, Ended> {
    use ProxyFailure::{BadAnswer, NoAnswer};
    result.map_err(|failure| Ended {
        failure,
        unsent: !sent
            && matches!(proxy.sign_in, SignIn::Basic { .. })
            && matches!(failure, NoAnswer | BadAnswer),
    })
}

/// The way to a server, as a [`ProxySource`] chose it.
pub struct Route {
    /// Names this way among those of the source; 0 is the direct one.
    pub id: u64,
    /// The proxy; `None` is a direct connection.
    pub proxy: Option<Proxy>,
    /// Called with the failure when no connection through `proxy` came about, whatever it was
    /// told about who asks; not when that is [`unsent`](Ended::unsent).
    pub told: Option<Box<dyn FnOnce(ProxyFailure) + Send>>,
}

impl Route {
    /// The direct way.
    pub fn direct() -> Self {
        Self {
            id: 0,
            proxy: None,
            told: None,
        }
    }
}

impl fmt::Debug for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Route")
            .field("id", &self.id)
            .field("proxy", &self.proxy)
            .finish_non_exhaustive()
    }
}

/// Decides which way a connection goes; asked anew at every attempt.
pub trait ProxySource: Send + Sync {
    /// The way to the WebSocket address `url` (`ws` or `wss`).
    fn route(&self, url: &Url) -> BoxFuture<'_, Result<Route, ProxyFailure>>;
}

/// `source`'s answer by `deadline`.
pub(crate) async fn route(
    source: &dyn ProxySource,
    url: &Url,
    deadline: Instant,
) -> Result<Route, ProxyFailure> {
    by(deadline, ProxyFailure::Timeout, source.route(url)).await
}

/// Asks `proxy` whether it takes its sign-in, on a connection of its own that is closed
/// afterwards. Any answer but a refused or missing sign-in is `Ok`: `Refused` says nothing about
/// it. An `https`/`wss` address is asked for with CONNECT, an `http`/`ws` one with `HEAD` and the
/// server's whole address; SOCKS5 goes to the end of the sign-in. `connector` is the TLS
/// configuration for an `https://` proxy (see [`DdpConfig::proxy`](crate::DdpConfig::proxy)).
pub async fn ask(proxy: &Proxy, url: &Url, connector: Option<&Connector>) -> Result<(), Ended> {
    ask_over(proxy, url, connector, dial(proxy)).await
}

/// [`ask`] over the TCP connection that `connect` makes.
async fn ask_over<S>(
    proxy: &Proxy,
    url: &Url,
    connector: Option<&Connector>,
    connect: impl Future<Output = io::Result<S>>,
) -> Result<(), Ended>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let deadline = Instant::now() + PROXY_WITHIN;
    let target = Target::of(url).ok_or(ProxyFailure::Refused)?;
    let mut sent = false;
    let way = reach(proxy, connector, deadline, connect).await;
    let mut way = ended(way, proxy, sent)?;
    let asked = by(deadline, ProxyFailure::NoAnswer, async {
        if proxy.scheme == ProxyScheme::Socks5 {
            return socks_sign_in(&mut way, proxy, &mut sent).await;
        }
        sent = true;
        let request = if matches!(url.scheme(), "http" | "ws") {
            target.head(proxy)
        } else {
            target.connect(proxy, None)
        };
        send(&mut way, &request).await?;
        match read_head(&mut way).await? {
            head if head.status == 407 => Err(head.asks(proxy)),
            _ => Ok(()),
        }
    })
    .await;
    ended(asked, proxy, sent)
}

/// A connection to `url`'s server through `proxy`, over the TCP connection that `connect` makes.
pub(crate) async fn open<S>(
    proxy: &Proxy,
    url: &Url,
    agent: Option<&HeaderValue>,
    connector: Option<&Connector>,
    deadline: Instant,
    connect: impl Future<Output = io::Result<S>>,
) -> Result<Way<S>, Ended>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let target = Target::of(url).ok_or(ProxyFailure::Refused)?;
    let mut sent = false;
    let way = reach(proxy, connector, deadline, connect).await;
    let mut way = ended(way, proxy, sent)?;
    let opened = by(deadline, ProxyFailure::NoAnswer, async {
        if proxy.scheme == ProxyScheme::Socks5 {
            socks_sign_in(&mut way, proxy, &mut sent).await?;
            return socks_connect(&mut way, &target).await;
        }
        sent = true;
        send(&mut way, &target.connect(proxy, agent)).await?;
        let head = read_head(&mut way).await?;
        match head.status {
            // The server speaks only after us: earlier bytes are not its own.
            200..=299 if head.followed => Err(ProxyFailure::BadAnswer),
            200..=299 => Ok(()),
            407 => Err(head.asks(proxy)),
            status => {
                info!(status, "the proxy did not open a connection to the server");
                Err(ProxyFailure::Refused)
            }
        }
    })
    .await;
    ended(opened, proxy, sent)?;
    Ok(way)
}

/// A TCP connection to the proxy; only the proxy's own name is looked up.
pub(crate) async fn dial(proxy: &Proxy) -> io::Result<TcpStream> {
    let addrs = tokio::net::lookup_host((proxy.bare_host(), proxy.port)).await?;
    connect_any(addrs.collect(), TcpStream::connect).await
}

async fn by<T>(
    deadline: Instant,
    late: ProxyFailure,
    fut: impl Future<Output = Result<T, ProxyFailure>>,
) -> Result<T, ProxyFailure> {
    timeout_at(deadline, fut).await.unwrap_or(Err(late))
}

/// The connection to the proxy itself, with its TLS.
async fn reach<S>(
    proxy: &Proxy,
    connector: Option<&Connector>,
    deadline: Instant,
    connect: impl Future<Output = io::Result<S>>,
) -> Result<Way<S>, ProxyFailure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // RFC 7617, 2: the first colon ends the user name.
    if proxy.scheme != ProxyScheme::Socks5
        && matches!(&proxy.sign_in, SignIn::Basic { user, .. } if user.contains(':'))
    {
        return Err(proxy.asks_again());
    }
    let tls = match proxy.scheme {
        ProxyScheme::Https => Some(tls_to(proxy, connector)?),
        ProxyScheme::Http | ProxyScheme::Socks5 => None,
    };
    let tcp = by(deadline, ProxyFailure::Unreachable, async {
        connect.await.map_err(|_| ProxyFailure::Unreachable)
    })
    .await?;
    let Some((config, name)) = tls else {
        return Ok(Way::Plain(tcp));
    };
    by(deadline, ProxyFailure::NoAnswer, async {
        match TlsConnector::from(config).connect(name, tcp).await {
            Ok(stream) => Ok(Way::Tls(Box::new(stream))),
            Err(_) => Err(ProxyFailure::Unreachable),
        }
    })
    .await
}

fn tls_to(
    proxy: &Proxy,
    connector: Option<&Connector>,
) -> Result<(Arc<ClientConfig>, ServerName<'static>), ProxyFailure> {
    let Some(Connector::Rustls(config)) = connector else {
        return Err(ProxyFailure::Unusable);
    };
    let mut config = ClientConfig::clone(config);
    config.alpn_protocols.clear();
    let name =
        ServerName::try_from(proxy.bare_host().to_owned()).map_err(|_| ProxyFailure::Unusable)?;
    Ok((Arc::new(config), name))
}

async fn send<S: AsyncWrite + Unpin>(stream: &mut S, bytes: &[u8]) -> Result<(), ProxyFailure> {
    let sent = async {
        stream.write_all(bytes).await?;
        stream.flush().await
    };
    sent.await.map_err(|_: io::Error| ProxyFailure::BadAnswer)
}

/// The server the proxy is asked for.
struct Target {
    host: Host<String>,
    port: u16,
}

impl Target {
    fn of(url: &Url) -> Option<Self> {
        Some(Self {
            host: url.host()?.to_owned(),
            port: url.port_or_known_default()?,
        })
    }

    fn connect(&self, proxy: &Proxy, agent: Option<&HeaderValue>) -> Vec<u8> {
        let Self { host, port } = self;
        let mut out =
            format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n").into_bytes();
        if let Some(agent) = agent {
            out.extend_from_slice(b"User-Agent: ");
            out.extend_from_slice(agent.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        finish(out, proxy)
    }

    /// The server's root only: the path of an address can be private.
    fn head(&self, proxy: &Proxy) -> Vec<u8> {
        let Self { host, port } = self;
        let out = format!("HEAD http://{host}:{port}/ HTTP/1.1\r\nHost: {host}:{port}\r\n");
        finish(out.into_bytes(), proxy)
    }
}

/// Ends a request's head, with the sign-in when there is one to send.
fn finish(mut out: Vec<u8>, proxy: &Proxy) -> Vec<u8> {
    if let SignIn::Basic { user, password } = &proxy.sign_in {
        let encoded = STANDARD.encode(format!("{user}:{password}"));
        out.extend_from_slice(format!("Proxy-Authorization: Basic {encoded}\r\n").as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out
}

/// What counts of the head of an HTTP answer.
#[derive(Debug, PartialEq, Eq)]
struct Head {
    status: u16,
    /// `Proxy-Authenticate` names methods, and none is Basic.
    only_others: bool,
    /// Bytes came after the empty line.
    followed: bool,
}

impl Head {
    /// What a 407 means.
    fn asks(&self, proxy: &Proxy) -> ProxyFailure {
        if self.only_others {
            ProxyFailure::NoBasic
        } else {
            proxy.asks_again()
        }
    }
}

/// Reads to the empty line, at most [`MAX_HEAD`] bytes.
async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> Result<Head, ProxyFailure> {
    let mut buf = vec![0; MAX_HEAD];
    let mut len = 0;
    loop {
        // A full buffer reads nothing more, like the end of the stream.
        let n = stream
            .read(&mut buf[len..])
            .await
            .map_err(|_| ProxyFailure::BadAnswer)?;
        if n == 0 {
            return Err(ProxyFailure::BadAnswer);
        }
        let seen = len.saturating_sub(2);
        len += n;
        let read = &buf[..len];
        const HTTP: &[u8] = b"HTTP/1.";
        if !read.iter().zip(HTTP).all(|(a, b)| a == b) {
            return Err(ProxyFailure::BadAnswer);
        }
        if let Some(end) = end_of_head(&read[seen..]) {
            return parse_head(&read[..seen + end], seen + end < len)
                .ok_or(ProxyFailure::BadAnswer);
        }
    }
}

/// The length up to and with the first empty line.
fn end_of_head(bytes: &[u8]) -> Option<usize> {
    (0..bytes.len()).find_map(|i| {
        let rest = &bytes[i..];
        if rest.starts_with(b"\n\r\n") {
            Some(i + 3)
        } else if rest.starts_with(b"\n\n") {
            Some(i + 2)
        } else {
            None
        }
    })
}

fn parse_head(head: &[u8], followed: bool) -> Option<Head> {
    let mut lines = head
        .split(|b| *b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    // "HTTP/1.x NNN", then a space and any text, or nothing.
    let line = lines.next()?;
    let status = match line.get(7..)? {
        [version, b' ', code @ ..] if version.is_ascii_digit() => code,
        _ => return None,
    };
    let status = match status {
        [a @ b'1'..=b'9', b, c] | [a @ b'1'..=b'9', b, c, b' ', ..]
            if b.is_ascii_digit() && c.is_ascii_digit() =>
        {
            [a, b, c]
                .iter()
                .fold(0, |n, d| n * 10 + u16::from(**d - b'0'))
        }
        _ => return None,
    };
    let asks = lines.filter_map(|line| {
        let colon = line.iter().position(|b| *b == b':')?;
        line[..colon]
            .eq_ignore_ascii_case(b"proxy-authenticate")
            .then_some(&line[colon + 1..])
    });
    Some(Head {
        status,
        only_others: basic_offered(asks) == Some(false),
        followed,
    })
}

/// Whether Basic is among the methods that the `Proxy-Authenticate` values of an answer name;
/// `None` when they name none.
pub fn basic_offered<'a>(values: impl IntoIterator<Item = &'a [u8]>) -> Option<bool> {
    let mut offered = None;
    for value in values {
        for method in methods(&String::from_utf8_lossy(value)) {
            *offered.get_or_insert(false) |= method.eq_ignore_ascii_case("basic");
        }
    }
    offered
}

/// The names of the methods in a `Proxy-Authenticate` value (RFC 9110, 11.6.1): a list whose
/// elements are a method, a method with its first parameter or token, or a further parameter.
fn methods(value: &str) -> Vec<&str> {
    let (mut quoted, mut escaped) = (false, false);
    value
        .split(|c| {
            let ends = c == ',' && !quoted;
            match c {
                _ if escaped => escaped = false,
                '\\' if quoted => escaped = true,
                '"' => quoted = !quoted,
                _ => {}
            }
            ends
        })
        .filter_map(|element| {
            let element = element.trim();
            let end = element
                .find(|c: char| c.is_ascii_whitespace() || c == '=')
                .unwrap_or(element.len());
            let (name, rest) = element.split_at(end);
            (!name.is_empty() && !rest.trim_start().starts_with('=')).then_some(name)
        })
        .collect()
}

async fn receive<const N: usize, S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<[u8; N], ProxyFailure> {
    let mut buf = [0; N];
    match stream.read_exact(&mut buf).await {
        Ok(_) => Ok(buf),
        Err(_) => Err(ProxyFailure::BadAnswer),
    }
}

/// SOCKS5 to the end of the sign-in (RFC 1928, 3; RFC 1929). One method is offered. `sent` becomes
/// true when user name and password go out.
async fn socks_sign_in<S>(
    stream: &mut S,
    proxy: &Proxy,
    sent: &mut bool,
) -> Result<(), ProxyFailure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let sign_in = match &proxy.sign_in {
        SignIn::Basic { user, password } => {
            // One that does not fit cannot be the right one.
            let (Ok(u), Ok(p)) = (u8::try_from(user.len()), u8::try_from(password.len())) else {
                return Err(proxy.asks_again());
            };
            let mut message = vec![1, u];
            message.extend_from_slice(user.as_bytes());
            message.push(p);
            message.extend_from_slice(password.as_bytes());
            Some(message)
        }
        SignIn::None | SignIn::Withheld => None,
    };
    let method = if sign_in.is_some() { 2 } else { 0 };
    send(stream, &[5, 1, method]).await?;
    match receive(stream).await? {
        [5, 0xff] => return Err(proxy.asks_again()),
        [5, chosen] if chosen == method => {}
        _ => return Err(ProxyFailure::BadAnswer),
    }
    let Some(message) = sign_in else {
        return Ok(());
    };
    *sent = true;
    send(stream, &message).await?;
    match receive(stream).await? {
        [1, 0] => Ok(()),
        [1, _] => Err(proxy.asks_again()),
        _ => Err(ProxyFailure::BadAnswer),
    }
}

/// The SOCKS5 request for `target` (RFC 1928, 4 to 6).
async fn socks_connect<S>(stream: &mut S, target: &Target) -> Result<(), ProxyFailure>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut request = vec![5, 1, 0];
    match &target.host {
        Host::Ipv4(ip) => {
            request.push(1);
            request.extend_from_slice(&ip.octets());
        }
        Host::Ipv6(ip) => {
            request.push(4);
            request.extend_from_slice(&ip.octets());
        }
        Host::Domain(name) => {
            let len = u8::try_from(name.len()).map_err(|_| ProxyFailure::Refused)?;
            request.extend_from_slice(&[3, len]);
            request.extend_from_slice(name.as_bytes());
        }
    }
    request.extend_from_slice(&target.port.to_be_bytes());
    send(stream, &request).await?;
    match receive(stream).await? {
        [5, 0] => {}
        [5, _] => return Err(ProxyFailure::Refused),
        _ => return Err(ProxyFailure::BadAnswer),
    }
    // The address the proxy uses is read, so that the server's bytes come next, and not kept.
    let address = match receive(stream).await? {
        [0, 1] => 4,
        [0, 4] => 16,
        [0, 3] => usize::from(receive::<1, _>(stream).await?[0]),
        _ => return Err(ProxyFailure::BadAnswer),
    };
    let mut rest = vec![0; address + 2];
    match stream.read_exact(&mut rest).await {
        Ok(_) => Ok(()),
        Err(_) => Err(ProxyFailure::BadAnswer),
    }
}

/// The stream a WebSocket runs over: TCP, or TLS with an `https://` proxy.
pub(crate) enum Way<S> {
    Plain(S),
    Tls(Box<TlsStream<S>>),
}

impl<S> Way<S> {
    /// The TCP connection below.
    pub(crate) fn socket(&self) -> &S {
        match self {
            Self::Plain(s) => s,
            Self::Tls(s) => s.get_ref().0,
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncRead for Way<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> AsyncWrite for Way<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write_vectored(cx, bufs),
            Self::Tls(s) => Pin::new(s).poll_write_vectored(cx, bufs),
        }
    }

    fn is_write_vectored(&self) -> bool {
        match self {
            Self::Plain(s) => s.is_write_vectored(),
            Self::Tls(s) => s.is_write_vectored(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::future::{pending, ready};
    use std::net::SocketAddr;
    use tokio::io::{DuplexStream, duplex};
    use tokio::net::TcpListener;

    /// What the longest head has.
    const LIMIT: usize = 8192;

    fn proxy(scheme: ProxyScheme) -> Proxy {
        Proxy {
            scheme,
            host: "proxy.test".into(),
            port: 3128,
            sign_in: SignIn::None,
        }
    }

    fn url() -> Url {
        Url::parse("wss://chat.test/websocket").unwrap()
    }

    /// The outcome of [`open`] with the limit of a real connection.
    async fn opened<S: AsyncRead + AsyncWrite + Unpin>(
        proxy: &Proxy,
        connect: impl Future<Output = io::Result<S>>,
    ) -> Result<(), ProxyFailure> {
        let deadline = Instant::now() + PROXY_WITHIN;
        let opened = open(proxy, &url(), None, None, deadline, connect).await;
        opened.map(drop).map_err(|e| e.failure)
    }

    /// The outcome of CONNECT when the proxy says `answer` in pieces of `piece` bytes, then closes.
    async fn answered(answer: &[u8], piece: usize) -> Result<(), ProxyFailure> {
        let (ours, mut theirs) = duplex(1024);
        let proxy = proxy(ProxyScheme::Http);
        let says = async move {
            for part in answer.chunks(piece) {
                let _ = theirs.write_all(part).await;
                tokio::task::yield_now().await;
            }
            // The request is read, so that nothing but the answer ends the connection.
            let _ = theirs.read(&mut [0; 1024]).await;
        };
        tokio::join!(opened(&proxy, ready(Ok(ours))), says).0
    }

    #[tokio::test]
    async fn answers_to_connect() {
        let asks = Err(ProxyFailure::SignIn { refused: false });
        let no_basic = Err(ProxyFailure::NoBasic);
        let refused = Err(ProxyFailure::Refused);
        let bad = Err(ProxyFailure::BadAnswer);
        for (answer, want) in [
            ("HTTP/1.1 200 Connection established\r\n\r\n", Ok(())),
            ("HTTP/1.0 200\r\nVia: x\r\n\r\n", Ok(())),
            ("HTTP/1.1 299 OK\n\n", Ok(())),
            // 407: no method named, Basic among them in any form, only others.
            ("HTTP/1.1 407 x\r\n\r\nbody", asks),
            ("HTTP/1.1 407 x\r\nProxy-Authenticate: \r\n\r\n", asks),
            ("HTTP/1.1 407 x\r\nproxy-authenticate:bAsIc\r\n\r\n", asks),
            (
                "HTTP/1.1 407 x\r\nProxy-Authenticate: NTLM\r\nPROXY-AUTHENTICATE: Basic realm=\"x\"\r\n\r\n",
                asks,
            ),
            (
                "HTTP/1.1 407 x\r\nProxy-Authenticate: Digest realm=\"a \\\", b\", qop=auth, Basic realm=x\r\n\r\n",
                asks,
            ),
            (
                "HTTP/1.1 407 x\r\nProxy-Authenticate: Negotiate, NTLM\r\n\r\n",
                no_basic,
            ),
            (
                "HTTP/1.1 407 x\r\nProxy-Authenticate: Digest realm=\"a, Basic b\", basic = 1\r\n\r\n",
                no_basic,
            ),
            // Of another header it says nothing.
            (
                "HTTP/1.1 407 x\r\nWWW-Authenticate: Basic\r\nProxy-Authenticate: NTLM TlRM==\r\n\r\n",
                no_basic,
            ),
            ("HTTP/1.1 403 Forbidden\r\n\r\n", refused),
            ("HTTP/1.1 502 Bad Gateway\r\n\r\nbody", refused),
            ("HTTP/1.1 302 x\r\nLocation: http://a/\r\n\r\n", refused),
            ("HTTP/1.1 200 OK\r\n\r\nhello", bad),
            ("HTTP/1.1 200 OK\r\nVia: x\r\n", bad),
            ("HTTP/1.1 2000\r\n\r\n", bad),
            ("HTTP/1.1  200\r\n\r\n", bad),
            ("HTTP/2 200\r\n\r\n", bad),
            ("220 mail.test\r\n", bad),
            ("", bad),
        ] {
            assert_eq!(answered(answer.as_bytes(), 1024).await, want, "{answer:?}");
            // Byte by byte, only the bytes after a finished head are not seen.
            if !answer.ends_with("hello") {
                assert_eq!(answered(answer.as_bytes(), 1).await, want, "{answer:?}");
            }
        }
    }

    /// Of a head without an end 8 KiB are read, and no more than fills the pipe is taken.
    #[tokio::test]
    async fn an_endless_head_is_read_up_to_its_limit() {
        const PIPE: usize = 1024;
        let (ours, mut theirs) = duplex(PIPE);
        let says = async move {
            let mut taken = 0;
            let long = vec![b'x'; 5 << 20];
            let mut head = &b"HTTP/1.1 200 OK\r\nX: "[..];
            taken += head.len();
            theirs.write_all_buf(&mut head).await.unwrap();
            while let Ok(n) = theirs.write(&long[taken..]).await {
                taken += n;
            }
            taken
        };
        let proxy = proxy(ProxyScheme::Http);
        let (result, taken) = tokio::join!(opened(&proxy, ready(Ok(ours))), says);
        assert_eq!(result, Err(ProxyFailure::BadAnswer));
        assert!((LIMIT..=LIMIT + PIPE).contains(&taken), "{taken}");
    }

    /// The exact limit of a head: 8 KiB pass, one byte more does not.
    #[tokio::test]
    async fn the_longest_head() {
        for (len, want) in [(LIMIT, Ok(())), (LIMIT + 1, Err(ProxyFailure::BadAnswer))] {
            let mut head = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
            head.resize(len - 4, b'x');
            head.extend_from_slice(b"\r\n\r\n");
            assert_eq!(answered(&head, 1024).await, want, "{len}");
        }
    }

    struct Never;

    impl ProxySource for Never {
        fn route(&self, _: &Url) -> BoxFuture<'_, Result<Route, ProxyFailure>> {
            Box::pin(pending())
        }
    }

    /// Each step ends at the one limit, with the name of the step.
    #[tokio::test(start_paused = true)]
    async fn silence_ends_at_the_limit() {
        let t0 = Instant::now();
        let route = route(&Never, &url(), t0 + PROXY_WITHIN).await;
        assert_eq!(route.unwrap_err(), ProxyFailure::Timeout);
        assert_eq!(t0.elapsed().as_secs(), 15);
        for scheme in [ProxyScheme::Http, ProxyScheme::Socks5] {
            let proxy = proxy(scheme);
            let t0 = Instant::now();
            let result = opened(&proxy, pending::<io::Result<DuplexStream>>()).await;
            assert_eq!(result, Err(ProxyFailure::Unreachable));
            assert_eq!(t0.elapsed().as_secs(), 15);

            // Connected after 10 seconds, then silent: 5 are left.
            let (ours, _theirs) = duplex(1024);
            let t0 = Instant::now();
            let late = async {
                tokio::time::sleep(Duration::from_secs(10)).await;
                Ok(ours)
            };
            assert_eq!(opened(&proxy, late).await, Err(ProxyFailure::NoAnswer));
            assert_eq!(t0.elapsed().as_secs(), 15);

            // Over SOCKS5 a sign-in is not sent before the proxy has spoken.
            for sign_in in [SignIn::None, word("p")] {
                let failure = ProxyFailure::NoAnswer;
                let unsent = sign_in != SignIn::None && scheme == ProxyScheme::Socks5;
                let proxy = Proxy {
                    sign_in,
                    ..proxy.clone()
                };
                let (ours, _theirs) = duplex(1024);
                let t0 = Instant::now();
                let asked = ask_over(&proxy, &url(), None, ready(Ok(ours))).await;
                assert_eq!(asked, Err(Ended { failure, unsent }));
                assert_eq!(t0.elapsed().as_secs(), 15);
                let (ours, _theirs) = duplex(1024);
                let deadline = Instant::now() + PROXY_WITHIN;
                let opened = open(&proxy, &url(), None, None, deadline, ready(Ok(ours))).await;
                let opened = opened.map(drop);
                assert_eq!(opened, Err(Ended { failure, unsent }));
            }
        }
    }

    /// What is sent leaves a stream that keeps bytes back until it is flushed, as TLS does.
    #[tokio::test]
    async fn a_request_does_not_stay_in_a_buffer() {
        let (ours, mut theirs) = duplex(1024);
        let says = async move {
            let _ = theirs.read_u8().await;
            let _ = theirs.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
            let _ = theirs.read_to_end(&mut Vec::new()).await;
        };
        let ours = tokio::io::BufStream::new(ours);
        let proxy = proxy(ProxyScheme::Http);
        let (opened, ()) = tokio::join!(opened(&proxy, ready(Ok(ours))), says);
        assert_eq!(opened, Ok(()));
    }

    /// The same over a real socket: the system accepts the connection, nobody answers.
    #[tokio::test]
    async fn a_silent_socket_ends_at_the_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        for scheme in [
            ProxyScheme::Http,
            ProxyScheme::Socks5,
            // Silent in the TLS handshake.
            ProxyScheme::Https,
        ] {
            let proxy = Proxy {
                scheme,
                host: "127.0.0.1".into(),
                port: listener.local_addr().unwrap().port(),
                sign_in: SignIn::None,
            };
            let provider = tokio_rustls::rustls::crypto::aws_lc_rs::default_provider();
            let tls = ClientConfig::builder_with_provider(Arc::new(provider))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(tokio_rustls::rustls::RootCertStore::empty())
                .with_no_client_auth();
            let connector = Connector::Rustls(Arc::new(tls));
            let deadline = Instant::now() + Duration::from_secs(2);
            let dial = dial(&proxy);
            let url = url();
            let opened = open(&proxy, &url, None, Some(&connector), deadline, dial);
            let result = timeout_at(Instant::now() + Duration::from_secs(10), opened);
            let result = result.await.expect("ends at its limit").map(drop);
            assert_eq!(result, Err(ProxyFailure::NoAnswer.into()), "{scheme:?}");
        }
    }

    /// The first address of the proxy swallows packets, the second one answers.
    #[tokio::test(start_paused = true)]
    async fn a_dead_first_address_of_the_proxy_costs_little() {
        let live: SocketAddr = "192.0.2.2:3128".parse().unwrap();
        let addrs = vec!["192.0.2.1:3128".parse().unwrap(), live];
        let connect = connect_any(addrs, |addr| async move {
            if addr != live {
                return pending().await;
            }
            let (ours, mut theirs) = duplex(1024);
            tokio::spawn(async move {
                let _ = theirs.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await;
                let _ = theirs.read(&mut [0; 1024]).await;
            });
            Ok(ours)
        });
        let t0 = Instant::now();
        assert_eq!(opened(&proxy(ProxyScheme::Http), connect).await, Ok(()));
        assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    }

    fn word(password: &str) -> SignIn {
        SignIn::Basic {
            user: "u".into(),
            password: password.into(),
        }
    }

    /// SOCKS5 as bytes: what is sent for `url`, when the proxy says `answer`.
    async fn socks(
        url: &str,
        sign_in: SignIn,
        answer: &[u8],
    ) -> (Result<(), ProxyFailure>, Vec<u8>) {
        let has_one = matches!(sign_in, SignIn::Basic { .. });
        let (ours, mut theirs) = duplex(1024);
        let proxy = Proxy {
            sign_in,
            ..proxy(ProxyScheme::Socks5)
        };
        let url = Url::parse(url).unwrap();
        let deadline = Instant::now() + PROXY_WITHIN;
        let says = async move {
            theirs.write_all(answer).await.unwrap();
            theirs.shutdown().await.unwrap();
            let mut sent = Vec::new();
            let _ = theirs.read_to_end(&mut sent).await;
            sent
        };
        let opens = async {
            open(&proxy, &url, None, None, deadline, ready(Ok(ours)))
                .await
                .map(drop)
        };
        let (opened, sent) = tokio::join!(opens, says);
        let opened = opened.map_err(|Ended { failure, unsent }| {
            let bad = failure == ProxyFailure::BadAnswer;
            assert_eq!(unsent, bad && has_one && sent.len() <= 3, "{answer:?}");
            failure
        });
        (opened, sent)
    }

    #[tokio::test]
    async fn socks5_byte_by_byte() {
        let done = b"\x05\x00\x05\x00\x00\x01\x7f\x00\x00\x01\x00\x50";
        for (url, want) in [
            (
                "ws://a.test/",
                &b"\x05\x01\x00\x05\x01\x00\x03\x06a.test\x00\x50"[..],
            ),
            (
                "wss://192.0.2.1/",
                b"\x05\x01\x00\x05\x01\x00\x01\xc0\x00\x02\x01\x01\xbb",
            ),
            (
                "ws://[2001:db8::1]:81/",
                b"\x05\x01\x00\x05\x01\x00\x04\x20\x01\x0d\xb8\0\0\0\0\0\0\0\0\0\0\0\x01\x00\x51",
            ),
        ] {
            assert_eq!(
                socks(url, SignIn::None, done).await,
                (Ok(()), want.to_vec())
            );
        }
        let long = "x".repeat(256);
        let refused = Err(ProxyFailure::SignIn { refused: true });
        let bad = Err(ProxyFailure::BadAnswer);
        let first = b"\x05\x01\x02".to_vec();
        for (sign_in, answer, want) in [
            (word("p"), &b"\x05\xff"[..], (refused, first.clone())),
            (
                word("p"),
                b"\x05\x02\x01\x01",
                (refused, b"\x05\x01\x02\x01\x01u\x01p".to_vec()),
            ),
            (
                word("p"),
                b"\x05\x02\x05\x00",
                (bad, b"\x05\x01\x02\x01\x01u\x01p".to_vec()),
            ),
            // Not the method that was offered, and nothing at all.
            (word("p"), b"\x05\x00", (bad, first.clone())),
            (word("p"), b"", (bad, first)),
            // Longer than its length can say: nothing is sent.
            (word(&long), b"", (refused, vec![])),
            (
                SignIn::Withheld,
                b"\x05\xff",
                (refused, b"\x05\x01\x00".to_vec()),
            ),
            (SignIn::None, b"\x04\x5a", (bad, b"\x05\x01\x00".to_vec())),
        ] {
            assert_eq!(socks("ws://a.test/", sign_in, answer).await, want);
        }
        for (reply, want) in [
            (&b"\x05\x00\x00\x03\x03p.x\x00\x50"[..], Ok(())),
            (
                b"\x05\x00\x00\x04\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x01\x00\x50",
                Ok(()),
            ),
            // Refused, also by a proxy that ends its answer there.
            (b"\x05\x05\x00\x01\0\0\0\0\0\0", Err(ProxyFailure::Refused)),
            (b"\x05\x02", Err(ProxyFailure::Refused)),
            (b"\x05\x00\x00\x01\x7f\x00", bad),
            (b"\x05\x00\x00\x02", bad),
            (b"HTTP/1.1 400", bad),
        ] {
            let answer = [&b"\x05\x00"[..], reply].concat();
            let (got, _) = socks("ws://a.test/", SignIn::None, &answer).await;
            assert_eq!(got, want, "{reply:?}");
        }
        let far = format!("ws://{}/", ["a".repeat(60).as_str(); 5].join("."));
        let (got, _) = socks(&far, SignIn::None, done).await;
        assert_eq!(got, Err(ProxyFailure::Refused));
    }

    #[test]
    fn a_proxy_is_written_without_its_sign_in() {
        for (host, want) in [
            ("proxy.test", "socks5://proxy.test:3128"),
            ("::1", "socks5://[::1]:3128"),
            ("[::1]", "socks5://[::1]:3128"),
        ] {
            let proxy = Proxy {
                host: host.into(),
                sign_in: SignIn::Basic {
                    user: "someone".into(),
                    password: "something".into(),
                },
                ..proxy(ProxyScheme::Socks5)
            };
            assert_eq!(proxy.to_string(), want);
            assert_eq!(format!("{proxy:?}"), want);
            assert_eq!(format!("{:?}", proxy.sign_in), "Basic(..)");
        }
    }
}
