//! People added to a room and the links to it: what each does, what is
//! refused, the controls and the list, and the same through the facade in the
//! scene `manage`.

use rustket_ffi::{ErrorKind, InviteLink, InviteOutcome, Refusal, Room};

use super::changes::{of_message, of_room};
use super::joining::{unfit, unknown};
use super::people::{plain, thrown};
use super::reading::{Raw, ids};
use super::sending::{Socket, names};
use super::*;

pub const ALLOTMENT: &str = "demo-allotment";
pub const SHED: &str = "demo-toolshed";
pub const FOUNTAIN: &str = "demo-fountain";
pub const WINTER: &str = "demo-winter";
pub const COUNCIL: &str = "demo-council";

const CHANNEL: &str = "channels.invite";
const GROUP: &str = "groups.invite";
const LINK: &str = "findOrCreateInvite";

impl Program {
    /// A server of `manage` whose sockets hear before the answer comes.
    pub fn managed(&self) -> (u64, Raw) {
        let (id, url) = self.server("manage");
        self.echo(id, "before");
        (id, Raw::new(&url))
    }
}

fn add(rid: &str, who: &str) -> Value {
    json!({"roomId": rid, "username": who})
}

fn link(rid: &str, days: i64, uses: i64) -> Value {
    json!({"rid": rid, "days": days, "maxUses": uses})
}

fn guest(n: usize) -> String {
    format!("guest-{n:02}")
}

/// The name of the error that a call ended with.
pub fn kind_of<T>(result: Result<T, FfiError>) -> String {
    let error = result.map(|_| ()).unwrap_err();
    let text = format!("{error:?}");
    let end = text.find(' ').unwrap_or(text.len());
    text[..end].to_owned()
}

#[test]
fn the_rooms_of_manage_are_as_the_table_says() {
    let p = Program::start();
    let (_, raw) = p.managed();
    for (rid, t, role, more) in [
        (ALLOTMENT, "c", "owner", json!({"usersCount": 60})),
        (SHED, "p", "moderator", json!({"usersCount": 4})),
        (FOUNTAIN, "c", "", json!({"usersCount": 3})),
        ("demo-square", "c", "owner", json!({"default": true})),
        ("demo-rulebook", "c", "owner", json!({"ro": true})),
        (WINTER, "c", "owner", json!({"archived": true})),
        (COUNCIL, "p", "owner", json!({"teamMain": true})),
        (
            "demo-council-seeds",
            "c",
            "owner",
            json!({"teamId": "demo-council-team"}),
        ),
        ("demo-potting", "c", "owner", json!({"usersCount": 3})),
        ("demo-diary", "p", "owner", json!({"usersCount": 1})),
    ] {
        let info = raw.info(rid);
        assert_eq!(info["t"], t, "{rid}");
        for (key, value) in more.as_object().unwrap() {
            assert_eq!(info[key], *value, "{rid} {key}");
        }
        let roles = match role {
            "" => Value::Null,
            role => json!([role]),
        };
        assert_eq!(raw.sub(rid)["roles"], roles, "{rid}");
    }
    // Three pages of the app's 25, with a few who are there.
    let count = |offset| {
        let query = format!("{ALLOTMENT}&count=25&offset={offset}");
        raw.members(&query).len()
    };
    assert_eq!([0, 25, 50].map(count), [25, 25, 10]);
    let all = raw.ok(&format!(
        "rooms.membersOrderedByRole?roomId={ALLOTMENT}&count=100"
    ));
    let all = super::reading::list(&all["members"]);
    let there = all.iter().filter(|m| m["status"] == "online").count();
    assert!((3..15).contains(&there), "{there}");
    let roles = json!({"maya": ["owner"], "priya": ["owner"], "ines": ["moderator"],
                       "leo": ["leader"]});
    assert_eq!(raw.roles(ALLOTMENT), roles);
    assert_eq!(raw.info(ALLOTMENT)["muted"], json!(["tomas"]));

    // Each of the sixty guests is found.
    let mut found = vec![];
    for tens in 0..7 {
        let selector = format!("%7B%22term%22%3A%22guest-{tens}%22%7D");
        let page = raw.ok(&format!("users.autocomplete?selector={selector}"));
        found.extend(ids(&super::reading::list(&page["items"])));
    }
    assert_eq!(found.len(), 64);
}

#[test]
fn who_is_added_is_a_member() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    for (name, rid, key, t) in [
        (CHANNEL, ALLOTMENT, "channel", "au"),
        (GROUP, SHED, "group", "au"),
        (GROUP, COUNCIL, "group", "added-user-to-team"),
    ] {
        let before = raw.info(rid);
        let answer = raw.done(name, &add(rid, "guest-07"));
        let after = raw.info(rid);
        assert_eq!(answer[key], after, "{rid}");
        let count = |room: &Value| room["usersCount"].as_i64().unwrap();
        assert_eq!(count(&after), count(&before) + 1);
        assert!(
            raw.members(&format!("{rid}&count=100"))
                .contains(&"guest-07".into())
        );
        assert_eq!(raw.last_line(rid)[..2], [t, "guest-07"]);
        assert_eq!(raw.last_line(rid)[3], "maya");
        assert_eq!(names(&socket.heard()), [of_room(rid), of_message(rid, t)]);

        // Once more: the server takes it, and only the user hears why nothing
        // happened.
        raw.done(name, &add(rid, "guest-07"));
        assert_eq!(count(&raw.info(rid)), count(&after));
        let events = socket.heard();
        assert_eq!(names(&events).len(), 1);
        assert_eq!(events[0].1[0]["msg"], "`@guest-07` is already in here.");
        let name = json!({"type": "PLAIN_TEXT", "value": "@guest-07"});
        let line = json!([{"type": "INLINE_CODE", "value": name},
                          {"type": "PLAIN_TEXT", "value": " is already in here."}]);
        let md = json!([{"type": "PARAGRAPH", "value": line}]);
        assert_eq!(events[0].1[0]["md"], md);
    }
    // By the id and by the room's name.
    let body = json!({"roomName": "allotment", "userId": "demo-guest-08"});
    raw.done(CHANNEL, &body);
    let one = json!({"people": 1});
    let writes = p.writes(id);
    assert_eq!(writes[0], json!(["invite", ALLOTMENT, one, true]));
    assert_eq!(writes[1], json!(["invite", ALLOTMENT, one, false]));
    assert_eq!(writes[6], json!(["invite", ALLOTMENT, one, true]));
}

#[test]
fn adding_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let needs = |key: &str| format!("must have required property '{key}'");
    let (by_id, by_name) = (needs("roomId"), needs("roomName"));
    let any = "must match a schema in anyOf";
    let one = "must match exactly one schema in oneOf";
    let more = "must NOT have additional properties";
    let text = "must be string";
    for (name, body, said) in [
        (
            CHANNEL,
            json!({"username": "sam"}),
            vec![&*by_id, &by_name, any],
        ),
        (CHANNEL, json!({"more": 1}), vec![&by_id, &by_name, any]),
        (CHANNEL, json!({"roomId": ALLOTMENT, "more": 1}), vec![more]),
        // A channel's schema knows nobody but one person.
        (
            CHANNEL,
            json!({"roomId": ALLOTMENT, "usernames": ["sam"]}),
            vec![more],
        ),
        (
            CHANNEL,
            json!({"roomId": ALLOTMENT, "username": ["sam"]}),
            vec![text],
        ),
        (
            GROUP,
            json!({"username": "sam"}),
            vec![&by_id, &by_name, one],
        ),
        (
            GROUP,
            json!({"roomId": SHED, "more": 1}),
            vec![more, &by_name, one],
        ),
        (
            GROUP,
            json!({"roomId": SHED, "roomName": "toolshed"}),
            vec![more, more, one],
        ),
        (
            GROUP,
            json!({"roomName": ["a"], "username": "sam"}),
            vec![&by_id, text, one],
        ),
        (
            GROUP,
            json!({"roomId": SHED, "usernames": "sam"}),
            vec!["must be array", &by_name, one],
        ),
    ] {
        let refused = raw.refused(name, &body);
        assert_eq!(refused, unfit(&said.join("\n ")), "{name} {body}");
    }
    let nobody = "Please provide \"userId\" or \"username\" or \"userIds\" or \"usernames\" as \
                  param";
    let nobody = plain(nobody, "error-users-params-not-provided");
    assert_eq!(raw.refused(CHANNEL, &json!({"roomId": ALLOTMENT})), nobody);
    for more in [json!({"username": null}), json!({"usernames": []})] {
        let mut body = more.clone();
        body["roomId"] = json!(SHED);
        assert_eq!(raw.refused(GROUP, &body), nobody, "{more}");
    }

    let other = "The required \"roomId\" or \"roomName\" param provided does not match any";
    let kind = "error-room-not-found";
    for (name, rid, what) in [(CHANNEL, SHED, "channel"), (GROUP, ALLOTMENT, "group")] {
        let refused = raw.refused(name, &add(rid, "guest-01"));
        assert_eq!(refused, plain(&format!("{other} {what}"), kind));
    }
    let archived = plain(
        "The channel, winter-beds, is archived",
        "error-room-archived",
    );
    assert_eq!(raw.refused(CHANNEL, &add(WINTER, "guest-01")), archived);

    // Nobody has the name, or the account went after the search.
    for who in ["nobody", "wanda"] {
        let unknown = json!([
            "invalid-user-invite-list",
            "Cannot invite if no users are provided",
            null
        ]);
        let refused = raw.refused(CHANNEL, &add(ALLOTMENT, who));
        assert_eq!(json!(refused), unknown, "{who}");
        let text = "Cannot invite if no valid users are provided";
        let refused = raw.refused(GROUP, &add(SHED, who));
        assert_eq!(refused, plain(text, "error-empty-invite-list"), "{who}");
    }
    let method = "addUsersToRoom";
    let refused = raw.refused(CHANNEL, &add(FOUNTAIN, "guest-01"));
    assert_eq!(refused, thrown("Not allowed", "error-not-allowed", method));
    let text = "User is banned from this room";
    let refused = raw.refused(CHANNEL, &add(ALLOTMENT, "rufus"));
    assert_eq!(refused, thrown(text, "error-user-is-banned", method));
    // Elsewhere he is welcome.
    raw.done(GROUP, &add(SHED, "rufus"));
    assert_eq!(socket.heard().len(), 2);

    // The older scenes have the permission to add somebody to a room of the
    // user's, and not that to make a link.
    let raw = Raw::new(&p.server("people").1);
    raw.done(GROUP, &add("demo-alone", "sam"));
    let refused = raw.refused(CHANNEL, &add("demo-short", "sam"));
    assert_eq!(refused, thrown("Not allowed", "error-not-allowed", method));
    let refused = json!(raw.refused(LINK, &link("demo-alone", 1, 0)));
    assert_eq!(refused[1], "not_authorized");
    assert!(p.writes(id).iter().filter(|w| w[3] == true).count() == 1);
}

#[test]
fn a_link_is_made_once_for_the_same_terms() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let first = raw.done(LINK, &link(ALLOTMENT, 1, 0));
    let of = |key: &str| first[key].clone();
    assert_eq!(
        (of("rid"), of("days"), of("maxUses"), of("uses")),
        (json!(ALLOTMENT), json!(1), json!(0), json!(0))
    );
    let invite = of("_id").as_str().unwrap().to_owned();
    assert_eq!(invite.len(), 6);
    assert_eq!(first["url"], format!("{}/invite/{invite}", raw.url));
    let day = ms(of("expires").as_str().unwrap()) - ms(of("createdAt").as_str().unwrap());
    assert_eq!(day, 24 * 60 * 60 * 1000);
    assert!((ms(of("createdAt").as_str().unwrap()) - now_ms()).abs() < 600_000);
    assert_eq!(raw.done(LINK, &link(ALLOTMENT, 1, 0)), first);
    // Other terms and another room have links of their own.
    for body in [
        link(ALLOTMENT, 7, 0),
        link(ALLOTMENT, 1, 5),
        link(SHED, 1, 0),
    ] {
        assert_ne!(raw.done(LINK, &body)["_id"], first["_id"]);
    }
    assert!(raw.done(LINK, &link(ALLOTMENT, 0, 1))["expires"].is_null());

    let needs = |key: &str| unfit(&format!("must have required property '{key}'"));
    let body = json!({"rid": ALLOTMENT, "days": 1});
    assert_eq!(raw.refused(LINK, &body), needs("maxUses"));
    let text = "The field rid is required";
    let refused = raw.refused(LINK, &link("", 1, 0));
    let mut required = thrown(text, "error-the-field-is-required", LINK);
    required[2]["field"] = json!("rid");
    assert_eq!(refused, required);
    let none = json!({"rid": null, "days": 1, "maxUses": 0});
    assert_eq!(raw.refused(LINK, &none), required);
    for days in [json!(1.5), json!("x")] {
        let body = json!({"rid": ALLOTMENT, "days": days, "maxUses": 0});
        assert_eq!(raw.refused(LINK, &body), unfit("must be integer"), "{days}");
    }
    // Another type of the same terms: the same link.
    let body = json!({"rid": ALLOTMENT, "days": "1.0", "maxUses": false});
    assert_eq!(raw.done(LINK, &body), first);
    for rid in [FOUNTAIN, "nowhere", "demo-dm-priya"] {
        let refused = json!(raw.refused(LINK, &link(rid, 1, 0)));
        let missing = json!(["[not_authorized]", "not_authorized", null]);
        assert_eq!(refused, missing, "{rid}");
    }
    let text = "Invite should expire in 1, 7, 15 or 30 days, or send 0 to never expire.";
    let refused = raw.refused(LINK, &link(ALLOTMENT, 2, 0));
    assert_eq!(refused, plain(text, "invalid-number-of-days"));
    let text = "Invite should be valid for 1, 5, 10, 25, 50, 100 or infinite (0) uses.";
    let refused = raw.refused(LINK, &link(ALLOTMENT, 1, 3));
    assert_eq!(refused, plain(text, "invalid-number-of-uses"));
    let writes = p.writes(id);
    let value = json!({"days": 1, "maxUses": 0});
    assert_eq!(writes[0], json!([LINK, ALLOTMENT, value, true]));
    assert_eq!(writes.last().unwrap()[3], false);
}

pub fn invite(room: &Arc<Room>, names: Vec<String>) -> Result<InviteOutcome, FfiError> {
    let room = room.clone();
    on_app(async move { room.invite(names).await })
}

fn link_of(room: &Arc<Room>) -> Result<InviteLink, FfiError> {
    let room = room.clone();
    on_app(async move { room.invite_link().await })
}

#[test]
fn the_app_adds_fifty_people_and_goes_on_after_the_limit() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let room = app.open(ALLOTMENT);
    let mut names: Vec<_> = (1..=48).map(guest).collect();
    names.insert(3, "rufus".into());
    names.insert(9, "wanda".into());
    assert_eq!(names.len(), 50);
    // The limit meets the thirty-first request.
    let path = format!("/__mock/answer?id={id}&on=invite&how=limit&after=30");
    p.ok("POST", &path);
    let first = invite(&room, names.clone()).unwrap();
    let failed = |out: &InviteOutcome| -> Vec<_> {
        let of = out.failed.iter();
        of.map(|f| (f.username.clone(), f.refusal)).collect()
    };
    let refused = [
        ("rufus".to_owned(), Refusal::NotAllowed),
        ("wanda".to_owned(), Refusal::UnknownUser),
    ];
    assert_eq!(failed(&first), refused);
    assert_eq!(first.added.len(), 28);
    let stop = first.stopped.unwrap();
    assert!(matches!(
        stop.error.kind,
        ErrorKind::RateLimited {
            retry_after_ms: Some(ms)
        } if ms <= 2000
    ));
    assert_eq!(stop.unsure, None);
    assert_eq!(stop.not_tried, names[30..]);
    // The rest once more: the limit was for one.
    let rest = invite(&room, stop.not_tried).unwrap();
    assert_eq!((rest.added.len(), rest.stopped.is_none()), (20, true));
    assert_eq!(Raw::new(&url).info(ALLOTMENT)["usersCount"], 108);
    assert_eq!(p.writes(id).len(), 31 + 20);
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_is_told_what_became_of_an_invitation() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let raw = Raw::new(&url);
    let room = app.open(ALLOTMENT);
    let names = || vec![guest(1), guest(2)];
    let there = |who: &str| {
        let query = format!("{ALLOTMENT}&count=200");
        raw.members(&query).contains(&who.to_owned())
    };
    // The answer is lost: once it is done, once it is not.
    for (how, done) in [("cut", false), ("lost", true)] {
        p.answer(id, "invite", how);
        let stop = invite(&room, names()).unwrap().stopped.unwrap();
        assert!(matches!(stop.error.kind, ErrorKind::Network), "{how}");
        assert_eq!(stop.unsure, Some(guest(1)));
        assert_eq!(stop.not_tried, [guest(2)]);
        p.answer(id, "invite", "ok");
        assert_eq!(there("guest-01"), done, "{how}");
    }
    p.answer(id, "invite", "error");
    let stop = invite(&room, names()).unwrap().stopped.unwrap();
    assert_eq!(stop.error.kind, ErrorKind::Server);
    p.answer(id, "invite", "not-found");
    let out = invite(&room, names()).unwrap();
    assert_eq!((out.failed.len(), out.added.len()), (2, 0));
    p.answer(id, "invite", "ok");
    // In a room where nobody may be added nothing is asked.
    let asked = p.writes(id).len();
    for rid in [FOUNTAIN, "demo-dm-priya"] {
        let refused = invite(&app.open(rid), names()).map(|_| ());
        let not = FfiError::Refused {
            refusal: Refusal::NotAllowed,
        };
        assert_eq!(refused, Err(not), "{rid}");
    }
    assert_eq!(p.writes(id).len(), asked);
}

#[test]
fn the_app_gets_a_link() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let room = app.open(ALLOTMENT);
    let first = link_of(&room).unwrap();
    assert!(first.url.starts_with(&format!("{url}/invite/")));
    assert!(first.expires_ms.unwrap() > now_ms());
    assert_eq!(first.uses_left, None);
    assert!(link_of(&room).unwrap() == first);
    for (how, kind) in [
        ("cut", "Network"),
        ("lost", "Network"),
        ("error", "Server"),
        ("not-found", "Refused"),
    ] {
        p.answer(id, "invite-link", how);
        assert_eq!(kind_of(link_of(&room)), kind, "{how}");
    }
    p.answer(id, "invite-link", "limit");
    let limited = link_of(&room).map(|_| ()).unwrap_err();
    assert!(matches!(limited, FfiError::RateLimited { .. }));
    assert!(link_of(&room).unwrap() == first);
}

/// A group takes several at once, and who is unknown among them is left out.
#[test]
fn several_people_are_added_to_a_group() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let add = json!({"roomId": SHED, "usernames": ["guest-01", "nobody", "guest-02"]});
    raw.done(GROUP, &add);
    let line = [of_room(SHED), of_message(SHED, "au")];
    assert_eq!(names(&socket.heard()), [&line[..], &line[..]].concat());
    let ids = json!({"roomId": SHED, "userIds": ["demo-guest-03"], "userId": "demo-guest-04"});
    raw.done(GROUP, &ids);
    let all = raw.members(&format!("{SHED}&count=100"));
    for n in 1..=4 {
        assert!(all.contains(&guest(n)), "{n}");
    }
    let nobody = json!({"roomId": SHED, "userIds": [1]});
    assert_eq!(raw.refused(GROUP, &nobody)[1], "error-empty-invite-list");
    let writes = p.writes(id);
    assert_eq!(writes[0], json!(["invite", SHED, {"people": 3}, true]));
    assert_eq!(writes[1], json!(["invite", SHED, {"people": 2}, true]));
}
