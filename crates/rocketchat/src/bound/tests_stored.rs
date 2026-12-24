//! The cache's bounded read of a stored row ([`read_stored`]) and its cap.

#![allow(clippy::unwrap_used)]

use std::path::Path;

use serde::Serialize;
use serde_json::{Value, json};

use super::*;
use crate::models::{Message, Room, Subscription, User};

/// `read_stored(text)` against `serde_json::from_str::<Value>(text)`: the
/// same value (and its raw weight; a repeated key is counted each time it
/// is read), or an error of the same kind.
fn same_as_the_value_parse(text: &str) {
    let plain = serde_json::from_str::<Value>(text);
    match (read_stored(text), plain) {
        (Ok(Stored::Kept(v, w)), Ok(p)) => {
            assert_eq!(v, p, "{}", &text[..text.len().min(200)]);
            if text.starts_with(r#"{"a":1,"a""#) || text.starts_with(r#"{"a":{"b""#) {
                assert!(w > read_weight(&p), "{text}");
            } else {
                assert_eq!(w, read_weight(&p));
            }
        }
        (Err(a), Err(b)) => assert_eq!(a.classify(), b.classify(), "{text}"),
        (a, b) => panic!("{a:?} against {b:?} for {}", &text[..text.len().min(200)]),
    }
}

fn json_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            json_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "json") {
            out.push(p);
        }
    }
}

/// The gated record of `v` under `p`, as the cache stores it (its own
/// serializer, marks under `_rustketBounded`), and its gate weight.
fn stored<T: Bounded + Serialize>(v: Value, p: &Profile) -> (T, String, u32) {
    let (t, w) = from_value_weighed::<T>(v, p).unwrap();
    let s = serde_json::to_string(&t).unwrap();
    (t, s, w)
}

/// The raw weight `read_stored` counts for a stored row it keeps.
fn raw_weight(s: &str) -> u64 {
    match read_stored(s).unwrap() {
        Stored::Kept(_, w) => w,
        Stored::Over(w) => panic!("a stored row over the read cap at {w}"),
    }
}

/// The bounded read gives exactly what the plain parse gives, for every
/// fixture of the crate, for gated records stored with their marks and for
/// the edge cases of the JSON grammar (duplicate keys: the last wins in
/// both, the read's weight counts each; numbers; escapes; trailing
/// characters, depth and bad text fail in both, with the same kind of
/// error).
#[test]
fn read_stored_equals_the_value_parse() {
    let mut files = Vec::new();
    json_files(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures"),
        &mut files,
    );
    assert!(files.len() > 250, "{}", files.len());
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        same_as_the_value_parse(&text);
    }
    // Gated rows with marks, as the cache writes them.
    let (_, m, _) = stored::<Message>(
        json!({"_id": "m", "rid": "r", "msg": "x".repeat(MAX_TEXT + 5),
            "mentions": vec![json!({"_id": "a", "username": "a"}); 4_097],
            "reactions": {":a:": {"usernames": ["u"], "names": ["U"]}}}),
        &MESSAGE,
    );
    assert!(m.contains(MARKS_KEY));
    let (_, r, _) = stored::<Room>(
        json!({"_id": "R", "t": "c", "name": "n", "topic": "t".repeat(70_000),
            "lastMessage": {"_id": "L", "rid": "R", "msg": "y".repeat(5_000)}}),
        &ROOM,
    );
    assert!(r.contains(MARKS_KEY));
    for text in [
        m.as_str(),
        r.as_str(),
        r#"{"a":1,"a":2}"#,
        r#"{"a":{"b":[1]},"a":"x","c":null}"#,
        r#"[1.5, -0.0, 0.1, 1e300, -1e-300, 2.5e-308, 1.7976931348623157e308]"#,
        r#"[18446744073709551615, 18446744073709551616, -9223372036854775808, -9223372036854775809]"#,
        r#"[1E2, 1e+2, 100.0, 0, -0]"#,
        r#""é😀\n\t\"\\\/\u0000""#,
        r#"{"key":"\u0001"}"#,
        r#"  {"a": [true, false, null]}  "#,
        "\"plain\"",
        "7",
        "null",
        // Both fail.
        "{} x",
        "{}{}",
        "[1,]",
        r#"{"a":1,}"#,
        r#""\ud800""#,
        "1e400",
        "",
        "{\"a\":",
        "nul",
        &"[".repeat(200),
        &format!("{}{}", "[".repeat(129), "]".repeat(129)),
    ] {
        same_as_the_value_parse(text);
    }
    // At the depth limit both still read.
    same_as_the_value_parse(&format!("{}{}", "[".repeat(127), "]".repeat(127)));
}

/// `{key: [{}, …]}` of exactly `MAX_STORED_WEIGHT` of raw weight is kept;
/// one more object is over, and nothing of it is returned.
#[test]
fn read_stored_stops_past_the_cap() {
    let outer = 2 * VALUE_COST + MAP_NODE_COST as usize;
    let n = (MAX_STORED_WEIGHT as usize - outer) / VALUE_COST - 1;
    let key = "k".repeat(MAX_STORED_WEIGHT as usize - outer - n * VALUE_COST);
    let row = |n: usize| {
        let mut s = String::with_capacity(key.len() + 3 * n + 8);
        s.push_str("{\"");
        s.push_str(&key);
        s.push_str("\":[");
        for i in 0..n {
            s.push_str(if i == 0 { "{}" } else { ",{}" });
        }
        s.push_str("]}");
        s
    };
    let at = row(n);
    match read_stored(&at).unwrap() {
        Stored::Kept(v, w) => {
            assert_eq!(w, MAX_STORED_WEIGHT);
            assert_eq!(read_weight(&v), MAX_STORED_WEIGHT);
            assert_eq!(v[&key].as_array().map(Vec::len), Some(n));
        }
        Stored::Over(w) => panic!("over at {w}"),
    }
    match read_stored(&row(n + 1)).unwrap() {
        Stored::Over(w) => assert!(w > MAX_STORED_WEIGHT, "{w}"),
        Stored::Kept(_, w) => panic!("kept at {w}"),
    }
    // Past the cap the rest is still read as JSON: bad text fails.
    let mut bad = row(n + 1);
    bad.push_str(" x");
    assert!(read_stored(&bad).is_err());
}

/// An empty-string list of `n`.
fn empties(n: usize) -> Vec<Value> {
    vec![Value::String(String::new()); n]
}

/// `[[], …]` of `k` empty arrays.
fn node_dense(k: usize) -> Value {
    Value::Array(vec![json!([]); k])
}

/// The largest `[[], …]` a capped `key` keeps: its field weight (key, list,
/// `k` arrays) at most `cap`.
fn node_dense_under(key: &str, cap: u64) -> Value {
    node_dense((cap as usize - key.len()) / VALUE_COST - 1)
}

/// The heaviest stored MESSAGE row by raw weight. Per unit of gate weight
/// the stored form weighs most in the identifier lists (entries count 48
/// in the gate, every value 256 raw: a mention of five empty strings 1,560,
/// a starred entry 515, a reply 256), all at their count caps; then the
/// `md` nodes whose model writes defaults the gate never saw (a `TASK` of
/// 520 is stored as 1,043 with `status` and `value`). So: `starred`,
/// `replies` at 20,000 and one reaction filling the rest of the 2 MiB
/// share, `mentions` and `channels` at 4,096 of empty strings, `content`
/// at its weight cap, an empty `msg`, and `md` taking every remaining unit
/// of the budget (`md_tasks` of `TASK`).
fn heavy_message(users: usize, md_tasks: Option<usize>) -> Value {
    let mut v = json!({
        "_id": "m", "rid": "r", "ts": {"$date": 1}, "u": {"_id": "u"},
        "content": node_dense_under("content", MAX_CONTENT_WEIGHT),
        "reactions": {":a:": {"usernames": empties(users), "names": empties(users)}},
        "replies": empties(20_001),
        "starred": vec![json!({"_id": ""}); 20_001],
        "mentions": vec![json!({"_id": "", "type": "", "username": "", "name": "", "fname": ""}); 4_097],
        "channels": vec![json!({"_id": "", "name": "", "fname": ""}); 4_097],
    });
    if let Some(n) = md_tasks {
        v["md"] = tasks(n);
    }
    v
}

fn tasks(n: usize) -> Value {
    json!([{"type": "TASKS", "value": vec![json!({"type": "TASK"}); n]}])
}

/// The plan's recipe: 256 reaction keys past the share, lists past their
/// counts, `md` at the node limit and 128 attachments (the budget pass then
/// spends the share on the reactions and drops `md`).
fn plan_message() -> Value {
    let reactions: serde_json::Map<String, Value> = (0..256)
        .map(|i| {
            let users = vec![json!("u"); 100];
            (
                format!(":r{i}:"),
                json!({"usernames": users, "names": users}),
            )
        })
        .collect();
    json!({
        "_id": "m", "rid": "r", "ts": {"$date": 1}, "u": {"_id": "u"},
        "msg": "a".repeat(MAX_TEXT),
        "reactions": reactions,
        "replies": vec![json!("a"); 20_001],
        "starred": vec![json!({"_id": "a"}); 20_001],
        "mentions": vec![json!({"_id": "a", "type": "a", "username": "a", "name": "a", "fname": "a"}); 4_097],
        "channels": vec![json!({"_id": "a", "name": "a", "fname": "a"}); 4_097],
        "md": tasks(crate::models::md::MAX_MD_NODES - 2),
        "attachments": vec![json!({"title": "t", "fields": [{"title": "f"}]}); 128],
    })
}

/// Every gated kind the cache stores, at the most raw weight its gate lets
/// a stored row reach, is read back by `read_stored` within half the cap
/// (the rule that set `MAX_STORED_WEIGHT`): MESSAGE (timelines, thread
/// parents, Later), ROOM with an identifier-dense last message,
/// SUBSCRIPTION, USER without preferences (only the user's own or an
/// administrator's), and an outbox row (a message the user typed: its
/// `msg` whole up to 16 MiB). Prints each weight; the largest is M3.
#[test]
fn the_heaviest_stored_rows_fit_the_read_cap() {
    let mut rows: Vec<(&str, String, u32)> = Vec::new();

    // MESSAGE: one reaction of `users` fills the share with 20,000 replies
    // and 20,000 starred entries (the share is trimmed in rule order:
    // reactions, replies, starred).
    let lists = 2 * (7 + VALUE_COST + 20_000 * ID_ENTRY_COST);
    let reaction = "reactions".len() + VALUE_COST + ":a:".len() + VALUE_COST;
    let reaction = reaction + "usernames".len() + VALUE_COST + "names".len() + VALUE_COST;
    let users = ((2 << 20) - lists - reaction) / (2 * ID_ENTRY_COST);
    let (_, _, w0) = stored::<Message>(heavy_message(users, None), &MESSAGE);
    let content_fw = "content".len() as u64 + value_weight(&heavy_message(0, None)["content"]);
    let remaining = MESSAGE.budget as u64 - (u64::from(w0) - content_fw);
    let md_fw = |n: usize| "md".len() as u64 + value_weight(&tasks(n));
    let n = ((remaining - md_fw(0)) / (md_fw(1) - md_fw(0))) as usize;
    assert!(md_fw(n) <= remaining && md_fw(n + 1) > remaining);
    let (m, s, w) = stored::<Message>(heavy_message(users, Some(n)), &MESSAGE);
    // Each part is kept whole: the record reaches the bounds it names.
    assert_eq!(m.starred.as_ref().map(Vec::len), Some(20_000));
    assert_eq!(m.replies.as_ref().map(Vec::len), Some(20_000));
    assert_eq!(m.reactions.as_ref().unwrap()[":a:"].usernames.len(), users);
    assert_eq!(m.mentions.as_ref().map(Vec::len), Some(4_096));
    assert_eq!(m.channels.as_ref().map(Vec::len), Some(4_096));
    assert!(m.content.is_some() && m.md.is_some(), "content and md kept");
    assert!(s.contains(r#"{"type":"TASK","status":false,"value":[]}"#));
    // One more node and `md` is dropped: no unit of the budget is left.
    let (more, _, _) = stored::<Message>(heavy_message(users, Some(n + 1)), &MESSAGE);
    assert!(more.md.is_none() && more.bounded.md_dropped);
    rows.push(("MESSAGE", s, w));
    let (_, s, w) = stored::<Message>(plan_message(), &MESSAGE);
    rows.push(("MESSAGE (the plan's recipe)", s, w));

    // ROOM: member lists at their counts, `muted`/`unmuted` past their
    // shares, the capped values at their caps, the light last message
    // full of mentions (only `_id` and `username` kept: 779 raw for 48).
    let (room, s, w) = stored::<Room>(
        json!({
            "_id": "R", "t": "c", "name": "n",
            "usernames": empties(1_001), "uids": empties(1_001),
            "usersWaitingForE2EKeys": vec![json!({"userId": ""}); 1_001],
            "muted": empties(6_000), "unmuted": empties(6_000),
            "v": node_dense_under("v", MAX_OMNICHANNEL_REF_WEIGHT),
            "servedBy": node_dense_under("servedBy", MAX_OMNICHANNEL_REF_WEIGHT),
            "customFields": node_dense_under("customFields", MAX_CUSTOM_FIELDS_WEIGHT),
            "livechatData": node_dense(400),
            "lastMessage": {
                "_id": "L", "rid": "R", "ts": {"$date": 1}, "u": {"_id": "u"},
                "msg": "y".repeat(4 * 1024),
                "mentions": vec![json!({"_id": "", "username": ""}); 1_025],
                "attachments": [{"title": "t".repeat(300_000)}],
            },
        }),
        &ROOM,
    );
    assert!(room.custom_fields.is_some() && room.last_message.is_some());
    rows.push(("ROOM", s, w));

    // SUBSCRIPTION: the `tunread*` lists at their counts, `ignored` past
    // the rest of the budget, highlights and roles at their counts, the
    // capped `customFields` at its cap.
    let (sub, s, w) = stored::<Subscription>(
        json!({
            "_id": "S", "rid": "R", "name": "n", "t": "c", "u": {"_id": "u"},
            "open": true, "alert": false, "f": false,
            "tunread": empties(1_001), "tunreadUser": empties(1_001),
            "tunreadGroup": empties(1_001), "ignored": empties(10_001),
            "userHighlights": empties(257), "roles": empties(65),
            "customFields": node_dense_under("customFields", MAX_CUSTOM_FIELDS_WEIGHT),
        }),
        &SUBSCRIPTION,
    );
    assert!(sub.custom_fields.is_some());
    rows.push(("SUBSCRIPTION", s, w));

    // USER without preferences: the budget spent on node-dense values.
    let (_, s, w) = stored::<User>(
        json!({
            "_id": "u", "username": "u", "roles": empties(64),
            "emails": vec![json!({"address": "", "verified": false}); 17],
            "customFields": node_dense(400),
        }),
        &USER,
    );
    rows.push(("USER", s, w));

    // An outbox row: what the user typed, kept whole up to 16 MiB.
    let (_, s, w) = stored::<Message>(
        json!({"_id": "o", "rid": "r", "ts": {"$date": 1}, "u": {"_id": "u"},
            "msg": "a".repeat(16 << 20)}),
        &OUTBOX,
    );
    rows.push(("OUTBOX (typed)", s, w));

    let mut largest = 0;
    for (name, s, gate) in &rows {
        let raw = raw_weight(s);
        println!(
            "{name}: gate weight {gate}, stored {} bytes, raw weight {raw}",
            s.len()
        );
        assert!(raw <= MAX_STORED_WEIGHT / 2, "{name}: {raw}");
        largest = largest.max(raw);
    }
    println!("largest raw weight of a stored row: {largest}");
}
