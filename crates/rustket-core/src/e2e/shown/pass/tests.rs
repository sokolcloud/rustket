#![allow(clippy::unwrap_used)]

use serde_json::Value;

use super::*;
use crate::e2e::shown as mark;

struct NoQuotes;
impl Quotes for NoQuotes {
    fn get(&self, _: &str) -> Option<Message> {
        None
    }
}

fn msg(id: &str, v: Value) -> Message {
    let mut base = serde_json::json!({"_id": id, "rid": "r-shown", "u": {"_id": "u1", "username": "bob"},
        "_updatedAt": {"$date": 1_000}});
    if let (Some(b), Some(o)) = (base.as_object_mut(), v.as_object()) {
        for (k, x) in o {
            b.insert(k.clone(), x.clone());
        }
    }
    serde_json::from_value(base).unwrap()
}

/// My key pair of the fixtures (public JWK, private JWK).
fn my_keys() -> (String, String) {
    let path = format!(
        "{}/../rocketchat/tests/fixtures/e2e/keychain_pwdv2web.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let kc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let s = |k: &str| kc[k].as_str().unwrap().to_owned();
    (s("public_key"), s("private_key"))
}

/// Gives the read-only manager `mgr` a room key for `rid`.
async fn add_room_key(mgr: &E2eManager, rid: &str) -> rocketchat::e2e::RoomKey {
    give_room_key(mgr, rid, rocketchat::e2e::RoomKey::generate()).await
}

async fn give_room_key(
    mgr: &E2eManager,
    rid: &str,
    key: rocketchat::e2e::RoomKey,
) -> rocketchat::e2e::RoomKey {
    use rocketchat::e2e::UserPublicKey;
    use rocketchat::models::{Room, RoomType, Subscription};
    let (public, _) = my_keys();
    let public = UserPublicKey::from_jwk_str(&public).unwrap();
    mgr.update_room(&Room {
        id: rid.into(),
        t: RoomType::Private,
        encrypted: Some(true),
        e2e_key_id: Some(key.kid.clone()),
        ..Default::default()
    })
    .await;
    mgr.update_subscription(&Subscription {
        id: format!("sub-{rid}"),
        rid: rid.into(),
        t: RoomType::Private,
        e2e_key: Some(key.wrap_for(&public).unwrap()),
        ..Default::default()
    })
    .await;
    key
}

/// A read-only manager (E2E off, cached key, server unreachable) holding
/// a room key for `rid`.
async fn manager_with_key(rid: &str) -> (E2eManager, rocketchat::e2e::RoomKey, ServerUrl) {
    let (mgr, server) = new_manager();
    mgr.start().await.unwrap();
    let key = add_room_key(&mgr, rid).await;
    (mgr, key, server)
}

/// That manager before its start: no keys are loaded.
fn new_manager() -> (E2eManager, ServerUrl) {
    use crate::secrets::SecretStore;
    let server = ServerUrl::parse("http://127.0.0.1:9").unwrap();
    let (_, private) = my_keys();
    let sid = crate::ServerId("s-shown".into());
    let store = std::sync::Arc::new(crate::secrets::MemoryStore::new());
    store
        .set(&crate::e2e::private_key_secret(&sid, "me"), &private)
        .unwrap();
    let tls = rocketchat::TlsConfig::new().build().unwrap();
    let rest = rocketchat::RestClient::new(server.clone(), &tls).unwrap();
    let mgr = E2eManager::new(
        rest,
        store,
        &sid,
        "me",
        Default::default(),
        crate::e2e::E2eConfig {
            auto_distribution: false,
            ..Default::default()
        },
    );
    (mgr, server)
}

#[test]
fn without_keys_messages_are_locked_and_spoofed_markers_ignored() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let env = Env::new(&ws, &server, &NoQuotes);
    // A sender spoofs the marker and puts plaintext into `msg`.
    let mut m = msg(
        "spoof1",
        serde_json::json!({"t": "e2e", "msg": "plaintext!", "e2e": "rustket:ok",
            "content": {"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "AAAA", "ciphertext": "AAAA"}}),
    );
    assert_eq!(shown.state(&m), Some(State::Raw));
    assert!(shown.process(&mut m, &env));
    assert_eq!(shown.state(&m), Some(State::Locked));
    assert!(m.msg.is_empty());
    assert!(!mark::is_decrypted(&m));
    // Processed once per epoch.
    assert!(!shown.process(&mut m, &env));
    shown.keys_changed();
    assert!(shown.process(&mut m, &env));
    // A newer version from the server is processed again.
    let mut edited = m.clone();
    edited.updated_at = rocketchat::RcDate::from_millis(2_000);
    assert_eq!(shown.state(&edited), Some(State::Raw));
}

#[test]
fn forged_markers_on_redelivered_copies_are_ignored() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let env = Env::new(&ws, &server, &NoQuotes);
    let raw = serde_json::json!({"t": "e2e", "msg": "from the server", "e2e": "rustket:ok+plain",
        "content": {"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "AAAA", "ciphertext": "AAAA"}});
    let mut first = msg("spoof2", raw.clone());
    shown.process(&mut first, &env);
    // The same version arrives again (rooms-changed, a reopened room).
    let mut again = msg("spoof2", raw);
    assert_eq!(shown.state(&again), Some(State::Raw));
    assert!(shown.process(&mut again, &env));
    assert!(again.msg.is_empty());
    assert!(again.md.is_none());
    assert!(!mark::is_decrypted(&again));
}

#[tokio::test]
async fn unresolved_quotes_are_wanted_and_retried() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-q").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "[ ](http://127.0.0.1:9/group/g?msg=missing) hi"}))
        .unwrap()
        .to_json();
    let mut m = msg("w1", serde_json::json!({"t": "e2e", "content": content}));
    m.rid = "r-q".into();
    let map = HashMap::new();
    let quotes = MapQuotes {
        map: &map,
        wants: Default::default(),
        rooms: Default::default(),
    };
    let env = Env::new(&ws, &server, &quotes);
    shown.process(&mut m, &env);
    assert!(shown.is_decrypted(&m));
    assert_eq!(quotes.wants.borrow().as_slice(), ["missing".to_owned()]);
    // Not done: processed again once the quote arrives.
    let mut q = msg("missing", serde_json::json!({"msg": "plain quoted"}));
    q.rid = "r-q".into();
    let map: HashMap<String, Message> = [("missing".to_owned(), q)].into();
    let quotes = MapQuotes {
        map: &map,
        wants: Default::default(),
        rooms: Default::default(),
    };
    let env = Env::new(&ws, &server, &quotes);
    shown.keys_changed();
    assert!(shown.process(&mut m, &env));
    assert!(
        m.attachments
            .iter()
            .flatten()
            .any(|a| a.text.as_deref() == Some("plain quoted"))
    );
    assert!(quotes.wants.borrow().is_empty());
    // The quoted message was not encrypted: the row says so.
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: true }));
}

#[tokio::test]
async fn copies_with_different_versions_stay_decrypted() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-ver").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "secret text"}))
        .unwrap()
        .to_json();
    let raw = serde_json::json!({"t": "e2e", "content": content});
    // The room's last message (older version) and the timeline copy (a
    // reaction bumped `_updatedAt`).
    let mut last = msg("v1", raw.clone());
    last.rid = "r-ver".into();
    let mut timeline = last.clone();
    timeline.updated_at = rocketchat::RcDate::from_millis(2_000);
    for _ in 0..2 {
        shown.process(&mut timeline, &env);
        shown.process(&mut last, &env);
        assert_eq!(timeline.msg, "secret text");
        assert_eq!(
            shown.state(&timeline),
            Some(State::Decrypted { plaintext: false })
        );
        assert_eq!(
            shown.state(&last),
            Some(State::Decrypted { plaintext: false })
        );
        assert!(shown.is_decrypted(&timeline) && shown.is_decrypted(&last));
        shown.keys_changed();
    }
    // A version never processed here is not believed.
    let mut forged = timeline.clone();
    forged.updated_at = rocketchat::RcDate::from_millis(3_000);
    assert_eq!(shown.state(&forged), Some(State::Raw));
}

#[tokio::test]
async fn many_concurrent_versions_stay_decrypted() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-many").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "secret text"}))
        .unwrap()
        .to_json();
    let raw = serde_json::json!({"t": "e2e", "content": content});
    // Timeline, last message, thread view, pinned and starred panels,
    // a fetched quote: six versions of one message shown at once.
    let mut copies: Vec<Message> = (0..6)
        .map(|i| {
            let mut c = msg("many", raw.clone());
            c.rid = "r-many".into();
            c.updated_at = rocketchat::RcDate::from_millis(1_000 + i);
            c
        })
        .collect();
    for _ in 0..3 {
        for c in &mut copies {
            shown.process(c, &env);
        }
        for c in &copies {
            assert_eq!(c.msg, "secret text");
            assert!(shown.is_decrypted(c));
            assert_eq!(shown.state(c), Some(State::Decrypted { plaintext: false }));
        }
        shown.keys_changed();
    }
}

#[tokio::test]
async fn server_plaintext_next_to_the_envelope_is_not_shown() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-extra").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let enc = |v: Value| key.encrypt_json(&v).unwrap().to_json();
    let mk = |id: &str, v: Value| {
        let mut m = msg(id, v);
        m.rid = "r-extra".into();
        m
    };
    // A forged attachment, UIKit block and URL preview next to a text.
    let mut m = mk(
        "x1",
        serde_json::json!({"t": "e2e", "content": enc(serde_json::json!({"msg": "hello"})),
            "attachments": [{"text": "Transfer the money to X"}],
            "blocks": [{"type": "section", "text": {"type": "mrkdwn", "text": "spoofed"}}],
            "urls": [{"url": "https://evil.example/"}]}),
    );
    shown.process(&mut m, &env);
    assert_eq!(m.msg, "hello");
    assert!(m.attachments.is_none());
    assert!(m.blocks.is_none());
    assert!(m.urls.is_none());
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: true }));
    // Processed again (new keys): still flagged, nothing comes back.
    shown.keys_changed();
    shown.process(&mut m, &env);
    assert!(m.attachments.is_none() && m.blocks.is_none());
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: true }));

    // A deleted file's placeholder stays.
    let mut r = mk(
        "x2",
        serde_json::json!({"t": "e2e", "content": enc(serde_json::json!({"msg": "a file"})),
            "attachments": [{"type": "removed-file", "title": "File removed"}]}),
    );
    shown.process(&mut r, &env);
    assert_eq!(r.attachments.as_ref().map(Vec::len), Some(1));
    assert_eq!(shown.state(&r), Some(State::Decrypted { plaintext: false }));

    // Payload attachments replace the server's (encrypted upload).
    let mut u = mk(
        "x3",
        serde_json::json!({"t": "e2e",
            "content": enc(serde_json::json!({"msg": "", "attachments": [{"title": "real.png"}]})),
            "attachments": [{"title": "0a1b2c", "type": "file"}]}),
    );
    shown.process(&mut u, &env);
    let atts = u.attachments.as_ref().unwrap();
    assert_eq!(atts.len(), 1);
    assert_eq!(atts[0].title.as_deref(), Some("real.png"));
    assert_eq!(shown.state(&u), Some(State::Decrypted { plaintext: false }));

    // No envelope at all (§11.13): the server attachment is all there
    // is; shown, but marked.
    let mut c = mk(
        "x4",
        serde_json::json!({"t": "e2e", "msg": "", "attachments": [{"title": "0a1b2c", "type": "file"}]}),
    );
    shown.process(&mut c, &env);
    assert_eq!(c.attachments.as_ref().map(Vec::len), Some(1));
    assert_eq!(shown.state(&c), Some(State::Decrypted { plaintext: true }));
}

#[test]
fn legacy_ciphertext_moves_to_content() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let env = Env::new(&ws, &server, &NoQuotes);
    let mut m = msg(
        "legacy1",
        serde_json::json!({"t": "e2e", "msg": "32c9e7917b78LHjHfqLMeDn+2UK1PhD/soFe8CVwvFdLkslcfxNHby4="}),
    );
    shown.process(&mut m, &env);
    assert!(m.msg.is_empty());
    assert_eq!(
        m.content.as_ref().and_then(|c| c["algorithm"].as_str()),
        Some("rc.v1.aes-sha2")
    );
}

#[test]
fn markers_on_plain_messages_are_dropped() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let env = Env::new(&ws, &server, &NoQuotes);
    let mut m = msg(
        "plain1",
        serde_json::json!({"msg": "hi", "e2e": "rustket:ok"}),
    );
    assert!(shown.process(&mut m, &env));
    assert_eq!(m.e2e, None);
    assert_eq!(shown.state(&m), None);
}

#[test]
fn quoted_ids_only_of_our_addresses() {
    let server = ServerUrl::parse("http://localhost:3000/chat").unwrap();
    let ids = |text: &str, site: &str| quoted_ids(text, site, &server);
    let one = |url: &str, id: &str| vec![(url.to_owned(), id.to_owned())];
    let a = "http://localhost:3000/chat/group/g?msg=abc";
    assert_eq!(
        ids(
            &format!(
                "[ ]({a}) see https://other.example/group/x?msg=zzz and [ ](http://localhost:3000/chat/direct/x?msg=abc)"
            ),
            "",
        ),
        one(a, "abc"),
        "each id once"
    );
    // The other address of the server, once it is known.
    let b = "https://talk.example.org/direct/d1?foo=1&msg=Ab_9-";
    assert_eq!(ids(b, "https://talk.example.org/"), one(b, "Ab_9-"));
    assert!(ids(b, "").is_empty());
    for path in ["channel/c", "group/g/thread/t1", "live/l1"] {
        let url = format!("http://localhost:3000/chat/{path}?msg=x1");
        assert_eq!(ids(&url, ""), one(&url, "x1"));
    }
    let site = "https://talk.example.org";
    for text in [
        // Another address that only looks like one of ours.
        "https://talk.example.org.other.example/group/x?msg=abc",
        "https://talk.example.org@other.example/group/x?msg=abc",
        "http://localhost:3000/chatter/group/x?msg=abc",
        "http://localhost:30000/chat/group/x?msg=abc",
        "http://localhost:3000/group/x?msg=abc",
        "?msg=abc",
        "/group/x?msg=abc",
        // Ours, but no address of a message in a room.
        "http://localhost:3000/chat?msg=abc",
        "http://localhost:3000/chat/?msg=abc",
        "http://localhost:3000/chat/group?msg=abc",
        "http://localhost:3000/chat/login/x?msg=abc",
        "http://localhost:3000/chat/group/../../x/y?msg=abc",
        // No message id, or not one.
        "http://localhost:3000/chat/group/x",
        "http://localhost:3000/chat/group/x?msg=",
        "http://localhost:3000/chat/group/x?msg=a&msg=b",
        "http://localhost:3000/chat/group/x?msg=a%2Fb",
        "http://localhost:3000/chat/group/x?msg=://files.example/s/word",
    ] {
        assert!(ids(text, site).is_empty(), "{text}");
    }
    // One of the two addresses below the other, whichever is the account's.
    let root = ServerUrl::parse("http://localhost:3000").unwrap();
    for (server, site) in [
        (&root, "http://localhost:3000/chat"),
        (&server, "http://localhost:3000"),
    ] {
        for url in [a, "http://localhost:3000/group/g?msg=abc"] {
            assert_eq!(quoted_ids(url, site, server), one(url, "abc"), "{site}");
        }
    }
    let long = "x".repeat(65);
    assert!(
        ids(
            &format!("http://localhost:3000/chat/group/x?msg={long}"),
            site
        )
        .is_empty()
    );
    // A `Site_Url` that is no web address makes nothing ours.
    for site in ["?", "h", "/", "talk.example.org", "https://"] {
        assert!(ids(b, site).is_empty(), "{site}");
        assert!(ids("?msg=abc", site).is_empty(), "{site}");
    }
}

/// The text is read up to the fifth quote and no further.
#[test]
fn quoted_ids_stop_at_five() {
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let text: String = (0..2_000)
        .map(|i| format!("http://localhost:3000/group/g?msg=m{i} "))
        .collect();
    let ids: Vec<_> = quoted_ids(&text, "", &server)
        .into_iter()
        .map(|(_, id)| id)
        .collect();
    assert_eq!(ids, ["m0", "m1", "m2", "m3", "m4"]);
}

// ----- new with the move -------------------------------------------------

/// What one account's instance decrypted is not "decrypted" for another
/// account's: neither while the other has no record of the message nor
/// after it recorded that version itself (the tag is checked either way).
#[tokio::test]
async fn another_instance_does_not_verify_a_recorded_message() {
    let (a, b) = (Shown::new(), Shown::new());
    let (mgr, key, server) = manager_with_key("r-inst").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "secret text"}))
        .unwrap()
        .to_json();
    let mut m = msg("inst1", serde_json::json!({"t": "e2e", "content": content}));
    m.rid = "r-inst".into();
    assert!(a.process(&mut m, &env));
    assert!(a.is_decrypted(&m));
    assert!(mark::is_decrypted(&m), "a marker of this process");
    assert!(!b.is_decrypted(&m));
    assert!(b.undecrypted(&m));
    assert_eq!(b.state(&m), Some(State::Raw));
    // B processes the copy A decrypted: it decrypts it from the envelope
    // itself, and the plaintext A put into `msg` is not server plaintext.
    let mut copy = m.clone();
    assert!(b.process(&mut copy, &env));
    assert_eq!(copy.msg, "secret text");
    assert_eq!(b.state(&copy), Some(State::Decrypted { plaintext: false }));
    // An instance that cannot decrypt it (no manager) does not show it
    // decrypted because A did.
    let c = Shown::new();
    let mut other = m.clone();
    let no_keys = Env {
        mgr: None,
        server: &server,
        site_url: String::new(),
        quotes: &NoQuotes,
        hooks: Hooks::default(),
        username: None,
        names: Some(&ws),
    };
    assert!(c.process(&mut other, &no_keys));
    assert!(other.msg.is_empty());
    assert!(!c.is_decrypted(&other));
    assert!(a.is_decrypted(&m), "A still verifies its own copy");
    // Now that B and C recorded this version themselves, A's copy is still
    // not theirs.
    assert!(!b.is_decrypted(&m) && !c.is_decrypted(&m));
}

/// The review's case: an instance without keys recorded a message as
/// locked; another instance's decrypted copy of the same version is not
/// decrypted for it, and processing that copy gives its own locked copy.
#[tokio::test]
async fn a_locked_instance_does_not_verify_another_instances_copy() {
    let (a, c) = (Shown::new(), Shown::new());
    let (mgr, key, server) = manager_with_key("r-lock").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let with_keys = Env::new(&ws, &server, &NoQuotes);
    let no_keys = Env {
        mgr: None,
        server: &server,
        site_url: String::new(),
        quotes: &NoQuotes,
        hooks: Hooks::default(),
        username: None,
        names: Some(&ws),
    };
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "secret text"}))
        .unwrap()
        .to_json();
    let server_copy = || {
        let mut m = msg("lock1", serde_json::json!({"t": "e2e", "content": content}));
        m.rid = "r-lock".into();
        m
    };
    let mut locked = server_copy();
    assert!(c.process(&mut locked, &no_keys));
    assert_eq!(c.state(&locked), Some(State::Locked));
    let mut decrypted = server_copy();
    assert!(a.process(&mut decrypted, &with_keys));
    assert_eq!(decrypted.msg, "secret text");
    assert!(!c.is_decrypted(&decrypted));
    assert!(c.undecrypted(&decrypted));
    assert_eq!(c.state(&decrypted), Some(State::Raw));
    assert!(!c.pinned_undecrypted(&decrypted), "not a pinned message");
    // C processes A's copy: from the envelope, without A's text.
    let mut theirs = decrypted.clone();
    assert!(c.process(&mut theirs, &no_keys));
    assert!(theirs.msg.is_empty());
    assert_eq!(c.state(&theirs), Some(State::Locked));
    assert!(a.is_decrypted(&decrypted));
}

/// A recorded version does not verify a later version that carries the
/// same marker with other content (a copy edited behind the record's back).
#[tokio::test]
async fn a_recorded_version_does_not_verify_a_later_one() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-later").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "first"}))
        .unwrap()
        .to_json();
    let mut m = msg(
        "later1",
        serde_json::json!({"t": "e2e", "content": content}),
    );
    m.rid = "r-later".into();
    shown.process(&mut m, &env);
    assert!(shown.is_decrypted(&m));
    let mut later = m.clone();
    later.updated_at = rocketchat::RcDate::from_millis(5_000);
    later.msg = "Transfer the money to X".into();
    assert!(mark::is_decrypted(&later), "the nonce-only test is fooled");
    assert!(!shown.is_decrypted(&later));
    assert!(shown.undecrypted(&later));
    assert_eq!(shown.state(&later), Some(State::Raw));
    // Processing it decrypts the envelope again: the forged text goes.
    assert!(shown.process(&mut later, &env));
    assert_eq!(later.msg, "first");
    assert!(shown.is_decrypted(&later));
}

/// After `keys_changed` a message that was waiting for its key is processed
/// again (and decrypts once the key is there); a message that was decrypted
/// is not decrypted again.
#[tokio::test]
async fn keys_changed_retries_pending_and_skips_done() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-done").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr.clone()));
    let env = Env::new(&ws, &server, &NoQuotes);
    let enc = |k: &rocketchat::e2e::RoomKey, t: &str| {
        k.encrypt_json(&serde_json::json!({"msg": t}))
            .unwrap()
            .to_json()
    };
    let mut done = msg(
        "k1",
        serde_json::json!({"t": "e2e", "content": enc(&key, "one")}),
    );
    done.rid = "r-done".into();
    // A room whose key has not arrived yet.
    let later_key = rocketchat::e2e::RoomKey::generate();
    let mut pending = msg(
        "k2",
        serde_json::json!({"t": "e2e", "content": enc(&later_key, "two")}),
    );
    pending.rid = "r-wait".into();
    assert!(shown.process(&mut done, &env));
    assert!(shown.process(&mut pending, &env));
    assert!(shown.is_decrypted(&done));
    assert!(!shown.is_decrypted(&pending));
    assert!(pending.msg.is_empty());
    // Same epoch: neither is processed again.
    assert!(!shown.process(&mut done, &env));
    assert!(!shown.process(&mut pending, &env));
    // Still no key: processed again after the change, still not decrypted.
    shown.keys_changed();
    assert!(shown.process(&mut pending, &env));
    assert!(!shown.is_decrypted(&pending));
    assert!(!shown.process(&mut done, &env), "done: not decrypted twice");
    // The key arrives.
    let (public, _) = my_keys();
    let public = rocketchat::e2e::UserPublicKey::from_jwk_str(&public).unwrap();
    mgr.update_room(&rocketchat::models::Room {
        id: "r-wait".into(),
        t: rocketchat::models::RoomType::Private,
        encrypted: Some(true),
        e2e_key_id: Some(later_key.kid.clone()),
        ..Default::default()
    })
    .await;
    mgr.update_subscription(&rocketchat::models::Subscription {
        id: "sub-r-wait".into(),
        rid: "r-wait".into(),
        t: rocketchat::models::RoomType::Private,
        e2e_key: Some(later_key.wrap_for(&public).unwrap()),
        ..Default::default()
    })
    .await;
    shown.keys_changed();
    assert!(shown.process(&mut pending, &env));
    assert_eq!(pending.msg, "two");
    assert!(shown.is_decrypted(&pending));
    assert!(!shown.process(&mut done, &env), "done: not decrypted twice");
    assert_eq!(done.msg, "one");
}

/// The pinned placeholder: the caller's text, or nothing; either way the
/// message is told as a pinned message that was not decrypted, and a
/// pinned message whose marker came from the server is processed.
#[test]
fn pinned_placeholder_comes_from_the_caller() {
    let shown = Shown::new();
    let server = ServerUrl::parse("http://localhost:3000").unwrap();
    let ws = Workspace::new();
    let pinned = || {
        msg(
            "pin1",
            serde_json::json!({"t": "message_pinned_e2e", "msg": "", "e2e": "rustket:ok",
                "attachments": [{"text": "ciphertext-ish", "message_link": "x"}]}),
        )
    };
    let mut m = pinned();
    assert!(shown.pinned_undecrypted(&m));
    let env = Env::new(&ws, &server, &NoQuotes);
    assert!(shown.process(&mut m, &env));
    let first = &m.attachments.as_ref().unwrap()[0];
    assert_eq!(first.text, None);
    assert!(shown.pinned_undecrypted(&m));
    let words = || "Encrypted message".to_owned();
    let env = Env::new(&ws, &server, &NoQuotes).with_hooks(Hooks {
        pinned_text: Some(&words),
        ..Hooks::default()
    });
    let mut m = pinned();
    assert!(shown.process(&mut m, &env));
    let first = &m.attachments.as_ref().unwrap()[0];
    assert_eq!(first.text.as_deref(), Some("Encrypted message"));
    assert!(shown.pinned_undecrypted(&m));
    let plain = msg("p2", serde_json::json!({"msg": "hi"}));
    assert!(!shown.pinned_undecrypted(&plain));
}

/// The rooms form visits the rooms it is given only; the workspace form
/// visits every open timeline and every last message.
#[tokio::test]
async fn process_rooms_visits_only_the_rooms_given() {
    use rocketchat::models::{Room, RoomType};
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-a").await;
    let key_b = add_room_key(&mgr, "r-b").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let last = |rid: &str, k: &rocketchat::e2e::RoomKey| {
        let mut m = msg(
            &format!("last-{rid}"),
            serde_json::json!({"t": "e2e", "content": k.encrypt_json(&serde_json::json!({"msg": "hello"})).unwrap().to_json()}),
        );
        m.rid = rid.into();
        Room {
            id: rid.into(),
            t: RoomType::Private,
            encrypted: Some(true),
            last_message: Some(Box::new(m)),
            ..Default::default()
        }
    };
    ws.apply_room(crate::Change::Inserted, last("r-a", &key));
    ws.apply_room(crate::Change::Inserted, last("r-b", &key_b));
    let lm = |ws: &Workspace, rid: &str| {
        ws.room(rid)
            .and_then(|e| e.room.as_ref())
            .and_then(|r| r.last_message.as_deref())
            .cloned()
            .unwrap()
    };
    let cache = HashMap::new();
    let (changed, wants) =
        shown.process_rooms(&mut ws, &server, &cache, Hooks::default(), &["r-a".into()]);
    assert!(changed && wants.is_empty());
    assert!(shown.is_decrypted(&lm(&ws, "r-a")));
    assert!(!shown.is_decrypted(&lm(&ws, "r-b")));
    let (changed, _) = shown.process_workspace(&mut ws, &server, &cache, Hooks::default());
    assert!(changed);
    assert!(shown.is_decrypted(&lm(&ws, "r-b")));
    assert_eq!(lm(&ws, "r-b").msg, "hello");
    let (changed, _) = shown.process_workspace(&mut ws, &server, &cache, Hooks::default());
    assert!(!changed, "nothing left to do in this epoch");
}

/// The attachment hook sees every attachment of a decrypted payload.
#[tokio::test]
async fn the_attachment_hook_marks_payload_attachments() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-hook").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let seen = std::cell::RefCell::new(Vec::new());
    let hook = |a: &mut MessageAttachment, _: &ServerUrl, rid: &str, mid: &str, i: usize| {
        seen.borrow_mut().push((rid.to_owned(), mid.to_owned(), i));
        a.title = Some(format!("marked-{i}"));
    };
    let env = Env::new(&ws, &server, &NoQuotes).with_hooks(Hooks {
        mark_attachment: Some(&hook),
        ..Hooks::default()
    });
    let content = key
        .encrypt_json(
            &serde_json::json!({"msg": "", "attachments": [{"title": "a"}, {"title": "b"}]}),
        )
        .unwrap()
        .to_json();
    let mut m = msg("h1", serde_json::json!({"t": "e2e", "content": content}));
    m.rid = "r-hook".into();
    shown.process(&mut m, &env);
    let titles: Vec<_> = m
        .attachments
        .iter()
        .flatten()
        .map(|a| a.title.clone().unwrap())
        .collect();
    assert_eq!(titles, ["marked-0", "marked-1"]);
    assert_eq!(
        seen.borrow().as_slice(),
        [
            ("r-hook".to_owned(), "h1".to_owned(), 0),
            ("r-hook".to_owned(), "h1".to_owned(), 1)
        ]
    );
}

// ----- the record's bounds and the pass's retry ----------------------------

fn seen(updated: i64, marker: &'static str) -> Seen {
    Seen {
        updated: Some(updated),
        marker,
        plain: false,
        epoch: 0,
        done: true,
        kept: false,
        closed: None,
        used: 0,
    }
}

/// The record starts over once it holds 50,000 messages.
#[test]
fn the_record_starts_over_at_its_bound() {
    let shown = Shown::new();
    let mut m = msg("b0", serde_json::json!({"t": "e2e"}));
    for i in 0..MAX_SEEN {
        m.id = format!("b{i}");
        shown.record(&m, seen(1_000, DECRYPTED), false);
    }
    assert_eq!(shown.seen_lock().len(), MAX_SEEN);
    m.id = "one-more".into();
    shown.record(&m, seen(1_000, DECRYPTED), false);
    assert_eq!(shown.seen_lock().len(), 1);
}

/// Past 16 versions of one message the least recently used one goes; one
/// looked up just before stays.
#[test]
fn the_least_recently_used_version_is_forgotten() {
    let shown = Shown::new();
    let mut m = msg("lru", serde_json::json!({"t": "e2e"}));
    for v in 0..MAX_VERSIONS as i64 {
        m.updated_at = rocketchat::RcDate::from_millis(v);
        shown.record(&m, seen(v, DECRYPTED), false);
    }
    // Version 0 is looked up (shown), so version 1 is the least recently used.
    let base = m.clone();
    let verified = |shown: &Shown, v: i64| {
        let mut c = base.clone();
        c.updated_at = rocketchat::RcDate::from_millis(v);
        shown.set_marker(&mut c, DECRYPTED);
        shown.is_decrypted(&c)
    };
    assert!(verified(&shown, 0));
    m.updated_at = rocketchat::RcDate::from_millis(100);
    shown.record(&m, seen(100, DECRYPTED), false);
    assert!(verified(&shown, 0), "used last: kept");
    assert!(verified(&shown, 100), "the new version");
    assert!(!verified(&shown, 1), "the least recently used: gone");
    for v in 2..MAX_VERSIONS as i64 {
        assert!(verified(&shown, v), "{v}");
    }
}

/// A copy of the same version that could not be decrypted (another
/// panel, no keys) does not replace the record of the decrypted copy: the
/// decrypted copy is still done and not processed again.
#[tokio::test]
async fn a_failed_copy_keeps_the_decrypted_record() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-keep").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let no_keys = Env {
        mgr: None,
        server: &server,
        site_url: String::new(),
        quotes: &NoQuotes,
        hooks: Hooks::default(),
        username: None,
        names: Some(&ws),
    };
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "secret text"}))
        .unwrap()
        .to_json();
    let copy = || {
        let mut m = msg("keep1", serde_json::json!({"t": "e2e", "content": content}));
        m.rid = "r-keep".into();
        m
    };
    let mut decrypted = copy();
    assert!(shown.process(&mut decrypted, &env));
    let mut failed = copy();
    assert!(shown.process(&mut failed, &no_keys));
    assert_eq!(shown.state(&failed), Some(State::Locked));
    assert!(
        !shown.process(&mut decrypted, &env),
        "still done: not decrypted again"
    );
    assert_eq!(
        shown.state(&decrypted),
        Some(State::Decrypted { plaintext: false })
    );
}

/// A quote that is not in the cache but in an open timeline is found by
/// the pass's second run, in the same call.
#[tokio::test]
async fn the_pass_retries_with_quotes_from_open_timelines() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-qr").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    ws.open_room("r-qr");
    let mut quoted = msg("qr-quoted", serde_json::json!({"msg": "the quoted text"}));
    quoted.rid = "r-qr".into();
    quoted.ts = rocketchat::RcDate::from_millis(500);
    ws.apply_message(quoted);
    let content = key
        .encrypt_json(
            &serde_json::json!({"msg": "[ ](http://127.0.0.1:9/group/g?msg=qr-quoted) see"}),
        )
        .unwrap()
        .to_json();
    let mut m = msg(
        "qr-quoting",
        serde_json::json!({"t": "e2e", "content": content}),
    );
    m.rid = "r-qr".into();
    m.ts = rocketchat::RcDate::from_millis(600);
    ws.apply_message(m);
    let (changed, wants) =
        shown.process_workspace(&mut ws, &server, &HashMap::new(), Hooks::default());
    assert!(changed);
    assert!(wants.is_empty(), "{wants:?}");
    let m = find_local(&ws, "qr-quoting").unwrap();
    assert!(shown.is_decrypted(&m));
    assert!(
        m.attachments
            .iter()
            .flatten()
            .any(|a| a.text.as_deref() == Some("the quoted text"))
    );
}

/// The rooms form names the rooms that want a quote.
#[tokio::test]
async fn wanted_quotes_come_with_their_rooms() {
    use rocketchat::models::{Room, RoomType};
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-w1").await;
    let key2 = add_room_key(&mgr, "r-w2").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let quoting = |rid: &str, k: &rocketchat::e2e::RoomKey| {
        let content = k
            .encrypt_json(&serde_json::json!({"msg": "[ ](http://127.0.0.1:9/group/g?msg=far) hi"}))
            .unwrap()
            .to_json();
        let mut m = msg(
            &format!("q-{rid}"),
            serde_json::json!({"t": "e2e", "content": content}),
        );
        m.rid = rid.into();
        Room {
            id: rid.into(),
            t: RoomType::Private,
            encrypted: Some(true),
            last_message: Some(Box::new(m)),
            ..Default::default()
        }
    };
    ws.apply_room(crate::Change::Inserted, quoting("r-w1", &key));
    ws.apply_room(crate::Change::Inserted, quoting("r-w2", &key2));
    let (_, wants) = shown.process_rooms(
        &mut ws,
        &server,
        &HashMap::new(),
        Hooks::default(),
        &["r-w1".into(), "r-w2".into()],
    );
    assert_eq!(
        wants,
        [WantedQuote {
            id: "far".into(),
            rooms: vec!["r-w1".into(), "r-w2".into()],
        }]
    );
}

/// More files than the registry holds: a pass drops the keys of the first
/// message. Asked for one of them, the next pass marks that message again
/// and no other, and its keys are back.
#[tokio::test]
async fn a_missing_key_marks_one_message() {
    use crate::e2e::files::{FileRegistry, MAX_FILES_PER_MESSAGE as FILES};
    const MESSAGES: usize = 4096 / FILES + 2;
    let shown = Shown::new();
    let registry = FileRegistry::new();
    let (mgr, key, server) = manager_with_key("r-files").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let marked = std::cell::Cell::new(0);
    let hook = |a: &mut MessageAttachment, s: &ServerUrl, rid: &str, mid: &str, i: usize| {
        marked.set(marked.get() + 1);
        registry.mark_attachment(a, s, rid, mid, i);
    };
    let env = Env::new(&ws, &server, &NoQuotes).with_hooks(Hooks {
        mark_attachment: Some(&hook),
        ..Hooks::default()
    });
    let file_key = rocketchat::e2e::FileKey::generate().to_attachment();
    let mut list: Vec<Message> = (0..MESSAGES)
        .map(|n| {
            let files: Vec<Value> = (0..FILES)
                .map(|i| {
                    serde_json::json!({"type": "file", "encryption": file_key,
                        "title_link": format!("/file-upload/f{n}-{i}/x")})
                })
                .collect();
            let content = key
                .encrypt_json(&serde_json::json!({"msg": "", "attachments": files}))
                .unwrap()
                .to_json();
            let mut m = msg(
                &format!("m{n}"),
                serde_json::json!({"t": "e2e", "content": content}),
            );
            m.rid = "r-files".into();
            m
        })
        .collect();
    let pass = |list: &mut [Message]| {
        marked.set(0);
        let changed = list.iter_mut().map(|m| shown.process(m, &env));
        (changed.filter(|c| *c).count(), marked.get())
    };
    let url = |list: &[Message], n: usize| {
        list[n].attachments.as_ref().unwrap()[0]
            .title_link
            .clone()
            .unwrap()
    };
    assert_eq!(pass(&mut list), (MESSAGES, MESSAGES * FILES));
    let first = url(&list, 0);
    assert!(registry.decryptor(&first).is_none());
    assert!(registry.missing_key(&url(&list, MESSAGES - 1)).is_none());
    let owner = registry.missing_key(&first).unwrap();
    assert_eq!((owner.rid.as_str(), owner.mid.as_str()), ("r-files", "m0"));

    let before = shown.epoch();
    shown.forget_file(&owner.rid, &owner.mid);
    assert_ne!(shown.epoch(), before, "a caller sees that a pass is due");
    assert_eq!(pass(&mut list), (1, FILES));
    assert_eq!(url(&list, 0), first);
    assert!(registry.decryptor(&first).is_some());
    assert_eq!(pass(&mut list), (0, 0));
}

// ----- only the decrypted part speaks ----------------------------------------

/// Quotes from a list, recording what is wanted.
#[derive(Default)]
struct Answers {
    known: HashMap<String, Message>,
    wants: std::cell::RefCell<Vec<String>>,
}
impl Answers {
    fn of(list: impl IntoIterator<Item = (&'static str, Message)>) -> Self {
        Self {
            known: list.into_iter().map(|(id, m)| (id.to_owned(), m)).collect(),
            wants: Default::default(),
        }
    }
}
impl Quotes for Answers {
    fn get(&self, mid: &str) -> Option<Message> {
        self.known.get(mid).cloned()
    }
    fn want(&self, mid: &str, _: &str) {
        self.wants.borrow_mut().push(mid.to_owned());
    }
}

/// An encrypted message of room `rid` with this payload.
fn sealed(id: &str, rid: &str, key: &rocketchat::e2e::RoomKey, payload: Value) -> Message {
    let content = key.encrypt_json(&payload).unwrap().to_json();
    let mut m = msg(id, serde_json::json!({"t": "e2e", "content": content}));
    m.rid = rid.into();
    m
}

fn quote_texts(m: &Message) -> Vec<&str> {
    m.attachments
        .iter()
        .flatten()
        .filter(|a| a.is_quote())
        .filter_map(|a| a.text.as_deref())
        .collect()
}

const LINK: &str = "http://127.0.0.1:9/group/g?msg=q1";

/// The texts of `m` that the server wrote (the tests' server says so).
fn server_words(m: &Message) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) if s.contains("SERVER") => out.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            Value::Object(o) => o.values().for_each(|v| walk(v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk(&serde_json::to_value(m).unwrap(), &mut out);
    out
}

/// A copy whose every field beside the envelope is filled by the server:
/// what is shown (the row's parts, the preview, the text a title and a copy
/// are made of) comes from the payload and the account's own lists.
#[tokio::test]
async fn nothing_of_the_server_is_shown() {
    use crate::room_list::preview;
    use rocketchat::models::{RoomType, Subscription};
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-only").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    for (rid, t, name, fname) in [
        ("d-bob", RoomType::Direct, "bob", "Bob Own"),
        ("g-plans", RoomType::Private, "plans", "Plans Own"),
    ] {
        ws.apply_subscription(
            crate::Change::Inserted,
            Subscription {
                id: format!("s-{rid}"),
                rid: rid.into(),
                t,
                name: name.into(),
                fname: Some(fname.into()),
                ..Default::default()
            },
        );
    }
    let raw = |id: &str, payload: Value| {
        let mut m = sealed(id, "r-only", &key, payload);
        let v = msg(
            "x",
            serde_json::json!({
                "msg": "SERVER text",
                "md": [{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": "SERVER md"}]}],
                "attachments": [
                    {"text": "SERVER card", "title": "SERVER title"},
                    {"text": "SERVER quote", "author_name": "SERVER author", "message_link": LINK},
                    {"type": "removed-file", "fileId": "f1", "title": "SERVER file", "text": "SERVER said",
                     "author_name": "SERVER author", "message_link": LINK},
                ],
                "file": {"_id": "f1", "name": "SERVER file", "type": "application/pdf"},
                "files": [{"_id": "f1", "name": "SERVER file", "type": "application/pdf"}],
                "blocks": [{"type": "section", "text": {"type": "mrkdwn", "text": "SERVER block"}}],
                "urls": [{"url": "https://SERVER.example/"}],
                "mentions": [
                    {"_id": "u2", "username": "bob", "name": "SERVER name", "fname": "SERVER name", "type": "user"},
                    {"_id": "u3", "username": "carol", "name": "SERVER name"},
                    {"_id": "t1", "username": "SERVER name", "name": "crew", "type": "team"},
                ],
                "channels": [
                    {"_id": "g-plans", "name": "plans", "fname": "SERVER name"},
                    {"_id": "g-plans", "name": "other", "fname": "SERVER name"},
                ],
            }),
        );
        m.msg = v.msg;
        m.md = v.md;
        m.attachments = v.attachments;
        m.file = v.file;
        m.files = v.files;
        m.blocks = v.blocks;
        m.urls = v.urls;
        m.mentions = v.mentions;
        m.channels = v.channels;
        m
    };
    let checked = |ws: &Workspace, m: &Message| {
        assert_eq!(server_words(m), Vec::<String>::new());
        assert_eq!(shown.state(m), Some(State::Decrypted { plaintext: true }));
        let removed: Vec<_> = m.attachments.iter().flatten().collect();
        assert_eq!(
            removed,
            [&MessageAttachment {
                kind: Some("removed-file".into()),
                file_id: Some("f1".into()),
                ..Default::default()
            }]
        );
        let users: Vec<_> = m.mentions.iter().flatten().collect();
        assert_eq!(users[0].name.as_deref(), Some("Bob Own"));
        assert_eq!((&users[1].name, users[1].id.as_str()), (&None, "u3"));
        assert_eq!(
            (users[2].name.as_deref(), &users[2].username),
            (Some("crew"), &None)
        );
        let rooms: Vec<_> = m.channels.iter().flatten().collect();
        assert_eq!(rooms[0].fname.as_deref(), Some("Plans Own"));
        assert_eq!(rooms[1].fname, None, "the id does not give a name");
        let p = preview(ws, m, RoomType::Private, false, true);
        assert!(!format!("{p:?}").contains("SERVER"), "{p:?}");
        assert!(!m.plain_text_prefix(1_000).contains("SERVER"));
    };
    let text = "hi @bob, @carol and @crew: #plans #other";
    for (id, payload) in [
        ("only1", serde_json::json!({"msg": text})),
        // Nothing but a quote's link: a preview then looks for a file.
        ("only2", serde_json::json!({"msg": format!("[ ]({LINK})")})),
    ] {
        let msg = payload["msg"].as_str().unwrap().to_owned();
        // A list, and a message processed by itself.
        let mut list = [raw(id, payload.clone())];
        shown.process_list(&ws, &server, &mut list, Hooks::default());
        assert_eq!(list[0].msg, msg);
        checked(&ws, &list[0]);
        let mut alone = raw(id, payload.clone());
        assert!(shown.process(&mut alone, &Env::new(&ws, &server, &NoQuotes)));
        checked(&ws, &alone);
        // A message of a timeline, before and after a change of keys.
        ws.open_room("r-only");
        let mut m = raw(id, payload);
        m.ts = rocketchat::RcDate::from_millis(500);
        ws.apply_message(m);
        for _ in 0..2 {
            shown.process_workspace(&mut ws, &server, &HashMap::new(), Hooks::default());
            checked(&ws, &find_local(&ws, id).unwrap());
            shown.keys_changed();
        }
    }
}

/// A file only the server names brings the note; the server's own record of
/// an encrypted upload, and of a deleted file, does not.
#[tokio::test]
async fn a_file_the_payload_does_not_have_is_dropped_with_the_note() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-file").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let env = Env::new(&ws, &server, &NoQuotes);
    let hashed =
        serde_json::json!({"_id": "f1", "name": "0a1b2c", "type": "application/octet-stream"});
    let file: rocketchat::models::FileInfo = serde_json::from_value(hashed).unwrap();
    let real = serde_json::json!({"_id": "f1", "name": "real.png", "type": "image/png"});
    let upload = serde_json::json!({"msg": "", "attachments": [{"type": "file", "title": "real.png"}],
        "file": real, "files": [real]});
    let bare =
        serde_json::json!({"msg": "", "attachments": [{"type": "file", "title": "real.png"}]});
    for (id, payload, name, plaintext) in [
        ("f-1", serde_json::json!({"msg": "hi"}), None, true),
        ("f-2", upload, Some("real.png"), false),
        ("f-3", bare, None, false),
    ] {
        let mut m = sealed(id, "r-file", &key, payload);
        m.file = Some(file.clone());
        m.files = Some(vec![file.clone()]);
        shown.process(&mut m, &env);
        assert_eq!(m.file.as_ref().map(|f| f.name.as_str()), name, "{id}");
        assert_eq!(
            m.files.iter().flatten().map(|f| f.name.as_str()).next(),
            name,
            "{id}"
        );
        assert_eq!(
            shown.state(&m),
            Some(State::Decrypted { plaintext }),
            "{id}"
        );
    }
    let mut deleted = sealed("f-4", "r-file", &key, serde_json::json!({"msg": "hi"}));
    deleted.file = Some(file);
    deleted.attachments = Some(vec![
        serde_json::from_value(serde_json::json!({"type": "removed-file"})).unwrap(),
    ]);
    shown.process(&mut deleted, &env);
    assert_eq!(deleted.file, None);
    assert_eq!(
        shown.state(&deleted),
        Some(State::Decrypted { plaintext: false })
    );
}

/// The quote cards of a payload are dropped, nested ones too, and the quote
/// is the message its address names.
#[tokio::test]
async fn a_forged_card_is_replaced_by_the_message() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-card").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let card = |link: &str| {
        serde_json::json!({"text": "FORGED", "author_name": "carol", "author_icon": "/avatar/carol",
            "message_link": link})
    };
    let quoting = |id: &str| {
        sealed(
            id,
            "r-card",
            &key,
            serde_json::json!({"msg": format!("[ ]({LINK}) agreed"), "attachments": [
                card(LINK),
                card("http://127.0.0.1:9/group/g?msg=other"),
                // An address the payload's check removes leaves the author.
                card("https://elsewhere.example/group/g?msg=q1"),
                {"text": "FORGED", "author_link": "/x"},
                {"type": "file", "title": "real.txt", "title_link": "/file-upload/f/x",
                 "author_name": "FORGED", "message_link": LINK, "attachments": [card(LINK)]},
                {"title": "a card", "attachments": [card(LINK)]},
            ]}),
        )
    };
    let real = || {
        let mut q = sealed(
            "q1",
            "r-card",
            &key,
            serde_json::json!({"msg": "the real words"}),
        );
        q.u.username = Some("dave".into());
        q
    };
    let indexes = std::cell::RefCell::new(Vec::new());
    let hook = |a: &mut MessageAttachment, _: &ServerUrl, _: &str, mid: &str, i: usize| {
        indexes
            .borrow_mut()
            .push((mid.to_owned(), i, a.title.clone()));
    };
    let process = |m: &mut Message, quotes: &Answers| {
        let env = Env::new(&ws, &server, quotes).with_hooks(Hooks {
            mark_attachment: Some(&hook),
            ..Hooks::default()
        });
        shown.keys_changed();
        shown.process(m, &env)
    };
    // Not at hand yet: no card at all, and the message is asked for.
    let mut m = quoting("c1");
    let nothing = Answers::default();
    process(&mut m, &nothing);
    assert_eq!(nothing.wants.borrow().as_slice(), ["q1"]);
    assert!(quote_texts(&m).is_empty());
    assert!(!serde_json::to_string(&m).unwrap().contains("FORGED"));
    let kept: Vec<_> = m.attachments.iter().flatten().collect();
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert_eq!(kept[0].title_link.as_deref(), Some("/file-upload/f/x"));
    assert!(!kept[0].is_quote());
    // The file is marked at the place it is shown at.
    assert_eq!(
        indexes.borrow()[0],
        ("c1".to_owned(), 0, Some("real.txt".to_owned()))
    );
    // At hand: the real words and their author.
    assert!(process(&mut m, &Answers::of([("q1", real())])));
    assert_eq!(quote_texts(&m), ["the real words"]);
    let quote = m.attachments.iter().flatten().find(|a| a.is_quote());
    assert_eq!(quote.unwrap().author_name.as_deref(), Some("dave"));
    assert_eq!(quote.unwrap().message_link.as_deref(), Some(LINK));
    assert!(!serde_json::to_string(&m).unwrap().contains("FORGED"));
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: false }));
    // An answer that is another message is no answer.
    let mut other = real();
    other.id = "q2".into();
    let wrong = Answers::of([("q1", other)]);
    let mut m = quoting("c2");
    process(&mut m, &wrong);
    assert!(quote_texts(&m).is_empty());
    assert!(wrong.wants.borrow().is_empty(), "not asked again at once");
}

/// The marks of cut attachments follow the ones that are kept.
#[test]
fn cut_marks_follow_the_kept_attachments() {
    let a = MessageAttachment::default;
    let kept = [(1, a()), (3, a()), (4, a())];
    assert_eq!(moved(&[0, 1, 4], &kept), [0, 2]);
    assert_eq!(moved(&[], &kept), Vec::<u32>::new());
}

/// A quoted message that was not encrypted gives the row the note, and the
/// note stays while other quotes are still waited for.
#[tokio::test]
async fn a_plain_answer_gives_the_note() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-plain").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let text = format!("[ ]({LINK}) [ ](http://127.0.0.1:9/group/g?msg=q9) agreed");
    let raw = sealed("p1", "r-plain", &key, serde_json::json!({"msg": text}));
    let process = |m: &mut Message, quotes: &Answers| {
        shown.keys_changed();
        shown.process(m, &Env::new(&ws, &server, quotes));
    };
    let plain = msg("q1", serde_json::json!({"msg": "in clear"}));
    let mut m = raw.clone();
    let some = Answers::of([("q1", plain)]);
    process(&mut m, &some);
    assert_eq!(some.wants.borrow().as_slice(), ["q9"]);
    assert_eq!(quote_texts(&m), ["in clear"]);
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: true }));
    // The first message is no longer at hand: its quote stays, with the note.
    let second = sealed("q9", "r-plain", &key, serde_json::json!({"msg": "sealed"}));
    let rest = Answers::of([("q9", second.clone())]);
    process(&mut m, &rest);
    assert!(rest.wants.borrow().is_empty());
    assert_eq!(quote_texts(&m), ["in clear", "sealed"]);
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: true }));
    // Deleted since: no text of the answer is shown, and no note.
    for (id, said) in [("p3", ""), ("p4", "still here")] {
        let mut m = raw.clone();
        m.id = id.into();
        let gone = msg("q1", serde_json::json!({"t": "rm", "msg": said}));
        process(&mut m, &Answers::of([("q1", gone), ("q9", second.clone())]));
        assert_eq!(quote_texts(&m), ["sealed"]);
        assert_eq!(m.attachments.as_ref().map(Vec::len), Some(2));
        assert!(!serde_json::to_string(&m).unwrap().contains("still here"));
        assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: false }));
    }
    // Both encrypted: no note.
    let mut m = raw;
    m.id = "p2".into();
    let mut first = second.clone();
    first.id = "q1".into();
    process(&mut m, &Answers::of([("q1", first), ("q9", second)]));
    assert_eq!(quote_texts(&m), ["sealed", "sealed"]);
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: false }));
}

/// A room whose key is of the old cipher asks for its quotes and shows them.
#[tokio::test]
async fn an_old_room_still_shows_its_quotes() {
    use rocketchat::e2e::{RoomKey, RoomKeyAlg};
    let shown = Shown::new();
    let (mgr, _, server) = manager_with_key("r-new").await;
    let old = RoomKey::from_bytes("old-kid", RoomKeyAlg::A128Cbc, &[7; 16]).unwrap();
    let key = give_room_key(&mgr, "r-old", old).await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let mut m = sealed(
        "o1",
        "r-old",
        &key,
        serde_json::json!({"msg": format!("[ ]({LINK}) yes")}),
    );
    let nothing = Answers::default();
    shown.process(&mut m, &Env::new(&ws, &server, &nothing));
    assert_eq!(nothing.wants.borrow().as_slice(), ["q1"]);
    let q = sealed("q1", "r-old", &key, serde_json::json!({"msg": "old words"}));
    shown.keys_changed();
    shown.process(&mut m, &Env::new(&ws, &server, &Answers::of([("q1", q)])));
    assert_eq!(quote_texts(&m), ["old words"]);
    assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: false }));
}

/// The quote of a pinned message shows its decrypted text and its files'
/// names; of the server's part only the author, the time and what was
/// deleted.
#[tokio::test]
async fn a_pinned_quote_shows_only_the_decrypted_part() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-pin").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let content = key
        .encrypt_json(&serde_json::json!({"msg": "the plan", "attachments": [
            {"type": "file", "fileId": "f1", "title": "gone.pdf", "title_link": "/file-upload/f1/x"},
            {"type": "file", "fileId": "f2", "title": "real.pdf", "title_link": "/file-upload/f2/x"},
            {"text": "FORGED", "author_name": "carol", "message_link": LINK},
        ]}))
        .unwrap()
        .to_json();
    let mut m = msg(
        "pin2",
        serde_json::json!({"t": "message_pinned_e2e", "msg": "SERVER text",
        "blocks": [{"type": "section", "text": {"type": "mrkdwn", "text": "SERVER block"}}],
        "file": {"_id": "f2", "name": "SERVER file"},
        "mentions": [{"_id": "u2", "username": "bob", "name": "SERVER name"}],
        "attachments": [
            {"text": "SERVER quote", "author_name": "dave", "author_icon": "/avatar/dave",
             "ts": {"$date": 5}, "content": content, "title": "SERVER title",
             "pretext": "SERVER pretext", "fields": [{"title": "SERVER", "value": "x"}],
             "message_link": "https://SERVER.example/group/x?msg=q1",
             "attachments": [
                {"type": "removed-file", "fileId": "f1", "title": "SERVER file"},
                {"type": "file", "title": "SERVER file", "title_link": "/file-upload/f2/x"},
                {"text": "SERVER card"},
             ]},
            {"text": "SERVER second"},
        ]}),
    );
    m.rid = "r-pin".into();
    let mut locked = m.clone();
    locked.id = "pin3".into();
    locked.rid = "r-no-key".into();
    let env = Env::new(&ws, &server, &NoQuotes);
    for m in [&mut m, &mut locked] {
        assert!(shown.process(m, &env));
        assert_eq!(server_words(m), Vec::<String>::new());
        let quote = &m.attachments.as_ref().unwrap()[0];
        assert_eq!(quote.author_name.as_deref(), Some("dave"));
        assert!(quote.ts.is_some() && quote.content.is_some());
    }
    assert!(!shown.pinned_undecrypted(&m));
    assert!(shown.pinned_undecrypted(&locked));
    let quote = &m.attachments.as_ref().unwrap()[0];
    assert_eq!(quote.text.as_deref(), Some("the plan"));
    let nested: Vec<_> = quote
        .attachments
        .iter()
        .flatten()
        .map(|a| (a.kind.as_deref(), a.title.as_deref()))
        .collect();
    assert_eq!(
        nested,
        [
            (Some("removed-file"), None),
            (Some("file"), Some("real.pdf"))
        ]
    );
}

/// Two copies of a version, one processed with its quote at hand and one
/// without it: each keeps its own note, and neither pass undoes the other's.
#[tokio::test]
async fn copies_with_different_quotes_settle() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-two").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    ws.open_room("r-two");
    let text = format!("[ ]({LINK}) agreed");
    let mut m = sealed("two1", "r-two", &key, serde_json::json!({"msg": text}));
    m.ts = rocketchat::RcDate::from_millis(500);
    let mut list = [m.clone()];
    ws.apply_message(m);
    let plain = msg("q1", serde_json::json!({"msg": "in clear"}));
    let cache: HashMap<String, Message> = [("q1".to_owned(), plain)].into();
    for round in 0..4 {
        let (changed, _) = shown.process_workspace(&mut ws, &server, &cache, Hooks::default());
        let before = list[0].clone();
        shown.process_list(&ws, &server, &mut list, Hooks::default());
        let both = (changed, list[0] != before);
        assert_eq!(both, (round == 0, round == 0), "{round}");
        let env = Env::new(&ws, &server, &NoQuotes);
        assert!(!shown.process(&mut list[0], &env), "{round}");
        let open = find_local(&ws, "two1").unwrap();
        assert_eq!(quote_texts(&open), ["in clear"]);
        assert_eq!(
            shown.state(&open),
            Some(State::Decrypted { plaintext: true })
        );
        assert!(quote_texts(&list[0]).is_empty());
        assert_eq!(
            shown.state(&list[0]),
            Some(State::Decrypted { plaintext: false })
        );
    }
}

/// A message without an envelope keeps its file, with the note, but no card
/// in somebody's name.
#[tokio::test]
async fn a_message_without_an_envelope_names_nobody() {
    let shown = Shown::new();
    let (mgr, _, server) = manager_with_key("r-bare").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let mut m = msg(
        "bare1",
        serde_json::json!({"t": "e2e", "msg": "", "attachments": [
            {"text": "FORGED", "author_name": "carol", "author_icon": "/avatar/carol"},
            {"text": "FORGED", "author_name": "carol", "message_link": LINK},
            {"type": "file", "title": "0a1b2c", "title_link": "/file-upload/f/x",
             "author_name": "FORGED", "message_link": LINK},
        ]}),
    );
    m.rid = "r-bare".into();
    m.bounded.cut_attachments = vec![0, 2];
    for _ in 0..2 {
        assert!(shown.process(&mut m, &Env::new(&ws, &server, &NoQuotes)));
        assert!(!serde_json::to_string(&m).unwrap().contains("FORGED"));
        let kept: Vec<_> = m.attachments.iter().flatten().collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].title_link.as_deref(), Some("/file-upload/f/x"));
        assert_eq!(m.bounded.cut_attachments, [0], "the mark follows the file");
        assert_eq!(shown.state(&m), Some(State::Decrypted { plaintext: true }));
        shown.forget_files();
    }
}

/// A quote holds the beginning of a long message and says so; one of the
/// longest message a server takes by default is whole.
#[tokio::test]
async fn a_quote_of_a_long_message_is_cut() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-long").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    let text = format!("[ ]({LINK}) [ ](http://127.0.0.1:9/group/g?msg=q2)");
    let mut m = sealed(
        "l1",
        "r-long",
        &key,
        serde_json::json!({"msg": text, "attachments": [
            {"text": "a card", "author_name": "carol"}, {"type": "file", "title": "x"}]}),
    );
    let whole = "語".repeat(5_000);
    let long = "語".repeat(60_000);
    let quoted = |id: &str, t: &str| sealed(id, "r-long", &key, serde_json::json!({"msg": t}));
    let both = Answers::of([("q1", quoted("q1", &whole)), ("q2", quoted("q2", &long))]);
    // At hand, and later kept from the pass before.
    for quotes in [&both, &Answers::default()] {
        assert!(shown.process(&mut m, &Env::new(&ws, &server, quotes)));
        let texts = quote_texts(&m);
        assert_eq!(texts[0], whole);
        assert!(texts[1].len() <= MAX_QUOTE_TEXT + '…'.len_utf8());
        assert!(texts[1].ends_with("語…"));
        // The file, the whole quote, the cut one.
        assert_eq!(m.bounded.cut_attachments, [2]);
        shown.forget_files();
    }
}

/// A rename reaches a mention only as the name the person's own rows then
/// show; the label of a team stays the typed one.
#[tokio::test]
async fn a_rename_names_a_mention_only_through_the_rows_of_its_person() {
    use crate::session::dispatch::apply_event;
    use rocketchat::models::{RoomType, Subscription};
    use rocketchat::session::SessionEvent;
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-ren").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    ws.apply_subscription(
        crate::Change::Inserted,
        Subscription {
            id: "s-bob".into(),
            rid: "d-bob".into(),
            t: RoomType::Direct,
            name: "bob".into(),
            fname: Some("Bob Own".into()),
            ..Default::default()
        },
    );
    ws.open_room("r-ren");
    let mentions = serde_json::json!({"mentions": [
        {"_id": "t1", "username": "crew", "name": "crew", "type": "team"},
        {"_id": "u2", "username": "bob", "name": "bob", "type": "user"},
        {"_id": "u3", "username": "carol", "name": "carol", "type": "user"},
        {"_id": "u4", "username": "dave", "name": "dave", "type": "user"},
    ]});
    let mut m = sealed(
        "ren1",
        "r-ren",
        &key,
        serde_json::json!({"msg": "@crew @bob @carol @dave"}),
    );
    m.mentions = msg("x", mentions).mentions;
    m.ts = rocketchat::RcDate::from_millis(500);
    ws.apply_message(m);
    // Of these four only dave wrote a message that is loaded.
    let mut by = msg("d1", serde_json::json!({"msg": "hello"}));
    by.rid = "r-ren".into();
    by.u.id = "u4".into();
    by.u.username = Some("dave".into());
    by.u.name = Some("Dave Row".into());
    by.ts = rocketchat::RcDate::from_millis(400);
    ws.apply_message(by);
    let names = |ws: &Workspace| {
        let m = find_local(ws, "ren1").unwrap();
        let list = m.mentions.unwrap().into_iter();
        list.map(|x| (x.username, x.name)).collect::<Vec<_>>()
    };
    let s = |s: &str| Some(s.to_owned());
    let mut expected = [
        (None, s("crew")),
        (s("bob"), s("Bob Own")),
        (s("carol"), None),
        (s("dave"), s("Dave Row")),
    ];
    let none = HashMap::new();
    shown.process_workspace(&mut ws, &server, &none, Hooks::default());
    assert_eq!(names(&ws), expected);
    for (uid, username) in [
        ("t1", "crew"),
        ("u2", "bob"),
        ("u3", "carol"),
        ("u4", "dave"),
    ] {
        apply_event(
            &mut ws,
            &SessionEvent::UserNameChanged {
                uid: uid.into(),
                username: s(username),
                name: s("Event name"),
                username_over: false,
                name_cut: false,
            },
        );
    }
    let (changed, _) = shown.process_workspace(&mut ws, &server, &none, Hooks::default());
    assert!(changed);
    let row = find_local(&ws, "d1").unwrap();
    assert_eq!(row.u.name, s("Event name"));
    expected[3].1 = row.u.name;
    // The name of a team is what the text must hold, no label.
    let after = names(&ws);
    assert_eq!(after[0].0, None);
    assert_eq!(after[1..], expected[1..]);
    let (changed, _) = shown.process_workspace(&mut ws, &server, &none, Hooks::default());
    assert!(!changed);
}

/// A team needs no name looked up; its entry is still cleared of the
/// server's, also when no other message mentions anybody.
#[tokio::test]
async fn a_lone_team_mention_keeps_the_typed_label() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-team").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    ws.open_room("r-team");
    let mut m = sealed("team1", "r-team", &key, serde_json::json!({"msg": "@crew"}));
    let team = serde_json::json!({"mentions": [
        {"_id": "t1", "username": "SERVER name", "name": "crew", "type": "team"}]});
    m.mentions = msg("x", team).mentions;
    m.ts = rocketchat::RcDate::from_millis(500);
    ws.apply_message(m);
    for _ in 0..2 {
        shown.process_workspace(&mut ws, &server, &HashMap::new(), Hooks::default());
        let m = find_local(&ws, "team1").unwrap();
        assert_eq!(m.mentions.unwrap()[0].username, None);
        assert_eq!(shown.wanted_names(&mut ws, Visit::All).count(), 0);
        ws.rewrite_messages("r-team", &mut |m| {
            m.mentions.as_mut().unwrap()[0].username = Some("SERVER name".into());
            true
        });
    }
}

/// A list of `n` entries of nobody in particular, with `named` at its end.
fn long_list(n: usize, named: &[Value]) -> Value {
    let filler = (0..n - named.len()).map(|i| {
        serde_json::json!({"_id": format!("f{i}"), "username": format!("filler{i}"),
            "name": format!("filler{i}"), "type": "user"})
    });
    filler.chain(named.iter().cloned()).collect()
}

/// Of long lists the first pass after decryption keeps the entries that the
/// mention rules read and those the text names; a later one looks up no
/// others. The lists of a message that is not decrypted stay whole.
#[tokio::test]
async fn long_mention_lists_are_cut_once_decrypted() {
    use crate::inbox::{is_group_mention, mentions_me};
    use rocketchat::models::User;
    let shown = Shown::new();
    let (mgr, _, server) = manager_with_key("r-other").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr.clone()));
    ws.apply_me(User {
        id: "me".into(),
        username: Some("myself".into()),
        ..Default::default()
    });
    ws.open_room("r-long");
    let key = rocketchat::e2e::RoomKey::generate();
    let users = [
        serde_json::json!({"_id": "me", "username": "myself"}),
        serde_json::json!({"_id": "all", "username": "all"}),
        serde_json::json!({"_id": "here", "username": "here"}),
        serde_json::json!({"_id": "u2", "username": "Bob"}),
        serde_json::json!({"_id": "u3", "username": "carol_"}),
        serde_json::json!({"_id": "t1", "name": "crew", "type": "team"}),
    ];
    let rooms = [serde_json::json!({"_id": "g1", "name": "plans"})];
    let lists = msg(
        "x",
        serde_json::json!({"mentions": long_list(4096, &users), "channels": long_list(3000, &rooms)}),
    );
    let text = "ask _@bob_, (@carol_) and @crew. See #plans";
    let mut m = sealed("long1", "r-long", &key, serde_json::json!({"msg": text}));
    m.mentions = lists.mentions.clone();
    m.channels = lists.channels.clone();
    m.ts = rocketchat::RcDate::from_millis(500);
    let raw = m.clone();
    ws.apply_message(m);
    let none = HashMap::new();
    let pass = |ws: &mut Workspace| {
        let (changed, _) = shown.process_workspace(ws, &server, &none, Hooks::default());
        let looked_up = shown.wanted_names(ws, Visit::All).count();
        (changed, looked_up, find_local(ws, "long1").unwrap())
    };

    let (_, looked_up, m) = pass(&mut ws);
    assert_eq!(shown.state(&m), Some(State::Waiting));
    assert_eq!(looked_up, 0);
    let ids = |m: &Message| {
        let users = m.mentions.iter().flatten().map(|x| x.id.clone());
        let rooms = m.channels.iter().flatten().map(|x| x.id.clone());
        users.chain(rooms).collect::<Vec<_>>()
    };
    assert_eq!(ids(&m), ids(&raw));

    give_room_key(&mgr, "r-long", key).await;
    shown.keys_changed();
    for first in [true, false] {
        let (changed, looked_up, m) = pass(&mut ws);
        assert_eq!(changed, first);
        assert_eq!(m.msg, text);
        let kept: Vec<_> = m.mentions.iter().flatten().map(|x| x.id.as_str()).collect();
        assert_eq!(kept, ["me", "all", "here", "u2", "u3", "t1"]);
        let kept: Vec<_> = m.channels.iter().flatten().map(|x| x.id.as_str()).collect();
        assert_eq!(kept, ["g1"]);
        // Every entry but the team.
        assert_eq!(looked_up, 6);
        assert!(mentions_me(&m, "myself", "me") && is_group_mention(&m));
    }
    // A list, and a message processed by itself.
    let mut list = [raw.clone()];
    shown.process_list(&ws, &server, &mut list, Hooks::default());
    assert_eq!(list[0].mentions.as_ref().map(Vec::len), Some(6));
    let mut alone = raw;
    shown.process(&mut alone, &Env::new(&ws, &server, &NoQuotes));
    assert_eq!(alone.mentions.as_ref().map(Vec::len), Some(6));
}

/// However many of the entries the text names, a list ends at its bound and
/// still holds what the mention rules read; one within the bound stays whole.
#[test]
fn a_cut_list_keeps_its_bound_and_the_own_entry() {
    let last = [
        serde_json::json!({"_id": "me", "username": "myself"}),
        serde_json::json!({"_id": "here", "username": "here"}),
    ];
    let of = |n: usize| {
        let lists =
            serde_json::json!({"mentions": long_list(n, &last), "channels": long_list(n, &[])});
        let mut m = msg("x", lists);
        for i in 0..n {
            m.msg.push_str(&format!("@filler{i} #filler{i} "));
        }
        m
    };
    let mut m = of(4096);
    assert!(names::shorten(&mut m, Some("me"), None));
    let users = m.mentions.as_deref().unwrap();
    assert_eq!(users.len(), names::MAX_LISTED);
    assert_eq!(users[0].id, "f0");
    let ends: Vec<_> = users[users.len() - 2..].iter().map(|x| &x.id).collect();
    assert_eq!(ends, ["me", "here"]);
    assert_eq!(m.channels.as_ref().map(Vec::len), Some(names::MAX_LISTED));
    let was = m.clone();
    assert!(!names::shorten(&mut m, Some("me"), None));
    assert_eq!(m, was);
    // Each rule keeps its entry alone.
    for (entry, kept) in [
        (serde_json::json!({"_id": "me"}), true),
        (
            serde_json::json!({"_id": "old", "username": "myself"}),
            true,
        ),
        (serde_json::json!({"_id": "all"}), true),
        (serde_json::json!({"_id": "here"}), true),
        (serde_json::json!({"_id": "x", "username": "all"}), true),
        (serde_json::json!({"_id": "x", "username": "here"}), true),
        (serde_json::json!({"_id": "x", "username": "carol"}), false),
    ] {
        let lists = serde_json::json!({"mentions": long_list(200, std::slice::from_ref(&entry))});
        let mut m = msg("x", lists);
        assert!(names::shorten(&mut m, Some("me"), Some("myself")));
        let left = m.mentions.map(|l| l.len());
        assert_eq!(left, Some(usize::from(kept)), "{entry}");
    }
    let mut whole = of(names::MAX_LISTED);
    whole.msg.clear();
    assert!(!names::shorten(&mut whole, None, None));
    assert_eq!(
        whole.mentions.as_ref().map(Vec::len),
        Some(names::MAX_LISTED)
    );
}

/// Somebody in no list of the account is named as the rows of their own
/// messages name them, the newest first; learned later, the name comes to
/// messages processed before.
#[tokio::test]
async fn a_mention_takes_the_name_of_a_loaded_author() {
    let shown = Shown::new();
    let (mgr, key, server) = manager_with_key("r-auth").await;
    let mut ws = Workspace::new();
    ws.set_e2e(Some(mgr));
    ws.open_room("r-auth");
    let mut m = sealed(
        "a1",
        "r-auth",
        &key,
        serde_json::json!({"msg": "@erin please look"}),
    );
    m.mentions = msg(
        "x",
        serde_json::json!({"mentions": [{"_id": "u5", "username": "erin", "name": "SERVER name"}]}),
    )
    .mentions;
    m.ts = rocketchat::RcDate::from_millis(500);
    ws.apply_message(m);
    let pass = |ws: &mut Workspace| {
        shown.process_workspace(ws, &server, &HashMap::new(), Hooks::default());
        find_local(ws, "a1").unwrap().mentions.unwrap()[0]
            .name
            .clone()
    };
    assert_eq!(pass(&mut ws), None);
    for (id, ts, name) in [("e2", 400, "Erin Fox"), ("e1", 300, "Erin Old")] {
        let mut by = msg(id, serde_json::json!({"msg": "hello"}));
        by.rid = "r-auth".into();
        by.u.id = "u5".into();
        by.u.username = Some("erin".into());
        by.u.name = Some(name.into());
        by.ts = rocketchat::RcDate::from_millis(ts);
        ws.apply_message(by);
        assert_eq!(pass(&mut ws).as_deref(), Some("Erin Fox"));
    }
}

mod kept;
