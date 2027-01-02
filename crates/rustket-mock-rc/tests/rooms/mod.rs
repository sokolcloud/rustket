//! The scenes with rows of their own and the controls that change them,
//! through the facade that the apps use. Nothing of a room stands in a
//! failure's text.

use std::sync::Mutex;

use rustket_ffi::{
    AccountNotice, AccountObserver, AccountSnapshot, Asset, BadgeVariant, LocalizedText,
    PresenceStatus, PreviewKind, RoomKind, RoomListSnapshot, RoomRow, TextValue,
};

use super::*;

mod changes;
mod deletion;
mod details;
mod files;
mod finding;
mod inviting;
mod joining;
mod lists;
mod own;
mod people;
mod profile;
mod reading;
mod searching;
mod sending;
mod settings;
mod threads;

/// Room lists come only while somebody observes.
#[derive(Default)]
struct Observer {
    notices: Mutex<Vec<AccountNotice>>,
    /// A loaded list without a row was shown.
    emptied: std::sync::atomic::AtomicBool,
}

impl AccountObserver for Observer {
    fn on_state(&self, _: AccountSnapshot) -> Result<(), FfiError> {
        Ok(())
    }

    fn on_room_list(&self, list: RoomListSnapshot) -> Result<(), FfiError> {
        if list.loaded && list.sections.is_empty() {
            self.emptied.store(true, Ordering::SeqCst);
        }
        Ok(())
    }

    fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError> {
        self.notices.lock().unwrap().push(notice);
        Ok(())
    }
}

impl App {
    /// Signed in, with somebody who observes and the list loaded.
    fn listed(url: &str) -> (Self, Arc<Observer>) {
        let app = Self::new(url);
        let observer = Arc::new(Observer::default());
        app.account.set_observer(Some(observer.clone()));
        assert_eq!(app.login("any"), SIGNED_IN);
        wait("the list", || {
            let state = app.account.state();
            app.account.room_list().loaded
                && state.connection == Connection::Online
                && state.sync == SyncStatus::Idle
        });
        (app, observer)
    }

    fn rows(&self) -> Vec<RoomRow> {
        let sections = self.account.room_list().sections;
        sections.into_iter().flat_map(|s| s.rooms).collect()
    }

    fn row(&self, rid: &str) -> Option<RoomRow> {
        self.rows().into_iter().find(|r| r.rid == rid)
    }

    fn wait_row(&self, what: &str, rid: &str, cond: impl Fn(&RoomRow) -> bool) {
        wait(what, || self.row(rid).is_some_and(|r| cond(&r)));
    }

    fn suspend(&self) {
        let rk = self.rk.clone();
        on_app(async move { rk.suspend().await }).unwrap();
    }

    fn resume(&self) {
        self.rk.resume();
    }

    fn asset(&self, url: String) -> Result<Asset, FfiError> {
        let a = self.account.clone();
        on_app(async move { a.fetch_asset(url).await })
    }
}

impl Program {
    fn room(&self, id: u64, change: &str) -> Value {
        self.ok("POST", &format!("/__mock/rooms?id={id}&{change}"))
    }

    fn presence(&self, id: u64, user: &str, status: &str) {
        let path = format!("/__mock/presence?id={id}&user={user}&status={status}");
        self.ok("POST", &path);
    }

    /// The values of `name` in the queries to `path`, `None` without one.
    fn asked(&self, id: u64, path: &str, name: &str) -> Vec<Option<String>> {
        let all = self.ok("GET", &format!("/__mock/requests?id={id}"));
        let all = all.as_array().unwrap().iter();
        let value = |r: &Value| {
            let query = r["query"].as_str().unwrap().as_bytes();
            let mut pairs = url::form_urlencoded::parse(query);
            let hit = pairs.find(|(k, _)| k == name);
            hit.map(|(_, v)| v.into_owned())
        };
        all.filter(|r| r["path"] == path).map(value).collect()
    }
}

/// A preview as `key(argument, …)`.
fn flat(text: &LocalizedText) -> String {
    let arg = |value: &TextValue| match value {
        TextValue::Text { value } => value.clone(),
        TextValue::Count { value } => value.to_string(),
        TextValue::Localized { value } => flat(value),
    };
    let args: Vec<_> = text.args.iter().map(|a| arg(&a.value)).collect();
    format!("{}({})", text.key, args.join("|"))
}

fn ms(iso: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(iso)
        .unwrap()
        .timestamp_millis()
}

/// What one row of the table at the head of `scenes.rs` says.
struct Expected {
    rid: &'static str,
    name: &'static str,
    kind: RoomKind,
    /// Number, colour, bold, unread.
    mark: (u64, Option<BadgeVariant>, bool, bool),
    /// Favourite, notifications off, read-only, encrypted, invited.
    flags: [bool; 5],
    presence: Option<PresenceStatus>,
    preview: Option<(PreviewKind, &'static str)>,
    at: &'static str,
}

const READ: (u64, Option<BadgeVariant>, bool, bool) = (0, None, false, false);
const PLAIN: [bool; 5] = [false; 5];
const FAVOURITE: [bool; 5] = [true, false, false, false, false];
const MUTED: [bool; 5] = [false, true, false, false, false];

#[rustfmt::skip]
fn table() -> Vec<Expected> {
    use BadgeVariant as V;
    use PresenceStatus as S;
    use PreviewKind as P;
    use RoomKind as K;
    let row = |rid, name, kind, mark, flags, presence, preview, at| {
        Expected { rid, name, kind, mark, flags, presence, preview, at }
    };
    let marked = |count, variant| (count, Some(variant), true, true);
    vec![
        row("demo-engineering", "engineering", K::Channel, READ, FAVOURITE, None,
            Some((P::Text, "preview.author(Sam Okafor|Heads-up: the staging database is in maintenance tonight at 22:00 UTC.)")),
            "2026-12-21T09:41:00Z"),
        row("demo-design", "design", K::Channel, (0, None, true, true), PLAIN, None,
            Some((P::Text, "preview.author(Inês Duarte|Love the outline weight. Can we get a 16 px variant?)")),
            "2026-12-21T09:32:00Z"),
        row("demo-releases", "releases", K::Channel, marked(1, V::Mention), PLAIN, None,
            Some((P::Text, "preview.author(Leo Fischer|@maya the changelog is ready for review)")),
            "2026-12-21T09:15:00Z"),
        row("demo-announcements", "announcements", K::Channel, marked(1, V::GroupMention),
            [false, false, true, false, false], None,
            Some((P::Text, "preview.author(Priya Raman|@all the office closes at 15:00 on Thursday)")),
            "2026-12-21T09:05:00Z"),
        row("demo-random", "random", K::Channel, READ, MUTED, None,
            Some((P::Text, "preview.author(Tomás Novak|Count me in)")), "2026-12-20T11:50:00Z"),
        row("demo-support", "support", K::Channel, marked(2, V::Mention), MUTED, None,
            Some((P::Text, "preview.author(Sam Okafor|@maya two customers ask about the export)")),
            "2026-12-20T10:00:00Z"),
        row("demo-build-log", "build-log", K::Channel, READ, PLAIN, None,
            Some((P::Text, "preview.author(Leo Fischer|Nightly build: green)")),
            "2026-12-21T08:00:00Z"),
        row("demo-quiet-corner", "quiet-corner", K::Channel, READ, PLAIN, None, None,
            "2026-12-01T08:00:00Z"),
        row("demo-platform-team", "platform-team", K::Private, READ,
            [false, false, false, true, false], None,
            Some((P::Encrypted, "preview.author(Tomás Novak|preview.encrypted())")),
            "2026-12-20T15:20:00Z"),
        row("demo-offsite", "offsite", K::Private, marked(1, V::Mention),
            [false, false, false, false, true], None, None, "2026-12-01T08:00:00Z"),
        row("demo-mobile", "Mobile", K::Team { private: false }, READ, PLAIN, None,
            Some((P::File, "preview.author(Priya Raman|mobile.preview.named(preview.file()|roadmap.pdf))")),
            "2026-12-17T14:00:00Z"),
        row("demo-board", "Board", K::Team { private: true }, READ, PLAIN, None,
            Some((P::Text, "preview.you(The agenda is in the calendar)")), "2026-12-16T10:00:00Z"),
        row("demo-thread-panel", "Thread panel: one pane or two?", K::Discussion,
            marked(2, V::Thread), PLAIN, None,
            Some((P::Text, "preview.author(Inês Duarte|Two panes from 900 px on, one below)")),
            "2026-12-21T07:30:00Z"),
        row("demo-dm-priya", "Priya Raman", K::Direct, marked(2, V::Unread), PLAIN, Some(S::Online),
            Some((P::Text, "mobile.text(Can you look at the new icons?)")), "2026-12-21T11:20:00Z"),
        row("demo-dm-leo", "Leo Fischer", K::Direct, READ, PLAIN, Some(S::Busy),
            Some((P::Text, "mobile.text(Got a minute to pair on the thread panel?)")),
            "2026-12-19T16:05:00Z"),
        row("demo-dm-sam", "Sam Okafor", K::Direct, READ, FAVOURITE, Some(S::Away),
            Some((P::Image, "mobile.preview.named(preview.image()|whiteboard.png)")),
            "2026-12-18T14:20:00Z"),
        row("demo-dm-tomas", "Tomás Novak", K::Direct, READ, PLAIN, Some(S::Offline),
            Some((P::Audio, "mobile.preview.named(preview.audio()|Audio record.mp3)")),
            "2026-12-03T15:45:00Z"),
        row("demo-dm-leo-priya", "Leo Fischer, Priya Raman", K::GroupDirect, READ, PLAIN, None,
            Some((P::System, "preview.author(Leo Fischer|preview.system.uj(leo))")),
            "2025-11-30T09:00:00Z"),
    ]
}

#[test]
fn rooms_has_a_room_of_every_kind_and_mark() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let (app, _) = App::listed(&url);
    let rows = app.rows();
    let table = table();
    assert_eq!(rows.len(), table.len());
    for (i, e) in table.iter().enumerate() {
        let n = i + 1;
        let row = rows.iter().find(|r| r.rid == e.rid);
        let row = row.unwrap_or_else(|| panic!("row {n} is missing"));
        assert!(row.name == e.name, "the name of row {n}");
        assert_eq!(row.kind, e.kind, "row {n}");
        let mark = &row.indicator;
        let mark = (mark.count, mark.variant, mark.highlighted, mark.marked);
        assert_eq!(mark, e.mark, "row {n}");
        let flags = [
            row.favorite,
            row.muted,
            row.read_only,
            row.encrypted,
            row.invited,
        ];
        assert_eq!(flags, e.flags, "row {n}");
        assert_eq!(row.dm_status, e.presence, "row {n}");
        let preview = row.preview.as_ref().map(|p| (p.kind, flat(&p.text)));
        let expected = e.preview.map(|(kind, text)| (kind, text.to_owned()));
        assert!(preview == expected, "the preview of row {n}");
        assert_eq!(row.last_activity_ms, Some(ms(e.at)), "row {n}");
    }
    let status = app.account.state().me.unwrap().status;
    assert_eq!(status, PresenceStatus::Online);
    // The app asks for everyone's, beside the rest of the load.
    for part in ["ids[]", "from"] {
        let asked = p.asked(id, "/api/v1/users.presence", part);
        assert!(asked.first().is_some_and(Option::is_none), "{part}");
    }
    // What hides its unread state is not counted when the section is folded.
    let list = app.account.room_list();
    let has = |rid: &str| {
        let mut all = list.sections.iter();
        all.find(|s| s.rooms.iter().any(|r| r.rid == rid)).unwrap()
    };
    let channels = has("demo-build-log");
    let counted = channels.rooms.iter().filter(|r| r.indicator.marked);
    assert_eq!(channels.folded.unwrap().rooms, counted.count() as u64);
}

#[test]
fn many_rooms_are_a_minute_apart() {
    let p = Program::start();
    let (_, url) = p.server("many-rooms");
    let (app, _) = App::listed(&url);
    let rows = app.rows();
    let newest = ms("2026-12-21T10:59:00Z");
    for i in 0..360 {
        let rid = if i < 300 {
            format!("demo-room-{:03}", i + 1)
        } else {
            format!("demo-dm-person-{:02}", i - 299)
        };
        let row = rows.iter().find(|r| r.rid == rid).unwrap();
        assert_eq!(row.last_activity_ms, Some(newest - i * 60_000), "row {i}");
        let status = (i >= 300).then_some(PresenceStatus::Offline);
        assert_eq!(row.dm_status, status, "row {i}");
        let count = if i + 1 == 80 { 1234 } else { 0 };
        assert_eq!(row.indicator.count, count, "row {i}");
    }
    assert_eq!(rows.len(), 360);
    let name = |n: u32| app.row(&format!("demo-room-{n:03}")).unwrap().name;
    assert!(name(1) == "room-001" && name(300) == "room-300");
    assert!(name(10) == "Release notes" && name(20) == name(10));
    assert!(name(30).chars().count() == 300 && !name(30).ends_with('…'));
    assert!(name(50) == "🎉🚀" && name(60) == "Дизайн" && name(70) == "ห้องออกแบบ");
    let person = app.row("demo-dm-person-60").unwrap();
    assert!(person.name == "person-60");

    // The server sends the character that turns the text around.
    let (rooms, _) = lists(&url);
    let turned = rooms.iter().find(|r| r["_id"] == "demo-room-040").unwrap();
    assert!(turned["fname"].as_str().unwrap().contains('\u{202e}'));
}

/// Every control while the app is online, and the same rows again after a
/// catch-up: what the events said is what the server has.
#[test]
fn a_change_reaches_an_app_that_is_online() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let (app, observer) = App::listed(&url);
    let count = |rid: &str| app.row(rid).unwrap().indicator.count;
    let says = |r: &RoomRow, text: &str| {
        let preview = r.preview.as_ref().map(|p| flat(&p.text));
        preview.is_some_and(|p| p == text)
    };

    // A channel is only marked, a mention and a direct message count.
    let before = now_ms();
    p.room(
        id,
        "do=message&rid=demo-engineering&from=priya&text=Plain%20one",
    );
    app.wait_row("a plain message", "demo-engineering", |r| {
        says(r, "preview.author(Priya Raman|Plain one)")
            && r.indicator.marked
            && r.indicator.count == 0
            && r.last_activity_ms.is_some_and(|at| at >= before)
    });
    p.room(
        id,
        "do=message&rid=demo-engineering&from=leo&text=for%20you&mention=me",
    );
    app.wait_row("a mention", "demo-engineering", |r| {
        says(r, "preview.author(Leo Fischer|@maya for you)")
            && r.indicator.count == 1
            && r.indicator.variant == Some(BadgeVariant::Mention)
    });
    p.room(
        id,
        "do=message&rid=demo-random&from=leo&text=lunch&mention=all",
    );
    app.wait_row("a mention of all", "demo-random", |r| {
        r.indicator.count == 1 && r.indicator.variant == Some(BadgeVariant::GroupMention)
    });
    assert_eq!(count("demo-dm-priya"), 2);
    let at = "2026-12-21T11:59:00Z";
    p.room(
        id,
        &format!("do=message&rid=demo-dm-priya&from=priya&text=Ping&at={at}"),
    );
    app.wait_row("a direct message", "demo-dm-priya", |r| {
        says(r, "mobile.text(Ping)") && r.indicator.count == 3 && r.last_activity_ms == Some(ms(at))
    });
    // One's own, from another device, reads the room.
    p.room(id, "do=message&rid=demo-dm-priya&from=maya&text=Pong");
    app.wait_row("an own message", "demo-dm-priya", |r| {
        says(r, "preview.you(Pong)") && !r.indicator.marked
    });

    p.room(id, "do=read&rid=demo-engineering");
    p.room(id, "do=read&rid=demo-thread-panel");
    for rid in ["demo-engineering", "demo-thread-panel"] {
        app.wait_row("a read room", rid, |r| !r.indicator.marked);
    }
    p.room(id, "do=rename&rid=demo-engineering&name=platform");
    app.wait_row("a new name", "demo-engineering", |r| {
        r.name == "platform" && r.room_name == "platform" && r.indicator.marked
    });
    // The server's note about it is no last message.
    assert!(says(
        &app.row("demo-engineering").unwrap(),
        "preview.author(Leo Fischer|@maya for you)"
    ));
    p.room(id, "do=rename&rid=demo-thread-panel&name=One%20pane");
    app.wait_row("a discussion's name", "demo-thread-panel", |r| {
        r.name == "One pane" && !r.indicator.marked
    });
    p.room(id, "do=remove&rid=demo-design");
    wait("the removal", || app.row("demo-design").is_none());
    let made = p.room(id, "do=add&name=autumn");
    assert_eq!(made, json!({"rid": "demo-autumn"}));
    app.wait_row("a new room", "demo-autumn", |r| {
        r.kind == RoomKind::Channel && r.indicator.marked && r.preview.is_some()
    });

    for (status, expected) in [
        ("away", PresenceStatus::Away),
        ("busy", PresenceStatus::Busy),
        ("offline", PresenceStatus::Offline),
        ("online", PresenceStatus::Online),
    ] {
        p.presence(id, "tomas", status);
        app.wait_row("a partner's status", "demo-dm-tomas", |r| {
            r.dm_status == Some(expected)
        });
    }
    p.presence(id, "maya", "busy");
    wait("the own status", || {
        app.account.state().me.unwrap().status == PresenceStatus::Busy
    });

    let shown = app.rows();
    let synced = p.count(id, "/api/v1/rooms.get");
    p.ok("POST", &format!("/__mock/kill?id={id}"));
    wait("the catch-up", || {
        p.count(id, "/api/v1/rooms.get") > synced
            && app.account.state().connection == Connection::Online
            && app.account.state().sync == SyncStatus::Idle
    });
    let after = app.rows();
    assert_eq!(after.len(), shown.len());
    for (i, row) in shown.iter().enumerate() {
        let same = after.iter().any(|r| r == row);
        assert!(same, "row {i} differs after a catch-up");
    }
    assert!(!observer.emptied.load(Ordering::SeqCst));
}

/// An event as `<stream> <event> …`: with the action and the record's id, or
/// with whom it is about.
fn told(frame: &Value) -> String {
    let text = |v: &Value| v.as_str().unwrap_or("none").to_owned();
    let stream = text(&frame["collection"]);
    let stream = stream.strip_prefix("stream-").unwrap();
    let event = text(&frame["fields"]["eventName"]);
    let event = event.strip_prefix("demo-maya/").unwrap_or(&event);
    let args = &frame["fields"]["args"];
    let about = match event {
        "subscriptions-changed" | "rooms-changed" => {
            format!("{} {}", text(&args[0]), text(&args[1]["_id"]))
        }
        "__my_messages__" => format!("{} {}", text(&args[0]["rid"]), text(&args[0]["t"])),
        "userData" => format!("{} {}", text(&args[0]["type"]), args[0]["diff"]),
        "user-status" => format!("{} {}", text(&args[0][1]), args[0][2]),
        "demo-quiet/deleteMessage" => text(&args[0]["_id"]),
        "demo-quiet/user-activity" => format!("{} {} {}", text(&args[0]), args[1], args[2]),
        "updateAvatar" => format!(
            "{} {}",
            text(&args[0]["username"]),
            args[0]["etag"].is_string()
        ),
        _ => String::new(),
    };
    format!("{stream} {event} {about}")
}

/// Every date below `v` is `{"$date": <milliseconds>}`.
fn has_event_dates(v: &Value) -> bool {
    match v {
        Value::Array(all) => all.iter().all(has_event_dates),
        Value::Object(all) => all.iter().all(|(k, v)| match k.as_str() {
            "ts" | "ls" | "lm" | "lr" | "tlm" | "editedAt" | "_updatedAt" => v["$date"].is_i64(),
            _ => has_event_dates(v),
        }),
        _ => true,
    }
}

/// The events themselves, in their order: the facade gets a row from any of
/// several and would not miss one.
#[test]
fn a_change_sends_the_events_of_the_server() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let (_, who) = sign_in(&url);
    let subs = lists(&url).1;
    let stamp_of = |sub: &str| {
        let sub = subs.iter().find(|s| s["_id"] == sub).unwrap();
        ms(sub["_updatedAt"].as_str().unwrap())
    };
    let mut ws = open_ddp(&url);
    resume(&mut ws, &who[1].1);
    for (n, (stream, event)) in [
        ("notify-user", "demo-maya/subscriptions-changed"),
        ("notify-user", "demo-maya/rooms-changed"),
        ("notify-user", "demo-maya/userData"),
        ("room-messages", "__my_messages__"),
        ("notify-logged", "user-status"),
        ("notify-logged", "updateAvatar"),
    ]
    .into_iter()
    .enumerate()
    {
        let frame = json!({"msg": "sub", "id": format!("s{n}"),
                           "name": format!("stream-{stream}"), "params": [event, false]});
        assert_eq!(ask(&mut ws, &frame)["msg"], "ready");
    }
    // The events of a control are those before the next one's.
    let mut events = |control: &str, expected: &[&str]| -> Vec<Value> {
        let (name, query) = control.split_once('?').unwrap();
        p.ok("POST", &format!("/__mock/{name}?id={id}&{query}"));
        p.ok(
            "POST",
            &format!("/__mock/avatar?id={id}&user=ines&how=letter"),
        );
        let mut frames: Vec<Value> = vec![];
        loop {
            let frame = ws.read().unwrap();
            let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if told(&frame) == "notify-logged updateAvatar ines false" {
                break;
            }
            frames.push(frame);
        }
        let all: Vec<_> = frames.iter().map(told).collect();
        assert_eq!(all, expected, "{control}");
        assert!(frames.iter().all(has_event_dates), "the dates of {control}");
        frames.iter().map(|f| f["fields"]["args"].clone()).collect()
    };
    let stamp = |args: &Value| args[1]["_updatedAt"]["$date"].as_i64().unwrap();

    // The first plain message marks the room, on the record as it was.
    let plain = "rooms?do=message&rid=demo-engineering&from=priya&text=one";
    let sub = "notify-user subscriptions-changed updated demo-engineering-sub";
    let message = "room-messages __my_messages__ demo-engineering none";
    let room = "notify-user rooms-changed updated demo-engineering";
    let before = now_ms();
    let args = events(plain, &[sub, message, room]);
    assert_eq!(args[0][1]["alert"], true);
    assert_eq!(args[0][1]["unread"], 0);
    assert_eq!(stamp(&args[0]), stamp_of("demo-engineering-sub"));
    assert!(args[1][0]["_updatedAt"]["$date"].as_i64().unwrap() >= before);
    assert!(stamp(&args[2]) >= before);
    assert_eq!(args[2][1]["lm"], args[1][0]["ts"]);
    assert!(args[2][1]["lastMessage"] == args[1][0]);
    // The next one changes nothing of the subscription.
    events(plain, &[message, room]);
    let args = events(&format!("{plain}&mention=me"), &[sub, message, room]);
    let numbers = |sub: &Value| {
        ["unread", "userMentions", "groupMentions"].map(|key| sub[key].as_u64().unwrap())
    };
    assert_eq!(numbers(&args[0][1]), [1, 1, 0]);

    // A mention in a direct message is one message, not two.
    let args = events(
        "rooms?do=message&rid=demo-dm-priya&from=priya&text=one&mention=me",
        &[
            "notify-user subscriptions-changed updated demo-dm-priya-sub",
            "room-messages __my_messages__ demo-dm-priya none",
            "notify-user rooms-changed updated demo-dm-priya",
        ],
    );
    assert_eq!(numbers(&args[0][1]), [3, 1, 0]);

    // One's own message reads the room, but not its threads; `read` does.
    let before = now_ms();
    let args = events(
        "rooms?do=message&rid=demo-thread-panel&from=maya&text=one",
        &[
            "notify-user subscriptions-changed updated demo-thread-panel-sub",
            "room-messages __my_messages__ demo-thread-panel none",
            "notify-user rooms-changed updated demo-thread-panel",
        ],
    );
    let own = &args[0][1];
    assert_eq!(own["alert"], false);
    assert_eq!(own["tunread"].as_array().map(Vec::len), Some(2));
    assert!(stamp(&args[0]) >= before);
    let args = events(
        "rooms?do=read&rid=demo-thread-panel",
        &["notify-user subscriptions-changed updated demo-thread-panel-sub"],
    );
    assert!(args[0][1].get("tunread").is_none());
    assert!(stamp(&args[0]) >= before);

    let args = events(
        "rooms?do=rename&rid=demo-design&name=drafts",
        &[
            "notify-user subscriptions-changed updated demo-design-sub",
            "notify-user rooms-changed updated demo-design",
            "room-messages __my_messages__ demo-design r",
        ],
    );
    assert!(args[0][1]["name"] == "drafts" && args[1][1]["name"] == "drafts");
    assert!(args[1][1]["lastMessage"]["_id"] == "demo-design-last");
    events(
        "rooms?do=remove&rid=demo-design",
        &["notify-user subscriptions-changed removed demo-design-sub"],
    );
    events(
        "rooms?do=add&name=autumn",
        &[
            "notify-user subscriptions-changed inserted demo-autumn-sub",
            "notify-user rooms-changed inserted demo-autumn",
            "notify-user subscriptions-changed updated demo-autumn-sub",
            "room-messages __my_messages__ demo-autumn none",
            "notify-user rooms-changed updated demo-autumn",
        ],
    );

    events(
        "presence?user=leo&status=away",
        &["notify-logged user-status leo 2"],
    );
    events(
        "presence?user=maya&status=busy",
        &[
            r#"notify-user userData updated {"status":"busy"}"#,
            "notify-logged user-status maya 3",
        ],
    );
    events(
        "avatar?user=sam&how=png",
        &["notify-logged updateAvatar sam true"],
    );
    events(
        "avatar?user=leo&how=letter",
        &["notify-logged updateAvatar leo false"],
    );
}

/// `/me`, the presence and the answer of a login speak of one status.
#[test]
fn the_user_has_one_status() {
    let p = Program::start();
    for scene in ["empty", "demo", "sign-in", "rooms", "services"] {
        let (id, url) = p.server(scene);
        let mut expected = "online";
        for _ in 0..2 {
            let body = r#"{"user":"any","password":"any"}"#;
            let (_, login) = http(&url, "POST", "/api/v1/login", &[], body).unwrap();
            let login: Value = serde_json::from_str(&login).unwrap();
            assert_eq!(login["data"]["me"]["status"], expected, "{scene}");
            let (_, who) = sign_in(&url);
            let (_, me) = get(&url, "/api/v1/me", &who);
            assert_eq!(me["status"], expected, "{scene}");
            assert_eq!(login["data"]["me"]["_id"], me["_id"], "{scene}");
            let path = format!("/api/v1/users.presence?ids={}", who[0].1);
            let (_, there) = get(&url, &path, &who);
            assert_eq!(there["users"][0]["status"], expected, "{scene}");
            expected = "busy";
            p.presence(id, me["username"].as_str().unwrap(), expected);
        }
    }
}

#[test]
fn a_sent_message_keeps_its_mention() {
    let p = Program::start();
    let (_, url) = p.server("demo");
    let (_, who) = sign_in(&url);
    let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
    let plain = |s: &str| json!({"type": "PLAIN_TEXT", "value": s});
    let user = json!({"type": "MENTION_USER", "value": plain("maya")});
    let cases = [
        ("@maya hi", vec![user.clone(), plain(" hi")]),
        ("@maya", vec![user]),
        ("@mayall hi", vec![plain("@mayall hi")]),
        ("hi", vec![plain("hi")]),
    ];
    for (n, (text, line)) in cases.into_iter().enumerate() {
        let id = format!("m{n}");
        let sent = json!({"message": {"_id": id, "rid": "demo-design", "msg": text}});
        let path = "/api/v1/chat.sendMessage";
        let (_, answer) = http(&url, "POST", path, &headers, &sent.to_string()).unwrap();
        let answer: Value = serde_json::from_str(&answer).unwrap();
        let m = &answer["message"];
        assert_eq!(m["msg"], text);
        let mentions = m["mentions"].as_array().unwrap();
        assert_eq!(
            mentions.len(),
            usize::from(line.len() == 2 || text == "@maya")
        );
        assert!(mentions.iter().all(|u| u["_id"] == "demo-maya"));
        assert_eq!(m["md"], json!([{"type": "PARAGRAPH", "value": line}]));
    }
}

/// What happens while the app is suspended is brought by the catch-up alone:
/// first with a `from` of days ago, then with one of a moment ago.
#[test]
fn a_change_while_suspended_comes_with_the_catch_up() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let (app, observer) = App::listed(&url);
    let rounds = [
        ("priya", "demo-dm-priya", "demo-design", "first", false),
        ("sam", "demo-dm-sam", "demo-random", "second", true),
    ];
    for (partner, direct, left, new, recent) in rounds {
        app.wait_row("the partner's status", direct, |r| {
            r.dm_status.is_some_and(|s| s != PresenceStatus::Offline)
        });
        let count = app.row(direct).unwrap().indicator.count;
        let paths = [
            "/api/v1/rooms.get",
            "/api/v1/subscriptions.get",
            "/api/v1/users.presence",
        ];
        let before = paths.map(|path| p.count(id, path));
        app.suspend();
        wait("the end of the session", || {
            p.ok("GET", &format!("/__mock/sockets?id={id}"))["live"] == 0
        });
        p.room(
            id,
            &format!("do=message&rid={direct}&from={partner}&text=Later"),
        );
        p.room(id, &format!("do=remove&rid={left}"));
        p.room(id, &format!("do=add&name={new}"));
        p.presence(id, partner, "offline");
        // Nothing of it is known yet.
        assert!(app.row(left).is_some() && app.row(&format!("demo-{new}")).is_none());
        assert_eq!(app.row(direct).unwrap().indicator.count, count);
        assert_eq!(paths.map(|path| p.count(id, path)), before);

        app.resume();
        app.wait_row("the message", direct, |r| {
            r.indicator.count == count + 1 && r.preview.is_some()
        });
        wait("the removal", || app.row(left).is_none());
        wait("the new room", || app.row(&format!("demo-{new}")).is_some());
        app.wait_row("the partner's status", direct, |r| {
            r.dm_status == Some(PresenceStatus::Offline)
        });
        wait("the end of the catch-up", || {
            app.account.state().sync == SyncStatus::Idle
        });

        // The first requests after the return asked for changes only.
        for (path, before) in paths.iter().zip(before).take(2) {
            assert!(p.asked(id, path, "updatedSince")[before].is_some());
        }
        assert!(p.asked(id, paths[2], "ids[]")[before[2]].is_none());
        let from = p.asked(id, paths[2], "from")[before[2]].clone().unwrap();
        assert_eq!(now_ms() - ms(&from) < 10 * 60_000, recent);
    }
    assert!(!observer.emptied.load(Ordering::SeqCst));
}

/// The rules of the answers, raw.
#[test]
fn only_newer_rows_are_sent_and_a_removal_names_the_subscription() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let (_, who) = sign_in(&url);
    let since = |path: &str, since: &str| {
        let (status, body) = get(&url, &format!("/api/v1/{path}?updatedSince={since}"), &who);
        assert_eq!(status, 200);
        let ids = |list: &str| -> Vec<String> {
            let list = body[list].as_array().unwrap().iter();
            list.map(|r| r["_id"].as_str().unwrap().to_owned())
                .collect()
        };
        (ids("update"), ids("remove"), body)
    };
    let newest = "2026-12-21T11:20:00.000Z";
    let just_before = "2026-12-21T11:19:59.999Z";
    for (path, own) in [
        ("rooms.get", "demo-dm-priya"),
        ("subscriptions.get", "demo-dm-priya-sub"),
    ] {
        assert_eq!(since(path, newest).0, [""; 0], "{path}");
        assert_eq!(since(path, just_before).0, [own], "{path}");
        // An empty one is none.
        assert_eq!(since(path, "").0.len(), table().len(), "{path}");
        let (status, body) = get(&url, &format!("/api/v1/{path}?updatedSince=soon"), &who);
        assert_eq!((status, &body["success"]), (400, &json!(false)), "{path}");
    }

    p.room(id, "do=remove&rid=demo-design");
    let (update, remove, body) = since("subscriptions.get", newest);
    assert!(update.is_empty());
    assert_eq!(remove, ["demo-design-sub"]);
    let at = body["remove"][0]["_deletedAt"].as_str().unwrap().to_owned();
    assert!(now_ms() - ms(&at) < 10 * 60_000);
    assert!(since("subscriptions.get", &at).1.is_empty());
    // The room lives on and is only not there.
    let (update, remove, _) = since("rooms.get", newest);
    assert!(update.is_empty() && remove.is_empty());
    let (rooms, subs) = lists(&url);
    assert_eq!((rooms.len(), subs.len()), (17, 17));
    // The first load names no removal.
    let (_, all) = get(&url, "/api/v1/subscriptions.get", &who);
    assert_eq!(all["remove"], json!([]));
}

#[test]
fn presence_has_three_forms() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let (_, who) = sign_in(&url);
    let ask = |query: &str| {
        let (status, body) = get(&url, &format!("/api/v1/users.presence{query}"), &who);
        assert_eq!(status, 200);
        let users = body["users"].as_array().unwrap().iter();
        let users: Vec<_> = users
            .map(|u| {
                let field = |name: &str| u[name].as_str().unwrap().to_owned();
                (field("username"), field("status"))
            })
            .collect();
        (users, body["full"].as_bool().unwrap())
    };
    let are = |list: &[(&str, &str)]| -> Vec<_> {
        let owned = |(a, b): &(&str, &str)| ((*a).to_owned(), (*b).to_owned());
        list.iter().map(owned).collect()
    };
    let iso = |ms: i64| {
        let at = chrono::DateTime::from_timestamp_millis(ms).unwrap();
        at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };

    // Those asked for, without the offline.
    let some = are(&[("leo", "busy"), ("priya", "online")]);
    let ids = "?ids[]=demo-priya&ids[]=demo-tomas&ids[]=demo-leo";
    assert_eq!(ask(ids), (some.clone(), false));
    assert_eq!(
        ask("?ids=demo-priya,demo-tomas,demo-leo"),
        (some.clone(), false)
    );
    // `ids` goes before `from`.
    let recent = iso(now_ms() - 60_000);
    assert_eq!(ask(&format!("{ids}&from={recent}")), (some, false));

    // Nobody changed yet.
    assert_eq!(ask(&format!("?from={recent}")), (vec![], false));
    p.presence(id, "priya", "offline");
    p.presence(id, "maya", "away");
    // The offline too, and never oneself.
    let changed = are(&[("priya", "offline")]);
    assert_eq!(ask(&format!("?from={recent}")), (changed, false));

    // With the mark of a picture, for those who have one.
    let (_, body) = get(&url, "/api/v1/users.presence?ids=demo-leo,demo-sam", &who);
    let marks = body["users"].as_array().unwrap().iter();
    let marks: Vec<_> = marks.map(|u| u["avatarETag"].is_string()).collect();
    assert_eq!(marks, [true, false]);

    // Everybody else, oneself among them.
    let all = are(&[("maya", "away"), ("leo", "busy"), ("sam", "away")]);
    let old = iso(now_ms() - 11 * 60_000);
    assert_eq!(ask(&format!("?from={old}")), (all.clone(), true));
    assert_eq!(ask(""), (all, true));

    // The demo's.
    let (_, url) = p.server("demo");
    let (_, who) = sign_in(&url);
    let (_, body) = get(&url, "/api/v1/users.presence", &who);
    let there = body["users"].as_array().unwrap().iter();
    let there: Vec<_> = there.map(|u| (&u["username"], &u["status"])).collect();
    assert!(there.contains(&(&json!("priya"), &json!("online"))));
    assert!(there.contains(&(&json!("leo"), &json!("away"))));
    assert_eq!(there.len(), 3);
}

/// The first load and a catch-up, held, cut and missing.
#[test]
fn the_rooms_are_held_back_on_command() {
    let p = Program::start();
    let (id, url) = p.server("demo");
    let app = App::new(&url);
    app.account
        .set_observer(Some(Arc::new(Observer::default())));
    for how in ["cut", "not-found"] {
        p.answer(id, "rooms", how);
        let before = p.count(id, "/api/v1/subscriptions.get");
        if how == "cut" {
            assert_eq!(app.login("any"), SIGNED_IN);
        } else {
            app.account.reconnect();
        }
        wait("a failed load", || {
            p.count(id, "/api/v1/subscriptions.get") > before
        });
        assert!(!app.account.room_list().loaded);
    }
    p.answer(id, "rooms", "hold");
    let before = p.count(id, "/api/v1/rooms.get");
    app.account.reconnect();
    wait("the held load", || {
        p.count(id, "/api/v1/rooms.get") > before
    });
    assert!(!app.account.room_list().loaded);
    p.answer(id, "rooms", "ok");
    app.account.reconnect();
    wait("the list", || app.account.room_list().loaded);
    app.wait_online();

    p.answer(id, "rooms", "hold");
    let before = p.count(id, "/api/v1/subscriptions.get");
    app.suspend();
    p.room(id, "do=remove&rid=demo-design");
    app.resume();
    wait("the held catch-up", || {
        p.count(id, "/api/v1/subscriptions.get") > before
    });
    assert!(app.row("demo-design").is_some());
    p.answer(id, "rooms", "ok");
    wait("the removal", || app.row("demo-design").is_none());
}

/// The picture of the server for `name`, letter by letter.
fn letter(size: &str, font: &str, colour: &str, letter: &str) -> String {
    [
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 "#,
        &format!(r#"{size} {size}">"#),
        "\n",
        &format!(r#"<rect width="100%" height="100%" fill="{colour}"/>"#),
        "\n",
        r#"<text x="50%" y="50%" dy="0.36em" text-anchor="middle" pointer-events="none" "#,
        r##"fill="#ffffff" font-family="'Helvetica', 'Arial', 'Lucida Grande', 'sans-serif'" "##,
        &format!(r#"font-size="{font}">"#),
        "\n",
        letter,
        "\n</text>\n</svg>",
    ]
    .concat()
}

#[test]
fn the_letters_are_the_servers() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let picture = |url: &str, path: &str| http(url, "GET", path, &[], "").unwrap();
    for (path, size, font, colour, sign) in [
        ("maya", "200", "125", "#10529E", "M"),
        ("maya?size=88", "88", "55", "#10529E", "M"),
        ("maya?size=100", "100", "62.5", "#10529E", "M"),
        ("maya?size=2", "16", "10", "#10529E", "M"),
        ("maya?size=4000", "1024", "640", "#10529E", "M"),
        ("maya?size=x", "200", "125", "#10529E", "M"),
        ("uid/demo-priya", "200", "125", "#6C727A", "P"),
        // A name nobody has.
        ("%C3%A9mile", "200", "125", "#6C727A", "É"),
        ("room/demo-engineering", "200", "125", "#6C727A", "E"),
        // Of its parent.
        ("room/demo-thread-panel", "200", "125", "#6C727A", "E"),
        ("room/demo-board?size=88", "88", "55", "#6C727A", "B"),
        // "leo, priya".
        ("room/demo-dm-leo-priya", "200", "125", "#10529E", "L"),
    ] {
        let (status, body) = picture(&url, &format!("/avatar/{path}"));
        assert!(status == 200, "{path}");
        assert!(body == letter(size, font, colour, sign), "{path}");
    }
    assert_eq!(picture(&url, "/avatar/room/nowhere").0, 404);
    assert_eq!(picture(&url, "/avatar/uid/nobody").0, 404);
    let (head, _) = exchange(&url, "GET", "/avatar/maya", &[], "").unwrap();
    for line in [
        "content-type: image/svg+xml",
        "cache-control: public, max-age=3600",
        "content-disposition: inline",
    ] {
        assert!(head.contains(line), "{line}");
    }

    // Half of an emoji is no letter.
    let (_, many) = p.server("many-rooms");
    let (_, body) = picture(&many, "/avatar/room/demo-room-050");
    assert!(body == letter("200", "125", "#10529E", "\u{fffd}"));

    // A picture let go is the one that was there when it was asked for.
    let path = "/avatar/maya";
    let ask = {
        let url = url.clone();
        move || http(&url, "GET", path, &[], "").unwrap().0
    };
    assert_eq!(p.held(id, "avatars", path, ask), 200);
    p.answer(id, "avatars", "not-found");
    assert_eq!(picture(&url, path).0, 404);
    p.answer(id, "avatars", "cut");
    assert_eq!(http(&url, "GET", path, &[], ""), None);
}

#[test]
fn an_avatar_of_each_sort_reaches_the_app() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let (app, observer) = App::listed(&url);
    let picture = |rid: &str| {
        let asset = app.asset(app.row(rid).unwrap().avatar_url)?;
        Ok::<_, FfiError>((asset.content_type.unwrap(), asset.bytes))
    };
    let (svg, png) = ("image/svg+xml", "image/png");
    let (kind, bytes) = picture("demo-dm-tomas").unwrap();
    assert_eq!(kind, svg);
    assert!(bytes.starts_with(b"<svg "));
    let (kind, bytes) = picture("demo-dm-leo").unwrap();
    assert_eq!(kind, png);
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(picture("demo-dm-sam").is_err());
    let own = app.account.state().me.unwrap().avatar_url.unwrap();
    assert!(app.asset(own).is_ok());
    let letter = |rid: &str| {
        let asset = app.asset(app.row(rid).unwrap().avatar_url).unwrap();
        let letter = asset.letter?;
        Some((letter.background, letter.foreground, letter.text))
    };
    let of_tomas = (0xFF6C_727A, 0xFFFF_FFFF, "T".to_owned());
    assert!(letter("demo-dm-tomas") == Some(of_tomas));
    assert!(letter("demo-dm-leo").is_none());

    for (user, rid, how, expected) in [
        ("leo", "demo-dm-leo", "letter", Some(svg)),
        ("sam", "demo-dm-sam", "png", Some(png)),
        ("tomas", "demo-dm-tomas", "not-found", None),
    ] {
        let path = format!("/__mock/avatar?id={id}&user={user}&how={how}");
        p.ok("POST", &path);
        wait("the notice", || {
            let notices = observer.notices.lock().unwrap();
            notices.iter().any(|n| {
                matches!(n, AccountNotice::AvatarChanged { username: Some(u), .. } if u == user)
            })
        });
        let kind = picture(rid).ok().map(|(kind, _)| kind);
        assert_eq!(kind.as_deref(), expected, "{how}");
    }
}

#[test]
fn a_change_that_cannot_be_is_refused_and_changes_nothing() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let before = lists(&url);
    for (name, query) in [
        ("rooms", ""),
        ("rooms", "do=close&rid=demo-design"),
        ("rooms", "do=read"),
        ("rooms", "do=read&rid=demo-nowhere"),
        ("rooms", "do=message&rid=demo-design&from=leo"),
        ("rooms", "do=message&rid=demo-design&from=nobody&text=x"),
        ("rooms", "do=message&rid=demo-dm-leo&from=sam&text=x"),
        (
            "rooms",
            "do=message&rid=demo-design&from=leo&text=x&mention=leo",
        ),
        ("rooms", "do=message&rid=demo-design&from=leo&text=x&at=now"),
        ("rooms", "do=remove&rid=demo-dm-leo"),
        ("rooms", "do=add"),
        ("rooms", "do=add&name=design"),
        ("rooms", "do=add&name=two%20words"),
        ("rooms", "do=rename&rid=demo-design"),
        ("rooms", "do=rename&rid=demo-design&name=releases"),
        ("rooms", "do=rename&rid=demo-dm-leo&name=x"),
        ("rooms", "do=favorite&rid=demo-design"),
        ("rooms", "do=leave&rid=demo-dm-leo"),
        ("rooms", "do=notify&rid=demo-design"),
        (
            "rooms",
            "do=notify&rid=demo-design&mobilePushNotifications=some",
        ),
        ("rooms", "do=notify&rid=demo-design&muteGroupMentions=true"),
        ("rooms", "do=notify&rid=demo-design&disableNotifications=on"),
        ("rooms", "do=notify&rid=demo-design&hideUnreadStatus=yes"),
        ("rooms", "do=notify&rid=demo-design&hideMentionStatus="),
        (
            "rooms",
            "do=notify&rid=demo-design&mobilePushNotification=all&muteGroupMentions=1",
        ),
        ("presence", "user=leo"),
        ("presence", "user=leo&status=gone"),
        ("presence", "user=leo&status=busy&text=x"),
        ("presence", "user=maya&status=busy&expires=soon"),
        (
            "presence",
            "user=maya&status=busy&expires=2026-01-01T00:00:00Z",
        ),
        ("presence", "user=nobody&status=online"),
        ("avatar", "user=leo&how=ok"),
        ("avatar", "how=png"),
    ] {
        let (status, body) = p.call("POST", &format!("/__mock/{name}?id={id}&{query}"));
        assert_eq!(status, 400, "{name} {query}");
        assert!(body["error"].is_string(), "{name} {query}");
    }
    assert!(lists(&url) == before, "a refused change changed something");
    // The scenes with captured rows have no state to change.
    for scene in ["fixtures", "wrong-password"] {
        let (id, _) = p.server(scene);
        for change in [
            "rooms?do=add&name=x",
            "presence?user=leo&status=busy",
            "avatar?user=leo&how=png",
        ] {
            let (status, _) = p.call("POST", &format!("/__mock/{change}&id={id}"));
            assert_eq!(status, 400, "{scene}");
        }
    }
}

/// A list that was empty, and names with every character.
#[test]
fn a_room_can_be_added_to_every_scene_with_rows() {
    let p = Program::start();
    let (id, url) = p.server("empty");
    let (app, _) = App::listed(&url);
    assert!(app.rows().is_empty());
    p.room(id, "do=add&name=first");
    app.wait_row("the first room", "demo-first", |r| r.indicator.marked);
    p.room(
        id,
        "do=message&rid=demo-first&from=leo&text=hello&mention=me",
    );
    app.wait_row("the mention", "demo-first", |r| r.indicator.count == 1);

    let (id, url) = p.server("many-rooms");
    let (app, _) = App::listed(&url);
    let made = p.room(id, "do=add&name=Two%20words");
    assert_eq!(made, json!({"rid": "demo-Two-words"}));
    app.wait_row("the new room", "demo-Two-words", |r| {
        r.name == "Two words" && r.room_name == "Two-words"
    });
    let cyrillic = "%D0%9E%D1%81%D0%B5%D0%BD%D1%8C";
    p.room(id, &format!("do=rename&rid=demo-room-001&name={cyrillic}"));
    app.wait_row("the new name", "demo-room-001", |r| r.name == "Осень");
}
