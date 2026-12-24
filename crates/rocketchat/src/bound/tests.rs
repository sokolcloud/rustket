#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::walk::{
    MAX_ATTACHMENT_DEPTH, MAX_ATTACHMENTS, MAX_ATTACHMENTS_PER_LEVEL, MAX_META_ENTRIES,
    MAX_REACTION_KEYS, MAX_REACTION_USERS,
};
use super::*;
use crate::models::md::{Block, Inline};
use crate::models::{Mention, Message};

/// A test model: today's `Message` with the marks and weight next to it.
#[derive(Debug, PartialEq)]
struct Gated {
    msg: Message,
    marks: MessageMarks,
    weight: u32,
}

impl Bounded for Gated {
    type Marks = MessageMarks;
    fn from_walked(v: Value, marks: MessageMarks, weight: u32) -> serde_json::Result<Self> {
        Ok(Self {
            msg: serde_json::from_value(v)?,
            marks,
            weight,
        })
    }
}

fn parse(v: &Value) -> Option<Message> {
    serde_json::from_value(v.clone()).ok()
}

/// The walk of `v` under `MESSAGE`, after checking that in place equals
/// copying, that walking again changes nothing, that the weight is the
/// same on every path and that the cache round trip gives the same record.
fn check(v: &Value) -> (Value, MessageMarks, u32) {
    let (copied, wr) = walk_ref::<MessageMarks>(v, &MESSAGE).unwrap();
    let mut own = v.clone();
    let wo = walk::<MessageMarks>(&mut own, &MESSAGE).unwrap();
    assert!(copied == own, "in place differs from copying");
    assert_eq!(wr, wo);
    assert_eq!(weigh(v, &MESSAGE).unwrap(), wr.weight);
    assert_eq!(weight_of(&copied, &MESSAGE), wr.weight);
    let (again, w2) = walk_ref::<MessageMarks>(&copied, &MESSAGE).unwrap();
    assert!(again == copied, "a second walk changed the value");
    assert_eq!(w2.weight, wr.weight);
    let mut merged = wr.marks.clone();
    merged.merge(&w2.marks);
    assert_eq!(merged, wr.marks, "a second walk added marks");
    let mut cached = copied.clone();
    store_marks(&mut cached, &wr.marks);
    let from_value_ = from_value::<Gated>(cached.clone(), &MESSAGE);
    let from_ref_ = from_ref::<Gated>(&cached, &MESSAGE);
    match (parse(&copied), from_cache::<Gated>(cached, &MESSAGE)) {
        (Some(m), Ok(back)) => {
            assert!(back.msg == m, "the cache read-back differs");
            assert_eq!(back.marks, wr.marks);
            assert_eq!(back.weight, wr.weight);
            // Network paths never read stored marks.
            let (a, b) = (from_value_.unwrap(), from_ref_.unwrap());
            assert!(a.msg == m && b.msg == m);
            assert!(a.marks.is_empty() && b.marks.is_empty());
        }
        (None, Err(GateError::Invalid(_))) => {}
        (p, c) => panic!("parse {} vs cache {:?}", p.is_some(), c.map(|_| ())),
    }
    (copied, wr.marks, wr.weight)
}

fn base() -> Value {
    json!({
        "_id": "m1", "rid": "r1", "msg": "hello",
        "ts": "2026-11-20T10:00:00.000Z",
        "u": {"_id": "u1", "username": "bob", "name": "Bob"},
        "_updatedAt": {"$date": 1_794_000_000_000_i64},
    })
}

fn with(mut v: Value, key: &str, x: Value) -> Value {
    v[key] = x;
    v
}

fn plain(s: &str) -> Value {
    json!({"type": "PLAIN_TEXT", "value": s})
}

/// 5,000 ⚡ emoji: 20,004 values, an ordinary message at the server's limit.
fn zap_md() -> Value {
    let wall: Vec<Value> = (0..5_000)
        .map(|_| json!({"type": "EMOJI", "value": null, "unicode": "⚡"}))
        .collect();
    json!([{"type": "PARAGRAPH", "value": wall}])
}

/// A message quoting `n` zap messages, as the server stores it.
fn quotes(n: usize) -> Value {
    let links: Vec<Value> = (0..n)
        .map(|i| {
            json!({"type": "LINK", "value": {
                "src": plain(&format!("http://localhost:3000/channel/x?msg=q{i}")),
                "label": [plain(" ")]}})
        })
        .collect();
    let atts: Vec<Value> = (0..n)
        .map(|i| {
            json!({
                "text": "⚡".repeat(4_990), "md": zap_md(),
                "message_link": format!("http://localhost:3000/channel/x?msg=q{i}"),
                "author_name": "bob", "author_icon": "/avatar/bob",
                "ts": "2026-11-20T10:00:00.000Z", "attachments": [],
            })
        })
        .collect();
    let msg: String = (0..n)
        .map(|i| format!("[ ](http://localhost:3000/channel/x?msg=q{i}) "))
        .collect();
    let mut v = base();
    v["msg"] = json!(msg);
    v["md"] = json!([{"type": "PARAGRAPH", "value": links}]);
    v["attachments"] = json!(atts);
    v
}

/// 1: a quote of a member's link-heavy message: six trees, each one LINK
/// with an 850 KB target and 6,600 labels.
#[test]
fn quote_of_heavy() {
    let tree = || {
        let labels: Vec<Value> = (0..6_600).map(|_| plain("x")).collect();
        json!([{"type": "PARAGRAPH", "value": [{"type": "LINK", "value": {
            "src": plain(&format!("https://{}", "a".repeat(850_000))),
            "label": labels}}]}])
    };
    let mut v = base();
    v["md"] = tree();
    v["attachments"] = json!([{
        "message_link": "http://localhost:3000/channel/x?msg=q",
        "text": "", "md": tree(),
        "attachments": [{"md": tree()}, {"md": tree()}, {"md": tree()}, {"md": tree()}],
    }]);
    let (out, marks, weight) = check(&v);
    assert!(marks.is_empty(), "{marks:?}");
    assert!(weight as usize <= MESSAGE.budget, "{weight}");
    let m = parse(&out).unwrap();
    let a = &m.attachments.as_ref().unwrap()[0];
    let mut trees = vec![m.md.as_ref().unwrap(), a.md.as_ref().unwrap()];
    trees.extend(
        a.attachments
            .as_ref()
            .unwrap()
            .iter()
            .map(|n| n.md.as_ref().unwrap()),
    );
    assert_eq!(trees.len(), 6);
    for t in trees {
        let Block::Paragraph { value } = &t[0] else {
            panic!()
        };
        assert_eq!(
            value[0],
            Inline::PlainText {
                value: "x".repeat(6_600)
            }
        );
    }
}

/// 2: ordinary heavy messages lose nothing: 5,000 ⚡ keeps its `md`; the 4-
/// and 56-quote messages keep every text and attachment, quote 1 its `md`.
#[test]
fn ordinary_data_loses_nothing() {
    let (out, marks, _) = check(&with(base(), "md", zap_md()));
    assert!(marks.is_empty());
    assert!(parse(&out).unwrap().md.is_some());
    for n in [4, 56] {
        let v = quotes(n);
        let (out, marks, weight) = check(&v);
        assert!(marks.is_empty(), "{n}: {marks:?}");
        assert!(weight as usize <= MESSAGE.budget, "{n}: {weight}");
        let m = parse(&out).unwrap();
        assert!(m.md.is_some());
        assert_eq!(m.msg, v["msg"].as_str().unwrap());
        let atts = m.attachments.unwrap();
        assert_eq!(atts.len(), n);
        for (i, a) in atts.iter().enumerate() {
            assert_eq!(a.text.as_deref(), Some("⚡".repeat(4_990).as_str()));
            assert_eq!(a.md.is_some(), i == 0, "{n}: quote {i}");
            assert!(a.message_link.is_some());
        }
    }
}

/// 3: identifier edges.
#[test]
fn identifier_edges() {
    let at = "i".repeat(255);
    let over = "i".repeat(256);
    for key in ["_id", "rid", "tmid"] {
        let (out, ..) = check(&with(base(), key, json!(at)));
        assert_eq!(out[key], json!(at));
        let r = walk_ref::<MessageMarks>(&with(base(), key, json!(over)), &MESSAGE).unwrap_err();
        assert_eq!(
            r,
            Refused {
                field: key,
                len: Some(256)
            }
        );
        assert!(!r.to_string().contains("iii"));
        let r = walk_ref::<MessageMarks>(&with(base(), key, json!(5)), &MESSAGE).unwrap_err();
        assert_eq!(r.len, None);
        let mut v = with(base(), key, json!(over));
        let before = v.clone();
        assert!(walk::<MessageMarks>(&mut v, &MESSAGE).is_err());
        assert!(v == before);
        assert!(matches!(
            from_value::<Gated>(with(base(), key, json!(over)), &MESSAGE),
            Err(GateError::Refused(_))
        ));
    }
    // An absent own id is not refused (the model takes its default); `null` is,
    // where the model rejects it too. A `null` tmid is absent.
    let mut v = base();
    v.as_object_mut().unwrap().remove("rid");
    check(&v);
    assert!(walk_ref::<MessageMarks>(&with(base(), "_id", Value::Null), &MESSAGE).is_err());
    let (out, ..) = check(&with(base(), "tmid", Value::Null));
    assert!(parse(&out).unwrap().tmid.is_none());

    let mut v = base();
    v["u"]["_id"] = json!(over);
    let (out, marks, _) = check(&v);
    let m = parse(&out).unwrap();
    assert_eq!(m.u.id, "");
    assert_eq!(m.u.username.as_deref(), Some("bob"));
    assert!(marks.is_empty());
    let mut v = base();
    v["u"]["_id"] = json!(at);
    assert_eq!(parse(&check(&v).0).unwrap().u.id, at);

    let t = "x".repeat(256);
    let m = parse(&check(&with(base(), "t", json!(t))).0).unwrap();
    assert_eq!(
        m.t.as_deref(),
        Some(format!("{}…", "x".repeat(64)).as_str())
    );
    assert!(m.is_system());
    let t4 = "😀".repeat(70);
    let m = parse(&check(&with(base(), "t", json!(t4))).0).unwrap();
    assert_eq!(m.t.unwrap().chars().count(), 65);
    let m = parse(&check(&with(base(), "t", json!("x".repeat(255)))).0).unwrap();
    assert_eq!(m.t.unwrap().len(), 255);

    for (key, len, some) in [("drid", 255, true), ("drid", 256, false)] {
        let m = parse(&check(&with(base(), key, json!("d".repeat(len)))).0).unwrap();
        assert_eq!(m.drid.is_some(), some);
    }
    for (len, some) in [(255, true), (256, false)] {
        let by = json!({"_id": "e".repeat(len), "username": "ed"});
        let m = parse(&check(&with(base(), "editedBy", by.clone())).0).unwrap();
        assert_eq!(m.edited_by.is_some(), some);
        let m = parse(&check(&with(base(), "pinnedBy", by)).0).unwrap();
        assert_eq!(m.pinned_by.is_some(), some);
    }
}

/// 4: usernames are exact: 255 bytes with `:` and `@` kept, 256 absent.
#[test]
fn usernames() {
    let name = format!("a:b@c{}", "u".repeat(250));
    assert_eq!(name.len(), 255);
    let mut v = base();
    v["u"]["username"] = json!(name);
    v["mentions"] = json!([{"_id": "u2", "username": name}]);
    let m = parse(&check(&v).0).unwrap();
    assert_eq!(m.u.username.as_deref(), Some(name.as_str()));
    assert_eq!(
        m.mentions.unwrap()[0].username.as_deref(),
        Some(name.as_str())
    );
    let long = format!("{name}x");
    let mut v = base();
    v["u"]["username"] = json!(long);
    v["mentions"] = json!([{"_id": "u2", "username": long}]);
    let (out, marks, _) = check(&v);
    let m = parse(&out).unwrap();
    assert!(m.u.username.is_none());
    assert_eq!(m.u.name.as_deref(), Some("Bob"));
    let mention = &m.mentions.unwrap()[0];
    assert_eq!(mention.id, "u2");
    assert!(mention.username.is_none());
    assert!(marks.is_empty());
}

/// 5: `msg` over 1 MiB is cut at a char boundary, `md` dropped, the length kept.
#[test]
fn text_cut_at_a_char_boundary() {
    let msg = format!("{}é", "a".repeat(MAX_TEXT - 1));
    assert_eq!(msg.len(), MAX_TEXT + 1);
    let v = with(
        with(base(), "msg", json!(msg)),
        "md",
        json!([{"type": "PARAGRAPH", "value": [plain("a")]}]),
    );
    let (out, marks, _) = check(&v);
    let m = parse(&out).unwrap();
    assert_eq!(m.msg.len(), MAX_TEXT - 1);
    assert!(m.md.is_none());
    assert_eq!(marks.text_cut, Some((MAX_TEXT + 1) as u64));
    // At the bound nothing is cut.
    let at = "a".repeat(MAX_TEXT);
    let v = with(
        with(base(), "msg", json!(at)),
        "md",
        json!([{"type": "PARAGRAPH", "value": [plain("a")]}]),
    );
    let (out, marks, _) = check(&v);
    assert_eq!(out["msg"].as_str().unwrap().len(), MAX_TEXT);
    assert!(out.get("md").is_some());
    assert!(marks.is_empty());
}

/// 7: membership tails keep the newest entries and the original counts.
#[test]
fn membership_tails() {
    let replies: Vec<String> = (0..30_000).map(|i| format!("user{i:05}")).collect();
    let (out, marks, _) = check(&with(base(), "replies", json!(replies)));
    let m = parse(&out).unwrap();
    let kept = m.replies.unwrap();
    assert_eq!(kept.len(), 20_000);
    assert_eq!(kept[0], "user10000");
    assert_eq!(kept.last().unwrap(), "user29999");
    assert_eq!(marks.replies_total, Some(30_000));

    let starred: Vec<Value> = (0..20_001)
        .map(|i| json!({"_id": format!("s{i}")}))
        .collect();
    let (out, marks, _) = check(&with(base(), "starred", json!(starred)));
    let kept = parse(&out).unwrap().starred.unwrap();
    assert_eq!((kept.len(), kept[0].id.as_str()), (20_000, "s1"));
    assert_eq!(marks.starred_total, Some(20_001));

    let users: Vec<String> = (0..20_000).map(|i| format!("u{i}")).collect();
    let names: Vec<String> = (0..20_000).map(|i| format!("N{i}")).collect();
    let mut reactions = serde_json::Map::new();
    reactions.insert(":big:".into(), json!({"usernames": users, "names": names}));
    for k in 0..299 {
        reactions.insert(format!(":k{k:03}:"), json!({"usernames": ["a"]}));
    }
    let (out, marks, _) = check(&with(base(), "reactions", Value::Object(reactions)));
    let r = parse(&out).unwrap().reactions.unwrap();
    assert_eq!(r.len(), MAX_REACTION_KEYS);
    assert_eq!(marks.more_reactions, 300 - 256);
    let big = &r[":big:"];
    assert_eq!(big.usernames.len(), MAX_REACTION_USERS);
    assert_eq!(big.usernames[0], "u10000");
    let names = big.names.as_ref().unwrap();
    assert_eq!(names.len(), MAX_REACTION_USERS);
    assert_eq!(
        (names[0].as_str(), names.last().unwrap().as_str()),
        ("N10000", "N19999")
    );
    assert_eq!(marks.reaction_totals.get(":big:"), Some(&20_000));
    assert_eq!(marks.reaction_totals.len(), 1);
}

/// Reaction entries over 255 bytes are dropped with their names; an
/// over-long key is dropped and counted.
#[test]
fn reaction_entries() {
    let v = with(
        base(),
        "reactions",
        json!({
            ":a:": {"usernames": ["x", "y".repeat(256), "z"], "names": ["X", "Y", "Z"]},
            "k".repeat(256): {"usernames": ["x"]},
            ":ok:": {"usernames": ["x"], "names": null, "extra": 1},
            ":more:": {"usernames": ["x"], "names": ["X", "Y", "N".repeat(400)]},
            ":bad:": {"usernames": [1]},
        }),
    );
    let (out, marks, _) = check(&v);
    let r = parse(&out).unwrap().reactions.unwrap();
    assert_eq!(r.len(), 3);
    assert_eq!(r[":more:"].names.as_deref(), Some(&["X".to_owned()][..]));
    assert_eq!(r[":a:"].usernames, ["x", "z"]);
    assert_eq!(
        r[":a:"].names.as_deref(),
        Some(&["X".to_owned(), "Z".to_owned()][..])
    );
    assert_eq!(r[":ok:"].usernames, ["x"]);
    assert_eq!(marks.more_reactions, 1);
    assert_eq!(marks.reaction_totals.get(":a:"), Some(&3));
    assert!(out["reactions"][":ok:"].get("extra").is_none());
    // A name is a LABEL, cut; the table says so.
    let v = with(
        base(),
        "reactions",
        json!({":a:": {"usernames": ["x"], "names": ["é".repeat(MAX_LABEL + 1)]}}),
    );
    let name = &parse(&check(&v).0).unwrap().reactions.unwrap()[":a:"]
        .names
        .clone()
        .unwrap()[0];
    assert!(name.ends_with('…') && name.chars().count() == MAX_LABEL);
    let Class::List(names) = REACTION.rule("names").unwrap().class else {
        panic!("names is a list");
    };
    assert!(matches!(names.elem, Elem::Str(Class::Label, MAX_LABEL)));
    assert_eq!((names.max, names.keep), (MAX_REACTION_USERS, Keep::Tail));
}

/// 8: marks from the network are removed at every level; only the cache
/// reads them, and forged ones only add notes.
#[test]
fn marks_only_from_the_cache() {
    let forged = json!({"textCut": 5, "encryptedTooLarge": true, "partHidden": true,
        "cutAttachments": [0, 7], "reactionTotals": {":a:": 9, ":nope:": 3}});
    let mut v = with(base(), MARKS_KEY, forged.clone());
    v["u"][MARKS_KEY] = forged.clone();
    v["attachments"] = json!([{"text": "t", MARKS_KEY: forged.clone(),
        "attachments": [{"text": "n", MARKS_KEY: forged.clone()}]}]);
    v["reactions"] = json!({":a:": {"usernames": ["x"], MARKS_KEY: forged.clone()}});
    v["md"] = json!([{"type": "PARAGRAPH", "value": [plain("hello")]}]);
    let (out, marks, _) = check(&v);
    assert!(marks.is_empty());
    assert!(!serde_json::to_string(&out).unwrap().contains(MARKS_KEY));
    for g in [
        from_value::<Gated>(v.clone(), &MESSAGE).unwrap(),
        from_ref::<Gated>(&v, &MESSAGE).unwrap(),
    ] {
        assert!(g.marks.is_empty());
    }
    // A cached row with forged marks: the notes are there, the content too.
    let g = from_cache::<Gated>(v.clone(), &MESSAGE).unwrap();
    assert_eq!(g.marks.text_cut, Some(5));
    assert!(g.marks.encrypted_too_large && g.marks.part_hidden);
    assert_eq!(g.marks.cut_attachments, [0]);
    assert_eq!(g.marks.reaction_totals.len(), 1);
    assert_eq!(g.msg.msg, "hello");
    assert!(g.msg.md.is_some());
    assert_eq!(g.msg.attachments.unwrap()[0].text.as_deref(), Some("t"));
    // Unreadable stored marks read as none.
    let g =
        from_cache::<Gated>(with(base(), MARKS_KEY, json!({"textCut": "x"})), &MESSAGE).unwrap();
    assert!(g.marks.is_empty());
}

/// 11: unknown keys are removed before weighing: 1 MiB of them does not
/// change what a message near its budget keeps.
#[test]
fn unknown_keys_do_not_count() {
    let v = quotes(4);
    let mut noisy = v.clone();
    for i in 0..1024 {
        noisy[format!("junk{i}")] = json!("j".repeat(1024));
    }
    noisy["attachments"][1]["junk"] = json!({"deep": vec!["x"; 100]});
    noisy["u"]["junk"] = json!("j".repeat(4096));
    let (a, ma, wa) = check(&v);
    let (b, mb, wb) = check(&noisy);
    assert!(a == b);
    assert_eq!((ma, wa), (mb, wb));
}

/// Every class at its bound and one past it.
#[test]
fn classes_at_their_bounds() {
    type Case = (
        &'static str,
        usize,
        fn(usize) -> Value,
        fn(&Message) -> Option<usize>,
    );
    let s = |n: usize| json!("x".repeat(n));
    let cases: &[Case] = &[
        ("emoji", MAX_TOKEN, s, |m| m.emoji.as_ref().map(String::len)),
        ("role", MAX_TOKEN, s, |m| m.role.as_ref().map(String::len)),
        ("e2e", 64, s, |m| m.e2e.as_ref().map(String::len)),
        ("avatar", MAX_URL, s, |m| m.avatar.as_ref().map(String::len)),
        ("token", MAX_TOKEN, s, |m| m.token.as_ref().map(String::len)),
    ];
    for (key, bound, make, get) in cases {
        let m = parse(&check(&with(base(), key, make(*bound))).0).unwrap();
        assert_eq!(get(&m), Some(*bound), "{key}");
        let m = parse(&check(&with(base(), key, make(bound + 1))).0).unwrap();
        assert_eq!(get(&m), None, "{key}");
    }
    // LABEL: characters, cut with '…' to the bound.
    let m = parse(&check(&with(base(), "alias", json!("é".repeat(MAX_LABEL)))).0).unwrap();
    assert_eq!(m.alias.unwrap().chars().count(), MAX_LABEL);
    let m = parse(&check(&with(base(), "alias", json!("é".repeat(MAX_LABEL + 1)))).0).unwrap();
    let alias = m.alias.unwrap();
    assert_eq!(alias.chars().count(), MAX_LABEL);
    assert!(alias.ends_with('…'));
    // PROSE: bytes, cut with '…'.
    let (out, ..) = check(&with(base(), "comment", s(MAX_PROSE)));
    assert_eq!(out["comment"].as_str().unwrap().len(), MAX_PROSE);
    let (out, ..) = check(&with(base(), "comment", s(MAX_PROSE + 1)));
    let c = out["comment"].as_str().unwrap();
    assert!(c.len() <= MAX_PROSE && c.ends_with('…'));
    // File name: 1 KiB, cut at a grapheme boundary with '…'.
    let file = |n: usize| json!({"_id": "f", "name": "n".repeat(n)});
    let (out, ..) = check(&with(base(), "file", file(1024)));
    assert_eq!(out["file"]["name"].as_str().unwrap().len(), 1024);
    let (out, ..) = check(&with(base(), "file", file(1025)));
    let n = out["file"]["name"].as_str().unwrap();
    assert!(n.len() <= 1024 && n.ends_with('…'));
    // Attachment strings.
    let att = |k: &str, n: usize| with(base(), "attachments", json!([{k: "x".repeat(n)}]));
    for (k, bound, exact) in [
        ("image_url", MAX_URL, true),
        ("image_preview", 64 * 1024, true),
        ("color", MAX_TOKEN, true),
        ("fileId", MAX_ID, true),
        ("title", 1000, false),
        ("author_name", MAX_LABEL, false),
        ("pretext", MAX_PROSE, false),
    ] {
        let (out, ..) = check(&att(k, bound));
        assert_eq!(
            out["attachments"][0][k].as_str().unwrap().len(),
            bound,
            "{k}"
        );
        let (out, marks, _) = check(&att(k, bound + 1));
        let got = &out["attachments"][0][k];
        if exact {
            assert!(got.is_null(), "{k}");
        } else {
            assert!(got.as_str().unwrap().ends_with('…'), "{k}");
        }
        assert!(marks.cut_attachments.is_empty(), "{k}");
    }
    // Attachment TEXT: cut, marked with the top-level index, its md dropped.
    let mut v = base();
    v["attachments"] = json!([
        {"text": "short"},
        {"attachments": [{"description": "d".repeat(MAX_TEXT + 1),
            "descriptionMd": [{"type": "PARAGRAPH", "value": [plain("d")]}]}]},
        {"text": "t".repeat(MAX_TEXT), "md": [{"type": "PARAGRAPH", "value": [plain("t")]}]},
    ]);
    let (out, marks, _) = check(&v);
    assert_eq!(marks.cut_attachments, [1]);
    let nested = &out["attachments"][1]["attachments"][0];
    assert_eq!(nested["description"].as_str().unwrap().len(), MAX_TEXT);
    assert!(nested.get("descriptionMd").is_none());
    assert!(out["attachments"][2].get("md").is_some());
    // VALUE: whole up to its size, absent past it; depth 16.
    let sized = |n: usize| json!({"k": "v".repeat(n)});
    let size = |n: usize| super::walk::json_size(&sized(n), usize::MAX, usize::MAX).unwrap();
    let n = (0..5000).find(|n| size(*n) == 4 * 1024).unwrap();
    let (out, ..) = check(&with(base(), "bot", sized(n)));
    assert!(out.get("bot").is_some());
    let (out, ..) = check(&with(base(), "bot", sized(n + 1)));
    assert!(out.get("bot").is_none());
    let mut deep = json!(1);
    for _ in 0..15 {
        deep = json!([deep]);
    }
    let (out, ..) = check(&with(base(), "customFields", deep.clone()));
    assert!(out.get("customFields").is_some());
    let (out, ..) = check(&with(base(), "customFields", json!([deep])));
    assert!(out.get("customFields").is_none());
    // `content` over 1 MiB: absent, `encrypted_too_large`.
    let content = |n: usize| json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "c".repeat(n)});
    let (out, marks, _) = check(&with(base(), "content", content(1000)));
    assert!(out.get("content").is_some() && marks.is_empty());
    let (out, marks, _) = check(&with(base(), "content", content(MAX_TEXT)));
    assert!(out.get("content").is_none());
    assert!(marks.encrypted_too_large);
    // A blocks value over 256 KiB: absent, `part_hidden`.
    let (out, marks, _) = check(&with(base(), "blocks", json!(["b".repeat(256 * 1024)])));
    assert!(out.get("blocks").is_none() && marks.part_hidden);
    // A lenient date, number or boolean over its fixed size is absent.
    let (out, ..) = check(&with(base(), "ts", json!("1".repeat(300))));
    assert!(out.get("ts").is_none());
}

/// Lists at their counts and one past.
#[test]
fn lists_at_their_counts() {
    let n_of = |v: &Value, k: &str| v[k].as_array().map_or(0, Vec::len);
    type Make = fn(usize) -> Value;
    let cases: &[(&str, usize, Make, bool)] = &[
        (
            "files",
            64,
            |i| json!({"_id": format!("f{i}"), "name": "n"}),
            true,
        ),
        (
            "urls",
            100,
            |i| json!({"url": format!("https://e.org/{i}"), "meta": {"ogTitle": "T"}}),
            true,
        ),
        // A link without preview data shows no card: dropped silently.
        (
            "urls",
            100,
            |i| json!({"url": format!("https://e.org/{i}"), "meta": {}}),
            false,
        ),
    ];
    for (key, max, make, hidden) in cases {
        let list: Vec<Value> = (0..*max).map(make).collect();
        let (out, marks, _) = check(&with(base(), key, json!(list)));
        assert_eq!(n_of(&out, key), *max, "{key}");
        assert!(marks.is_empty());
        let list: Vec<Value> = (0..=*max).map(make).collect();
        let (out, marks, _) = check(&with(base(), key, json!(list)));
        assert_eq!(n_of(&out, key), *max, "{key}");
        assert_eq!(marks.part_hidden, *hidden, "{key}");
        // The head is kept.
        assert_eq!(out[key][0], list[0]);
    }
    // Bad entries are dropped, the others kept.
    let v = with(
        base(),
        "mentions",
        json!([{"_id": "i".repeat(256)}, {"_id": "ok"}, 5, {"_id": 5}]),
    );
    let m = parse(&check(&v).0).unwrap();
    assert_eq!(m.mentions.unwrap().len(), 1);
    let long = "u".repeat(MAX_URL + 1);
    let v = with(
        base(),
        "urls",
        json!([{"url": long, "meta": {"ogTitle": "T"}}, {"url": "ok"}]),
    );
    let (out, marks, _) = check(&v);
    assert_eq!(n_of(&out, "urls"), 1);
    assert!(marks.part_hidden);
    // A dropped entry is marked only if the client would show it: preview
    // data or an image, and no `ignoreParse`.
    for (entry, hidden) in [
        (json!({"url": long}), false),
        (json!({"url": long, "meta": {"ogTitle": 5}}), false),
        (
            json!({"url": long, "meta": {"ogTitle": "T"}, "ignoreParse": true}),
            false,
        ),
        (
            json!({"url": long, "meta": {}, "headers": {"contentType": "image/png"}}),
            true,
        ),
        (
            json!({"url": long, "headers": {"contentType": "text/html"}}),
            false,
        ),
    ] {
        let (out, marks, _) = check(&with(base(), "urls", json!([entry, {"url": "ok"}])));
        assert_eq!(n_of(&out, "urls"), 1);
        assert_eq!(marks.part_hidden, hidden, "{entry:.80}");
    }
    // `meta`: 32 string entries of up to 8 KiB, the preview keys first.
    let mut meta = serde_json::Map::new();
    for i in 0..MAX_META_ENTRIES {
        meta.insert(format!("k{i:02}"), json!("v"));
    }
    let v = with(base(), "urls", json!([{"url": "u", "meta": meta.clone()}]));
    let (out, marks, _) = check(&v);
    assert_eq!(
        out["urls"][0]["meta"].as_object().unwrap().len(),
        MAX_META_ENTRIES
    );
    assert!(marks.is_empty());
    // Past 32, and over 8 KiB, an entry no preview reads is dropped silently.
    meta.insert("k99".into(), json!("v"));
    meta.insert("k00".into(), json!("m".repeat(MAX_URL + 1)));
    let (out, marks, _) = check(&with(
        base(),
        "urls",
        json!([{"url": "u", "meta": meta.clone()}]),
    ));
    let kept = out["urls"][0]["meta"].as_object().unwrap();
    assert_eq!(kept.len(), MAX_META_ENTRIES);
    assert!(!kept.contains_key("k00"));
    assert!(marks.is_empty(), "{marks:?}");
    // The preview keys are kept before the others, whatever their order.
    meta.insert("twitterTitle".into(), json!("T"));
    let (out, marks, _) = check(&with(
        base(),
        "urls",
        json!([{"url": "u", "meta": meta.clone()}]),
    ));
    let kept = out["urls"][0]["meta"].as_object().unwrap();
    assert_eq!(kept.len(), MAX_META_ENTRIES);
    assert_eq!(kept["twitterTitle"], "T");
    assert!(marks.is_empty(), "{marks:?}");
    // A preview entry over 8 KiB is shown data: marked.
    meta.insert("ogTitle".into(), json!("m".repeat(MAX_URL + 1)));
    let (out, marks, _) = check(&with(base(), "urls", json!([{"url": "u", "meta": meta}])));
    assert!(out["urls"][0]["meta"].get("ogTitle").is_none());
    assert!(marks.part_hidden);
    // Attachment fields: 64.
    let fields: Vec<Value> = (0..65)
        .map(|i| json!({"title": format!("t{i}"), "value": i}))
        .collect();
    let (out, ..) = check(&with(base(), "attachments", json!([{"fields": fields}])));
    assert_eq!(
        out["attachments"][0]["fields"].as_array().unwrap().len(),
        64
    );
    let v = with(
        base(),
        "attachments",
        json!([{"fields": [{"title": "a", "value": "v".repeat(20_000)},
            {"title": "b", "value": {"o": 1}}, {"title": "c", "value": true}]}]),
    );
    let (out, ..) = check(&v);
    let f = &out["attachments"][0]["fields"];
    assert!(f[0]["value"].as_str().unwrap().len() <= 16 * 1024);
    assert!(f[1].get("value").is_none());
    assert_eq!(f[2]["value"], json!(true));
    // e2eMentions: 64 each, over-long entries dropped.
    let users: Vec<String> = (0..65).map(|i| format!("@u{i}")).collect();
    let v = with(
        base(),
        "e2eMentions",
        json!({"e2eUserMentions": users, "e2eChannelMentions": ["#a", "c".repeat(256)]}),
    );
    let m = parse(&check(&v).0).unwrap();
    let e = m.e2e_mentions.unwrap();
    assert_eq!(
        (e.e2e_user_mentions.len(), e.e2e_channel_mentions.len()),
        (64, 1)
    );
}

/// Attachments: 128 per level, 512 in all, depth 4.
#[test]
fn attachment_structure() {
    let flat =
        |n: usize| -> Vec<Value> { (0..n).map(|i| json!({"title": format!("a{i}")})).collect() };
    let (out, marks, _) = check(&with(base(), "attachments", json!(flat(128))));
    assert_eq!(out["attachments"].as_array().unwrap().len(), 128);
    assert!(marks.is_empty());
    let (out, marks, _) = check(&with(base(), "attachments", json!(flat(129))));
    assert_eq!(out["attachments"].as_array().unwrap().len(), 128);
    assert_eq!(marks.more_attachments, 1);
    // 512 in all: 4 top-level ones with 127 nested each are 512; a fifth is dropped.
    let tree: Vec<Value> = (0..5)
        .map(|i| json!({"title": format!("t{i}"), "attachments": flat(127)}))
        .collect();
    let (out, marks, _) = check(&with(base(), "attachments", json!(tree)));
    let top = out["attachments"].as_array().unwrap();
    assert_eq!(top.len(), 4);
    assert_eq!(MAX_ATTACHMENTS, 4 * 128);
    assert_eq!(marks.more_attachments, 1);
    assert!(
        top.iter()
            .all(|a| a["attachments"].as_array().unwrap().len() == 127)
    );
    // Depth 4 kept, the fifth level dropped.
    let mut a = json!({"title": "leaf"});
    for _ in 0..MAX_ATTACHMENT_DEPTH {
        a = json!({"title": "level", "attachments": [a]});
    }
    let (out, marks, _) = check(&with(base(), "attachments", json!([a])));
    let mut at = &out["attachments"][0];
    let mut depth = 1;
    while let Some(next) = at.get("attachments").and_then(|n| n.get(0)) {
        at = next;
        depth += 1;
    }
    assert_eq!(depth, MAX_ATTACHMENT_DEPTH);
    assert!(at.get("attachments").is_none());
    assert!(marks.is_empty());
    const { assert!(MAX_ATTACHMENTS_PER_LEVEL == 128) };
}

/// Budget order: past the budget, attachments are dropped with
/// `more_attachments`, displayed parts with `part_hidden`, value fields
/// silently; the text stays.
#[test]
fn budget_drops_in_order() {
    // Ten attachments of a megabyte of text each: about seven fit.
    let atts: Vec<Value> = (0..10)
        .map(|i| json!({"title": format!("a{i}"), "text": "t".repeat(1_000_000)}))
        .collect();
    let urls: Vec<Value> = (0..100)
        .map(|i| json!({"url": format!("https://e.org/{i}/{}", "u".repeat(8_000))}))
        .collect();
    let mut v = base();
    v["msg"] = json!("m".repeat(MAX_TEXT));
    v["attachments"] = json!(atts);
    v["urls"] = json!(urls);
    v["blocks"] = json!(["b".repeat(200_000)]);
    v["bot"] = json!({"i": "b"});
    let (out, marks, weight) = check(&v);
    assert!(weight as usize <= MESSAGE.budget, "{weight}");
    assert_eq!(out["msg"].as_str().unwrap().len(), MAX_TEXT);
    let kept = out["attachments"].as_array().unwrap().len();
    assert!((5..10).contains(&kept), "{kept}");
    assert_eq!(marks.more_attachments as usize, 10 - kept);
    let urls = out["urls"].as_array().map_or(0, Vec::len);
    assert!(urls < 100, "{urls}");
    assert!(marks.part_hidden);
    assert!(out.get("blocks").is_none());
    // Link entries cut by the budget are marked only if one would show a card.
    let mut plain_links = v.clone();
    plain_links.as_object_mut().unwrap().remove("blocks");
    let (out, marks, _) = check(&plain_links);
    assert!(out["urls"].as_array().map_or(0, Vec::len) < 100);
    assert!(!marks.part_hidden, "{marks:?}");
    let cards: Vec<Value> = (0..100)
        .map(|i| {
            json!({"url": format!("https://e.org/{i}/{}", "u".repeat(8_000)),
                "meta": {"ogTitle": "T"}})
        })
        .collect();
    let (out, marks, _) = check(&with(plain_links, "urls", json!(cards)));
    assert!(out["urls"].as_array().map_or(0, Vec::len) < 100);
    assert!(marks.part_hidden);
    // With room to spare nothing is dropped.
    let mut small = v.clone();
    small["attachments"] = json!([{"text": "t"}]);
    let (out, marks, _) = check(&small);
    assert!(marks.is_empty(), "{marks:?}");
    assert_eq!(out["urls"].as_array().unwrap().len(), 100);
    assert!(out.get("blocks").is_some() && out.get("bot").is_some());
}

/// `mentions` and `channels` keep their head within their shared 512 KiB.
/// An entry weighs its string bytes plus `ID_ENTRY_COST`, so the server's
/// entries keep their count; long names are still cut by the share.
#[test]
fn references_share_their_budget() {
    // The server's shapes: users `{_id, username, name, type}`, channels
    // `{_id, name, fname}`.
    let user = |i: usize, name: &str| {
        json!({"_id": format!("{i:017}"), "username": format!("user{i}"), "name": name,
            "type": "user"})
    };
    let mentions: Vec<Value> = (0..4_097).map(|i| user(i, "Firstname Lastname")).collect();
    let (out, marks, _) = check(&with(base(), "mentions", json!(mentions)));
    let kept = out["mentions"].as_array().unwrap();
    assert_eq!(kept.len(), 4_096);
    assert_eq!(kept[..], mentions[..4_096]);
    assert!(marks.mentions_cut);
    let (out, marks, _) = check(&with(base(), "mentions", json!(&mentions[..4_096])));
    assert_eq!(out["mentions"].as_array().unwrap().len(), 4_096);
    assert!(marks.is_empty(), "{marks:?}");
    let channels: Vec<Value> = (0..4_097)
        .map(|i| json!({"_id": format!("{i:017}"), "name": format!("c{i}"), "fname": "Channel"}))
        .collect();
    let (out, ..) = check(&with(base(), "channels", json!(channels)));
    assert_eq!(out["channels"].as_array().unwrap().len(), 4_096);
    // Names of 1,000 characters (cut to 300 and '…') are cut by the share.
    let long: Vec<Value> = (0..4_096).map(|i| user(i, &"n".repeat(1_000))).collect();
    let (out, marks, _) = check(&with(base(), "mentions", json!(long)));
    let kept = out["mentions"].as_array().unwrap();
    assert!(kept.len() > 500 && kept.len() < 4_096, "{}", kept.len());
    assert_eq!(kept[0]["_id"], long[0]["_id"]);
    assert_eq!(kept.last().unwrap()["_id"], long[kept.len() - 1]["_id"]);
    let r = MESSAGE_TABLE.rule("mentions").unwrap();
    assert!(super::walk::field_weight_for_tests(r, &out["mentions"]) <= 512 << 10);
    assert!(marks.mentions_cut);
    let mut rest = marks.clone();
    rest.mentions_cut = false;
    assert!(rest.is_empty(), "{marks:?}");
    // A few are kept whole.
    let (out, ..) = check(&with(base(), "mentions", json!(&mentions[..100])));
    assert_eq!(out["mentions"].as_array().unwrap().len(), 100);
}

/// `content` is kept whole up to its weight cap, not by the budget: a
/// forged value of many small JSON values within the 1 MiB JSON bound is
/// removed with `encrypted_too_large` and the message keeps its other parts;
/// a v2 ciphertext at the JSON bound is kept.
#[test]
fn content_is_capped_by_weight() {
    let mut v = base();
    v["md"] = json!([{"type": "PARAGRAPH", "value": [plain("hi")]}]);
    v["reactions"] = json!({":+1:": {"usernames": ["alice"]}});
    v["mentions"] = json!([{"_id": "u2", "username": "alice", "name": "Alice", "type": "user"}]);
    v["attachments"] = json!([{"title": "card", "text": "t"}]);
    // 174,762 nulls (checker A) and 104,857 one-key maps (the verifier):
    // each at the JSON bound, 44.7 MB and 53.8 MB of weight.
    let forged = [
        Value::Array(vec![Value::Null; 174_762]),
        Value::Array(vec![json!({"a": {}}); 104_857]),
    ];
    for content in forged {
        let size = super::walk::json_size(&content, usize::MAX, usize::MAX).unwrap();
        assert!(size <= MAX_TEXT && size + 10 > MAX_TEXT, "{size}");
        let (out, marks, weight) = check(&with(v.clone(), "content", content));
        assert!(out.get("content").is_none());
        let mut rest = marks.clone();
        rest.encrypted_too_large = false;
        assert!(marks.encrypted_too_large && rest.is_empty(), "{marks:?}");
        let m = parse(&out).unwrap();
        assert!(m.md.is_some());
        assert_eq!(m.reactions.unwrap()[":+1:"].usernames, ["alice"]);
        assert_eq!(m.mentions.unwrap().len(), 1);
        assert_eq!(m.attachments.unwrap().len(), 1);
        assert!(weight as usize <= MESSAGE.budget, "{weight}");
    }
    // A legitimate v2 `content` whose ciphertext fills the JSON bound.
    let v2 = |n: usize| {
        json!({"algorithm": "rc.v2.aes-sha2", "kid": "k".repeat(12), "iv": "i".repeat(16),
            "ciphertext": "c".repeat(n)})
    };
    let size = |n: usize| super::walk::json_size(&v2(n), usize::MAX, usize::MAX).unwrap();
    let n = MAX_TEXT - size(0);
    assert_eq!(size(n), MAX_TEXT);
    let enc = with(with(v.clone(), "t", json!("e2e")), "content", v2(n));
    let (out, marks, weight) = check(&enc);
    assert_eq!(out["content"], v2(n));
    assert!(marks.is_empty(), "{marks:?}");
    assert!(out.get("md").is_some() && out.get("reactions").is_some());
    assert!(weight as usize <= MESSAGE.budget, "{weight}");
}

/// The network walk and the cache give equal marks: reaction totals of keys
/// the budget removed are not kept on either path.
#[test]
fn reaction_totals_match_the_cache() {
    let mut reactions = serde_json::Map::new();
    for k in 0..50 {
        let users: Vec<String> = (0..10_001).map(|i| format!("u{i:05}")).collect();
        reactions.insert(format!(":k{k:02}:"), json!({"usernames": users}));
    }
    // `check` compares the marks of the network walk with the cache's.
    let (out, marks, _) = check(&with(base(), "reactions", Value::Object(reactions)));
    let kept = out["reactions"].as_object().unwrap();
    assert!(kept.len() < 50 && !kept.is_empty(), "{}", kept.len());
    assert_eq!(marks.more_reactions as usize, 50 - kept.len());
    assert!(marks.reaction_totals.keys().all(|k| kept.contains_key(k)));
    assert_eq!(marks.reaction_totals.len(), kept.len());
}

thread_local! {
    /// Stored attachment indexes merged by [`Counted`] on this thread.
    static MERGED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `MessageMarks` that count the attachment indexes they merge.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
struct Counted(MessageMarks);

impl Marks for Counted {
    fn note(&mut self, note: &Note) {
        self.0.note(note);
    }
    fn merge(&mut self, other: &Self) {
        MERGED.with(|c| c.set(c.get() + other.0.cut_attachments.len()));
        self.0.merge(&other.0);
    }
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    fn fit_to(&mut self, walked: &Value) {
        self.0.fit_to(walked);
    }
}

struct CountedMarks(MessageMarks);

impl Bounded for CountedMarks {
    type Marks = Counted;
    fn from_walked(_: Value, marks: Counted, _: u32) -> serde_json::Result<Self> {
        Ok(Self(marks.0))
    }
}

/// Stored marks are fitted to the walked record before they are merged: a
/// forged row of 200,000 descending attachment indexes (each inserted at
/// the front: 2·10¹⁰ element moves) merges only the record's two.
#[test]
fn stored_marks_are_fitted_before_the_merge() {
    let forged: Vec<u32> = (0..200_000).rev().collect();
    let mut v = with(base(), "attachments", json!([{"text": "a"}, {"text": "b"}]));
    v[MARKS_KEY] = json!({"cutAttachments": forged});
    MERGED.with(|c| c.set(0));
    let m = from_cache::<CountedMarks>(v, &MESSAGE).unwrap();
    assert_eq!(m.0.cut_attachments, [0, 1]);
    assert!(MERGED.with(std::cell::Cell::get) <= 2);
}

/// A stored total is kept only above the length of the list it counts: a
/// forged or stale row never lowers a shown count.
#[test]
fn stored_totals_never_lower_a_listed_count() {
    let row = |totals: Value| {
        json!({
            "_id": "M", "rid": "R", "msg": "hi", "u": {"_id": "a", "username": "a"},
            "reactions": {":x:": {"usernames": ["a", "b", "c"]}},
            "replies": ["a", "b"], "starred": [{"_id": "a"}],
            MARKS_KEY: totals,
        })
    };
    let low = from_cache::<Gated>(
        row(json!({"reactionTotals": {":x:": 1}, "repliesTotal": 1, "starredTotal": 0})),
        &MESSAGE,
    )
    .unwrap();
    assert!(low.marks.reaction_totals.is_empty(), "{:?}", low.marks);
    assert_eq!(low.marks.replies_total, None);
    assert_eq!(low.marks.starred_total, None);
    let equal = from_cache::<Gated>(
        row(json!({"reactionTotals": {":x:": 3}, "repliesTotal": 2, "starredTotal": 1})),
        &MESSAGE,
    )
    .unwrap();
    assert!(equal.marks.reaction_totals.is_empty(), "{:?}", equal.marks);
    assert_eq!(equal.marks.replies_total, None);
    assert_eq!(equal.marks.starred_total, None);
    let high = from_cache::<Gated>(
        row(json!({"reactionTotals": {":x:": 5}, "repliesTotal": 30_000, "starredTotal": 2})),
        &MESSAGE,
    )
    .unwrap();
    assert_eq!(high.marks.reaction_totals.get(":x:"), Some(&5));
    assert_eq!(high.marks.replies_total, Some(30_000));
    assert_eq!(high.marks.starred_total, Some(2));
}

/// `json_size` checks its limit before it holds a wide value's entries.
#[test]
fn json_size_holds_no_wide_value() {
    let wide = Value::Array(vec![Value::Null; 1_000_000]);
    assert_eq!(super::walk::json_size_peak(&wide, 1024, 16), (None, 1));
    let mut o = serde_json::Map::new();
    for i in 0..100_000 {
        o.insert(format!("k{i}"), Value::Null);
    }
    assert_eq!(
        super::walk::json_size_peak(&Value::Object(o), 1024, 16),
        (None, 1)
    );
    // Within the limit the size is as before.
    let v = json!({"a": [1, "x", null], "b": {}});
    assert_eq!(
        super::walk::json_size(&v, usize::MAX, 16),
        Some(2 + 5 + 2 + 3 + 20 + 3 + 5 + 5 + 2)
    );
}

/// A `file` dropped for an over-long `_id` is marked as an entry of `files` is.
#[test]
fn dropped_file_is_marked() {
    let (out, marks, _) = check(&with(
        base(),
        "file",
        json!({"_id": "f".repeat(256), "name": "a.png"}),
    ));
    assert!(out.get("file").is_none());
    assert!(marks.part_hidden);
}

/// The model's tolerance of wrong JSON types is kept: a record the model
/// accepts today is accepted after the walk with the same content, and one
/// it rejects is still rejected.
#[test]
fn wrong_types_are_handled_as_the_models_handle_them() {
    let wrong = [
        json!(null),
        json!(5),
        json!(-1),
        json!(1.5),
        json!(true),
        json!("s"),
        json!([]),
        json!([1]),
        json!({}),
        json!({"a": 1}),
    ];
    // (table, where its object sits in a message)
    type Place = Box<dyn Fn(Value) -> Value>;
    let places: Vec<(&Table, Place)> = vec![
        (&MESSAGE_TABLE, Box::new(|_| base())),
        (&AUTHOR, Box::new(|o| with(base(), "u", o))),
        (&USER_REF, Box::new(|o| with(base(), "editedBy", o))),
        (
            &ATTACHMENT,
            Box::new(|o| with(base(), "attachments", json!([o, {"title": "next"}]))),
        ),
        (
            &ATTACHMENT,
            Box::new(|o| with(base(), "attachments", json!([{"attachments": [o]}]))),
        ),
        (&FILE_INFO, Box::new(|o| with(base(), "files", json!([o])))),
        (&FILE_INFO, Box::new(|o| with(base(), "file", o))),
        (&MENTION, Box::new(|o| with(base(), "mentions", json!([o])))),
        (
            &CHANNEL_REF,
            Box::new(|o| with(base(), "channels", json!([o]))),
        ),
        (&ID_REF, Box::new(|o| with(base(), "starred", json!([o])))),
        (&MESSAGE_URL, Box::new(|o| with(base(), "urls", json!([o])))),
        (
            &URL_HEADERS,
            Box::new(|o| with(base(), "urls", json!([{"url": "u", "headers": o}]))),
        ),
        (
            &DIMENSIONS,
            Box::new(|o| with(base(), "attachments", json!([{"image_dimensions": o}]))),
        ),
        (
            &ATTACHMENT_FIELD,
            Box::new(|o| with(base(), "attachments", json!([{"fields": [o]}]))),
        ),
        (
            &TRANSFER_DATA,
            Box::new(|o| with(base(), "transferData", o)),
        ),
        (
            &TRANSFER_ACTOR,
            Box::new(|o| with(base(), "transferData", json!({"transferredBy": o}))),
        ),
        (
            &DEPARTMENT_REF,
            Box::new(|o| with(base(), "transferData", json!({"department": o}))),
        ),
        (&E2E_MENTIONS, Box::new(|o| with(base(), "e2eMentions", o))),
        (
            &REACTION,
            Box::new(|o| with(base(), "reactions", json!({":a:": o}))),
        ),
    ];
    let mut cases = 0;
    for (table, place) in &places {
        let root = std::ptr::eq(*table, &MESSAGE_TABLE);
        for rule in table.rules {
            for w in &wrong {
                // serde reads a struct from an array by position; the walk
                // takes an array where an object is expected as the wrong
                // type (Rocket.Chat never sends one).
                let object_slot = matches!(rule.class, Class::Object(_) | Class::Reactions(_))
                    || (rule.key == "reactions");
                if w.is_array() && object_slot {
                    continue;
                }
                let v = if root {
                    with(base(), rule.key, w.clone())
                } else {
                    let mut o = json!({"_id": "x", "url": "u", "title": "t"});
                    if std::ptr::eq(*table, &DIMENSIONS) {
                        o = json!({"width": 1, "height": 2});
                    }
                    if std::ptr::eq(*table, &REACTION) || std::ptr::eq(*table, &E2E_MENTIONS) {
                        o = json!({});
                    }
                    o[rule.key] = w.clone();
                    place(o)
                };
                let mut before = parse(&v);
                // `meta` keeps string entries only (design §3.4); only they are read.
                if rule.key == "meta"
                    && let Some(u) = before.as_mut().and_then(|m| m.urls.as_mut())
                {
                    for x in u {
                        x.meta.retain(|_, e| e.is_string());
                    }
                }
                // A field `value` is a string, a number or a boolean (design §3.4).
                if std::ptr::eq(*table, &ATTACHMENT_FIELD)
                    && let Some(a) = before.as_mut().and_then(|m| m.attachments.as_mut())
                {
                    for f in a.iter_mut().flat_map(|a| a.fields.iter_mut().flatten()) {
                        if !(f.value.is_string() || f.value.is_number() || f.value.is_boolean()) {
                            f.value = Value::Null;
                        }
                    }
                }
                let after = match walk_ref::<MessageMarks>(&v, &MESSAGE) {
                    Ok((out, _)) => {
                        check(&v);
                        parse(&out)
                    }
                    Err(_) => {
                        assert!(rule.over == Over::Refuse, "{}.{}", table.name, rule.key);
                        None
                    }
                };
                assert!(
                    before == after,
                    "{}.{} = {w}: before {:?}, after {:?}",
                    table.name,
                    rule.key,
                    before.is_some(),
                    after.is_some()
                );
                cases += 1;
            }
        }
    }
    assert!(cases > 1000, "{cases}");
}

/// Ordinary data: every message of the captured fixtures passes the walk
/// with empty marks (the synthetic deep tree only with `md_dropped`) and
/// deserializes to the same `Message` as without it.
#[test]
fn fixtures_pass_unchanged() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut dirs = vec![dir];
    let mut seen = 0;
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                dirs.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(&std::fs::read_to_string(&p).unwrap()) else {
                continue;
            };
            let mut stack = vec![&v];
            while let Some(x) = stack.pop() {
                match x {
                    Value::Array(a) => stack.extend(a),
                    Value::Object(o) => {
                        let is_message = o.get("_id").is_some_and(Value::is_string)
                            && o.get("rid").is_some_and(Value::is_string)
                            && o.contains_key("msg");
                        if is_message {
                            seen += 1;
                            let (out, marks, _) = check(x);
                            // Its tree is over the depth `md::normalize` takes.
                            let deep = p.ends_with("synthetic_my_messages_deep_md.json");
                            let expected = MessageMarks {
                                md_dropped: deep,
                                ..MessageMarks::default()
                            };
                            assert!(marks == expected, "{}: {marks:?}", p.display());
                            // A walked record carries no marks of its own.
                            let mut again = parse(&out);
                            if let Some(m) = again.as_mut() {
                                m.bounded.md_dropped = deep;
                            }
                            assert!(again == parse(x), "{}: {}", p.display(), o["_id"]);
                            assert!(parse(x).is_some(), "{}", p.display());
                        }
                        stack.extend(o.values());
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(seen > 100, "{seen}");
}

/// Errors carry field names and lengths only.
#[test]
fn errors_carry_no_content() {
    let secret = format!("secret{}", "s".repeat(300));
    let e = from_value::<Gated>(with(base(), "_id", json!(secret)), &MESSAGE).unwrap_err();
    assert!(!e.to_string().contains("secret") && !format!("{e:?}").contains("secret"));
    let e = from_value::<Gated>(with(base(), "alias", json!({"secret": 1})), &MESSAGE).unwrap_err();
    assert!(matches!(e, GateError::Invalid(_)));
    assert!(!e.to_string().contains("secret") && !format!("{e:?}").contains("secret"));
    let e =
        from_value::<Gated>(with(base(), "alias", json!(["secretvalue"])), &MESSAGE).unwrap_err();
    assert!(!format!("{e} {e:?}").contains("secretvalue"));
}

/// A capped part is apart from the budget: `content` at its cap leaves the
/// whole 8 MiB to the parts after it, so 128 attachments of 60,000 bytes
/// (about 7.4 MiB) are all kept; the record weighs at most its budget plus
/// the cap.
#[test]
fn a_capped_part_leaves_the_budget_to_later_parts() {
    let v2 = |n: usize| {
        json!({"algorithm": "rc.v2.aes-sha2", "kid": "k".repeat(12), "iv": "i".repeat(16),
            "ciphertext": "c".repeat(n)})
    };
    let size = |n: usize| super::walk::json_size(&v2(n), usize::MAX, usize::MAX).unwrap();
    let content = v2(MAX_TEXT - size(0));
    let atts: Vec<Value> = (0..128)
        .map(|i| json!({"title": format!("a{i}"), "text": "t".repeat(60_000)}))
        .collect();
    let mut v = with(base(), "t", json!("e2e"));
    v["content"] = content.clone();
    v["attachments"] = json!(atts);
    let (out, marks, weight) = check(&v);
    assert_eq!(out["content"], content);
    assert_eq!(out["attachments"].as_array().unwrap().len(), 128);
    assert!(marks.is_empty(), "{marks:?}");
    assert!(weight as usize > MESSAGE.budget, "{weight}");
    assert!(u64::from(weight) <= MESSAGE.budget as u64 + MAX_CONTENT_WEIGHT);
}

/// `mentions_cut`: set when an entry is lost past the count, past the
/// share, or for an over-long field (an id of 256 bytes); in the light
/// last message too (past its 1,024 entries, or 255-byte usernames past
/// its share). Merged, kept by `fit_to` only with a list, stored as
/// `mentionsCut` and only when set.
#[test]
fn mentions_cut_marks() {
    let entry = |i: usize| json!({"_id": format!("u{i}"), "username": format!("user{i}")});
    let list = |n: usize| json!((0..n).map(entry).collect::<Vec<_>>());
    let (_, marks, _) = check(&with(base(), "mentions", list(100)));
    assert!(!marks.mentions_cut);
    let (out, marks, _) = check(&with(base(), "mentions", list(4_097)));
    assert_eq!(out["mentions"].as_array().unwrap().len(), 4_096);
    assert!(marks.mentions_cut);
    let v = with(
        base(),
        "mentions",
        json!([{"_id": "i".repeat(256)}, {"_id": "ok"}]),
    );
    let (out, marks, _) = check(&v);
    assert_eq!(out["mentions"].as_array().unwrap().len(), 1);
    assert!(marks.mentions_cut, "{marks:?}");

    let light = |v: &Value| walk_ref::<MessageMarks>(v, &LAST_MESSAGE).unwrap();
    let (out, w) = light(&with(base(), "mentions", list(1_024)));
    assert_eq!(out["mentions"].as_array().unwrap().len(), 1_024);
    assert!(!w.marks.mentions_cut);
    let (out, w) = light(&with(base(), "mentions", list(1_025)));
    assert_eq!(out["mentions"].as_array().unwrap().len(), 1_024);
    assert!(w.marks.mentions_cut);
    let long: Vec<Value> = (0..1_024)
        .map(|i| json!({"_id": format!("u{i}"), "username": format!("{i:0>255}")}))
        .collect();
    let (out, w) = light(&with(base(), "mentions", json!(long)));
    let kept = out["mentions"].as_array().unwrap().len();
    assert!(kept < 1_024, "{kept}");
    assert!(w.marks.mentions_cut);

    let mut a = MessageMarks::default();
    a.merge(&MessageMarks {
        mentions_cut: true,
        ..MessageMarks::default()
    });
    assert!(a.mentions_cut && !a.is_empty());
    let mut stored = with(base(), "mentions", list(1));
    store_marks(&mut stored, &a);
    assert_eq!(stored[MARKS_KEY], json!({"mentionsCut": true}));
    let g = from_cache::<Gated>(stored.clone(), &MESSAGE).unwrap();
    assert!(g.marks.mentions_cut);
    stored.as_object_mut().unwrap().remove("mentions");
    let g = from_cache::<Gated>(stored, &MESSAGE).unwrap();
    assert!(!g.marks.mentions_cut, "{:?}", g.marks);
    let empty = serde_json::to_value(MessageMarks::default()).unwrap();
    assert!(empty.get("mentionsCut").is_none(), "{empty}");
}

/// The measure of a held message: its model's size and at least
/// `VALUE_COST`; of a raw value: its walk weight.
#[test]
fn held_bytes_and_value_weight() {
    let (_, _, weight) = check(&with(base(), "msg", json!("m".repeat(10_000))));
    let m =
        from_value::<Message>(with(base(), "msg", json!("m".repeat(10_000))), &MESSAGE).unwrap();
    assert_eq!(m.weight, weight);
    let size = std::mem::size_of::<Message>() as u64;
    assert_eq!(m.held_bytes(), size + u64::from(weight));
    assert_eq!(Message::default().held_bytes(), size + VALUE_COST as u64);
    assert_eq!(value_weight(&json!("abc")), VALUE_COST as u64 + 3);
    assert_eq!(
        value_weight(&json!({"k": [null, "xy"]})),
        super::walk::weight(&json!({"k": [null, "xy"]}))
    );
    assert_eq!(value_weight(&json!([null, null])), 3 * VALUE_COST as u64);
}

/// Measurement P2 (commit 7; `--ignored --nocapture`): typed bytes of a
/// message's mentions against their weight, for the server's shape and for
/// forged entries of one-byte strings. Requested bytes: the `Vec`'s
/// capacity times the entry size plus every string's capacity; with the
/// allocator: each string's allocation rounded to a 32-byte chunk (glibc's
/// minimum, 16-byte steps).
#[test]
#[ignore = "measurement"]
fn probe_p2_mention_bytes() {
    let chunk = |n: usize| {
        if n == 0 {
            0
        } else {
            (n + 8).div_ceil(16).max(2) * 16
        }
    };
    type Make = fn(usize) -> Value;
    let shapes: [(&str, Make); 3] = [
        ("server", |i| {
            json!({"_id": format!("{i:017}"), "username": format!("user{i}"),
                "name": "Firstname Lastname", "type": "user"})
        }),
        (
            "forged-5",
            |_| json!({"_id": "a", "type": "b", "username": "c", "name": "d", "fname": "e"}),
        ),
        ("forged-id", |_| json!({"_id": "a"})),
    ];
    for (label, make) in shapes {
        let list: Vec<Value> = (0..4_096).map(make).collect();
        let v = with(base(), "mentions", json!(list));
        let (out, _) = walk_ref::<MessageMarks>(&v, &MESSAGE).unwrap();
        let r = MESSAGE_TABLE.rule("mentions").unwrap();
        let weight = super::walk::field_weight_for_tests(r, &out["mentions"]);
        let m = parse(&out).unwrap();
        let ms = m.mentions.unwrap();
        let strings = |x: &Mention| {
            [
                Some(&x.id),
                x.kind.as_ref(),
                x.username.as_ref(),
                x.name.as_ref(),
                x.fname.as_ref(),
            ]
            .into_iter()
            .flatten()
            .map(String::capacity)
            .collect::<Vec<_>>()
        };
        let vec_bytes = ms.capacity() * std::mem::size_of::<Mention>();
        let requested: usize = vec_bytes + ms.iter().flat_map(strings).sum::<usize>();
        let malloc: usize =
            chunk(vec_bytes) + ms.iter().flat_map(strings).map(chunk).sum::<usize>();
        println!(
            "P2 {label}: {} entries, size_of {} B, weight {weight}, requested {requested} ({:.2}x), with chunks {malloc} ({:.2}x)",
            ms.len(),
            std::mem::size_of::<Mention>(),
            requested as f64 / weight as f64,
            malloc as f64 / weight as f64
        );
    }
}

/// The heaviest legitimate frame, the 56-quote message in a `changed` frame
/// of `stream-room-messages`, is kept at the session's default frame cap
/// (`SessionOptions::max_frame_weight`, [`ELEMENT_HARD_CAP`]); its raw
/// weight and the margins are printed.
#[test]
fn the_56_quote_frame_is_kept_at_the_default_cap() {
    let msg = quotes(56);
    assert_eq!(value_weight(&msg), 294_599_903);
    let w_msg = read_weight(&msg);
    let frame = json!({"msg": "changed", "collection": "stream-room-messages", "id": "id",
        "fields": {"eventName": "__my_messages__",
            "args": [msg, {"roomParticipant": true, "roomType": "c"}]}});
    let text = frame.to_string();
    let w_frame = read_weight(&frame);
    drop(frame);
    let cap = crate::session::SessionOptions::default().max_frame_weight;
    assert_eq!(cap, ELEMENT_HARD_CAP as u64);
    let (kept, w) = crate::rest::value_within(&text, cap).unwrap();
    // Nothing dropped: the value is `serde_json`'s and every part of it was
    // charged (a part read as `null` would be charged one value instead).
    let plain: Value = serde_json::from_str(&text).unwrap();
    assert!(
        kept == Some(plain),
        "a part of the 56-quote frame was dropped"
    );
    assert_eq!(w, w_frame);
    assert!(w < cap);
    let mib = |n: i128| n as f64 / f64::from(1 << 20);
    let margin = |c: u64| i128::from(c) - i128::from(w);
    println!(
        "56-quote frame: {} B, weight {w} ({:.1} MiB; message {w_msg}, envelope {}); \
         margin to 512 MiB {} ({:.1} MiB)",
        text.len(),
        mib(i128::from(w)),
        w - w_msg,
        margin(cap),
        mib(margin(cap)),
    );
}

/// Every frame and record of the fixtures (the live server's frames and
/// answers, the phone's fixtures) is read at the frame cap as
/// `serde_json` reads it; the heaviest one's weight is printed.
#[test]
fn fixture_frames_read_at_the_frame_cap_as_the_value_parse() {
    fn texts(dir: &std::path::Path, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                texts(&p, out);
            } else if p.extension().is_some_and(|x| x == "json") {
                out.push((
                    p.display().to_string(),
                    std::fs::read_to_string(&p).unwrap(),
                ));
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut all = Vec::new();
    texts(&root.join("tests/fixtures"), &mut all);
    texts(&root.join("../rustket-ffi/tests/fixtures"), &mut all);
    assert!(all.len() > 300, "{}", all.len());
    let (mut max, mut at) = (0, String::new());
    for (name, text) in &all {
        let plain: Value = serde_json::from_str(text).unwrap();
        let (v, w) = crate::rest::value_within(text, ELEMENT_HARD_CAP as u64).unwrap();
        assert_eq!(v.as_ref(), Some(&plain), "{name}");
        if w > max {
            (max, at) = (w, name.clone());
        }
    }
    println!("{} fixtures; heaviest {max} ({at})", all.len());
}

/// Probe (ignored; release): the time of a frame's parse, the driver's old
/// `serde_json::from_str::<Value>` against the session's reader
/// (`value_within` at the default cap), for an ordinary message frame, a
/// room change and the 56-quote frame; three rounds, the best of each.
#[test]
#[ignore]
fn probe_frame_parse_time() {
    let fixture = |name: &str| {
        let p = format!("{}/tests/fixtures/ddp/{name}", env!("CARGO_MANIFEST_DIR"));
        let v: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
        v.to_string()
    };
    let quotes = json!({"msg": "changed", "collection": "stream-room-messages", "id": "id",
        "fields": {"eventName": "__my_messages__",
            "args": [quotes(56), {"roomParticipant": true, "roomType": "c"}]}})
    .to_string();
    let cap = ELEMENT_HARD_CAP as u64;
    for (name, text, n) in [
        ("message", fixture("my_messages_new.json"), 20_000),
        ("room", fixture("rooms_changed_updated.json"), 20_000),
        ("quotes", quotes, 5),
    ] {
        for round in 0..3 {
            let time = |f: &dyn Fn() -> bool| {
                let mut best = std::time::Duration::MAX;
                for _ in 0..n {
                    let t = std::time::Instant::now();
                    assert!(f());
                    best = best.min(t.elapsed());
                }
                best
            };
            let old = time(&|| serde_json::from_str::<Value>(&text).is_ok());
            let new = time(&|| crate::rest::value_within(&text, cap).unwrap().0.is_some());
            println!(
                "PARSE {name} ({} B) round {round}: from_str {old:?}, value_within {new:?}, ratio {:.3}",
                text.len(),
                new.as_secs_f64() / old.as_secs_f64()
            );
        }
    }
}
