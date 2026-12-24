//! Servers on plain `http`: what is sent to them can be read on the way.

use rocketchat::ServerUrl;
use url::Host;

/// Whether `server` is a plain `http` address of another host than this
/// device: neither `localhost` (exactly that name), nor an address in
/// `127.0.0.0/8` (also IPv4-mapped), nor `::1`. The name is never resolved.
/// The phones' facade refuses the same addresses (`rustket-ffi`'s
/// `cleartext::check`).
pub fn insecure_url(server: &ServerUrl) -> bool {
    let loopback = match server.url().host() {
        Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        None => false,
    };
    !server.is_https() && !loopback
}

/// The `https` address of the host of a server [`insecure_url`] finds:
/// port 80 becomes the default one, another port stays. Any other server
/// comes back as it is.
pub fn https_url(server: ServerUrl) -> ServerUrl {
    if !insecure_url(&server) {
        return server;
    }
    // Port 80, the default of `http`, is not part of the address.
    match server.as_str().split_once("://") {
        Some((_, rest)) => ServerUrl::parse(&format!("https://{rest}")).unwrap_or(server),
        None => server,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn insecure_urls() {
        let insecure = |s: &str| insecure_url(&ServerUrl::parse(s).unwrap());
        for s in [
            "http://localhost:3000",
            "http://LOCALHOST",
            "http://localhost.",
            "http://127.0.0.1",
            "http://127.0.0.2/",
            "http://2130706433",
            "http://0x7f.1",
            "http://[::1]:3000",
            "http://[0:0:0:0:0:0:0:1]",
            "http://[::ffff:127.0.0.1]",
            "https://chat.example.org",
            "https://192.168.1.10:3000",
            "chat.example.org:3000",
        ] {
            assert!(!insecure(s), "{s}");
        }
        for s in [
            "http://chat.example.org",
            "HTTP://chat.example.org:443",
            "http://localhost.example.org",
            "http://localhost.localdomain",
            "http://foo.localhost",
            "http://notlocalhost",
            "http://127.0.0.1.example.net",
            "http://128.0.0.1",
            "http://10.0.2.2:3000",
            "http://192.168.1.10",
            "http://0.0.0.0",
            "http://[::]",
            "http://[::2]",
            "http://[::ffff:10.0.0.1]",
            "http://[fe80::1]",
        ] {
            assert!(insecure(s), "{s}");
        }
    }
}
