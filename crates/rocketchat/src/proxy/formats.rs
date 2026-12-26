//! The proxy settings of Windows, macOS, KDE and GNOME, read from the texts the systems keep
//! them in. All of them are compiled everywhere, so that their tests run on every system.

use std::collections::HashMap;

use meteor_ddp::{Proxy, ProxyFailure, ProxyScheme};

use super::bypass::Bypass;
use super::rules::{Found, MAX_VALUE, Slot, parse_address, slot};

/// A host and a port that stand apart; the host may have a scheme and a port of its own.
fn apart(scheme: &str, host: &str, port: Option<u16>) -> Slot {
    let host = host.trim();
    if host.is_empty() {
        return None;
    }
    let address = if host.contains("://") {
        host.to_owned()
    } else if host.matches(':').count() > 1 && !host.contains('[') {
        format!("{scheme}://[{host}]")
    } else {
        format!("{scheme}://{host}")
    };
    Some(parse_address(&address).map(|mut proxy| {
        proxy.port = port.unwrap_or(proxy.port);
        proxy
    }))
}

/// The user's (or the machine's) `Internet Settings`: `ProxyEnable`, `ProxyServer` (`host:port`, or
/// `http=…;https=…;socks=…`), `ProxyOverride` and `AutoConfigURL`.
pub(super) fn windows(enabled: bool, server: &str, exceptions: &str, script: &str) -> Found {
    let mut found = Found {
        automatic: !script.trim().is_empty(),
        ..Found::default()
    };
    if !enabled || server.len() > MAX_VALUE {
        return found;
    }
    found.bypass = Bypass::parse(exceptions);
    let words = || {
        server
            .split(|c: char| c == ';' || c.is_whitespace())
            .filter(|w| !w.is_empty())
    };
    if !server.contains('=') {
        // One for all.
        found.http = words().next().and_then(slot);
        found.https = found.http.clone();
        return found;
    }
    for (kind, address) in words().filter_map(|w| w.split_once('=')) {
        match kind.to_ascii_lowercase().as_str() {
            "http" => found.http = slot(address),
            "https" => found.https = slot(address),
            // Without a scheme it is SOCKS4.
            "socks" => {
                let socks5 = |p: &Proxy| p.scheme == ProxyScheme::Socks5;
                found.socks =
                    slot(address).map(|s| s.ok().filter(socks5).ok_or(ProxyFailure::Unusable));
            }
            _ => {}
        }
    }
    found
}

/// The dictionary of `SCDynamicStoreCopyProxies` as an XML property list. `None` when it is none.
/// macOS gives nothing both without settings and after an error: that is believed the second time
/// in a row (`silent`: the last time was one).
pub(super) fn macos(xml: Option<&str>, silent: &mut bool) -> Option<Found> {
    let again = std::mem::replace(silent, xml.is_none());
    let Some(xml) = xml else {
        return again.then(Found::default);
    };
    let (mut values, mut exceptions) = (HashMap::new(), String::new());
    let (mut depth, mut key, mut rest) = (0_usize, String::new(), xml);
    while let Some((text, after)) = rest.split_once('<') {
        let (tag, after) = after.split_once('>')?;
        rest = after;
        match (tag.trim(), depth) {
            ("dict" | "array", _) => depth += 1,
            ("/dict" | "/array", _) => depth = depth.checked_sub(1)?,
            // Deeper ones are the settings of single network services.
            ("/key", 1) => key = plain(text),
            ("/string" | "/integer", 1) => {
                values.insert(std::mem::take(&mut key), plain(text));
            }
            ("/string", 2) if key == "ExceptionsList" => {
                exceptions.push_str(&plain(text));
                exceptions.push('\n');
            }
            _ => {}
        }
    }
    if depth != 0 || !xml.contains("<plist") {
        return None;
    }
    let value = |name: &str| values.get(name).map_or("", String::as_str);
    let on = |name: &str| value(name).parse::<i64>().is_ok_and(|n| n != 0);
    let entry = |kind: &str, scheme| {
        if !on(&format!("{kind}Enable")) {
            return None;
        }
        let port = value(&format!("{kind}Port")).parse().ok();
        apart(
            scheme,
            value(&format!("{kind}Proxy")),
            port.filter(|p| *p != 0),
        )
    };
    if on("ExcludeSimpleHostnames") {
        exceptions.push_str("<local>");
    }
    Some(Found {
        http: entry("HTTP", "http"),
        https: entry("HTTPS", "http"),
        socks: entry("SOCKS", "socks5"),
        bypass: Bypass::parse(&exceptions),
        automatic: on("ProxyAutoConfigEnable") || on("ProxyAutoDiscoveryEnable"),
    })
}

/// The text of an XML element.
fn plain(text: &str) -> String {
    text.trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// `kioslaverc`. `variable` gives the environment's, whose names stand in the file when it says
/// so.
pub(super) fn kde(file: &str, variable: impl Fn(&str) -> Option<String>) -> Found {
    let (mut inside, mut values) = (false, HashMap::new());
    for line in file.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line.starts_with("[Proxy Settings]");
        } else if inside && let Some((key, value)) = line.split_once('=') {
            // `key[$e]`: how the file is to be read, not a part of the name.
            let key = key.split('[').next().unwrap_or(key).trim();
            values.insert(key, value.trim());
        }
    }
    let value = |name: &str| values.get(name).copied().unwrap_or_default();
    let named = match value("ProxyType") {
        "1" => false,
        "2" | "3" => {
            return Found {
                automatic: true,
                ..Found::default()
            };
        }
        "4" => true,
        _ => return Found::default(),
    };
    let text = |name: &str| match value(name) {
        "" => String::new(),
        name if named => variable(name).unwrap_or_default(),
        value => value.to_owned(),
    };
    let entry = |name, scheme| {
        let text = text(name);
        // The port comes after a space, or after a colon.
        match text.trim().split_once(char::is_whitespace) {
            Some((host, port)) => match port.trim().parse() {
                Ok(0) | Err(_) => Some(Err(ProxyFailure::Unusable)),
                Ok(port) => apart(scheme, host.trim_end_matches('/'), Some(port)),
            },
            None => apart(scheme, &text, None),
        }
    };
    let bypass = Bypass::parse(&text("NoProxyFor"));
    Found {
        http: entry("httpProxy", "http"),
        https: entry("httpsProxy", "http"),
        socks: entry("socksProxy", "socks5"),
        bypass: if value("ReversedException").eq_ignore_ascii_case("true") {
            bypass.reversed()
        } else {
            bypass
        },
        automatic: false,
    }
}

/// The output of `gsettings list-recursively org.gnome.system.proxy`. `None` when the mode does
/// not stand in it.
pub(super) fn gnome(output: &str) -> Option<Found> {
    let values: HashMap<_, _> = output
        .lines()
        .filter_map(|line| {
            let (schema, rest) = line
                .strip_prefix("org.gnome.system.proxy")?
                .split_once(' ')?;
            let (key, value) = rest.split_once(' ')?;
            Some(((schema, key), value))
        })
        .collect();
    let text = |schema, key| {
        let value = values.get(&(schema, key)).copied().unwrap_or_default();
        texts(value).into_iter().next().unwrap_or_default()
    };
    match texts(values.get(&("", "mode"))?).first()?.as_str() {
        "manual" => {}
        mode => {
            return Some(Found {
                automatic: mode == "auto",
                ..Found::default()
            });
        }
    }
    let entry = |schema, scheme| {
        let port = values.get(&(schema, "port")).and_then(|p| p.parse().ok());
        match port {
            // On only with a host and a port.
            None | Some(0) => None,
            port => apart(scheme, &text(schema, "host"), port),
        }
    };
    let http = entry(".http", "http");
    let ignored = texts(
        values
            .get(&("", "ignore-hosts"))
            .copied()
            .unwrap_or_default(),
    );
    // GLib: `*.a.test` is `a.test` itself too.
    let below = |host: &str| host.starts_with('.') && !host.contains('*');
    let ignored: Vec<_> = ignored
        .iter()
        .map(|host| host.strip_prefix('*').filter(|h| below(h)).unwrap_or(host))
        .collect();
    Some(Found {
        // "If an http proxy is configured, but an https proxy is not, then the http proxy is
        // also used for https" (the schema).
        https: entry(".https", "http").or_else(|| http.clone()),
        http,
        socks: entry(".socks", "socks5"),
        bypass: Bypass::parse(&ignored.join("\n")),
        automatic: false,
    })
}

/// The strings of a GVariant text: `'a'`, `"it's"`, `['a', 'b']`.
fn texts(value: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut chars = value.chars();
    while let Some(quote) = chars.find(|c| matches!(c, '\'' | '"')) {
        let mut text = String::new();
        while let Some(c) = chars.next().filter(|c| *c != quote) {
            text.extend(if c == '\\' { chars.next() } else { Some(c) });
        }
        found.push(text);
    }
    found
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::bypass::Server;
    use super::*;

    /// http, https and socks as they were read: `-` for none, `!` for one that cannot be used.
    fn slots(found: &Found) -> [String; 3] {
        [&found.http, &found.https, &found.socks].map(|slot| match slot {
            None => "-".into(),
            Some(Err(_)) => "!".into(),
            Some(Ok(proxy)) => proxy.to_string(),
        })
    }

    #[test]
    fn windows_settings() {
        let read = |server: &str| windows(true, server, "", "");
        let p = "http://p.test:8080";
        for (server, expected) in [
            ("p.test:8080", [p, p, "-"]),
            ("http://p.test:8080", [p, p, "-"]),
            (
                "http=p.test:8080;https=q.test:81",
                [p, "http://q.test:81", "-"],
            ),
            ("HTTP=p.test:8080", [p, "-", "-"]),
            ("ftp=f.test:21;https=http://p.test:8080", ["-", p, "-"]),
            ("socks=s.test:1080", ["-", "-", "!"]),
            (
                "http=p.test:8080 socks=socks5://s.test",
                [p, "-", "socks5://s.test:1080"],
            ),
            ("socks=http://s.test", ["-", "-", "!"]),
            ("http=;https=;socks=", ["-", "-", "-"]),
            ("p.test:x", ["!", "!", "-"]),
            ("", ["-", "-", "-"]),
        ] {
            assert_eq!(slots(&read(server)), expected, "{server}");
        }
        let all = windows(
            false,
            "p.test:8080",
            "*.a.test;<local>",
            "http://pac.test/x.pac",
        );
        assert_eq!(slots(&all), ["-", "-", "-"]);
        assert!(all.automatic);
        let all = windows(true, "p.test", "*.a.test;10.*;<local>", " ");
        assert!(all.bypass == Bypass::parse("*.a.test 10.* <local>"));
        assert!(!all.automatic);
    }

    /// As `plutil` writes such a dictionary, with the settings of one network service in it.
    const MACOS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>ExceptionsList</key>
	<array>
		<string>*.local</string>
		<string>169.254/16</string>
		<string>&lt;local&gt;</string>
	</array>
	<key>ExcludeSimpleHostnames</key>
	<integer>1</integer>
	<key>FTPPassive</key>
	<integer>1</integer>
	<key>HTTPEnable</key>
	<integer>1</integer>
	<key>HTTPPort</key>
	<integer>3128</integer>
	<key>HTTPProxy</key>
	<string>p.test</string>
	<key>HTTPSEnable</key>
	<integer>0</integer>
	<key>HTTPSProxy</key>
	<string>off.test</string>
	<key>SOCKSEnable</key>
	<integer>1</integer>
	<key>SOCKSProxy</key>
	<string>2001:db8::1</string>
	<key>__SCOPED__</key>
	<dict>
		<key>en0</key>
		<dict>
			<key>ExceptionsList</key>
			<array>
				<string>scoped.test</string>
			</array>
			<key>HTTPProxy</key>
			<string>scoped.test</string>
			<key>HTTPSEnable</key>
			<integer>1</integer>
		</dict>
	</dict>
</dict>
</plist>
"#;

    #[test]
    fn macos_settings() {
        let read = |xml: &str| macos(Some(xml), &mut false);
        let found = read(MACOS).unwrap();
        assert_eq!(
            slots(&found),
            ["http://p.test:3128", "-", "socks5://[2001:db8::1]:1080"]
        );
        assert!(found.bypass == Bypass::parse("*.local 169.254/16 <local> <local>"));
        assert!(!found.automatic);

        for on in ["ProxyAutoConfigEnable", "ProxyAutoDiscoveryEnable"] {
            let script = MACOS.replace("FTPPassive", on);
            assert!(read(&script).unwrap().automatic);
        }
        let empty = "<plist version=\"1.0\"><dict/></plist>";
        assert_eq!(read(empty), Some(Found::default()));
        // Nothing at all is believed the second time in a row.
        let mut silent = false;
        for (xml, found) in [
            (None, None),
            (Some(empty), Some(Found::default())),
            (None, None),
            (None, Some(Found::default())),
            (None, Some(Found::default())),
            (Some(MACOS), read(MACOS)),
            (None, None),
        ] {
            assert_eq!(macos(xml, &mut silent), found);
        }
        for broken in ["", "x", "<plist><dict>", "<plist></dict>", "<plist"] {
            assert_eq!(read(broken), None, "{broken}");
        }
    }

    #[test]
    fn kde_settings() {
        let read = |lines: &str| {
            let file = format!(
                "AutoResume=false\nhttpProxy=not.test\n\n[Proxy Settings][$i]\n{lines}\n\
                 [Other]\nProxyType=2\nhttpsProxy=not.test\n"
            );
            kde(&file, |name| {
                let value = match name {
                    "MY_PROXY" => "env.test:9",
                    "MY_EXCEPTIONS" => "a.test",
                    _ => return None,
                };
                Some(value.into())
            })
        };
        let manual = "ProxyType=1\nhttpProxy=http://p.test 8080\nhttpsProxy[$e]=http://q.test:81/\n\
                      socksProxy=socks://s.test 1080\nNoProxyFor=a.test, .b.test";
        let found = read(manual);
        assert_eq!(
            slots(&found),
            [
                "http://p.test:8080",
                "http://q.test:81",
                "socks5://s.test:1080"
            ]
        );
        assert!(found.bypass == Bypass::parse("a.test .b.test"));
        let reversed = read(&format!("{manual}\nReversedException=true"));
        assert!(reversed.bypass == Bypass::parse("a.test .b.test").reversed());

        assert_eq!(
            slots(&read(
                "ProxyType=1\nhttpProxy=p.test 0\nhttpsProxy=p.test x\nsocksProxy="
            )),
            ["!", "!", "-"]
        );
        for kind in ["2", "3"] {
            let found = read(&format!("ProxyType={kind}\nhttpProxy=http://p.test 1"));
            assert!(found.automatic);
            assert_eq!(slots(&found), ["-", "-", "-"]);
        }
        let named =
            read("ProxyType=4\nhttpProxy=MY_PROXY\nhttpsProxy=NOT_SET\nNoProxyFor=MY_EXCEPTIONS");
        assert_eq!(slots(&named), ["http://env.test:9", "-", "-"]);
        assert!(named.bypass == Bypass::parse("a.test"));
        for none in ["ProxyType=0\nhttpProxy=http://p.test 1", "httpProxy=p.test"] {
            assert_eq!(read(none), Found::default());
        }
    }

    /// `gsettings` with these values in place of the defaults.
    fn gsettings(changes: &[(&str, &str)]) -> Option<Found> {
        let mut lines = vec![
            ("org.gnome.system.proxy autoconfig-url", "''"),
            (
                "org.gnome.system.proxy ignore-hosts",
                "['localhost', '127.0.0.0/8', '::1']",
            ),
            ("org.gnome.system.proxy mode", "'none'"),
            ("org.gnome.system.proxy use-same-proxy", "true"),
            ("org.gnome.system.proxy.ftp host", "''"),
            ("org.gnome.system.proxy.ftp port", "0"),
            ("org.gnome.system.proxy.http enabled", "false"),
            ("org.gnome.system.proxy.http host", "''"),
            ("org.gnome.system.proxy.http port", "8080"),
            ("org.gnome.system.proxy.https host", "''"),
            ("org.gnome.system.proxy.https port", "0"),
            ("org.gnome.system.proxy.socks host", "''"),
            ("org.gnome.system.proxy.socks port", "0"),
        ];
        for (key, value) in changes {
            let line = lines
                .iter_mut()
                .find(|(k, _)| k.strip_prefix("org.gnome.system.proxy") == Some(key))
                .unwrap();
            line.1 = value;
        }
        let text: String = lines.iter().map(|(k, v)| format!("{k} {v}\n")).collect();
        gnome(&text)
    }

    #[test]
    fn gnome_settings() {
        assert_eq!(gsettings(&[]), Some(Found::default()));
        let manual = (" mode", "'manual'");
        let found = gsettings(&[
            manual,
            (".http host", "'p.test'"),
            (".http port", "3128"),
            (".socks host", "'s.test'"),
            (".socks port", "1080"),
            (
                " ignore-hosts",
                "['localhost', \"it's\", '*.a.test', '*.b.*', '10.0.0.0/8']",
            ),
        ])
        .unwrap();
        // The proxy for http is the one for https too, before SOCKS.
        let p = "http://p.test:3128";
        assert_eq!(slots(&found), [p, p, "socks5://s.test:1080"]);
        assert!(found.bypass == Bypass::parse("localhost it's .a.test *.b.* 10.0.0.0/8"));
        let covers = |url| {
            found
                .bypass
                .covers(&Server::of(&url::Url::parse(url).unwrap()))
        };
        assert!(covers("http://a.test") && covers("http://x.a.test"));
        assert!(!covers("http://ba.test"));

        let found = gsettings(&[
            manual,
            (".http host", "'p.test'"),
            (".http port", "0"),
            (".https host", "'::1'"),
            (".https port", "443"),
            (" ignore-hosts", "@as []"),
        ])
        .unwrap();
        assert_eq!(slots(&found), ["-", "http://[::1]:443", "-"]);
        assert!(found.bypass == Bypass::default());

        let script = gsettings(&[(" mode", "'auto'"), (".http host", "'p.test'")]).unwrap();
        assert!(script.automatic);
        assert_eq!(slots(&script), ["-", "-", "-"]);

        assert_eq!(gnome(""), None);
        assert_eq!(gnome("No such schema\n"), None);
        assert_eq!(texts(r"'a\'b' , 'c\\', 'open"), ["a'b", "c\\", "open"]);
    }
}
