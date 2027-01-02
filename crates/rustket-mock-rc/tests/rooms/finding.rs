//! People and rooms that the account does not hold: both autocompletes,
//! `spotlight`, the directory, a taken name, their answers on command, and the
//! scene `find` through the facade.

use rustket_ffi::{
    Abilities, DirectoryKind, DirectoryPage, DirectoryQuery, DirectoryRowKind, DirectorySort,
    FindResults, NameCheck, Room, Suggestions,
};

use super::joining::unknown;
use super::people::bare;
use super::reading::{Raw, list};
use super::*;

const LONG: &str = "Barnaby Octavian Featherstone-Applewhite of Lower Willowbrook";

pub fn encoded(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

/// The values of `key`, `none` where there is none.
pub fn all(rows: &[Value], key: &str) -> Vec<String> {
    let text = |v: &Value| v[key].as_str().unwrap_or("none").to_owned();
    rows.iter().map(text).collect()
}

/// What a schema says of a query.
pub fn unfit(what: &str) -> [Value; 3] {
    [json!(what), json!("error-invalid-params"), Value::Null]
}

pub fn missing(name: &str) -> [Value; 3] {
    unfit(&format!("must have required property '{name}'"))
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object().unwrap().keys().map(String::as_str).collect()
}

impl Raw {
    /// The user names that `users.autocomplete` has for the selector.
    fn suggested(&self, selector: &Value) -> Vec<String> {
        all(&self.people(selector), "username")
    }

    fn people(&self, selector: &Value) -> Vec<Value> {
        let path = format!(
            "users.autocomplete?selector={}",
            encoded(&selector.to_string())
        );
        list(&self.ok(&path)["items"])
    }

    fn own_rooms(&self, name: &str) -> Vec<Value> {
        let selector = encoded(&json!({"name": name}).to_string());
        let path = format!("rooms.autocomplete.channelAndPrivate?selector={selector}");
        list(&self.ok(&path)["items"])
    }

    /// The people and the rooms.
    fn spotlight(&self, query: &str) -> [Vec<Value>; 2] {
        let found = self.ok(&format!("spotlight?query={}", encoded(query)));
        [list(&found["users"]), list(&found["rooms"])]
    }

    fn spotted(&self, query: &str) -> [Vec<String>; 2] {
        let [people, rooms] = self.spotlight(query);
        [all(&people, "username"), all(&rooms, "name")]
    }

    fn directory(&self, query: &str) -> Value {
        self.ok(&format!("directory?{query}"))
    }

    pub fn not_read(&self, path: &str) -> [Value; 3] {
        let (status, answer) = self.get(path);
        assert_eq!((status, &answer["success"]), (400, &json!(false)), "{path}");
        ["error", "errorType", "details"].map(|key| answer[key].clone())
    }
}

#[test]
fn people_are_suggested_partners_first() {
    let p = Program::start();
    let raw = Raw::new(&p.server("find").1);
    // Leo and Priya have a direct message with Maya; the others go by their
    // user names, and Edwin's account is off.
    let everybody = [
        "leo", "priya", "barnaby", "gardenia", "ines", "maya", "nils", "otto",
    ];
    let expected = [&everybody[..], &["sam", "tomas"]].concat();
    assert_eq!(raw.suggested(&json!({"term": ""})), expected, "ten in all");

    // By a part of either name, whatever the case; a partner by the bio too.
    assert_eq!(raw.suggested(&json!({"term": "GARD"})), ["gardenia"]);
    assert_eq!(raw.suggested(&json!({"term": "lindq"})), ["otto"]);
    assert_eq!(raw.suggested(&json!({"term": "wren"})), ["wren"]);
    assert_eq!(raw.suggested(&json!({"term": "benches"})), ["leo"]);
    assert_eq!(raw.suggested(&json!({"term": "store room"})), [""; 0]);
    assert_eq!(raw.suggested(&json!({"term": "edwin"})), [""; 0]);

    let without = json!({"term": "", "exceptions": ["leo", "otto"]});
    let found = raw.suggested(&without);
    assert!(!found.iter().any(|name| name == "leo" || name == "otto"));
    assert!(
        found.contains(&"wren".to_owned()),
        "there is room for one more"
    );
    for (conditions, expected) in [
        (json!({"username": {"$ne": "otto"}}), 0),
        (json!({"name": {"$exists": true}, "status": "offline"}), 1),
        (json!({"$and": [{"name": {"$exists": false}}]}), 0),
    ] {
        let selector = json!({"term": "otto", "conditions": conditions});
        assert_eq!(raw.suggested(&selector).len(), expected, "{conditions}");
    }

    let found = raw.people(&json!({"term": "wren"})).remove(0);
    assert_eq!(
        found,
        json!({"_id": "demo-wren", "username": "wren", "status": "offline"})
    );
    let partner = raw.people(&json!({"term": "priya"})).remove(0);
    assert_eq!(partner["status"], "online");
    assert_eq!(partner["statusText"], "In the workshop until five");

    for conditions in [
        json!({"emails": "x"}),
        json!({"username": {"$regex": "x"}}),
        json!({"$or": []}),
        json!("x"),
    ] {
        let selector = json!({"term": "", "conditions": conditions}).to_string();
        let path = format!("users.autocomplete?selector={}", encoded(&selector));
        assert_eq!(raw.get(&path), (400, json!({"success": false})));
    }
    assert_eq!(raw.suggested(&json!({})), expected, "no term is any");
    assert_eq!(raw.not_read("users.autocomplete"), missing("selector"));
    raw.not_read("users.autocomplete?selector=otto");

    // Among partners the one with the most direct messages goes first; a room
    // of another kind does not count.
    raw.done("im.create", &json!({"usernames": "priya,otto"}));
    let found = raw.suggested(&json!({"term": ""}));
    assert_eq!(found[..3], ["priya", "leo", "otto"]);

    // Where nobody has `view-outside-room`: who shares a room, and only they.
    let raw = Raw::new(&p.server("people").1);
    assert_eq!(raw.suggested(&json!({"term": "nils"})), ["nils"]);
    let found = raw.suggested(&json!({"term": ""}));
    assert_eq!(found[..2], ["leo", "priya"]);
    assert!(!found.contains(&"maya".to_owned()));
}

#[test]
fn own_rooms_are_suggested_by_how_they_begin() {
    let p = Program::start();
    let raw = Raw::new(&p.server("find").1);
    let names = |text: &str| all(&raw.own_rooms(text), "name");
    assert_eq!(
        names("GARD"),
        ["garden", "garden-tools"],
        "a hidden one too"
    );
    assert_eq!(names("tools"), [""; 0], "not from the middle");
    assert_eq!(names("harvest"), [""; 0], "an archived one");
    assert_eq!(names("greenhouse"), [""; 0], "not joined");
    assert_eq!(names("office"), ["office-keys"], "a private one");
    assert_eq!(names("leo"), [""; 0], "no direct message");
    let first = names("");
    assert_eq!(first.len(), 10);
    // By their bytes: a capital goes before the small letters.
    assert_eq!(first[0], "Crew");
    assert!(first.is_sorted());
    assert_eq!(
        raw.own_rooms("garden-t"),
        [
            json!({"_id": "demo-garden-tools", "t": "c", "name": "garden-tools",
                "fname": "garden-tools", "encrypted": false})
        ]
    );
    // No discussion, by neither name.
    raw.done("rooms.join", &json!({"roomId": "demo-benches"}));
    for text in ["Where", "Wm4R"] {
        assert_eq!(names(text), [""; 0], "{text}");
    }
    assert_eq!(all(&raw.own_rooms(""), "name"), first);
    let path = "rooms.autocomplete.channelAndPrivate";
    assert_eq!(
        all(
            &list(&raw.ok(&format!("{path}?selector=%7B%7D"))["items"]),
            "name"
        ),
        first
    );
    assert_eq!(raw.not_read(path), missing("selector"));
}

#[test]
fn spotlight_has_people_and_the_channels_outside() {
    let p = Program::start();
    let (_, url) = p.server("find");
    let raw = Raw::new(&url);
    // One text, of a person, of rooms the user has and of one she has not.
    let none: [&str; 0] = [];
    assert_eq!(raw.spotted("garden")[0], ["gardenia"]);
    assert_eq!(raw.spotted("garden")[1], ["garden-party"]);
    assert_eq!(
        raw.spotted("#garden-"),
        [vec![], vec!["garden-party".to_owned()]]
    );
    assert_eq!(
        raw.spotted("@garden"),
        [vec!["gardenia".to_owned()], vec![]]
    );

    // Five of each.
    let plots = ["plot-01", "plot-02", "plot-03", "plot-04", "plot-05"];
    assert_eq!(raw.spotted("#plot")[1], plots);
    // By the name with `UI_Use_Real_Name`; who has none goes first.
    let found = raw.spotted("@")[0].clone();
    assert_eq!(found, ["nils", "wren", "barnaby", "gardenia", "ines"]);
    // By the bio too, and the one with exactly this user name first.
    assert_eq!(raw.spotted("@workshop")[0], none);
    assert_eq!(raw.spotted("@store room")[0], ["tomas"]);
    assert_eq!(raw.spotted("@SAM")[0], ["sam"]);
    // Somebody who is off: only by the whole user name.
    assert_eq!(raw.spotted("@edwi")[0], none);
    assert_eq!(raw.spotted("@Edwin")[0], ["edwin"]);

    for (text, names) in [
        ("benches", vec!["Wm4RzKc8TnYp2LxQd"]),
        ("orch", vec!["Orchard"]),
        ("pond", vec!["pond"]),
        ("ladders", vec![]),
        ("safe", vec![]),
        ("harvest", vec![]),
        ("garden-tools", vec![]),
        (" green ", vec!["greenhouse"]),
    ] {
        assert_eq!(raw.spotted(&format!("#{text}"))[1], names, "{text}");
    }

    let [people, rooms] = raw.spotlight("greenhouse");
    assert_eq!(people, [Value::Null; 0]);
    let fields = [
        "_id",
        "fname",
        "joinCodeRequired",
        "lastMessage",
        "name",
        "t",
    ];
    assert_eq!(keys(&rooms[0]), fields);
    assert_eq!(rooms[0]["joinCodeRequired"], true);
    let orchard = &raw.spotlight("#orch")[1][0];
    assert_eq!(orchard["teamMain"], true);
    assert_eq!(raw.spotlight("#benches")[1][0]["prid"], "demo-garden-party");
    let [people, _] = raw.spotlight("@barnaby");
    assert_eq!(
        people,
        [
            json!({"_id": "demo-barnaby", "username": "barnaby", "name": LONG,
                "status": "offline", "outside": true})
        ]
    );
    assert_eq!(raw.not_read("spotlight"), missing("query"));
    raw.not_read("spotlight?query=x&rid=demo-garden");

    // Without the permissions no room, and only partners.
    let raw = Raw::new(&p.server("people").1);
    assert_eq!(raw.spotted("guests")[1], none);
    assert_eq!(raw.spotted("")[0], ["leo", "priya"]);
    assert_eq!(raw.spotlight("leo")[0][0]["outside"], true);
}

#[test]
fn the_directory_has_channels_teams_and_people() {
    let p = Program::start();
    let raw = Raw::new(&p.server("find").1);
    let page =
        raw.directory("type=channels&text=plot&count=25&offset=50&sort=%7B%22name%22%3A1%7D");
    assert_eq!(all(&list(&page["result"]), "name")[0], "plot-51");
    let rest = [&page["count"], &page["offset"], &page["total"]].map(|v| v.as_u64().unwrap());
    assert_eq!(rest, [10, 50, 60]);

    let sorted = |query: &str, key: &str| {
        let sort = encoded(query);
        let page = raw.directory(&format!("count=100&type=channels&sort={sort}"));
        all(&list(&page["result"]), key)
    };
    let names = sorted(r#"{"name":1}"#, "name");
    assert!(names.is_sorted());
    for (name, there) in [
        ("garden", true),
        ("garden-tools", true),
        ("harvest", true),
        ("office-keys", true),
        ("greenhouse", true),
        ("pond", true),
        ("ladders", true),
        ("Orchard", false),
        ("Crew", false),
        ("safe-keys", false),
        ("leads", false),
        ("Wm4RzKc8TnYp2LxQd", false),
    ] {
        assert_eq!(names.iter().any(|n| n == name), there, "{name}");
    }
    // The last first when nobody says an order.
    let first = list(&raw.directory("")["result"]);
    assert_eq!(first.len(), 50);
    let mut reverse = names.clone();
    reverse.reverse();
    assert_eq!(all(&first, "name"), reverse[..50]);
    let by_last = list(&raw.directory("count=3&sort=%7B%22lastMessage%22%3A-1%7D")["result"]);
    let times = all(
        &by_last
            .iter()
            .map(|r| r["lastMessage"].clone())
            .collect::<Vec<_>>(),
        "ts",
    );
    assert!(times.iter().rev().is_sorted() && times[0].starts_with("2026-12-21T1"));
    let by_size = list(&raw.directory("text=plot&sort=%7B%22usersCount%22%3A-1%7D")["result"]);
    let sizes: Vec<_> = by_size
        .iter()
        .map(|r| r["usersCount"].as_u64().unwrap())
        .collect();
    assert!(sizes.iter().rev().is_sorted() && sizes[0] == 5);

    let ladders = list(&raw.directory("text=LADDERS")["result"]).remove(0);
    assert_eq!(ladders["belongsTo"], "Orchard");
    let pond = list(&raw.directory("text=pond")["result"]).remove(0);
    assert_eq!(pond["archived"], true);
    let gated = list(&raw.directory("text=greenhouse")["result"]).remove(0);
    let fields = [
        "_id",
        "default",
        "fname",
        "lastMessage",
        "name",
        "t",
        "ts",
        "usersCount",
    ];
    assert_eq!(keys(&gated), fields);

    let teams = list(&raw.directory("type=teams&sort=%7B%22name%22%3A1%7D")["result"]);
    assert_eq!(all(&teams, "name"), ["Crew", "Orchard"]);
    let counts = [&teams[0]["roomsCount"], &teams[1]["roomsCount"]];
    assert_eq!(counts, [&json!(0), &json!(1)]);
    assert_eq!(teams[1]["teamMain"], true);

    let people = raw.directory("type=users&workspace=local&sort=%7B%22username%22%3A1%7D");
    let found = list(&people["result"]);
    let expected = [
        "barnaby", "gardenia", "ines", "leo", "maya", "nils", "otto", "priya", "sam", "tomas",
        "wren",
    ];
    assert_eq!(all(&found, "username"), expected);
    assert_eq!(people["total"], 11);
    assert_eq!(keys(&found[0]), ["_id", "createdAt", "name", "username"]);
    let made = list(&raw.directory("type=users&sort=%7B%22createdAt%22%3A1%7D")["result"]);
    assert_eq!(all(&made, "username")[0], "maya");
    assert!(all(&made, "createdAt").is_sorted());
    let text = raw.directory("type=users&text=workshop");
    assert_eq!(text["total"], 0);
    assert_eq!(raw.directory("type=users&workspace=external")["total"], 0);

    let verify = bare("Please verify the parameters");
    for query in [
        "type=rooms",
        "type=users&sort=%7B%22lastMessage%22%3A1%7D",
        "type=channels&sort=%7B%22username%22%3A1%7D",
    ] {
        assert_eq!(
            raw.not_read(&format!("directory?{query}")),
            verify,
            "{query}"
        );
    }
    let two = encoded(r#"{"name":1,"createdAt":1}"#);
    let error = "This method support only one \"sort\" parameter";
    assert_eq!(raw.not_read(&format!("directory?sort={two}")), bare(error));
    let wrong = raw.not_read("directory?sort=name");
    let text = "Invalid sort parameter provided: \"name\" [error-invalid-sort]";
    let details = json!({"helperMethod": "parseJsonQuery"});
    assert_eq!(wrong, [json!(text), json!("error-invalid-sort"), details]);
    for name in ["offset", "count"] {
        let wrong = raw.not_read(&format!("directory?{name}=x"));
        assert_eq!(wrong, unfit("must be number"));
    }
    for (query, expected) in [
        ("count=-5&offset=-1", [10, -1]),
        ("count=0", [10, 0]),
        ("count=&offset=", [50, 0]),
        ("count=1.5", [1, 0]),
    ] {
        let page = raw.directory(query);
        let of = ["count", "offset"].map(|key| page[key].as_i64().unwrap());
        assert_eq!(of, expected, "{query}");
        assert_eq!(page["result"][0]["name"], reverse[0], "{query}");
    }

    // Teams need no permission, the others do.
    let raw = Raw::new(&p.server("people").1);
    assert_eq!(raw.not_read("directory?type=channels"), verify);
    assert_eq!(raw.not_read("directory?type=users"), verify);
    let teams = list(&raw.directory("type=teams")["result"]);
    assert_eq!(all(&teams, "name"), ["Crew"]);
}

#[test]
fn a_name_is_taken_by_any_room() {
    let p = Program::start();
    let raw = Raw::new(&p.server("find").1);
    let taken = |name: &str| {
        let answer = raw.ok(&format!("rooms.nameExists?roomName={}", encoded(name)));
        answer["exists"] == true
    };
    for (name, expected) in [
        ("garden", true),
        ("safe-keys", true),
        ("pond", true),
        ("harvest", true),
        ("Garden", false),
        ("gard", false),
        ("", false),
    ] {
        assert_eq!(taken(name), expected, "{name}");
    }
    assert_eq!(raw.not_read("rooms.nameExists"), missing("roomName"));
}

#[test]
fn the_searches_answer_on_command() {
    let p = Program::start();
    let (id, url) = p.server("find");
    let raw = Raw::new(&url);
    let suggest = encoded(r#"{"term":"otto"}"#);
    let own = encoded(r#"{"name":"garden"}"#);
    let asks = [
        ("suggest", format!("users.autocomplete?selector={suggest}")),
        (
            "suggest",
            format!("rooms.autocomplete.channelAndPrivate?selector={own}"),
        ),
        ("find", "spotlight?query=garden".to_owned()),
        ("directory", "directory?type=teams".to_owned()),
        ("name", "rooms.nameExists?roomName=garden".to_owned()),
    ];
    let who = raw.who.clone();
    let ask = move |path: &str| {
        let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
        http(&url, "GET", &format!("/api/v1/{path}"), &headers, "").map(|(status, _)| status)
    };
    for (on, path) in &asks {
        for (how, status) in [
            ("cut", None),
            ("not-found", Some(404)),
            ("error", Some(500)),
        ] {
            p.answer(id, on, how);
            assert_eq!(ask(path), status, "{on} {how}");
        }
        p.answer(id, on, "limit");
        assert_eq!([ask(path), ask(path)], [Some(429), Some(200)], "{on}");
        p.answer(id, on, "hold");
        let before = p.count(id, &format!("/api/v1/{}", path.split('?').next().unwrap()));
        let held = {
            let (ask, path) = (ask.clone(), path.clone());
            std::thread::spawn(move || ask(&path))
        };
        wait("the request", || {
            p.count(id, &format!("/api/v1/{}", path.split('?').next().unwrap())) > before
        });
        assert!(!held.is_finished(), "{on}");
        // The others answer meanwhile.
        for (_, other) in asks.iter().filter(|(other, _)| other != on) {
            assert_eq!(ask(other), Some(200), "{on} {other}");
        }
        p.answer(id, on, "ok");
        assert_eq!(join(held), Some(200), "{on}");
        for how in ["lost", "refused"] {
            let path = format!("/__mock/answer?id={id}&on={on}&how={how}");
            assert_eq!(p.call("POST", &path).0, 400, "{on} {how}");
        }
    }
}

#[test]
fn the_rooms_and_people_of_find_are_as_the_tables_say() {
    let p = Program::start();
    let raw = Raw::new(&p.server("find").1);
    let permissions = list(&raw.ok("permissions.listAll")["update"]);
    let may = |id: &str| {
        let hit = permissions.iter().find(|one| one["_id"] == id).unwrap();
        list(&hit["roles"]).contains(&json!("user"))
    };
    for id in [
        "create-c",
        "create-p",
        "create-d",
        "view-c-room",
        "view-d-room",
        "view-outside-room",
        "preview-c-room",
        "mention-all",
        "mention-here",
    ] {
        assert!(may(id), "{id}");
    }
    assert!(!may("view-joined-room") && !may("join-without-join-code"));

    for (rid, open) in [
        ("demo-garden", json!(true)),
        ("demo-garden-tools", json!(false)),
        ("demo-harvest", json!(false)),
        ("demo-garden-party", Value::Null),
        ("demo-plot-60", Value::Null),
    ] {
        assert_eq!(raw.sub(rid)["open"], open, "{rid}");
    }
    assert_eq!(raw.info("demo-harvest")["archived"], true);
    assert_eq!(raw.messages("demo-garden-party").len(), 12);
    assert_eq!(raw.get("rooms.info?roomId=demo-safe").0, 400);
    assert_eq!(raw.info("demo-coast")["name"].as_str().unwrap().len(), 109);
    assert_eq!(LONG.len(), 61);
    let gated = raw.info("demo-greenhouse");
    assert_eq!(gated["joinCodeRequired"], true);
    assert!(gated.get("joinCode").is_none());

    // None of the new people is in a room of Maya's.
    let new = ["gardenia", "barnaby", "otto", "wren", "edwin"];
    for room in list(&raw.ok("rooms.get")["update"]) {
        let rid = room["_id"].as_str().unwrap();
        if room["t"] != "d" {
            let members = raw.members(rid);
            assert!(!members.iter().any(|m| new.contains(&&**m)), "{rid}");
        }
    }
}

impl App {
    fn find(&self, text: &str) -> Result<FindResults, FfiError> {
        let (a, text) = (self.account.clone(), text.to_owned());
        on_app(async move { a.find(text).await })
    }

    fn page(
        &self,
        kind: DirectoryKind,
        text: &str,
        offset: u64,
    ) -> Result<DirectoryPage, FfiError> {
        let (a, text) = (self.account.clone(), text.to_owned());
        let query = DirectoryQuery {
            kind,
            text,
            sort: DirectorySort::Name,
            ascending: true,
            offset,
        };
        on_app(async move { a.directory(query).await })
    }

    fn name(&self, name: &str) -> Result<NameCheck, FfiError> {
        let (a, name) = (self.account.clone(), name.to_owned());
        on_app(async move { a.check_room_name(name).await })
    }
}

fn suggest(room: &Arc<Room>, text: &str, ask_server: bool) -> Suggestions {
    let cursor = u32::try_from(text.len()).unwrap();
    let (room, text) = (room.clone(), text.to_owned());
    on_app(async move { room.suggest(text, cursor, ask_server).await })
        .unwrap()
        .unwrap()
}

#[test]
fn the_app_finds_what_the_account_does_not_hold() {
    let p = Program::start();
    let (id, url) = p.server("find");
    let (app, _) = App::listed(&url);
    let Abilities {
        create_channel,
        create_private,
        create_direct,
        directory_rooms,
        directory_people,
        ..
    } = app.account.state().abilities;
    assert_eq!(
        [
            create_channel,
            create_private,
            create_direct,
            directory_rooms,
            directory_people
        ],
        [true; 5]
    );

    let found = app.find("garden").unwrap();
    assert!(found.complete);
    let room = |rid: &str| found.rooms.iter().find(|r| r.rid == rid).unwrap();
    let marks = |rid: &str| (room(rid).joined, room(rid).hidden);
    assert_eq!(marks("demo-garden"), (true, false));
    assert_eq!(marks("demo-garden-tools"), (true, true));
    assert_eq!(marks("demo-garden-party"), (false, false));
    let gardenia = &found.people[0];
    assert_eq!(gardenia.user.username, "gardenia");
    assert_eq!(gardenia.direct_rid, None);

    // Nobody is offered twice: Leo's direct message is a room.
    let found = app.find("leo").unwrap();
    assert!(found.people.iter().all(|one| one.user.username != "leo"));
    assert!(found.rooms.iter().any(|one| one.rid == "demo-dm-leo"));
    assert!(app.find("safe-keys").unwrap().rooms.is_empty());
    // The app's own search goes by letters in their order.
    let found = app.find("#plot").unwrap();
    let rooms: Vec<_> = found.rooms.iter().map(|one| &*one.rid).collect();
    assert_eq!(rooms[..2], ["demo-secret", "demo-plot-01"]);

    p.answer(id, "find", "limit");
    let found = app.find("orchard").unwrap();
    assert!(!found.complete && found.rooms.is_empty());
    let wait_ms = found.retry_after_ms.unwrap();
    assert!(wait_ms <= 2_000, "{wait_ms}");

    assert_eq!(app.name("pond"), Ok(NameCheck::Taken));
    assert_eq!(app.name("meadow"), Ok(NameCheck::Ok));
    assert_eq!(app.name("two words"), Ok(NameCheck::Invalid));
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_suggests_people_and_rooms_of_the_server() {
    let p = Program::start();
    let (id, url) = p.server("find");
    let (app, _) = App::listed(&url);
    let room = app.open("demo-garden");
    let inserts = |text: &str, ask: bool| -> Vec<String> {
        let all = suggest(&room, text, ask).items;
        all.into_iter().map(|one| one.insert).collect()
    };
    assert_eq!(inserts("@otto", false), [""; 0]);
    assert_eq!(inserts("@al", true), ["@all"]);
    assert_eq!(inserts("@here", true), ["@here"]);
    assert_eq!(inserts("@otto", true), ["@otto"]);
    assert_eq!(inserts("Ask in #garden-t", true), ["#garden-tools"]);
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_reads_the_directory_to_its_end() {
    let p = Program::start();
    let (id, url) = p.server("find");
    let (app, _) = App::listed(&url);
    let mut names = vec![];
    let mut sizes = vec![];
    let mut next = Some(0);
    while let Some(offset) = next {
        let page = app.page(DirectoryKind::Channels, "plot", offset).unwrap();
        assert_eq!((page.offset, page.total), (offset, 60));
        sizes.push(page.rows.len());
        names.extend(page.rows.into_iter().map(|row| row.name));
        next = page.next_offset;
    }
    assert_eq!(sizes, [25, 25, 10]);
    let expected: Vec<_> = (1..=60).map(|n| format!("plot-{n:02}")).collect();
    assert_eq!(names, expected);

    let people = app.page(DirectoryKind::People, "", 0).unwrap();
    assert_eq!((people.total, people.next_offset), (11, None));
    let long = people.rows.iter().find(|row| row.title == LONG).unwrap();
    assert_eq!(long.kind, DirectoryRowKind::User);
    assert!(long.created_ms.is_some());
    let teams = app.page(DirectoryKind::Teams, "orchard", 0).unwrap();
    assert_eq!(teams.rows[0].rooms_count, Some(1));
    assert_eq!(
        teams.rows[0].kind,
        DirectoryRowKind::Team { private: false }
    );

    p.answer(id, "directory", "limit");
    let error = app.page(DirectoryKind::People, "", 0).unwrap_err();
    assert!(
        matches!(
            error,
            FfiError::RateLimited {
                retry_after_ms: Some(0..=2_000)
            }
        ),
        "{error:?}"
    );
    assert_eq!(app.page(DirectoryKind::People, "", 0).unwrap().total, 11);
}
