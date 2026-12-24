//! Decrypting messages in place (§7.7): the desktop's one instance of the
//! core's [`rustket_core::e2e::shown::Shown`], with its hooks.
//!
//! Every `t: 'e2e'` message the app shows passes through [`process`] before
//! it is drawn; the decryption, the markers and the record of processed
//! messages are the core's (`rustket_core::e2e::shown`). The desktop adds
//! the file registry ([`files::mark_attachment`]) and the words of the
//! pinned placeholder. [`is_decrypted`] is the verified test.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::i18n::t;
use rocketchat::ServerUrl;
use rocketchat::models::Message;
use rustket_core::Workspace;
use rustket_core::e2e::shown::{Hooks, Shown};

use rustket_core::e2e::shown::Env;
pub use rustket_core::e2e::shown::{Quotes, State, raw_view};

use super::files;

/// The desktop's one instance (all its accounts, as before the move).
fn shown() -> &'static Shown {
    static S: OnceLock<Shown> = OnceLock::new();
    S.get_or_init(Shown::new)
}

fn pinned_text() -> String {
    t!("e2e.encrypted_message").into_owned()
}

/// The desktop's hooks: its file registry and the pinned placeholder.
fn hooks() -> Hooks<'static> {
    Hooks {
        mark_attachment: Some(&files::mark_attachment),
        pinned_text: Some(&pinned_text),
    }
}

/// The inputs of [`process`] for `ws`, with the desktop's hooks.
pub fn env<'a>(ws: &'a Workspace, server: &'a ServerUrl, quotes: &'a dyn Quotes) -> Env<'a> {
    Env::new(ws, server, quotes).with_hooks(hooks())
}

/// Room keys, the account state or the quote cache changed: messages that
/// were not decrypted (or had unresolved quotes) are processed again.
pub fn keys_changed() {
    shown().keys_changed();
}

/// A file key of message `mid` was dropped from the registry: the message
/// is processed again so its attachments are registered again.
pub fn forget_file(rid: &str, mid: &str) {
    shown().forget_file(rid, mid);
}

/// The current epoch (see [`keys_changed`]).
pub fn current_epoch() -> u64 {
    shown().epoch()
}

/// Whether `m` is shown decrypted (verified).
pub fn is_decrypted(m: &Message) -> bool {
    shown().is_decrypted(m)
}

/// Whether `m` is encrypted and not shown decrypted by this process: its
/// server text (an old format's ciphertext, or plaintext next to an
/// envelope) must not be shown as the message.
pub fn undecrypted(m: &Message) -> bool {
    shown().undecrypted(m)
}

/// Processes one message; returns whether it changed.
pub fn process(m: &mut Message, env: &Env<'_>) -> bool {
    shown().process(m, env)
}

/// Processes every message of the open timelines and the last messages of
/// `ws`. Quotes come from the open timelines and `cache`; returns whether
/// anything changed and the quoted ids found nowhere (to fetch).
pub fn process_workspace(
    ws: &mut Workspace,
    server: &ServerUrl,
    cache: &HashMap<String, Message>,
) -> (bool, Vec<String>) {
    shown().process_workspace(ws, server, cache, hooks())
}

/// Processes a list (panel results).
pub fn process_list(ws: &Workspace, server: &ServerUrl, list: &mut [Message]) {
    shown().process_list(ws, server, list, hooks());
}

/// How an `e2e` message is shown; `None` for other messages.
pub fn state(m: &Message) -> Option<State> {
    shown().state(m)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use rustket_core::e2e::E2eManager;
    use serde_json::Value;

    use super::*;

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

    /// A read-only manager (E2E off, cached key, server unreachable) holding
    /// a room key for `rid`.
    pub(crate) async fn manager_with_key(
        rid: &str,
    ) -> (E2eManager, rocketchat::e2e::RoomKey, ServerUrl) {
        let server = ServerUrl::parse("http://127.0.0.1:9").unwrap();
        manager_on(rid, server, Default::default()).await
    }

    /// My key pair of the fixtures (public JWK, private JWK, key backup).
    pub(crate) fn my_keys() -> (String, String, String) {
        let path = format!(
            "{}/../rocketchat/tests/fixtures/e2e/keychain_pwdv2web.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let kc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let s = |k: &str| kc[k].as_str().unwrap().to_owned();
        (s("public_key"), s("private_key"), s("persisted"))
    }

    /// A local HTTP server answering every request with `body` (JSON).
    pub(crate) async fn stub_server(body: String) -> ServerUrl {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap()
    }

    /// A ready manager (E2E on, keys on a stub server) holding a room key
    /// for `rid`.
    pub(crate) async fn ready_manager_with_key(
        rid: &str,
    ) -> (E2eManager, rocketchat::e2e::RoomKey, ServerUrl) {
        let (public, _, backup) = my_keys();
        let body =
            serde_json::json!({"public_key": public, "private_key": backup, "success": true});
        let server = stub_server(body.to_string()).await;
        let settings = rustket_core::e2e::E2eSettings {
            enabled: true,
            ..Default::default()
        };
        let (mgr, key, server) = manager_on(rid, server, settings).await;
        assert!(mgr.account_state().is_ready());
        (mgr, key, server)
    }

    /// A manager whose keys wait for the E2E password: this device has no key
    /// of any room.
    pub(crate) async fn locked_manager() -> E2eManager {
        let (public, _, backup) = my_keys();
        let body =
            serde_json::json!({"public_key": public, "private_key": backup, "success": true});
        let tls = crate::session::tls_for(&[]).unwrap();
        let rest = rocketchat::RestClient::new(stub_server(body.to_string()).await, &tls).unwrap();
        let mgr = E2eManager::new(
            rest,
            std::sync::Arc::new(rustket_core::secrets::MemoryStore::new()),
            &rustket_core::ServerId("s-locked".into()),
            "me",
            rustket_core::e2e::E2eSettings {
                enabled: true,
                ..Default::default()
            },
            Default::default(),
        );
        mgr.start().await.unwrap();
        assert_eq!(
            mgr.account_state(),
            rustket_core::e2e::AccountE2eState::EnterPassword { failed: false }
        );
        mgr
    }

    async fn manager_on(
        rid: &str,
        server: ServerUrl,
        settings: rustket_core::e2e::E2eSettings,
    ) -> (E2eManager, rocketchat::e2e::RoomKey, ServerUrl) {
        use rocketchat::e2e::{RoomKey, UserPublicKey};
        use rocketchat::models::{Room, RoomType, Subscription};
        use rustket_core::secrets::SecretStore;
        let (public, private, _) = my_keys();
        let sid = rustket_core::ServerId("s-shown".into());
        let store = std::sync::Arc::new(rustket_core::secrets::MemoryStore::new());
        store
            .set(&rustket_core::e2e::private_key_secret(&sid, "me"), &private)
            .unwrap();
        let tls = crate::session::tls_for(&[]).unwrap();
        let rest = rocketchat::RestClient::new(server.clone(), &tls).unwrap();
        let mgr = E2eManager::new(
            rest,
            store,
            &sid,
            "me",
            settings,
            rustket_core::e2e::E2eConfig {
                auto_distribution: false,
                ..Default::default()
            },
        );
        mgr.start().await.unwrap();
        let key = RoomKey::generate();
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
        (mgr, key, server)
    }

    struct OneQuote(Message);
    impl Quotes for OneQuote {
        fn get(&self, mid: &str) -> Option<Message> {
            (self.0.id == mid).then(|| self.0.clone())
        }
    }

    #[tokio::test]
    async fn decrypts_in_place_with_files_quotes_and_plaintext_note() {
        let (mgr, key, server) = manager_with_key("r-dec").await;
        let enc = |v: Value| key.encrypt_json(&v).unwrap().to_json();
        let mk = |id: &str, v: Value| {
            let mut m = msg(id, v);
            m.rid = "r-dec".into();
            m
        };
        let file_key = rocketchat::e2e::FileKey::generate();
        let quoted = mk(
            "q1",
            serde_json::json!({"t": "e2e", "content": enc(serde_json::json!({"msg": "the *original*"}))}),
        );
        let quotes = OneQuote(quoted);
        let ws = Workspace::new();
        let mut env = env(&ws, &server, &quotes);
        env.mgr = Some(mgr.clone());
        let payload = serde_json::json!({
            "msg": "see [ ](http://127.0.0.1:9/group/g?msg=q1) *now*",
            "attachments": [{
                "title": "a.png",
                "title_link": "/file-upload/f1/hash#rustket-e2e-0123",
                "image_url": "/file-upload/f1/hash",
                "encryption": file_key.to_attachment(),
            }],
        });
        let mut m = mk(
            "d1",
            serde_json::json!({"t": "e2e", "msg": "", "md": [{"type": "PARAGRAPH", "value": []}],
                "content": enc(payload)}),
        );
        assert!(process(&mut m, &env));
        assert_eq!(state(&m), Some(State::Decrypted { plaintext: false }));
        assert!(m.msg.starts_with("see "));
        assert!(m.md.as_ref().is_some_and(|md| !md.is_empty()));
        let atts = m.attachments.as_ref().unwrap();
        // The file URLs are marked for this message (a payload marker is replaced).
        assert!(atts[0].image_url.as_deref().is_some_and(files::is_marked));
        assert!(files::Decryptor::for_url(atts[0].image_url.as_deref().unwrap()).is_some());
        assert_ne!(
            atts[0].title_link.as_deref(),
            Some("http://127.0.0.1:9/file-upload/f1/hash#rustket-e2e-0123")
        );
        // The quote is decrypted and attached; the message is done.
        let quote = atts.iter().find(|a| a.message_link.is_some()).unwrap();
        assert_eq!(quote.text.as_deref(), Some("the *original*"));
        assert!(!process(&mut m, &env));
        keys_changed();
        assert!(
            !process(&mut m, &env),
            "done messages are not processed again"
        );
        // The same version again from the server is decrypted again.
        let mut copy = mk(
            "d1",
            serde_json::json!({"t": "e2e", "content": m.content.clone()}),
        );
        assert!(process(&mut copy, &env));
        assert!(is_decrypted(&copy));

        // Plaintext next to the content (§11.14) is flagged.
        let mut p = mk(
            "d2",
            serde_json::json!({"t": "e2e", "msg": "server plaintext",
                "content": enc(serde_json::json!({"msg": "secret"}))}),
        );
        process(&mut p, &env);
        assert_eq!(p.msg, "secret");
        assert_eq!(state(&p), Some(State::Decrypted { plaintext: true }));
    }

    /// The desktop's two hooks reach the core on each of its paths: the
    /// workspace pass and a list register an encrypted payload's files and
    /// word a pinned message that is not decrypted as before.
    #[tokio::test]
    async fn the_desktop_hooks_reach_every_pass() {
        use rocketchat::models::{Room, RoomType};
        let (mgr, key, server) = manager_with_key("r-hooks").await;
        let file_key = rocketchat::e2e::FileKey::generate();
        let payload = serde_json::json!({
            "msg": "a file",
            "attachments": [{
                "title": "a.png",
                "image_url": "/file-upload/f-hooks/hash",
                "encryption": file_key.to_attachment(),
            }],
        });
        let content = key.encrypt_json(&payload).unwrap().to_json();
        let mut upload = msg(
            "hooks-up",
            serde_json::json!({"t": "e2e", "content": content}),
        );
        upload.rid = "r-hooks".into();
        let mut pinned = msg(
            "hooks-pin",
            serde_json::json!({"t": "message_pinned_e2e", "msg": "",
                "attachments": [{"text": "not decryptable", "message_link": "x"}]}),
        );
        pinned.rid = "r-hooks-pin".into();
        let room = |rid: &str, last: Message| Room {
            id: rid.into(),
            t: RoomType::Private,
            encrypted: Some(true),
            last_message: Some(Box::new(last)),
            ..Default::default()
        };
        let mut ws = Workspace::new();
        ws.set_e2e(Some(mgr));
        ws.apply_room(
            rustket_core::Change::Inserted,
            room("r-hooks", upload.clone()),
        );
        ws.apply_room(
            rustket_core::Change::Inserted,
            room("r-hooks-pin", pinned.clone()),
        );
        process_workspace(&mut ws, &server, &HashMap::new());
        let last = |rid: &str| {
            ws.room(rid)
                .and_then(|e| e.room.as_ref())
                .and_then(|r| r.last_message.as_deref())
                .cloned()
                .unwrap()
        };
        let placeholder = t!("e2e.encrypted_message").into_owned();
        let image = |m: &Message| {
            m.attachments.as_ref().unwrap()[0]
                .image_url
                .clone()
                .unwrap()
        };
        let text = |m: &Message| m.attachments.as_ref().unwrap()[0].text.clone();
        let up = last("r-hooks");
        assert!(is_decrypted(&up));
        assert!(files::is_marked(&image(&up)), "{}", image(&up));
        assert_eq!(text(&last("r-hooks-pin")), Some(placeholder.clone()));
        // A panel list: the same hooks.
        let mut up2 = upload.clone();
        up2.id = "hooks-up2".into();
        let mut pin2 = pinned.clone();
        pin2.id = "hooks-pin2".into();
        let mut list = [up2, pin2];
        process_list(&ws, &server, &mut list);
        assert!(files::is_marked(&image(&list[0])));
        assert_eq!(text(&list[1]), Some(placeholder));
    }
}
