//! Shared rustls configuration: platform verifier plus user-approved pinned certificates.
//!
//! One [`TlsContext`] per server is shared by the REST client and the DDP WebSocket.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use meteor_ddp::{Connector, ProxyFailure, ProxyScheme, ProxySource, Route};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use url::Url;

use crate::error::{Error, Result};
use crate::proxy::{self, Installed, Rules};
use crate::server_url::ServerUrl;

/// SHA-256 of a certificate's DER encoding.
pub type Fingerprint = [u8; 32];

pub fn fingerprint(der: &[u8]) -> Fingerprint {
    Sha256::digest(der).into()
}

/// `AB:CD:…` (uppercase, colon separated).
pub fn fingerprint_hex(fp: &Fingerprint) -> String {
    fp.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Parses a fingerprint written as hex, with or without `:`/space separators.
pub fn parse_fingerprint(s: &str) -> Result<Fingerprint> {
    let clean: String = s
        .chars()
        .filter(|c| !matches!(c, ':' | ' ' | '-'))
        .collect();
    let bytes =
        hex::decode(&clean).map_err(|e| Error::Tls(format!("bad fingerprint: {e}").into()))?;
    bytes
        .try_into()
        .map_err(|_| Error::Tls("fingerprint must be 32 bytes".into()))
}

/// A certificate presented by a server.
#[derive(Clone, PartialEq, Eq)]
pub struct CertificateInfo {
    pub der: Vec<u8>,
    pub sha256: Fingerprint,
}

impl CertificateInfo {
    pub fn from_der(der: &[u8]) -> Self {
        Self {
            der: der.to_vec(),
            sha256: fingerprint(der),
        }
    }

    pub fn fingerprint_hex(&self) -> String {
        fingerprint_hex(&self.sha256)
    }
}

impl fmt::Debug for CertificateInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CertificateInfo(sha256={})", self.fingerprint_hex())
    }
}

/// Normalises a host for pin / rejected-chain lookup: lowercase, no trailing dot,
/// no brackets around IPv6 literals.
pub fn normalize_tls_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// TLS trust settings.
///
/// Pins are bound to a host name: a pinned leaf is accepted only when the
/// connection's server name (SNI host or IP) equals that host. For a self-signed
/// certificate the user approved, the exact leaf is accepted for that host
/// regardless of its SAN/validity (common "trust this certificate" UX); the port is
/// not part of the pin.
#[derive(Debug, Clone, Default)]
pub struct TlsConfig {
    pinned: Vec<(String, Fingerprint)>,
    proxy: Option<Rules>,
}

impl TlsConfig {
    pub fn new() -> Self {
        Self::default()
    }

    /// Trust the leaf certificate with fingerprint `fp` for `host` even if the
    /// platform verifier rejects it.
    pub fn trust(mut self, host: &str, fp: Fingerprint) -> Self {
        let entry = (normalize_tls_host(host), fp);
        if !self.pinned.contains(&entry) {
            self.pinned.push(entry);
        }
        self
    }

    /// Connections go these ways, whatever the rules of the process are
    /// ([`proxy::current`]).
    pub fn proxy(mut self, rules: Rules) -> Self {
        self.proxy = Some(rules);
        self
    }

    pub fn pinned(&self) -> &[(String, Fingerprint)] {
        &self.pinned
    }

    /// Builds the shared client config (explicit aws-lc-rs provider, never the
    /// process default).
    pub fn build(&self) -> Result<TlsContext> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let rejected: RejectedChains = Arc::default();
        let verifier = PinningVerifier {
            inner: Arc::new(
                rustls_platform_verifier::Verifier::new(provider.clone())
                    .map_err(|e| Error::Tls(e.to_string().into()))?,
            ),
            pinned: self.pinned.clone(),
            proxies: Vec::new(),
            rejected: Some(rejected.clone()),
        };
        let foreign = Arc::new(PinningVerifier {
            rejected: None,
            ..verifier.clone()
        });
        Ok(TlsContext {
            config: Arc::new(client_config_with(provider.clone(), Arc::new(verifier))?),
            foreign: Arc::new(client_config_with(provider, foreign.clone())?),
            verifier: foreign,
            rejected,
            fixed: self
                .proxy
                .clone()
                .map(|rules| Arc::new(Installed { rules, revision: 0 })),
        })
    }
}

fn client_config_with(
    provider: Arc<CryptoProvider>,
    verifier: Arc<dyn ServerCertVerifier>,
) -> Result<ClientConfig> {
    Ok(ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Tls(e.to_string().into()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth())
}

/// Most hosts whose rejected chain is kept; the oldest goes first.
const MAX_REJECTED_HOSTS: usize = 8;
/// Most certificates kept of one chain, the leaf first.
const MAX_CHAIN: usize = 8;

/// Rejected chains by normalised server name, the newest last.
type RejectedChains = Arc<Mutex<VecDeque<(String, Vec<CertificateInfo>)>>>;

/// Keeps the chain rejected last for `host`, of [`MAX_REJECTED_HOSTS`].
fn record_rejected(
    chains: &mut VecDeque<(String, Vec<CertificateInfo>)>,
    host: String,
    chain: Vec<CertificateInfo>,
) {
    chains.retain(|(h, _)| *h != host);
    while chains.len() >= MAX_REJECTED_HOSTS {
        chains.pop_front();
    }
    chains.push_back((host, chain));
}

/// Built TLS configuration plus the certificate chains the verifier rejected, and the way its
/// connections go: a [`ProxySource`] for the live one.
#[derive(Clone)]
pub struct TlsContext {
    config: Arc<ClientConfig>,
    /// The same trust, for hosts that messages name: records no chain.
    foreign: Arc<ClientConfig>,
    /// The verifier of `foreign`.
    verifier: Arc<PinningVerifier>,
    rejected: RejectedChains,
    /// [`TlsConfig::proxy`].
    fixed: Option<Arc<Installed>>,
}

impl fmt::Debug for TlsContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsContext").finish_non_exhaustive()
    }
}

impl TlsContext {
    /// Config without ALPN, for the WebSocket (DDP) connection.
    pub fn client_config(&self) -> Arc<ClientConfig> {
        self.config.clone()
    }

    /// Copy with ALPN `h2`/`http/1.1` for HTTP clients.
    pub fn http_client_config(&self) -> ClientConfig {
        with_http_alpn(&self.config)
    }

    /// The rules that a new client or connection is made over.
    pub fn ways(&self) -> Arc<Installed> {
        self.fixed.clone().unwrap_or_else(proxy::current)
    }

    /// Names the way that a new connection to `url` would go ([`proxy::Entry::id`]).
    pub fn way_of(&self, url: &Url) -> u64 {
        self.ways().rules.entry(url).id()
    }

    /// An HTTP client over `rules` with this TLS config, the Rustket
    /// user agent, a connect timeout, HTTP/2 keep-alive pings, no `Referer` and **no
    /// redirects** (`with` chooses a redirect policy; the REST client only follows
    /// same-origin redirects).
    pub fn client(
        &self,
        rules: &Rules,
        with: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Result<proxy::Client> {
        let mut config = self.http_client_config();
        let proxies: Vec<_> = rules.vias().filter_map(|via| tls_host(via)).collect();
        if !proxies.is_empty() {
            let verifier = PinningVerifier {
                proxies,
                rejected: Some(Arc::clone(&self.rejected)),
                ..PinningVerifier::clone(&self.verifier)
            };
            config
                .dangerous()
                .set_certificate_verifier(Arc::new(verifier));
        }
        proxy::Client::build(with(reqwest_builder(config)), rules, self.for_proxies())
    }

    /// For the question to an `https://` proxy: its chain is not kept, as the server may have the
    /// same name.
    fn for_proxies(&self) -> Arc<ClientConfig> {
        Arc::clone(&self.foreign)
    }

    /// [`Self::client`] for downloads from hosts that message content
    /// names: the same trust, but a rejected chain is not kept for
    /// [`Self::take_rejected_chain`] (nobody is asked to trust such a host).
    pub(crate) fn foreign_client(
        &self,
        rules: &Rules,
        with: impl FnOnce(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Result<proxy::Client> {
        let builder = with(reqwest_builder(with_http_alpn(&self.foreign)));
        proxy::Client::build(builder, rules, self.for_proxies())
    }

    /// The chain most recently rejected for `host` (leaf first, at most
    /// [`MAX_CHAIN`] certificates; kept for the last [`MAX_REJECTED_HOSTS`]
    /// hosts; no request keeps one for the name of an `https://` proxy, where only
    /// [`probe_certificate`] tells the two apart). Call after an
    /// [`Error::Certificate`] (its `host` field) to show the user a fingerprint;
    /// pin it with [`TlsConfig::trust`] for the same host.
    pub fn take_rejected_chain(&self, host: &str) -> Option<Vec<CertificateInfo>> {
        let host = normalize_tls_host(host);
        let mut chains = self.rejected.lock().ok()?;
        let at = chains.iter().position(|(h, _)| *h == host)?;
        chains.remove(at).map(|(_, chain)| chain)
    }
}

impl ProxySource for TlsContext {
    fn route(&self, url: &Url) -> BoxFuture<'_, std::result::Result<Route, ProxyFailure>> {
        let (ways, url) = (self.ways(), url.clone());
        async move {
            let connector = Connector::Rustls(self.for_proxies());
            ways.rules.route(&url, Some(&connector)).await
        }
        .boxed()
    }
}

/// A copy of `config` with ALPN `h2`/`http/1.1`.
fn with_http_alpn(config: &ClientConfig) -> ClientConfig {
    let mut c = config.clone();
    c.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    c
}

fn reqwest_builder(config: ClientConfig) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .tls_backend_preconfigured(config)
        .user_agent(crate::USER_AGENT)
        .connect_timeout(Duration::from_secs(20))
        .referer(false)
        .redirect(reqwest::redirect::Policy::none())
        // Pings go out only while a request is open: an answer that never
        // comes over a dead connection fails after 20 s.
        .http2_keep_alive_interval(Duration::from_secs(10))
        .http2_keep_alive_timeout(Duration::from_secs(10))
        .tcp_keepalive(Duration::from_secs(60))
}

/// The name that `via` has to prove by a certificate: that of an `https://` proxy.
fn tls_host(via: &proxy::Via) -> Option<String> {
    let proxy = via.proxy();
    (proxy.scheme == ProxyScheme::Https).then(|| normalize_tls_host(&proxy.host))
}

fn server_name_str(name: &ServerName<'_>) -> String {
    normalize_tls_host(&name.to_str())
}

#[derive(Debug, Clone)]
struct PinningVerifier {
    inner: Arc<rustls_platform_verifier::Verifier>,
    pinned: Vec<(String, Fingerprint)>,
    /// Names whose rejected chain may be a proxy's: not kept.
    proxies: Vec<String>,
    /// Where rejected chains are kept, if they are.
    rejected: Option<RejectedChains>,
}

/// The first [`MAX_CHAIN`] certificates presented, the leaf first.
fn chain_info(
    end_entity: &CertificateDer<'_>,
    intermediates: &[CertificateDer<'_>],
) -> Vec<CertificateInfo> {
    std::iter::once(end_entity)
        .chain(intermediates)
        .take(MAX_CHAIN)
        .map(|c| CertificateInfo::from_der(c.as_ref()))
        .collect()
}

impl ServerCertVerifier for PinningVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let host = server_name_str(server_name);
        let fp = fingerprint(end_entity.as_ref());
        if self.pinned.iter().any(|(h, p)| *h == host && *p == fp) {
            return Ok(ServerCertVerified::assertion());
        }
        let result = self.inner.verify_server_cert(
            end_entity,
            intermediates,
            server_name,
            ocsp_response,
            now,
        );
        if result.is_err()
            && let Some(rejected) = &self.rejected
            && !self.proxies.contains(&host)
        {
            let chain = chain_info(end_entity, intermediates);
            if let Ok(mut chains) = rejected.lock() {
                record_rejected(&mut chains, host, chain);
            }
        }
        result
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

type ProbeSlot = Arc<Mutex<Option<Vec<CertificateInfo>>>>;

/// Records the chain presented for `host` and aborts the handshake. What another name presents,
/// an `https://` proxy on the way, is for `others`; so is the first chain when the proxy has the
/// server's own name.
#[derive(Debug)]
struct RecordingVerifier {
    host: String,
    /// The proxy has the name `host` too, and has not shown its chain yet.
    proxy_first: AtomicBool,
    others: Arc<PinningVerifier>,
    provider: Arc<CryptoProvider>,
    slot: ProbeSlot,
}

impl ServerCertVerifier for RecordingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        if server_name_str(server_name) != self.host
            || self.proxy_first.swap(false, Ordering::Relaxed)
        {
            return self.others.verify_server_cert(
                end_entity,
                intermediates,
                server_name,
                ocsp_response,
                now,
            );
        }
        if let Ok(mut slot) = self.slot.lock() {
            *slot = Some(chain_info(end_entity, intermediates));
        }
        Err(rustls::Error::General("certificate probe".into()))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Connects to `server`, the way `tls` goes, and returns the certificate chain it presents (leaf
/// first), without trusting it. No HTTP request is sent. Returns an empty list for `http://`.
pub async fn probe_certificate(
    server: &ServerUrl,
    tls: &TlsContext,
) -> Result<Vec<CertificateInfo>> {
    if !server.is_https() {
        return Ok(Vec::new());
    }
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let slot: ProbeSlot = Arc::new(Mutex::new(None));
    let ways = tls.ways();
    let host = normalize_tls_host(server.url().host_str().unwrap_or_default());
    let of_proxy = match ways.rules.entry(server.url()) {
        proxy::Entry::Via(via) => tls_host(via),
        proxy::Entry::Direct | proxy::Entry::Unusable => None,
    };
    let verifier = Arc::new(RecordingVerifier {
        proxy_first: AtomicBool::new(of_proxy.as_ref() == Some(&host)),
        host,
        others: Arc::clone(&tls.verifier),
        provider: provider.clone(),
        slot: slot.clone(),
    });
    let mut config = client_config_with(provider, verifier)?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let client = proxy::Client::build(reqwest_builder(config), &ways.rules, tls.for_proxies())?;
    let head = client.request(reqwest::Method::HEAD, server.as_str());
    let result = head.send().await;
    let chain = slot.lock().ok().and_then(|mut g| g.take());
    match (chain, result) {
        (Some(chain), _) => Ok(chain),
        (None, Err(e)) => Err(e),
        (None, Ok(_)) => Err(Error::Tls("server presented no certificate".into())),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints() {
        let fp = fingerprint(b"hello");
        let hex = fingerprint_hex(&fp);
        assert!(hex.starts_with("2C:F2:4D:BA"));
        assert_eq!(parse_fingerprint(&hex).unwrap(), fp);
        assert_eq!(
            parse_fingerprint(&hex.replace(':', "").to_lowercase()).unwrap(),
            fp
        );
        assert!(parse_fingerprint("abcd").is_err());
    }

    #[test]
    fn builds_configs() {
        let cfg = TlsConfig::new()
            .trust("Example.COM.", [7; 32])
            .trust("example.com", [7; 32]);
        assert_eq!(cfg.pinned(), &[("example.com".to_owned(), [7; 32])]);
        let ctx = cfg.build().unwrap();
        assert!(ctx.client_config().alpn_protocols.is_empty());
        assert_eq!(ctx.http_client_config().alpn_protocols.len(), 2);
        assert!(ctx.client(&Rules::direct(), |b| b).is_ok());
        assert!(ctx.take_rejected_chain("example.com").is_none());
    }

    /// The store keeps the last chains of the last hosts, and no more of a
    /// chain than its first certificates.
    #[test]
    fn rejected_chains_are_bounded() {
        let ctx = TlsConfig::new().build().unwrap();
        let chain = |n: u8| vec![CertificateInfo::from_der(&[n])];
        {
            let mut chains = ctx.rejected.lock().unwrap();
            for n in 0..20u8 {
                record_rejected(&mut chains, format!("h{n}"), chain(n));
            }
            // A host rejected again is the newest, with its new chain.
            record_rejected(&mut chains, "h12".into(), chain(99));
            record_rejected(&mut chains, "h20".into(), chain(20));
            assert_eq!(chains.len(), MAX_REJECTED_HOSTS);
        }
        assert!(ctx.take_rejected_chain("h13").is_none());
        assert_eq!(ctx.take_rejected_chain("H12."), Some(chain(99)));
        assert_eq!(ctx.take_rejected_chain("h20"), Some(chain(20)));

        let certs: Vec<_> = (0..100u8).map(|n| CertificateDer::from(vec![n])).collect();
        let info = chain_info(&certs[0], &certs[1..]);
        assert_eq!(info.len(), MAX_CHAIN);
        assert_eq!(info[0].der, [0], "the leaf first");
    }
}
