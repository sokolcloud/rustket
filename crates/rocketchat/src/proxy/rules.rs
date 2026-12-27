//! Which way an address goes, as fixed rules built from their inputs.

use std::fmt;
use std::net::Ipv4Addr;
use std::sync::Arc;

use meteor_ddp::{Connector, Proxy, ProxyFailure, ProxyScheme, Route, SignIn};
use percent_encoding::percent_decode_str;
use url::{Host, Url};

use super::bypass::{Bypass, Server, is_a_name};
use super::gate::{Via, addresses};

/// Longest text of an address or another single value that is read.
pub(super) const MAX_VALUE: usize = 64 * 1024;

/// What the person chose.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum Choice {
    /// The proxy of the environment, else of the system's settings.
    #[default]
    System,
    /// Every connection is direct.
    None,
    /// This proxy for everything.
    Manual {
        /// As typed ([`parse_address`]). One that cannot be used refuses every connection.
        address: String,
        /// The exceptions ([`Bypass::parse`]).
        bypass: String,
        /// Used unless it is [`SignIn::None`]; then the one inside `address`, if any.
        sign_in: SignIn,
    },
}

/// Never shows the address: a sign-in may stand in it.
impl fmt::Debug for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::System => "System",
            Self::None => "None",
            Self::Manual { .. } => "Manual(..)",
        })
    }
}

/// Where the rules come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The variables `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` name a proxy.
    Environment,
    /// The system's settings, also where they name none.
    System,
    /// Set by hand.
    Manual,
    /// No proxy, by choice.
    None,
}

/// What the system's settings have and this client does not follow. The connections it would be
/// for are direct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// A script or a search on the network decides (PAC, WPAD).
    Automatic,
    /// A proxy of another kind (SOCKS4), or an address that cannot be read.
    Entry,
}

/// The way of one address.
#[derive(Debug, Clone)]
pub enum Entry {
    /// No proxy.
    Direct,
    /// There is to be a proxy, and its address cannot be used: no connection.
    Unusable,
    /// Through this proxy.
    Via(Arc<Via>),
}

impl Entry {
    /// Names the way: 0 is direct, `u64::MAX` none at all, else [`Via::id`].
    pub fn id(&self) -> u64 {
        match self {
            Self::Direct => 0,
            Self::Unusable => u64::MAX,
            Self::Via(via) => via.id(),
        }
    }

    /// Whether it leads through a proxy with a sign-in.
    pub(crate) fn signs_in(&self) -> bool {
        matches!(self, Self::Via(via) if via.has_sign_in())
    }
}

/// A proxy's address as found.
pub(super) type Slot = Option<Result<Proxy, ProxyFailure>>;

/// From an address; an empty one is none.
pub(super) fn slot(address: &str) -> Slot {
    (!address.trim().is_empty()).then(|| parse_address(address))
}

/// What the system's settings say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Found {
    pub(super) http: Slot,
    pub(super) https: Slot,
    /// Stands in for a missing entry of the two.
    pub(super) socks: Slot,
    pub(super) bypass: Bypass,
    /// A script or a search is switched on.
    pub(super) automatic: bool,
}

/// What the environment's variables say.
#[derive(Clone, Default)]
pub(super) struct Environment {
    http: Slot,
    https: Slot,
    no_proxy: String,
}

impl Environment {
    /// Upper case goes before lower case; an empty variable counts as none.
    pub(super) fn read(variable: impl Fn(&str) -> Option<String>) -> Self {
        let first = |name: &str| {
            [name.to_owned(), name.to_ascii_lowercase()]
                .iter()
                .find_map(|name| variable(name).filter(|v| !v.trim().is_empty()))
                .unwrap_or_default()
        };
        let all = slot(&first("ALL_PROXY"));
        Self {
            http: slot(&first("HTTP_PROXY")).or(all.clone()),
            https: slot(&first("HTTPS_PROXY")).or(all),
            no_proxy: first("NO_PROXY"),
        }
    }

    pub(super) fn of_process() -> Self {
        // What is no text costs only the entry it stands in: nothing has the mark of a lost letter.
        Self::read(|name| Some(std::env::var_os(name)?.to_string_lossy().into_owned()))
    }

    /// It names a proxy, so the system's settings do not count.
    pub(super) fn names_a_proxy(&self) -> bool {
        self.http.is_some() || self.https.is_some()
    }
}

/// Which way each address goes. Never changed once built; a clone shares the proxies and what
/// is known about their sign-ins.
///
/// `wss` goes the way of `https`, `ws` that of `http`. Loopback, link-local and unspecified
/// addresses are direct unless the exceptions have `<-loopback>`.
#[derive(Debug, Clone)]
pub struct Rules {
    http: Entry,
    https: Entry,
    bypass: Arc<Bypass>,
    origin: Origin,
    unsupported: Option<Unsupported>,
}

impl Rules {
    /// Everything direct.
    pub fn direct() -> Self {
        Self::of(&None, &None, Bypass::default(), Origin::None, None)
    }

    /// One proxy for everything but the exceptions; see [`Choice::Manual`].
    pub fn manual(address: &str, bypass: &str, sign_in: SignIn) -> Self {
        let mut slot = parse_address(address);
        if let Ok(proxy) = &mut slot
            && sign_in != SignIn::None
        {
            proxy.sign_in = sign_in;
        }
        let slot = Some(slot);
        Self::of(&slot, &slot, Bypass::parse(bypass), Origin::Manual, None)
    }

    /// The rules of the variables `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and `NO_PROXY`
    /// alone, asked for by name (upper case first).
    pub fn from_environment(variable: impl Fn(&str) -> Option<String>) -> Self {
        Self::system(&Environment::read(variable), &Found::default(), None)
    }

    /// A proxy that `before` has too is the same [`Via`].
    fn of(
        http: &Slot,
        https: &Slot,
        bypass: Bypass,
        origin: Origin,
        before: Option<&Self>,
    ) -> Self {
        let mut kept: Vec<_> = before.map_or(vec![], |b| vec![&b.http, &b.https]);
        let http = entry(http, &kept);
        kept.push(&http);
        let https = entry(https, &kept);
        Self {
            http,
            https,
            bypass: Arc::new(bypass),
            origin,
            unsupported: None,
        }
    }

    /// The environment, else what the system's settings say. A proxy that `before` has too
    /// is the same [`Via`].
    pub(super) fn system(environment: &Environment, found: &Found, before: Option<&Self>) -> Self {
        if environment.names_a_proxy() {
            let bypass = Bypass::parse(&environment.no_proxy);
            let (http, https) = (&environment.http, &environment.https);
            return Self::of(http, https, bypass, Origin::Environment, None);
        }
        let or_socks = |slot: &Slot| slot.clone().or_else(|| found.socks.clone());
        let (http, https) = (or_socks(&found.http), or_socks(&found.https));
        let bypass = found.bypass.clone().and(&environment.no_proxy);
        let mut rules = Self::of(&http, &https, bypass, Origin::System, before);
        rules.unsupported = found.automatic.then_some(Unsupported::Automatic);
        for entry in [&mut rules.http, &mut rules.https] {
            if let Entry::Unusable = entry {
                *entry = Entry::Direct;
                rules.unsupported = Some(Unsupported::Entry);
            }
        }
        rules
    }

    /// The way of `url`.
    pub fn entry(&self, url: &Url) -> &Entry {
        let server = Server::of(url);
        if self.bypass.covers(&server) {
            &Entry::Direct
        } else if server.secure {
            &self.https
        } else {
            &self.http
        }
    }

    /// The way of an `http` or `ws` address that is no exception.
    pub fn http(&self) -> &Entry {
        &self.http
    }

    /// The way of an `https` or `wss` address that is no exception.
    pub fn https(&self) -> &Entry {
        &self.https
    }

    /// Where these rules come from.
    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// What the system's settings have and these rules leave out.
    pub fn unsupported(&self) -> Option<Unsupported> {
        self.unsupported
    }

    /// The proxies of these rules, each once.
    pub fn vias(&self) -> impl Iterator<Item = &Arc<Via>> {
        let second = &self.https;
        let second = (second.id() != self.http.id()).then_some(second);
        std::iter::once(&self.http)
            .chain(second)
            .filter_map(|entry| match entry {
                Entry::Via(via) => Some(via),
                Entry::Direct | Entry::Unusable => None,
            })
    }

    /// For `reqwest::Proxy::custom`: the proxy's address for `url`, `None` for a direct
    /// connection. The sign-in stands in it while the proxy accepts it, so the result is a
    /// secret. Who sends has called [`Via::ready`] before; an address that may not go out at all
    /// leads to a port nobody can connect to, never past the proxy.
    pub fn address(&self, url: &Url) -> Option<Url> {
        match self.entry(url) {
            Entry::Direct => None,
            Entry::Via(via) => Some(via.address(url)),
            Entry::Unusable => Url::parse("http://127.0.0.1:0").ok(),
        }
    }

    /// The way of the WebSocket address `url`, for a [`meteor_ddp::ProxySource`]. Waits as
    /// [`Via::ready`] does, with the same `connector`.
    pub async fn route(
        &self,
        url: &Url,
        connector: Option<&Connector>,
    ) -> Result<Route, ProxyFailure> {
        match self.entry(url) {
            Entry::Direct => Ok(Route::direct()),
            Entry::Unusable => Err(ProxyFailure::Unusable),
            Entry::Via(via) => {
                let pass = via.ready(url, connector, false).await?;
                Ok(Route {
                    id: via.id(),
                    proxy: Some(pass.proxy()),
                    told: Some(Box::new(move |failure| pass.told(failure))),
                })
            }
        }
    }
}

/// The entry for `slot`, with the [`Via`] of one of `known` when it is the same proxy.
fn entry(slot: &Slot, known: &[&Entry]) -> Entry {
    let proxy = match slot {
        None => return Entry::Direct,
        Some(Err(_)) => return Entry::Unusable,
        Some(Ok(proxy)) => proxy,
    };
    let same = known.iter().find_map(|entry| match entry {
        Entry::Via(via) if via.is(proxy) => Some(Arc::clone(via)),
        _ => None,
    });
    same.or_else(|| Via::new(proxy.clone()))
        .map_or(Entry::Unusable, Entry::Via)
}

/// Reads a proxy's address: `[scheme://][user:password@]host[:port]`, the scheme `http` (also
/// when missing), `https`, `socks5`, `socks5h` or `socks`. A missing port is 80, 443 or 1080.
/// A path, a query and other schemes are refused, and so is a host that nobody means as one: a
/// number or a short IPv4 address (`8080`, `192.168.1`), a name with other characters than names
/// have (`,` or `=`). User name and password are percent-decoded; a
/// backslash in them stands for itself (`DOMAIN\user`).
/// The error says nothing of the text.
pub fn parse_address(text: &str) -> Result<Proxy, ProxyFailure> {
    read_address(text).ok_or(ProxyFailure::Unusable)
}

fn read_address(text: &str) -> Option<Proxy> {
    let text = text.trim();
    let bad = |c: char| c.is_whitespace() || c.is_control() || c == char::REPLACEMENT_CHARACTER;
    // `Url` drops line breaks.
    if text.len() > MAX_VALUE || text.contains(bad) {
        return None;
    }
    let (scheme, rest) = text.split_once("://").unwrap_or(("http", text));
    // `Url` takes a backslash for a slash.
    let (sign_in, host) = rest.rsplit_once('@').unwrap_or(("", rest));
    if host.contains('\\') || rest.starts_with('/') {
        return None;
    }
    let rest = format!("{}@{host}", sign_in.replace('\\', "%5C"));
    let (scheme, port) = match scheme.to_ascii_lowercase().as_str() {
        "http" => (ProxyScheme::Http, 80),
        "https" => (ProxyScheme::Https, 443),
        "socks5" | "socks5h" | "socks" => (ProxyScheme::Socks5, 1080),
        _ => return None,
    };
    // Always read as a web address, whose host is checked. `Url` hides the port that belongs to
    // its scheme, so a second one tells 80 from none.
    let url = Url::parse(&format!("http://{rest}")).ok()?;
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return None;
    }
    let port = url
        .port()
        .or_else(|| Url::parse(&format!("https://{rest}")).ok()?.port())
        .unwrap_or(port);
    let name = url.host_str()?;
    if port == 0 || name.len() > 255 || !means_a_host(host, name) {
        return None;
    }
    let decoded = |text| Some(percent_decode_str(text).decode_utf8().ok()?.into_owned());
    let (user, password) = (
        decoded(url.username())?,
        decoded(url.password().unwrap_or_default())?,
    );
    let proxy = Proxy {
        scheme,
        host: name.to_owned(),
        port,
        sign_in: if user.is_empty() && password.is_empty() {
            SignIn::None
        } else {
            SignIn::Basic { user, password }
        },
    };
    addresses(&proxy).map(|_| proxy)
}

/// Whether `typed`, a host with its port, is what `Url` made of it (`read`) and no accident.
fn means_a_host(typed: &str, read: &str) -> bool {
    if read.parse::<Ipv4Addr>().is_err() {
        return read.starts_with('[') || (is_a_name(typed, ":/%") && is_a_name(read, ""));
    }
    // `Url` also reads `8080` and `0xa.1` as IPv4. Below another name it leaves the parts alone.
    let (typed, _) = typed.split_once([':', '/']).unwrap_or((typed, ""));
    let below = format!("{}.x", typed.strip_suffix('.').unwrap_or(typed));
    matches!(Host::parse(&below), Ok(Host::Domain(name)) if name.strip_suffix(".x") == Some(read))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn way(rules: &Rules, url: &str) -> String {
        match rules.entry(&Url::parse(url).unwrap()) {
            Entry::Via(via) => via.to_string(),
            other => format!("{other:?}"),
        }
    }

    fn of(variables: &[(&str, &str)]) -> Rules {
        Rules::from_environment(|name| {
            let (_, value) = variables.iter().find(|(n, _)| *n == name)?;
            Some((*value).to_owned())
        })
    }

    #[test]
    fn addresses_of_proxies() {
        for (text, read) in [
            ("proxy.test", "http://proxy.test:80"),
            ("proxy.test:3128", "http://proxy.test:3128"),
            (" HTTP://Proxy.Test:3128/ ", "http://proxy.test:3128"),
            ("http://proxy.test:80", "http://proxy.test:80"),
            ("https://proxy.test", "https://proxy.test:443"),
            ("https://proxy.test:80", "https://proxy.test:80"),
            ("https://proxy.test:443", "https://proxy.test:443"),
            ("socks5://proxy.test", "socks5://proxy.test:1080"),
            ("socks5h://proxy.test:80", "socks5://proxy.test:80"),
            ("socks://proxy.test:443/", "socks5://proxy.test:443"),
            ("10.0.0.1:8080", "http://10.0.0.1:8080"),
            ("socks5://[2001:db8::1]:9", "socks5://[2001:db8::1]:9"),
            ("https://[::1]", "https://[::1]:443"),
            ("10.0.0.1.:8080/", "http://10.0.0.1:8080"),
            ("１０.0.0.1", "http://10.0.0.1:80"),
            ("my_proxy-1:8080", "http://my_proxy-1:8080"),
        ] {
            let proxy = parse_address(text).unwrap();
            assert_eq!(proxy.to_string(), read, "{text}");
            assert_eq!(proxy.sign_in, SignIn::None, "{text}");
        }
        // Letters of any script, with the marks and joiners that belong to them.
        for text in [
            "прокси.тест",
            "bücher.test",
            "l·l.test",
            "代理。测试",
            "พร็อกซี่.test",
            "प्रॉक्सी.test",
            "نامه\u{200c}ای.test",
        ] {
            let url = Url::parse(&format!("http://{text}")).unwrap();
            let proxy = parse_address(&format!("{text}:81")).unwrap();
            assert_eq!(Some(&*proxy.host), url.host_str(), "{text}");
        }
        for text in [
            "",
            " ",
            "http://",
            "http://proxy corp:80",
            "http://pro\nxy:80",
            "http://[::1:80",
            "::1",
            "http:///proxy.test",
            "http:\\\\proxy.test",
            "socks4://x",
            "socks4a://x",
            "ftp://x",
            "://x",
            "http://x:0",
            "http://x:99999",
            "http://x:y",
            "http://x/path",
            "http://x/?q",
            "http://x#f",
            "http://user:pa/ss@x",
            "http://%ff:x@proxy.test",
            "\u{fffd}",
            "http://ann:\u{fffd}@x",
            r"http://ann:x@pro\xy",
            "http:///ann@x",
            "8080",
            "http://8080",
            "192.168.1",
            "192.168.1:3128",
            "10.1:80",
            "0x0a.0.0.1",
            "010.0.0.1",
            "10.0.0.0x1",
            "167772161",
            "proxy.test,8080",
            "proxy.test;8080",
            "proxy.test，8080",
            "http=proxy.test:8080",
            "http=proxy.test:8080;https=proxy.test:8080",
            "\"proxy.test\"",
            "'proxy.test'",
            "“proxy.test”",
            "«proxy.test»",
            "proxy.test、b.test",
            "(proxy.test)",
            "*.proxy.test",
            "pro%2Cxy.test",
            "ann:x@proxy.test,8080",
        ] {
            assert_eq!(parse_address(text), Err(ProxyFailure::Unusable), "{text:?}");
        }
        assert!(parse_address(&"a".repeat(MAX_VALUE + 1)).is_err());
        // Fits here, and not in what reqwest reads once it is encoded.
        let long = format!("http://u:{}@x", "!".repeat(MAX_VALUE / 2));
        assert!(parse_address(&long).is_err());
    }

    #[test]
    fn a_sign_in_inside_an_address() {
        for (text, user, password) in [
            ("http://ann:secret@x", "ann", "secret"),
            ("ann:secret@x:1", "ann", "secret"),
            ("socks5://ann@x", "ann", ""),
            ("http://:only@x", "", "only"),
            ("http://a%40b:p%2541w%3A%2f@x", "a@b", "p%41w:/"),
            ("http://ann:p@ss@x", "ann", "p@ss"),
            ("http://ann:100%@x", "ann", "100%"),
            (r"http://DOMAIN\ann:p\w@x", r"DOMAIN\ann", r"p\w"),
            (r"DOMAIN\ann:p@w@x", r"DOMAIN\ann", "p@w"),
        ] {
            let proxy = parse_address(text).unwrap();
            let sign_in = SignIn::Basic {
                user: user.into(),
                password: password.into(),
            };
            assert!(proxy.sign_in == sign_in, "{text}");
        }
        assert!(parse_address("http://:@x").unwrap().sign_in == SignIn::None);
    }

    #[test]
    fn the_environment() {
        let rules = of(&[
            ("HTTP_PROXY", "plain.test:1"),
            ("https_proxy", "https://lower.test"),
            ("HTTPS_PROXY", " "),
            ("http_proxy", "not.test"),
            ("ALL_PROXY", "not.test"),
            ("NO_PROXY", "a.test, .b.test,10.0.0.0/8"),
            ("no_proxy", "*"),
        ]);
        assert_eq!(rules.origin(), Origin::Environment);
        for (url, to) in [
            ("http://x.test", "http://plain.test:1"),
            ("ws://x.test", "http://plain.test:1"),
            ("https://x.test", "https://lower.test:443"),
            ("wss://x.test:8443", "https://lower.test:443"),
            ("wss://a.test", "Direct"),
            ("ws://c.b.test", "Direct"),
            ("https://10.1.1.1", "Direct"),
            ("ws://localhost:3000", "Direct"),
            ("https://127.0.0.1", "Direct"),
        ] {
            assert_eq!(way(&rules, url), to, "{url}");
        }

        let all = of(&[
            ("all_proxy", "socks://s.test/"),
            ("NO_PROXY", "<-loopback>"),
        ]);
        for url in ["http://x.test", "wss://x.test", "ws://127.0.0.1"] {
            assert_eq!(way(&all, url), "socks5://s.test:1080");
        }
        // One proxy, so its sign-in is tried once.
        assert_eq!(all.vias().count(), 1);
        assert_eq!(rules.vias().count(), 2);

        // What is no text spoils its own entry only.
        let rules = of(&[
            ("ALL_PROXY", "p.test"),
            ("NO_PROXY", "a\u{fffd}.test,b.test"),
        ]);
        assert_eq!(way(&rules, "http://a.test"), "http://p.test:80");
        assert_eq!(way(&rules, "http://b.test"), "Direct");

        let none = of(&[("NO_PROXY", "a.test")]);
        assert_eq!(none.origin(), Origin::System);
        assert_eq!(way(&none, "https://x.test"), "Direct");
        assert_eq!(none.vias().count(), 0);
    }

    #[tokio::test]
    async fn an_address_that_cannot_be_used_refuses() {
        let url = |url| Url::parse(url).unwrap();
        for text in ["http://proxy corp:80", "http://[::1:80", "socks4://x"] {
            for rules in [
                of(&[("HTTPS_PROXY", text), ("NO_PROXY", "a.test")]),
                Rules::manual(text, "a.test", SignIn::None),
            ] {
                assert_eq!(way(&rules, "wss://x.test"), "Unusable");
                assert_eq!(way(&rules, "wss://a.test"), "Direct");
                assert_eq!(rules.https().id(), u64::MAX);
                let route = rules.route(&url("wss://x.test"), None).await;
                assert_eq!(route.unwrap_err(), ProxyFailure::Unusable);
                let dead = rules.address(&url("https://x.test")).unwrap();
                assert_eq!(dead.port(), Some(0));
                assert!(rules.address(&url("https://a.test")).is_none());
            }
        }
        let route = Rules::direct().route(&url("ws://x.test"), None).await;
        assert!(matches!(
            route,
            Ok(Route {
                id: 0,
                proxy: None,
                ..
            })
        ));
    }

    #[test]
    fn a_sign_in_beside_the_address_goes_first() {
        let sign_in = |user: &str| SignIn::Basic {
            user: user.into(),
            password: "x".into(),
        };
        let of = |address, sign_in| match Rules::manual(address, "", sign_in).http() {
            Entry::Via(via) => Arc::clone(via),
            other => panic!("{other:?}"),
        };
        let with = |user: &str| Proxy {
            sign_in: sign_in(user),
            ..parse_address("x.test").unwrap()
        };
        assert!(of("in:x@x.test", SignIn::None).is(&with("in")));
        assert!(of("in:x@x.test", sign_in("beside")).is(&with("beside")));
    }

    #[test]
    fn a_way_says_whether_it_signs_in() {
        let at = |text| Url::parse(text).unwrap();
        let sign_in = SignIn::Basic {
            user: "ann".into(),
            password: "x".into(),
        };
        let signed = Rules::manual("p.test", "a.test", sign_in);
        assert!(signed.entry(&at("https://x.test")).signs_in());
        assert!(!signed.entry(&at("https://a.test")).signs_in());
        let bare = Rules::manual("p.test", "", SignIn::None);
        assert!(!bare.entry(&at("https://x.test")).signs_in());
        assert!(!Rules::direct().entry(&at("https://x.test")).signs_in());
    }

    #[test]
    fn the_systems_settings() {
        let nothing = Environment::default();
        let of = |found: &Found| Rules::system(&nothing, found, None);

        let rules = of(&Found {
            https: slot("tls.test:1"),
            socks: slot("socks5://s.test"),
            bypass: Bypass::parse("a.test"),
            ..Found::default()
        });
        assert_eq!(way(&rules, "http://x.test"), "socks5://s.test:1080");
        assert_eq!(way(&rules, "wss://x.test"), "http://tls.test:1");
        assert_eq!(way(&rules, "wss://a.test"), "Direct");
        assert_eq!(
            (rules.origin(), rules.unsupported()),
            (Origin::System, None)
        );

        // What cannot be used is direct here, and said.
        let rules = of(&Found {
            http: slot("p.test"),
            socks: slot("socks4://s.test"),
            ..Found::default()
        });
        assert_eq!(way(&rules, "http://x.test"), "http://p.test:80");
        assert_eq!(way(&rules, "https://x.test"), "Direct");
        assert_eq!(rules.unsupported(), Some(Unsupported::Entry));
        let rules = of(&Found {
            automatic: true,
            ..Found::default()
        });
        assert_eq!(way(&rules, "https://x.test"), "Direct");
        assert_eq!(rules.unsupported(), Some(Unsupported::Automatic));

        // `NO_PROXY` alone joins the system's exceptions.
        let found = Found {
            http: slot("p.test"),
            https: slot("p.test"),
            bypass: Bypass::parse("a.test"),
            ..Found::default()
        };
        let no_proxy = Environment::read(|n| (n == "NO_PROXY").then(|| "b.test".into()));
        let rules = Rules::system(&no_proxy, &found, None);
        assert_eq!(way(&rules, "http://a.test"), "Direct");
        assert_eq!(way(&rules, "http://b.test"), "Direct");
        assert_eq!(way(&rules, "http://c.test"), "http://p.test:80");

        // The same proxy stays the same; another sign-in makes another.
        let before = rules.http().id();
        let again = Rules::system(&nothing, &found, Some(&rules));
        assert_eq!((again.http().id(), again.https().id()), (before, before));
        assert_eq!(rules.https().id(), before, "one proxy for both");
        // Also one that only `https` had.
        let only = |http: &str, https: &str| Found {
            http: slot(http),
            https: slot(https),
            ..Found::default()
        };
        let first = Rules::system(&nothing, &only("", "q.test"), None);
        let next = Rules::system(&nothing, &only("q.test", ""), Some(&first));
        assert_eq!(next.http().id(), first.https().id());
        // `NO_PROXY` lifts the rule for this machine's servers here too.
        let lifts = Environment::read(|n| (n == "NO_PROXY").then(|| "<-loopback>".into()));
        let lifted = Rules::system(&lifts, &found, None);
        assert_eq!(way(&lifted, "http://127.0.0.1"), "http://p.test:80");
        let signed = Found {
            https: slot("u:p@p.test"),
            ..found
        };
        let again = Rules::system(&nothing, &signed, Some(&rules));
        assert_eq!(again.http().id(), before);
        assert_ne!(again.https().id(), before);
    }

    #[test]
    fn a_sign_in_is_never_written() {
        let address = "http://odd%20user:pa%25ss%22wrd@proxy.test:3128";
        let sign_in = SignIn::Basic {
            user: "odd user".into(),
            password: "pa%ss\"wrd".into(),
        };
        let choice = Choice::Manual {
            address: address.into(),
            bypass: String::new(),
            sign_in: sign_in.clone(),
        };
        let rules = Rules::manual("proxy.test:3128", "", sign_in);
        let environment = of(&[("ALL_PROXY", address)]);
        let unusable = parse_address("http://odd user:pa%ss\"wrd@").unwrap_err();
        let found = slot(address);
        let mut all = format!(
            "{choice:?} {rules:?} {rules:#?} {environment:?} {unusable:?} {unusable} {found:?}"
        );
        for via in rules.vias().chain(environment.vias()) {
            all.push_str(&format!("{via} {via:?} {:?} {}", via.proxy(), via.proxy()));
        }
        assert!(all.contains("proxy.test:3128"));
        for secret in ["odd", "user:", "ss%22", "wrd", "b2Rk"] {
            assert!(!all.contains(secret), "{secret} in {all}");
        }
    }
}
