//! What a message row carries (attachments, quotes, reactions, the
//! ephemeral mark, the first page) and how `Room.send` sends (commands,
//! quotes, the limit, refusals), against the mock server with messages the
//! dev server produced (`tests/fixtures/f1/`, captured over REST and the
//! room stream).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::HashMap;

use rustket_ffi::{
    Attachment, AttachmentContent, Delivery, ErrorKind, FfiError, FileMedia, MessageBody,
    MessageRow, Refusal, RichText, TimelineSnapshot,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::proxied;
use support::rooms::*;

/// A direct message with bob.
const DM: &str = "r-dm";

fn f1(name: &str) -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f1")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// The captured room's id and the ids of its messages by role
/// (`original`, `image_caption`, …).
fn captured() -> (String, HashMap<String, String>) {
    let v = f1("f1_ids.json");
    let ids = v["ids"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
        .collect();
    (v["rid"].as_str().unwrap().to_owned(), ids)
}

fn ts_of(m: &Value) -> i64 {
    rocketchat::RcDate::parse_iso(m["ts"].as_str().unwrap())
        .unwrap()
        .timestamp_millis()
}

/// The mock's rooms plus the captured channel and a direct message, the
/// server named `http://localhost:3000` in `Site_Url` (as the dev server
/// whose permalinks the fixtures carry). `history`: the captured messages
/// behind `rooms.history`.
fn setup_f1(name: &str, history: bool, prepare: impl FnOnce(&MockRc)) -> Setup {
    let (rid, _) = captured();
    let s = setup_with(name, |m| {
        let mut subs = subscriptions();
        subs.push(sub(&rid, "c", 0, None));
        let mut dm = sub(DM, "d", 0, None);
        dm["name"] = json!("bob");
        dm["fname"] = json!("Bob");
        subs.push(dm);
        let mut rs = rooms();
        rs.push(room(
            &rid,
            "c",
            json!({"name": "f1-otvndav4", "fname": "f1-otvndav4"}),
        ));
        rs.push(room(
            DM,
            "d",
            json!({"usernames": ["alice", "bob"], "uids": [UID, BOB]}),
        ));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
        );
        m.route(
            "GET",
            "/api/v1/rooms.get",
            Reply::json(200, json!({"update": rs, "remove": [], "success": true})),
        );
        m.set_setting("Site_Url", json!("http://localhost:3000"));
        prepare(m);
    });
    {
        let mut h = s.rooms.history.lock().unwrap();
        h.insert(
            DM.into(),
            vec![(T0, message(DM, "dm-1", T0, (BOB, "bob"), "hi alice"))],
        );
        if history {
            let messages = f1("f1_history.json")["messages"]
                .as_array()
                .unwrap()
                .clone();
            h.insert(rid, messages.into_iter().map(|m| (ts_of(&m), m)).collect());
        }
    }
    s
}

/// The text of rich text, a line per block.
fn text(r: &RichText) -> String {
    r.blocks
        .iter()
        .map(|b| b.spans.iter().map(|s| s.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn body(r: &MessageRow) -> String {
    match &r.body {
        MessageBody::Rich { text: t, .. } => text(t),
        other => panic!("{other:?}"),
    }
}

fn by_id<'a>(t: &'a TimelineSnapshot, id: &str) -> &'a MessageRow {
    row(t, id).unwrap_or_else(|| panic!("no row {id}"))
}

/// Every address an attachment carries.
fn addresses(a: &Attachment) -> Vec<String> {
    match &a.content {
        AttachmentContent::Image { url, full_url, .. } => vec![url.clone(), full_url.clone()],
        AttachmentContent::File { url, .. } => vec![url.clone()],
        AttachmentContent::Quote { avatar_url, .. } => avatar_url.iter().cloned().collect(),
        AttachmentContent::Card { link, .. } => link.iter().cloned().collect(),
        AttachmentContent::LinkPreview { url, .. } => vec![url.clone()],
        AttachmentContent::Removed => Vec::new(),
    }
}

/// The quote's author, text, quoted id and depth.
fn quote(a: &Attachment) -> (u8, String, Option<String>, Option<String>) {
    match &a.content {
        AttachmentContent::Quote {
            author,
            text: t,
            message_id,
            ts_ms,
            ..
        } => {
            assert!(ts_ms.is_some());
            (
                a.depth,
                author.clone(),
                t.as_ref().map(text),
                message_id.clone(),
            )
        }
        other => panic!("{other:?}"),
    }
}

/// Catches the attachment records (point 3 of the slice): every kind the
/// dev server produced, read over REST, with its addresses absolute, of this
/// server and free of credentials, and no inline preview in the snapshot.
#[test]
fn captured_attachments_over_rest() {
    if proxied() {
        return;
    }
    let s = setup_f1("f1-rest", true, |_| {});
    let (rid, ids) = captured();
    let obs = RoomRec::new();
    let _room = open(&s.account, &rid, &obs).unwrap();
    let t = obs.wait_timeline("the captured page", |t| {
        t.first_page_loaded && row(t, &ids["removed"]).is_some()
    });
    let base = s.mock.url();
    let row_of = |role: &str| by_id(&t, &ids[role]);
    let file_url = |a: &Value| format!("{base}{}", a["title_link"].as_str().unwrap());
    let history = f1("f1_history.json");
    let raw = |role: &str| {
        history["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["_id"] == ids[role].as_str())
            .unwrap()
            .clone()
    };

    // An image with a caption (Rocket.Chat 8 keeps it in `image_alt`).
    let a = &row_of("image_caption").attachments;
    assert_eq!(a.len(), 1);
    let AttachmentContent::Image {
        url,
        full_url,
        width,
        height,
        mime,
        size,
        name,
        caption,
    } = &a[0].content
    else {
        panic!("{a:?}")
    };
    let att = &raw("image_caption")["attachments"][0];
    assert_eq!(
        url,
        &format!("{base}{}", att["image_url"].as_str().unwrap())
    );
    assert_eq!(full_url, &file_url(att));
    assert_eq!((*width, *height), (Some(40), Some(30)));
    assert_eq!(mime.as_deref(), Some("image/png"));
    assert_eq!(*size, Some(100));
    assert_eq!(name.as_deref(), Some("red.png"));
    // Its markdown parsed, as the desktop shows it.
    let caption = caption.as_ref().unwrap();
    assert_eq!(text(caption), "a red box");
    let bold: Vec<&str> = caption.blocks[0]
        .spans
        .iter()
        .filter(|s| s.bold)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(bold, ["red"]);
    // Without one.
    let AttachmentContent::Image { name, caption, .. } = &row_of("image").attachments[0].content
    else {
        panic!()
    };
    assert_eq!(name.as_deref(), Some("blue picture.png"));
    assert_eq!(caption, &None);

    // A file, audio and video.
    let file = |role: &str| match &row_of(role).attachments[..] {
        [
            Attachment {
                depth: 0,
                content:
                    AttachmentContent::File {
                        url,
                        name,
                        mime,
                        size,
                        media,
                        caption,
                    },
            },
        ] => (
            url.clone(),
            name.clone(),
            mime.clone(),
            *size,
            *media,
            caption.as_ref().map(text),
        ),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        file("file"),
        (
            file_url(&raw("file")["attachments"][0]),
            Some("notes.txt".into()),
            Some("text/plain".into()),
            Some(11),
            FileMedia::Other,
            Some("the notes".into())
        )
    );
    let audio = file("audio");
    assert_eq!(
        (audio.1.as_deref(), audio.2.as_deref(), audio.3, audio.4),
        (
            Some("beep.wav"),
            Some("audio/wav"),
            Some(1644),
            FileMedia::Audio
        )
    );
    let video = file("video");
    assert_eq!(
        (video.1.as_deref(), video.2.as_deref(), video.3, video.4),
        (
            Some("clip.mp4"),
            Some("video/mp4"),
            Some(76),
            FileMedia::Video
        )
    );

    // A quote: the link line is not in the text; the quoted id is given.
    let q = row_of("quote");
    assert_eq!(body(q), "agreed");
    assert_eq!(
        q.attachments.iter().map(quote).collect::<Vec<_>>(),
        vec![(
            0,
            "alice".into(),
            Some("the quoted original".into()),
            Some(ids["original"].clone())
        )]
    );
    let AttachmentContent::Quote { avatar_url, .. } = &q.attachments[0].content else {
        unreachable!()
    };
    assert_eq!(
        avatar_url.as_deref(),
        Some(&*format!("{base}/avatar/alice"))
    );
    // A quote of a quote: the inner one a level deeper, its link line gone.
    assert_eq!(
        row_of("quote_of_quote")
            .attachments
            .iter()
            .map(quote)
            .collect::<Vec<_>>(),
        vec![
            (
                0,
                "bob".into(),
                Some("agreed".into()),
                Some(ids["quote"].clone())
            ),
            (
                1,
                "alice".into(),
                Some("the quoted original".into()),
                Some(ids["original"].clone())
            ),
        ]
    );
    // A quote of a picture: the quote has no text, the picture follows.
    let qi = &row_of("quote_image").attachments;
    assert_eq!(
        quote(&qi[0]),
        (0, "alice".into(), None, Some(ids["image_caption"].clone()))
    );
    assert!(matches!(
        qi[1],
        Attachment {
            depth: 1,
            content: AttachmentContent::Image { .. }
        }
    ));
    assert_eq!(qi.len(), 2);
    // Two quotes, the second of a file.
    let two = &row_of("two_quotes").attachments;
    assert_eq!(body(row_of("two_quotes")), "both");
    assert_eq!(two.len(), 3);
    assert_eq!(quote(&two[1]).3, Some(ids["file"].clone()));
    assert!(matches!(
        two[2],
        Attachment {
            depth: 1,
            content: AttachmentContent::File { .. }
        }
    ));
    // A link preview.
    assert_eq!(
        row_of("link").attachments,
        vec![Attachment {
            depth: 0,
            content: AttachmentContent::LinkPreview {
                url: "https://example.com/".into(),
                title: Some("Example Domain".into()),
                description: None,
                site: Some("example.com".into()),
            }
        }]
    );
    // A removed file.
    assert_eq!(
        row_of("removed").attachments,
        vec![Attachment {
            depth: 0,
            content: AttachmentContent::Removed
        }]
    );

    // Every address absolute and free of credentials; files of this server.
    for r in &t.rows {
        for a in &r.attachments {
            for u in addresses(a) {
                let parsed = url::Url::parse(&u).unwrap();
                assert!(parsed.username().is_empty() && parsed.password().is_none());
                assert!(!u.contains("rc_token") && !u.contains("rc_uid"), "{u}");
                if matches!(
                    a.content,
                    AttachmentContent::Image { .. } | AttachmentContent::File { .. }
                ) {
                    assert!(u.starts_with(&format!("{base}/file-upload/")), "{u}");
                }
            }
        }
    }
    // The inline preview never reaches the snapshot.
    let preview = att["image_preview"].as_str().unwrap();
    assert!(!format!("{t:?}").contains(&preview[..40]));
}

/// The same messages as they arrive over the room stream (DDP dates, the
/// echo of each send and its updates) give the same rows as over REST.
#[test]
fn captured_attachments_over_the_stream() {
    if proxied() {
        return;
    }
    let (rid, ids) = captured();
    let rest = setup_f1("f1-rest-cmp", true, |_| {});
    let obs = RoomRec::new();
    let _r = open(&rest.account, &rid, &obs).unwrap();
    let from_rest = obs.wait_timeline("the captured page", |t| {
        t.first_page_loaded && row(t, &ids["removed"]).is_some()
    });

    let s = setup_f1("f1-stream", false, |_| {});
    let obs = RoomRec::new();
    let _room = open(&s.account, &rid, &obs).unwrap();
    obs.wait_timeline("the empty first page", |t| t.first_page_loaded);
    for frame in f1("f1_stream_frames.json").as_array().unwrap() {
        push_message(&s.mock, frame["fields"]["args"][0].clone());
    }
    // The frames end with the reactions set on "original" one by one: wait for
    // the last of them, not for the last message, or a slow machine compares
    // a row from in between.
    let last = ids["link"].clone();
    let original = ids["original"].clone();
    let reactions = by_id(&from_rest, &original).reactions.len();
    let t = obs.wait_timeline("the streamed messages", |t| {
        row(t, &last).is_some() && row(t, &original).is_some_and(|r| r.reactions.len() == reactions)
    });
    for role in [
        "original",
        "image_caption",
        "image",
        "file",
        "audio",
        "video",
        "quote",
        "quote_of_quote",
        "quote_image",
        "two_quotes",
    ] {
        let (a, b) = (by_id(&t, &ids[role]), by_id(&from_rest, &ids[role]));
        // The two mocks listen on different ports.
        let fields = |r: &MessageRow, base: &str| {
            format!("{:?} {:?} {:?}", r.attachments, r.body, r.reactions).replace(base, "<base>")
        };
        assert_eq!(
            fields(a, &s.mock.url()),
            fields(b, &rest.mock.url()),
            "{role}"
        );
    }
}

/// Catches the reaction records (point 4): the server's own keys, the alias
/// as a key of its own, and a custom emoji's picture. The dev server has no
/// custom emoji (adding one would change it), so the custom one is the
/// captured message's reaction under a custom name of the mock's list.
#[test]
fn reactions_carry_keys_and_custom_pictures() {
    if proxied() {
        return;
    }
    let (rid, ids) = captured();
    let s = setup_f1("f1-reactions", true, |m| {
        m.route(
            "GET",
            "/api/v1/emoji-custom.list",
            Reply::json(
                200,
                json!({"emojis": {"update": [{"_id": "e1", "name": "party_parrot",
                    "aliases": [], "extension": "gif", "_updatedAt": "2026-12-01T00:00:00.000Z"}],
                    "remove": []}, "success": true}),
            ),
        );
    });
    {
        let mut h = s.rooms.history.lock().unwrap();
        let list = h.get_mut(&rid).unwrap();
        let m = list
            .iter_mut()
            .find(|(_, m)| m["_id"] == ids["original"].as_str())
            .unwrap();
        m.1["reactions"][":party_parrot:"] = json!({"usernames": ["bob"]});
    }
    let obs = RoomRec::new();
    let _room = open(&s.account, &rid, &obs).unwrap();
    let t = obs.wait_timeline("the captured page", |t| {
        row(t, &ids["original"]).is_some_and(|r| r.reactions.len() == 4)
    });
    let r = by_id(&t, &ids["original"]);
    let got: Vec<_> = r
        .reactions
        .iter()
        .map(|x| {
            (
                x.key.as_str(),
                x.emoji.as_str(),
                x.image_url.clone(),
                x.count,
                x.mine,
            )
        })
        .collect();
    let base = s.mock.url();
    assert_eq!(
        got,
        vec![
            (":+1:", "👍\u{fe0f}", None, 2, true),
            (
                ":party_parrot:",
                ":party_parrot:",
                Some(format!("{base}/emoji-custom/party_parrot.gif")),
                1,
                false
            ),
            (":tada:", "🎉", None, 1, false),
            (":thumbsup:", "👍\u{fe0f}", None, 1, true),
        ]
    );
    // Reacting is allowed in this room, not in the read-only one.
    assert!(t.header.can_react);
    let ro = RoomRec::new();
    let _ro = open(&s.account, RO, &ro).unwrap();
    assert!(
        !ro.wait_timeline("the read-only room", |t| t.first_page_loaded)
            .header
            .can_react
    );
}

/// Catches the ephemeral mark (point 5): the refusal the server sent the
/// user alone (captured on the `{uid}/message` stream) is marked; the
/// room's own messages are not.
#[test]
fn ephemeral_messages_are_marked() {
    if proxied() {
        return;
    }
    let s = setup("f1-ephemeral");
    let obs = RoomRec::new();
    let _room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let frame = &f1("f1_ephemeral_frames.json")[0];
    let mut m = frame["fields"]["args"][0].clone();
    m["rid"] = json!(QUIET);
    let id = m["_id"].as_str().unwrap().to_owned();
    s.mock
        .stream("stream-notify-user", &format!("{UID}/message"), json!([m]));
    let t = obs.wait_timeline("the ephemeral row", |t| row(t, &id).is_some());
    assert!(by_id(&t, &id).ephemeral);
    assert!(t.rows.iter().filter(|r| r.id != id).all(|r| !r.ephemeral));
}

/// Catches the first-page flag (point 6): a send while the first page is
/// held gives the room a row, yet the page is not loaded until it arrives.
#[test]
fn first_page_loaded_is_not_guessed_from_rows() {
    if proxied() {
        return;
    }
    let s = setup("f1-first-page");
    let gate = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(gate.clone());
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let id = send(&room, "early").unwrap();
    let t = room.snapshot();
    assert!(row(&t, &id).is_some());
    assert!(!t.first_page_loaded);
    assert!(t.loading_before);
    gate.open();
    let t = obs.wait_timeline("the first page", |t| t.first_page_loaded);
    assert!(t.rows.len() > 1);
}

// --- sending ------------------------------------------------------------------

fn sends(s: &Setup) -> Vec<String> {
    s.mock
        .requests_to("POST", "/api/v1/chat.sendMessage")
        .iter()
        .map(|r| r.json()["message"]["msg"].as_str().unwrap().to_owned())
        .collect()
}

fn command() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::CommandNotSent,
    }
}

/// Catches the command rule of the send path (point 2): what the desktop
/// takes for a slash command is never posted, whatever comes with it.
#[test]
fn commands_are_never_posted() {
    if proxied() {
        return;
    }
    let s = setup("f1-commands");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let quoted = mid(QUIET, 0);
    for text in [
        "/leave",
        "   /leave",
        "\n\n/remind me tomorrow card 4111",
        "/msg @bob hi\nthere",
        "/giphy ```cats",
    ] {
        assert_eq!(send(&room, text), Err(command()), "{text:?}");
        assert_eq!(
            send_quoting(&room, text, &[&quoted]),
            Err(command()),
            "{text:?} quoting"
        );
    }
    // Before the room's own rules: a read-only room refuses it as a command.
    let ro = RoomRec::new();
    let ro_room = open(&s.account, RO, &ro).unwrap();
    assert_eq!(send(&ro_room, "/leave"), Err(command()));
    assert!(sends(&s).is_empty());
    assert!(
        room.snapshot()
            .rows
            .iter()
            .all(|r| r.delivery == Delivery::Sent)
    );
}

/// The forms the desktop sends as plain text go out as they are; an unclosed
/// code block is closed.
#[test]
fn escaped_slashes_and_code_blocks_are_sent_as_the_desktop_sends_them() {
    if proxied() {
        return;
    }
    let s = setup("f1-escaped");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    for text in [
        "//leave",
        "\\/leave",
        "hello\n/leave",
        "/ leave",
        "/usr/bin/ls -l",
    ] {
        let id = send(&room, text).unwrap();
        obs.wait_timeline("sent", |t| is_sent(t, &id));
    }
    let id = send(&room, "  ```\nfn main() {}  ").unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    assert_eq!(
        sends(&s),
        vec![
            "//leave",
            "\\/leave",
            "hello\n/leave",
            "/ leave",
            "/usr/bin/ls -l",
            "```\nfn main() {}\n```"
        ]
    );
}

/// The limit counts the text that goes out: the closed code block and the
/// quote links.
#[test]
fn the_limit_counts_the_final_text() {
    if proxied() {
        return;
    }
    let s = setup_with("f1-limit", |m| {
        m.set_setting("Message_MaxAllowedSize", json!(60));
    });
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    // 57 + "\n```" = 61.
    let block = format!("```{}", "x".repeat(54));
    assert_eq!(
        send(&room, &block),
        Err(FfiError::MessageTooLong { max: 60 })
    );
    // The quote link alone is longer than the room left for the text.
    let quoted = mid(QUIET, 0);
    let link_len = format!("[ ]({}/channel/quiet?msg={quoted})\n", s.mock.url()).len();
    let fits = "y".repeat(60 - link_len);
    let over = "y".repeat(61 - link_len);
    assert_eq!(
        send_quoting(&room, &over, &[&quoted]),
        Err(FfiError::MessageTooLong { max: 60 })
    );
    let id = send_quoting(&room, &fits, &[&quoted]).unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    assert_eq!(sends(&s).len(), 1);
    assert_eq!(sends(&s)[0].encode_utf16().count(), 60);
}

/// Catches the quote reply (point 2): the text as the server gets it, for
/// one and two quoted messages, in a channel and a direct message, with the
/// server's `Site_Url` when it has one; the pending row shows no link line.
#[test]
fn quote_replies_as_the_server_gets_them() {
    if proxied() {
        return;
    }
    let s = setup_f1("f1-quotes", false, |_| {});
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let (q0, q1) = (mid(QUIET, 0), mid(QUIET, 1));
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    // Duplicates count once.
    let id = send_quoting(&room, "agreed", &[&q0, &q0]).unwrap();
    // The pending row shows the text only.
    assert_eq!(body(by_id(&room.snapshot(), &id)), "agreed");
    gate.open();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    let id = send_quoting(&room, "both", &[&q1, &q0]).unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    let dm_obs = RoomRec::new();
    let dm = open(&s.account, DM, &dm_obs).unwrap();
    dm_obs.wait_timeline("the first page", first_page);
    let id = send_quoting(&dm, "ok", &["dm-1"]).unwrap();
    dm_obs.wait_timeline("sent", |t| is_sent(t, &id));
    let site = "http://localhost:3000";
    assert_eq!(
        sends(&s),
        vec![
            format!("[ ]({site}/channel/quiet?msg={q0})\nagreed"),
            format!("[ ]({site}/channel/quiet?msg={q1})\n[ ]({site}/channel/quiet?msg={q0})\nboth"),
            format!("[ ]({site}/direct/{DM}?msg=dm-1)\nok"),
        ]
    );
}

/// Without `Site_Url` the links name the address the account connects to.
#[test]
fn quote_links_without_a_site_url_name_the_connection() {
    if proxied() {
        return;
    }
    let s = setup("f1-quote-base");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let q = mid(QUIET, 2);
    let id = send_quoting(&room, "yes", &[&q]).unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    assert_eq!(
        sends(&s),
        vec![format!("[ ]({}/channel/quiet?msg={q})\nyes", s.mock.url())]
    );
}

/// A `Site_Url` that is not an http(s) URL is not used for quote links (the
/// server would not turn them into quotes): they name the connection. Seen
/// to catch: the old composer's `Site_Url` rule (review B's mutation M5a).
#[test]
fn quote_links_ignore_a_site_url_without_a_scheme() {
    if proxied() {
        return;
    }
    let s = setup_with("f1-quote-bad-site", |m| {
        m.set_setting("Site_Url", json!("chat.example.com"));
    });
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let q = mid(QUIET, 2);
    let id = send_quoting(&room, "yes", &[&q]).unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    assert_eq!(
        sends(&s),
        vec![format!("[ ]({}/channel/quiet?msg={q})\nyes", s.mock.url())]
    );
}

/// Only sent messages this room shows can be quoted: not an unknown id, a
/// shown message of another open room, a pending message, nor this room's
/// system, removed, undecrypted or ephemeral rows (each shown here). Seen
/// to catch: each of those checks of `quote_links` removed, and a message
/// of any open room accepted (review B's mutation M6).
#[test]
fn quoting_another_message_is_refused() {
    if proxied() {
        return;
    }
    let s = setup("f1-quote-refused");
    let (sys, removed, encrypted) = ("q-sys", "q-rm", "q-e2e");
    {
        let mut h = s.rooms.history.lock().unwrap();
        let quiet = h.get_mut(QUIET).unwrap();
        for (i, (id, t, text)) in [
            (sys, "uj", "bob"),
            (removed, "rm", "Message removed"),
            (encrypted, "e2e", "4Y2qmHfmRkeYzxk2"),
        ]
        .into_iter()
        .enumerate()
        {
            let ts = T0 + 10_000 + i as i64 * 1000;
            let mut m = message(QUIET, id, ts, (BOB, "bob"), text);
            m["t"] = json!(t);
            quiet.push((ts, m));
        }
    }
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let frame = &f1("f1_ephemeral_frames.json")[0];
    let mut eph = frame["fields"]["args"][0].clone();
    eph["rid"] = json!(QUIET);
    let ephemeral = eph["_id"].as_str().unwrap().to_owned();
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/message"),
        json!([eph]),
    );
    let t = obs.wait_timeline("the ephemeral row", |t| row(t, &ephemeral).is_some());
    for id in [sys, removed, encrypted] {
        assert!(row(&t, id).is_some(), "{id} is shown");
    }
    let main = RoomRec::new();
    let _main = open(&s.account, MAIN, &main).unwrap();
    let other = mid(MAIN, 119);
    main.wait_timeline("the other room's message", |t| row(t, &other).is_some());
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let pending = send(&room, "on its way").unwrap();
    for id in [
        "nope",
        other.as_str(),
        pending.as_str(),
        sys,
        removed,
        encrypted,
        ephemeral.as_str(),
    ] {
        assert!(
            matches!(
                send_quoting(&room, "reply", &[&mid(QUIET, 0), id]),
                Err(FfiError::InvalidArgument { .. })
            ),
            "{id}"
        );
    }
    gate.open();
    obs.wait_timeline("sent", |t| is_sent(t, &pending));
    assert_eq!(sends(&s), vec!["on its way"]);
}

/// A failed quote reply goes out again with the same whole text.
#[test]
fn a_failed_quote_reply_is_retried_with_the_same_text() {
    if proxied() {
        return;
    }
    let s = setup("f1-quote-retry");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let id = send_quoting(&room, "again", &[&mid(QUIET, 1)]).unwrap();
    obs.wait_timeline("failed", |t| {
        row(t, &id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    assert_eq!(retry(&room, &id), Ok(()));
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    let sent = sends(&s);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0], sent[1]);
    assert!(sent[0].starts_with("[ ](") && sent[0].ends_with(")\nagain"));
}

// --- refusals -----------------------------------------------------------------

/// Catches the refusal error (point 1): the server's refusal of a send (the
/// captured answer of a read-only room, and the 401 of a missing
/// permission) is `Refused` with its kind, the account stays signed in, and
/// neither the server's sentence nor the typed text reaches the error, the
/// snapshot or a log line.
#[test]
fn server_refusals_carry_no_text() {
    if proxied() {
        return;
    }
    let logs = logs();
    let s = setup("f1-refusals");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    const TYPED: &str = "typed-text-4d1f";
    for (file, refusal) in [
        ("refusal_read_only.json", Refusal::RoomNotWritable),
        ("refusal_unauthorized_hide.json", Refusal::NotAllowed),
        ("refusal_not_member.json", Refusal::NotAllowed),
    ] {
        let v = f1(file);
        let status = u16::try_from(v["status"].as_u64().unwrap()).unwrap();
        s.mock.route(
            "POST",
            "/api/v1/chat.sendMessage",
            Reply::json(status, v["body"].clone()),
        );
        let id = send(&room, TYPED).unwrap();
        let t = obs.wait_timeline("failed", |t| {
            row(t, &id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
        });
        let Delivery::Failed { error } = &by_id(&t, &id).delivery else {
            unreachable!()
        };
        assert_eq!(error.kind, ErrorKind::Refused { refusal }, "{file}");
        assert_eq!(error.reason, None, "{file}");
        assert!(
            !format!("{t:?}").contains("readonly"),
            "the server's text in the snapshot"
        );
        room.discard(id.clone());
        obs.wait_timeline("discarded", |t| row(t, &id).is_none());
    }
    assert!(matches!(
        s.account.state().phase,
        rustket_ffi::AccountPhase::SignedIn
    ));
    // A history page the server refuses.
    s.mock.route(
        "GET",
        "/api/v1/rooms.history",
        Reply::json(403, f1("refusal_forbidden.json")["body"].clone()),
    );
    let other = RoomRec::new();
    let _o = open(&s.account, OTHER, &other).unwrap();
    let t = other.wait_timeline("the refused page", |t| t.history_error.is_some());
    assert_eq!(
        t.history_error.unwrap().kind,
        ErrorKind::Refused {
            refusal: Refusal::NotAllowed
        }
    );
    wait_log(&logs, &s.account.server_id(), "sending a message failed");
    wait_log(&logs, &s.account.server_id(), "history page failed");
    // The texts of the three sends' answers and the history page's.
    for line in logs.flushed() {
        for secret in [TYPED, "readonly", "error-not-allowed", "unauthorized"] {
            assert!(!line.contains(secret), "{secret} in {line}");
        }
    }
}
