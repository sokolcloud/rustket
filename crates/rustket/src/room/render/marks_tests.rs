//! The notes of a message the gate cut (design §3.5 "Timeline row",
//! §3.12 `rustket`): each appears for its mark and not without it, a forged
//! cache row still shows its content, and a stub's lock line.

#![allow(clippy::unwrap_used)]

use rocketchat::bound::{self, MessageMarks};
use rocketchat::models::{Message, MessageAttachment};
use serde_json::{Value, json};

use super::budget_tests::{Fx, copied, labels};
use super::message_key;

fn en(key: &str) -> String {
    crate::i18n::t!(key, locale = "en").into_owned()
}

/// Every note a mark can add, in English.
fn notes() -> Vec<String> {
    let mut all: Vec<String> = [
        "room_render.text_cut",
        "room_render.attachment_text_cut",
        "room_render.encrypted_too_large",
        "room_render.part_hidden",
    ]
    .iter()
    .map(|k| en(k))
    .collect();
    for form in ["one", "few", "many"] {
        let t = crate::i18n::t!(
            format!("room_render.attachments_hidden_{form}"),
            locale = "en",
            count = 3
        );
        all.push(t.into_owned());
    }
    all
}

fn shown_notes(m: &Message, fx: &Fx) -> Vec<String> {
    let notes = notes();
    labels(m, fx)
        .into_iter()
        .filter(|l| notes.contains(l))
        .collect()
}

/// A text and two attachments with texts.
fn ordinary() -> Message {
    let card = |t: &str| MessageAttachment {
        text: Some(t.into()),
        ..Default::default()
    };
    Message {
        id: "m1".into(),
        rid: "r1".into(),
        msg: "body text".into(),
        attachments: Some(vec![card("first card"), card("second card")]),
        ..Default::default()
    }
}

fn marked(b: MessageMarks) -> Message {
    Message {
        bounded: b,
        ..ordinary()
    }
}

#[test]
fn each_note_follows_its_mark() {
    let fx = Fx::new();
    assert!(shown_notes(&ordinary(), &fx).is_empty());
    let cases: Vec<(MessageMarks, Vec<String>)> = vec![
        (
            MessageMarks {
                text_cut: Some(2 << 20),
                ..Default::default()
            },
            vec![en("room_render.text_cut")],
        ),
        (
            MessageMarks {
                cut_attachments: vec![1],
                ..Default::default()
            },
            vec![en("room_render.attachment_text_cut")],
        ),
        (
            MessageMarks {
                more_attachments: 3,
                ..Default::default()
            },
            vec!["3 more attachments are not shown.".into()],
        ),
        (
            MessageMarks {
                part_hidden: true,
                ..Default::default()
            },
            vec![en("room_render.part_hidden")],
        ),
        // Marks with no note on a row: a forged `encrypted_too_large` on
        // a message that is no stub, and the list marks (counts, actions).
        (
            MessageMarks {
                encrypted_too_large: true,
                payload_pruned: true,
                replies_total: Some(30_000),
                starred_total: Some(30_000),
                ..Default::default()
            },
            vec![],
        ),
    ];
    for (b, want) in cases {
        let m = marked(b.clone());
        assert_eq!(shown_notes(&m, &fx), want, "{b:?}");
        // The content is drawn as without the mark.
        assert_eq!(copied(&m, &fx), copied(&ordinary(), &fx), "{b:?}");
    }
}

/// The attachment note sits under the card it is about, the text note under
/// the body.
#[test]
fn notes_sit_under_their_part() {
    let fx = Fx::new();
    let m = marked(MessageMarks {
        text_cut: Some(2 << 20),
        cut_attachments: vec![0],
        more_attachments: 1,
        part_hidden: true,
        ..Default::default()
    });
    let all = labels(&m, &fx);
    let at = |s: &str| all.iter().position(|l| l == s).unwrap();
    let hidden = "1 more attachment is not shown.";
    assert!(at(&en("room_render.text_cut")) < at(&en("room_render.attachment_text_cut")));
    assert!(at(&en("room_render.attachment_text_cut")) < at(hidden));
    assert!(at(hidden) < at(&en("room_render.part_hidden")));
}

fn gated(v: Value) -> Message {
    bound::from_value(v, &bound::MESSAGE).unwrap()
}

/// A text and an attachment text over 1 MiB, through the real gate: the
/// beginnings are drawn with their notes.
#[test]
fn a_cut_message_shows_its_beginning_and_notes() {
    let fx = Fx::new();
    let long = "word ".repeat((1 << 20) / 5 + 100);
    let base = || json!({"_id": "m1", "rid": "r1", "u": {"_id": "u1", "username": "bob"}});
    let mut v = base();
    v["msg"] = json!(format!("START {long}"));
    let text = gated(v);
    assert!(text.bounded.text_cut.is_some());
    assert!(copied(&text, &fx).starts_with("START word"));
    assert_eq!(shown_notes(&text, &fx), [en("room_render.text_cut")]);
    // The body's text would take the row's whole folded budget: the card
    // goes in a message of its own.
    let mut v = base();
    v["msg"] = json!("short");
    v["attachments"] = json!([{"text": format!("CARD {long}")}]);
    let card = gated(v);
    assert_eq!(card.bounded.cut_attachments, vec![0]);
    assert!(copied(&card, &fx).contains("CARD word"));
    assert_eq!(
        shown_notes(&card, &fx),
        [en("room_render.attachment_text_cut")]
    );
}

/// A tampered cache row with every mark set: its text and attachments are
/// shown, the marks add notes and hide nothing.
#[test]
fn a_forged_cache_row_still_shows_its_content() {
    let fx = Fx::new();
    let row = json!({
        "_id": "m1", "rid": "r1", "u": {"_id": "u1", "username": "bob"},
        "msg": "kept text",
        "attachments": [{"text": "kept card"}, {"text": "second card"}],
        "reactions": {":tada:": {"usernames": ["bob"]}},
        "_rustketBounded": {
            "textCut": 9_000_000, "cutAttachments": [0, 1], "moreAttachments": 3,
            "moreReactions": 7, "reactionTotals": {":tada:": 30_000},
            "repliesTotal": 50_000, "starredTotal": 50_000, "partHidden": true,
            "payloadPruned": true, "encryptedTooLarge": true
        }
    });
    let m: Message = bound::from_cache(row, &bound::MESSAGE).unwrap();
    assert!(m.bounded.part_hidden && m.bounded.encrypted_too_large);
    let shown = copied(&m, &fx);
    for part in ["kept text", "kept card", "second card"] {
        assert!(shown.contains(part), "{part} in {shown:?}");
    }
    let notes = shown_notes(&m, &fx);
    assert_eq!(notes.len(), 5, "{notes:?}");
    assert!(!notes.contains(&en("room_render.encrypted_too_large")));
}

/// An E2E message the gate stripped of its `content`: `t: e2e`, no
/// content, an empty `msg`, and a server file.
fn stub(too_large: bool) -> Message {
    Message {
        id: "s1".into(),
        rid: "r1".into(),
        t: Some("e2e".into()),
        attachments: Some(vec![MessageAttachment {
            kind: Some("file".into()),
            title: Some("server-file.bin".into()),
            title_link: Some("/file-upload/f1/server-file.bin".into()),
            ..Default::default()
        }]),
        bounded: MessageMarks {
            encrypted_too_large: too_large,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A marked stub shown as decrypted (nothing to decrypt) gets the lock line
/// above the server's attachments; an unmarked one (the web's
/// confirm-upload edge) is drawn exactly as before.
#[test]
fn a_decrypted_stub_shows_the_lock_line_then_its_attachments() {
    use rustket_core::e2e::shown as mark;
    let fx = Fx::new();
    let decrypted = |too_large| {
        let mut m = stub(too_large);
        mark::set_marker(&mut m, mark::DECRYPTED);
        m
    };
    let lock = en("room_render.encrypted_too_large");
    let with = labels(&decrypted(true), &fx);
    let without = labels(&decrypted(false), &fx);
    // The lock icon's glyph, then the line, then what the unmarked stub draws.
    assert_eq!(with.get(1), Some(&lock), "{with:?}");
    assert!(
        with.iter().any(|l| l.contains("server-file.bin")),
        "{with:?}"
    );
    assert!(!without.contains(&lock));
    assert_eq!(with[2..], without[..]);
}

/// Not decrypted (here: never processed): the marked stub's lock line
/// replaces the placeholder; the unmarked one keeps it.
#[test]
fn an_undecrypted_stub_says_why() {
    let fx = Fx::new();
    let lock = en("room_render.encrypted_too_large");
    let placeholder = en("e2e.encrypted_message");
    let with = labels(&stub(true), &fx);
    let without = labels(&stub(false), &fx);
    assert!(
        with.contains(&lock) && !with.contains(&placeholder),
        "{with:?}"
    );
    assert!(without.contains(&placeholder) && !without.contains(&lock));
}

/// A row is rebuilt when a mark changes what it draws.
#[test]
fn drawn_marks_change_the_row_key() {
    let k = |b: MessageMarks| message_key(&marked(b), Some("me"), Some("u-me"));
    let base = k(MessageMarks::default());
    let drawn = [
        MessageMarks {
            text_cut: Some(1),
            ..Default::default()
        },
        MessageMarks {
            cut_attachments: vec![0],
            ..Default::default()
        },
        MessageMarks {
            more_attachments: 1,
            ..Default::default()
        },
        MessageMarks {
            more_reactions: 1,
            ..Default::default()
        },
        MessageMarks {
            part_hidden: true,
            ..Default::default()
        },
        MessageMarks {
            encrypted_too_large: true,
            ..Default::default()
        },
    ];
    for b in drawn {
        assert_ne!(k(b.clone()), base, "{b:?}");
    }
    // A reaction total changes the count drawn.
    let mut m = ordinary();
    m.reactions = Some(
        [(
            ":tada:".to_owned(),
            rocketchat::models::Reaction {
                usernames: vec!["bob".into()],
                names: None,
            },
        )]
        .into(),
    );
    let before = message_key(&m, Some("me"), Some("u-me"));
    m.bounded.reaction_totals.insert(":tada:".into(), 30_000);
    assert_ne!(message_key(&m, Some("me"), Some("u-me")), before);
}

/// A caller that draws the text in place of the body (a poll card) still
/// shows the body's cut note: `body_trailer` puts it first.
#[test]
fn the_trailer_keeps_the_cut_note() {
    let fx = Fx::new();
    let m = marked(MessageMarks {
        text_cut: Some(2_000_000),
        ..MessageMarks::default()
    });
    rust_i18n::set_locale("en");
    let drawn = iced::widget::Column::with_children(super::body_trailer(&m, &fx.rc()));
    let texts = crate::tree_probe::texts(drawn.into());
    assert!(texts.contains(&en("room_render.text_cut")), "{texts:?}");
}

/// With an empty body, `plain_text_cut` follows the first attachment's mark.
#[test]
fn plain_text_cut_reads_the_first_attachment() {
    let mut m = marked(MessageMarks {
        cut_attachments: vec![0],
        ..MessageMarks::default()
    });
    m.msg = String::new();
    m.md = None;
    m.attachments = Some(vec![MessageAttachment {
        text: Some("kept".into()),
        ..Default::default()
    }]);
    assert!(super::plain_text_cut(&m));
    m.bounded.cut_attachments = vec![1];
    assert!(!super::plain_text_cut(&m));
}
