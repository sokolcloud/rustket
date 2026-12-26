//! The exceptions of a proxy: which servers are reached without it.

use std::fmt;
use std::net::IpAddr;

use ipnet::IpNet;
use url::{Host, Url};

use crate::rest::destination::{is_localhost_name, normalize_host};

/// Most of a list that is read; what comes later counts for nothing.
const MAX_ENTRIES: usize = 1000;
const MAX_TEXT: usize = 64 * 1024;
/// A longer name is none of DNS; only `*` covers it.
const MAX_NAME: usize = 255;

/// The server of an address, as the rules see it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Server {
    /// `https` and `wss`; everything else counts as `http`.
    pub(super) secure: bool,
    ip: Option<IpAddr>,
    name: String,
    port: u16,
}

impl Server {
    pub(super) fn of(url: &Url) -> Self {
        let secure = matches!(url.scheme(), "https" | "wss");
        let ip = match url.host() {
            Some(Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => Some(IpAddr::V6(ip).to_canonical()),
            _ => None,
        };
        Self {
            secure,
            ip,
            name: match ip {
                Some(ip) => ip.to_string(),
                None => normalize_host(url.host_str().unwrap_or_default()),
            },
            port: url.port_or_known_default().unwrap_or_default(),
        }
    }

    /// Of this machine or its link: loopback, link-local, unspecified.
    pub(super) fn is_here(&self) -> bool {
        match self.ip {
            Some(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_link_local() || ip.is_unspecified(),
            Some(IpAddr::V6(ip)) => {
                ip.is_loopback() || ip.is_unicast_link_local() || ip.is_unspecified()
            }
            None => is_localhost_name(&self.name),
        }
    }
}

/// The exceptions of a proxy.
///
/// Entries are separated by commas, semicolons or white space: `*` (everything), `<local>` (a
/// name without a dot), an IP address or a network (`10.0.0.0/8`, `169.254/16`), a name (itself
/// and all below it, with or without a leading dot), or a pattern with `*` (`*.example.com`,
/// `10.*`; the whole name must fit). Each may have a scheme before it and a port behind it.
/// `192.168.` is `192.168.*`. Case and a final dot of a name do not count. What cannot be read or
/// can fit no server counts for nothing: a short address (`192.168.1`), a range with `-`, a name in
/// quotation marks. A list of only such entries equals an empty one. `<-loopback>`
/// lifts the rule that this machine's own servers are always reached directly.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Bypass {
    entries: Vec<Entry>,
    /// Those that `reversed` does not turn round.
    also: Vec<Entry>,
    lifts_loopback: bool,
    reversed: bool,
}

/// Says how many entries there are, not which.
impl fmt::Debug for Bypass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bypass")
            .field("entries", &(self.entries.len() + self.also.len()))
            .field("lifts_loopback", &self.lifts_loopback)
            .field("reversed", &self.reversed)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Entry {
    secure: Option<bool>,
    port: Option<u16>,
    what: What,
}

#[derive(Clone, PartialEq, Eq)]
enum What {
    All,
    /// `<local>`
    Dotless,
    Net(IpNet),
    Pattern(String),
    /// Without the leading dot.
    Name(String),
}

impl Bypass {
    /// Reads a list of exceptions.
    pub fn parse(text: &str) -> Self {
        let separates = |c: char| matches!(c, ',' | ';') || c.is_whitespace();
        let text = if text.len() > MAX_TEXT {
            let mut end = MAX_TEXT;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            // The last entry may be cut in two.
            let end = text[..end].rfind(separates).unwrap_or(0);
            &text[..end]
        } else {
            text
        };
        let mut found = Self::default();
        for word in text
            .split(separates)
            .filter(|w| !w.is_empty())
            .take(MAX_ENTRIES)
        {
            if word.eq_ignore_ascii_case("<-loopback>") {
                found.lifts_loopback = true;
            } else if let Some(entry) = Entry::parse(word) {
                found.entries.push(entry);
            }
        }
        found
    }

    /// The same list as the only servers that are reached through the proxy.
    pub fn reversed(mut self) -> Self {
        self.reversed = true;
        self
    }

    /// Adds the exceptions of `list`. They count as such also beside a reversed list.
    pub(super) fn and(mut self, list: &str) -> Self {
        let more = Self::parse(list);
        self.lifts_loopback |= more.lifts_loopback;
        self.also.extend(more.entries);
        self
    }

    /// Whether `server` is reached without the proxy.
    pub(super) fn covers(&self, server: &Server) -> bool {
        (!self.lifts_loopback && server.is_here())
            || self.also.iter().any(|e| e.covers(server))
            || self.entries.iter().any(|e| e.covers(server)) != self.reversed
    }
}

impl Entry {
    fn parse(word: &str) -> Option<Self> {
        let word = word.to_ascii_lowercase();
        let (secure, rest) = match word.split_once("://") {
            Some(("http" | "ws", rest)) => (Some(false), rest),
            Some(("https" | "wss", rest)) => (Some(true), rest),
            Some(_) => return None,
            None => (None, word.as_str()),
        };
        let rest = rest.strip_suffix('/').unwrap_or(rest);
        // Before the port: an IPv6 address has colons of its own.
        let (host, port) = if let Some(inner) = rest.strip_prefix('[') {
            let (ip, after) = inner.split_once(']')?;
            match after.strip_prefix(':') {
                Some(port) => (ip.to_owned(), Some(port)),
                None => (format!("{ip}{after}"), None),
            }
        } else if rest.matches(':').count() == 1 && !begins_an_ipv6_address(rest) {
            let (host, port) = rest.split_once(':')?;
            (host.to_owned(), Some(port))
        } else {
            (rest.to_owned(), None)
        };
        Some(Self {
            secure,
            port: port.map(str::parse).transpose().ok()?,
            what: What::parse(&host)?,
        })
    }

    fn covers(&self, server: &Server) -> bool {
        self.secure.is_none_or(|s| s == server.secure)
            && self.port.is_none_or(|p| p == server.port)
            && self.what.covers(server)
    }
}

impl What {
    fn parse(host: &str) -> Option<Self> {
        if host == "*" {
            return Some(Self::All);
        }
        if host == "<local>" {
            return Some(Self::Dotless);
        }
        if let Some(net) = net(host) {
            return Some(Self::Net(net));
        }
        let host = match host.strip_suffix('.') {
            Some(start) if begins_an_address(start) => {
                return Some(Self::Pattern(format!("{host}*")));
            }
            start => start.unwrap_or(host),
        };
        if is_a_range(host) {
            return None;
        }
        // An address has its name in the form of DNS.
        let what = match Host::parse(host.strip_prefix('.').unwrap_or(host)) {
            Ok(Host::Domain(name)) if !host.contains('*') => Self::Name(name),
            Ok(Host::Domain(pattern)) if !host.starts_with('.') => Self::Pattern(pattern),
            _ if host.contains('*') => Self::Pattern(host.to_owned()),
            _ => return None,
        };
        let sound = match &what {
            Self::Name(name) => is_a_name(name, ""),
            // Also of an IPv6 address.
            Self::Pattern(pattern) => is_a_name(pattern, "*:"),
            _ => true,
        };
        // As the dash of `10.0.0.1 - 10.0.0.20`.
        let sound = sound && host.contains(|c: char| c == '*' || c.is_alphanumeric());
        (sound && is_a_name(host, "*:%")).then_some(what)
    }

    fn covers(&self, server: &Server) -> bool {
        let name = server.name.as_str();
        match self {
            Self::All => true,
            _ if name.len() > MAX_NAME => false,
            Self::Dotless => server.ip.is_none() && !name.contains('.'),
            Self::Net(net) => server.ip.is_some_and(|ip| net.contains(&ip)),
            Self::Pattern(pattern) => fits(pattern, name),
            // Never the end of an address: a name does not end in a number.
            Self::Name(below) => name
                .strip_suffix(below.as_str())
                .is_some_and(|before| before.is_empty() || before.ends_with('.')),
        }
    }
}

/// One to three parts of an IPv4 address.
fn begins_an_address(text: &str) -> bool {
    text.split('.').count() < 4
        && text
            .split('.')
            .all(|part| part.parse::<u8>().is_ok_and(|n| n.to_string() == part))
}

/// Part of an IPv4 address and a range behind it: `10.0.0.1-20`, `10.0.1-5.*`. The end of a name
/// has a letter.
fn is_a_range(text: &str) -> bool {
    text.split_once('.').is_some_and(|(first, rest)| {
        begins_an_address(first)
            && rest.contains('-')
            && rest
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '*'))
    })
}

/// The first group of an IPv6 address and any others: `fd00:*`.
fn begins_an_ipv6_address(text: &str) -> bool {
    text.strip_suffix(":*").is_some_and(|group| {
        (1..=4).contains(&group.len()) && group.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

/// Whether every character of `text` may stand in a host's name, or is one of `also`: letters and
/// marks of any script, digits, `-`, `_` and the dots between the parts. `Url` takes more.
pub(super) fn is_a_name(text: &str, also: &str) -> bool {
    text.chars().all(|c| match c {
        '-' | '_' | '.' | '\u{3002}' => true,
        // Signs of Latin-1, but the letters and the Catalan dot among them.
        '\u{80}'..='\u{bf}' => matches!(c, 'ª' | 'µ' | '·' | 'º'),
        // Quotation marks, dashes and brackets; not the joiners inside of words.
        '\u{2010}'..='\u{206f}' | '\u{3001}'..='\u{3003}' | '\u{3008}'..='\u{301f}' => false,
        c if c.is_ascii() => c.is_ascii_alphanumeric() || also.contains(c),
        _ => true,
    })
}

/// An address or a network, also with the zeros at the end left out (`169.254/16`).
fn net(text: &str) -> Option<IpNet> {
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Some(IpNet::from(ip.to_canonical()));
    }
    let (ip, bits) = text.split_once('/')?;
    let dots = ip.matches('.').count();
    let zeros = if ip.contains(':') || dots > 3 {
        0
    } else {
        3 - dots
    };
    format!("{ip}{}/{bits}", ".0".repeat(zeros)).parse().ok()
}

/// Whether all of `name` fits `pattern`, whose `*` stand for any text.
fn fits(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let last = parts.next_back();
    let rest = parts.try_fold(name.strip_prefix(first), |rest, part| {
        Some(rest?.split_once(part).map(|(_, after)| after))
    });
    match (rest.flatten(), last) {
        (Some(rest), Some(last)) => rest.ends_with(last),
        (rest, _) => rest == Some(""),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn covers(list: &str, url: &str) -> bool {
        Bypass::parse(list).covers(&Server::of(&Url::parse(url).unwrap()))
    }

    #[test]
    fn exceptions() {
        for (list, direct, through) in [
            ("*", &["http://a.test", "https://10.0.0.1"][..], &[][..]),
            ("", &[], &["http://a.test", "http://10.0.0.1"]),
            (
                "a.test",
                &[
                    "http://a.test",
                    "https://b.a.test:99",
                    "wss://A.Test.",
                    "ws://c.b.a.test",
                ],
                &["http://ba.test", "http://a.test.org", "http://test"],
            ),
            (
                ".A.test.",
                &["http://a.test", "http://b.a.test"],
                &["http://ba.test"],
            ),
            (
                "*.a.test",
                &["http://b.a.test", "http://c.b.a.test"],
                &["http://a.test", "http://b.a.test.org"],
            ),
            (
                "10.*",
                &["http://10.1.2.3", "http://10.test"],
                &["http://110.1.2.3"],
            ),
            (
                "chat*.a.*",
                &["http://chat7.a.b", "http://chat.a.a.test"],
                &["http://my-chat.a.b", "http://chat.b.a"],
            ),
            (
                "<local>",
                &["http://intranet", "https://intranet.:8443"],
                &[
                    "http://intranet.test",
                    "http://10.0.0.1",
                    "http://[2001:db8::1]",
                ],
            ),
            (
                "10.0.0.0/8, 192.168.7.9",
                &[
                    "http://10.255.0.1",
                    "https://192.168.7.9:8443",
                    "http://[::ffff:10.0.0.1]",
                ],
                &["http://11.0.0.1", "http://192.168.7.10", "http://10.test"],
            ),
            (
                "172.16/12",
                &["http://172.31.0.1"],
                &["http://172.32.0.1", "http://172.16.test"],
            ),
            ("10/8", &["http://10.9.9.9"], &["http://11.0.0.1"]),
            (
                "2001:DB8::/32",
                &["http://[2001:db8:1::1]"],
                &["http://[2001:db9::1]"],
            ),
            (
                "[2001:db8::]/32",
                &["http://[2001:db8:1::1]:81"],
                &["http://[2001:db9::1]"],
            ),
            (
                "[2001:db8::1]:8443",
                &["https://[2001:db8::1]:8443"],
                &["https://[2001:db8::1]", "https://[2001:db8::2]:8443"],
            ),
            (
                "2001:db8::1",
                &["https://[2001:db8::1]:8443"],
                &["https://[2001:db8::2]"],
            ),
            (
                "a.test:443 10.0.0.1:80",
                &["https://a.test", "wss://b.a.test", "http://10.0.0.1"],
                &["http://a.test", "https://10.0.0.1"],
            ),
            (
                "https://a.test/;HTTP://*.b.test:81",
                &["https://a.test", "wss://a.test", "ws://x.b.test:81"],
                &["http://a.test", "http://x.b.test", "https://x.b.test:81"],
            ),
            (
                "bücher.test",
                &["https://www.bücher.test"],
                &["http://b.test"],
            ),
            (
                "*.BÜCHER.test. chat-*.ü.test",
                &["https://www.bücher.test", "http://chat-1.ü.test"],
                &["http://bücher.test", "http://www.b.test"],
            ),
            (
                "fd00:*",
                &["http://[fd00::1]", "https://[fd00:1::2]:8443"],
                &["http://[fd01::1]", "http://fd00", "http://10.0.0.1"],
            ),
            ("1 0.1", &[], &["http://10.0.0.1"]),
            (
                "192.168., 10.1.2.:81",
                &["http://192.168.7.9", "http://10.1.2.3:81"],
                &[
                    "http://192.169.0.1",
                    "http://10.1.2.3",
                    "http://10.1.20.3:81",
                ],
            ),
            (
                "my_host.test, सर्वर.test, 2001:db8:*",
                &[
                    "http://my_host.test",
                    "http://सर्वर.test",
                    "http://[2001:db8::1]",
                ],
                &["http://host.test"],
            ),
            (
                "ws://a.test wss://b.test",
                &["http://a.test", "ws://a.test", "https://b.test"],
                &["https://a.test", "http://b.test"],
            ),
            // Entries that cannot be read, among one that can.
            (
                "ftp://a.test, a.test:x, a/b, [::1, ::1::, 10.0.0.0/99, 1.2.3.4.5/8, ., :80, b.test",
                &["http://b.test"],
                &[
                    "http://a.test",
                    "http://10.0.0.1",
                    "http://1.2.3.4",
                    "http://a",
                ],
            ),
        ] {
            for url in direct {
                assert!(covers(list, url), "{list:?} covers {url}");
            }
            for url in through {
                assert!(!covers(list, url), "{list:?} does not cover {url}");
            }
        }
    }

    /// Who shows the list can tell them from the others.
    #[test]
    fn what_can_fit_nothing_counts_for_nothing() {
        for word in [
            "192.168.1",
            "192.168.1:80",
            "a.test:*",
            "chat:*",
            "https://192.168.1",
            "8080",
            "10.0.0.0-10.0.0.255",
            "10.0.0.1-20",
            "192.168.1.0-24",
            "192.168.1.0-24:80",
            "10.0.1-20",
            "10.0.1-5.*",
            "10.0.0.1.5",
            "300.",
            "010.",
            "a.1",
            "\"a.test\"",
            "'a.test'",
            "“a.test”",
            "„a.test“",
            "«a.test»",
            "「a.test」",
            "\"*.a.test\"",
            "(a.test)",
            "a.test、b.test",
            "a=b.test",
            "%22a.test%22",
            "!a.test",
            "-",
            "--",
            "_",
            "-:80",
            "https://-",
        ] {
            assert!(Bypass::parse(word) == Bypass::default(), "{word}");
        }
        for word in [
            "192.168.",
            "192.168.1.*",
            "*.a.test",
            "a.test",
            "10.0.0.1",
            "10-20",
            "1.2-3.a.test",
            "10-0-0-1.*",
            "*.*",
            "सर्वर",
        ] {
            assert!(Bypass::parse(word) != Bypass::default(), "{word}");
        }
        assert!(Bypass::parse("192.168.") == Bypass::parse("192.168.*"));
    }

    #[test]
    fn this_machine_is_reached_directly() {
        for url in [
            "http://localhost:3000",
            "https://LOCALHOST.",
            "ws://chat.localhost",
            "http://127.0.0.1",
            "http://127.9.9.9",
            "http://0.0.0.0:3000",
            "http://169.254.7.7",
            "http://[::1]",
            "http://[::]",
            "http://[fe80::1]",
            "http://[::ffff:127.0.0.1]",
        ] {
            assert!(covers("", url), "{url}");
            assert!(covers("a.test", url), "{url}");
            assert!(!covers("a.test <-LOOPBACK>", url), "{url}");
        }
        assert!(covers("<-loopback>,127.0.0.1", "http://127.0.0.1"));
        for url in [
            "http://localhost.test",
            "http://10.0.0.1",
            "http://192.168.0.1",
            "http://[fd00::1]",
        ] {
            assert!(!covers("", url), "{url}");
        }
    }

    #[test]
    fn a_reversed_list_names_what_goes_through() {
        let list = Bypass::parse("a.test").reversed();
        let covers = |url| list.covers(&Server::of(&Url::parse(url).unwrap()));
        assert!(!covers("http://b.a.test"));
        assert!(covers("http://c.test"));
        assert!(covers("http://localhost"));

        let list = list.clone().and("x.a.test");
        let covers = |url| list.covers(&Server::of(&Url::parse(url).unwrap()));
        assert!(covers("http://x.a.test"));
        assert!(!covers("http://b.a.test"));
        assert!(covers("http://c.test"));
    }

    #[test]
    fn a_list_is_read_up_to_its_limits() {
        let mut list = "x.test,".repeat(MAX_ENTRIES - 1);
        list.push_str("in.test,out.test");
        assert!(covers(&list, "http://in.test"));
        assert!(!covers(&list, "http://out.test"));

        // The entry over the end is not taken for a shorter one.
        let mut list = " ".repeat(MAX_TEXT - "a.b,b.test".len());
        list.push_str("a.b,b.testing");
        assert!(covers(&list, "http://a.b"));
        assert!(!covers(&list, "http://b.test"));
        // The end is inside of a letter of three bytes.
        assert!(!covers(&"€".repeat(MAX_TEXT), "http://a.test"));

        let long = format!("http://{}a.test", "a".repeat(MAX_NAME));
        assert!(!covers("*a*a*a*.test", &long));
        assert!(covers("*", &long));
    }
}
