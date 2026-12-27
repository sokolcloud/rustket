//! The system's keyring after a start that could not read it: whether it can be
//! asked now without a question to the person, and a new connection to it.
//!
//! - Secret Service (Linux, BSD): the default collection tells its `Locked`
//!   property without an unlock prompt; nothing else is asked and no service is
//!   started for it.
//! - Windows: the Credential Manager belongs to the signed-in user and asks
//!   nothing.
//! - macOS: every way to look at a locked keychain that Rustket uses may ask
//!   for its password, so only the person's click does.

use futures::future::BoxFuture;
use rustket_core::secrets::{KeyringStore, SecretError};

/// What a look at the keyring says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// It never asks the person anything.
    Open,
    /// It can be read now.
    Unlocked,
    Locked,
    /// No service, or none with a place for secrets.
    Away,
    CannotTell,
}

/// How the app reaches the keyring; tests bring their own.
pub trait Access: Send + Sync {
    /// Whether [`Self::look`] can say anything.
    fn looks(&self) -> bool;
    /// Never brings a question up.
    fn look(&self) -> BoxFuture<'static, Look>;
    /// The keyring over a new connection (blocking).
    fn open(&self) -> Result<KeyringStore, SecretError>;
}

/// The system's own.
pub struct System;

impl Access for System {
    fn looks(&self) -> bool {
        !cfg!(target_os = "macos")
    }

    fn look(&self) -> BoxFuture<'static, Look> {
        #[cfg(all(unix, not(target_os = "macos")))]
        return Box::pin(secret_service::look());
        #[cfg(windows)]
        return Box::pin(std::future::ready(Look::Open));
        #[cfg(target_os = "macos")]
        Box::pin(std::future::ready(Look::CannotTell))
    }

    fn open(&self) -> Result<KeyringStore, SecretError> {
        KeyringStore::reopened()
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod secret_service {
    use zbus::proxy::{CacheProperties, MethodFlags};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    use super::Look;
    use crate::desktop::dbus::{CALL_TIMEOUT, session_bus};

    const SERVICE: &str = "org.freedesktop.secrets";
    const PATH: &str = "/org/freedesktop/secrets";

    pub(super) async fn look() -> Look {
        let Some(bus) = session_bus().await else {
            return Look::Away;
        };
        match tokio::time::timeout(CALL_TIMEOUT, ask(&bus)).await {
            Ok(Ok(look)) => look,
            Ok(Err(e)) if is_absent(&e) => Look::Away,
            Ok(Err(e)) => {
                tracing::debug!(error = %e, "the keyring does not say whether it is locked");
                Look::CannotTell
            }
            Err(_) => Look::CannotTell,
        }
    }

    async fn ask(bus: &zbus::Connection) -> zbus::Result<Look> {
        let service = proxy(bus, PATH, "org.freedesktop.Secret.Service").await?;
        let flags = MethodFlags::NoAutoStart.into();
        let collection: Option<OwnedObjectPath> = service
            .call_with_flags("ReadAlias", flags, &("default",))
            .await?;
        // Without a default collection a write would ask for a new one.
        let Some(path) = collection.filter(|p| p.as_str() != "/") else {
            return Ok(Look::Away);
        };
        let properties = proxy(bus, path.as_str(), "org.freedesktop.DBus.Properties").await?;
        let locked: Option<OwnedValue> = properties
            .call_with_flags(
                "Get",
                flags,
                &("org.freedesktop.Secret.Collection", "Locked"),
            )
            .await?;
        Ok(match locked.map(bool::try_from) {
            Some(Ok(false)) => Look::Unlocked,
            Some(Ok(true)) => Look::Locked,
            _ => Look::CannotTell,
        })
    }

    async fn proxy<'a>(
        bus: &zbus::Connection,
        path: &'a str,
        interface: &'a str,
    ) -> zbus::Result<zbus::Proxy<'a>> {
        zbus::proxy::Builder::new(bus)
            .destination(SERVICE)?
            .path(path)?
            .interface(interface)?
            .cache_properties(CacheProperties::No)
            .build()
            .await
    }

    fn is_absent(e: &zbus::Error) -> bool {
        matches!(e, zbus::Error::MethodError(name, ..) if [
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.NameHasNoOwner",
        ]
        .contains(&name.as_str()))
    }

    #[cfg(test)]
    #[allow(clippy::unwrap_used)]
    mod tests {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use std::sync::{Arc, Mutex};

        use futures::StreamExt as _;
        use zbus::zvariant::{ObjectPath, OwnedValue, Value};

        use super::*;
        use crate::desktop::test_bus::{Bus, in_child};

        const COLLECTION: &str = "/org/freedesktop/secrets/collection/login";

        #[derive(Clone, Default)]
        struct Service {
            locked: Arc<AtomicBool>,
            /// The alias `default` names nothing.
            empty: Arc<AtomicBool>,
            /// Every method that was called.
            calls: Arc<Mutex<Vec<String>>>,
        }

        /// Answers like a Secret Service and notes what it is asked.
        async fn serve(service: Service) -> zbus::Connection {
            let bus = zbus::Connection::session().await.unwrap();
            let mut messages = zbus::MessageStream::from(&bus);
            bus.request_name(SERVICE).await.unwrap();
            let answers = bus.clone();
            tokio::spawn(async move {
                while let Some(Ok(m)) = messages.next().await {
                    let header = m.header();
                    if header.message_type() != zbus::message::Type::MethodCall {
                        continue;
                    }
                    let member = header.member().unwrap().to_string();
                    service.calls.lock().unwrap().push(member.clone());
                    let sent = match member.as_str() {
                        "ReadAlias" => {
                            let path = if service.empty.load(SeqCst) {
                                "/"
                            } else {
                                COLLECTION
                            };
                            let path = ObjectPath::try_from(path).unwrap();
                            answers.reply(&header, &path).await
                        }
                        "Get" => {
                            let locked = Value::from(service.locked.load(SeqCst));
                            let locked = OwnedValue::try_from(locked).unwrap();
                            answers.reply(&header, &locked).await
                        }
                        _ => {
                            let no = "org.freedesktop.DBus.Error.UnknownMethod";
                            answers.reply_error(&header, no, &"no").await
                        }
                    };
                    sent.unwrap();
                }
            });
            bus
        }

        /// The look asks for the alias and the property and for nothing that
        /// brings a prompt up.
        #[test]
        fn a_look_unlocks_nothing() {
            let Some(mut bus) = Bus::of_child() else {
                in_child("desktop::keyring::secret_service::tests::a_look_unlocks_nothing");
                return;
            };
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                bus.start().await;
                assert_eq!(look().await, Look::Away, "no service");
                let service = Service::default();
                let served = serve(service.clone()).await;
                for (locked, empty, want) in [
                    (true, false, Look::Locked),
                    (false, false, Look::Unlocked),
                    (false, true, Look::Away),
                ] {
                    service.locked.store(locked, SeqCst);
                    service.empty.store(empty, SeqCst);
                    assert_eq!(look().await, want);
                }
                let calls = service.calls.lock().unwrap().clone();
                assert_eq!(calls, ["ReadAlias", "Get", "ReadAlias", "Get", "ReadAlias"]);
                drop(served);
            });
        }
    }
}
