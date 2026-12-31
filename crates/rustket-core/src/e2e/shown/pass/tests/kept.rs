//! What an instance that keeps texts shows while the keys are away.

use super::*;
use crate::e2e::shown::kept::{Kept, MAX_BYTES, MAX_TEXTS};

const RID: &str = "r-kept";

/// An instance that opened a message of [`RID`], and what it takes to go on.
struct Opened {
    shown: Shown,
    key: rocketchat::e2e::RoomKey,
    server: ServerUrl,
    /// The message as the server sent it.
    raw: Message,
}

/// `raw` opened by a manager that is gone since.
async fn opened_by(shown: Shown, payload: Value) -> Opened {
    let (mgr, key, server) = manager_with_key(RID).await;
    let raw = sealed("m1", RID, &key, payload);
    let mut row = raw.clone();
    assert!(process(&shown, &mut row, Some(mgr), &server));
    assert!(shown.is_decrypted(&row));
    // The next session's manager: what waited is tried again.
    shown.keys_changed();
    Opened {
        shown,
        key,
        server,
        raw,
    }
}

async fn opened(payload: Value) -> Opened {
    opened_by(Shown::keeping_texts(), payload).await
}

fn process(shown: &Shown, m: &mut Message, mgr: Option<E2eManager>, server: &ServerUrl) -> bool {
    process_with(shown, m, mgr, server, &NoQuotes, Hooks::default())
}

fn process_with(
    shown: &Shown,
    m: &mut Message,
    mgr: Option<E2eManager>,
    server: &ServerUrl,
    quotes: &dyn Quotes,
    hooks: Hooks<'_>,
) -> bool {
    let mut ws = Workspace::new();
    ws.set_e2e(mgr);
    shown.process(m, &Env::new(&ws, server, quotes).with_hooks(hooks))
}

/// A manager that holds `key` for [`RID`].
async fn manager_holding(key: &rocketchat::e2e::RoomKey) -> E2eManager {
    let (mgr, _, _) = manager_with_key("r-elsewhere").await;
    give_room_key(&mgr, RID, key.clone()).await;
    mgr
}

/// Whether the current key of [`RID`] is known to be the room's.
fn proven(mgr: &E2eManager) -> bool {
    let keys = crate::e2e::read(&mgr.inner.keys);
    keys[RID].current.as_ref().unwrap().is_proven()
}

/// The copy `raw` a reaction later.
fn again(raw: &Message) -> Message {
    let mut m = raw.clone();
    m.updated_at = rocketchat::RcDate::from_millis(9_000);
    m.reactions =
        serde_json::from_value(serde_json::json!({":a:": {"usernames": ["bob"]}})).unwrap();
    m
}

/// Without a manager, with one that loads and with one that has no key for
/// the room yet, the same envelope opens again; then the manager opens the
/// row itself, which proves the key and changes nothing of the row. Red with
/// `Shown::new`, the proof also with `done` left true.
#[tokio::test]
async fn an_open_message_stays_open_until_the_keys_are_there() {
    let o = opened(serde_json::json!({"msg": "secret text"})).await;
    let loading = new_manager().0;
    let without_key = manager_with_key("r-elsewhere").await.0;
    for mgr in [None, Some(loading), Some(without_key)] {
        let mut row = again(&o.raw);
        assert!(process(&o.shown, &mut row, mgr.clone(), &o.server));
        assert_eq!(row.msg, "secret text");
        assert!(row.md.is_some() && row.reactions.is_some());
        assert!(o.shown.is_decrypted(&row));
        // The same version again, as after a reconnect.
        let mut same = o.raw.clone();
        process(&o.shown, &mut same, mgr.clone(), &o.server);
        assert!(o.shown.is_decrypted(&same));
        // Still no key: it stays, and says that nothing changed.
        o.shown.keys_changed();
        assert!(!process(&o.shown, &mut row, mgr, &o.server));
        assert!(o.shown.is_decrypted(&row));

        o.shown.keys_changed();
        let mgr = manager_holding(&o.key).await;
        assert!(!proven(&mgr));
        let before = row.clone();
        assert!(!process(&o.shown, &mut row, Some(mgr.clone()), &o.server));
        assert_eq!(row, before);
        assert!(o.shown.is_decrypted(&row));
        assert!(proven(&mgr), "the manager opened it itself");
        // Done now.
        o.shown.keys_changed();
        let idle = manager_holding(&o.key).await;
        assert!(!process(&o.shown, &mut row, Some(idle.clone()), &o.server));
        assert!(!proven(&idle));
    }
}

/// Only the same envelope of the same message in the same room, only in the
/// instance that opened it, and only until the texts are forgotten.
#[tokio::test]
async fn nothing_else_opens_without_the_keys() {
    let payload = || serde_json::json!({"msg": "secret text"});
    let o = opened(payload()).await;
    let closed = |shown: &Shown, m: &Message, what: &str| {
        let mut m = m.clone();
        process(shown, &mut m, None, &o.server);
        assert_eq!(shown.state(&m), Some(State::Locked), "{what}");
        assert!(m.msg.is_empty() && m.md.is_none(), "{what}");
    };
    // Another ciphertext, also of the same text and with the same date.
    closed(
        &o.shown,
        &sealed("m1", RID, &o.key, payload()),
        "ciphertext",
    );
    for (field, value) in [("kid", "other"), ("iv", "AAAAAAAAAAAAAAAA")] {
        let mut m = o.raw.clone();
        m.content.as_mut().unwrap()[field] = value.into();
        closed(&o.shown, &m, field);
    }
    let mut id = o.raw.clone();
    id.id = "m2".into();
    closed(&o.shown, &id, "id");
    let mut room = o.raw.clone();
    room.rid = "r-other".into();
    closed(&o.shown, &room, "room");
    closed(&Shown::keeping_texts(), &o.raw, "another instance");

    let mut row = o.raw.clone();
    process(&o.shown, &mut row, None, &o.server);
    assert!(o.shown.is_decrypted(&row));
    assert!(!format!("{:?}", o.shown).contains("secret"));
    o.shown.forget_texts();
    closed(&o.shown, &o.raw, "forgotten");

    let plain = opened_by(Shown::new(), payload()).await;
    let mut m = plain.raw.clone();
    process(&plain.shown, &mut m, None, &plain.server);
    assert_eq!(plain.shown.state(&m), Some(State::Locked));
}

/// An edit replaces what is kept: the older version does not open any more.
#[tokio::test]
async fn an_edit_replaces_the_text() {
    let o = opened(serde_json::json!({"msg": "first"})).await;
    let mut edited = sealed("m1", RID, &o.key, serde_json::json!({"msg": "second"}));
    edited.updated_at = rocketchat::RcDate::from_millis(2_000);
    let mgr = manager_holding(&o.key).await;
    process(&o.shown, &mut edited.clone(), Some(mgr), &o.server);
    let mut late = o.raw.clone();
    process(&o.shown, &mut edited, None, &o.server);
    process(&o.shown, &mut late, None, &o.server);
    assert_eq!(edited.msg, "second");
    assert!(late.msg.is_empty());
}

/// A second envelope under the date of the first never opens with the first
/// one's text, also when that one is no longer kept: neither with the
/// manager, whose cache still holds it, nor later without one. Red with a
/// manager's cache that goes by the date alone.
#[tokio::test]
async fn an_envelope_with_the_date_of_another_has_its_own_text() {
    let o = opened(serde_json::json!({"msg": "first"})).await;
    let mgr = manager_holding(&o.key).await;
    process(&o.shown, &mut again(&o.raw), Some(mgr.clone()), &o.server);
    o.shown.forget_texts();
    let mut second = sealed("m1", RID, &o.key, serde_json::json!({"msg": "second"}));
    second.updated_at = again(&o.raw).updated_at;
    let mut row = second.clone();
    process(&o.shown, &mut row, Some(mgr), &o.server);
    assert_eq!(row.msg, "second");
    let mut later = second;
    later.updated_at = rocketchat::RcDate::from_millis(9_900);
    process(&o.shown, &mut later, None, &o.server);
    assert_eq!(later.msg, "second");
}

/// What was deleted since and a readable text beside the envelope are the
/// arriving copy's; the note does not come from the copy that was opened.
#[tokio::test]
async fn the_copy_decides_its_files_and_its_note() {
    let o = opened(serde_json::json!({"msg": "two files", "attachments": [
        {"type": "file", "fileId": "f1", "title": "gone.pdf", "title_link": "/file-upload/f1/x"},
        {"type": "file", "fileId": "f2", "title": "real.pdf", "title_link": "/file-upload/f2/x"}],
        "files": [{"_id": "f1", "name": "gone.pdf"}, {"_id": "f2", "name": "real.pdf"}],
        "file": {"_id": "f1", "name": "gone.pdf"}}))
    .await;
    let marks = std::cell::Cell::new(0);
    let mark = |_: &mut MessageAttachment, _: &ServerUrl, _: &str, _: &str, _: usize| {
        marks.set(marks.get() + 1);
    };
    let hooks = Hooks {
        mark_attachment: Some(&mark),
        ..Default::default()
    };
    let mut row = again(&o.raw);
    row.attachments = serde_json::from_value(serde_json::json!(
        [{"type": "removed-file", "fileId": "f1"}]
    ))
    .unwrap();
    // Twice: what is kept is not changed by the copy.
    for _ in 0..2 {
        let mut row = row.clone();
        process_with(&o.shown, &mut row, None, &o.server, &NoQuotes, hooks);
        let list: Vec<_> = row
            .attachments
            .iter()
            .flatten()
            .map(|a| (a.kind.as_deref(), a.title.as_deref()))
            .collect();
        assert_eq!(
            list,
            [
                (Some("removed-file"), None),
                (Some("file"), Some("real.pdf"))
            ]
        );
        let files = row.files.as_ref().unwrap();
        assert_eq!((files.len(), files[0].id.as_str()), (1, "f2"));
        assert_eq!(row.file.as_ref().unwrap().id, "f2");
        let plain = State::Decrypted { plaintext: false };
        assert_eq!(o.shown.state(&row), Some(plain));
    }
    assert_eq!(marks.get(), 4, "its files are marked");

    // A readable text beside the envelope: the note, and never that text.
    let noted = State::Decrypted { plaintext: true };
    let mut edited = o.raw.clone();
    edited.updated_at = rocketchat::RcDate::from_millis(9_500);
    edited.msg = "readable".into();
    process(&o.shown, &mut edited, None, &o.server);
    assert_eq!(edited.msg, "two files");
    assert_eq!(o.shown.state(&edited), Some(noted));
    // The manager's own opening keeps it.
    o.shown.keys_changed();
    let mgr = manager_holding(&o.key).await;
    process(&o.shown, &mut edited, Some(mgr.clone()), &o.server);
    assert_eq!(o.shown.state(&edited), Some(noted));

    // Opened from such a copy, the note stays with it.
    let noting = sealed("m9", RID, &o.key, serde_json::json!({"msg": "clean"}));
    let mut with_text = noting.clone();
    with_text.msg = "readable".into();
    process(&o.shown, &mut with_text, Some(mgr), &o.server);
    assert_eq!(o.shown.state(&with_text), Some(noted));
    let mut clean = again(&noting);
    process(&o.shown, &mut clean, None, &o.server);
    let plain = State::Decrypted { plaintext: false };
    assert_eq!(o.shown.state(&clean), Some(plain));
}

/// The quote of a pinned message and a quoted message open the same way.
#[tokio::test]
async fn pins_and_quotes_stay_open() {
    let o = opened(serde_json::json!({"msg": "quoted words"})).await;
    let mgr = manager_holding(&o.key).await;
    let pin = pin_of(&o);
    process(&o.shown, &mut pin.clone(), Some(mgr.clone()), &o.server);
    let mut later = again(&pin);
    process(&o.shown, &mut later, None, &o.server);
    assert!(!o.shown.pinned_undecrypted(&later));
    let quote = |m: &Message| m.attachments.as_ref().unwrap()[0].text.clone();
    assert_eq!(quote(&later).as_deref(), Some("quoted words"));
    o.shown.keys_changed();
    assert!(!process(&o.shown, &mut later, Some(mgr.clone()), &o.server));
    assert_eq!(quote(&later).as_deref(), Some("quoted words"));
    // Opened from memory it is not done: a manager's "no" closes it.
    let mut held = pin.clone();
    held.updated_at = rocketchat::RcDate::from_millis(9_100);
    process(&o.shown, &mut held, None, &o.server);
    assert!(!o.shown.pinned_undecrypted(&held));
    o.shown.keys_changed();
    let (other_key, _, _) = manager_with_key(RID).await;
    process(&o.shown, &mut held, Some(other_key), &o.server);
    assert!(o.shown.pinned_undecrypted(&held));
    process(&o.shown, &mut pin.clone(), Some(mgr.clone()), &o.server);
    // Another envelope in the pin is not the one that was opened.
    let other = sealed("x", RID, &o.key, serde_json::json!({"msg": "x"}));
    let mut changed = pin.clone();
    changed.attachments.as_mut().unwrap()[0].content = other.content;
    process(&o.shown, &mut changed, None, &o.server);
    assert!(o.shown.pinned_undecrypted(&changed));

    let text = format!("[ ]({LINK}) agreed");
    let quoting = sealed("m3", RID, &o.key, serde_json::json!({"msg": text}));
    let mut quoted = o.raw.clone();
    quoted.id = "q1".into();
    let answers = Answers::of([("q1", quoted)]);
    let mut row = quoting.clone();
    let none = Hooks::default();
    process_with(&o.shown, &mut row, Some(mgr), &o.server, &answers, none);
    assert_eq!(quote_texts(&row), ["quoted words"]);
    let mut row = again(&quoting);
    process_with(&o.shown, &mut row, None, &o.server, &answers, none);
    assert_eq!(quote_texts(&row), ["quoted words"]);
    assert!(o.shown.is_decrypted(&row));
}

/// A manager's "no" stands: over a kept text, over a row that was opened with
/// one, and afterwards without a manager.
#[tokio::test]
async fn what_a_manager_cannot_open_is_closed() {
    let o = opened(serde_json::json!({"msg": "secret text"})).await;
    let mut row = again(&o.raw);
    process(&o.shown, &mut row, None, &o.server);
    assert!(o.shown.is_decrypted(&row));
    o.shown.keys_changed();
    let (other, _, _) = manager_with_key(RID).await;
    for _ in 0..2 {
        let mut arrives = o.raw.clone();
        process(&o.shown, &mut arrives, Some(other.clone()), &o.server);
        assert_eq!(o.shown.state(&arrives), Some(State::NoKey));
    }
    assert!(process(&o.shown, &mut row, Some(other.clone()), &o.server));
    assert_eq!(o.shown.state(&row), Some(State::NoKey));
    assert!(row.msg.is_empty());
    assert!(
        !process(&o.shown, &mut row, Some(other), &o.server),
        "once per epoch"
    );
    let mut arrives = again(&o.raw);
    process(&o.shown, &mut arrives, None, &o.server);
    assert_eq!(o.shown.state(&arrives), Some(State::Locked));
}

/// A row opened with a kept text stays open when that text had to go for
/// newer ones before the keys came.
#[tokio::test]
async fn a_row_stays_open_without_its_kept_text() {
    let o = opened(serde_json::json!({"msg": "secret text"})).await;
    let mut row = again(&o.raw);
    process(&o.shown, &mut row, None, &o.server);
    let mut pin = pin_of(&o);
    let mgr = manager_holding(&o.key).await;
    process(&o.shown, &mut pin.clone(), Some(mgr), &o.server);
    pin.updated_at = rocketchat::RcDate::from_millis(9_000);
    process(&o.shown, &mut pin, None, &o.server);
    assert!(!o.shown.pinned_undecrypted(&pin));
    o.shown.forget_texts();
    o.shown.keys_changed();
    let epoch = o.shown.epoch.load(Ordering::SeqCst);
    for m in [&mut row, &mut pin] {
        assert!(!process(&o.shown, m, None, &o.server));
        // Asked once per epoch, not in every pass.
        let recorded = o.shown.prior_record(m, updated_ms(m)).unwrap();
        assert_eq!(recorded.epoch, epoch, "{}", m.id);
    }
    assert!(o.shown.is_decrypted(&row));
    assert!(!o.shown.pinned_undecrypted(&pin));
    // The manager still opens it itself.
    o.shown.keys_changed();
    let fresh = manager_holding(&o.key).await;
    process(&o.shown, &mut row, Some(fresh.clone()), &o.server);
    assert!(proven(&fresh));
}

/// A pin message of the message of `o`.
fn pin_of(o: &Opened) -> Message {
    let content = o.raw.content.clone().unwrap();
    let mut pin = msg(
        "pin1",
        serde_json::json!({"t": "message_pinned_e2e",
            "attachments": [{"author_name": "dave", "content": content}]}),
    );
    pin.rid = RID.into();
    pin
}

/// A manager's "no" to another envelope of the message, a late older copy,
/// says nothing of the one that is kept.
#[tokio::test]
async fn a_no_to_another_envelope_leaves_the_kept_text() {
    let o = opened(serde_json::json!({"msg": "secret text"})).await;
    let lost = rocketchat::e2e::RoomKey::generate();
    let mut older = sealed("m1", RID, &lost, serde_json::json!({"msg": "older"}));
    older.updated_at = rocketchat::RcDate::from_millis(500);
    let mgr = manager_holding(&o.key).await;
    process(&o.shown, &mut older, Some(mgr), &o.server);
    assert_eq!(o.shown.state(&older), Some(State::NoKey));
    let mut row = again(&o.raw);
    process(&o.shown, &mut row, None, &o.server);
    assert_eq!(row.msg, "secret text");
}

/// A copy that cannot be opened beside an open one of its version is tried
/// once per epoch and says then that nothing changed.
#[tokio::test]
async fn a_closed_copy_beside_an_open_one_settles() {
    let (other, _, _) = manager_with_key(RID).await;
    for shown in [Shown::new(), Shown::keeping_texts()] {
        let o = opened_by(shown, serde_json::json!({"msg": "secret text"})).await;
        let pin = pin_of(&o);
        let mgr = manager_holding(&o.key).await;
        process(&o.shown, &mut pin.clone(), Some(mgr.clone()), &o.server);
        o.shown.forget_texts();
        for without in [None, Some(other.clone())] {
            o.shown.keys_changed();
            let (mut row, mut pin) = (o.raw.clone(), pin.clone());
            for m in [&mut row, &mut pin] {
                assert!(process(&o.shown, m, without.clone(), &o.server));
                assert!(!process(&o.shown, m, without.clone(), &o.server));
            }
            assert!(row.msg.is_empty() && o.shown.pinned_undecrypted(&pin));
            // The keys open both.
            o.shown.keys_changed();
            for m in [&mut row, &mut pin] {
                assert!(process(&o.shown, m, Some(mgr.clone()), &o.server));
            }
            assert!(o.shown.is_decrypted(&row) && !o.shown.pinned_undecrypted(&pin));
            o.shown.forget_texts();
        }
    }
}

/// An old v1 message, its ciphertext in `msg` or in `content`: one envelope,
/// and no note of a readable text. Red with `plaintext_edit` as it was.
#[tokio::test]
async fn an_old_ciphertext_in_the_text_is_the_same_envelope() {
    const V1: &str = "32c9e7917b78LHjHfqLMeDn+2UK1PhD/soFe8CVwvFdLkslcfxNHby4=";
    let key = rocketchat::e2e::RoomKey::from_jwk_str(
        "32c9e7917b78",
        r#"{"alg":"A128CBC","ext":true,"k":"qb8In0Rpa9nwSusvxxDcbQ","key_ops":["encrypt","decrypt"],"kty":"oct"}"#,
    )
    .unwrap();
    let mgr = manager_holding(&key).await;
    let server = ServerUrl::parse("http://127.0.0.1:9").unwrap();
    let mut raw = msg("old1", serde_json::json!({"t": "e2e", "msg": V1}));
    raw.rid = RID.into();
    let shown = Shown::keeping_texts();
    let open = State::Decrypted { plaintext: false };
    let mut row = raw.clone();
    process(&shown, &mut row, Some(mgr), &server);
    assert_eq!((row.msg.as_str(), shown.state(&row)), ("hello", Some(open)));
    let mut moved = again(&raw);
    moved.msg.clear();
    moved.content = row.content.clone();
    for mut copy in [again(&raw), moved] {
        process(&shown, &mut copy, None, &server);
        assert_eq!(copy.msg, "hello");
        assert_eq!(shown.state(&copy), Some(open));
    }
}

fn content(text: &str, weight: u32) -> std::sync::Arc<crate::e2e::DecryptedContent> {
    std::sync::Arc::new(crate::e2e::DecryptedContent {
        message: DecryptedMessage {
            msg: Some(text.into()),
            weight,
            ..Default::default()
        },
        kid: None,
        plaintext_edit: false,
    })
}

fn enveloped(id: usize) -> Message {
    msg(
        &format!("m{id}"),
        serde_json::json!({"t": "e2e", "content":
            {"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "AAAA", "ciphertext": "AAAA"}}),
    )
}

/// Both bounds, the oldest first; one text over the bound is not kept and
/// takes nothing with it; a stub and a format nobody reads are not kept.
#[test]
fn kept_texts_are_bounded() {
    const MIB: u32 = 1024 * 1024;
    let mut kept = Kept::default();
    for i in 0..MAX_TEXTS + 3 {
        kept.keep(&enveloped(i), &content("x", 1));
    }
    assert_eq!(kept.size().0, MAX_TEXTS);
    assert_eq!(kept.size().1, MAX_TEXTS);
    assert!(kept.find(&enveloped(2)).is_none() && kept.find(&enveloped(3)).is_some());

    kept.clear();
    assert_eq!(kept.size(), (0, 0, 0));
    for i in 0..5 {
        kept.keep(&enveloped(i), &content("x", 3 * MIB));
        assert!(kept.size().2 <= MAX_BYTES);
    }
    assert_eq!(kept.size().0, 2);
    assert!(kept.find(&enveloped(2)).is_none() && kept.find(&enveloped(3)).is_some());
    kept.keep(&enveloped(9), &content("x", 8 * MIB));
    assert_eq!(kept.size().0, 2);
    assert!(kept.find(&enveloped(9)).is_none());
    // Written again it is the newest, once.
    kept.keep(&enveloped(3), &content("y", MIB));
    kept.keep(&enveloped(5), &content("z", 5 * MIB));
    assert_eq!(kept.size().0, 2);
    assert!(kept.find(&enveloped(4)).is_none() && kept.find(&enveloped(3)).is_some());

    let mut stub = enveloped(20);
    stub.content = None;
    let mut unread = enveloped(21);
    unread.content = Some(serde_json::json!({"algorithm": "m.megolm.v1.aes-sha2"}));
    for m in [stub, unread] {
        kept.keep(&m, &content("x", 1));
        assert!(kept.find(&m).is_none());
    }
    assert_eq!(kept.size().0, 2);
}
