//! The light last message (`rocketchat::bound::LAST_MESSAGE`) previews in the
//! room list exactly as the full message does (design §3.3.5, §3.12 test 10).
#![allow(clippy::unwrap_used)]

use std::path::Path;

use rocketchat::bound::{self, MessageMarks, Profile};
use rocketchat::models::{Message, RoomType};
use rustket_core::Workspace;
use rustket_core::room_list::preview;
use serde_json::{Value, json};

/// The message after the walk of `p`, as today's `Message` reads it.
fn gated(v: &Value, p: &Profile) -> Option<Message> {
    let (out, _) = bound::walk_ref::<MessageMarks>(v, p).ok()?;
    serde_json::from_value(out).ok()
}

/// Every message object of the protocol crate's captured fixtures.
fn fixture_messages() -> Vec<Value> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rocketchat/tests/fixtures");
    let mut dirs = vec![dir];
    let mut out = Vec::new();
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
            let mut stack = vec![v];
            while let Some(x) = stack.pop() {
                match x {
                    Value::Array(a) => stack.extend(a),
                    Value::Object(o) => {
                        let is_message = o.get("_id").is_some_and(Value::is_string)
                            && o.get("rid").is_some_and(Value::is_string)
                            && o.contains_key("msg");
                        if is_message {
                            out.push(Value::Object(o.clone()));
                        }
                        stack.extend(o.into_iter().map(|(_, v)| v));
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

/// Messages the fixtures lack: a bot attachment without title, and long
/// formatted texts that the light `md` cuts.
fn synthetic() -> Vec<Value> {
    let u = json!({"_id": "u1", "username": "bob", "name": "Bob"});
    let plain = |s: &str| json!({"type": "PLAIN_TEXT", "value": s});
    let long = "lorem  ipsum\n\tdolor sit ".repeat(80);
    vec![
        json!({"_id": "b1", "rid": "r", "msg": "", "u": u, "bot": {"i": "ci"},
            "attachments": [{"text": "Build #42 passed", "color": "good"}]}),
        json!({"_id": "b2", "rid": "r", "msg": "", "u": u, "bot": {"i": "ci"},
            "attachments": [{"description": "only a description", "fields": [{"title": "a", "value": 1}]}]}),
        json!({"_id": "l1", "rid": "r", "msg": format!("**{long}**"), "u": u,
            "md": [{"type": "PARAGRAPH", "value": [{"type": "BOLD", "value": [plain(&long)]}]}]}),
        json!({"_id": "l2", "rid": "r", "msg": "   \n  x", "u": u,
            "md": [{"type": "PARAGRAPH", "value": [plain(&" ".repeat(9_000))]},
                {"type": "PARAGRAPH", "value": [plain("x")]}],
            "file": {"_id": "f", "name": "a.png", "type": "image/png"}}),
        json!({"_id": "l3", "rid": "r", "msg": "m".repeat(6_000), "u": u, "t": "room_changed_topic"}),
    ]
}

#[test]
fn light_last_message_previews_as_the_full_one() {
    let ws = Workspace::new();
    let mut messages = fixture_messages();
    let fixtures = messages.len();
    messages.extend(synthetic());
    let mut kinds = std::collections::BTreeSet::new();
    for v in &messages {
        let full = gated(v, &bound::MESSAGE);
        let light = gated(v, &bound::LAST_MESSAGE);
        assert_eq!(full.is_some(), light.is_some(), "{}", v["_id"]);
        let (Some(full), Some(light)) = (full, light) else {
            continue;
        };
        for (room_type, group_dm) in [
            (RoomType::Channel, false),
            (RoomType::Direct, false),
            (RoomType::Direct, true),
            (RoomType::Livechat, false),
        ] {
            for real_names in [false, true] {
                let a = preview(&ws, &light, room_type, group_dm, real_names);
                let b = preview(&ws, &full, room_type, group_dm, real_names);
                assert_eq!(a, b, "{}", v["_id"]);
                kinds.insert(format!("{:?}", b.kind));
            }
        }
    }
    assert!(fixtures > 100, "{fixtures}");
    // The list of §3.3.5: markdown, a link, a quote, a file and an image
    // upload, a bot attachment without title, a system message, an E2E one.
    let has = |f: &dyn Fn(&Value) -> bool| messages.iter().any(f);
    let md_has = |v: &Value, ty: &str| v.get("md").is_some_and(|m| m.to_string().contains(ty));
    assert!(has(&|v| md_has(v, "\"BOLD\"") || md_has(v, "\"ITALIC\"")));
    assert!(has(&|v| md_has(v, "\"LINK\"")));
    assert!(has(&|v| v["attachments"][0].get("message_link").is_some()));
    assert!(has(&|v| v["file"]["type"] == "text/plain"));
    assert!(has(&|v| v["file"]["type"] == "image/png"));
    assert!(has(
        &|v| v.get("bot").is_some() && v["attachments"][0].get("title").is_none()
    ));
    assert!(has(&|v| v["t"] == "uj"));
    assert!(has(&|v| v["t"] == "e2e"));
    for k in ["Text", "System", "Image", "File", "Attachment", "Encrypted"] {
        assert!(kinds.contains(k), "{k}: {kinds:?}");
    }
}
