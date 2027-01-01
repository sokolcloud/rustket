//! People: who somebody is and who is in a room, what is done to a member,
//! ignoring, blocking and reports, the controls, and the scene `people`
//! through the facade.

use rustket_ffi::{
    BlockAction, BlockIgnore, BlockOutcome, IgnoreAction, MemberAction, MemberActions, MuteAction,
    RoleAction, Room, RoomTarget, UserCard, UserRef,
};

use super::changes::{of_message, of_room, of_sub};
use super::reading::{Raw, ids, list};
use super::sending::{Socket, names};
use super::*;

const RID: &str = "demo-people";
const GROUP: &str = "demo-alone";
const MODERATED: &str = "demo-moderated";
const ROLE: &str = "notify-logged roles-change ";

impl Program {
    /// A server of `people` whose sockets hear before the answer comes.
    fn peopled(&self) -> (u64, Raw) {
        let (id, url) = self.server("people");
        self.echo(id, "before");
        (id, Raw::new(&url))
    }

    pub fn listed(&self, id: u64, name: &str) -> Vec<Value> {
        list(&self.ok("GET", &format!("/__mock/{name}?id={id}"))[name])
    }

    /// Of `members` what was asked for, the person, and whether it was done.
    fn acts(&self, id: u64) -> Vec<(String, String, bool)> {
        let text = |v: &Value| v.as_str().unwrap_or("none").to_owned();
        let of = |v: &Value| {
            let user = text(&v["user"]).replace("demo-", "");
            (text(&v["what"]), user, v["done"] == true)
        };
        self.listed(id, "members").iter().map(of).collect()
    }
}

impl Raw {
    /// Who has a role in the room.
    pub fn roles(&self, rid: &str) -> Value {
        let kind = match self.info(rid)["t"].as_str() {
            Some("p") => "groups",
            _ => "channels",
        };
        let all = list(&self.ok(&format!("{kind}.roles?roomId={rid}"))["roles"]);
        let of = |r: &Value| {
            assert_eq!(r["rid"], *rid);
            (
                r["u"]["username"].as_str().unwrap().into(),
                r["roles"].clone(),
            )
        };
        Value::Object(all.iter().map(of).collect())
    }

    /// The members of a room, by their user names.
    pub fn members(&self, query: &str) -> Vec<String> {
        let page = self.ok(&format!("rooms.membersOrderedByRole?roomId={query}"));
        usernames(&page)
    }

    fn ignore(&self, rid: &str, who: &str, on: &str) -> (u16, Value) {
        self.get(&format!(
            "chat.ignoreUser?rid={rid}&userId={who}&ignore={on}"
        ))
    }

    fn user(&self, id: &str) -> Value {
        self.ok(&format!("users.info?userId={id}"))["user"].clone()
    }

    /// The last line of the room: type, text, role, author.
    pub fn last_line(&self, rid: &str) -> [Value; 4] {
        let m = self.messages(rid).pop().unwrap();
        assert_eq!(m["groupable"], false);
        [&m["t"], &m["msg"], &m["role"], &m["u"]["username"]].map(Clone::clone)
    }
}

fn usernames(page: &Value) -> Vec<String> {
    let all = list(&page["members"]);
    let name = |m: &Value| m["username"].as_str().unwrap().to_owned();
    all.iter().map(name).collect()
}

fn of(rid: &str, who: &str) -> Value {
    json!({"roomId": rid, "userId": format!("demo-{who}")})
}

pub fn thrown(text: &str, kind: &str, method: &str) -> [Value; 3] {
    [
        json!(format!("{text} [{kind}]")),
        json!(kind),
        json!({"method": method}),
    ]
}

pub fn plain(text: &str, kind: &str) -> [Value; 3] {
    [json!(format!("{text} [{kind}]")), json!(kind), Value::Null]
}

pub fn bare(error: &str) -> [Value; 3] {
    [json!(error), Value::Null, Value::Null]
}

fn wrong(answer: (u16, Value)) -> [Value; 3] {
    let (status, answer) = answer;
    assert_eq!((status, &answer["success"]), (400, &json!(false)));
    ["error", "errorType", "details"].map(|key| answer[key].clone())
}

impl Socket<'_> {
    /// Hears of the roles too.
    fn role_changes(&mut self) {
        let frame = json!({"msg": "sub", "id": "roles", "name": "stream-notify-logged",
                           "params": ["roles-change", false]});
        assert_eq!(ask(&mut self.ws, &frame)["msg"], "ready");
    }
}

#[test]
fn the_rooms_of_people_are_as_the_table_says() {
    let p = Program::start();
    let (_, raw) = p.peopled();
    let rooms: [(&str, &str, &str, Value, &[&str]); 4] = [
        (
            RID,
            "front-desk",
            "c",
            json!({"ines": ["moderator"], "leo": ["leader"], "maya": ["owner"],
                   "priya": ["owner"]}),
            // By role, who is there first, then by name.
            &["priya", "maya", "leo", "ines", "nils", "sam", "tomas"],
        ),
        (
            MODERATED,
            "office-keys",
            "p",
            json!({"maya": ["moderator"], "priya": ["owner"]}),
            &["priya", "maya", "leo", "sam"],
        ),
        (
            GROUP,
            "holiday-plans",
            "p",
            json!({"ines": ["moderator"], "maya": ["owner"]}),
            &["maya", "ines", "tomas"],
        ),
        (
            "demo-crew",
            "Crew",
            "c",
            json!({"leo": ["moderator"], "maya": ["owner"]}),
            &["maya", "leo", "sam"],
        ),
    ];
    for (rid, name, t, roles, members) in rooms {
        let room = raw.info(rid);
        assert_eq!((&room["name"], &room["t"]), (&json!(name), &json!(t)));
        assert_eq!(room["usersCount"], members.len());
        assert_eq!(raw.roles(rid), roles, "{rid}");
        let mut found = raw.members(rid);
        let mut expected: Vec<_> = members.iter().map(|m| (*m).to_owned()).collect();
        if rid == RID {
            assert_eq!(found[..4], ["maya", "priya", "leo", "ines"]);
        }
        found.sort();
        expected.sort();
        assert_eq!(found, expected, "{rid}");
        // A message by each.
        let mut wrote: Vec<_> = ids(&raw.messages(rid));
        wrote.sort();
        let each: Vec<_> = expected.iter().map(|m| format!("{rid}-{m}")).collect();
        assert_eq!(wrote, each);
        assert_eq!(raw.sub(rid)["roles"], roles["maya"]);
        assert_eq!(raw.sub(rid)["alert"], false);
    }
    assert_eq!(raw.info(RID)["muted"], json!(["tomas"]));
    let crew = raw.info("demo-crew");
    assert_eq!(
        (&crew["teamId"], &crew["teamMain"]),
        (&json!("demo-crew-team"), &json!(true))
    );
    // With whom Maya has a direct message.
    let subs = list(&raw.ok("subscriptions.get")["update"]);
    let mut direct: Vec<_> = subs.iter().filter(|s| s["t"] == "d").collect();
    direct.sort_by_key(|s| s["name"].as_str());
    let direct: Vec<_> = direct.iter().map(|s| &s["name"]).collect();
    assert_eq!(direct, ["leo", "priya"]);
    assert_eq!(raw.sub("demo-blocks")["ignored"], json!(["demo-tomas"]));
}

#[test]
fn a_person_is_told_as_to_somebody_without_the_permission() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let priya = json!({"_id": "demo-priya", "username": "priya", "name": "Priya Raman",
                       "type": "user", "active": true, "status": "online",
                       "statusText": "In the workshop until five",
                       "bio": "Plans the rooms.\nAsk me for a key.", "utcOffset": 5.5,
                       "canViewAllInfo": false});
    assert_eq!(raw.user("demo-priya"), priya);
    // Either way finds by both.
    assert_eq!(raw.user("priya"), priya);
    for query in ["username=priya", "username=demo-priya"] {
        assert_eq!(raw.ok(&format!("users.info?{query}"))["user"], priya);
    }
    let said = |who: &str| {
        let user = raw.user(&format!("demo-{who}"));
        ["statusText", "bio", "utcOffset", "name"].map(|key| user[key].clone())
    };
    let none = Value::Null;
    let expected = [
        (
            "leo",
            ["Back at two", "Builds the shelves and the benches."],
            json!(1.0),
        ),
        ("tomas", ["", "Keeps the store room."], json!(1.0)),
        ("ines", ["On the train", ""], json!(0.0)),
        ("sam", ["", ""], none.clone()),
        ("nils", ["", ""], none.clone()),
    ];
    for (who, [status, bio], offset) in expected {
        let [s, b, o, name] = said(who);
        assert_eq!((s, o), (json!(status), offset), "{who}");
        assert_eq!(
            b,
            if bio.is_empty() {
                none.clone()
            } else {
                json!(bio)
            }
        );
        assert_eq!(name.is_null(), who == "nils");
    }
    assert_eq!(raw.user("demo-leo")["avatarETag"], "demo-leo-0");
    // Oneself, with what nobody else is told.
    let maya = raw.user("demo-maya");
    assert_eq!(maya["canViewAllInfo"], true);
    assert_eq!(maya["emails"][0]["address"], "maya@demo.rustket.local");
    assert_eq!(maya["roles"], json!(["user"]));

    let refusals = [
        ("userId=demo-nobody", bare("User not found.")),
        ("username=PRIYA", bare("User not found.")),
        ("userId=", bare("Invalid search query.")),
        (
            "",
            plain("must have required property 'userId'", "invalid-params"),
        ),
    ];
    for (query, refusal) in refusals {
        assert_eq!(wrong(raw.get(&format!("users.info?{query}"))), refusal);
    }

    // The presence says the same, before and after a change.
    let presence = || {
        let all = raw.ok("users.presence?ids=demo-ines,demo-priya");
        let texts = list(&all["users"]).into_iter();
        texts.map(|u| u["statusText"].clone()).collect::<Vec<_>>()
    };
    assert_eq!(presence(), ["In the workshop until five"]);
    p.presence(id, "ines", "busy");
    assert_eq!(raw.user("demo-ines")["status"], "busy");
    assert_eq!(presence(), ["In the workshop until five", "On the train"]);
}

#[test]
fn the_members_of_a_room_come_in_pages() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let page = raw.ok(&format!(
        "rooms.membersOrderedByRole?roomId={RID}&count=2&offset=1"
    ));
    assert_eq!(usernames(&page), ["priya", "leo"]);
    let numbers = ["count", "offset", "total"].map(|key| page[key].clone());
    assert_eq!(numbers, [json!(2), json!(1), json!(7)]);
    let priya = &page["members"][0];
    assert_eq!(priya["roles"], json!(["owner"]));
    assert_eq!(priya["subscription"]["roles"], json!(["owner"]));
    assert_eq!(priya["subscription"]["_id"], "demo-people-priya-sub");
    let last = raw.ok(&format!("rooms.membersOrderedByRole?roomId={RID}&offset=4"));
    // Offline all three; one without a name comes first.
    assert_eq!(usernames(&last), ["nils", "sam", "tomas"]);
    assert!(last["members"][1].get("roles").is_none());
    // Who is there comes before who is not.
    p.presence(id, "tomas", "away");
    assert_eq!(raw.members(RID)[4..], ["tomas", "nils", "sam"]);
    assert_eq!(raw.members(&format!("{RID}&filter=NOVAK")), ["tomas"]);
    assert_eq!(raw.members(&format!("{RID}&filter=shelves")), ["leo"]);
    assert_eq!(
        raw.members(&format!("{RID}&status[]=away")),
        ["leo", "tomas"]
    );

    let direct = raw.ok("im.members?roomId=demo-dm-priya");
    assert_eq!(usernames(&direct), ["maya", "priya"]);
    assert_eq!(direct["members"][1]["utcOffset"], 5.5);

    let any = "The required \"roomId\" or \"roomName\" param provided does not match any";
    let members = |rid: &str| raw.get(&format!("rooms.membersOrderedByRole?roomId={rid}"));
    let (status, closed) = members("demo-closed");
    assert_eq!(
        (status, &closed["error"]),
        (404, &json!(format!("{any} room")))
    );
    let missing = |what: &str| plain(&format!("{any} {what}"), "error-room-not-found");
    assert_eq!(wrong(members("nowhere")), missing("channel"));
    assert_eq!(
        wrong(members("demo-dm-leo")),
        bare("error-room-type-not-supported")
    );
    let invalid = plain("must have required property 'roomId'", "invalid-params");
    assert_eq!(wrong(members("")), invalid);
    assert_eq!(
        wrong(raw.get(&format!("im.members?roomId={RID}"))),
        plain("", "invalid-channel").map(|v| match v.as_str() {
            Some(" [invalid-channel]") => json!("[invalid-channel]"),
            _ => v,
        })
    );

    // The roles alone, each kind of room by its own name.
    let roles = |query: &str| wrong(raw.get(query));
    assert_eq!(
        roles("channels.roles?roomId=demo-alone"),
        missing("channel")
    );
    assert_eq!(roles("groups.roles?roomId=demo-people"), missing("group"));
    assert_eq!(roles("groups.roles?roomId=demo-closed"), missing("group"));
    p.room(id, &format!("do=state&rid={GROUP}&archived=1"));
    assert_eq!(
        roles("groups.roles?roomId=demo-alone"),
        plain(
            "The private group, holiday-plans, is archived",
            "error-room-archived"
        )
    );
    // A channel that Maya is not in.
    assert_eq!(raw.roles("demo-outside"), json!({"tomas": ["owner"]}));
}

#[test]
fn a_role_is_given_and_taken() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let mut socket = Socket::new(&p, id, &raw);
    socket.role_changes();
    for (rid, kind, who, name) in [
        (RID, "channels", "sam", "Sam Okafor"),
        (GROUP, "groups", "tomas", "Tomás Novak"),
    ] {
        let last = raw.info(rid)["lastMessage"].clone();
        for (role, ending) in [
            ("owner", "Owner"),
            ("moderator", "Moderator"),
            ("leader", "Leader"),
        ] {
            let count = raw.info(rid)["msgs"].as_u64().unwrap();
            for (verb, t, on) in [("add", "added", true), ("remove", "removed", false)] {
                let path = format!("{kind}.{verb}{ending}");
                assert_eq!(raw.done(&path, &of(rid, who)), json!({"success": true}));
                let has = raw.roles(rid)[who].clone();
                assert_eq!(has, if on { json!([role]) } else { Value::Null });
                let line = format!("subscription-role-{t}");
                let expected = [json!(line), json!(who), json!(role), json!("maya")];
                assert_eq!(raw.last_line(rid), expected);
                let heard = socket.heard();
                let expected = [of_message(rid, &line), of_room(rid), ROLE.into()];
                assert_eq!(names(&heard), expected);
                // The names are those that the server puts there.
                let name = match (role, on) {
                    ("moderator", true) => json!("Maya Chen"),
                    ("leader", true) => Value::Null,
                    _ => json!(name),
                };
                let change = &heard[2].1[0];
                assert_eq!(change["u"]["name"], name, "{path}");
                assert_eq!(change["u"]["_id"], format!("demo-{who}"));
                let of = ["type", "_id", "scope"].map(|key| change[key].clone());
                assert_eq!(of, [json!(t), json!(role), json!(rid)]);
            }
            // Counted, and no last message.
            assert_eq!(raw.info(rid)["msgs"], count + 2);
        }
        assert_eq!(raw.info(rid)["lastMessage"], last);
    }

    // The user's own is in her subscription too.
    raw.done("channels.addLeader", &of(RID, "maya"));
    assert_eq!(raw.sub(RID)["roles"], json!(["owner", "leader"]));
    let line = of_message(RID, "subscription-role-added");
    let expected = [of_sub(RID), line, of_room(RID), ROLE.into()];
    assert_eq!(names(&socket.heard()), expected);
    raw.done("channels.removeOwner", &of(RID, "maya"));
    socket.heard();
    // An owner no more, she gives none.
    assert_eq!(
        raw.refused("channels.addOwner", &of(RID, "sam")),
        thrown("Not allowed", "error-not-allowed", "addRoomOwner")
    );
    assert_eq!(names(&socket.heard()), [""; 0]);
}

#[test]
fn a_role_is_refused_in_the_servers_words() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let user = "The required \"userId\" or \"username\" param";
    let any = "The required \"roomId\" or \"roomName\" param provided does not match any";
    let not_allowed = |method: &str| thrown("Not allowed", "error-not-allowed", method);
    let unknown = plain(
        &format!("{user} provided does not match any users"),
        "error-invalid-user",
    );
    let refusals = [
        (
            "channels.addOwner",
            of(RID, "priya"),
            thrown(
                "User is already an owner",
                "error-user-already-owner",
                "addRoomOwner",
            ),
        ),
        (
            "channels.addModerator",
            of(RID, "ines"),
            thrown(
                "User is already a moderator",
                "error-user-already-moderator",
                "addRoomModerator",
            ),
        ),
        (
            "channels.addLeader",
            of(RID, "leo"),
            thrown(
                "User is already a leader",
                "error-user-already-leader",
                "addRoomLeader",
            ),
        ),
        (
            "channels.removeOwner",
            of(RID, "sam"),
            thrown(
                "User is not an owner",
                "error-user-not-owner",
                "removeRoomOwner",
            ),
        ),
        (
            "channels.removeModerator",
            of(RID, "leo"),
            thrown(
                "User is not a moderator",
                "error-user-not-moderator",
                "removeRoomModerator",
            ),
        ),
        (
            "channels.removeLeader",
            of(RID, "ines"),
            thrown(
                "User is not a leader",
                "error-user-not-leader",
                "removeRoomLeader",
            ),
        ),
        (
            "groups.removeOwner",
            of(GROUP, "maya"),
            thrown(
                "This is the last owner. Please set a new owner before removing this one.",
                "error-remove-last-owner",
                "removeRoomOwner",
            ),
        ),
        // Not in the room: three texts for the six.
        (
            "groups.addModerator",
            of(GROUP, "sam"),
            thrown(
                "User is not in this room",
                "error-user-not-in-room",
                "addRoomModerator",
            ),
        ),
        (
            "groups.removeLeader",
            of(GROUP, "sam"),
            thrown(
                "User is not in this room",
                "error-user-not-in-room",
                "removeRoomLeader",
            ),
        ),
        (
            "groups.removeModerator",
            of(GROUP, "sam"),
            thrown("Invalid room", "error-invalid-room", "removeRoomModerator"),
        ),
        // A moderator, and one without a role.
        (
            "groups.addLeader",
            of(MODERATED, "sam"),
            not_allowed("addRoomLeader"),
        ),
        (
            "groups.removeOwner",
            of(MODERATED, "priya"),
            not_allowed("removeRoomOwner"),
        ),
        (
            "channels.addModerator",
            of("demo-member", "sam"),
            not_allowed("addRoomModerator"),
        ),
        ("channels.addOwner", of(RID, "nobody"), unknown),
        (
            "channels.addOwner",
            json!({"roomId": RID}),
            plain(
                &format!("{user} was not provided"),
                "error-user-param-not-provided",
            ),
        ),
        (
            "channels.addOwner",
            of(GROUP, "nobody"),
            plain(&format!("{any} channel"), "error-room-not-found"),
        ),
        (
            "groups.addOwner",
            of("demo-closed", "sam"),
            plain(&format!("{any} group"), "error-room-not-found"),
        ),
        (
            "groups.addOwner",
            json!({"userId": "demo-sam"}),
            plain(
                "The parameter \"roomId\" or \"roomName\" is required",
                "error-room-param-not-provided",
            ),
        ),
    ];
    let before = [RID, GROUP, MODERATED].map(|rid| raw.info(rid)["msgs"].clone());
    for (path, body, refusal) in &refusals {
        assert_eq!(raw.refused(path, body), *refusal, "{path} {body}");
    }
    let after = [RID, GROUP, MODERATED].map(|rid| raw.info(rid)["msgs"].clone());
    assert_eq!(before, after);
    let acts = p.acts(id);
    assert_eq!(acts.len(), refusals.len());
    assert!(acts.iter().all(|(.., done)| !done));

    // One who never had a role is not looked at, but for an owner's.
    raw.done("channels.removeModerator", &of(RID, "sam"));
    assert_eq!(raw.last_line(RID)[0], "subscription-role-removed");
    // One who had one is.
    raw.done("channels.addLeader", &of(RID, "sam"));
    raw.done("channels.removeLeader", &of(RID, "sam"));
    raw.refused("channels.removeModerator", &of(RID, "sam"));
    p.room(id, &format!("do=state&rid={RID}&archived=1"));
    assert_eq!(
        raw.refused("channels.addOwner", &of(RID, "sam")),
        plain(
            "The channel, front-desk, is archived",
            "error-room-archived"
        )
    );
}

#[test]
fn a_member_is_muted_and_may_speak_again() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let mut socket = Socket::new(&p, id, &raw);
    let sam = json!({"roomId": RID, "username": "SAM"});
    let lists = |rid: &str| {
        let room = raw.info(rid);
        ["muted", "unmuted"].map(|key| room[key].clone())
    };
    let nobody = json!([]);
    for (path, t, muted) in [
        ("rooms.muteUser", "user-muted", json!(["tomas", "sam"])),
        // Once more is no refusal.
        ("rooms.muteUser", "user-muted", json!(["tomas", "sam"])),
        ("rooms.unmuteUser", "user-unmuted", json!(["tomas"])),
    ] {
        raw.done(path, &sam);
        assert_eq!(lists(RID)[0], muted);
        assert_eq!(
            raw.last_line(RID),
            [json!(t), json!("sam"), Value::Null, json!("maya")]
        );
        assert_eq!(names(&socket.heard()), [of_message(RID, t), of_room(RID)]);
    }
    // In a read-only room only the unmuted may speak.
    p.room(id, &format!("do=state&rid={RID}&ro=1"));
    raw.done("rooms.unmuteUser", &of(RID, "tomas"));
    assert_eq!(lists(RID), [nobody.clone(), json!(["tomas"])]);
    raw.done("rooms.muteUser", &of(RID, "tomas"));
    assert_eq!(lists(RID), [nobody.clone(), nobody]);

    let method = "muteUserInRoom";
    let not_allowed = |method: &str| thrown("Not allowed", "error-not-allowed", method);
    let refusals = [
        (
            of(GROUP, "sam"),
            thrown("User is not in this room", "error-user-not-in-room", method),
        ),
        (of("demo-member", "sam"), not_allowed(method)),
        // Nobody has the permission by a role of the server's.
        (of("nowhere", "sam"), not_allowed(method)),
        (of("demo-dm-leo", "leo"), not_allowed(method)),
        (
            of("nowhere", "nobody"),
            plain(
                "The required \"userId\" or \"username\" param provided does not match any users",
                "error-invalid-user",
            ),
        ),
        (
            json!({"username": "sam"}),
            plain("must have required property 'roomId'", "invalid-params"),
        ),
    ];
    for (body, refusal) in refusals {
        assert_eq!(raw.refused("rooms.muteUser", &body), refusal, "{body}");
    }
    assert_eq!(
        raw.refused("rooms.unmuteUser", &of("demo-member", "sam")),
        not_allowed("unmuteUserInRoom")
    );
}

#[test]
fn a_member_is_removed() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let mut socket = Socket::new(&p, id, &raw);
    let answer = raw.done("channels.kick", &of(RID, "sam"));
    assert_eq!(answer["channel"], raw.info(RID));
    assert_eq!(
        raw.done("groups.kick", &of(GROUP, "ines")),
        json!({"success": true})
    );
    raw.done("groups.kick", &of(MODERATED, "leo"));
    let team = |who: &str| json!({"teamId": "demo-crew-team", "userId": format!("demo-{who}")});
    raw.done("teams.removeMember", &team("leo"));
    let mut expected = vec![];
    for (rid, who, count, t) in [
        (RID, "sam", 6, "ru"),
        (GROUP, "ines", 2, "ru"),
        (MODERATED, "leo", 3, "ru"),
        ("demo-crew", "leo", 2, "removed-user-from-team"),
    ] {
        assert_eq!(raw.info(rid)["usersCount"], count);
        assert_eq!(raw.members(rid).len(), count);
        assert!(!raw.members(rid).iter().any(|m| m == who));
        assert!(raw.roles(rid).get(who).is_none());
        assert_eq!(
            raw.last_line(rid),
            [json!(t), json!(who), Value::Null, json!("maya")]
        );
        expected.extend([of_message(rid, t), of_room(rid)]);
    }
    assert_eq!(names(&socket.heard()), expected);

    let method = "removeUserFromRoom";
    let not_allowed = thrown("Not allowed", "error-not-allowed", method);
    let gone = thrown("User is not in this room", "error-user-not-in-room", method);
    let last = thrown(
        "You are the last owner. Please set new owner before leaving the room.",
        "error-you-are-last-owner",
        method,
    );
    for (path, body, refusal) in [
        ("channels.kick", of(RID, "sam"), gone),
        ("groups.kick", of(MODERATED, "priya"), last.clone()),
        ("groups.kick", of(GROUP, "maya"), last),
        (
            "channels.kick",
            of("demo-member", "sam"),
            not_allowed.clone(),
        ),
        ("groups.kick", of("demo-closed", "sam"), not_allowed),
        (
            "teams.removeMember",
            team("leo"),
            bare("member-does-not-exist"),
        ),
        ("teams.removeMember", team("nobody"), bare("invalid-user")),
        (
            "teams.removeMember",
            team("maya"),
            bare("last-owner-can-not-be-removed"),
        ),
        (
            "teams.removeMember",
            json!({"teamId": "none", "userId": "demo-leo"}),
            bare("team-does-not-exist"),
        ),
    ] {
        assert_eq!(raw.refused(path, &body), refusal, "{path} {body}");
    }
    let acts = p.acts(id);
    assert_eq!(acts.len(), 13);
    let expected = [
        ("kick", "sam"),
        ("kick", "ines"),
        ("kick", "leo"),
        ("removeMember", "leo"),
    ];
    for (act, (what, who)) in acts.iter().zip(expected) {
        assert_eq!(*act, (what.to_owned(), who.to_owned(), true));
    }
    assert!(acts[4..].iter().all(|(.., done)| !done));
    assert_eq!(p.listed(id, "members")[3]["rid"], "demo-crew");
}

#[test]
fn a_person_is_ignored_in_one_room() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let mut socket = Socket::new(&p, id, &raw);
    let ignored = |rid: &str| raw.sub(rid)["ignored"].clone();
    for (on, all, told) in [
        ("true", json!(["demo-leo"]), true),
        ("1", json!(["demo-leo"]), false),
        ("false", json!([]), true),
        ("0", json!([]), false),
    ] {
        let answer = raw.ignore(RID, "demo-leo", on);
        assert_eq!(answer, (200, json!({"success": true})));
        assert_eq!(ignored(RID), all);
        let expected = if told { vec![of_sub(RID)] } else { vec![] };
        assert_eq!(names(&socket.heard()), expected);
    }
    // In a direct message as well.
    raw.ignore("demo-dm-leo", "demo-leo", "true");
    assert_eq!(ignored("demo-dm-leo"), json!(["demo-leo"]));
    let missing = thrown(
        "Invalid subscription",
        "error-invalid-subscription",
        "ignoreUser",
    );
    for (rid, who) in [
        ("nowhere", "demo-leo"),
        ("demo-outside", "demo-leo"),
        (GROUP, "demo-sam"),
        (RID, "demo-nobody"),
    ] {
        assert_eq!(wrong(raw.ignore(rid, who, "true")), missing, "{rid} {who}");
    }
    let short = plain("must NOT have fewer than 1 characters", "invalid-params");
    assert_eq!(wrong(raw.ignore(RID, "", "true")), short);
    let blank = plain(
        "The required \"userId\" param is missing.",
        "error-user-id-param-not-provided",
    );
    assert_eq!(wrong(raw.ignore(RID, "%20", "true")), blank);

    let all = p.listed(id, "members");
    let of = |v: &Value| (v["on"] == true, v["done"] == true);
    let on: Vec<_> = all.iter().take(5).map(of).collect();
    let expected = [
        (true, true),
        (true, false),
        (false, true),
        (false, false),
        (true, true),
    ];
    assert_eq!(on, expected);
    assert!(all[5..].iter().all(|v| v["done"] == false));
    assert_eq!(all[0]["rid"], RID);
}

#[test]
fn a_direct_message_is_made_once() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let mut socket = Socket::new(&p, id, &raw);
    let make = |name: &str| raw.done("im.create", &json!({"username": name}))["room"].clone();
    let rid = "demo-dm-nils";
    let room = make("nils");
    assert_eq!(
        room,
        json!({"_id": rid, "rid": rid, "t": "d", "usernames": ["maya", "nils"]})
    );
    let info = raw.info(rid);
    assert_eq!(info["uids"], json!(["demo-maya", "demo-nils"]));
    assert_eq!((&info["msgs"], &info["usersCount"]), (&json!(0), &json!(2)));
    let sub = raw.sub(rid);
    let of = ["name", "fname", "open", "alert", "unread"].map(|key| sub[key].clone());
    // By the user name where there is no other.
    assert_eq!(
        of,
        [
            json!("nils"),
            json!("nils"),
            json!(true),
            json!(false),
            json!(0)
        ]
    );
    assert!(ms(sub["ts"].as_str().unwrap()) >= ms("2026-12-21T12:00:00Z"));
    let inserted = [
        format!("notify-user subscriptions-changed inserted {rid}-sub"),
        format!("notify-user rooms-changed inserted {rid}"),
    ];
    assert_eq!(names(&socket.heard()), inserted);
    // It can be written in, and once more it is the same.
    p.room(id, &format!("do=message&rid={rid}&from=nils&text=Hello"));
    socket.heard();
    assert_eq!(make("nils"), room);
    assert_eq!(names(&socket.heard()), [of_room(rid)]);

    // A hidden one is shown again.
    for (path, open) in [("rooms.hide", false), ("rooms.open", true)] {
        raw.done(path, &json!({"roomId": "demo-dm-leo"}));
        assert_eq!(raw.sub("demo-dm-leo")["open"], open);
        assert_eq!(names(&socket.heard()), [of_sub("demo-dm-leo")]);
    }
    raw.done("rooms.open", &json!({"roomId": "demo-dm-leo"}));
    assert_eq!(names(&socket.heard()), [""; 0]);
    raw.done("rooms.hide", &json!({"roomId": "demo-dm-leo"}));
    assert_eq!(
        raw.refused("rooms.hide", &json!({"roomId": "demo-dm-leo"})),
        bare("error-room-already-hidden")
    );
    assert_eq!(
        raw.post("rooms.hide", &json!({"roomId": "none"}))
            .unwrap()
            .0,
        401
    );
    socket.heard();
    make("leo");
    assert_eq!(raw.sub("demo-dm-leo")["open"], true);
    let shown = [of_room("demo-dm-leo"), of_sub("demo-dm-leo")];
    assert_eq!(names(&socket.heard()), shown);

    // Several; a name that nobody has is left out.
    let several = json!({"usernames": "sam, ines,nobody"});
    let group = raw.done("im.create", &several)["room"].clone();
    assert_eq!(group["rid"], "demo-dm-ines-sam");
    assert_eq!(
        raw.sub("demo-dm-ines-sam")["fname"],
        "Inês Duarte, Sam Okafor"
    );
    let alone = make("nobody");
    assert_eq!(alone["usernames"], json!(["maya"]));

    let made: Vec<_> = p.listed(id, "members");
    let made = made.iter().filter(|v| v["what"] == "create");
    let made: Vec<_> = made
        .map(|v| (v["rid"].as_str().unwrap(), v["made"] == true))
        .collect();
    let expected = [
        (rid, true),
        (rid, false),
        ("demo-dm-leo", false),
        ("demo-dm-ines-sam", true),
        ("demo-dm-maya", true),
    ];
    assert_eq!(made, expected);

    raw.refused("im.create", &json!({}));
    // Elsewhere nobody has the permission.
    let raw = Raw::new(&p.server("threads").1);
    assert_eq!(
        raw.refused("im.create", &json!({"username": "leo"})),
        thrown("Not allowed", "error-not-allowed", "createDirectMessage")
    );
}

#[test]
fn a_person_is_blocked_in_the_direct_message() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let mut socket = Socket::new(&p, id, &raw);
    let rid = "demo-dm-leo";
    let method = |name: &str, rid: &str, who: &str| {
        let frame = json!({"msg": "method", "id": "1", "method": name,
                           "params": [{"rid": rid, "blocked": who}]});
        let body = json!({"message": frame.to_string()});
        let (status, answer) = raw.post(&format!("method.call/{name}"), &body).unwrap();
        let frame = answer["message"].as_str().unwrap();
        (status, serde_json::from_str::<Value>(frame).unwrap())
    };
    let block = |on: bool| {
        let body = json!({"roomId": rid, "block": on});
        assert_eq!(raw.done("im.blockUser", &body), json!({"success": true}));
    };
    let old = |on: bool| {
        let name = if on { "blockUser" } else { "unblockUser" };
        let (status, frame) = method(name, rid, "demo-leo");
        assert_eq!((status, &frame["result"]), (200, &json!(true)));
    };
    for way in [&block as &dyn Fn(bool), &old] {
        for on in [true, false] {
            way(on);
            assert_eq!(raw.sub(rid)["blocker"] == true, on);
            assert_eq!(names(&socket.heard()), [of_sub(rid)]);
            // Then nobody can write there.
            let m = json!({"message": {"_id": format!("m-{on}"), "rid": rid, "msg": "x"}});
            if on {
                assert_eq!(raw.refused("chat.sendMessage", &m)[0], "room_is_blocked");
            }
            socket.heard();
            way(on);
            assert_eq!(names(&socket.heard()), [""; 0]);
        }
        assert!(raw.sub(rid).get("blocker").is_none());
    }
    let all = p.listed(id, "members");
    let of = |v: &Value| (v["user"].clone(), v["on"] == true, v["done"] == true);
    let all: Vec<_> = all.iter().map(of).collect();
    let once = [(true, true), (true, false), (false, true), (false, false)];
    let expected: Vec<_> = [once, once].concat();
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(on, done)| (json!("demo-leo"), on, done))
        .collect();
    assert_eq!(all, expected);

    // Of more than two nobody can be blocked, and no channel is one.
    raw.done("im.create", &json!({"usernames": "sam,ines"}));
    let group = json!({"roomId": "demo-dm-ines-sam", "block": true});
    assert_eq!(
        raw.refused("im.blockUser", &group),
        thrown("Invalid room", "error-invalid-room", "blockUser")
    );
    raw.done("im.create", &json!({"username": "maya"}));
    assert_eq!(
        raw.refused(
            "im.blockUser",
            &json!({"roomId": "demo-dm-maya", "block": true})
        ),
        thrown("Invalid room", "error-invalid-room", "im.blockUser")
    );
    for rid in ["nowhere", RID] {
        let error = [
            json!("[invalid-channel]"),
            json!("invalid-channel"),
            Value::Null,
        ];
        let body = json!({"roomId": rid, "block": true});
        assert_eq!(raw.refused("im.blockUser", &body), error);
    }
    assert_eq!(
        raw.refused("im.blockUser", &json!({"roomId": rid})),
        plain("must have required property 'block'", "invalid-params")
    );
    for (name, rid, who) in [
        ("blockUser", RID, "demo-leo"),
        ("blockUser", rid, "demo-sam"),
        ("unblockUser", "nowhere", "demo-leo"),
    ] {
        let (status, frame) = method(name, rid, who);
        assert_eq!(
            (status, &frame["error"]["error"]),
            (400, &json!("error-invalid-room"))
        );
        assert_eq!(frame["error"]["details"], json!({"method": name}));
    }
}

#[test]
fn a_report_is_listed_without_its_words() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let message = |id: &str, words: &str| json!({"messageId": id, "description": words});
    let user = |id: &str, words: &str| json!({"userId": id, "description": words});
    raw.done(
        "chat.reportMessage",
        &message("demo-people-sam", "Señor 🎉"),
    );
    raw.done("moderation.reportUser", &user("demo-sam", "unkind"));
    // A channel Maya is not in can be read.
    raw.done("chat.reportMessage", &message("demo-outside-h001", "x"));
    // Blank words are refused of a message only.
    raw.done("moderation.reportUser", &user("demo-sam", "  "));
    for (path, body, refusal) in [
        (
            "chat.reportMessage",
            message("demo-people-sam", " \n"),
            bare("error-invalid-description"),
        ),
        (
            "chat.reportMessage",
            message("none", "x"),
            bare("error-invalid-message_id"),
        ),
        (
            "chat.reportMessage",
            message("demo-closed-h001", "x"),
            bare("error-invalid-message_id"),
        ),
        (
            "moderation.reportUser",
            user("demo-nobody", "x"),
            bare("Invalid user id provided."),
        ),
        (
            "moderation.reportUser",
            user("demo-sam", ""),
            plain("must NOT have fewer than 1 characters", "invalid-params"),
        ),
        (
            "moderation.reportUser",
            json!({"userId": "demo-sam"}),
            plain(
                "must have required property 'description'",
                "invalid-params",
            ),
        ),
    ] {
        assert_eq!(raw.refused(path, &body), refusal, "{path} {body}");
    }
    let all = p.ok("GET", &format!("/__mock/reports?id={id}"));
    for word in ["Señor", "unkind"] {
        assert!(!all.to_string().contains(word));
    }
    let mut all = list(&all["reports"]);
    let at: Vec<_> = all.iter().map(|r| r["atMs"].as_i64().unwrap()).collect();
    assert!(at.is_sorted() && (now_ms() - at[0]).abs() < 60_000);
    for r in &mut all {
        r.as_object_mut().unwrap().remove("atMs");
    }
    let expected = [
        json!({"what": "message", "rid": RID, "id": "demo-people-sam", "length": 7, "done": true}),
        json!({"what": "user", "user": "demo-sam", "length": 6, "done": true}),
        json!({"what": "message", "rid": "demo-outside", "id": "demo-outside-h001", "length": 1,
               "done": true}),
        json!({"what": "user", "user": "demo-sam", "length": 2, "done": true}),
    ];
    assert_eq!(all[..4], expected);
    assert_eq!(all[5]["rid"], Value::Null);
    assert_eq!(all.len(), 10);
    assert!(all[4..].iter().all(|r| r["done"] == false));
}

/// What a request of each kind does, and how to see that it did.
type Ask = (&'static str, &'static str, fn(&Raw) -> Option<(u16, Value)>);

fn asks() -> [Ask; 9] {
    [
        ("role", "member", |raw| {
            raw.post("channels.addLeader", &of(RID, "sam"))
        }),
        ("mute", "member", |raw| {
            raw.post("rooms.muteUser", &of(RID, "sam"))
        }),
        ("remove", "member", |raw| {
            raw.post("channels.kick", &of(RID, "nils"))
        }),
        ("ignore", "member", |raw| {
            let query = format!("chat.ignoreUser?rid={RID}&userId=demo-sam&ignore=true");
            let [id, token] = &raw.who;
            let headers = [(id.0, id.1.as_str()), (token.0, token.1.as_str())];
            let path = format!("/api/v1/{query}");
            let (status, body) = http(&raw.url, "GET", &path, &headers, "")?;
            Some((status, serde_json::from_str(&body).unwrap_or(Value::Null)))
        }),
        ("block", "member", |raw| {
            raw.post(
                "im.blockUser",
                &json!({"roomId": "demo-dm-leo", "block": true}),
            )
        }),
        ("block", "member", |raw| {
            let frame = json!({"params": [{"rid": "demo-dm-priya", "blocked": "demo-priya"}]});
            raw.post(
                "method.call/blockUser",
                &json!({"message": frame.to_string()}),
            )
        }),
        ("create", "create", |raw| {
            raw.post("im.create", &json!({"username": "sam"}))
        }),
        ("hide", "hide", |raw| {
            raw.post("rooms.hide", &json!({"roomId": "demo-dm-leo"}))
        }),
        ("report", "report", |raw| {
            let body = json!({"messageId": "demo-people-sam", "description": "x"});
            raw.post("chat.reportMessage", &body)
        }),
    ]
}

#[test]
fn what_is_done_to_people_is_answered_on_command() {
    let p = Program::start();
    let (id, raw) = p.peopled();
    let raw = Arc::new(raw);
    let mut listed = 0;
    for (own, all, ask) in asks() {
        let name = if own == "report" {
            "reports"
        } else {
            "members"
        };
        if own == "report" {
            listed = 0;
        }
        let last_done = || p.listed(id, name).pop().unwrap()["done"] == true;
        // By its own name and by the one that covers it.
        for on in [own, all] {
            for (how, status) in [("cut", None), ("error", Some(500)), ("refused", Some(400))] {
                p.answer(id, on, how);
                assert_eq!(ask(&raw).map(|(status, _)| status), status, "{on} {how}");
                listed += 1;
                assert_eq!(p.listed(id, name).len(), listed, "{on} {how}");
                assert!(!last_done(), "{on} {how}");
            }
            p.answer(id, on, "limit");
            assert_eq!(ask(&raw).unwrap().0, 429);
            p.answer(id, on, "ok");
            listed += 1;
        }
        // Held it is done at once, and broken off it stays so.
        p.answer(id, all, "hold");
        let held = {
            let raw = raw.clone();
            std::thread::spawn(move || ask(&raw))
        };
        listed += 1;
        wait("the request", || p.listed(id, name).len() == listed);
        wait("what it does", last_done);
        assert!(!held.is_finished());
        p.answer(id, all, "lost");
        assert_eq!(join(held), None, "{own}");
        p.answer(id, all, "ok");
        for how in ["not-found", "late"] {
            let path = format!("/__mock/answer?id={id}&on={own}&how={how}");
            assert_eq!(p.call("POST", &path).0, 400);
        }
    }
    // What is said of one goes before what is said of all.
    p.answer(id, "member", "error");
    p.answer(id, "block", "refused");
    let block = json!({"roomId": "demo-dm-leo", "block": false});
    assert_eq!(raw.post("im.blockUser", &block).unwrap().0, 400);
    assert_eq!(raw.post("rooms.muteUser", &of(RID, "sam")).unwrap().0, 500);
    assert_eq!(
        raw.post("im.create", &json!({"username": "ines"}))
            .unwrap()
            .0,
        200
    );
    p.answer(id, "member", "ok");
    p.answer(id, "block", "ok");

    // The reads of a card.
    let info = || raw.get("users.info?userId=demo-leo").0;
    let roles = || raw.get("channels.roles?roomId=demo-people").0;
    for (on, how, expected) in [
        ("people", "error", (500, 500)),
        ("people", "not-found", (404, 404)),
        ("people", "refused", (400, 400)),
        ("roles", "error", (200, 500)),
    ] {
        p.answer(id, on, how);
        assert_eq!((info(), roles()), expected, "{on} {how}");
        p.answer(id, on, "ok");
    }
    assert_eq!((info(), roles()), (200, 200));
}

/// The people are in every scene with rows, and everybody who wrote in a room
/// is in it.
#[test]
fn every_scene_with_rows_has_its_people() {
    let p = Program::start();
    for scene in ["demo", "empty", "rooms", "reading", "threads", "many-rooms"] {
        let (id, url) = p.server(scene);
        let raw = Raw::new(&url);
        assert_eq!(raw.user("demo-priya")["utcOffset"], 5.5, "{scene}");
        assert_eq!(raw.get("users.info?username=nils").0, 400, "{scene}");
        if scene == "empty" {
            p.room(id, "do=add&name=first");
            let first = json!({"tomas": ["owner"]});
            assert_eq!(raw.roles("demo-first"), first);
            assert_eq!(raw.members("demo-first").len(), 6);
            continue;
        }
        let rooms = list(&raw.ok("rooms.get")["update"]);
        for room in rooms.iter().take(20) {
            let rid = room["_id"].as_str().unwrap();
            let members = if room["t"] == "d" {
                usernames(&raw.ok(&format!("im.members?roomId={rid}")))
            } else {
                raw.members(rid)
            };
            assert_eq!(room["usersCount"], members.len(), "{scene} {rid}");
            for m in raw.messages(rid) {
                let from = m["u"]["username"].as_str().unwrap().to_owned();
                assert!(members.contains(&from), "{scene} {rid} {from}");
            }
        }
        let rid = rooms[0]["_id"].as_str().unwrap();
        assert_eq!(raw.ignore(rid, "demo-tomas", "true").0, 200, "{scene}");
        raw.refused("rooms.muteUser", &of(rid, "tomas"));
        let report = json!({"userId": "demo-leo", "description": "x"});
        raw.done("moderation.reportUser", &report);
        assert_eq!(p.listed(id, "reports").len(), 1);
    }
}

#[test]
fn the_controls_of_people_refuse_what_cannot_be() {
    let p = Program::start();
    let (id, _) = p.server("people");
    for value in ["", "8", "8.x", "8..1", "new"] {
        let path = format!("/__mock/version?id={id}&value={value}");
        assert_eq!(p.call("POST", &path).0, 400, "{value}");
    }
    let (id, _) = p.server("fixtures");
    for (method, name) in [("GET", "members"), ("GET", "reports"), ("POST", "version")] {
        let path = format!("/__mock/{name}?id={id}&value=8.5.0");
        assert_eq!(p.call(method, &path).0, 400, "{name}");
    }
}

// Through the facade.

impl App {
    fn card(&self, who: &str, rid: Option<&str>) -> Result<UserCard, FfiError> {
        let who = UserRef::Id {
            user_id: format!("demo-{who}"),
        };
        let (a, rid) = (self.account.clone(), rid.map(str::to_owned));
        on_app(async move { a.user_card(who, rid).await })
    }

    fn act(&self, room: &Arc<Room>, who: &str, action: MemberAction) -> Result<(), FfiError> {
        let (room, id, name) = (room.clone(), format!("demo-{who}"), who.to_owned());
        on_app(async move { room.member_action(id, name, action).await })
    }

    fn block(&self, who: &str, rid: Option<&str>, on: bool) -> Result<BlockOutcome, FfiError> {
        let (a, rid) = (self.account.clone(), rid.map(str::to_owned));
        let (id, name) = (format!("demo-{who}"), who.to_owned());
        on_app(async move { a.block_person(id, name, rid, on).await })
    }
}

const BLOCKED: BlockOutcome = BlockOutcome {
    ignore: BlockIgnore::Ignored,
    failed: None,
};

#[test]
fn a_card_offers_what_may_be_done() {
    use MuteAction::{Mute, Unmute};
    use RoleAction::{NotOffered, Remove, Set};
    let p = Program::start();
    let (id, url) = p.server("people");
    let (app, _) = App::listed(&url);
    app.open(RID);
    let offer = |owner, moderator, leader, mute| MemberActions {
        owner,
        moderator,
        leader,
        mute,
        remove: true,
        ignore: IgnoreAction::Ignore,
    };
    for (who, offered) in [
        ("priya", offer(Remove, Set, Set, Mute)),
        ("ines", offer(Set, Remove, Set, Mute)),
        ("leo", offer(Set, Set, Remove, Mute)),
        ("sam", offer(Set, Set, Set, Mute)),
        ("tomas", offer(Set, Set, Set, Unmute)),
        ("nils", offer(Set, Set, Set, Mute)),
    ] {
        let card = app.card(who, Some(RID)).unwrap();
        assert_eq!(card.member, Some(offered), "{who}");
        assert!(card.can_message && card.can_report && !card.is_me);
        let direct = matches!(who, "priya" | "leo").then(|| format!("demo-dm-{who}"));
        assert_eq!(card.direct_rid, direct);
        assert_eq!(card.blocking.action, BlockAction::Block);
        assert!(card.blocking.ignores);
    }
    let maya = app.card("maya", Some(RID)).unwrap();
    assert!(maya.is_me && !maya.can_report);
    let own = MemberActions {
        mute: MuteAction::NotOffered,
        remove: false,
        ignore: IgnoreAction::NotOffered,
        ..offer(Remove, Set, Set, Mute)
    };
    assert_eq!(maya.member, Some(own));

    // A moderator's, and one of somebody without a role.
    app.open(MODERATED);
    let card = app.card("sam", Some(MODERATED)).unwrap();
    let moderator = offer(NotOffered, NotOffered, NotOffered, Mute);
    assert_eq!(card.member, Some(moderator));
    app.open("demo-member");
    let card = app.card("sam", Some("demo-member")).unwrap();
    let nobody = MemberActions {
        mute: MuteAction::NotOffered,
        remove: false,
        ..moderator
    };
    assert_eq!(card.member, Some(nobody));

    let priya = app.card("priya", Some(RID)).unwrap();
    assert_eq!(priya.status, PresenceStatus::Online);
    assert_eq!(
        priya.status_text.as_deref(),
        Some("In the workshop until five")
    );
    assert_eq!(
        priya.bio.as_deref(),
        Some("Plans the rooms.\nAsk me for a key.")
    );
    assert_eq!(priya.utc_offset_min, Some(330));
    assert_eq!(priya.room_roles, Some(vec!["owner".to_owned()]));
    let nils = app.card("nils", Some(RID)).unwrap();
    assert_eq!(
        (nils.name.as_str(), nils.bio, nils.utc_offset_min),
        ("nils", None, None)
    );
    assert!(app.card("nobody", Some(RID)).is_err());
    // The card without the roles, and no card.
    p.answer(id, "roles", "error");
    let sam = app.card("sam", Some(RID)).unwrap();
    assert_eq!(sam.room_roles, None);
    assert_eq!(sam.member.unwrap().owner, NotOffered);
    p.answer(id, "people", "error");
    assert!(app.card("sam", Some(RID)).is_err());
}

#[test]
fn the_app_changes_a_member() {
    use MemberAction as M;
    let p = Program::start();
    let (id, url) = p.server("people");
    let raw = Raw::new(&url);
    let (app, _) = App::listed(&url);
    let room = app.open(RID);
    let offered = |who: &str| app.card(who, Some(RID)).unwrap().member.unwrap();
    for (what, action, back) in [
        ("addOwner", M::SetOwner, M::RemoveOwner),
        ("addModerator", M::SetModerator, M::RemoveModerator),
        ("addLeader", M::SetLeader, M::RemoveLeader),
        ("muteUser", M::Mute, M::Unmute),
        ("ignoreUser", M::Ignore, M::Unignore),
    ] {
        let before = offered("sam");
        app.act(&room, "sam", action).unwrap();
        assert_eq!(p.acts(id).pop().unwrap(), (what.into(), "sam".into(), true));
        wait("the other offer", || offered("sam") != before);
        app.act(&room, "sam", back).unwrap();
        wait("the first offer", || offered("sam") == before);
    }
    assert!(raw.messages(RID).len() > 7);
    wait("the lines", || {
        let rows = room.snapshot().rows;
        rows.len() == raw.messages(RID).len()
    });
    app.act(&room, "sam", M::Remove).unwrap();
    assert!(!raw.members(RID).contains(&"sam".to_owned()));
    // Now it is refused, and nothing happens.
    assert!(app.act(&room, "sam", M::SetOwner).is_err());

    // In a group by the other names, and the last owner stays.
    let group = app.open(GROUP);
    assert!(app.act(&group, "maya", M::RemoveOwner).is_err());
    app.act(&group, "tomas", M::SetOwner).unwrap();
    app.act(&group, "maya", M::RemoveOwner).unwrap();
    let none = |who: &str| app.card(who, Some(GROUP)).unwrap().member;
    wait("the lost permission", || none("maya").is_none());
    assert_eq!(p.count(id, "/api/v1/groups.removeOwner"), 2);
    let keys = app.open(MODERATED);
    assert!(app.act(&keys, "priya", M::Remove).is_err());
    let crew = app.open("demo-crew");
    app.act(&crew, "leo", M::Remove).unwrap();
    assert_eq!(p.acts(id).pop().unwrap().0, "removeMember");
    assert_eq!(raw.members("demo-crew"), ["maya", "sam"]);
}

#[test]
fn the_app_blocks_a_person_and_every_half_can_fail() {
    let p = Program::start();
    let (id, url) = p.server("people");
    let raw = Raw::new(&url);
    let (app, _) = App::listed(&url);
    app.open(RID);
    let blocking = |who: &str| app.card(who, Some(RID)).unwrap().blocking.action;
    let steps = |from: usize| {
        let all = p.acts(id).split_off(from);
        all.into_iter()
            .map(|(what, _, done)| (what, done))
            .collect::<Vec<_>>()
    };
    let step = |what: &str, done: bool| (what.to_owned(), done);

    // One with a direct message, and one without.
    assert_eq!(app.block("leo", Some(RID), true).unwrap(), BLOCKED);
    assert_eq!(
        steps(0),
        [step("ignoreUser", true), step("blockUser", true)]
    );
    assert_eq!(blocking("leo"), BlockAction::Unblock);
    app.wait_row("the blocked room", "demo-dm-leo", |_| true);
    assert_eq!(raw.sub("demo-dm-leo")["blocker"], true);
    assert_eq!(raw.sub(RID)["ignored"], json!(["demo-leo"]));
    app.block("leo", None, false).unwrap();
    assert_eq!(blocking("leo"), BlockAction::Block);
    let from = p.acts(id).len();
    assert_eq!(app.block("sam", Some(RID), true).unwrap(), BLOCKED);
    // The room made for it is empty, so it is hidden.
    let whole = ["ignoreUser", "create", "blockUser", "hide"].map(|what| step(what, true));
    assert_eq!(steps(from), whole);
    let sub = raw.sub("demo-dm-sam");
    assert_eq!(
        (&sub["blocker"], &sub["open"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(blocking("sam"), BlockAction::Unblock);

    // The second half fails: the person is ignored, the room made and listed.
    p.answer(id, "block", "error");
    let from = p.acts(id).len();
    let half = app.block("ines", Some(RID), true).unwrap();
    assert_eq!(half.ignore, BlockIgnore::Ignored);
    assert!(half.failed.is_some());
    let expected = [
        step("ignoreUser", true),
        step("create", true),
        step("blockUser", false),
    ];
    assert_eq!(steps(from), expected);
    assert_eq!(raw.sub("demo-dm-ines")["open"], true);
    assert_eq!(blocking("ines"), BlockAction::Block);
    p.answer(id, "block", "ok");
    // Again it does the rest, in the same room.
    let from = p.acts(id).len();
    app.block("ines", Some(RID), true).unwrap();
    assert_eq!(steps(from), [step("blockUser", true), step("hide", true)]);
    assert_eq!(raw.sub("demo-dm-ines")["blocker"], true);

    // The first fails, and the second goes on.
    p.answer(id, "ignore", "refused");
    let half = app.block("tomas", Some(RID), true).unwrap();
    assert_eq!((half.ignore, half.failed), (BlockIgnore::Refused, None));
    p.answer(id, "ignore", "ok");
    assert_eq!(raw.sub("demo-dm-tomas")["blocker"], true);
    // No room can be made: nobody is blocked.
    p.answer(id, "create", "error");
    let half = app.block("nils", Some(RID), true).unwrap();
    assert!(half.failed.is_some());
    assert_eq!(raw.sub("demo-dm-nils"), Value::Null);
}

#[test]
fn an_older_server_blocks_by_the_method() {
    let p = Program::start();
    let (id, url) = p.server("people");
    p.ok("POST", &format!("/__mock/version?id={id}&value=8.5.0"));
    let raw = Raw::new(&url);
    let (app, _) = App::listed(&url);
    app.open(RID);
    for on in [true, false] {
        app.block("leo", None, on).unwrap();
        assert_eq!(raw.sub("demo-dm-leo")["blocker"] == true, on);
    }
    let what: Vec<_> = p.acts(id).into_iter().map(|(what, ..)| what).collect();
    assert_eq!(what, ["blockUser", "unblockUser"]);
    assert_eq!(p.count(id, "/api/v1/im.blockUser"), 0);
    assert_eq!(p.count(id, "/api/v1/method.call/blockUser"), 1);
}

#[test]
fn the_app_writes_to_a_person_and_reports() {
    let p = Program::start();
    let (id, url) = p.server("people");
    let (app, _) = App::listed(&url);
    let room = app.open(RID);
    let username = "nils".to_owned();
    let direct = app.target(RoomTarget::User { username }).unwrap();
    assert_eq!(direct.rid(), "demo-dm-nils");
    wait("the room", || direct.snapshot().first_page_loaded);
    app.wait_row("the new room", "demo-dm-nils", |r| r.name == "nils");

    let message = |words: &str| {
        let (room, words) = (room.clone(), words.to_owned());
        on_app(async move { room.report_message(format!("{RID}-sam"), words).await })
    };
    message("It is unkind").unwrap();
    let author = room.clone();
    on_app(async move {
        author
            .report_author(format!("{RID}-sam"), "Twice".into())
            .await
    })
    .unwrap();
    let user = |words: &str| {
        let (a, words) = (app.account.clone(), words.to_owned());
        on_app(async move { a.report_user("demo-leo".into(), words).await })
    };
    user("Loud").unwrap();
    for how in ["refused", "error", "lost", "cut", "limit"] {
        p.answer(id, "report", how);
        let end = message("Again").unwrap_err();
        let expected = match how {
            "refused" => matches!(end, FfiError::Refused { .. }),
            "error" => matches!(end, FfiError::Server { .. }),
            "limit" => matches!(end, FfiError::RateLimited { .. }),
            _ => matches!(end, FfiError::Network { .. }),
        };
        assert!(expected, "{how}: {end:?}");
        p.answer(id, "report", "ok");
    }
    let all = p.listed(id, "reports");
    let of = |r: &Value| {
        let about = if r["what"] == "user" { "user" } else { "id" };
        let about = r[about].as_str().unwrap().to_owned();
        (about, r["length"].as_u64().unwrap(), r["done"] == true)
    };
    let all: Vec<_> = all.iter().map(of).collect();
    let sam = format!("{RID}-sam");
    let expected = [
        (sam.clone(), 12, true),
        ("demo-sam".to_owned(), 5, true),
        ("demo-leo".to_owned(), 4, true),
    ];
    assert_eq!(all[..3], expected);
    // Lost, it is with the server all the same.
    let done: Vec<_> = all[3..].iter().map(|(.., done)| *done).collect();
    assert_eq!(done, [false, false, true, false, false]);
}
