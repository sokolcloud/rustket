//! Destination filter for anonymous downloads: of URLs taken from message content,
//! and of files whose route on the server redirects to its storage.
//!
//! Such a URL (or a redirect from it) may name loopback, LAN, link-local or cloud
//! metadata addresses that only the user's machine can reach. A destination is
//! allowed when it is no more local than the workspace itself: a public workspace
//! reaches public addresses only, a workspace on a private network also reaches
//! private ones, a workspace on loopback reaches everything. [`Rule`] says which of
//! several addresses of the workspace counts.

use std::collections::HashMap;
use std::future::Future;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use socket2::{Domain, Socket, Type};
use tokio::sync::watch;
use tokio::time::Instant;
use url::{Host, Url};

use crate::error::{Error, Result};
use crate::proxy::{Entry, Rules};
use crate::server_url::ServerUrl;

/// Time limit of the DNS lookup that classifies the workspace host.
const WORKSPACE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a download that a proxy may carry waits for the addresses its
/// host name has here.
const NAME_LOOKUP_TIMEOUT: Duration = Duration::from_secs(2);

/// How long the answer or the failure of a lookup serves later requests.
const ANSWER_KEPT: Duration = Duration::from_secs(30);

/// The most answers kept at a time, and addresses of one.
const ANSWERS_MAX: usize = 256;
const ADDRESSES_MAX: usize = 64;

/// How long a destination that only a workspace on a private network allows
/// waits for the workspace's first answer since the last renewal.
const PEER_TIMEOUT: Duration = Duration::from_secs(20);

/// How local an address is, least local first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reach {
    Public,
    /// Private networks: RFC 1918, CGNAT, unique-local and site-local IPv6.
    Private,
    /// Loopback, link-local, unspecified, multicast, reserved, cloud metadata.
    Local,
}

fn classify_v4(ip: Ipv4Addr) -> Reach {
    let [a, b, c, d] = ip.octets();
    // Metadata services outside the link-local range (Alibaba, Oracle, Azure).
    if matches!(
        [a, b, c, d],
        [100, 100, 100, 200] | [192, 0, 0, 192] | [168, 63, 129, 16]
    ) {
        return Reach::Local;
    }
    match (a, b) {
        (0 | 127 | 224..=255, _) | (169, 254) => Reach::Local,
        (10, _) | (172, 16..=31) | (192, 168) | (100, 64..=127) | (198, 18..=19) => Reach::Private,
        // 192.0.0.0/24, IETF protocol assignments.
        (192, 0) if c == 0 => Reach::Private,
        _ => Reach::Public,
    }
}

fn embedded_v4(hi: u16, lo: u16) -> Ipv4Addr {
    let [a, b] = hi.to_be_bytes();
    let [c, d] = lo.to_be_bytes();
    Ipv4Addr::new(a, b, c, d)
}

fn classify_v6(ip: Ipv6Addr) -> Reach {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return classify_v4(v4);
    }
    let s = ip.segments();
    // `::/96`: unspecified, loopback and the deprecated IPv4-compatible range.
    if s[..6].iter().all(|&x| x == 0) {
        return Reach::Local;
    }
    // Metadata services over IPv6: AWS's range and Google's address.
    if s[..2] == [0xfd00, 0x0ec2] || s == [0xfd20, 0x00ce, 0, 0, 0, 0, 0, 0x0254] {
        return Reach::Local;
    }
    // IPv4-translated (`::ffff:0:a.b.c.d`).
    if s[..6] == [0, 0, 0, 0, 0xffff, 0] {
        return classify_v4(embedded_v4(s[6], s[7]));
    }
    // NAT64 (well-known and local-use prefixes) and 6to4 embed an IPv4 address.
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2..6].iter().all(|&x| x == 0) {
        return classify_v4(embedded_v4(s[6], s[7]));
    }
    if s[0] == 0x0064 && s[1] == 0xff9b && s[2] == 1 {
        return classify_v4(embedded_v4(s[6], s[7])).max(Reach::Private);
    }
    if s[0] == 0x2002 {
        return classify_v4(embedded_v4(s[1], s[2]));
    }
    let first = s[0];
    if first & 0xffc0 == 0xfe80 || first & 0xff00 == 0xff00 {
        // Link-local, multicast.
        Reach::Local
    } else if first & 0xffc0 == 0xfec0 || first & 0xfe00 == 0xfc00 {
        // Site-local, unique-local.
        Reach::Private
    } else {
        Reach::Public
    }
}

pub(crate) fn classify(ip: IpAddr) -> Reach {
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

/// Host name as used for comparisons: lowercase, no trailing dot.
pub(crate) fn normalize_host(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

pub(crate) fn is_localhost_name(host: &str) -> bool {
    let h = normalize_host(host);
    h == "localhost" || h.ends_with(".localhost")
}

type Found = io::Result<Vec<SocketAddr>>;

/// Whether this machine has a route to `peer`. A connected UDP socket tells it
/// and no packet is sent. Never binds, which the sandbox of the Mac App Store
/// build does not allow and `std` cannot leave out.
fn has_route(peer: SocketAddr) -> bool {
    Socket::new(Domain::for_address(peer), Type::DGRAM, None)
        .and_then(|s| s.connect(&peer.into()))
        .is_ok()
}

/// What the filter asks of the system; tests give their own.
#[derive(Clone)]
pub(crate) struct Net {
    lookup: Arc<dyn Fn(String) -> BoxFuture<'static, Found> + Send + Sync>,
    routed: Arc<dyn Fn(SocketAddr) -> bool + Send + Sync>,
    /// Clients find names through `lookup` instead of the system.
    #[cfg(test)]
    named: bool,
}

impl Net {
    pub(crate) fn system() -> Self {
        Self {
            lookup: Arc::new(|host| {
                Box::pin(async move { Ok(tokio::net::lookup_host((host, 0)).await?.collect()) })
            }),
            routed: Arc::new(has_route),
            #[cfg(test)]
            named: false,
        }
    }

    /// `builder` for this network (the system's needs nothing).
    pub(crate) fn applied(&self, builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        #[cfg(test)]
        let builder = if self.named {
            builder.dns_resolver(WorkspaceResolver(self.clone()))
        } else {
            builder
        };
        builder
    }
}

/// [`Found`] for more than one reader.
type Answer = Result<Arc<[SocketAddr]>, Arc<io::Error>>;

/// One lookup, for everybody who waits for its answer.
#[derive(Clone)]
struct Lookup {
    since: Instant,
    answer: Shared<BoxFuture<'static, Answer>>,
}

impl Lookup {
    fn start(net: &Net, host: String) -> Self {
        let found = (net.lookup)(host);
        Self {
            since: Instant::now(),
            answer: found
                .map(|r| r.map(bounded).map_err(Arc::new))
                .boxed()
                .shared(),
        }
    }

    fn is_fresh(&self) -> bool {
        self.since.elapsed() < ANSWER_KEPT
    }

    /// The addresses, waited for until `limit` after the lookup began; `None`
    /// also for a failure.
    async fn within(self, limit: Duration) -> Option<Arc<[SocketAddr]>> {
        tokio::time::timeout_at(self.since + limit, self.answer)
            .await
            .ok()?
            .ok()
    }
}

/// At most [`ADDRESSES_MAX`] of `addrs`: the most local ones, and the least
/// local one.
fn bounded(mut addrs: Vec<SocketAddr>) -> Arc<[SocketAddr]> {
    if addrs.len() > ADDRESSES_MAX {
        addrs.sort_by_key(|a| std::cmp::Reverse(classify(a.ip())));
        let least = addrs[addrs.len() - 1];
        addrs.truncate(ADDRESSES_MAX);
        addrs[ADDRESSES_MAX - 1] = least;
    }
    addrs.into()
}

/// Which address of the workspace counts for a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rule {
    /// An address of message content, or a redirect from one: the least local,
    /// and never one more local than the peer that last answered as the
    /// workspace.
    Content,
    /// A redirect that begins at the workspace's own file routes: the most
    /// local, as its storage may stand beside it, but nothing past private
    /// networks unless the workspace is on this machine by its URL or by the
    /// peer that last answered.
    Storage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Position {
    least: Reach,
    most: Reach,
}

/// Where the workspace is on the network of the moment. Made anew with the
/// clients that ask it.
pub(crate) struct Place {
    net: Net,
    https: bool,
    /// Workspace host as in its URL (`url::Url::host_str`), normalized.
    host: String,
    port: Option<u16>,
    /// By the URL alone: an address or `localhost`.
    literal: bool,
    /// By the URL alone: this machine.
    here: bool,
    position: OnceLock<Position>,
    lookup: Mutex<Option<Lookup>>,
    peer: watch::Sender<Peer>,
}

/// Who answers as the workspace.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Peer {
    /// Of the last answer; behind a proxy that is the proxy, which can only
    /// narrow what is allowed.
    reach: Option<Reach>,
    /// An answer may come: the client is signed in and this is its present
    /// place. Without that none counts and none is waited for.
    expected: bool,
}

impl Peer {
    fn awaited(&self) -> bool {
        self.expected && self.reach.is_none()
    }
}

impl Place {
    pub(crate) fn new(server: &ServerUrl, net: Net) -> Self {
        let url = server.url();
        let known = match url.host() {
            Some(Host::Ipv4(ip)) => Some(classify_v4(ip)),
            Some(Host::Ipv6(ip)) => Some(classify_v6(ip)),
            Some(Host::Domain(d)) if is_localhost_name(d) => Some(Reach::Local),
            Some(Host::Domain(_)) => None,
            None => Some(Reach::Public),
        };
        let position = OnceLock::new();
        if let Some(reach) = known {
            let _ = position.set(Position {
                least: reach,
                most: reach,
            });
        }
        Self {
            net,
            https: url.scheme() == "https",
            host: normalize_host(url.host_str().unwrap_or_default()),
            port: url.port_or_known_default(),
            literal: known.is_some(),
            here: match url.host() {
                Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
                Some(Host::Ipv6(ip)) => match ip.to_ipv4_mapped() {
                    Some(v4) => v4.is_loopback() || v4.is_unspecified(),
                    None => ip.is_loopback() || ip.is_unspecified(),
                },
                Some(Host::Domain(d)) => is_localhost_name(d),
                None => false,
            },
            position,
            lookup: Mutex::default(),
            peer: watch::Sender::default(),
        }
    }

    /// The workspace answered from `peer`.
    pub(crate) fn heard(&self, peer: Option<SocketAddr>) {
        if let Some(peer) = peer {
            let reach = Some(classify(peer.ip()));
            self.peer.send_if_modified(|p| {
                p.expected && std::mem::replace(&mut p.reach, reach) != reach
            });
        }
    }

    /// Whether an answer is still to come that may allow more.
    pub(crate) fn awaits(&self) -> bool {
        !self.literal && self.peer.borrow().awaited()
    }

    pub(crate) fn expects(&self) -> bool {
        self.peer.borrow().expected
    }

    /// Whether an answer is expected; `false` ends the waits for one.
    pub(crate) fn expect(&self, expected: bool) {
        self.peer
            .send_if_modified(|p| std::mem::replace(&mut p.expected, expected) != expected);
    }

    /// The workspace's position, looked up on first use. `None` while its name
    /// is not found.
    async fn position(&self) -> Option<Position> {
        if let Some(p) = self.position.get() {
            return Some(*p);
        }
        let lookup = {
            let mut kept = self.lookup.lock().unwrap_or_else(PoisonError::into_inner);
            match &*kept {
                Some(l) if l.is_fresh() => l.clone(),
                _ => kept
                    .insert(Lookup::start(&self.net, self.host.clone()))
                    .clone(),
            }
        };
        let addrs = lookup.within(WORKSPACE_LOOKUP_TIMEOUT).await?;
        let port = self.port.unwrap_or(443);
        // A resolver also gives addresses of a protocol this machine has no
        // network for.
        let mut routed: Vec<_> = addrs
            .iter()
            .filter(|a| (self.net.routed)(SocketAddr::new(a.ip(), port)))
            .map(|a| classify(a.ip()))
            .collect();
        if routed.is_empty() {
            routed = addrs.iter().map(|a| classify(a.ip())).collect();
        }
        let position = Position {
            least: routed.iter().copied().min()?,
            most: routed.iter().copied().max()?,
        };
        Some(*self.position.get_or_init(|| position))
    }

    /// The most local class of destination that may be contacted, as far as
    /// it is known.
    fn allowed(&self, rule: Rule) -> Reach {
        let Some(&Position { least, most }) = self.position.get() else {
            return Reach::Public;
        };
        match rule {
            Rule::Content if self.literal => least,
            Rule::Content => least.min(self.peer.borrow().reach.unwrap_or(Reach::Public)),
            Rule::Storage
                if least == Reach::Local
                    && (self.here || self.peer.borrow().reach == Some(Reach::Local)) =>
            {
                Reach::Local
            }
            Rule::Storage => most.min(Reach::Private),
        }
    }

    /// Whether `url` is on the workspace's own host and port, which the API
    /// calls reach anyway.
    pub(crate) fn is_workspace(&self, url: &Url) -> bool {
        !self.host.is_empty()
            && url.host_str().map(normalize_host).as_ref() == Some(&self.host)
            && url.port_or_known_default() == self.port
    }
}

/// Filter shared by the anonymous downloads of one [`Rule`] (URL checks) and the
/// DNS resolver of their HTTP client (resolved addresses). One lives as long as
/// its client.
pub(crate) struct DestinationGuard {
    place: Arc<Place>,
    rule: Rule,
    /// Those the client was built over.
    rules: Rules,
    /// The names of their proxies.
    proxies: Vec<String>,
    /// By the hash of the name.
    lookups: Mutex<HashMap<u64, Lookup>>,
    hasher: RandomState,
}

impl DestinationGuard {
    pub(crate) fn new(place: Arc<Place>, rule: Rule, rules: &Rules) -> Self {
        Self {
            place,
            rule,
            rules: rules.clone(),
            proxies: rules
                .vias()
                .map(|via| normalize_host(&via.proxy().host))
                .collect(),
            lookups: Mutex::default(),
            hasher: RandomState::new(),
        }
    }

    /// Validates one hop of an anonymous download and returns the URL to
    /// request. A name that a proxy will resolve is looked up here first and
    /// refused when one of its addresses is more local than allowed; one not
    /// found here in time passes, as only the proxy may know it. Every address
    /// the client connects to itself is checked when it is resolved
    /// ([`FilteringResolver`]), but for the names of the proxies: a direct
    /// request to one of them is judged here, and refused also when it is not
    /// found.
    pub(crate) async fn admit(&self, url: Url) -> Result<Url> {
        self.settle(&url).await;
        let allowed = self.place.allowed(self.rule);
        let url = self.check(url, allowed)?;
        let Some(Host::Domain(host)) = url.host() else {
            return Ok(url);
        };
        if self.place.is_workspace(&url) {
            return Ok(url);
        }
        let unknown_passes = match self.rules.entry(&url) {
            Entry::Via(_) => true,
            Entry::Direct if self.is_proxy(host) => false,
            // Filtered when it is resolved; refused when it is sent.
            Entry::Direct | Entry::Unusable => return Ok(url),
        };
        let found = self.lookup(host).within(NAME_LOOKUP_TIMEOUT).await;
        let passes = match found.filter(|addrs| !addrs.is_empty()) {
            Some(addrs) => addrs.iter().all(|a| classify(a.ip()) <= allowed),
            None => unknown_passes,
        };
        if passes {
            Ok(url)
        } else {
            Err(Error::Destination)
        }
    }

    /// Asks for the workspace's position. Where only the peer of its first
    /// answer is missing to allow `url`, waits for that.
    async fn settle(&self, url: &Url) {
        if self.waits(url).await {
            let mut peer = self.place.peer.subscribe();
            let _ = tokio::time::timeout(PEER_TIMEOUT, peer.wait_for(|p| !p.awaited())).await;
        }
    }

    /// Asks for the workspace's position. Whether only the peer of its first
    /// answer is missing to allow `url`.
    pub(crate) async fn waits(&self, url: &Url) -> bool {
        let place = &self.place;
        if place.is_workspace(url) {
            return false;
        }
        let Some(position) = place.position().await else {
            return false;
        };
        self.rule == Rule::Content && place.awaits() && self.gains(url, position.least).await
    }

    /// Whether some address of `url`'s host is not public but allowed to a
    /// workspace at `least`.
    async fn gains(&self, url: &Url, least: Reach) -> bool {
        let gains = |reach| reach > Reach::Public && reach <= least;
        match url.host() {
            _ if least == Reach::Public => false,
            Some(Host::Ipv4(ip)) => gains(classify_v4(ip)),
            Some(Host::Ipv6(ip)) => gains(classify_v6(ip)),
            Some(Host::Domain(d)) if is_localhost_name(d) => gains(Reach::Local),
            Some(Host::Domain(d)) => self
                .lookup(d)
                .within(NAME_LOOKUP_TIMEOUT)
                .await
                .is_some_and(|a| a.iter().any(|a| gains(classify(a.ip())))),
            None => false,
        }
    }

    /// `url` without userinfo (reqwest would send it as Basic credentials).
    /// Refuses schemes other than http(s), plain http when the workspace is
    /// https, and hosts that are literally more local than `allowed`.
    fn check(&self, mut url: Url, allowed: Reach) -> Result<Url> {
        match url.scheme() {
            "https" => {}
            "http" if !self.place.https => {}
            "http" => return Err(Error::Url("plain http from an https workspace".into())),
            other => return Err(Error::Url(format!("unsupported scheme: {other}"))),
        }
        let reach = match url.host() {
            Some(Host::Ipv4(ip)) => classify_v4(ip),
            Some(Host::Ipv6(ip)) => classify_v6(ip),
            Some(Host::Domain(d)) if is_localhost_name(d) => Reach::Local,
            Some(Host::Domain(d)) if !d.is_empty() => Reach::Public,
            _ => return Err(Error::Url("missing host".into())),
        };
        let host = url.host_str().unwrap_or_default().to_owned();
        if reach > allowed && !self.place.is_workspace(&url) {
            return Err(Error::Destination);
        }
        if !url.username().is_empty() || url.password().is_some() {
            let stripped = url.set_username("").is_ok() && url.set_password(None).is_ok();
            if !stripped {
                return Err(Error::Url(format!("{host}: credentials in the URL")));
            }
        }
        Ok(url)
    }

    /// The lookup of `host` that runs or ran lately, else a new one.
    fn lookup(&self, host: &str) -> Lookup {
        let key = self.hasher.hash_one(host.to_ascii_lowercase());
        let mut lookups = self.lookups();
        if let Some(l) = lookups.get(&key).filter(|l| l.is_fresh()) {
            return l.clone();
        }
        if lookups.len() >= ANSWERS_MAX {
            lookups.retain(|_, l| l.is_fresh());
            if lookups.len() >= ANSWERS_MAX {
                lookups.clear();
            }
        }
        let new = Lookup::start(&self.place.net, host.to_owned());
        lookups.insert(key, new.clone());
        new
    }

    fn lookups(&self) -> MutexGuard<'_, HashMap<u64, Lookup>> {
        self.lookups.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `host` is the name of a proxy.
    fn is_proxy(&self, host: &str) -> bool {
        self.proxies.contains(&normalize_host(host))
    }

    /// Addresses of `host` that may be connected to: those that are not more
    /// local than allowed, for a proxy all of them.
    async fn resolve(&self, host: String) -> io::Result<Vec<SocketAddr>> {
        let found = self
            .lookup(&host)
            .answer
            .await
            .map_err(|e| io::Error::new(e.kind(), e.to_string()))?;
        let allowed = if self.is_proxy(&host) {
            Reach::Local
        } else {
            self.place.allowed(self.rule)
        };
        let addrs: Vec<_> = found
            .iter()
            .filter(|a| classify(a.ip()) <= allowed)
            .copied()
            .collect();
        if !found.is_empty() && addrs.is_empty() {
            tracing::debug!("download destination resolves to a local address");
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "destination not allowed",
            ));
        }
        Ok(addrs)
    }
}

fn resolving(
    addrs: impl Future<Output = io::Result<Vec<SocketAddr>>> + Send + 'static,
) -> Pin<Box<dyn Future<Output = Result<Addrs, BoxError>> + Send>> {
    Box::pin(async move { Ok(Box::new(addrs.await?.into_iter()) as Addrs) })
}

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// DNS resolution that drops addresses refused by the guard, so the check
/// applies to the addresses actually connected to (no DNS rebinding window).
pub(crate) struct FilteringResolver(pub(crate) Arc<DestinationGuard>);

impl Resolve for FilteringResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let guard = Arc::clone(&self.0);
        let host = name.as_str().to_owned();
        resolving(async move { guard.resolve(host).await })
    }
}

/// Unfiltered resolution, for the client that is given only URLs of the
/// workspace itself ([`Place::is_workspace`]).
pub(crate) struct WorkspaceResolver(pub(crate) Net);

impl Resolve for WorkspaceResolver {
    fn resolve(&self, name: Name) -> Resolving {
        resolving((self.0.lookup)(name.as_str().to_owned()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;
    use crate::proxy::SignIn;
    use crate::rest::{Credentials, Download, Query, RestClient, RestConfig};

    type Ways = (Net, Rules);

    /// Invented names and their addresses, which names were asked for, how
    /// long an answer takes and which addresses have no route.
    #[derive(Clone, Default)]
    struct TestNames(Arc<Mutex<NamesState>>);

    #[derive(Default)]
    struct NamesState {
        known: HashMap<String, Vec<IpAddr>>,
        log: Vec<String>,
        takes: Duration,
        unrouted: Vec<IpAddr>,
    }

    impl TestNames {
        fn new(known: &[(&str, &[&str])]) -> Self {
            let names = Self::default();
            for (name, ips) in known {
                names.set(name, ips);
            }
            names
        }

        fn set(&self, name: &str, ips: &[&str]) {
            let ips = ips.iter().map(|ip| ip.parse().unwrap()).collect();
            self.0.lock().unwrap().known.insert(name.into(), ips);
        }

        fn takes(&self, time: Duration) {
            self.0.lock().unwrap().takes = time;
        }

        fn unrouted(&self, ips: &[&str]) {
            self.0.lock().unwrap().unrouted = ips.iter().map(|ip| ip.parse().unwrap()).collect();
        }

        fn asked(&self, name: &str) -> usize {
            let state = self.0.lock().unwrap();
            state.log.iter().filter(|n| *n == name).count()
        }

        /// These names, and the rules the clients go by.
        fn over(&self, rules: Rules) -> Ways {
            let (names, routes) = (self.clone(), self.clone());
            let net = Net {
                lookup: Arc::new(move |host| {
                    let mut state = names.0.lock().unwrap();
                    let found = state
                        .known
                        .get(&host)
                        .map(|ips| ips.iter().map(|ip| SocketAddr::new(*ip, 0)).collect());
                    state.log.push(host);
                    let none = || io::Error::new(io::ErrorKind::NotFound, "no such name");
                    let (found, takes) = (found.ok_or_else(none), state.takes);
                    Box::pin(async move {
                        if !takes.is_zero() {
                            tokio::time::sleep(takes).await;
                        }
                        found
                    })
                }),
                routed: Arc::new(move |a| {
                    assert_ne!(a.port(), 0);
                    !routes.0.lock().unwrap().unrouted.contains(&a.ip())
                }),
                named: true,
            };
            (net, rules)
        }

        fn direct(&self) -> Ways {
            self.over(Rules::direct())
        }

        /// The proxy, on this machine, for everything but `exceptions`.
        fn behind_but(&self, port: u16, exceptions: &str) -> Ways {
            self.set("proxy.test", &["127.0.0.1"]);
            let proxy = format!("http://proxy.test:{port}");
            self.over(Rules::manual(&proxy, exceptions, SignIn::None))
        }

        fn behind(&self, port: u16) -> Ways {
            self.behind_but(port, "")
        }
    }

    fn rest(server: &str, ways: Ways) -> RestClient {
        rest_with(server, ways, RestConfig::default())
    }

    fn rest_with(server: &str, (net, rules): Ways, config: RestConfig) -> RestClient {
        let tls = crate::tls::TlsConfig::new().proxy(rules).build().unwrap();
        let server = ServerUrl::parse(server).unwrap();
        let c = RestClient::with_net(server, &tls, config, net).unwrap();
        c.set_credentials(Some(Credentials::new("u", "t")));
        c
    }

    /// The workspace of `c` answered from `ip`.
    fn heard(c: &RestClient, ip: &str) {
        let peer = SocketAddr::new(ip.parse().unwrap(), 443);
        c.anonymous().place.heard(Some(peer));
    }

    fn guard_of(c: &RestClient, rule: Rule) -> Arc<DestinationGuard> {
        let to = c.anonymous();
        match rule {
            Rule::Content => to.content.guard,
            Rule::Storage => to.storage.guard,
        }
    }

    async fn allowed(c: &RestClient, rule: Rule) -> Reach {
        let place = c.anonymous().place;
        place.position().await;
        place.allowed(rule)
    }

    async fn admits(c: &RestClient, rule: Rule, url: &str) -> bool {
        let url = Url::parse(url).unwrap();
        guard_of(c, rule).admit(url).await.is_ok()
    }

    fn ips(addrs: &[SocketAddr]) -> Vec<String> {
        addrs.iter().map(|a| a.ip().to_string()).collect()
    }

    fn guard(server: &str) -> DestinationGuard {
        let place = Place::new(&ServerUrl::parse(server).unwrap(), Net::system());
        DestinationGuard::new(Arc::new(place), Rule::Content, &Rules::direct())
    }

    fn check(g: &DestinationGuard, url: &str, allowed: Reach) -> Result<Url> {
        g.check(Url::parse(url).unwrap(), allowed)
    }

    /// Answers every request with `answer(head)`; the heads are kept.
    async fn serve(
        answer: impl Fn(&str) -> String + Send + Sync + 'static,
    ) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let heads = Arc::clone(&log);
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    match s.read_u8().await {
                        Ok(b) => head.push(b),
                        Err(_) => break,
                    }
                }
                let head = String::from_utf8(head).unwrap();
                // Closed with a body unread, Windows resets the connection.
                let body = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "));
                let mut body = vec![0; body.map_or(0, |n| n.parse().unwrap())];
                let _ = s.read_exact(&mut body).await;
                let reply = answer(&head);
                heads.lock().unwrap().push(head);
                let _ = s.write_all(reply.as_bytes()).await;
            }
        });
        (port, log)
    }

    const IMG: &str = "HTTP/1.1 200 OK\r\ncontent-length: 3\r\nconnection: close\r\n\r\nimg";

    fn first_lines(log: &Mutex<Vec<String>>) -> Vec<String> {
        let log = log.lock().unwrap();
        log.iter()
            .map(|h| h.lines().next().unwrap_or_default().to_owned())
            .collect()
    }

    fn is_refused(r: Result<Download>) -> bool {
        let Err(e) = r else { return false };
        // Worth another try from another network, whoever refused.
        assert!(e.is_transient() || matches!(e, Error::Url(_)), "{e:?}");
        if matches!(e, Error::Destination) {
            assert_eq!(format!("{e} {e:?}"), "destination not allowed Destination");
        }
        let mut source: Option<&dyn std::error::Error> = Some(&e);
        while let Some(s) = source {
            if s.to_string().ends_with("destination not allowed") {
                return true;
            }
            source = s.source();
        }
        false
    }

    fn redirect(to: &str) -> String {
        format!(
            "HTTP/1.1 302 Found\r\nlocation: {to}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
        )
    }

    #[test]
    fn address_classes() {
        for (ip, reach) in [
            ("8.8.8.8", Reach::Public),
            ("93.184.216.34", Reach::Public),
            ("172.32.0.1", Reach::Public),
            ("100.128.0.1", Reach::Public),
            ("10.1.2.3", Reach::Private),
            ("172.16.0.1", Reach::Private),
            ("172.31.255.255", Reach::Private),
            ("192.168.1.1", Reach::Private),
            ("100.64.0.1", Reach::Private),
            ("198.18.0.1", Reach::Private),
            ("127.0.0.1", Reach::Local),
            ("127.255.255.254", Reach::Local),
            ("0.0.0.0", Reach::Local),
            ("169.254.169.254", Reach::Local),
            ("100.100.100.200", Reach::Local),
            ("192.0.0.192", Reach::Local),
            ("224.0.0.1", Reach::Local),
            ("255.255.255.255", Reach::Local),
            ("2606:4700:4700::1111", Reach::Public),
            ("::1", Reach::Local),
            ("::", Reach::Local),
            ("::7f00:1", Reach::Local),
            ("::ffff:127.0.0.1", Reach::Local),
            ("::ffff:192.168.0.1", Reach::Private),
            ("::ffff:8.8.8.8", Reach::Public),
            ("64:ff9b::7f00:1", Reach::Local),
            ("64:ff9b::808:808", Reach::Public),
            ("2002:7f00:1::1", Reach::Local),
            ("2002:c0a8:1::1", Reach::Private),
            ("fe80::1", Reach::Local),
            ("ff02::1", Reach::Local),
            ("fc00::1", Reach::Private),
            ("fd12:3456::1", Reach::Private),
            ("fd00:ec2::254", Reach::Local),
            ("fd00:ec2::23", Reach::Local),
            ("fd20:ce::254", Reach::Local),
            ("fd20:ce::253", Reach::Private),
            ("168.63.129.16", Reach::Local),
            ("168.63.129.17", Reach::Public),
            ("::ffff:0:127.0.0.1", Reach::Local),
            ("::ffff:0:10.0.0.1", Reach::Private),
            ("::ffff:0:8.8.8.8", Reach::Public),
            ("fec0::1", Reach::Private),
        ] {
            assert_eq!(classify(ip.parse().unwrap()), reach, "{ip}");
        }
    }

    #[test]
    fn public_workspace_refuses_local_destinations() {
        let g = guard("https://chat.example.com");
        for url in [
            "https://127.0.0.1:8080/admin/shutdown",
            "https://192.168.1.1/cgi-bin/reboot",
            "https://10.0.0.5/x.png",
            "https://169.254.169.254/latest/meta-data/",
            "https://[::1]/x",
            "https://[::ffff:127.0.0.1]/x",
            "https://[fd00::1]/x",
            "https://[fe80::1]/x",
            "https://localhost/x",
            "https://LOCALHOST./x",
            "https://dev.localhost:3000/x",
            // Alternative spellings of 127.0.0.1.
            "https://2130706433/x",
            "https://0x7f.1/x",
            "https://0177.0.0.1/x",
            "https://0.0.0.0/x",
        ] {
            assert!(check(&g, url, Reach::Public).is_err(), "{url}");
        }
        assert!(check(&g, "https://cdn.example.org/a.png", Reach::Public).is_ok());
        assert!(check(&g, "https://8.8.8.8/a.png", Reach::Public).is_ok());
    }

    #[test]
    fn https_workspace_refuses_plain_http_and_other_schemes() {
        let g = guard("https://chat.example.com");
        assert!(check(&g, "http://cdn.example.org/a.png", Reach::Public).is_err());
        assert!(check(&g, "http://192.168.1.1/apply.cgi", Reach::Local).is_err());
        assert!(check(&g, "ftp://cdn.example.org/a.png", Reach::Local).is_err());
        assert!(check(&g, "file:///etc/passwd", Reach::Local).is_err());
        assert!(check(&g, "data:image/png;base64,AAAA", Reach::Local).is_err());
        let h = guard("http://chat.example.com");
        assert!(check(&h, "http://cdn.example.org/a.png", Reach::Public).is_ok());
        assert!(check(&h, "http://192.168.1.1/apply.cgi", Reach::Public).is_err());
    }

    #[test]
    fn userinfo_is_stripped() {
        let g = guard("https://chat.example.com");
        let u = check(
            &g,
            "https://admin:secret@cdn.example.org/a.png?x=1",
            Reach::Public,
        )
        .unwrap();
        assert_eq!(u.as_str(), "https://cdn.example.org/a.png?x=1");
        let u = check(&g, "https://admin@cdn.example.org/a.png", Reach::Public).unwrap();
        assert_eq!(u.as_str(), "https://cdn.example.org/a.png");
        assert!(
            check(
                &g,
                "https://admin:secret@192.168.0.1/apply.cgi",
                Reach::Public
            )
            .is_err()
        );
    }

    #[test]
    fn private_workspace_reaches_private_but_not_local() {
        let g = guard("http://10.0.0.2:3000");
        let allowed = g.place.allowed(Rule::Content);
        assert_eq!(allowed, Reach::Private);
        assert!(check(&g, "http://192.168.1.1/a.png", allowed).is_ok());
        assert!(check(&g, "http://cdn.example.org/a.png", allowed).is_ok());
        assert!(check(&g, "http://127.0.0.1:8080/x", allowed).is_err());
        assert!(check(&g, "http://169.254.169.254/x", allowed).is_err());
        // The workspace's own host always passes.
        assert!(check(&g, "http://10.0.0.2:3000/api/v1/info", Reach::Public).is_ok());
    }

    #[tokio::test]
    async fn download_refuses_local_destinations() {
        // An IP-literal workspace needs no DNS lookup to be classified.
        let tls = crate::tls::TlsConfig::new().build().unwrap();
        let c =
            crate::rest::RestClient::new(ServerUrl::parse("https://203.0.113.5").unwrap(), &tls)
                .unwrap();
        for url in [
            "http://192.168.1.1/cgi-bin/reboot",
            "http://127.0.0.1:8080/admin/shutdown",
            "https://127.0.0.1:8080/admin/shutdown",
            "https://admin:secret@192.168.0.1/apply.cgi",
            "https://[::1]:8080/x",
            "https://localhost:8080/x",
            "http://cdn.example.org/a.png",
        ] {
            let e = c.download(url).await.err().unwrap();
            assert!(
                matches!(e, Error::Url(_) | Error::Destination),
                "{url}: {e:?}"
            );
        }
    }

    #[test]
    fn loopback_workspace_reaches_everything() {
        for server in [
            "http://localhost:3000",
            "http://127.0.0.1:3000",
            "http://[::1]:3000",
        ] {
            let g = guard(server);
            assert_eq!(g.place.allowed(Rule::Content), Reach::Local, "{server}");
            assert_eq!(g.place.allowed(Rule::Storage), Reach::Local, "{server}");
            assert!(check(&g, "http://127.0.0.1:9000/bucket/x", Reach::Local).is_ok());
        }
        // Not resolved yet: a named workspace is public until the lookup ran.
        let g = guard("https://chat.example.com");
        assert_eq!(g.place.allowed(Rule::Content), Reach::Public);
        assert_eq!(g.place.allowed(Rule::Storage), Reach::Public);
    }

    /// For a URL of a message the least local address of the workspace counts:
    /// a local one beside it opens nothing. For its storage the most local one
    /// counts, up to private networks.
    #[tokio::test]
    async fn mixed_names_give_no_local_access() {
        for (own, content, storage) in [
            (
                &["203.0.113.9", "127.0.0.1"][..],
                Reach::Public,
                Reach::Private,
            ),
            (
                &["::1", "10.0.0.5", "2001:db8::9"],
                Reach::Public,
                Reach::Private,
            ),
            (&["127.0.0.1", "10.0.0.5"], Reach::Private, Reach::Private),
            (&["10.0.0.5", "fd00::5"], Reach::Private, Reach::Private),
            (&["127.0.0.1", "::1"], Reach::Local, Reach::Local),
            (&["203.0.113.9"], Reach::Public, Reach::Public),
        ] {
            let names = TestNames::new(&[("chat.test", own), ("nas.test", &["127.0.0.1"])]);
            let c = rest("http://chat.test", names.direct());
            heard(&c, "127.0.0.1");
            assert_eq!(allowed(&c, Rule::Content).await, content, "{own:?}");
            assert_eq!(allowed(&c, Rule::Storage).await, storage, "{own:?}");
            if content != Reach::Local {
                assert!(is_refused(c.download("http://127.0.0.1:9/x").await));
                assert!(is_refused(c.download("http://nas.test:9/x").await));
            }
        }
    }

    /// Only addresses that this machine has a route to count; with a route to
    /// none, all do.
    #[tokio::test]
    async fn addresses_without_a_route_do_not_count() {
        for (unrouted, content, storage) in [
            (&[][..], Reach::Public, Reach::Private),
            (&["2001:db8::5"], Reach::Private, Reach::Private),
            (&["10.0.0.5"], Reach::Public, Reach::Public),
            (&["2001:db8::5", "10.0.0.5"], Reach::Public, Reach::Private),
        ] {
            let names = TestNames::new(&[("chat.test", &["10.0.0.5", "2001:db8::5"])]);
            names.unrouted(unrouted);
            let c = rest("http://chat.test", names.direct());
            heard(&c, "10.0.0.5");
            assert_eq!(allowed(&c, Rule::Content).await, content, "{unrouted:?}");
            assert_eq!(allowed(&c, Rule::Storage).await, storage, "{unrouted:?}");
        }
        let routed = Net::system().routed;
        assert!(routed("127.0.0.1:443".parse().unwrap()));
        // Refused to a socket that did not ask for broadcasts; Windows lets it.
        if cfg!(target_os = "linux") {
            assert!(!routed("255.255.255.255:443".parse().unwrap()));
        }
    }

    /// What the name says does not count for more than who answers.
    #[tokio::test]
    async fn the_position_is_not_more_local_than_the_peer() {
        for (own, peer, reach) in [
            ("127.0.0.1", "203.0.113.9", Reach::Public),
            ("127.0.0.1", "10.0.0.5", Reach::Private),
            ("10.0.0.5", "10.0.0.5", Reach::Private),
            // A proxy on this machine or beside it widens nothing.
            ("10.0.0.5", "127.0.0.1", Reach::Private),
            ("203.0.113.9", "10.0.0.8", Reach::Public),
        ] {
            let names = TestNames::new(&[("chat.test", &[own])]);
            let c = rest("http://chat.test", names.direct());
            assert_eq!(allowed(&c, Rule::Content).await, Reach::Public);
            heard(&c, peer);
            assert_eq!(allowed(&c, Rule::Content).await, reach, "{own} {peer}");
            c.renew();
            assert_eq!(allowed(&c, Rule::Content).await, Reach::Public);
        }
    }

    /// The peer is that of a 2xx answer, from any of the clients that carry the
    /// credentials; an anonymous one of the workspace does not count.
    #[tokio::test]
    async fn the_peer_is_who_answered_the_client() {
        let (port, _) = serve(|head| {
            if head.contains("refused") {
                "HTTP/1.1 403 No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
            } else {
                "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}".into()
            }
        })
        .await;
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"])]);
        let c = rest(&format!("http://chat.test:{port}"), names.direct());
        let peer = || c.anonymous().place.peer.borrow().reach;
        let get = async |path: &str| c.get::<serde_json::Value>(path, &Query::new()).await;
        assert!(get("refused").await.is_err());
        assert!(c.download("/other").await.is_ok());
        assert_eq!(peer(), None);
        assert!(get("me").await.is_ok());
        assert_eq!(peer(), Some(Reach::Local));
        c.renew_place();
        assert_eq!(peer(), None);
        assert!(c.download("/file-upload/f/a.png").await.is_ok());
        assert_eq!(peer(), Some(Reach::Local));
    }

    /// A picture beside a private workspace waits for the first answer since a
    /// renewal instead of staying away; a public one does not.
    #[tokio::test]
    async fn a_private_picture_waits_for_the_first_answer() {
        let (port, log) = serve(|_| IMG.into()).await;
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"]), ("nas.test", &["127.0.0.1"])]);
        let c = rest("http://chat.test", names.direct());
        for url in [
            format!("http://nas.test:{port}/a.png"),
            format!("http://127.0.0.1:{port}/a.png"),
        ] {
            c.renew_place();
            log.lock().unwrap().clear();
            let mut picture = std::pin::pin!(c.download(&url));
            let early = tokio::time::timeout(Duration::from_millis(200), &mut picture).await;
            assert!(early.is_err() && log.lock().unwrap().is_empty());
            heard(&c, "127.0.0.1");
            let r = tokio::time::timeout(Duration::from_secs(10), picture).await;
            assert!(r.unwrap().is_ok(), "{url}");
        }
    }

    /// The same without the wait, for who has something else to do meanwhile; an
    /// address that redirects to such a picture is no different.
    #[tokio::test]
    async fn a_download_that_may_not_wait_says_so() {
        let (port, log) = serve(|head| {
            if head.contains("/away") {
                "HTTP/1.1 302 Found\r\nlocation: http://nas.test/a.png\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
            } else {
                IMG.into()
            }
        })
        .await;
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"]), ("nas.test", &["127.0.0.1"])]);
        let c = rest(&format!("http://chat.test:{port}"), names.direct());
        let limit = Duration::from_secs(10);
        for path in ["http://nas.test/a.png", "/away"] {
            assert!(c.awaits_answer());
            let r = tokio::time::timeout(limit, c.download_now(path)).await;
            assert!(r.unwrap().unwrap().is_none(), "{path}");
        }
        // The server's own files wait for nothing, and are the answer.
        assert!(!log.lock().unwrap().iter().any(|h| h.contains("nas.test")));
        let own = c.download_now("/file-upload/f/a.png").await;
        assert!(own.unwrap().is_some());
        assert!(!c.awaits_answer());
        let nas = format!("http://nas.test:{port}/a.png");
        assert!(c.download_now(&nas).await.unwrap().is_some());
        c.renew_place();
        assert!(c.awaits_answer());
        c.set_credentials(None);
        assert!(!c.awaits_answer(), "none is expected");
    }

    #[tokio::test(start_paused = true)]
    async fn only_what_the_answer_may_allow_waits_for_it() {
        let names = TestNames::new(&[
            ("chat.test", &["10.0.0.5"]),
            ("cdn.test", &["203.0.113.7"]),
            ("nas.test", &["10.0.0.7"]),
            ("here.test", &["127.0.0.1"]),
        ]);
        let c = rest("http://chat.test", names.behind(9));
        for (url, passes, waits) in [
            ("http://cdn.test/a", true, 0),
            ("http://203.0.113.7/a", true, 0),
            ("http://here.test/a", false, 0),
            ("http://localhost/a", false, 0),
            ("http://nas.test/a", false, 20),
            ("http://10.0.0.7/a", false, 20),
        ] {
            let start = Instant::now();
            assert_eq!(admits(&c, Rule::Content, url).await, passes, "{url}");
            assert_eq!(start.elapsed(), Duration::from_secs(waits), "{url}");
        }
    }

    /// The storage and the workspace's own address do not wait for an answer.
    #[tokio::test(start_paused = true)]
    async fn the_storage_and_the_workspace_wait_for_no_answer() {
        let names = TestNames::new(&[("chat.test", &["10.0.0.5"]), ("s3.test", &["10.0.0.6"])]);
        let c = rest("http://chat.test", names.direct());
        let start = Instant::now();
        for (rule, url, passes) in [
            (Rule::Storage, "http://s3.test/a", true),
            (Rule::Storage, "http://10.0.0.6/a", true),
            (Rule::Storage, "http://127.0.0.1/a", false),
            (Rule::Content, "http://chat.test/a", true),
            (Rule::Storage, "http://chat.test/a", true),
        ] {
            assert_eq!(admits(&c, rule, url).await, passes, "{url}");
            assert_eq!(start.elapsed(), Duration::ZERO, "{url}");
        }
    }

    /// The storage reaches this machine only when the workspace is on it by its
    /// URL, or answers from it.
    #[tokio::test]
    async fn the_storage_is_on_this_machine_only_beside_the_workspace() {
        for (own, peer, reach) in [
            ("127.0.0.1", None, Reach::Private),
            ("127.0.0.1", Some("203.0.113.9"), Reach::Private),
            ("127.0.0.1", Some("127.0.0.1"), Reach::Local),
            ("10.0.0.5", Some("127.0.0.1"), Reach::Private),
        ] {
            let names = TestNames::new(&[("chat.test", &[own])]);
            let c = rest("http://chat.test", names.direct());
            if let Some(peer) = peer {
                heard(&c, peer);
            }
            assert_eq!(allowed(&c, Rule::Storage).await, reach, "{own} {peer:?}");
        }
        for (url, reach) in [
            ("http://localhost.", Reach::Local),
            ("http://127.0.0.2", Reach::Local),
            ("http://[::1]", Reach::Local),
            ("http://[::ffff:127.0.0.1]", Reach::Local),
            ("http://169.254.1.1", Reach::Private),
            ("http://[fe80::1]", Reach::Private),
            ("http://203.0.113.9", Reach::Public),
        ] {
            let g = guard(url);
            assert_eq!(g.place.allowed(Rule::Storage), reach, "{url}");
        }
    }

    /// The least local of many addresses counts, however many there are.
    #[tokio::test]
    async fn many_addresses_hide_no_public_one() {
        let names = TestNames::default();
        let mut many = vec!["127.0.0.1"; 5000];
        many.push("203.0.113.9");
        names.set("chat.test", &many);
        let c = rest("http://chat.test", names.direct());
        heard(&c, "127.0.0.1");
        assert_eq!(allowed(&c, Rule::Content).await, Reach::Public);
        assert_eq!(allowed(&c, Rule::Storage).await, Reach::Private);
        let guard = guard_of(&c, Rule::Content);
        let kept = guard.lookup("chat.test").answer.await.unwrap();
        assert_eq!(kept.len(), ADDRESSES_MAX);
    }

    /// What ends the wait for an answer that will not come: another place, a
    /// sign-out, the end of the session. Without a sign-in there is none.
    #[tokio::test(start_paused = true)]
    async fn a_wait_ends_with_what_it_waits_for() {
        type End = fn(&RestClient);
        let ends: [(&str, End, usize); 5] = [
            ("renew", RestClient::renew, 2),
            ("renew_place", RestClient::renew_place, 2),
            ("signed out", |c| c.set_credentials(None), 1),
            ("session ended", RestClient::end_waits, 1),
            (
                "signed out, renewed",
                |c| {
                    c.set_credentials(None);
                    c.renew();
                },
                2,
            ),
        ];
        for (what, end, asked) in ends {
            let names = TestNames::new(&[("chat.test", &["10.0.0.5"])]);
            let c = rest("http://chat.test", names.direct());
            let start = Instant::now();
            let mut picture = std::pin::pin!(c.download("http://10.0.0.7/a"));
            let early = tokio::time::timeout(Duration::from_secs(1), &mut picture).await;
            assert!(early.is_err(), "{what}");
            names.set("chat.test", &["203.0.113.9"]);
            end(&c);
            assert!(is_refused(picture.await), "{what}");
            assert_eq!(start.elapsed(), Duration::from_secs(1), "{what}");
            assert_eq!(names.asked("chat.test"), asked, "{what}");
        }

        let names = TestNames::new(&[("chat.test", &["10.0.0.5"])]);
        let c = rest("http://chat.test", names.direct());
        c.set_credentials(None);
        for _ in 0..2 {
            let start = Instant::now();
            assert!(is_refused(c.download("http://10.0.0.7/a").await));
            assert_eq!(start.elapsed(), Duration::ZERO);
            c.renew();
        }
        // Signed in again, answers count again.
        c.set_credentials(Some(Credentials::new("u", "t")));
        heard(&c, "10.0.0.5");
        assert_eq!(allowed(&c, Rule::Content).await, Reach::Private);
    }

    /// Waits until a download waits for an answer at the present place.
    async fn until_waiting(c: &RestClient) {
        let place = c.anonymous().place;
        let waiting = async {
            while place.peer.receiver_count() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let limit = Duration::from_secs(15);
        tokio::time::timeout(limit, waiting).await.unwrap();
    }

    /// Other rules that leave the server's way alone end no wait, and the picture then goes the
    /// way they have for it.
    #[tokio::test]
    async fn a_waiting_picture_goes_by_the_new_rules() {
        let (port, log) = serve(|_| IMG.into()).await;
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"]), ("nas.test", &["127.0.0.1"])]);
        let c = rest("http://chat.test", names.direct());
        let place = c.anonymous().place;
        let url = format!("http://nas.test:{port}/a.png");
        let changed = async {
            until_waiting(&c).await;
            let rules = Rules::manual("socks4://x", "chat.test", crate::proxy::SignIn::None);
            c.renew_over(&crate::proxy::Installed { rules, revision: 1 }, false);
            assert!(Arc::ptr_eq(&c.anonymous().place, &place));
            place.heard(Some("127.0.0.1:443".parse().unwrap()));
        };
        let both = async { futures::join!(c.download(&url), changed) };
        let limit = Duration::from_secs(15);
        let (picture, ()) = tokio::time::timeout(limit, both).await.unwrap();
        assert!(matches!(picture, Err(Error::Proxy(_))));
        assert!(log.lock().unwrap().is_empty());
        assert_eq!(allowed(&c, Rule::Content).await, Reach::Local);
    }

    /// A picture that waits while the place is renewed goes on with the new one
    /// and its answer.
    #[tokio::test]
    async fn a_waiting_picture_moves_to_the_new_place() {
        let (port, log) = serve(|_| IMG.into()).await;
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"]), ("nas.test", &["127.0.0.1"])]);
        let c = rest("http://chat.test", names.direct());
        let url = format!("http://nas.test:{port}/a.png");
        let answered = async {
            until_waiting(&c).await;
            c.renew_place();
            until_waiting(&c).await;
            assert!(log.lock().unwrap().is_empty());
            heard(&c, "127.0.0.1");
        };
        let (picture, ()) = futures::join!(c.download(&url), answered);
        assert!(picture.is_ok());
        assert_eq!(names.asked("chat.test"), 2);
    }

    /// The answer to the sign-out itself lets no waiting picture go.
    #[tokio::test]
    async fn a_sign_out_releases_nothing() {
        let (port, log) =
            serve(|_| "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}".into())
                .await;
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"]), ("nas.test", &["127.0.0.1"])]);
        let c = rest(&format!("http://chat.test:{port}"), names.direct());
        let place = c.anonymous().place;
        let url = format!("http://nas.test:{port}/a.png");
        let out = async {
            until_waiting(&c).await;
            c.logout().await
        };
        let (picture, out) = futures::join!(c.download(&url), out);
        assert!(out.is_ok() && is_refused(picture));
        assert_eq!(place.peer.borrow().reach, None);
        assert_eq!(first_lines(&log), ["POST /api/v1/logout HTTP/1.1"]);
    }

    /// An answer tells about the place its request was sent from, not about a
    /// later one.
    #[tokio::test]
    async fn an_answer_does_not_count_for_a_later_place() {
        let (arrived, mut at) = tokio::sync::mpsc::unbounded_channel();
        let (go, gate) = std::sync::mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for s in listener.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0; 4096]);
                arrived.send(()).unwrap();
                if gate.lock().unwrap().recv().is_err() {
                    return;
                }
                let a = "HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}";
                let _ = s.write_all(a.as_bytes());
            }
        });
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"])]);
        let c = rest(&format!("http://chat.test:{port}"), names.direct());
        for file in [false, true] {
            let before = c.anonymous().place;
            let asked = async {
                if file {
                    c.download("/file-upload/f/a").await.is_ok()
                } else {
                    let q = Query::new();
                    c.get::<serde_json::Value>("me", &q).await.is_ok()
                }
            };
            let renewed = async {
                at.recv().await.unwrap();
                c.renew_place();
                // The old place could still tell.
                before.expect(true);
                go.send(()).unwrap();
            };
            let (ok, ()) = futures::join!(asked, renewed);
            assert!(ok);
            assert_eq!(before.peer.borrow().reach, Some(Reach::Local), "{file}");
            assert_eq!(c.anonymous().place.peer.borrow().reach, None, "{file}");
        }
    }

    /// Only the names of the proxies are resolved unfiltered; a request to one
    /// of them that goes direct is judged before.
    #[tokio::test]
    async fn only_a_proxys_name_is_not_filtered() {
        let names = TestNames::new(&[("late.test", &["127.0.0.1"])]);
        let c = rest(
            "http://203.0.113.9",
            names.behind_but(9, "proxy.test, late.test"),
        );
        let guard = guard_of(&c, Rule::Content);
        for (name, passes) in [
            ("proxy.test", true),
            ("PROXY.test.", true),
            ("late.test", false),
        ] {
            names.set(name, &["127.0.0.1"]);
            assert_eq!(guard.resolve(name.into()).await.is_ok(), passes, "{name}");
        }
        let forget = || guard.lookups().clear();
        for (ips, passes) in [
            (&["127.0.0.1"][..], false),
            (&["203.0.113.7", "127.0.0.1"], false),
            (&["203.0.113.7"], true),
            (&[], false),
        ] {
            forget();
            names.set("proxy.test", ips);
            for url in ["http://proxy.test:9/x", "http://proxy.test.:9/x"] {
                names.set("proxy.test.", ips);
                assert_eq!(
                    admits(&c, Rule::Content, url).await,
                    passes,
                    "{url} {ips:?}"
                );
            }
        }
        // Not found at all, and not found in time.
        let c = rest("http://203.0.113.9", {
            let (net, _) = TestNames::default().direct();
            (net, Rules::manual("proxy.test", "proxy.test", SignIn::None))
        });
        assert!(!admits(&c, Rule::Content, "http://proxy.test/x").await);
    }

    /// The workspace's name leads past its own position only on the port the
    /// API calls use.
    #[tokio::test]
    async fn only_the_same_port_is_exempt() {
        let (own, own_log) = serve(|_| IMG.into()).await;
        let (other, other_log) = serve(|_| IMG.into()).await;
        for way in 0..3 {
            // The public address of the two has no server.
            let names = TestNames::new(&[("chat.test", &["203.0.113.9", "127.0.0.1"])]);
            let ways = match way {
                0 => names.direct(),
                1 => names.behind_but(9, "chat.test"),
                _ => names.behind(own),
            };
            let c = rest(&format!("http://chat.test:{own}"), ways);
            heard(&c, "127.0.0.1");
            assert_eq!(allowed(&c, Rule::Content).await, Reach::Public);
            // As when only the local address answers.
            names.set("chat.test", &["127.0.0.1"]);
            assert!(c.download("/api/v1/info").await.is_ok());
            let url = format!("http://chat.test:{other}/x");
            assert!(is_refused(c.download(&url).await));
        }
        assert_eq!(own_log.lock().unwrap().len(), 3);
        assert!(other_log.lock().unwrap().is_empty());

        // An address instead of a name, and the scheme's own port.
        let g = guard("http://chat.example.com");
        for (url, own) in [
            ("http://chat.example.com/x", true),
            ("http://CHAT.example.com.:80/x", true),
            ("http://chat.example.com:8080/x", false),
            ("https://chat.example.com/x", false),
            ("http://example.com/x", false),
        ] {
            assert_eq!(
                g.place.is_workspace(&Url::parse(url).unwrap()),
                own,
                "{url}"
            );
        }
        let g = guard("http://127.0.0.1:3000");
        assert!(check(&g, "http://127.0.0.1:3000/x", Reach::Public).is_ok());
        assert!(check(&g, "http://127.0.0.1:3001/x", Reach::Public).is_err());
    }

    /// An answer is filtered by what it says, also when the request it was
    /// asked for has ended.
    #[tokio::test]
    async fn a_late_answer_is_filtered() {
        for way in 0..3 {
            let names = TestNames::new(&[("chat.test", &["203.0.113.9"])]);
            let ways = match way {
                0 => names.direct(),
                1 => names.behind_but(9, "cdn.test"),
                _ => names.behind(9),
            };
            let c = rest("http://chat.test", ways);
            let guard = guard_of(&c, Rule::Content);
            let forget = || guard.lookups().clear();
            // The name is not known yet.
            assert!(c.download("http://cdn.test/a.png").await.is_err());
            forget();
            names.set("cdn.test", &["127.0.0.1", "203.0.113.7", "10.0.0.1"]);
            let addrs = guard.resolve("cdn.test".into()).await.unwrap();
            assert_eq!(ips(&addrs), ["203.0.113.7"]);
            forget();
            names.set("cdn.test", &["127.0.0.1"]);
            let e = guard.resolve("cdn.test".into()).await.unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
            // Nor is one that nobody asked for taken for the proxy's.
            names.set("never.test", &["127.0.0.1"]);
            assert!(guard.resolve("never.test".into()).await.is_err());
        }
    }

    /// Both renewals forget where the workspace was; a client taken before keeps
    /// its own guard.
    #[tokio::test]
    async fn renew_asks_for_the_position_again() {
        let (port, log) = serve(|_| IMG.into()).await;
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"]), ("nas.test", &["127.0.0.1"])]);
        let c = rest("http://chat.test", names.direct());
        let url = format!("http://nas.test:{port}/a.png");
        let mut asked = 0;
        for renew in [RestClient::renew, RestClient::renew_place] {
            names.set("chat.test", &["127.0.0.1"]);
            renew(&c);
            heard(&c, "127.0.0.1");
            log.lock().unwrap().clear();
            assert!(c.download(&url).await.is_ok());
            assert!(c.download(&url).await.is_ok());
            asked += 1;
            assert_eq!(names.asked("chat.test"), asked);
            let before = c.anonymous().place;

            names.set("chat.test", &["203.0.113.9"]);
            renew(&c);
            heard(&c, "127.0.0.1");
            assert!(is_refused(c.download(&url).await));
            let literal = format!("http://127.0.0.1:{port}/a.png");
            assert!(is_refused(c.download(&literal).await));
            asked += 1;
            assert_eq!(names.asked("chat.test"), asked);
            assert_eq!(log.lock().unwrap().len(), 2);
            assert_eq!(before.allowed(Rule::Content), Reach::Local);
        }
    }

    /// A download under way when the server is reached again ends on the
    /// connection it has.
    #[tokio::test]
    async fn renewing_the_place_breaks_no_download() {
        let (go, gate) = tokio::sync::oneshot::channel::<()>();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s.read(&mut [0; 4096]).await.unwrap();
            let head = b"HTTP/1.1 200 OK\r\ncontent-length: 6\r\n\r\nabc";
            s.write_all(head).await.unwrap();
            gate.await.unwrap();
            s.write_all(b"def").await.unwrap();
            std::future::pending::<()>().await;
        });
        let c = rest("http://127.0.0.1:9", TestNames::default().direct());
        let d = c.download(&format!("http://127.0.0.1:{port}/a")).await;
        let mut body = std::pin::pin!(d.unwrap().stream());
        c.renew_place();
        go.send(()).unwrap();
        let mut got = Vec::new();
        while let Some(chunk) = futures::StreamExt::next(&mut body).await {
            got.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(got, b"abcdef");
    }

    /// While the workspace's name is not found only public addresses pass; it is
    /// asked for again when the failure has aged.
    #[tokio::test(start_paused = true)]
    async fn an_unknown_position_is_public_and_not_kept() {
        let names = TestNames::new(&[("nas.test", &["10.0.0.7"])]);
        let c = rest("http://chat.test", names.direct());
        heard(&c, "10.0.0.5");
        assert!(is_refused(c.download("http://10.0.0.7/x").await));
        let guard = guard_of(&c, Rule::Content);
        assert!(guard.resolve("nas.test".into()).await.is_err());
        names.set("chat.test", &["10.0.0.5"]);
        assert_eq!(allowed(&c, Rule::Content).await, Reach::Public);
        assert_eq!(names.asked("chat.test"), 1);
        tokio::time::advance(Duration::from_secs(30)).await;
        assert_eq!(allowed(&c, Rule::Content).await, Reach::Private);
        assert_eq!(names.asked("chat.test"), 2);
        let addrs = guard.resolve("nas.test".into()).await.unwrap();
        assert_eq!(ips(&addrs), ["10.0.0.7"]);
    }

    /// The server's own file route leads to a storage on the private network
    /// also when the workspace has a public address too, or the storage has, or
    /// it is the workspace's host on another port. A message leads to none.
    #[tokio::test]
    async fn an_upload_loads_from_a_private_storage() {
        for to in [
            "http://s3.test/f1/a.png",
            "http://10.0.0.6/f1/a.png",
            "http://chat.test:9000/f1/a.png",
            "http://mixed.test/f1/a.png",
        ] {
            let (port, log) = serve(move |head| {
                if head.contains("/file-upload/") || head.contains("/other/") {
                    redirect(to)
                } else {
                    IMG.into()
                }
            })
            .await;
            let names = TestNames::new(&[
                ("chat.test", &["10.0.0.5", "2001:db8::5"]),
                ("s3.test", &["10.0.0.6"]),
                ("mixed.test", &["10.0.0.6", "2001:db8::6"]),
            ]);
            let c = rest("http://chat.test", names.behind(port));
            heard(&c, "2001:db8::5");
            assert!(c.download("/file-upload/f1/a.png").await.is_ok(), "{to}");
            let first = first_lines(&log);
            assert_eq!(first[1], format!("GET {to} HTTP/1.1"));
            assert!(!log.lock().unwrap()[1].contains("x-auth-token"));
            // The same place named by a message, or reached from another path.
            assert!(is_refused(c.download(to).await), "{to}");
            assert!(is_refused(c.download("/other/a.png").await), "{to}");
            assert_eq!(log.lock().unwrap().len(), 3, "{to}");
        }
    }

    /// The storage's redirects are judged as the first one, and nothing of this
    /// machine is reached from a workspace elsewhere.
    #[tokio::test]
    async fn a_storage_leads_to_no_local_address() {
        let (port, log) = serve(|head| {
            // Each hop is sent on to its query.
            let url = head.split(' ').nth(1).unwrap_or_default();
            url.split_once('?')
                .map_or_else(|| IMG.into(), |(_, to)| redirect(to))
        })
        .await;
        let names = TestNames::new(&[
            ("chat.test", &["10.0.0.5", "127.0.0.1", "2001:db8::5"]),
            ("s3.test", &["10.0.0.6"]),
            ("here.test", &["127.0.0.1"]),
        ]);
        let c = rest("http://chat.test", names.behind(port));
        let two = "/file-upload/f?http://s3.test/a?http://10.0.0.7/b";
        assert!(c.download(two).await.is_ok());
        assert_eq!(log.lock().unwrap().len(), 3);
        for to in [
            "http://here.test/a",
            "http://127.0.0.1/a",
            "http://[fd00:ec2::23]/a",
        ] {
            log.lock().unwrap().clear();
            assert!(is_refused(
                c.download(&format!("/file-upload/f?{to}")).await
            ));
            assert_eq!(log.lock().unwrap().len(), 1, "{to}");
        }
    }

    /// The storage's connections serve no URL of a message.
    #[tokio::test]
    async fn a_message_reuses_no_connection_of_the_storage() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let storage = listener.local_addr().unwrap().port();
        let accepted = Arc::new(Mutex::new(0));
        let count = Arc::clone(&accepted);
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                *count.lock().unwrap() += 1;
                tokio::spawn(async move {
                    while s.read(&mut [0; 4096]).await.is_ok_and(|n| n > 0) {
                        let a = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n";
                        let _ = s.write_all(a).await;
                    }
                });
            }
        });
        let to = format!("http://127.0.0.1:{storage}/a.png");
        let target = to.clone();
        let (own, _) = serve(move |_| redirect(&target)).await;
        let c = rest(
            &format!("http://127.0.0.1:{own}"),
            TestNames::default().direct(),
        );
        for (path, conns) in [("/file-upload/f", 1), ("/file-upload/g", 1), (&to, 2)] {
            let d = c.download(path).await.unwrap();
            assert_eq!(futures::StreamExt::count(d.stream()).await, 0);
            assert_eq!(*accepted.lock().unwrap(), conns, "{path}");
        }
    }

    /// Behind a proxy a name is looked up here, once, and one address that is
    /// more local than allowed keeps it from the proxy. The proxy's own name is
    /// not filtered, also after a picture named it.
    #[tokio::test]
    async fn a_proxy_gets_no_name_that_is_local_here() {
        let (port, log) = serve(|_| IMG.into()).await;
        let names = TestNames::new(&[
            ("chat.test", &["203.0.113.9"]),
            ("cdn.test", &["203.0.113.7", "2001:db8::7"]),
            ("printer.test", &["10.0.0.7"]),
            ("mixed.test", &["203.0.113.7", "127.0.0.1"]),
        ]);
        let c = rest("http://chat.test", names.behind(port));
        for url in [
            format!("http://proxy.test:{port}/x"),
            "http://printer.test/x".into(),
            "http://mixed.test/x".into(),
            "https://printer.test/x".into(),
            "http://192.168.1.1/x".into(),
            "http://[::ffff:10.0.0.1]/x".into(),
            "http://localhost./x".into(),
        ] {
            assert!(is_refused(c.download(&url).await), "{url}");
        }
        assert!(log.lock().unwrap().is_empty());
        assert!(c.download("http://cdn.test/a.png").await.is_ok());
        assert_eq!(first_lines(&log), ["GET http://cdn.test/a.png HTTP/1.1"]);
        assert_eq!(names.asked("cdn.test"), 1);

        // A workspace on the private network: a server beside it is fine.
        names.set("chat.test", &["10.0.0.5"]);
        c.renew();
        heard(&c, "127.0.0.1");
        assert!(c.download("http://printer.test/a.png").await.is_ok());
        assert!(is_refused(c.download("http://mixed.test/x").await));
    }

    /// A name with one allowed address passes where it goes direct, and its
    /// other addresses are filtered when it is connected to; a proxy, which
    /// may choose any, does not get it.
    #[tokio::test]
    async fn a_mixed_name_passes_where_it_goes_direct() {
        let names = TestNames::new(&[
            ("chat.test", &["203.0.113.9"]),
            ("mixed.test", &["203.0.113.7", "127.0.0.1"]),
            ("local.test", &["10.0.0.7", "127.0.0.1"]),
        ]);
        for (ways, direct) in [
            (names.direct(), true),
            (names.behind_but(9, "mixed.test, local.test"), true),
            (names.behind(9), false),
        ] {
            let c = rest("http://chat.test", ways);
            for name in ["mixed.test", "local.test"] {
                let url = format!("http://{name}/x");
                assert_eq!(admits(&c, Rule::Content, &url).await, direct, "{name}");
            }
            assert!(is_refused(c.download("http://local.test/x").await));
            let guard = guard_of(&c, Rule::Content);
            let addrs = guard.resolve("mixed.test".into()).await.unwrap();
            assert_eq!(ips(&addrs), ["203.0.113.7"]);
            assert!(guard.resolve("local.test".into()).await.is_err());
        }
    }

    /// With each variable that names a proxy the names it is for are looked up
    /// here first.
    #[tokio::test]
    async fn every_variable_of_a_proxy_counts() {
        let names = TestNames::new(&[
            ("mixed.test", &["203.0.113.7", "10.0.0.7"]),
            ("chat.test", &["203.0.113.9"]),
        ]);
        for (variable, http, https) in [
            ("ALL_PROXY", true, true),
            ("all_proxy", true, true),
            ("HTTPS_PROXY", false, true),
            ("https_proxy", false, true),
            ("HTTP_PROXY", true, false),
            ("http_proxy", true, false),
            ("NO_PROXY", false, false),
        ] {
            let rules =
                Rules::from_environment(|v| (v == variable).then(|| "http://proxy.test:9".into()));
            let c = rest("http://chat.test", names.over(rules));
            for (url, proxied) in [
                ("http://mixed.test/x", http),
                ("https://mixed.test/x", https),
            ] {
                let passes = admits(&c, Rule::Content, url).await;
                assert_eq!(passes, !proxied, "{variable} {url}");
            }
        }
    }

    /// While the proxy's address cannot be used nothing is asked, and nothing
    /// is sent.
    #[tokio::test]
    async fn without_a_usable_proxy_nothing_goes_out() {
        let (port, log) = serve(|_| IMG.into()).await;
        let names = TestNames::new(&[("chat.test", &["127.0.0.1"]), ("cdn.test", &["127.0.0.1"])]);
        let rules = Rules::manual("http://proxy corp:80", "<-loopback>", SignIn::None);
        let c = rest(&format!("http://chat.test:{port}"), names.over(rules));
        heard(&c, "127.0.0.1");
        for url in [
            format!("http://cdn.test:{port}/a.png"),
            format!("http://chat.test:{port}/a.png"),
            format!("http://127.0.0.1:{port}/a.png"),
            "/file-upload/f/a.png".into(),
        ] {
            let e = c.download(&url).await.unwrap_err();
            let unusable = crate::proxy::ProxyFailure::Unusable;
            assert!(
                matches!(e, Error::Proxy(f) if f == unusable),
                "{url}: {e:?}"
            );
        }
        assert_eq!(names.asked("cdn.test"), 0);
        assert!(log.lock().unwrap().is_empty());
    }

    /// Where only the proxy knows names, it is asked.
    #[tokio::test]
    async fn an_unknown_name_goes_to_the_proxy() {
        let (port, log) = serve(|_| IMG.into()).await;
        let names = TestNames::default();
        let c = rest("http://chat.test", names.behind(port));
        assert!(c.download("http://cdn.test/a.png").await.is_ok());
        assert_eq!(first_lines(&log), ["GET http://cdn.test/a.png HTTP/1.1"]);
        assert_eq!(names.asked("cdn.test"), 1);
    }

    /// Names that are never answered hold downloads up for 5 s (the
    /// workspace's) and 2 s (the picture's) together, not one after the other,
    /// and later ones not at all until the failure has aged.
    #[tokio::test(start_paused = true)]
    async fn a_silent_lookup_ends_at_its_limit() {
        let names = TestNames::default();
        names.takes(Duration::from_secs(3600));
        let c = rest("http://chat.test", names.behind(9));
        for (wait, asked) in [(7, 1), (0, 1), (7, 2)] {
            let start = Instant::now();
            let all = (0..12).map(|_| admits(&c, Rule::Content, "http://cdn.test/a"));
            assert!(futures::future::join_all(all).await.iter().all(|ok| *ok));
            assert_eq!(start.elapsed(), Duration::from_secs(wait));
            assert_eq!(names.asked("chat.test"), asked);
            assert_eq!(names.asked("cdn.test"), asked);
            if wait == 0 {
                tokio::time::advance(Duration::from_secs(30)).await;
            }
        }
    }

    /// Requests for one host share its lookup and its answer for 30 s, and what
    /// is kept is filtered each time.
    #[tokio::test(start_paused = true)]
    async fn one_lookup_serves_many_requests() {
        let names = TestNames::new(&[
            ("chat.test", &["203.0.113.9"]),
            ("cdn.test", &["203.0.113.7", "10.0.0.7"]),
        ]);
        names.takes(Duration::from_millis(300));
        let c = rest("http://chat.test", names.direct());
        allowed(&c, Rule::Content).await;
        let guard = guard_of(&c, Rule::Content);
        for (millis, asked) in [(300, 1), (0, 1), (300, 2)] {
            let start = Instant::now();
            let all = (0..10).map(|_| guard.resolve("cdn.test".into()));
            for addrs in futures::future::join_all(all).await {
                assert_eq!(ips(&addrs.unwrap()), ["203.0.113.7"]);
            }
            assert_eq!(start.elapsed(), Duration::from_millis(millis));
            assert_eq!(names.asked("cdn.test"), asked);
            if millis == 0 {
                tokio::time::advance(Duration::from_secs(30)).await;
            }
        }
    }

    /// What is kept of names is bounded, and a local address among many is not
    /// lost by it.
    #[tokio::test]
    async fn kept_answers_are_bounded() {
        let names = TestNames::default();
        let c = rest("http://203.0.113.9", names.direct());
        let guard = guard_of(&c, Rule::Content);
        for i in 0..ANSWERS_MAX * 2 {
            let _ = guard.resolve(format!("n{i}.test")).await;
            assert!(guard.lookups().len() <= ANSWERS_MAX);
        }
        let mut many = vec!["203.0.113.7:0".parse().unwrap(); 5000];
        many.push("127.0.0.1:0".parse().unwrap());
        let kept = bounded(many);
        assert_eq!(kept.len(), ADDRESSES_MAX);
        assert!(ips(&kept).contains(&"203.0.113.7".to_owned()));
        assert!(ips(&kept).contains(&"127.0.0.1".to_owned()));
    }

    /// A request that goes direct is looked up once, also where it had to be
    /// judged before as it is for the proxy's name.
    #[tokio::test]
    async fn a_direct_request_uses_the_first_answer() {
        let (port, log) = serve(|_| IMG.into()).await;
        let names = TestNames::new(&[("nas.test", &["127.0.0.1"])]);
        for (name, ways) in [
            ("nas.test", names.direct()),
            ("proxy.test", names.behind_but(9, "proxy.test")),
        ] {
            let c = rest("http://127.0.0.1:9", ways);
            let url = format!("http://{name}:{port}/a.png");
            assert!(c.download(&url).await.is_ok());
            assert_eq!(names.asked(name), 1);
        }
        assert_eq!(log.lock().unwrap().len(), 2);
    }

    /// A server that takes the request and says nothing ends each anonymous
    /// download at the read timeout.
    #[tokio::test]
    async fn a_silent_server_ends_at_the_read_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let silent = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = listener.accept().await {
                held.push(s);
            }
        });
        let to = format!("http://127.0.0.1:{silent}/a.png");
        let target = to.clone();
        let (own, _) = serve(move |_| redirect(&target)).await;
        let config = RestConfig {
            read_timeout: Duration::from_millis(200),
            ..RestConfig::default()
        };
        let direct = || TestNames::default().direct();
        let of_own = rest_with(&format!("http://127.0.0.1:{own}"), direct(), config);
        let is_silent = rest_with(&format!("http://127.0.0.1:{silent}"), direct(), config);
        for (what, c, url) in [
            ("content", &of_own, to.as_str()),
            ("storage", &of_own, "/file-upload/f"),
            ("own", &is_silent, "/other"),
        ] {
            let r = tokio::time::timeout(Duration::from_secs(10), c.download(url)).await;
            let e = r.expect(what).unwrap_err();
            assert!(
                matches!(&e, Error::Http(h) if h.is_timeout()),
                "{what}: {e:?}"
            );
        }
    }

    /// Every hop of a message's redirect is held to the rules of the first
    /// address.
    #[tokio::test]
    async fn each_redirect_is_checked_as_the_first_address() {
        let (port, log) = serve(|head| match head.split(['?', ' ']).nth(2) {
            Some(to) if to.starts_with("http") => redirect(to),
            _ => IMG.into(),
        })
        .await;
        let names = TestNames::new(&[
            ("chat.test", &["203.0.113.9", "10.0.0.5"]),
            ("cdn.test", &["203.0.113.7"]),
            ("two.test", &["203.0.113.8"]),
            ("printer.test", &["10.0.0.7"]),
        ]);
        let c = rest("http://chat.test", names.behind(port));
        heard(&c, "10.0.0.5");
        let two = "http://cdn.test/a?http://two.test/b";
        assert!(c.download(two).await.is_ok());
        assert_eq!(log.lock().unwrap().len(), 2);
        for to in [
            "http://printer.test/x",
            "http://127.0.0.1/x",
            "http://chat.test:8080/x",
        ] {
            log.lock().unwrap().clear();
            let url = format!("http://cdn.test/a?{to}");
            assert!(is_refused(c.download(&url).await), "{to}");
            assert_eq!(log.lock().unwrap().len(), 1, "{to}");
        }
    }

    /// Without rules of its own a client goes by those of the process: here the
    /// environment's proxy, in a process of its own that has the variables.
    #[tokio::test]
    async fn the_environments_proxy_is_known() {
        const CHILD: &str = "RUSTKET_TEST_ENVIRONMENTS_PROXY";
        if std::env::var_os(CHILD).is_some() {
            let names = TestNames::new(&[
                ("proxy.test", &["127.0.0.1"]),
                ("cdn.test", &["203.0.113.7"]),
                ("printer.test", &["10.0.0.7"]),
            ]);
            let tls = crate::tls::TlsConfig::new().build().unwrap();
            let server = ServerUrl::parse("http://203.0.113.9").unwrap();
            let config = RestConfig::default();
            let c = RestClient::with_net(server, &tls, config, names.direct().0).unwrap();
            assert!(is_refused(c.download("http://printer.test/x").await));
            assert!(c.download("http://cdn.test/a.png").await.is_ok());
            // Rules without a proxy: the variable is not read again.
            let (own, log) = serve(|_| IMG.into()).await;
            names.set("direct.test", &["127.0.0.1"]);
            let c = rest(&format!("http://direct.test:{own}"), names.direct());
            let url = format!("http://direct.test:{own}/a.png");
            assert!(c.download(&url).await.is_ok());
            assert_eq!(first_lines(&log), ["GET /a.png HTTP/1.1"]);
            return;
        }
        let (port, log) = serve(|_| IMG.into()).await;
        let name = concat!(module_path!(), "::the_environments_proxy_is_known");
        let name = name.split_once("::").unwrap().1;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["--exact", name]).env(CHILD, "1");
        for var in ["ALL_PROXY", "HTTPS_PROXY", "HTTP_PROXY", "NO_PROXY"] {
            child.env_remove(var).env_remove(var.to_ascii_lowercase());
        }
        child.env("HTTP_PROXY", format!("http://proxy.test:{port}"));
        let out = tokio::task::spawn_blocking(move || child.output())
            .await
            .unwrap()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert_eq!(first_lines(&log), ["GET http://cdn.test/a.png HTTP/1.1"]);
    }
}
