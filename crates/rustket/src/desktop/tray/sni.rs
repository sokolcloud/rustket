//! StatusNotifierItem backend (ksni). The service runs inside the tray
//! subscription; the app's state reaches it through the `watch` channel.
//!
//! The desktop's tray service (`org.kde.StatusNotifierWatcher`) may start
//! after the app, go away and come back: ksni registers the icon each time.
//! What it leaves out is looked at every [`RETRY`] while there is no icon: a
//! bus that failed, a refused registration, a service that came between two
//! of ksni's own steps.

use std::time::Duration;

use futures::channel::mpsc;
use futures::{FutureExt as _, SinkExt as _, StreamExt as _};
use ksni::TrayMethods as _;

use crate::i18n::t;

use super::super::dbus::{self, RETRY};

use super::{Message, Slot, TrayState, pause_entries, status_label, tooltip};

struct RustketTray {
    state: TrayState,
    tx: mpsc::UnboundedSender<Message>,
}

impl RustketTray {
    fn send(&self, m: Message) {
        let _ = self.tx.unbounded_send(m);
    }
}

impl ksni::Tray for RustketTray {
    fn id(&self) -> String {
        "rustket".into()
    }

    fn title(&self) -> String {
        t!("desktop.app_name").into_owned()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Communications
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        super::super::icon::tray_pixmaps_art(self.state.art, self.state.offline.is_some())
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: t!("desktop.app_name").into_owned(),
            description: tooltip(&self.state),
            icon_pixmap: Vec::new(),
            icon_name: String::new(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Message::Activate);
    }

    fn watcher_online(&self) {
        self.send(Message::Ready(true));
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        // Keep the service: the host may come back (shell restart).
        self.send(Message::Ready(false));
        true
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{RadioGroup, RadioItem, StandardItem, SubMenu};
        let mut items: Vec<ksni::MenuItem<Self>> = vec![
            StandardItem {
                label: t!("desktop.tray_open").into_owned(),
                activate: Box::new(|t: &mut Self| t.send(Message::Show)),
                ..Default::default()
            }
            .into(),
        ];
        if let Some(line) = &self.state.offline {
            items.push(
                StandardItem {
                    // `_` marks a shortcut letter.
                    label: line.replace('_', "__"),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
            );
        }
        if let Some(status) = self.state.status
            && !self.state.offered.is_empty()
        {
            let offered = self.state.offered.clone();
            items.push(
                SubMenu {
                    label: t!("desktop.tray_status").into_owned(),
                    submenu: vec![
                        RadioGroup {
                            selected: offered.iter().position(|s| *s == status).unwrap_or(0),
                            select: Box::new(|t: &mut Self, i| {
                                if let Some(s) = t.state.offered.get(i) {
                                    t.send(Message::SetStatus(*s));
                                }
                            }),
                            options: offered
                                .iter()
                                .map(|s| RadioItem {
                                    label: status_label(*s),
                                    ..Default::default()
                                })
                                .collect(),
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
            );
        }
        let pause = pause_entries(&self.state);
        if self.state.status.is_some() && !pause.is_empty() {
            let label = self
                .state
                .paused
                .clone()
                .unwrap_or_else(|| t!("quiet.pause").into_owned());
            items.push(
                SubMenu {
                    label,
                    icon_name: "notifications-disabled".into(),
                    submenu: pause
                        .into_iter()
                        .map(|(label, m)| {
                            StandardItem {
                                label,
                                activate: Box::new(move |t: &mut Self| t.send(m.clone())),
                                ..Default::default()
                            }
                            .into()
                        })
                        .collect(),
                    ..Default::default()
                }
                .into(),
            );
        }
        items.push(ksni::MenuItem::Separator);
        items.push(
            StandardItem {
                label: t!("desktop.tray_quit").into_owned(),
                icon_name: "application-exit".into(),
                activate: Box::new(|t: &mut Self| t.send(Message::Quit)),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";

/// The longest a start of the service and the registration of its icon may
/// take: the tray service of a desktop that is starting answers late.
const START_TIMEOUT: Duration = Duration::from_secs(25);
/// A start that takes longer goes on, but the app is told that there is no
/// icon yet. Also the longest the end of the service may take.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether the tray service has somewhere to show icons; one that does not
/// say counts as such.
async fn has_host() -> bool {
    let reply = dbus::call(
        WATCHER,
        WATCHER_PATH,
        "org.freedesktop.DBus.Properties",
        "Get",
        &(WATCHER, "IsStatusNotifierHostRegistered"),
    )
    .await;
    let shown = reply.and_then(|r| {
        let body = r.body();
        let value: zbus::zvariant::Value<'_> = body.deserialize().ok()?;
        bool::try_from(value).ok()
    });
    shown != Some(false)
}

/// Whether a tray service is on the bus.
async fn watcher_present() -> bool {
    dbus::call(
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        &(WATCHER,),
    )
    .await
    .and_then(|r| r.body().deserialize::<bool>().ok())
    .unwrap_or(false)
}

/// The app's side of the stream.
struct App {
    out: mpsc::Sender<Message>,
    /// What the app was told last about the icon.
    shown: Option<bool>,
}

/// The app does not listen any more.
struct Gone;

impl App {
    async fn send(&mut self, m: Message) -> Result<(), Gone> {
        self.out.send(m).await.map_err(|_| Gone)
    }

    /// Tells the app whether there is an icon, when that changed.
    async fn ready(&mut self, shown: bool) -> Result<(), Gone> {
        if self.shown.replace(shown) == Some(shown) {
            return Ok(());
        }
        self.send(Message::Ready(shown)).await
    }
}

/// The tray service's word that somewhere to show icons has come.
async fn host_signals(bus: &zbus::Connection) -> zbus::Result<zbus::MessageStream> {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(WATCHER)?
        .interface(WATCHER)?
        .member("StatusNotifierHostRegistered")?
        .build();
    zbus::MessageStream::for_match_rule(rule, bus, Some(4)).await
}

/// The running service. It is told to end when this is dropped (the app
/// quits): ksni panics when its handle is gone and the bus ends after it.
struct Service(ksni::Handle<RustketTray>);

impl Drop for Service {
    fn drop(&mut self) {
        // Sent by the call; the answer is not waited for.
        drop(self.0.shutdown());
    }
}

/// How a service ended.
enum End {
    /// Nothing more can come of it before [`RETRY`].
    Failed(String),
    /// It is to be started anew now.
    Restart,
}

pub(super) fn run(slot: &Slot) -> impl futures::Stream<Item = Message> + use<> {
    let mut rx = (*slot.0).clone();
    iced::stream::channel(16, async move |out: mpsc::Sender<Message>| {
        let mut app = App { out, shown: None };
        let mut logged = false;
        loop {
            let end = match serve(&mut rx, &mut app).await {
                Ok(end) => end,
                Err(Gone) => return,
            };
            if app.ready(false).await.is_err() {
                return;
            }
            if let End::Failed(error) = end {
                if !std::mem::replace(&mut logged, true) {
                    tracing::info!(%error, "no system tray for now");
                }
                tokio::time::sleep(RETRY).await;
            }
        }
    })
}

/// The next message of a stream there may not be.
async fn next_of(stream: &mut Option<zbus::MessageStream>) -> Option<zbus::Result<zbus::Message>> {
    stream.as_mut()?.next().await
}

/// Takes what the service said while it registered the icon, then tells the
/// app whether there is one.
async fn ready_after(
    events: &mut mpsc::UnboundedReceiver<Message>,
    app: &mut App,
    registered: &mut bool,
) -> Result<(), Gone> {
    while let Some(Some(m)) = events.next().now_or_never() {
        match m {
            Message::Ready(ok) => *registered = ok,
            m => app.send(m).await?,
        }
    }
    app.ready(*registered && has_host().await).await
}

/// Runs the icon's service until it has to be started anew.
async fn serve(
    rx: &mut tokio::sync::watch::Receiver<TrayState>,
    app: &mut App,
) -> Result<End, Gone> {
    let bus = match dbus::session_bus().await {
        Some(bus) => bus,
        None => {
            app.ready(false).await?;
            dbus::wait_for_session_bus().await
        }
    };
    let (tx, mut events) = mpsc::unbounded();
    let tray = RustketTray {
        state: rx.borrow_and_update().clone(),
        tx,
    };
    let mut hosts = host_signals(&bus).await.ok();
    let mut start = std::pin::pin!(tokio::time::timeout(
        START_TIMEOUT,
        tray.assume_sni_available(true).spawn()
    ));
    let started = match tokio::time::timeout(ANSWER_TIMEOUT, &mut start).await {
        Ok(started) => started,
        Err(_) => {
            app.ready(false).await?;
            start.await
        }
    };
    let handle = match started {
        Ok(Ok(h)) => Service(h),
        Ok(Err(e)) => return Ok(End::Failed(e.to_string())),
        Err(_) => return Ok(End::Failed("the tray service does not answer".to_owned())),
    };
    // ksni says "offline" during its start when nobody took the icon, and
    // nothing when it was taken.
    let mut registered = !matches!(
        events.next().now_or_never(),
        Some(Some(Message::Ready(false)))
    );
    app.ready(registered && has_host().await).await?;
    let mut check = tokio::time::interval_at(tokio::time::Instant::now() + RETRY, RETRY);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let end = loop {
        tokio::select! {
            () = bus.closed() => break Ok(End::Restart),
            changed = rx.changed() => {
                if changed.is_err() {
                    break Err(Gone);
                }
                let state = rx.borrow_and_update().clone();
                // Answered only after a registration that is under way.
                let update = handle.0.update(|t| t.state = state);
                if !matches!(tokio::time::timeout(START_TIMEOUT, update).await, Ok(Some(()))) {
                    break Ok(End::Failed("the tray icon's service ended".to_owned()));
                }
            }
            ev = events.next() => {
                let sent = match ev {
                    Some(Message::Ready(true)) => {
                        // ksni says this before it registers the icon, and
                        // answers only after that.
                        let done = tokio::time::timeout(START_TIMEOUT, handle.0.update(|_| ()));
                        if !matches!(done.await, Ok(Some(()))) {
                            break Ok(End::Failed("the tray service does not answer".to_owned()));
                        }
                        registered = true;
                        // Refused, or gone meanwhile: said behind it.
                        ready_after(&mut events, app, &mut registered).await
                    }
                    Some(Message::Ready(false)) => {
                        registered = false;
                        app.ready(false).await
                    }
                    Some(m) => app.send(m).await,
                    None => break Ok(End::Failed("the tray icon's service ended".to_owned())),
                };
                if sent.is_err() {
                    break Err(Gone);
                }
            }
            Some(_) = next_of(&mut hosts), if registered => {
                if app.ready(has_host().await).await.is_err() {
                    break Err(Gone);
                }
            }
            _ = check.tick(), if app.shown != Some(true) => {
                if registered {
                    if has_host().await && app.ready(true).await.is_err() {
                        break Err(Gone);
                    }
                } else if watcher_present().await {
                    break Ok(End::Restart);
                }
            }
        }
    };
    let _ = tokio::time::timeout(ANSWER_TIMEOUT, handle.0.shutdown()).await;
    end
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::super::test_bus::{self, Bus, next};
    use super::*;

    /// How the tray service behaves.
    struct Manner {
        /// It has somewhere to show icons.
        host: AtomicBool,
        /// It does not answer a registration while this is set.
        hold: AtomicBool,
        /// It refuses the next registration.
        refuse: AtomicBool,
    }

    /// A tray service that notes who registers.
    struct Watcher {
        items: mpsc::UnboundedSender<String>,
        manner: Arc<Manner>,
    }

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        async fn register_status_notifier_item(&self, service: String) -> zbus::fdo::Result<()> {
            let _ = self.items.unbounded_send(service);
            while self.manner.hold.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            if self.manner.refuse.swap(false, Ordering::Relaxed) {
                return Err(zbus::fdo::Error::Failed("not now".into()));
            }
            Ok(())
        }

        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            self.manner.host.load(Ordering::Relaxed)
        }
    }

    /// Starts the service; it is there until the connection is dropped.
    async fn watcher(manner: &Arc<Manner>) -> (zbus::Connection, mpsc::UnboundedReceiver<String>) {
        let (items, rx) = mpsc::unbounded();
        let watcher = Watcher {
            items,
            manner: manner.clone(),
        };
        let conn = zbus::connection::Builder::session()
            .unwrap()
            .serve_at(WATCHER_PATH, watcher)
            .unwrap()
            .name(WATCHER)
            .unwrap()
            .build()
            .await
            .unwrap();
        (conn, rx)
    }

    async fn property(conn: &zbus::Connection, item: &str, name: &str) -> zbus::Message {
        conn.call_method(
            Some(item),
            "/StatusNotifierItem",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.kde.StatusNotifierItem", name),
        )
        .await
        .unwrap()
    }

    /// The menu has the line about the connection, as text only.
    #[test]
    fn the_menu_tells_of_a_lost_connection() {
        use ksni::Tray as _;
        let lines = |offline: Option<&str>| -> Vec<(String, bool)> {
            let tray = RustketTray {
                state: TrayState {
                    offline: offline.map(str::to_owned),
                    ..TrayState::default()
                },
                tx: mpsc::unbounded().0,
            };
            let items = tray.menu().into_iter();
            items
                .filter_map(|i| match i {
                    ksni::MenuItem::Standard(i) => Some((i.label, i.enabled)),
                    _ => None,
                })
                .collect()
        };
        let line = ("No connection: my__server".to_owned(), false);
        assert!(lines(Some("No connection: my_server")).contains(&line));
        assert!(lines(None).iter().all(|(_, enabled)| *enabled));
    }

    #[test]
    fn the_icon_follows_the_tray_service() {
        test_bus::in_child("desktop::tray::sni::tests::child");
    }

    /// The bus, then the tray service come late; the service goes and comes
    /// back; so does the bus.
    #[tokio::test(flavor = "multi_thread")]
    async fn child() {
        let Some(mut bus) = Bus::of_child() else {
            return;
        };
        let (state, rx) = tokio::sync::watch::channel(TrayState::default());
        let mut stream = Box::pin(run(&Slot(Arc::new(rx))));
        let mut ready = async |want: bool, what: &str| {
            let m = next(&mut stream, what).await;
            assert!(
                matches!(m, Message::Ready(ok) if ok == want),
                "{what}: {m:?}"
            );
        };
        let manner = Arc::new(Manner {
            host: AtomicBool::new(true),
            hold: AtomicBool::new(false),
            refuse: AtomicBool::new(false),
        });

        ready(false, "no bus").await;
        bus.start().await;
        let (first, mut items) = watcher(&manner).await;
        ready(true, "the service is there").await;
        let item = next(&mut items, "a registration").await;
        // The icon shows what the app says meanwhile.
        state.send_modify(|s| s.offline = Some("No connection".into()));
        tokio::time::timeout(Duration::from_secs(20), async {
            // The stream works only while it is asked.
            tokio::select! {
                m = next(&mut stream, "nothing") => panic!("{m:?}"),
                () = async {
                    loop {
                        let tip = property(&first, &item, "ToolTip").await;
                        if format!("{:?}", tip.body().deserialize::<zbus::zvariant::Value<'_>>())
                            .contains("No connection")
                        {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                } => {}
            }
        })
        .await
        .expect("the tooltip follows");

        let mut ready = async |want: bool, what: &str| {
            let m = next(&mut stream, what).await;
            assert!(
                matches!(m, Message::Ready(ok) if ok == want),
                "{what}: {m:?}"
            );
        };
        first.close().await.unwrap();
        ready(false, "the service went away").await;
        let (second, mut items) = watcher(&manner).await;
        ready(true, "it is back").await;
        next(&mut items, "a second registration").await;

        // A service that has nowhere to show an icon is none.
        second.close().await.unwrap();
        ready(false, "away again").await;
        manner.host.store(false, Ordering::Relaxed);
        let (third, mut items) = watcher(&manner).await;
        let quiet = tokio::time::timeout(RETRY * 2, ready(true, "")).await;
        assert!(quiet.is_err(), "no host");
        next(&mut items, "a third registration").await;
        manner.host.store(true, Ordering::Relaxed);
        ready(true, "the host is there").await;

        // One that comes back and does not answer has no icon yet.
        third.close().await.unwrap();
        ready(false, "away once more").await;
        manner.hold.store(true, Ordering::Relaxed);
        let (fourth, mut items) = watcher(&manner).await;
        let quiet = tokio::time::timeout(RETRY * 2, ready(true, "")).await;
        assert!(quiet.is_err(), "no answer");
        next(&mut items, "a registration without an answer").await;
        manner.hold.store(false, Ordering::Relaxed);
        ready(true, "the answer").await;
        assert!(items.try_recv().is_err(), "one registration");

        // One that refused is asked again.
        fourth.close().await.unwrap();
        ready(false, "gone").await;
        manner.refuse.store(true, Ordering::Relaxed);
        let (fifth, mut items) = watcher(&manner).await;
        ready(true, "asked again").await;
        next(&mut items, "the refused registration").await;
        next(&mut items, "the next one").await;

        drop(fifth);
        bus.stop();
        ready(false, "the bus went away").await;
        bus.start().await;
        let (_sixth, mut items) = watcher(&manner).await;
        ready(true, "the bus is back").await;
        next(&mut items, "a registration on the new bus").await;

        // The app quits, then the session ends: no panic is left behind
        // (`in_child` looks for one).
        drop(stream);
        bus.stop();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}
