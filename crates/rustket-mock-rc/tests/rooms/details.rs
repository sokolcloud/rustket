//! What the user does to a room of theirs: the favourite, leaving and the
//! notification settings, in the records, on the sockets, refused, on command
//! and in the list, and the same in the scene `details` through the facade.

use rustket_ffi::{
    PhoneAlert, Refusal, Room, RoomDetails, RoomNotificationsChanges, SendAvailability,
};

use super::changes::{of_message, of_room, of_sub};
use super::joining::{unfit, unknown};
use super::people::{plain, thrown};
use super::reading::{Raw, list};
use super::sending::{Socket, names};
use super::*;

const MILL: &str = "demo-mill";
const ROTA: &str = "demo-rota";
/// Rooms that Maya may leave.
const FOUR: [&str; 4] = [MILL, ROTA, "demo-recipes", "demo-night-shift"];

fn of_left(rid: &str) -> String {
    format!("notify-user subscriptions-changed removed {rid}-sub")
}

/// What the sockets hear of a room that is left.
fn leaving(rid: &str, t: &str) -> [String; 3] {
    [of_room(rid), of_message(rid, t), of_left(rid)]
}

fn room(rid: &str) -> Value {
    json!({"roomId": rid})
}

fn favorite(rid: &str, on: bool) -> Value {
    json!({"roomId": rid, "favorite": on})
}

fn notify(rid: &str, all: &Value) -> Value {
    json!({"roomId": rid, "notifications": all})
}

impl Program {
    /// A server of `details` whose sockets hear before the answer comes.
    pub fn detailed(&self) -> (u64, Raw) {
        let (id, url) = self.server("details");
        self.echo(id, "before");
        (id, Raw::new(&url))
    }

    /// Of `writes` what was asked for, its room and value, and whether it was
    /// done.
    pub fn writes(&self, id: u64) -> Vec<Value> {
        let of = |v: &Value| {
            assert!(v["atMs"].is_i64());
            json!([v["what"], v["rid"], v["value"], v["done"]])
        };
        self.listed(id, "writes").iter().map(of).collect()
    }
}

#[test]
fn a_favourite_is_set_and_taken_back() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    let before = raw.sub(MILL);
    for (on, body) in [
        (true, favorite(MILL, true)),
        // Once more: the server says it again.
        (true, favorite(MILL, true)),
        (false, json!({"roomName": "mill", "favorite": false})),
    ] {
        let answer = raw.done("rooms.favorite", &body);
        assert_eq!(answer, json!({"success": true}));
        let sub = raw.sub(MILL);
        assert_eq!(sub["f"], on);
        let events = socket.heard();
        assert_eq!(names(&events), [of_sub(MILL)]);
        assert_eq!(events[0].1[1]["f"], on);
        assert_eq!(
            events[0].1[1]["_updatedAt"]["$date"],
            ms(sub["_updatedAt"].as_str().unwrap())
        );
    }
    let sub = raw.sub(MILL);
    let at = |sub: &Value| ms(sub["_updatedAt"].as_str().unwrap());
    assert!(at(&sub) > at(&before));
    // The sync has it.
    let since = before["_updatedAt"].as_str().unwrap();
    let answer = raw.ok(&format!("subscriptions.get?updatedSince={since}"));
    assert!(list(&answer["update"]).contains(&sub));
    // The server never looks at the setting; the apps do.
    p.setting(id, "Favorite_Rooms", "false");
    raw.done("rooms.favorite", &favorite(MILL, true));
    assert_eq!(
        p.writes(id),
        [true, true, false, true].map(|on| json!(["favorite", MILL, on, true]))
    );
}

#[test]
fn who_leaves_is_in_the_room_no_more() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    let before = raw.info(MILL);
    assert_eq!(
        raw.done("rooms.leave", &room(MILL)),
        json!({"success": true})
    );
    // The room, with the line counted and the user too, and the line come while
    // the user is a member still, and nothing of the room after the
    // subscription went.
    let events = socket.heard();
    assert_eq!(names(&events), leaving(MILL, "ul"));
    let told = &events[0].1[1];
    assert_eq!(told["usersCount"], before["usersCount"]);
    assert_eq!(told["msgs"], before["msgs"].as_i64().unwrap() + 1);
    assert_eq!(events[1].1[1]["roomParticipant"], true);
    assert_eq!(raw.last_line(MILL)[..2], ["ul", "maya"]);
    let after = raw.info(MILL);
    let more = |key: &str| after[key].as_i64().unwrap() - before[key].as_i64().unwrap();
    assert_eq!([more("usersCount"), more("msgs")], [-1, 1]);
    assert_eq!(after["lastMessage"], before["lastMessage"]);
    assert_eq!(raw.sub(MILL), Value::Null);
    assert!(!raw.members(MILL).contains(&"maya".to_owned()));

    // In the sync the subscription is named, the room only missing.
    let since = "2026-12-21T12:00:00.000Z";
    let gone = || {
        let of = |v: &Value| v["_id"].clone();
        let subs = raw.ok(&format!("subscriptions.get?updatedSince={since}"));
        let subs: Vec<_> = list(&subs["remove"]).iter().map(of).collect();
        let rooms = raw.ok(&format!("rooms.get?updatedSince={since}"));
        assert_eq!(rooms["remove"], json!([]));
        let there = list(&rooms["update"]).iter().any(|r| r["_id"] == MILL);
        (subs, there)
    };
    assert_eq!(gone(), (vec![json!("demo-mill-sub")], false));

    // A channel is found and joined again.
    let found = raw.ok("spotlight?query=mill");
    assert!(list(&found["rooms"]).iter().any(|r| r["_id"] == MILL));
    raw.done("rooms.join", &room(MILL));
    assert_eq!(raw.sub(MILL)["open"], true);
    assert_eq!(gone(), (vec![], true));
    socket.heard();

    // A private group is gone.
    raw.done("rooms.leave", &json!({"roomName": "office-keys"}));
    let rid = "demo-moderated";
    assert_eq!(names(&socket.heard()), leaving(rid, "ul"));
    assert_ne!(raw.get(&format!("rooms.info?roomId={rid}")).0, 200);
    assert_eq!(
        raw.refused("rooms.join", &room(rid)),
        thrown("Not allowed", "error-not-allowed", "joinRoom")
    );

    // An owner beside another one, and a team, whose line is another.
    raw.done("rooms.leave", &room("demo-people"));
    p.ok("POST", &format!("/__mock/echo?id={id}&how=never"));
    socket.heard();
    raw.done("rooms.join", &room("demo-people"));
    raw.done("rooms.leave", &room("demo-people"));
    assert_eq!(names(&socket.heard()), [""; 0]);
    let writes = p.writes(id);
    let of = |rid: &str| json!(["leave", rid, null, true]);
    assert_eq!(
        writes,
        [MILL, "demo-moderated", "demo-people", "demo-people"].map(of)
    );
}

#[test]
fn a_team_and_an_invitation_are_left_with_lines_of_their_own() {
    let p = Program::start();
    let (id, url) = p.server("details");
    let raw = Raw::new(&url);
    // Maya owns the team alone until Leo does too.
    let crew = room("demo-crew");
    let last = "You are the last owner. Please set new owner before leaving the room.";
    let last = thrown(last, "error-you-are-last-owner", "leaveRoom");
    assert_eq!(raw.refused("rooms.leave", &crew), last);
    let leo = json!({"roomId": "demo-crew", "userId": "demo-leo"});
    raw.done("channels.addOwner", &leo);
    raw.done("rooms.leave", &crew);
    assert_eq!(raw.last_line("demo-crew")[0], "ult");
    let done: Vec<_> = p.writes(id).iter().map(|w| w[3].clone()).collect();
    assert_eq!(done, [false, true]);

    let (id, url) = p.server("rooms");
    let mut socket = Socket::new(&p, id, &Raw::new(&url));
    let rid = "demo-offsite";
    p.room(id, &format!("do=leave&rid={rid}"));
    assert_eq!(names(&socket.heard()), leaving(rid, "uir"));
}

#[test]
fn a_discussion_has_its_message_in_the_parent() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    let (rid, line) = ("demo-ovens", "demo-mill-discussion");
    let counted = || {
        let m = raw.message(line);
        assert_eq!(m["dlm"], raw.info(rid)["lm"]);
        assert_eq!(m["dcount"], raw.info(rid)["msgs"]);
        m["dcount"].as_i64().unwrap()
    };
    let m = raw.message(line);
    let about = ["t", "rid", "drid", "msg"].map(|key| m[key].clone());
    let name = raw.info(rid)["fname"].clone();
    assert_eq!(
        about,
        [json!("discussion-created"), json!(MILL), json!(rid), name]
    );
    assert_eq!(raw.info(MILL)["msgs"], 3);
    assert_eq!(counted(), 2);

    let created = of_message(MILL, "discussion-created");
    raw.done("rooms.leave", &room(rid));
    let events = socket.heard();
    let all = [
        of_room(rid),
        of_message(rid, "ul"),
        created.clone(),
        of_left(rid),
    ];
    assert_eq!(names(&events), all);
    assert_eq!(events[2].1[0]["dcount"], 3);
    assert!(events[2].1[0]["dlm"]["$date"].is_i64());
    assert_eq!(counted(), 3);
    raw.done("rooms.join", &room(rid));
    assert_eq!(names(&socket.heard()).last(), Some(&&*created));
    assert_eq!(counted(), 4);
}

#[test]
fn a_favourite_and_leaving_are_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    let any = unfit("must match a schema in anyOf");
    for body in [
        json!({"favorite": true}),
        json!({"roomId": MILL, "roomName": "mill", "favorite": true}),
        room(MILL),
        json!({"roomId": MILL, "favorite": "yes"}),
        json!({"roomId": MILL, "favorite": true, "more": 1}),
    ] {
        assert_eq!(raw.refused("rooms.favorite", &body), any);
    }
    let both = json!({"roomId": MILL, "roomName": "mill"});
    for body in [json!({}), both, favorite(MILL, true)] {
        assert_eq!(raw.refused("rooms.leave", &body), any);
    }
    let unknown = "The required \"roomId\" or \"roomName\" param provided does not match any \
                   channel";
    let unknown = plain(unknown, "error-room-not-found");
    for rid in ["none", ""] {
        let refusal = raw.refused("rooms.favorite", &favorite(rid, true));
        assert_eq!(refusal, unknown, "{rid}");
        assert_eq!(raw.refused("rooms.leave", &room(rid)), unknown, "{rid}");
    }

    let outside = raw.refused("rooms.favorite", &favorite("demo-outside", true));
    let text = "You must be part of a room to favorite it";
    let kind = "error-invalid-subscription";
    assert_eq!(outside, thrown(text, kind, "toggleFavorite"));

    let leave = |rid: &str| raw.refused("rooms.leave", &room(rid));
    let not_allowed = thrown("Not allowed", "error-not-allowed", "leaveRoom");
    for rid in ["demo-dm-priya", "demo-dm-leo-priya"] {
        assert_eq!(leave(rid), not_allowed, "{rid}");
    }
    let not_in = thrown(
        "You are not in this room",
        "error-user-not-in-room",
        "leaveRoom",
    );
    assert_eq!(leave("demo-outside"), not_in);
    let last = "You are the last owner. Please set new owner before leaving the room.";
    let last = thrown(last, "error-you-are-last-owner", "leaveRoom");
    assert_eq!(leave("demo-alone"), last);
    assert!(raw.sub("demo-alone").is_object());

    p.room(id, &format!("do=state&rid={MILL}&archived=1"));
    socket.heard();
    let archived = plain("The channel, mill, is archived", "error-room-archived");
    assert_eq!(leave(MILL), archived);
    assert_eq!(
        raw.refused("rooms.favorite", &favorite(MILL, true)),
        archived
    );
    assert_eq!(names(&socket.heard()), [""; 0]);
    assert!(p.writes(id).iter().all(|w| w[3] == false));

    // That it is archived comes before who is in the room and, in a scene where
    // nobody may leave, before the permission.
    let raw = Raw::new(&p.server("find").1);
    let archived = plain("The channel, pond, is archived", "error-room-archived");
    for (what, body) in [
        ("rooms.favorite", favorite("demo-pond", true)),
        ("rooms.leave", room("demo-pond")),
    ] {
        assert_eq!(raw.refused(what, &body), archived, "{what}");
    }

    // Nobody has the permission in the other scenes; it comes before whose the
    // room is, and a direct message before it.
    let raw = Raw::new(&p.server("people").1);
    for rid in ["demo-alone", "demo-outside", "demo-short", "demo-dm-priya"] {
        assert_eq!(raw.refused("rooms.leave", &room(rid)), not_allowed, "{rid}");
    }
}

#[test]
fn each_notification_setting_has_its_field() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    let all = json!({
        "desktopNotifications": "all", "mobilePushNotifications": "nothing",
        "emailNotifications": "mentions", "unreadAlert": "all", "disableNotifications": "1",
        "muteGroupMentions": "1", "hideUnreadStatus": "1", "hideMentionStatus": "1",
        "audioNotificationValue": "chime"
    });
    let answer = raw.done("rooms.saveNotification", &notify(MILL, &all));
    assert_eq!(answer, json!({"success": true}));
    let fields = json!({
        "desktopNotifications": "all", "desktopPrefOrigin": "subscription",
        "mobilePushNotifications": "nothing", "mobilePrefOrigin": "subscription",
        "emailNotifications": "mentions", "emailPrefOrigin": "subscription",
        "unreadAlert": "all", "disableNotifications": true, "muteGroupMentions": true,
        "hideUnreadStatus": true, "hideMentionStatus": true, "audioNotificationValue": "chime"
    });
    let of = |sub: &Value| -> Value {
        let keys = fields.as_object().unwrap().keys();
        let there = keys.filter_map(|key| Some((key.clone(), sub.get(key)?.clone())));
        Value::Object(there.collect())
    };
    assert_eq!(of(&raw.sub(MILL)), fields);
    // Each setting by itself, with those before it.
    let events = socket.heard();
    assert_eq!(names(&events), vec![of_sub(MILL); 9]);
    let sizes = events
        .iter()
        .map(|(_, args)| of(&args[1]).as_object().unwrap().len());
    let sizes: Vec<_> = sizes.collect();
    assert!(sizes.is_sorted() && sizes[0] <= 2, "{sizes:?}");
    assert_eq!(of(&events[8].1[1]), fields);
    let at = |i: usize| events[i].1[1]["_updatedAt"]["$date"].as_i64().unwrap();
    assert!((1..9).all(|i| at(i) > at(i - 1)));

    // Back again: what is the default or off is not there, but for three.
    let back = json!({
        "desktopNotifications": "default", "mobilePushNotifications": "default",
        "emailNotifications": "default", "unreadAlert": "default", "disableNotifications": "0",
        "muteGroupMentions": "0", "hideUnreadStatus": "0", "hideMentionStatus": "0",
        "audioNotificationValue": "default"
    });
    raw.done("rooms.saveNotification", &notify(MILL, &back));
    assert_eq!(
        of(&raw.sub(MILL)),
        json!({"unreadAlert": "default", "disableNotifications": false,
               "muteGroupMentions": false})
    );
    socket.heard();

    // One alone leaves the others.
    let before = raw.sub(ROTA);
    let one = json!({"disableNotifications": "1"});
    raw.done("rooms.saveNotification", &notify(ROTA, &one));
    let sub = raw.sub(ROTA);
    assert_eq!(sub["disableNotifications"], true);
    for key in [
        "mobilePushNotifications",
        "mobilePrefOrigin",
        "muteGroupMentions",
    ] {
        assert!(sub[key] == before[key] && !sub[key].is_null(), "{key}");
    }
    assert_eq!(
        p.writes(id),
        [(MILL, &all), (MILL, &back), (ROTA, &one)].map(|(rid, all)| json!([
            "saveNotification",
            rid,
            all,
            true
        ]))
    );
}

#[test]
fn notification_settings_are_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    let before = raw.sub(MILL);
    let save = |body: &Value| raw.refused("rooms.saveNotification", body);
    let on = json!({"disableNotifications": "1"});
    for (body, what) in [
        (json!({}), "must have required property 'roomId'"),
        (notify("", &on), "must NOT have fewer than 1 characters"),
        (room(MILL), "must have required property 'notifications'"),
        (
            notify(MILL, &json!({})),
            "must NOT have fewer than 1 properties",
        ),
        (
            notify(MILL, &json!({"disableNotifications": {}})),
            "must be string",
        ),
        (
            json!({"roomId": MILL, "notifications": on, "more": 1}),
            "must NOT have additional properties",
        ),
    ] {
        assert_eq!(save(&body), unfit(what));
    }
    let method = "saveNotificationSettings";
    let invalid = |text: &str| thrown(text, "error-invalid-settings", method);
    // The setting comes before the room. The list has it as it was sent.
    let volume = json!({"volume": "1", "disableNotifications": "1"});
    for rid in [MILL, "none"] {
        let body = notify(rid, &volume);
        assert_eq!(save(&body), invalid("Invalid settings field"));
        assert_eq!(p.writes(id).pop().unwrap()[2], volume);
        for key in [
            "desktopNotifications",
            "mobilePushNotifications",
            "emailNotifications",
        ] {
            let body = notify(rid, &json!({key: "some"}));
            assert_eq!(save(&body), invalid("Invalid settings value"));
        }
    }
    let kind = "error-invalid-subscription";
    let not_in = thrown("Invalid subscription", kind, method);
    for rid in ["none", "demo-outside"] {
        assert_eq!(save(&notify(rid, &on)), not_in);
    }
    assert_eq!(raw.sub(MILL), before);
    assert_eq!(names(&socket.heard()), [""; 0]);
    assert!(p.writes(id).iter().all(|w| w[3] == false));
}

#[test]
fn writes_are_answered_on_command() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let raw = Arc::new(raw);
    type Ask = fn(&Raw, usize) -> Option<(u16, Value)>;
    type There = fn(&Raw, usize) -> bool;
    let asks: [(&str, Ask, There); 4] = [
        (
            "favorite",
            |raw, n| raw.post("rooms.favorite", &favorite(FOUR[n], n % 2 == 1)),
            |raw, n| raw.sub(FOUR[n])["f"] == (n % 2 == 1),
        ),
        (
            "notify",
            |raw, n| {
                let all = json!({"unreadAlert": format!("{n}")});
                raw.post("rooms.saveNotification", &notify(FOUR[n], &all))
            },
            |raw, n| raw.sub(FOUR[n])["unreadAlert"] == format!("{n}"),
        ),
        (
            "leave",
            |raw, n| raw.post("rooms.leave", &room(FOUR[n])),
            |raw, n| raw.sub(FOUR[n]).is_null(),
        ),
        (
            "status",
            |raw, n| raw.post("users.setStatus", &json!({"message": format!("No. {n}")})),
            |raw, n| raw.ok("me")["statusText"] == format!("No. {n}"),
        ),
    ];
    let mut listed = 0;
    for (on, ask, there) in asks {
        let done = || p.listed(id, "writes").pop().unwrap()["done"] == true;
        for (how, status) in [
            ("cut", None),
            ("error", Some(500)),
            ("refused", Some(400)),
            ("limit", Some(429)),
        ] {
            p.answer(id, on, how);
            assert_eq!(ask(&raw, 0).map(|(status, _)| status), status, "{on} {how}");
            listed += 1;
            assert_eq!(p.listed(id, "writes").len(), listed, "{on} {how}");
            assert!(!done() && !there(&raw, 0), "{on} {how}");
        }
        // The limit is for one.
        assert_eq!(ask(&raw, 0).unwrap().0, 200);
        assert!(there(&raw, 0), "{on}");
        p.answer(id, on, "lost");
        assert_eq!(ask(&raw, 1), None);
        assert!(done() && there(&raw, 1), "{on} lost");
        listed += 2;
        // Held it is done at once, and broken off it stays so.
        for (n, end) in [(2, "ok"), (3, "cut")] {
            p.answer(id, on, "hold");
            let held = {
                let raw = raw.clone();
                std::thread::spawn(move || ask(&raw, n))
            };
            listed += 1;
            wait("the request", || p.listed(id, "writes").len() == listed);
            wait("what it does", done);
            assert!(there(&raw, n) && !held.is_finished());
            p.answer(id, on, end);
            assert_eq!(join(held).is_some(), end == "ok", "{on} {end}");
        }
        p.answer(id, on, "ok");
        let path = format!("/__mock/answer?id={id}&on={on}&how=not-found");
        assert_eq!(p.call("POST", &path).0, 400);
    }
    // One whose body did not come whole is in no list.
    assert_eq!(p.listed(id, "writes").len(), listed);
}

#[test]
fn another_client_changes_a_room() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    for on in [true, false] {
        p.room(id, &format!("do=favorite&rid={MILL}&on={}", u8::from(on)));
        assert_eq!(raw.sub(MILL)["f"], on);
        assert_eq!(names(&socket.heard()), [of_sub(MILL)]);
    }
    let all = "mobilePushNotifications=all&muteGroupMentions=1";
    p.room(id, &format!("do=notify&rid={MILL}&{all}"));
    let sub = raw.sub(MILL);
    let of = [
        "mobilePushNotifications",
        "mobilePrefOrigin",
        "muteGroupMentions",
    ];
    assert_eq!(
        json!(of.map(|key| &sub[key])),
        json!(["all", "subscription", true])
    );
    assert_eq!(names(&socket.heard()), [of_sub(MILL), of_sub(MILL)]);
    p.room(id, &format!("do=leave&rid={MILL}"));
    assert_eq!(names(&socket.heard()), leaving(MILL, "ul"));
    assert_eq!(raw.sub(MILL), Value::Null);
    for query in [
        "do=leave&rid=demo-alone",
        "do=leave&rid=demo-dm-priya",
        &format!("do=leave&rid={MILL}"),
        "do=notify&rid=demo-rota&volume=1",
    ] {
        let (status, _) = p.call("POST", &format!("/__mock/rooms?id={id}&{query}"));
        assert_eq!(status, 400, "{query}");
    }
    // No request of the user's.
    assert_eq!(p.writes(id), [Value::Null; 0]);
    // A join tells of the room: nothing is left of the one that was left.
    raw.done("rooms.join", &room(MILL));
    let told = names(&socket.heard()).len();
    assert_eq!(told, 4, "the subscription, the room, the line, the room");
    assert!(raw.sub(MILL).get("muteGroupMentions").is_none());
}

fn details(room: &Arc<Room>) -> RoomDetails {
    let room = room.clone();
    on_app(async move { room.details().await }).unwrap()
}

fn set_favorite(room: &Arc<Room>, on: bool) -> Result<(), FfiError> {
    let room = room.clone();
    on_app(async move { room.set_favorite(on).await })
}

fn leave(room: &Arc<Room>) -> Result<(), FfiError> {
    let room = room.clone();
    on_app(async move { room.leave().await })
}

fn save(room: &Arc<Room>, changes: RoomNotificationsChanges) -> Result<(), FfiError> {
    let room = room.clone();
    on_app(async move { room.save_notifications(changes).await })
}

fn refused(refusal: Refusal) -> Result<(), FfiError> {
    Err(FfiError::Refused { refusal })
}

#[test]
fn the_app_shows_what_the_rooms_are() {
    let p = Program::start();
    let (id, url) = p.server("details");
    let (app, _) = App::listed(&url);
    let of = |rid: &str| details(&app.open(rid));
    let mill = of(MILL);
    let has = |text: &Option<String>, part: &str| text.as_ref().unwrap().contains(part);
    assert!(has(&mill.topic, "https://example.com/"));
    assert!(has(&mill.announcement, "https://flour@example.org/"));
    assert!(mill.announcement.as_ref().unwrap().lines().count() > 2);
    let description = mill.description.as_ref().unwrap();
    assert!(description.contains("https://") && description.lines().count() > 10);
    assert!((1_400..1_600).contains(&description.chars().count()));
    assert!(mill.actions.favorite && mill.actions.leave && mill.actions.hide);
    assert_eq!(mill.member_count, Some(6));

    let oven = of("demo-ovens");
    assert_eq!(
        (oven.kind, &*oven.name),
        (RoomKind::Discussion, "Which oven first?")
    );
    assert_eq!(oven.parent.unwrap().rid, MILL);
    assert!(oven.actions.leave);
    let crew = of("demo-crew");
    assert_eq!(crew.kind, RoomKind::Team { private: false });
    assert!(crew.team_channels);
    let direct = of("demo-dm-priya");
    assert_eq!(direct.dm_username.as_deref(), Some("priya"));
    assert!(!direct.actions.leave && direct.actions.hide);
    let group = of("demo-dm-leo-priya");
    assert_eq!(
        (group.kind, group.dm_username),
        (RoomKind::GroupDirect, None)
    );
    assert!(of("demo-notices").read_only);
    for rid in ["demo-alone", "demo-people", "demo-moderated", "demo-short"] {
        assert!(of(rid).actions.leave, "{rid}");
    }
    assert_eq!(of("demo-moderated").kind, RoomKind::Private);

    let rota = of(ROTA).notifications.unwrap();
    assert_eq!(
        (rota.on, rota.phones, rota.mute_group_mentions),
        (true, Some(PhoneAlert::Mentions), true)
    );
    assert!(!rota.show_mentions && rota.show_counter);
    assert!(app.row("demo-night-shift").unwrap().muted);
    assert!(app.row("demo-recipes").unwrap().favorite && of("demo-recipes").favorite);
    // The setting takes the mark away.
    p.setting(id, "Favorite_Rooms", "false");
    wait("no favourites", || !of(MILL).actions.favorite);
    assert_eq!(
        set_favorite(&app.open(MILL), true),
        refused(Refusal::NotAllowed)
    );
    assert_eq!(p.writes(id), [Value::Null; 0]);
}

#[test]
fn the_app_marks_a_favourite_and_leaves() {
    let p = Program::start();
    let (id, url) = p.server("details");
    let (app, _) = App::listed(&url);
    let mill = app.open(MILL);
    for on in [true, false] {
        assert_eq!(set_favorite(&mill, on), Ok(()));
        assert_eq!(app.row(MILL).unwrap().favorite, on);
        assert_eq!(details(&mill).favorite, on);
    }
    p.room(id, &format!("do=favorite&rid={MILL}&on=1"));
    app.wait_row("a favourite from elsewhere", MILL, |r| r.favorite);
    // A lost answer: it is there all the same.
    p.answer(id, "favorite", "lost");
    assert!(set_favorite(&mill, false).is_err());
    p.answer(id, "favorite", "ok");
    app.wait_row("the change", MILL, |r| !r.favorite);

    p.answer(id, "leave", "refused");
    assert_eq!(leave(&mill), refused(Refusal::NotAllowed));
    p.answer(id, "leave", "limit");
    let limited = leave(&mill).unwrap_err();
    assert!(
        matches!(limited, FfiError::RateLimited { .. }),
        "{limited:?}"
    );
    assert!(app.row(MILL).is_some());
    assert_eq!(leave(&app.open("demo-alone")), refused(Refusal::LastOwner));
    assert_eq!(leave(&mill), Ok(()));
    assert!(app.row(MILL).is_none());
    let old = mill.clone();
    let ended = on_app(async move { old.details().await });
    assert!(
        matches!(ended, Err(FfiError::UnknownRoom)),
        "the handle ended"
    );

    // A channel can be looked at and joined again.
    let preview = app.open(MILL);
    let header = preview.snapshot().header;
    assert_eq!(header.send, SendAvailability::NotJoined);
    assert!(header.join.is_some());
    assert!(!details(&preview).joined && !details(&preview).actions.leave);
    let room = preview.clone();
    on_app(async move { room.join(None).await }).unwrap();
    app.wait_row("the room in the list", MILL, |_| true);

    // From another client.
    p.room(id, "do=leave&rid=demo-moderated");
    wait("the removal", || app.row("demo-moderated").is_none());
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_saves_the_notifications_of_a_room() {
    let p = Program::start();
    let (id, url) = p.server("details");
    let (app, _) = App::listed(&url);
    let mill = app.open(MILL);
    let shown = || details(&mill).notifications.unwrap();
    let before = shown();
    let changes = RoomNotificationsChanges {
        on: Some(false),
        phones: Some(PhoneAlert::Nothing),
        mute_group_mentions: Some(true),
        show_counter: Some(false),
        show_mentions: Some(false),
    };
    assert_eq!(save(&mill, changes), Ok(()));
    let after = shown();
    assert_eq!(
        (after.on, after.phones, after.mute_group_mentions),
        (false, Some(PhoneAlert::Nothing), true)
    );
    assert!(!after.show_counter && !after.show_mentions);
    assert!(app.row(MILL).unwrap().muted);
    let back = RoomNotificationsChanges {
        on: Some(true),
        phones: Some(PhoneAlert::Default),
        mute_group_mentions: Some(false),
        show_counter: Some(true),
        show_mentions: Some(true),
    };
    // What fails changes nothing.
    p.answer(id, "notify", "error");
    assert!(save(&mill, back).is_err());
    assert_eq!(shown(), after);
    // What is lost is there.
    p.answer(id, "notify", "lost");
    assert!(save(&mill, back).is_err());
    wait("the change", || shown() == before);
    p.answer(id, "notify", "ok");

    p.room(
        id,
        &format!("do=notify&rid={MILL}&mobilePushNotifications=all"),
    );
    wait("the change from elsewhere", || {
        shown().phones == Some(PhoneAlert::All)
    });
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}
