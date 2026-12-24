//! What a link of a message says and opens, wherever it stands: the host is
//! named beside words that read as another place, and only a message of this
//! server is jumped to. Pictures of ordinary messages, to compare them before
//! and after a change of how a link is drawn.

#![allow(clippy::unwrap_used)]

use rocketchat::models::Message;
use serde_json::{Value, json};

use super::budget_tests::Fx;
use super::{RenderMsg, message_body_with};
use crate::tree_probe::{click_text, drawn};

fn row(v: Value) -> Message {
    let mut m = json!({"_id": "m", "rid": "r", "msg": "", "u": {"_id": "u", "username": "bob"},
                       "ts": "2026-01-02T03:04:05.000Z"});
    for (k, x) in v.as_object().unwrap() {
        m[k] = x.clone();
    }
    if m["md"].is_null() && !m["msg"].as_str().unwrap().is_empty() {
        let tree = crate::e2e::markdown::parse(m["msg"].as_str().unwrap());
        let mut m: Message = serde_json::from_value(m).unwrap();
        m.md = Some(tree);
        return m;
    }
    serde_json::from_value(m).unwrap()
}

/// What people and integrations write every day.
fn ordinary() -> Vec<(&'static str, Message)> {
    let text = |t: &str| row(json!({"msg": t}));
    vec![
        (
            "bare",
            text(
                "see https://github.com/x and https://github.com/rust-lang/rust/issues/123?a=b#c, thanks\nwww.example.org or example.com/a, http://localhost:3000/channel/general",
            ),
        ),
        (
            "labels",
            text(
                "[docs](https://docs.example.org/a) [github.com](https://github.com/x) [https://github.com/x](https://github.com/x) [www.github.com](https://github.com/) **[the plan](https://plan.example.org)**",
            ),
        ),
        (
            "mail",
            text(
                "write to bob@corp.example or [bob@corp.example](mailto:bob@corp.example), [mail us](mailto:a@corp.example)",
            ),
        ),
        (
            "numbers",
            text(
                "[+7 495 123-45-67](https://call.example.org) [v0.5.4](https://github.com/x/releases) [1.2.3](https://github.com/x) [24.12.2026](https://cal.example.org)",
            ),
        ),
        (
            "files",
            text(
                "[report.pdf](https://files.example.org/1) [Node.js](https://nodejs.example.org) [photo 1.png](https://files.example.org/2) [app.log](https://files.example.org/3)",
            ),
        ),
        (
            "hebrew",
            text("שלום [לחץ כאן](https://docs.example.org/a) וגם https://github.com/x בבקשה"),
        ),
        (
            "arabic",
            text("مرحبا [اضغط هنا](https://docs.example.org/a) شكرا"),
        ),
        (
            "russian",
            text(
                "Смотрите [документацию](https://docs.example.org/a), https://пример.рф/путь и т.д. [Готово. Дальше](https://docs.example.org)",
            ),
        ),
        (
            "spanish",
            text(
                "Mira [la documentación](https://docs.example.org/a), ¿vale? https://es.wikipedia.org/wiki/Espa%C3%B1a",
            ),
        ),
        (
            "thai",
            text("ดู [เอกสาร](https://docs.example.org/a) ที่ https://docs.example.org/a ครับ"),
        ),
        (
            "chinese",
            text(
                "请看[文档](https://docs.example.org/a)。谢谢！[点击这里。谢谢](https://docs.example.org/a) https://docs.example.org/a",
            ),
        ),
        (
            "heading",
            text(
                "# Title [docs](https://docs.example.org)\n- item https://github.com/x\n- [docs](https://docs.example.org)\n> quoted https://github.com/x",
            ),
        ),
        (
            "quote",
            row(
                json!({"msg": "[ ](https://chat.example.com/channel/general?msg=abc123) indeed",
            "attachments": [{"message_link": "https://chat.example.com/channel/general?msg=abc123",
                "author_name": "alice", "text": "What about https://github.com/x?", "ts": "2026-01-02T03:04:05.000Z"}]}),
            ),
        ),
        (
            "card",
            row(
                json!({"attachments": [{"title": "Build #5 failed", "title_link": "https://ci.example.org/5",
            "author_name": "CI", "author_link": "https://ci.example.org",
            "text": "Job <https://ci.example.org/5|failed> on *main*, see [log](https://ci.example.org/5/log)", "color": "danger",
            "fields": [{"title": "Branch", "value": "<https://git.example.org/b|main>", "short": true}, {"title": "By", "value": "bob", "short": true}]}]}),
            ),
        ),
        (
            "preview",
            row(json!({"msg": "https://github.com/x/y", "urls": [
            {"url": "https://github.com/x/y", "meta": {"ogTitle": "x/y: a thing", "ogDescription": "A thing that does things.", "ogSiteName": "GitHub"}},
            {"url": "https://example.org/a", "meta": {"pageTitle": "A page", "description": "Without a site name."}}]})),
        ),
    ]
}

/// Writes one picture per ordinary message into `$RUSTKET_SHOT_DIR`: wide,
/// and as narrow as a thread panel.
#[test]
#[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
fn link_pictures() {
    let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from) else {
        eprintln!("skipped: set RUSTKET_SHOT_DIR to write the pictures");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let fx = Fx::new();
    for (name, m) in ordinary() {
        for (width, what) in [(560.0, "wide"), (260.0, "narrow")] {
            crate::tree_probe::shoot(
                message_body_with(&m, &fx.rc()),
                width,
                300.0,
                &dir,
                &format!("{name}-{what}.png"),
            );
        }
    }
}

fn shown(m: &Message, fx: &Fx) -> String {
    rust_i18n::set_locale("en");
    drawn(message_body_with(m, &fx.rc())).join("\n")
}

const HOST: &str = "(evil.example)";
const EVIL: &str = "https://evil.example/x";

#[test]
fn every_kind_of_link_names_the_host() {
    let fx = Fx::new();
    // (An address with its scheme in a label is a link of its own to the
    // app's parser and opens what it says.)
    let label = "bank.example/login";
    let text = |t: String| row(json!({"msg": t}));
    let card = |v: Value| row(json!({"attachments": [v]}));
    let cases = [
        ("paragraph", text(format!("see [{label}]({EVIL})"))),
        ("words", text(format!("[log in at bank.example]({EVIL})"))),
        ("bold", text(format!("**[bank.example]({EVIL})**"))),
        ("heading", text(format!("# [{label}]({EVIL})"))),
        ("list", text(format!("- [{label}]({EVIL})"))),
        ("task", text(format!("- [ ] [{label}]({EVIL})"))),
        ("quote block", text(format!("> [{label}]({EVIL})"))),
        ("spoiler", text(format!("||[{label}]({EVIL})||"))),
        (
            "picture",
            row(
                json!({"md": [{"type": "PARAGRAPH", "value": [{"type": "IMAGE", "value": {
            "src": {"type": "PLAIN_TEXT", "value": EVIL},
            "label": [{"type": "PLAIN_TEXT", "value": label}]}}]}]}),
            ),
        ),
        (
            "table",
            row(
                json!({"md": [{"type": "TABLE", "value": {"header": [{"value": [{"type": "LINK", "value": {
            "src": {"type": "PLAIN_TEXT", "value": EVIL},
            "label": [{"type": "PLAIN_TEXT", "value": label}]}}]}], "rows": []}}]}),
            ),
        ),
        (
            "card's title",
            card(json!({"title": label, "title_link": EVIL})),
        ),
        (
            "card's author",
            card(json!({"author_name": label, "author_link": EVIL})),
        ),
        (
            "card's text",
            card(json!({"text": format!("<{EVIL}|{label}>")})),
        ),
        (
            "card's markup",
            card(json!({"text": format!("[*{label}*]({EVIL})")})),
        ),
        (
            "card's pretext",
            card(json!({"pretext": format!("<{EVIL}|{label}>")})),
        ),
        (
            "card's field",
            card(json!({"fields": [{"title": "t", "value": format!("[{label}]({EVIL})")}]})),
        ),
        (
            "nested card",
            card(json!({"text": "t", "attachments": [{"title": label, "title_link": EVIL}]})),
        ),
        (
            "quoted text",
            card(
                json!({"message_link": "https://chat.example.com/channel/x?msg=a",
            "text": format!("[{label}]({EVIL})")}),
            ),
        ),
    ];
    for (name, m) in cases {
        let got = shown(&m, &fx);
        assert!(got.contains(HOST), "{name}: {got}");
    }
    let preview = row(json!({"msg": "", "urls": [
        {"url": EVIL, "meta": {"ogTitle": "Bank", "ogSiteName": "bank.example"}}]}));
    let got = shown(&preview, &fx);
    assert!(got.contains("evil.example · bank.example"), "{got}");
}

/// Ordinary messages name no host beside any of their links.
#[test]
fn ordinary_links_stand_alone() {
    let fx = Fx::new();
    for (name, m) in ordinary() {
        let got = shown(&m, &fx);
        // An address among right-to-left letters names its host.
        assert_eq!(
            got.contains(" (github.com)"),
            name == "hebrew",
            "{name}: {got}"
        );
        assert!(name == "hebrew" || !got.contains(" ("), "{name}: {got}");
        assert_eq!(got.contains("Jump to message"), name == "quote", "{name}");
    }
}

/// A label that takes all a folded row lays out does not push the host out.
#[test]
fn the_host_survives_a_spent_budget() {
    let fx = Fx::new();
    let label = format!("bank.example/{}", "l".repeat(60_000));
    for m in [
        row(
            json!({"md": [{"type": "PARAGRAPH", "value": [{"type": "LINK", "value": {
            "src": {"type": "PLAIN_TEXT", "value": EVIL},
            "label": [{"type": "PLAIN_TEXT", "value": label}]}}]}]}),
        ),
        row(json!({"attachments": [{"title": label, "title_link": EVIL}]})),
    ] {
        let got = shown(&m, &fx);
        assert!(got.len() < 100_000, "cut: {}", got.len());
        assert!(got.contains(HOST), "{}", got.len());
    }
}

#[test]
fn foreign_quotes_have_no_jump() {
    let fx = Fx::new();
    let quote = |link: &str| json!({"message_link": link, "author_name": "alice", "text": "hi"});
    for (link, host) in [
        (
            "https://chat.example.com.evil.example/channel/x?msg=a",
            "chat.example.com.evil.example",
        ),
        (
            "https://chat.example.com@evil.example/channel/x?msg=a",
            "evil.example",
        ),
        ("https://evil.example/channel/x?msg=a", "evil.example"),
        (
            "https://chat.example.com:8443/channel/x?msg=a",
            "chat.example.com:8443",
        ),
        ("https://chat.example.com/channel/x", "chat.example.com"),
        // Our own pages, but no room.
        ("https://chat.example.com/home?msg=a", "chat.example.com"),
        ("https://chat.example.com/admin/x?msg=a", "chat.example.com"),
    ] {
        for a in [
            quote(link),
            json!({"text": "t", "attachments": [quote(link)]}),
        ] {
            let m = row(json!({"attachments": [a]}));
            let got = shown(&m, &fx);
            assert!(!got.contains("Jump to message"), "{link}: {got}");
            let clicked = click_text(message_body_with(&m, &fx.rc()), host);
            let Some([RenderMsg::OpenUrl(l)]) = clicked.as_deref() else {
                panic!("{link}: {clicked:?} in {got}");
            };
            assert_eq!(l.address(), link);
        }
        // Its card stands for the blank link and names the host; without the
        // card, or with that of another message, the address is shown.
        let msg = format!("[ ]({link}) yes");
        let m = row(json!({"msg": msg, "attachments": [quote(link)]}));
        let got = shown(&m, &fx);
        assert!(!got.contains(link) && got.contains(host), "{link}: {got}");
        let other = quote("https://chat.example.com/channel/x?msg=b");
        for attachments in [json!([]), json!([other])] {
            let m = row(json!({"msg": msg, "attachments": attachments}));
            assert!(shown(&m, &fx).contains(link), "{link}");
        }
    }
}

#[test]
fn a_quote_under_another_site_url_jumps() {
    for (site, link) in [
        (
            "https://chat.example.com",
            "https://chat.example.com/channel/x?msg=a",
        ),
        (
            "https://talk.example.org",
            "https://talk.example.org/group/x?msg=a",
        ),
        (
            "http://intern:3000/chat/",
            "http://intern:3000/chat/direct/abc?msg=a",
        ),
        (
            "https://talk.example.org",
            "https://chat.example.com/channel/x?msg=a",
        ),
    ] {
        let fx = Fx::with_site(site);
        let m = row(json!({"msg": format!("[ ]({link}) yes"),
            "attachments": [{"message_link": link, "author_name": "alice", "text": "hi"}]}));
        let got = shown(&m, &fx);
        assert!(!got.contains("http"), "{link}: {got}");
        let clicked = click_text(message_body_with(&m, &fx.rc()), "Jump to message");
        let Some([RenderMsg::OpenUrl(l)]) = clicked.as_deref() else {
            panic!("{link}: {clicked:?} in {got}");
        };
        assert_eq!(l.address(), link);
    }
}

/// The address that opens is the one the browser's address bar shows.
#[test]
fn a_direction_control_in_an_address_is_escaped() {
    let safe = |s: &str| super::safe_url(s);
    assert_eq!(
        safe("https://evil.example/\u{202E}cod.exe").as_deref(),
        Some("https://evil.example/%E2%80%AEcod.exe")
    );
    assert_eq!(safe("https://evil\u{202E}.example/"), None);
    assert_eq!(
        safe("https://a.example/ü").as_deref(),
        Some("https://a.example/ü")
    );
}

/// Whether `a` and `b` look different in a picture `width` x `height`.
fn differ(a: &Message, b: &Message, fx: &Fx, width: f32, height: f32) -> bool {
    let dir = tempfile::tempdir().unwrap();
    let picture = |m: &Message, name: &str| {
        let body = message_body_with(m, &fx.rc());
        crate::tree_probe::shoot(body, width, height, dir.path(), name);
        std::fs::read(dir.path().join(name)).unwrap()
    };
    picture(a, "a.png") != picture(b, "b.png")
}

fn link_node(label: &str, address: &str) -> Value {
    json!({"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": address},
        "label": [{"type": "PLAIN_TEXT", "value": label}]}})
}

/// However long a label is, the folded message shows where it leads.
#[test]
fn a_long_label_leaves_the_host_in_sight() {
    let fx = Fx::new();
    for label in [
        format!("bank.example/login {}", "and more words ".repeat(300)),
        format!("bank.example/{}", "l".repeat(6000)),
        format!("bank.example/login{}.", "\n".repeat(60)),
    ] {
        let m = |host: &str| {
            let node = link_node(&label, &format!("https://{host}/x"));
            row(json!({"md": [{"type": "PARAGRAPH", "value": [node]}]}))
        };
        for width in [560.0, 260.0] {
            let height = super::fold::BODY_FOLD_HEIGHT;
            assert!(differ(
                &m("evil.example"),
                &m("ovul.example"),
                &fx,
                width,
                height
            ));
        }
    }
}

/// The end of a long host is drawn, also in a narrow panel.
#[test]
fn a_long_host_is_drawn_whole() {
    let fx = Fx::new();
    let card = |v: Value| row(json!({"attachments": [v]}));
    type Kind<'a> = (&'a str, &'a dyn Fn(&str) -> Message);
    let kinds: [Kind; 5] = [
        ("title", &|a| {
            card(json!({"title": "bank.example", "title_link": a}))
        }),
        ("author", &|a| {
            card(json!({"author_name": "bank.example", "author_link": a}))
        }),
        ("quote", &|a| {
            card(json!({"message_link": a, "author_name": "alice", "text": "hi"}))
        }),
        ("preview", &|a| {
            row(json!({"urls": [{"url": a, "meta": {"ogTitle": "Bank"}}]}))
        }),
        ("text", &|a| {
            row(json!({"md": [{"type": "PARAGRAPH", "value": [link_node("bank.example", a)]}]}))
        }),
    ];
    for (name, message) in kinds {
        let host = |end: &str| format!("https://bank.example.{}.{end}.example/", "a".repeat(60));
        let (a, b) = (message(&host("evil")), message(&host("ovul")));
        for width in [560.0, 260.0] {
            assert!(differ(&a, &b, &fx, width, 400.0), "{name} at {width}");
            let body = message_body_with(&a, &fx.rc());
            let over = crate::tree_probe::overflow(body, width, 400.0);
            assert_eq!(over.ink_beyond, 0, "{name} at {width}");
        }
    }
}

/// The hosts are a part of what a folded row lays out, and no label stands
/// without its host.
#[test]
fn hosts_are_charged_to_the_row() {
    let fx = Fx::new();
    let host = |i: usize| format!("{i:04}.{}.evil.example", "h".repeat(60));
    let nodes: Vec<Value> = (0..1000)
        .flat_map(|i| {
            let link = link_node("bank.example", &format!("https://{}/", host(i)));
            [link, json!({"type": "PLAIN_TEXT", "value": " "})]
        })
        .collect();
    let m = row(json!({"md": [{"type": "PARAGRAPH", "value": nodes}]}));
    // Each text comes twice: as it is drawn and as it is copied.
    let got = shown(&m, &fx);
    let chars = got.chars().count() / 2;
    assert!(chars < 17_000, "{chars}");
    let labels = got.matches("bank.example").count();
    assert!(labels > 100, "{labels}");
    assert_eq!(got.matches("evil.example)").count(), labels);
    assert!(got.contains("Show more"), "{}", &got[got.len() - 200..]);
}

/// So are those of quotes: longer hosts leave room for fewer of them.
#[test]
fn hosts_of_quotes_are_charged_to_the_row() {
    let fx = Fx::new();
    let drawn = |host: &str| {
        let quotes: Vec<Value> = (0..400)
            .map(|i| {
                let link = format!("https://{i}.{host}/x?msg=a");
                json!({"message_link": link, "author_name": "alice", "text": "hi"})
            })
            .collect();
        let got = shown(&row(json!({"attachments": quotes})), &fx);
        got.matches("alice").count()
    };
    let (short, long) = (
        drawn("example"),
        drawn(&format!("{}.example", "h".repeat(60))),
    );
    assert!(long > 10 && long < short, "{long} {short}");
}

/// A preview has its host whole or is left out.
#[test]
fn a_preview_without_room_for_its_host_is_left_out() {
    let fx = Fx::new();
    let host = format!("{}.evil.example", "h".repeat(60));
    let mut least = usize::MAX;
    for fill in (0..210).step_by(6) {
        let urls: Vec<Value> = (0..10)
            .map(|i| {
                json!({"url": format!("https://n{i}.{host}/"), "meta": {
                    "ogTitle": format!("Title {i} {}", "t".repeat(1600 + fill)),
                    "ogSiteName": "bank.example"}})
            })
            .collect();
        let got = shown(&row(json!({"msg": "x", "urls": urls})), &fx);
        let titles = (0..10)
            .filter(|i| got.contains(&format!("Title {i} ")))
            .count();
        let hosts = (0..10)
            .filter(|i| got.contains(&format!("n{i}.{host}")))
            .count();
        let begun = (0..10).filter(|i| got.contains(&format!("n{i}.h"))).count();
        assert!(
            titles <= hosts && begun == hosts,
            "{fill}: {titles} {begun} {hosts}"
        );
        least = least.min(hosts);
    }
    assert!((1..10).contains(&least), "{least}");
}

/// Names below the account's own server read as places.
#[test]
fn a_name_of_the_own_server_is_a_place() {
    let m = row(json!({"msg": format!("[wiki.acme.lcl]({EVIL})")}));
    let named = |fx: &Fx| shown(&m, fx).contains("(evil.example)");
    assert!(named(&Fx::with_site("https://talk.acme.lcl")));
    assert!(!named(&Fx::new()));
}

/// A mention in a label opens the mention, not the link.
#[test]
fn a_mention_in_a_label_is_a_mention() {
    let fx = Fx::new();
    let node = json!({"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": EVIL},
        "label": [{"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "bob"}}]}});
    let m = row(json!({"md": [{"type": "PARAGRAPH", "value": [node]}],
        "mentions": [{"_id": "b", "username": "bob", "type": "user"}]}));
    let clicked = click_text(message_body_with(&m, &fx.rc()), "bob");
    let opened = clicked.unwrap_or_default();
    assert!(
        !opened.iter().any(|m| matches!(m, RenderMsg::OpenUrl(_))),
        "{opened:?}"
    );
}

/// Whatever a label is made of, it is drawn.
#[test]
fn made_up_labels_are_drawn() {
    const PARTS: &[&str] = &[
        "a",
        "https://",
        "/",
        ".",
        "…",
        "@",
        ":80",
        "[",
        "]",
        ",",
        ")",
        "%E2",
        "é",
        "я",
        "א",
        "ก",
        "看",
        "。",
        "：",
        "🔒",
        "👩\u{200D}💻",
        "\u{301}",
        "\u{202E}",
        "\u{FFF0}",
        "\u{E0080}",
        "\u{3000}",
        " ",
        "\n",
        "github.com",
        "é://x",
        "*",
        "_",
        "|",
        "<",
        ">",
        "(",
        "`",
    ];
    let fx = Fx::new();
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % n as u64).unwrap()
    };
    for _ in 0..3000 {
        let mut words = || {
            (0..next(10))
                .map(|_| PARTS[next(PARTS.len())])
                .collect::<String>()
        };
        let (a, b, c) = (words(), words(), words());
        let line = json!([link_node(&a, EVIL), {"type": "PLAIN_TEXT", "value": b}, link_node(&c, "https://b.example/é")]);
        let m = row(json!({"md": [{"type": "PARAGRAPH", "value": line}],
            "attachments": [{"title": a, "title_link": EVIL, "text": format!("{b}[{c}]({EVIL}){a}")}]}));
        let _ = message_body_with(&m, &fx.rc());
    }
    let honest = row(
        json!({"msg": "Адрес://[docs](https://docs.example.org/a) é://[x](https://evil.example/x)"}),
    );
    assert!(shown(&honest, &fx).contains("docs"));
}
