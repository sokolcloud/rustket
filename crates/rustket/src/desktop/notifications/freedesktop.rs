//! Freedesktop backend: `org.freedesktop.Notifications` over the shared
//! zbus connection. `ActionInvoked` / `NotificationClosed` come from one
//! app-wide signal subscription and are routed by id.

use std::collections::HashMap;

use crate::i18n::t;
use futures::future::BoxFuture;
use futures::{FutureExt, StreamExt};

use super::super::sound::{self, OsSound, Platform, Route, Toast};
use super::{Event, Message, Notifier, Outgoing, Signal};

/// The real backend: `org.freedesktop.Notifications` on the shared session
/// bus connection.
#[derive(Debug, Default)]
pub struct ZbusNotifier;

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";

static CAPABILITIES: tokio::sync::OnceCell<Vec<String>> = tokio::sync::OnceCell::const_new();

/// The server's capabilities, `None` when it gave no readable answer.
async fn capabilities() -> Option<Vec<String>> {
    kept_capabilities(&CAPABILITIES, async {
        super::super::dbus::call(
            NOTIFICATIONS,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS,
            "GetCapabilities",
            &(),
        )
        .await?
        .body()
        .deserialize()
        .ok()
    })
    .await
}

/// The kept answer, else the one of `ask`. Only an answer of a server that
/// reads markup is kept: another server may take over later, and what is kept
/// must not make it get a text that is not escaped.
async fn kept_capabilities(
    kept: &tokio::sync::OnceCell<Vec<String>>,
    ask: impl Future<Output = Option<Vec<String>>>,
) -> Option<Vec<String>> {
    if let Some(caps) = kept.get() {
        return Some(caps.clone());
    }
    let caps = ask.await?;
    if reads_markup(&caps) {
        let _ = kept.set(caps.clone());
    }
    Some(caps)
}

fn reads_markup(caps: &[String]) -> bool {
    caps.iter().any(|c| c == "body-markup")
}

/// Escapes text for servers that parse the body as markup.
pub fn escape_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

type Hints = HashMap<&'static str, zbus::zvariant::Value<'static>>;

/// Hints of `n` with its sound's `route`: the server plays the
/// Rocket.Chat sound's file (`sound-file`) or the theme's message sound
/// (`sound-name`); otherwise it stays silent (`suppress-sound`).
fn hints(n: &Outgoing, route: &Route) -> Hints {
    use zbus::zvariant::{Structure, Value};
    let mut h = Hints::new();
    h.insert("category", Value::from("im.received"));
    h.insert("urgency", Value::U8(n.urgency));
    match route {
        Route::Os(OsSound::File(f)) => {
            h.insert("sound-file", Value::from(f.to_string_lossy().into_owned()));
        }
        Route::Os(OsSound::Default) => {
            h.insert("sound-name", Value::from(sound::MESSAGE_SOUND));
        }
        Route::Silent | Route::Local { .. } => {
            h.insert("suppress-sound", Value::Bool(true));
        }
    }
    if let Some((w, height, px)) = &n.image
        && let (Ok(w), Ok(height)) = (i32::try_from(*w), i32::try_from(*height))
        && i64::from(w) * i64::from(height) * 4 == px.len() as i64
    {
        let s = Structure::from((w, height, w * 4, true, 8i32, 4i32, px.clone()));
        h.insert("image-data", Value::Structure(s));
    }
    h
}

type NotifyArgs<'a> = (
    &'a str,
    u32,
    &'a str,
    &'a str,
    String,
    Vec<&'a str>,
    Hints,
    i32,
);

/// Arguments of `Notify` (`caps`: the server's capabilities; `route`: the
/// sound's). The body goes out as it is only to a server that said it reads no
/// markup; one that is unknown (`None`) gets it escaped.
fn notify_args<'a>(
    n: &'a Outgoing,
    app_name: &'a str,
    caps: Option<&[String]>,
    route: &Route,
) -> NotifyArgs<'a> {
    let body = if caps.is_none_or(reads_markup) {
        escape_markup(&n.body)
    } else {
        n.body.clone()
    };
    let actions = n
        .actions
        .iter()
        .flat_map(|(k, l)| [k.as_str(), l.as_str()])
        .collect();
    (
        app_name,
        n.replaces.unwrap_or(0),
        "",
        n.title.as_str(),
        body,
        actions,
        hints(n, route),
        n.timeout,
    )
}

impl Notifier for ZbusNotifier {
    fn show(&self, n: Outgoing) -> BoxFuture<'static, Event> {
        async move {
            let caps = capabilities().await;
            let plays_sound = caps.iter().flatten().any(|c| c == "sound");
            let file = match (&n.sound, plays_sound) {
                (Some(s), true) => {
                    let s = s.clone();
                    tokio::task::spawn_blocking(move || sound::prepared_file(&s))
                        .await
                        .ok()
                        .flatten()
                }
                _ => None,
            };
            let route = sound::route(
                Platform::Linux,
                Toast::Shown { plays_sound },
                n.sound.as_ref(),
                file.as_deref(),
            );
            let server_sound = route.by_os();
            let app_name = t!("desktop.app_name");
            let args = notify_args(&n, &app_name, caps.as_deref(), &route);
            match super::super::dbus::call(
                NOTIFICATIONS,
                NOTIFICATIONS_PATH,
                NOTIFICATIONS,
                "Notify",
                &args,
            )
            .await
            {
                Some(reply) => match reply.body().deserialize::<u32>() {
                    Ok(id) => Event::Shown { id, server_sound },
                    Err(e) => Event::Failed(e.to_string()),
                },
                None => Event::Failed("Notify failed".into()),
            }
        }
        .boxed()
    }

    fn close(&self, id: u32) -> BoxFuture<'static, ()> {
        async move {
            let _ = super::super::dbus::call(
                NOTIFICATIONS,
                NOTIFICATIONS_PATH,
                NOTIFICATIONS,
                "CloseNotification",
                &(id,),
            )
            .await;
        }
        .boxed()
    }

    fn listens(&self) -> bool {
        true
    }
}

/// `ActionInvoked` / `NotificationClosed` of every notification (one match
/// rule on the shared connection). Waits for the bus, and begins again when
/// the connection ended.
pub(super) fn signals() -> impl futures::Stream<Item = Message> {
    signals_of(super::super::dbus::wait_for_session_bus)
}

fn signals_of<F>(bus: impl Fn() -> F + Send) -> impl futures::Stream<Item = Message>
where
    F: Future<Output = zbus::Connection> + Send,
{
    iced::stream::channel(
        32,
        async move |mut out: futures::channel::mpsc::Sender<Message>| {
            while !out.is_closed() {
                let bus = bus().await;
                if let Err(e) = forward_signals(&bus, &mut out).await {
                    tracing::debug!(error = %e, "cannot watch notification signals");
                }
                if !bus.is_closed() {
                    // Refused on a bus that lives on: not at once again.
                    tokio::time::sleep(super::super::dbus::RETRY).await;
                }
            }
        },
    )
}

/// Forwards the signals until the connection or the app's side ends.
async fn forward_signals(
    bus: &zbus::Connection,
    out: &mut futures::channel::mpsc::Sender<Message>,
) -> zbus::Result<()> {
    use futures::SinkExt;
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(NOTIFICATIONS)?
        .interface(NOTIFICATIONS)?
        .path(NOTIFICATIONS_PATH)?
        .build();
    let owner = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")?
        .interface("org.freedesktop.DBus")?
        .member("NameOwnerChanged")?
        .arg(0, NOTIFICATIONS)?
        .build();
    let mut signals = zbus::MessageStream::for_match_rule(rule, bus, Some(64)).await?;
    let mut owners = zbus::MessageStream::for_match_rule(owner, bus, Some(8)).await?;
    loop {
        let m = tokio::select! {
            // First what arrived before the end; a server's own signals
            // before the news that it is gone.
            biased;
            Some(m) = signals.next() => m,
            Some(m) = owners.next() => m,
            () = bus.closed() => {
                let _ = out.send(Message::ServerGone).await;
                return Ok(());
            }
        };
        let Ok(m) = m else { continue };
        if let Some(msg) = signal_message(&m)
            && out.send(msg).await.is_err()
        {
            return Ok(());
        }
    }
}

fn signal_message(m: &zbus::Message) -> Option<Message> {
    let header = m.header();
    match header.member().map(|m| m.as_str()) {
        Some("ActionInvoked") => {
            let (id, key) = m.body().deserialize::<(u32, String)>().ok()?;
            Some(Message::Signal {
                id,
                signal: Signal::Action(key),
            })
        }
        Some("NotificationClosed") => {
            let (id, _) = m.body().deserialize::<(u32, u32)>().ok()?;
            Some(Message::Signal {
                id,
                signal: Signal::Closed,
            })
        }
        Some("NameOwnerChanged") => {
            let (_, old, _) = m.body().deserialize::<(String, String, String)>().ok()?;
            // One that only came has shown nothing yet, or what it was started for.
            (!old.is_empty()).then_some(Message::ServerGone)
        }
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::*;
    use super::*;
    use crate::desktop::test_bus;

    #[test]
    fn clicks_arrive_over_a_bus_that_comes_late() {
        test_bus::in_child("desktop::notifications::freedesktop::tests::child");
    }

    /// The bus comes after the app, ends and comes back: a click arrives each
    /// time.
    #[tokio::test(flavor = "multi_thread")]
    async fn child() {
        let Some(mut bus) = test_bus::Bus::of_child() else {
            return;
        };
        let mut signals = Box::pin(super::signals());
        for id in [7u32, 8] {
            // Asks for the bus while there is none.
            let early = tokio::time::timeout(crate::desktop::dbus::RETRY, signals.next()).await;
            assert!(early.is_err(), "{early:?}");
            bus.start().await;
            let server = zbus::connection::Builder::session()
                .unwrap()
                .name(NOTIFICATIONS)
                .unwrap()
                .build()
                .await
                .unwrap();
            // Sent again until the listener is there.
            let click = async {
                loop {
                    server
                        .emit_signal(
                            None::<&str>,
                            NOTIFICATIONS_PATH,
                            NOTIFICATIONS,
                            "ActionInvoked",
                            &(id, "default"),
                        )
                        .await
                        .unwrap();
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            };
            tokio::select! {
                m = test_bus::next(&mut signals, "a click") => assert!(
                    matches!(
                        &m,
                        Message::Signal { id: got, signal: Signal::Action(key) }
                            if *got == id && key == "default"
                    ),
                    "{m:?}"
                ),
                () = click => {}
            }
            // Another service takes over: the ids begin anew.
            server.close().await.unwrap();
            loop {
                // First the clicks sent meanwhile.
                match test_bus::next(&mut signals, "the service is gone").await {
                    Message::ServerGone => break,
                    Message::Signal { .. } => {}
                    m => panic!("{m:?}"),
                }
            }
            let next = zbus::connection::Builder::session()
                .unwrap()
                .name(NOTIFICATIONS)
                .unwrap()
                .build()
                .await
                .unwrap();
            let quiet = tokio::time::timeout(crate::desktop::dbus::RETRY, signals.next()).await;
            assert!(quiet.is_err(), "one that comes takes nothing: {quiet:?}");
            bus.stop();
            loop {
                if let Message::ServerGone = test_bus::next(&mut signals, "the bus is gone").await {
                    break;
                }
            }
            drop(next);
        }
    }

    #[test]
    fn markup_is_escaped_and_hints_are_built() {
        assert_eq!(
            escape_markup(r#"x <b>bold</b> & <a href="u">y</a>"#),
            r#"x &lt;b&gt;bold&lt;/b&gt; &amp; &lt;a href="u"&gt;y&lt;/a&gt;"#
        );
        let out = Outgoing {
            replaces: None,
            title: "t".into(),
            body: "b".into(),
            image: Some((2, 1, vec![0; 8])),
            sound: Some(crate::desktop::sound::RcSound {
                name: "chime".into(),
                volume: 80,
            }),
            actions: Vec::new(),
            timeout: TIMEOUT_DEFAULT,
            urgency: URGENCY_NORMAL,
        };
        assert!(hints(&out, &Route::Silent).contains_key("image-data"));
        let bad = Outgoing {
            image: Some((2, 2, vec![0; 8])),
            ..out
        };
        assert!(!hints(&bad, &Route::Silent).contains_key("image-data"));
    }

    /// GNOME (the `sound` capability) plays the Rocket.Chat sound's file,
    /// or the theme's message sound when the file could not be prepared;
    /// a server without it (KDE) stays silent and Rustket plays the sound.
    #[test]
    fn sound_hints_follow_the_route() {
        use std::path::Path;
        use zbus::zvariant::Value;
        let mut out = Outgoing {
            replaces: None,
            title: "t".into(),
            body: "b".into(),
            image: None,
            sound: Some(crate::desktop::sound::RcSound {
                name: "chime".into(),
                volume: 80,
            }),
            actions: Vec::new(),
            timeout: TIMEOUT_DEFAULT,
            urgency: URGENCY_NORMAL,
        };
        let f = Path::new("/home/u/.cache/rustket/sounds/v1-chime-80.wav");
        let gnome = Toast::Shown { plays_sound: true };
        let kde = Toast::Shown { plays_sound: false };
        let route_of = |out: &Outgoing, toast, file| {
            sound::route(Platform::Linux, toast, out.sound.as_ref(), file)
        };
        let h = hints(&out, &route_of(&out, gnome, Some(f)));
        assert_eq!(
            h.get("sound-file"),
            Some(&Value::from(f.to_string_lossy().into_owned()))
        );
        assert!(!h.contains_key("sound-name") && !h.contains_key("suppress-sound"));
        let h = hints(&out, &route_of(&out, gnome, None));
        assert_eq!(
            h.get("sound-name"),
            Some(&Value::from("message-new-instant"))
        );
        assert!(!h.contains_key("sound-file") && !h.contains_key("suppress-sound"));
        let r = route_of(&out, kde, Some(f));
        assert_eq!(r, Route::Local { quiet_check: true });
        let h = hints(&out, &r);
        assert_eq!(h.get("suppress-sound"), Some(&Value::Bool(true)));
        assert!(!h.contains_key("sound-file") && !h.contains_key("sound-name"));
        out.sound = None;
        let h = hints(&out, &route_of(&out, gnome, Some(f)));
        assert_eq!(h.get("suppress-sound"), Some(&Value::Bool(true)));
        assert!(!h.contains_key("sound-file") && !h.contains_key("sound-name"));
    }

    #[test]
    fn notify_call_signature() {
        use zbus::zvariant::DynamicType;
        let out = Outgoing {
            replaces: Some(3),
            title: "t".into(),
            body: "a < b".into(),
            image: Some((1, 1, vec![0; 4])),
            sound: None,
            actions: vec![("default".into(), "Open".into())],
            timeout: TIMEOUT_DEFAULT,
            urgency: URGENCY_NORMAL,
        };
        let caps = vec!["body-markup".to_owned()];
        let args = notify_args(&out, "Rustket", Some(&caps), &Route::Silent);
        assert_eq!(args.signature().to_string(), "(susssasa{sv}i)");
        assert_eq!(args.4, "a &lt; b");
        assert_eq!(args.5, ["default", "Open"]);
        assert_eq!(
            args.6["image-data"].value_signature().to_string(),
            "(iiibiiay)"
        );
        assert_eq!(
            notify_args(&out, "Rustket", Some(&[]), &Route::Silent).4,
            "a < b"
        );
    }

    /// No answer, or one without markup, is asked for again: the next server
    /// may read markup.
    #[tokio::test]
    async fn only_an_answer_with_markup_is_kept() {
        let kept = tokio::sync::OnceCell::new();
        let caps = |names: &[&str]| Some(names.iter().map(|n| (*n).to_owned()).collect());
        for answer in [None, caps(&["body"]), caps(&["body", "body-markup"])] {
            let got = kept_capabilities(&kept, std::future::ready(answer.clone())).await;
            assert_eq!(got, answer);
        }
        let got = kept_capabilities(&kept, async { panic!("asked again") }).await;
        assert_eq!(got, caps(&["body", "body-markup"]));
    }

    #[test]
    fn an_unknown_service_gets_escaped_text() {
        let out = Outgoing {
            replaces: None,
            title: "t".into(),
            body: "a <b> & c".into(),
            image: None,
            sound: None,
            actions: Vec::new(),
            timeout: TIMEOUT_DEFAULT,
            urgency: URGENCY_NORMAL,
        };
        let args = notify_args(&out, "Rustket", None, &Route::Silent);
        assert_eq!(args.4, "a &lt;b&gt; &amp; c");
    }
}
