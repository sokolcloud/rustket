//! What an account's and an encrypted room's E2E state shows (§10): pure
//! decisions over the account state and the settings. The words, icons and
//! modals belong to the caller.

use crate::Workspace;

use super::outgoing;
use super::{AccountE2eState, RoomE2eState};

/// What the account banner says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Banner {
    /// The key backup waits for the passphrase.
    EnterPassword,
    /// A generated passphrase waits to be saved.
    SavePassword,
    /// The keys could not be loaded.
    Error,
    /// `E2E_Enable` was turned off while keys are loaded (§11.12).
    DisabledByAdmin,
}

/// The account banner: `enabled` is `E2E_Enable`, `None` while the
/// server's settings are not loaded (then `enabled` is a guess and nothing
/// is shown); `hidden`: the person put the passphrase request off ("Later"),
/// which hides only that banner.
pub fn banner(enabled: Option<bool>, state: &AccountE2eState, hidden: bool) -> Option<Banner> {
    let enabled = enabled?;
    match state {
        AccountE2eState::EnterPassword { .. } if enabled && !hidden => Some(Banner::EnterPassword),
        AccountE2eState::SavePassword if enabled => Some(Banner::SavePassword),
        AccountE2eState::Error(_) if enabled => Some(Banner::Error),
        state if !enabled && state.has_keys() => Some(Banner::DisabledByAdmin),
        _ => None,
    }
}

/// What replaces an encrypted room's body (§10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyState {
    SavePassword,
    EnterPassword,
    /// The room key has not arrived.
    WaitingKeys,
}

/// What replaces the body of room `rid` instead of its messages: only for
/// an encrypted room the user is a member of, on a server with E2E on that
/// does not allow unencrypted messages, with the account locked, waiting
/// for its passphrase to be saved, or ready without the room key. A room
/// without a usable key waits for a member also while the passphrase is to be
/// saved: saving it brings no key.
pub fn body_state(ws: &Workspace, rid: &str) -> Option<BodyState> {
    let s = outgoing::settings(ws);
    let encrypted = ws.room(rid).is_some_and(|e| e.is_encrypted());
    if !s.enabled || s.allow_unencrypted || !encrypted || ws.subscription(rid).is_none() {
        return None;
    }
    let mgr = ws.e2e()?;
    match mgr.account_state() {
        AccountE2eState::SavePassword => Some(match mgr.room_state(rid) {
            RoomE2eState::WaitingKeys | RoomE2eState::Error(_) => BodyState::WaitingKeys,
            _ => BodyState::SavePassword,
        }),
        AccountE2eState::EnterPassword { .. } => Some(BodyState::EnterPassword),
        AccountE2eState::Ready if mgr.room_state(rid) == RoomE2eState::WaitingKeys => {
            Some(BodyState::WaitingKeys)
        }
        _ => None,
    }
}

/// Whether a generated passphrase is still waiting to be saved, before a
/// sign-out deletes the E2E secrets. Its `Debug` names the variant only
/// (`Waiting` holds the passphrase).
#[derive(PartialEq, Eq)]
pub enum PendingPassphrase<T, E> {
    /// One waits (`T`, the passphrase): warn first and show it.
    Waiting(T),
    /// None waits.
    None,
    /// The stored entry could not be read (`E`): it counts as waiting, so
    /// the sign-out keeps it (there is nothing to show).
    Unreadable(E),
    /// The manager holds none; the stored entry decides (read it, then ask
    /// again with its result).
    ReadStore,
}

impl<T, E> std::fmt::Debug for PendingPassphrase<T, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Waiting(_) => "Waiting",
            Self::None => "None",
            Self::Unreadable(_) => "Unreadable",
            Self::ReadStore => "ReadStore",
        })
    }
}

/// Whether a generated passphrase is still waiting to be saved: the one
/// the manager holds (`in_memory`, [`super::E2eManager::pending_passphrase`])
/// decides first; without one the stored entry does (`stored`: the result of
/// reading it, [`super::E2eSecrets::pending_passphrase`], `None` while not
/// read), a read error counting as waiting.
pub fn pending_passphrase<T, E>(
    in_memory: Option<T>,
    stored: Option<Result<Option<T>, E>>,
) -> PendingPassphrase<T, E> {
    if let Some(p) = in_memory {
        return PendingPassphrase::Waiting(p);
    }
    match stored {
        None => PendingPassphrase::ReadStore,
        Some(Ok(Some(p))) => PendingPassphrase::Waiting(p),
        Some(Ok(None)) => PendingPassphrase::None,
        Some(Err(e)) => PendingPassphrase::Unreadable(e),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn banner_decisions() {
        use AccountE2eState as S;
        let locked = S::EnterPassword { failed: false };
        // Settings not loaded: nothing, whatever the state.
        assert_eq!(banner(None, &locked, false), None);
        assert_eq!(banner(None, &S::Error("x".into()), false), None);
        assert_eq!(
            banner(Some(true), &locked, false),
            Some(Banner::EnterPassword)
        );
        assert_eq!(banner(Some(true), &locked, true), None, "Later hides it");
        assert_eq!(
            banner(Some(true), &S::SavePassword, true),
            Some(Banner::SavePassword)
        );
        assert_eq!(
            banner(Some(true), &S::Error("x".into()), false),
            Some(Banner::Error)
        );
        assert_eq!(banner(Some(true), &S::Ready, false), None);
        assert_eq!(banner(Some(true), &S::LoadingKeys, false), None);
        for keys in [S::Ready, S::SavePassword, S::DisabledReadOnly] {
            assert_eq!(
                banner(Some(false), &keys, false),
                Some(Banner::DisabledByAdmin)
            );
        }
        for none in [locked, S::Error("x".into()), S::Disabled, S::LoadingKeys] {
            assert_eq!(banner(Some(false), &none, false), None);
        }
    }

    /// A local HTTP server answering every request with `body` (JSON).
    async fn stub_server(body: String) -> rocketchat::ServerUrl {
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
        rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap()
    }

    #[tokio::test]
    async fn body_state_decisions() {
        use crate::Change;
        use rocketchat::models::{Room, RoomType, Setting, Subscription};
        let path = format!(
            "{}/../rocketchat/tests/fixtures/e2e/keychain_pwdv2web.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let kc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let body = serde_json::json!({"public_key": kc["public_key"], "private_key": kc["persisted"],
            "success": true});
        let server = stub_server(body.to_string()).await;
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let rest = rocketchat::RestClient::new(server.clone(), &tls).unwrap();
        // No cached key and a key backup on the server: the passphrase is asked.
        let mgr = super::super::E2eManager::new(
            rest,
            std::sync::Arc::new(crate::secrets::MemoryStore::new()),
            &crate::ServerId("s-status".into()),
            "me",
            super::super::E2eSettings {
                enabled: true,
                ..Default::default()
            },
            super::super::E2eConfig {
                auto_distribution: false,
                ..Default::default()
            },
        );
        mgr.start().await.unwrap();
        assert_eq!(
            mgr.account_state(),
            AccountE2eState::EnterPassword { failed: false }
        );
        let setting = |id: &str, on: bool| Setting {
            id: id.into(),
            value: serde_json::json!(on),
            ..Default::default()
        };
        let ws = |encrypted: bool, member: bool, allow_unencrypted: bool| {
            let mut w = Workspace::new();
            w.apply_setting(Change::Updated, setting("E2E_Enable", true));
            w.apply_setting(
                Change::Updated,
                setting("E2E_Allow_Unencrypted_Messages", allow_unencrypted),
            );
            w.apply_room(
                Change::Inserted,
                Room {
                    id: "r".into(),
                    t: RoomType::Private,
                    encrypted: Some(encrypted),
                    ..Default::default()
                },
            );
            if member {
                w.apply_subscription(
                    Change::Inserted,
                    Subscription {
                        rid: "r".into(),
                        t: RoomType::Private,
                        ..Default::default()
                    },
                );
            }
            w.set_e2e(Some(mgr.clone()));
            w
        };
        assert_eq!(
            body_state(&ws(true, true, false), "r"),
            Some(BodyState::EnterPassword)
        );
        assert_eq!(body_state(&ws(false, true, false), "r"), None);
        assert_eq!(body_state(&ws(true, false, false), "r"), None);
        assert_eq!(body_state(&ws(true, true, true), "r"), None);
        let mut off = ws(true, true, false);
        off.apply_setting(Change::Updated, setting("E2E_Enable", false));
        assert_eq!(body_state(&off, "r"), None);
        let mut none = ws(true, true, false);
        none.set_e2e(None);
        assert_eq!(body_state(&none, "r"), None);

        // A ready account (cached key matching the server's) in a room whose
        // key has not arrived: waiting for keys.
        use crate::secrets::SecretStore;
        let store = std::sync::Arc::new(crate::secrets::MemoryStore::new());
        let sid = crate::ServerId("s-status".into());
        store
            .set(
                &super::super::private_key_secret(&sid, "me"),
                kc["private_key"].as_str().unwrap(),
            )
            .unwrap();
        let ready = super::super::E2eManager::new(
            rocketchat::RestClient::new(server, &tls).unwrap(),
            store,
            &sid,
            "me",
            super::super::E2eSettings {
                enabled: true,
                ..Default::default()
            },
            super::super::E2eConfig {
                auto_distribution: false,
                ..Default::default()
            },
        );
        ready.start().await.unwrap();
        assert_eq!(ready.account_state(), AccountE2eState::Ready);
        ready
            .update_room(&Room {
                id: "r".into(),
                t: RoomType::Private,
                encrypted: Some(true),
                e2e_key_id: Some("kid-elsewhere".into()),
                ..Default::default()
            })
            .await;
        ready
            .update_subscription(&Subscription {
                id: "sub-r".into(),
                rid: "r".into(),
                t: RoomType::Private,
                ..Default::default()
            })
            .await;
        assert_eq!(ready.room_state("r"), RoomE2eState::WaitingKeys);
        let mut waiting = ws(true, true, false);
        waiting.set_e2e(Some(ready.clone()));
        assert_eq!(body_state(&waiting, "r"), Some(BodyState::WaitingKeys));

        // The passphrase waits to be saved: that brings no key to a room
        // that has none, or whose key failed.
        ready.set_account_state(AccountE2eState::SavePassword);
        for (state, shown) in [
            (RoomE2eState::WaitingKeys, BodyState::WaitingKeys),
            (RoomE2eState::Error("x".into()), BodyState::WaitingKeys),
            (RoomE2eState::Establishing, BodyState::SavePassword),
            (RoomE2eState::Ready, BodyState::SavePassword),
        ] {
            let mut rooms = crate::e2e::write(&ready.inner.summaries);
            rooms.get_mut("r").unwrap().state = state.clone();
            drop(rooms);
            assert_eq!(body_state(&waiting, "r"), Some(shown), "{state:?}");
        }
    }

    #[test]
    fn pending_passphrase_decisions() {
        type P = PendingPassphrase<&'static str, &'static str>;
        let d = |m, s| -> P { pending_passphrase(m, s) };
        assert_eq!(d(Some("mem"), None), P::Waiting("mem"));
        assert_eq!(d(Some("mem"), Some(Err("e"))), P::Waiting("mem"));
        assert_eq!(d(None, None), P::ReadStore);
        assert_eq!(d(None, Some(Ok(Some("stored")))), P::Waiting("stored"));
        assert_eq!(d(None, Some(Ok(None))), P::None);
        assert_eq!(d(None, Some(Err("e"))), P::Unreadable("e"));
    }

    /// The passphrase never reaches a `Debug` output.
    #[test]
    fn pending_passphrase_debug_names_the_variant_only() {
        let secret = rocketchat::e2e::Zeroizing::new("correct horse battery".to_owned());
        let p = pending_passphrase::<_, String>(Some(secret), None);
        let out = format!("{p:?} {p:#?}");
        assert_eq!(format!("{p:?}"), "Waiting");
        for word in ["correct", "horse", "battery"] {
            assert!(!out.contains(word), "{out}");
        }
        let e = pending_passphrase::<String, _>(None, Some(Err("store said secret".to_owned())));
        assert_eq!(format!("{e:?}"), "Unreadable");
    }
}
