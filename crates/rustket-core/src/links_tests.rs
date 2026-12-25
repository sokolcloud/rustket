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
        spoiler: 0,
    };
    let plain = |text| Piece {
        text,
        address: None,
        spoiler: 0,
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
            spoiler: 0,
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
                spoiler: 0,
            },
            Piece {
                text: label,
                address: Some(REAL),
                spoiler: 0,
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
        let spoilers: Vec<usize> = texts.iter().map(|_| next(4)).collect();
        let pieces: Vec<Piece<'_>> = texts
            .iter()
            .enumerate()
            .map(|(i, (text, address))| Piece {
                text,
                address: *address,
                spoiler: spoilers[i],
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
            spoiler: 0,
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
            spoiler: 0,
        });
        pieces.push(Piece {
            text: "b",
            address: None,
            spoiler: 0,
        });
    }
    assert_eq!(hosts_to_name(&pieces, &Home::default()).len(), 10_000);
}

/// The hosts named beside the links of `parts` (text, address, spoiler), each
/// with the piece it stands behind.
fn beside(parts: &[(&str, Option<&str>, usize)]) -> Vec<(usize, String)> {
    let pieces = parts.iter().map(|(text, address, spoiler)| Piece {
        text,
        address: *address,
        spoiler: *spoiler,
    });
    let hints = hosts_to_name(&pieces.collect::<Vec<_>>(), &Home::default());
    hints.into_iter().map(|h| (h.last, h.host)).collect()
}

/// A link is judged with the spoilers of its word covered and open.
#[test]
fn a_covered_spoiler_is_a_gap() {
    let e = Some("https://evil.example");
    let named = |at: &[usize]| -> Vec<(usize, String)> {
        at.iter().map(|i| (*i, "evil.example".to_owned())).collect()
    };
    for (parts, at) in [
        (vec![("github.com", e, 0), ("@bob", None, 1)], vec![0]),
        (
            vec![("github.", e, 0), ("com", None, 0), ("login", None, 1)],
            vec![0],
        ),
        // The label ends where the spoiler starts.
        (vec![("bank.example", e, 0), ("x", e, 1)], vec![0, 1]),
        (vec![("bank", e, 0), ("x", e, 1)], vec![]),
        // Only open it reads as a place.
        (vec![("github", e, 0), (".com", None, 1)], vec![0]),
        // Side by side: all covered, one open, both.
        (
            vec![("github.com", e, 0), ("a", None, 1), ("@bob", None, 2)],
            vec![0],
        ),
        (vec![("github.com", e, 1), ("@bob", None, 2)], vec![0]),
        (
            vec![("github", e, 0), (".com", None, 1), ("@bob", None, 2)],
            vec![0],
        ),
        (
            vec![
                ("x@", None, 1),
                ("git", None, 2),
                ("hub", e, 0),
                (".com", None, 3),
                ("@bob", None, 4),
            ],
            vec![2],
        ),
        // In the middle of a word.
        (
            vec![("github.com", e, 0), ("@", None, 1), ("bob", None, 0)],
            vec![0],
        ),
        // One inside another.
        (
            vec![
                ("github.com", e, 1),
                ("@b", None, 2),
                ("ob", None, 1),
                (" x", None, 0),
            ],
            vec![0],
        ),
        // A label that is partly covered.
        (vec![("github", e, 0), (".com", e, 1)], vec![0, 1]),
        // Right-to-left letters, seen or covered.
        (vec![("github.com", e, 0), ("@שלום", None, 1)], vec![0]),
        (vec![("@שלום", None, 1), ("github.com", e, 0)], vec![1]),
        // Words that are no place.
        (vec![("docs", e, 0), ("@bob", None, 1)], vec![]),
        (vec![("docs", e, 1), (".Then", None, 0)], vec![]),
        (vec![("docs ", e, 0), ("github.com", None, 1)], vec![]),
    ] {
        assert_eq!(beside(&parts), named(&at), "{parts:?}");
    }
    let hebrew = Some("https://a.example/x");
    let parts = [("a.example/x", hebrew, 0), (" שלום", None, 1)];
    assert_eq!(beside(&parts), [(0, "a.example".to_owned())]);
}

/// What is covered is no part of the visible words, whatever it holds.
#[test]
fn a_covered_part_is_not_read_with_the_visible_ones() {
    let e = Some("https://evil.example");
    let evil = |i: usize| vec![(i, "evil.example".to_owned())];
    // Only a sign that belongs to an address.
    let parts = [("github.com", e, 0), ("://", None, 1)];
    assert_eq!(beside(&parts), evil(0));
    // The scheme of the next address ends under the spoiler.
    let parts = [
        ("github.com", None, 0),
        ("://-", e, 0),
        ("https", None, 0),
        ("://", None, 1),
    ];
    assert_eq!(beside(&parts), evil(1));
    let parts = [
        ("github.com", None, 0),
        ("://-", e, 0),
        ("https", Some("https://github.com"), 0),
        ("://", None, 1),
    ];
    assert_eq!(beside(&parts).first(), evil(1).first());
    // Spaces that are read as nothing between two words, and a mark.
    for gap in ["\u{205F}".repeat(6), "\u{93E}".to_owned()] {
        let parts = [("github.com", e, 0), (&*gap, None, 1), ("@bob", None, 0)];
        assert_eq!(beside(&parts), evil(0), "{gap:?}");
    }
    // Nothing drawn is no gap.
    let parts = [("docs", e, 0), ("\u{200B}", None, 1), (".com", None, 0)];
    assert_eq!(beside(&parts), evil(0));
    // Nor does it count to the spoilers of a word that are read one by one.
    let own = Some("https://github.com/login");
    let mut parts = vec![("github.com", own, 0)];
    parts.extend((1..=MAX_COVERED + 1).map(|i| ("\u{200B}", None, i)));
    parts.push((",", None, 0));
    assert_eq!(beside(&parts), []);
    // Format characters that are drawn are one.
    for sign in [
        '\u{600}',
        '\u{605}',
        '\u{6DD}',
        '\u{70F}',
        '\u{890}',
        '\u{891}',
        '\u{8E2}',
        '\u{FFF9}',
        '\u{FFFB}',
        '\u{110BD}',
        '\u{110CD}',
        '\u{13430}',
        '\u{1343F}',
    ] {
        let sign = sign.to_string();
        let parts = [("github.com", e, 0), (&*sign, None, 1), ("@bob", None, 0)];
        assert_eq!(beside(&parts), evil(0), "{sign:?}");
    }
    // A mark on a covered letter.
    let parts = [("שלום", None, 1), ("\u{301}1.2.3.4", e, 0)];
    assert_eq!(beside(&parts), evil(1));
}

/// The parts of one label read together when their spoiler is open.
#[test]
fn a_label_parted_by_a_spoiler_is_read_whole() {
    let e = Some("https://evil.example");
    let parts = [("github.", e, 0), ("com", e, 1), ("s", None, 0)];
    let evil = |i: usize| (i, "evil.example".to_owned());
    assert_eq!(beside(&parts), [evil(0), evil(1)]);
    // The parts of one spoiler open together: the last never stands alone
    // beside a covered middle.
    let own = Some("https://github.com");
    let parts = [("https://github", own, 1), (".co", own, 2), ("m", own, 1)];
    assert_eq!(beside(&parts), [(0, "github.com".to_owned())]);
}

/// An address after a comma counts by the path behind it.
#[test]
fn an_address_after_another_is_read_with_its_path() {
    let (home, login) = (
        Some("https://ours.example"),
        Some("https://ours.example/login"),
    );
    let parts = [
        ("https://ours.example", home, 0),
        (",", None, 0),
        ("vpn.bank.intra/login", login, 0),
    ];
    assert_eq!(beside(&parts), [(2, "ours.example".to_owned())]);
    let parts = [
        ("https://ours.example", login, 0),
        (",git@host.intra/x", None, 0),
    ];
    assert_eq!(beside(&parts), []);
}

/// A link that opens what it says stands alone beside a spoiler too.
#[test]
fn an_honest_link_beside_a_spoiler_stands_alone() {
    let own = Some("https://github.com/login");
    for parts in [
        vec![("github.com", own, 0), ("@bob", None, 1)],
        vec![("github.com/login", own, 0), ("x", None, 1), ("y", None, 2)],
        vec![("https://github.com/login", own, 1), ("x", None, 2)],
        vec![("see", None, 1), ("https://github.com/login", own, 0)],
        vec![("https://github.com", own, 0), ("/login", own, 1)],
        vec![("看", None, 1), ("文档", own, 0), ("。", None, 2)],
    ] {
        assert_eq!(beside(&parts), [], "{parts:?}");
    }
    // More spoilers in a word than are read one by one.
    let many = |sign: &'static str| {
        let mut parts = vec![("文档", own, 0)];
        parts.extend((1..20).map(|i| (sign, None, i)));
        beside(&parts)
    };
    assert_eq!(many("看"), []);
    assert_eq!(many("."), [(0, "github.com".to_owned())]);
}

/// Spoilers cost the length of the paragraph, in one word or in many.
#[test]
fn many_spoilers_are_read_in_linear_time() {
    let e = Some("https://evil.example/x");
    let read = |n: usize, parts: [&'static str; 3]| {
        let pieces: Vec<_> = (0..n)
            .map(|i| match i % 3 {
                0 => (parts[0], e, 0),
                1 => (parts[1], None, i),
                _ => (parts[2], None, i),
            })
            .collect();
        let start = std::time::Instant::now();
        let named = beside(&pieces).len();
        (named, start.elapsed())
    };
    for parts in [
        ["github.com", "@bob", "x "],
        ["github.com", "@bob", "x"],
        ["github.com", "@", "看"],
        ["github.com", "\u{205F}", "x "],
    ] {
        let best = |n| (0..3).map(|_| read(n, parts)).min_by_key(|r| r.1).unwrap();
        let (few, short) = best(10_000);
        let (many, long) = best(80_000);
        assert_eq!((few, many), (3334, 26_667), "{parts:?}");
        // 8 times the pieces; the square would be 64 times.
        assert!(long < short * 30, "{parts:?}: {short:?} {long:?}");
    }
    // One label that spoilers part all along the paragraph.
    let best = |n: usize| {
        let pieces: Vec<_> = (0..n).map(|i| ("a.bc ", e, i % 2)).collect();
        let read = || {
            let start = std::time::Instant::now();
            assert_eq!(beside(&pieces), []);
            start.elapsed()
        };
        (0..3).map(|_| read()).min().unwrap()
    };
    let (short, long) = (best(10_000), best(80_000));
    assert!(long < short * 30, "{short:?} {long:?}");
}

/// The spoiler of a piece, also after pieces were taken back.
#[test]
fn covers_are_noted_by_piece() {
    let mut covers = Covers::default();
    assert_eq!(covers.at(3), 0);
    assert_eq!(covers.set(1, 1), 0);
    assert_eq!(covers.set(2, 2), 1);
    assert_eq!(covers.set(4, 1), 2);
    assert_eq!(covers.set(5, 0), 1);
    let at = |c: &Covers| (0..6).map(|i| c.at(i)).collect::<Vec<_>>();
    assert_eq!(at(&covers), [0, 1, 2, 2, 1, 0]);
    covers.cut(1);
    assert_eq!(at(&covers), [0; 6]);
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
