#![allow(clippy::unwrap_used)]

use super::*;

#[track_caller]
fn names(cases: &[(&str, &str, &str)]) {
    for (label, address, host) in cases {
        let named = named_host(label, address, &Home::default());
        assert_eq!(named.as_deref(), Some(*host), "{label:?} for {address}");
    }
}

#[track_caller]
fn says_nothing(cases: &[(&str, &str)]) {
    for (label, address) in cases {
        assert_eq!(
            named_host(label, address, &Home::default()),
            None,
            "{label:?} for {address}"
        );
    }
}

const REAL: &str = "https://real.example/x";

#[test]
fn deceptive_links_show_their_host() {
    // A word that reads as an address, whatever stands around it.
    for label in [
        "github.com",
        "https://github.com/x",
        "http://intranet/x",
        "HTTPS://GitHub.com",
        "github.com.",
        "(github.com)",
        "«github.com»",
        "\u{201C}github.com\u{201D}!",
        "*github.com*",
        "see github.com",
        "docs at https://github.com/a?b=c for you",
        "real.example or github.com",
        "\u{1F512}github.com",
        "\u{1F512} https://github.com",
        "请看github.com",
        "看github.com。谢谢",
        "go→github.com",
        "github.com/real.example",
        "github.com|x",
        "github.com-login",
        "github.com%2Flogin",
        "github.com:443",
        "real.example.github.com",
        "192.168.1.1",
        "README.md",
        "main.rs",
        "@github.com",
        "a=github.com",
    ] {
        names(&[(label, REAL, "real.example")]);
    }
    // Signs that look like those of an address, and what is not seen.
    for label in [
        "github\u{3002}com",
        "github\u{FF0E}com",
        "github\u{2024}com",
        "github\u{FF61}com",
        "github\u{06D4}com",
        "https:\u{2044}\u{2044}github.com",
        "https:\u{2215}\u{2215}intranet",
        "https\u{A789}//intranet",
        "https\u{FF1A}\u{FF0F}\u{FF0F}intranet",
        "https:\\\\intranet",
        "ｇｉｔｈｕｂ.com",
        "\u{200B}github.com",
        "git\u{200B}hub.com",
        "git\u{00AD}hub\u{2060}.com",
        "github\u{200A}.com",
        "github.\u{202F}com",
        "github\u{FE0F}.com",
        "github\u{0332}.com",
        "\u{202E}github.com",
        "github\u{200F}.com",
        "\u{3164}github.com",
        "gіthub.com",
        "github\u{FFF0}.com",
        "git\u{E0080}hub.com",
        "github.\u{E01F0}com",
        "github\u{B7}com",
        "github\u{2027}com",
        "github\u{30FB}com",
    ] {
        names(&[(label, REAL, "real.example")]);
    }
}

#[test]
fn an_ordinary_label_names_no_host() {
    for label in [
        "docs",
        "the plan",
        "click here",
        "документация",
        "нажми. Дальше",
        "и т.д.",
        "e.g. this",
        "etc...",
        "wait…",
        "yes/no",
        "24/7",
        "24.12.2026",
        "12:30",
        "v0.5.4",
        "1.2.3",
        "1.2.3-beta.4",
        "$1.50",
        "+7 495 123-45-67",
        "+7.495.123.45.67",
        "#123",
        "@alice",
        "@here",
        "a@b",
        "report.pdf",
        "Node.js",
        "photo 1.png",
        "archive.tar.gz",
        "app.log",
        "docs/plan.docx",
        "点击这里。谢谢",
        "ดูเอกสาร",
        "לחץ כאן",
        "اضغط هنا",
        "J. R. R. Tolkien",
        "\u{1F44D}",
        "",
        " ",
        "://",
        "https://",
        "...",
        "col·lecció",
        "GitHub · docs",
        "点击，看这里（重要）",
    ] {
        says_nothing(&[(label, REAL)]);
    }
}

#[test]
fn a_label_that_names_its_own_host_stays_alone() {
    says_nothing(&[
        ("https://github.com/x", "https://github.com/x"),
        ("github.com", "https://github.com/x"),
        ("www.github.com", "https://github.com/x"),
        ("github.com", "https://www.github.com/x"),
        ("GitHub.com", "https://github.com/"),
        ("github.com.", "https://github.com/"),
        ("https://github.com", "http://github.com/x"),
        ("https://github.com/", "https://github.com"),
        ("(https://github.com/x)", "https://github.com/x"),
        ("https://github.com/x/…/z", "https://github.com/x/y/z"),
        ("https://github.com/x/yy…", "https://github.com/x/yyy/z"),
        ("github.com/x/yy...", "https://github.com/x/yyy/z?q=1"),
        ("(github.com/x/yy…)", "https://github.com/x/yyy"),
        ("github.com/x", "https://github.com/x/y"),
        ("github.com/x/", "https://github.com/x"),
        ("github.com/x.", "https://github.com/x"),
        ("a.example/?a=1", "https://a.example/?a=1&b=2"),
        ("a.example/A_(b)", "https://a.example/A_(b)"),
        ("IBM.com", "https://ibm.com/"),
        ("https://github.com/x...", "https://github.com/x/y/z"),
        ("https://github.com/x", "https://github.com/x?utm=1#a"),
        ("https://github.com/x#part", "https://github.com/x"),
        ("https://a.example/b/../c", "https://a.example/b/../c"),
        (
            "https://web.archive.org/web/https://github.com/x",
            "https://web.archive.org/web/https://github.com/x",
        ),
        (
            "https://a.example/?q=x|b.example",
            "https://a.example/?q=x|b.example",
        ),
        (
            "https://ru.wikipedia.org/wiki/Мир",
            "https://ru.wikipedia.org/wiki/%D0%9C%D0%B8%D1%80",
        ),
        (
            "https://a.example/wiki/A_(b)",
            "https://a.example/wiki/A_(b)",
        ),
        ("https://a.example/？x", "https://a.example/？x"),
        ("http://localhost:3000/a", "http://localhost:3000/a"),
        ("localhost:3000", "http://localhost:3000/a"),
        ("http://192.168.1.1/", "http://192.168.1.1/"),
        ("http://[::1]:3000/x", "http://[::1]:3000/x"),
        ("http://[::1]", "http://[::1]/"),
        ("bob@corp.example", "mailto:bob@corp.example"),
        ("Bob@Corp.example", "mailto:bob@corp.example?subject=hi"),
        ("mailto:bob@corp.example", "mailto:bob@corp.example"),
        ("mail us", "mailto:bob@corp.example"),
        // A name in another script, shown as it is.
        ("https://пример.рф/путь", "https://пример.рф/путь"),
        ("пример.рф", "https://xn--e1afmkfd.xn--p1ai/"),
        ("https://münchen.de", "https://münchen.de/"),
        ("https://例え.jp/x", "https://例え.jp/x"),
    ]);
}

#[test]
fn every_kind_of_link_names_the_host() {
    names(&[
        // A name that begins as another.
        (
            "ours.example",
            "https://ours.example.evil.example/",
            "ours.example.evil.example",
        ),
        (
            "https://ours.example",
            "https://ours.example.evil.example/",
            "ours.example.evil.example",
        ),
        // User info, in the address or in the label.
        (
            "https://ours.example/x",
            "https://ours.example@evil.example/x",
            "evil.example",
        ),
        (
            "https://ours.example@evil.example/x",
            "https://ours.example@evil.example/x",
            "evil.example",
        ),
        (
            "https://ours.example:443@evil.example",
            "https://evil.example",
            "evil.example",
        ),
        // Ports.
        (
            "https://ours.example:8443/",
            "https://ours.example/",
            "ours.example",
        ),
        (
            "https://ours.example/",
            "https://ours.example:8443/",
            "ours.example:8443",
        ),
        (
            "ours.example:8443",
            "https://ours.example:9000/",
            "ours.example:9000",
        ),
        // Another page of the same host.
        (
            "https://github.com/rust-lang/rust",
            "https://github.com/other/rust",
            "github.com/other/rust",
        ),
        (
            "github.com/rust-lang/rust",
            "https://github.com/evil/rust",
            "github.com/evil/rust",
        ),
        ("t.me/bank", "https://t.me/evil_bank", "t.me/evil_bank"),
        (
            "github.com/rustdesk",
            "https://github.com/rustdesk-evil",
            "github.com/rustdesk-evil",
        ),
        (
            "github.com/rust…",
            "https://github.com/evil/rust",
            "github.com/evil/rust",
        ),
        (
            "github.com/rust…/x",
            "https://github.com/rust/evil",
            "github.com/rust/evil",
        ),
        (
            "https://a.example/#/room/x",
            "https://a.example/#/room/evil",
            "a.example/#/room/evil",
        ),
        (
            "ours.example",
            "https://ours.example:8443/",
            "ours.example:8443",
        ),
        // The second address of a label.
        (
            "ours.example,b.example",
            "https://ours.example/",
            "ours.example",
        ),
        (
            "https://ours.example/a,b.example",
            "https://ours.example/a",
            "ours.example",
        ),
        ("Iinkedin.com", "https://iinkedin.com/", "iinkedin.com"),
        ("LinkedIn.com", "https://linkedin.com/", "linkedin.com"),
        // Mail.
        ("bob@corp.example", "https://evil.example", "evil.example"),
        (
            "bob@corp.example",
            "mailto:eve@evil.example",
            "evil.example",
        ),
        (
            "bob@corp.example",
            "mailto:bob@corp.example?bcc=eve@evil.example",
            "evil.example",
        ),
        (
            "bob@corp.example",
            "mailto:bob@corp.example,eve@evil.example",
            "evil.example",
        ),
        ("corp.example", "mailto:eve@evil.example", "evil.example"),
        ("bob@corp.example", "mailto:eve", "mailto"),
        // Names that look like others are given in their ASCII form.
        (
            "https://аррӏе.com/",
            "https://аррӏе.com/",
            "xn--80ak6aa92e.com",
        ),
        ("gіthub.com", "https://gіthub.com/", "xn--gthub-n2e.com"),
        ("https://paypaI.com/", "https://paypaI.com/", "paypai.com"),
        // A right-to-left letter turns the address it stands in.
        ("github.com שלום", "https://github.com/", "github.com"),
        (
            "https://github.com/א/x",
            "https://github.com/א/x",
            "github.com",
        ),
    ]);
}

#[test]
fn pieces_of_a_paragraph_are_read_together() {
    let link = |text, address| Piece {
        text,
        address: Some(address),
    };
    let plain = |text| Piece {
        text,
        address: None,
    };
    let evil = "https://evil.example/";
    let named = |pieces: &[Piece<'_>]| {
        let hints = hosts_to_name(pieces, &Home::default()).into_iter();
        hints.map(|h| (h.last, h.host)).collect::<Vec<_>>()
    };
    let host = |at: usize| vec![(at, "evil.example".to_owned())];
    // One label in several styles.
    assert_eq!(
        named(&[link("git", evil), link("hub.com", evil), plain(" x")]),
        host(1)
    );
    // Half of the address is plain text, or another link.
    assert_eq!(
        named(&[plain("https://git"), link("hub.com/x", evil)]),
        host(1)
    );
    assert_eq!(
        named(&[link("hub", evil), plain(".com/x and more")]),
        host(0)
    );
    let both = named(&[link("git", "https://a.example/"), link("hub.com", evil)]);
    assert_eq!(
        both,
        [(0, "a.example".to_owned()), (1, "evil.example".to_owned())]
    );
    let (bare, after) = ("https://github.com/x", "https://b.example");
    assert_eq!(named(&[link(bare, bare), link(after, after)]), []);
    assert_eq!(
        named(&[link(bare, bare), link(bare, bare), link(bare, bare)]),
        []
    );
    let tail = named(&[link(bare, bare), link(".bank.example", evil)]);
    // The first opens what it says, whatever goes on behind it.
    assert_eq!(tail, [(1, "evil.example".to_owned())]);
    // An address that only follows a label is not a part of it.
    assert_eq!(named(&[link("docs", evil), link(after, after)]), []);
    // A sentence that ends at a link is no address.
    assert_eq!(
        named(&[plain("Done."), link("here", evil), plain(".Then")]),
        []
    );
    assert_eq!(
        named(&[plain("see: "), link("docs", evil), plain(", or/and")]),
        []
    );
    let bare = "https://github.com/x";
    assert_eq!(
        named(&[plain("("), link(bare, bare), plain("). Next.")]),
        []
    );
    assert_eq!(
        named(&[
            link(bare, bare),
            plain(","),
            link("b.example", "https://b.example")
        ]),
        []
    );
}

#[test]
fn the_host_always_fits() {
    let long = format!("https://{}evil.example/", "a.".repeat(100));
    let host = named_host("github.com", &long, &Home::default()).unwrap();
    assert_eq!(host.chars().count(), HOST_CHARS);
    assert!(host.starts_with('…') && host.ends_with(".evil.example"));
    let page = format!("https://github.com/{}", "a/".repeat(1000));
    let named = named_host("https://github.com/x", &page, &Home::default()).unwrap();
    assert!(named.starts_with("github.com/a/") && named.ends_with('…'));
    assert!(named.chars().count() <= ADDRESS_CHARS + 1);
    let page = format!("{long}{}", "a/".repeat(1000));
    let named = named_host(&format!("{long}x"), &page, &Home::default()).unwrap();
    assert!(named.ends_with(".evil.example…"), "{named}");
    // A long label is no way around it.
    let label = format!("{}github.com", "word ".repeat(10_000));
    assert_eq!(
        named_host(&label, REAL, &Home::default()).as_deref(),
        Some("real.example")
    );
}

#[test]
fn a_link_is_written_as_its_address() {
    let link = Link::shown_as("github.com", REAL, &Home::default());
    assert_eq!(link.to_string(), REAL);
    assert_eq!(link.host(), Some("real.example"));
    assert_eq!(
        host_of("https://www.a.example:80/").as_deref(),
        Some("a.example:80")
    );
    assert_eq!(host_of("no address"), None);
    assert!(FILE_ENDINGS.is_sorted());
}

/// A word without a scheme, `www.`, a port or a path is a host only by a
/// domain that exists.
#[test]
fn a_word_with_dots_is_no_host() {
    no_places(&[
        "john.doe",
        "J.Smith",
        "os.path",
        "UserService.getUser()",
        "Version 2.0.beta",
        "Готово.Дальше",
        "и.о.директора",
        "a.example.beta",
        "bob@john.doe",
        "tool.deb",
        "Tool.AppImage",
        "x.xlsm",
        "x.ics",
        "x.diff",
        "x.service",
        "x.parquet",
        "x.pkg",
        "john.doe?",
        "chat.example.lcl",
    ]);
    for label in [
        "README.md",
        "main.rs",
        "chat.corp",
        "wiki.lan",
        "пример.рф",
        "xn--e1afmkfd.xn--p1ai",
        "www.john.doe",
        "john.doe:80",
        "john.doe/x",
        "https://john.doe",
        "10.0.0.1",
        "github.com-login",
        "GitHub.COM",
        "bob@wiki.local",
    ] {
        names(&[(label, REAL, "real.example")]);
    }
    let server = ServerUrl::parse("https://chat.acme.lcl/sub").unwrap();
    let home = Home::new(&server, Some("https://Talk.Site.go"));
    for (label, is_host) in [
        ("chat.acme.lcl", true),
        ("wiki.acme.lcl", true),
        ("other.lcl", true),
        // The ending of a file, but the server's own.
        ("wiki.site.go", true),
        ("main.go", false),
        ("john.doe", false),
    ] {
        assert_eq!(named_host(label, REAL, &home).is_some(), is_host, "{label}");
    }
    // An address is no name.
    let server = ServerUrl::parse("http://10.0.0.5:3000").unwrap();
    assert_eq!(named_host("2.0.5", REAL, &Home::new(&server, None)), None);
}

#[test]
fn the_list_of_domains_is_sorted() {
    assert!(DOMAIN_LIST.len() > 1400);
    assert!(DOMAIN_LIST.is_sorted() && INNER_DOMAINS.is_sorted());
    assert!(
        DOMAIN_LIST
            .iter()
            .all(|d| !d.is_empty() && *d == d.trim().to_ascii_lowercase())
    );
    for name in ["a.md", "a.rs", "a.com", "a.рф", "a.XN--P1AI"] {
        assert!(is_domain(name), "{name}");
    }
    assert!(!is_domain("a.doe"));
}

/// No label among `labels` names a place.
#[track_caller]
fn no_places(labels: &[&str]) {
    let cases: Vec<_> = labels.iter().map(|l| (*l, REAL)).collect();
    says_nothing(&cases);
}

/// Names that are what they look like.
#[test]
fn an_honest_name_stands_alone() {
    for (label, address) in [
        (
            "https://apiInternal.example.com/x",
            "https://apiInternal.example.com/x",
        ),
        ("https://рос-атом.ru", "https://рос-атом.ru"),
        ("bucurești.ro", "https://bucurești.ro"),
        ("Instagram.com", "https://instagram.com"),
        (
            "bob@corp.example",
            "mailto:bob@corp.example?subject=Hi%20there",
        ),
        ("o'brien@corp.example", "mailto:o'brien@corp.example"),
    ] {
        says_nothing(&[(label, address)]);
    }
    for (label, address, host) in [
        ("https://сосо.com", "https://сосо.com", "xn--n1aahb.com"),
        (
            "https://gооgle.com",
            "https://gооgle.com",
            "xn--ggle-55da.com",
        ),
        ("https://appIe.com", "https://appIe.com", "appie.com"),
    ] {
        names(&[(label, address, host)]);
    }
}

/// `line`: links as `[label](host)`, everything else plain; what has to be
/// named beside them.
#[track_caller]
fn line(line: &str, wanted: &[&str]) {
    let mut parts: Vec<(&str, Option<String>)> = Vec::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('[') {
        let (label, after) = after.split_once("](").unwrap();
        let (address, after) = after.split_once(')').unwrap();
        parts.push((before, None));
        parts.push((label, Some(address.to_owned())));
        rest = after;
    }
    parts.push((rest, None));
    let pieces = parts
        .iter()
        .filter(|p| !p.0.is_empty())
        .map(|(text, address)| Piece {
            text,
            address: address.as_deref(),
        });
    let hints = hosts_to_name(&pieces.collect::<Vec<_>>(), &Home::default());
    let hosts: Vec<&str> = hints.iter().map(|h| h.host.as_str()).collect();
    assert_eq!(hosts, wanted, "{line}");
}

/// What stands together without a space reads as one address.
#[test]
fn one_word_is_read_as_a_whole() {
    const E: &str = "evil.example";
    for (text, named) in [
        (
            "[bank.example/](https://bank.example)[login/confirm-your-account](https://evil.example/x)",
            vec![E],
        ),
        ("bank.example/[login](https://evil.example/x)", vec![E]),
        ("github.com[/login](https://evil.example/x)", vec![E]),
        (
            "https://bank.example/a,[login](https://evil.example/x)",
            vec![E],
        ),
        (
            "https://bank.example/a;[login](https://evil.example/x)",
            vec![E],
        ),
        (
            "https://bank.example/a([login](https://evil.example/x)",
            vec![E],
        ),
        (
            "https://bank.example/a$[login](https://evil.example/x)",
            vec![E],
        ),
        (
            "https://bank.example/a!'*[login](https://evil.example/x)",
            vec![E],
        ),
        (
            "https://bank.example/🔒[login](https://evil.example/x)",
            vec![E],
        ),
        (
            "https://bank.example,[login](https://evil.example/x)",
            vec![E],
        ),
        ("bank.example$[login](https://evil.example/x)", vec![E]),
        (
            "https://bank.example/«[login](https://evil.example/x)",
            vec![E],
        ),
        ("bank.example🔒[/login](https://evil.example/x)", vec![E]),
        ("[github](https://evil.example/x).com", vec![E]),
        ("[github](https://evil.example/x).io/a", vec![E]),
        (
            "[bank](https://evil.example/x).[example](https://evil2.example)",
            vec![E, "evil2.example"],
        ),
        ("https://[bank](https://evil.example/x)/a", vec![E]),
        (
            "https://github.com/[rust](https://github.com/evil)",
            vec!["github.com/evil"],
        ),
        ("https://github.com/[rust](https://github.com/rust)", vec![]),
        (
            "github.com/a[/b](https://evil.example/x)[/c](https://evil2.example)",
            vec![E, "evil2.example"],
        ),
        // Ordinary neighbours.
        ("Done.[here](https://evil.example/x).Then", vec![]),
        ("Готово.[Дальше](https://evil.example/x)", vec![]),
        ("[docs](https://evil.example/x).It works", vec![]),
        (
            "(see [docs](https://evil.example/x)),[more](https://evil.example/y)",
            vec![],
        ),
        ("github.com:[docs](https://evil.example/x)", vec![]),
        ("Visit.[github.com](https://github.com)", vec![]),
        ("[https://github.com](https://github.com).Then", vec![]),
        (
            "[https://github.com/x](https://github.com/x),[b.example](https://b.example)",
            vec![],
        ),
        (
            "https://a.example/x，[文档](https://evil.example/x)。",
            vec![],
        ),
        (
            "https://a.example/x或[文档](https://evil.example/x)",
            vec![],
        ),
        (
            "请看[文档](https://evil.example/x)和https://a.example/x",
            vec![],
        ),
        (
            "«https://a.example/x»,«[b.example](https://b.example)»",
            vec![],
        ),
        ("report.[pdf](https://evil.example/x)", vec![]),
        ("Адрес: [docs](https://docs.example.org/a)", vec![]),
    ] {
        line(text, &named);
    }
    // However much stands between.
    let long = format!(
        "bank.example/{}[login](https://evil.example/x)",
        "a".repeat(5000)
    );
    line(&long, &[E]);
}

/// Right-to-left letters turn the order of an address beside them.
#[test]
fn an_address_among_right_to_left_letters_names_its_host() {
    line(
        "שלום [10.0.0.1/bank.example](https://10.0.0.1/bank.example)",
        &["10.0.0.1"],
    );
    line(
        "[10.0.0.1/bank.example](https://10.0.0.1/bank.example) שלום",
        &["10.0.0.1"],
    );
    line("مرحبا [a.example/x](https://a.example/x)", &["a.example"]);
    line("שלום [a.example](https://a.example/x)", &[]);
    line("שלום [https://a.example/](https://a.example/)", &[]);
    line("שלום [לחץ כאן](https://a.example/x)", &[]);
    line("hello [a.example/x](https://a.example/x)", &[]);
}

#[test]
fn a_long_label_has_its_host_before_it() {
    let hint = |label: &str| {
        let pieces = [
            Piece {
                text: "a ",
                address: None,
            },
            Piece {
                text: label,
                address: Some(REAL),
            },
        ];
        let hint = hosts_to_name(&pieces, &Home::default()).pop().unwrap();
        (hint.at(), hint.text())
    };
    let short = format!("{}github.com", "x ".repeat(55));
    assert_eq!(hint(&short), (2, " (real.example)".to_owned()));
    let long = format!("{}github.com", "x ".repeat(56));
    assert_eq!(hint(&long), (1, "(real.example) ".to_owned()));
    assert_eq!(hint("x\n\n\ngithub.com").0, 1);
    assert_eq!(with_host("a.example", "b.example"), "a.example (b.example)");
    assert!(with_host(&long, "b.example").starts_with("(b.example) x x"));
    let mut spans = vec!["a", "b", "c"];
    stand_beside(&mut spans, vec![(3, "3"), (1, "1b"), (1, "1a"), (0, "0")]);
    assert_eq!(spans, ["0", "a", "1a", "1b", "b", "c", "3"]);
}

/// Whatever a label is made of, it is read to its end.
#[test]
fn made_up_lines_are_read() {
    line("[é://x](https://evil.example/x)", &["evil.example"]);
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % n as u64).unwrap()
    };
    let parts = PARTS;
    for _ in 0..60_000 {
        let texts: Vec<(String, Option<&str>)> = (0..=next(5))
            .map(|_| {
                let text = (0..next(9)).map(|_| parts[next(parts.len())]).collect();
                let address = ADDRESSES[next(ADDRESSES.len())];
                (text, (next(3) > 0).then_some(address))
            })
            .collect();
        let pieces: Vec<Piece<'_>> = texts
            .iter()
            .map(|(text, address)| Piece {
                text,
                address: *address,
            })
            .collect();
        for h in hosts_to_name(&pieces, &Home::default()) {
            assert!(h.first <= h.last && h.last < pieces.len());
            assert!(!h.host.is_empty(), "{texts:?}");
        }
    }
}

const ADDRESSES: &[&str] = &[
    "https://evil.example/x",
    "https://пример.рф/путь?q=é#я",
    "http://[::1]:3000/",
    "mailto:bob@corp.example",
    "https://a@b.example:81/%E2%82/…",
    "no address",
];

const PARTS: &[&str] = &[
    "a",
    "https",
    "://",
    "/",
    ".",
    "..",
    "…",
    "...",
    "@",
    ":",
    "80",
    "[",
    "]",
    ",",
    ";",
    "(",
    ")",
    "%",
    "%E2",
    "?",
    "#",
    "&",
    "é",
    "я",
    "ß",
    "א",
    "ش",
    "ก",
    "看",
    "。",
    "，",
    "🔒",
    "👩\u{200D}💻",
    "\u{301}",
    "\u{FE0F}",
    "\u{202E}",
    "\u{200B}",
    "\u{FFF0}",
    "\u{E0080}",
    "\u{3000}",
    "\u{2028}",
    " ",
    "\n",
    "com",
    "github.com",
    "пример.рф",
    "xn--",
    "ı",
    "I",
    "·",
    "：",
    "／",
    "．",
    "«",
    "”",
    "\\",
    "'",
    "$",
    "!",
    "*",
    "|",
    "\u{10FFFF}",
];

/// The last part of a name in letters that are not the ones they look like.
#[test]
fn a_look_alike_domain_is_read_as_one() {
    let cyrillic_o = "bank.c\u{43E}m";
    for label in [
        cyrillic_o,
        "bank.c\u{3BF}m",
        "sberbank.\u{441}\u{43E}",
        "\u{299}\u{1D00}\u{274}\u{1D0B}.\u{1D04}\u{1D0F}\u{1D0D}",
        "bank.\u{1D04}om",
        "BANK.\u{421}\u{41E}\u{41C}",
        "BANK.\u{39F}RG",
        "bank.\u{13DF}\u{13BE}\u{13B7}",
        "bank.c\u{1ECD}m",
        "bank.\u{217D}om",
        "bank.ｃｏｍ",
        "bank.\u{1D41C}\u{1D428}\u{1D426}",
        "Госуслуги.ру",
        "bank.comпривет",
        // The number of a note.
        "github.com²",
        "github.com¹ login",
        "github.com①",
        "github.com²/login",
    ] {
        names(&[(label, REAL, "real.example")]);
    }
    // Sentences that go on without a space, and other words with dots.
    no_places(&[
        "Готово.Ура",
        "Готово.Со",
        "Готово.Да",
        "Готово.Нет",
        "Готово.НЕТ",
        "Εντάξει.Ναι",
        "Εντάξει.Το",
        "Xong.Được",
        "Listo.Sí",
        "完了.次へ",
        "и.о.директора",
        "v1.2²",
        "стр.5²",
        "approx.µm",
    ]);
    says_nothing(&[("github.com²", "https://github.com/x")]);
    // The two halves of the table belong together.
    for (latin, like) in LATIN {
        assert!(latin.is_ascii_lowercase() && !like.is_ascii(), "{latin}");
        assert!(like.chars().all(|c| script(c).is_some()), "{latin}");
    }
}

/// A part in a style of its own stands out of its word.
#[test]
fn a_styled_part_of_a_word_is_read() {
    let evil = "https://evil.example/x";
    let own = "https://github.com/login";
    let named = |pieces: &[(&str, Option<&str>)]| {
        let pieces = pieces.iter().map(|(text, address)| Piece {
            text,
            address: *address,
        });
        let hints = hosts_to_name(&pieces.collect::<Vec<_>>(), &Home::default());
        hints.into_iter().map(|h| h.host).collect::<Vec<_>>()
    };
    let e = Some(evil);
    assert_eq!(named(&[("github.com", e), ("login", e)]), ["evil.example"]);
    assert_eq!(
        named(&[("Our", e), ("github.com", e), ("page", e)]),
        ["evil.example"]
    );
    let o = Some(own);
    assert!(named(&[("github.com", o), ("login", o)]).is_empty());
    // A link in several styles between plain words.
    assert_eq!(
        named(&[("Our", None), ("github", e), (".com", e), ("page", None)]),
        ["evil.example"]
    );
    // Right before a link.
    assert_eq!(
        named(&[("github.com", None), ("login", e)]),
        ["evil.example"]
    );
    assert!(named(&[("github.com", None), ("login", o)]).is_empty());
    assert!(named(&[("https://github.com", o), ("https://evil.example", e)]).is_empty());
    assert!(named(&[("Done.", None), ("login", e)]).is_empty());
}

/// One long word costs its length, however many hosts and links it is made of.
#[test]
fn a_long_word_is_read_once() {
    let evil = "https://evil.example/x";
    let mut pieces = Vec::new();
    for i in 0..20_000 {
        pieces.push(Piece {
            text: "a.com",
            address: (i % 2 == 0).then_some(evil),
        });
        pieces.push(Piece {
            text: "b",
            address: None,
        });
    }
    assert_eq!(hosts_to_name(&pieces, &Home::default()).len(), 10_000);
}

/// Letters of two scripts in one name, and Latin ones that are drawn like
/// others, are shown for what they are.
#[test]
fn a_name_made_to_look_like_another_is_named() {
    for address in [
        // A Greek letter among Cyrillic ones.
        "https://б\u{3BF}нк.рф",
        "https://\u{1D00}\u{1D0F}\u{1D20}.com",
        "https://g\u{131}thub.com",
    ] {
        let host = named_host(address, address, &Home::default());
        assert!(host.is_some_and(|h| h.starts_with("xn--")), "{address}");
    }
    names(&[(
        "bob@corp.example",
        "mailto:eve@evil.example/corp.example",
        "mailto",
    )]);
    // A path longer than what is compared for a link inside it.
    let path = "a".repeat(MAX_PART);
    let text = |n: usize| {
        format!(
            "https://github.com/{}[b](https://github.com/{}b)",
            &path[..n],
            &path[..n]
        )
    };
    line(&text(MAX_PART - 2), &[]);
    let long = text(MAX_PART);
    let hosts = [format!(
        "github.com/{}…",
        &path[..ADDRESS_CHARS - "github.com/".len()]
    )];
    line(&long, &[&hosts[0]]);
    // Among right-to-left letters.
    line(
        "שלום [bob@corp.example](mailto:bob@corp.example)",
        &["corp.example"],
    );
    // What stands between two ellipses stands in its order.
    names(&[(
        "https://github.com/a…c…b…d",
        "https://github.com/a/b/c/d",
        "github.com/a/b/c/d",
    )]);
}
