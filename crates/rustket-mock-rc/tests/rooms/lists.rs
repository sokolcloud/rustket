//! The lists behind a room's page: the pinned, the starred and the mentioning
//! messages, the files, the discussions and a team's rooms, as the server
//! gives and refuses them, on command, and the scene `search` through the
//! facade.

use rustket_ffi::{
    DiscussionRow, FileKind, FileRow, FilesPage, FilesQuery, MessageListKind, Room, RoomsQuery,
    SearchHit, TeamChannelRow,
};

use super::files::form;
use super::finding::{all, encoded, missing, unfit};
use super::joining::unknown;
use super::people::{bare, plain};
use super::reading::{Raw, ids, list};
use super::*;

const BOARD: &str = "demo-noticeboard";
const STORE: &str = "demo-storehouse";
const TEAM: &str = "demo-guild-team";
const MARKED: [&str; 3] = [
    "chat.getPinnedMessages",
    "chat.getStarredMessages",
    "chat.getMentionedMessages",
];

/// A page as its rows, `count`, `offset` and `total`.
fn page(answer: &Value, key: &str) -> (Vec<Value>, [i64; 3]) {
    let keys: Vec<_> = answer.as_object().unwrap().keys().collect();
    let mut expected = ["count", key, "offset", "success", "total"];
    expected.sort_unstable();
    assert_eq!(keys, expected);
    let about = ["count", "offset", "total"].map(|key| answer[key].as_i64().unwrap());
    (list(&answer[key]), about)
}

impl Raw {
    /// The ends of the ids in one of the lists of a room.
    fn listed(&self, what: &str, rid: &str, more: &str) -> Vec<String> {
        let answer = self.ok(&format!("{what}?roomId={rid}{more}"));
        let rid = format!("{rid}-");
        let all = ids(&page(&answer, "messages").0);
        all.iter().map(|id| id.replace(&rid, "")).collect()
    }

    fn files(&self, kind: &str, rid: &str, more: &str) -> (Vec<Value>, [i64; 3]) {
        page(
            &self.ok(&format!("{kind}.files?roomId={rid}{more}")),
            "files",
        )
    }

    fn rooms_of(&self, more: &str) -> (Vec<Value>, [i64; 3]) {
        page(&self.ok(&format!("teams.listRooms?{more}")), "rooms")
    }
}

/// `h<n>` for each.
fn lines(all: impl Iterator<Item = usize>) -> Vec<String> {
    all.map(|n| format!("h{n:03}")).collect()
}

#[test]
fn a_rooms_marked_messages_come_in_pages() {
    let p = Program::start();
    let raw = Raw::new(&p.server("search").1);
    let both = || ["reply".to_owned(), "file".to_owned()];
    // The pinned ones come as they were written, the others newest first.
    let mut pinned = lines(1..=30);
    pinned.extend(both());
    let mut starred = both().to_vec();
    starred.extend(lines((11..=40).rev()));
    let mut mentioned = both().to_vec();
    mentioned.extend(lines((1..=40).rev().filter(|n| n % 4 != 0)));
    for (what, expected) in MARKED.into_iter().zip([pinned, starred, mentioned]) {
        assert_eq!(expected.len(), 32);
        let taken = |more: &str| raw.listed(what, BOARD, more);
        assert_eq!(taken(""), expected, "{what}");
        assert_eq!(taken("&count=25"), expected[..25], "{what}");
        assert_eq!(taken("&count=25&offset=25"), expected[25..], "{what}");
        assert_eq!(taken("&offset=32"), [""; 0], "{what}");
        let answer = raw.ok(&format!("{what}?roomId={BOARD}&count=25&offset=25"));
        assert_eq!(page(&answer, "messages").1, [7, 25, 32], "{what}");
        for rid in ["demo-recipes", "demo-forum"] {
            assert_eq!(raw.listed(what, rid, ""), [""; 0], "{what}");
        }
        // A sort counts for all but the pinned ones.
        let sort = encoded(r#"{"ts":1}"#);
        let sorted = taken(&format!("&sort={sort}"));
        assert_eq!(sorted == expected, what == MARKED[0], "{what}");
    }
}

#[test]
fn the_lists_follow_what_is_done_to_a_message() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let raw = Raw::new(&url);
    let rid = "demo-owner";
    let [pins, stars, mentions] = MARKED;
    assert_eq!(raw.listed(pins, rid, ""), ["pinned"]);
    let one = json!({"messageId": "demo-owner-own"});
    raw.done("chat.pinMessage", &one);
    assert_eq!(raw.listed(pins, rid, ""), ["own", "pinned"]);
    raw.done("chat.unPinMessage", &one);
    assert_eq!(raw.listed(pins, rid, ""), ["pinned"]);

    let before = raw.listed(stars, rid, "");
    raw.done("chat.starMessage", &one);
    let mut more = raw.listed(stars, rid, "");
    assert!(more.contains(&"own".to_owned()) && more.len() == before.len() + 1);
    raw.done("chat.unStarMessage", &one);
    more.retain(|end| end != "own");
    assert_eq!(raw.listed(stars, rid, ""), more);

    assert_eq!(raw.listed(mentions, rid, ""), [""; 0]);
    let text = encoded("look");
    p.room(
        id,
        &format!("do=message&rid={rid}&from=leo&text={text}&mention=all"),
    );
    assert_eq!(raw.listed(mentions, rid, ""), [""; 0]);
    let made = p.room(
        id,
        &format!("do=message&rid={rid}&from=leo&text={text}&mention=me"),
    );
    let made = made["id"].as_str().unwrap().to_owned();
    assert_eq!(
        raw.listed(mentions, rid, ""),
        [made.replace("demo-owner-", "")]
    );
    p.room(id, &format!("do=delete&rid={rid}&id={made}"));
    assert_eq!(raw.listed(mentions, rid, ""), [""; 0]);
}

/// A message with replies stays as a row when it is removed.
#[test]
fn a_removed_thread_keeps_its_star_alone() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let raw = Raw::new(&url);
    let rid = "demo-owner";
    let [pins, stars, mentions] = MARKED;
    let made = p.room(
        id,
        &format!("do=message&rid={rid}&from=leo&text=look&mention=me"),
    );
    let parent = made["id"].as_str().unwrap();
    let reply = json!({"message": {"rid": rid, "msg": "yes", "tmid": parent}});
    raw.done("chat.sendMessage", &reply);
    let one = json!({"messageId": parent});
    raw.done("chat.pinMessage", &one);
    raw.done("chat.starMessage", &one);
    let rows = |what: &str| {
        let answer = raw.ok(&format!("{what}?roomId={rid}"));
        page(&answer, "messages")
    };
    let before = MARKED.map(|what| rows(what).1[2]);

    raw.done("chat.delete", &json!({"roomId": rid, "msgId": parent}));
    let after = [pins, stars, mentions].map(|what| rows(what).1[2]);
    assert_eq!(after, [before[0] - 1, before[1], before[2] - 1]);
    let (starred, _) = rows(stars);
    assert_eq!(starred[0]["_id"], parent);
    assert_eq!([&starred[0]["t"], &starred[0]["msg"]], ["rm", ""]);
    assert_eq!(starred[0]["pinned"], true);
}

#[test]
fn the_lists_of_messages_are_refused_as_the_server_does() {
    let p = Program::start();
    let raw = Raw::new(&p.server("search").1);
    let discussions = "chat.getDiscussions";
    for what in MARKED.into_iter().chain([discussions]) {
        let not_read = |query: &str| raw.not_read(&format!("{what}?{query}"));
        assert_eq!(not_read(""), missing("roomId"), "{what}");
        let short = unfit("must NOT have fewer than 1 characters");
        assert_eq!(not_read("roomId="), short, "{what}");
        let more = unfit("must NOT have additional properties");
        assert_eq!(not_read(&format!("roomId={BOARD}&more=1")), more, "{what}");
        let number = unfit("must be number");
        assert_eq!(
            not_read(&format!("roomId={BOARD}&count=x")),
            number,
            "{what}"
        );
        for rid in ["demo-strongroom", "none"] {
            let expected = if what == MARKED[0] {
                plain("Not allowed", "error-not-allowed")
            } else {
                bare("error-not-allowed")
            };
            assert_eq!(not_read(&format!("roomId={rid}")), expected, "{what}");
        }
        // One that may be looked at is answered.
        assert_eq!(raw.listed(what, "demo-lookout", ""), [""; 0], "{what}");
    }
    let sort = format!("roomId={BOARD}&sort=x");
    for what in &MARKED[1..] {
        let [text, kind, details] = raw.not_read(&format!("{what}?{sort}"));
        assert_eq!(
            text,
            "Invalid sort parameter provided: \"x\" [error-invalid-sort]"
        );
        assert_eq!(kind, "error-invalid-sort");
        assert_eq!(details, json!({"helperMethod": "parseJsonQuery"}));
    }
    assert_eq!(raw.listed(MARKED[0], BOARD, "&sort=x").len(), 32);
    let more = unfit("must NOT have additional properties");
    assert_eq!(raw.not_read(&format!("{discussions}?{sort}")), more);
}

#[test]
fn a_rooms_files_are_listed() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let raw = Raw::new(&url);
    let newest = encoded(r#"{"uploadedAt":-1}"#);
    let newest = format!("&sort={newest}&onlyConfirmed=true&count=25");
    for (group, word) in [
        ("image", "crate"),
        ("video", "wheel"),
        ("audio", "bell"),
        ("text", "list"),
        ("application", "plan"),
    ] {
        let of = |more: &str| {
            raw.files(
                "groups",
                STORE,
                &format!("{newest}&typeGroup={group}{more}"),
            )
        };
        let (rows, about) = of("");
        assert_eq!(about, [25, 0, 27], "{group}");
        assert!(rows.iter().all(|f| f["typeGroup"] == group));
        // All but the videos end with a name that nobody can read, or a long one.
        let plain = all(&rows[..1], "name")[0].starts_with(word);
        assert_eq!(plain, group == "video", "{group}");
        assert!(all(&rows[1..2], "name")[0].starts_with(&format!("{word}-26.")));
        let (rows, about) = of("&offset=25");
        assert_eq!(about, [2, 25, 27], "{group}");
        assert!(all(&rows, "name")[1].starts_with(&format!("{word}-01.")));
    }
    let (rows, about) = raw.files("groups", STORE, &newest);
    assert_eq!(about, [25, 0, 135]);
    let times = all(&rows, "uploadedAt");
    assert!(times.is_sorted_by(|a, b| a >= b));

    // Whose it is, when it came and what it is, as its message says.
    let (rows, _) = raw.files("groups", STORE, "&name=crate-07");
    let (file, mid) = (&rows[0], format!("{STORE}-crate-07"));
    assert_eq!(rows.len(), 1);
    let m = raw.ok(&format!("chat.getMessage?msgId={mid}"))["message"].clone();
    assert_eq!(file["_id"], m["files"][0]["_id"]);
    assert_eq!(file["size"], m["files"][0]["size"]);
    assert_eq!(file["userId"], m["u"]["_id"]);
    assert_eq!(file["user"], m["u"]);
    assert_eq!(file["uploadedAt"], m["ts"]);
    assert_eq!(file["store"], "GridFS:Uploads");
    assert_eq!(file["content"], Value::Null);
    // The app takes the path; `the_app_lists_the_files_of_a_room` opens it.
    let link = m["attachments"][0]["title_link"].clone();
    assert_eq!(file["path"], link);

    // A part of the name in any letters.
    let named = |name: &str| {
        let (rows, _) = raw.files("groups", STORE, &format!("&name={}", encoded(name)));
        all(&rows, "name")
    };
    assert_eq!(named("CRATE-1").len(), 10);
    assert_eq!(named("crate-1.\\.jpg").len(), 10);
    assert_eq!(named("zorrowby"), [""; 0]);

    // What is sent is in it, and what is removed is not.
    p.room(id, &format!("do=delete&rid={STORE}&id={mid}"));
    assert_eq!(named("crate-07"), [""; 0]);
    let (_, about) = raw.files("im", "demo-dm-ines", "");
    assert_eq!(about, [1, 0, 1]);
    let (rows, about) = raw.files("channels", BOARD, "");
    assert_eq!(
        (about, rows[0]["name"].as_str()),
        ([1, 0, 1], Some("notice.jpg"))
    );
}

#[test]
fn a_sent_file_is_listed_with_its_message() {
    let p = Program::start();
    let raw = Raw::new(&p.server("search").1);
    let rid = "demo-recipes";
    let (_, media) = raw.media(rid, &form("jam.txt", "text/plain", "plums"));
    let file = media["file"]["_id"].as_str().unwrap().to_owned();
    let confirmed = || raw.files("channels", rid, "&onlyConfirmed=true").0;
    // Until then it is there for who asks for all.
    assert_eq!(confirmed(), [Value::Null; 0]);
    let (waiting, _) = raw.files("channels", rid, "");
    assert_eq!(all(&waiting, "_id"), [&*file]);
    assert!(waiting[0]["expiresAt"].is_string());
    assert_eq!(waiting[0]["user"]["username"], "maya");

    let body = json!({"msg": "", "description": "of plums"});
    raw.done(&format!("rooms.mediaConfirm/{rid}/{file}"), &body);
    let there = confirmed();
    assert_eq!(all(&there, "name"), ["jam.txt"]);
    assert_eq!((there.len(), &there[0]["size"]), (1, &json!(5)));
    assert_eq!(there[0]["description"], "of plums");
    assert!(there[0].get("expiresAt").is_none());
    assert_eq!(raw.found(rid, "file-desc:plums"), 1);
}

/// What the name of a file finds is a pattern for the database alone; what is
/// typed in the app finds itself.
#[test]
fn files_are_found_by_names_with_signs() {
    let p = Program::start();
    let (_, url) = p.server("search");
    let raw = Raw::new(&url);
    let rid = "demo-recipes";
    let names = [
        "photo (1).txt",
        "c++ notes.txt",
        "photo 1.txt",
        "Ccc.txt",
        "a{2 [2].txt",
    ];
    for name in names {
        let (_, media) = raw.media(rid, &form(name, "text/plain", "plums"));
        let file = media["file"]["_id"].as_str().unwrap();
        raw.done(&format!("rooms.mediaConfirm/{rid}/{file}"), &json!({}));
    }
    let found = |all: Vec<String>| {
        let mut all: Vec<_> = all
            .iter()
            .filter_map(|name| names.iter().position(|one| one == name))
            .collect();
        all.sort_unstable();
        all
    };
    for (name, expected) in [
        ("photo (1)", &[2][..]),
        ("photo \\(1\\)", &[0]),
        ("photo (?:1)", &[2]),
        // What repeats so gives nothing back.
        ("c++", &[1, 3]),
        ("c++ n", &[]),
        ("c\\+\\+ n", &[1]),
        ("c++c", &[]),
        ("c+c\\.", &[3]),
        ("phot*", &[0, 2]),
        ("phox?to", &[0, 2]),
        ("phox+to", &[]),
        ("o [12(]", &[0, 2]),
        ("[2]", &[4]),
        ("[]2]", &[4]),
        ("a{2", &[4]),
        ("()", &[0, 1, 2, 3, 4]),
    ] {
        let (rows, _) = raw.files("channels", rid, &format!("&name={}", encoded(name)));
        assert_eq!(found(all(&rows, "name")), expected, "{name}");
    }
    let (app, _) = App::listed(&url);
    let room = app.open(rid);
    for (name, expected) in [
        ("photo (1)", &[0][..]),
        ("PHOTO (", &[0]),
        ("o 1.t", &[2]),
        ("(1", &[0]),
        ("c++", &[1]),
        ("[2]", &[4]),
        ("a{2", &[4]),
        (".txt", &[0, 1, 2, 3, 4]),
        ("phot*", &[]),
        ("^c", &[]),
        ("\\(", &[]),
        ("$|", &[]),
    ] {
        let rows = files(&room, FileKind::All, name, 0).rows;
        let names = rows.into_iter().map(|row| row.name).collect();
        assert_eq!(found(names), expected, "{name}");
    }
    // Without a sort they ascend by name, whenever they came.
    let (rows, _) = raw.files("channels", rid, "");
    let order = [4, 1, 0, 2].map(|n| names[n]);
    let mut listed = all(&rows, "name");
    listed.retain(|name| name != names[3]);
    assert_eq!(listed, order);
}

#[test]
fn a_removed_thread_has_no_file() {
    let p = Program::start();
    let raw = Raw::new(&p.server("search").1);
    let rid = "demo-recipes";
    let listed = || all(&raw.files("channels", rid, "").0, "name");
    let (_, media) = raw.media(rid, &form("jam.txt", "text/plain", "plums"));
    let file = media["file"]["_id"].as_str().unwrap();
    let sent = raw.done(&format!("rooms.mediaConfirm/{rid}/{file}"), &json!({}));
    let parent = &sent["message"]["_id"];
    let reply = json!({"message": {"rid": rid, "msg": "mine", "tmid": parent}});
    raw.done("chat.sendMessage", &reply);
    assert_eq!(listed(), ["jam.txt"]);
    raw.done("chat.delete", &json!({"roomId": rid, "msgId": parent}));
    assert_eq!(listed(), [""; 0]);
}

#[test]
fn a_list_of_files_is_refused_as_the_server_does() {
    let p = Program::start();
    let raw = Raw::new(&p.server("search").1);
    let one_of = |a: &str, b: &str| {
        unfit(&format!(
            "must have required property '{a}'\n must have required property '{b}'\n must match \
             exactly one schema in oneOf"
        ))
    };
    for (kind, other, rid) in [
        ("channels", "roomName", BOARD),
        ("groups", "roomName", STORE),
        ("im", "username", "demo-dm-ines"),
    ] {
        let not_read = |query: &str| raw.not_read(&format!("{kind}.files?{query}"));
        assert_eq!(not_read(""), one_of("roomId", other), "{kind}");
        let more = format!("{kind}.files?roomId={rid}&more=1");
        if kind == "groups" {
            raw.ok(&more);
        } else {
            let refusal = unfit("must NOT have additional properties");
            assert_eq!(raw.not_read(&more), refusal, "{kind}");
        }
        let confirmed = not_read(&format!("roomId={rid}&onlyConfirmed=x"));
        assert_eq!(confirmed, unfit("must be boolean"), "{kind}");
        let sort = not_read(&format!("roomId={rid}&sort=x"));
        assert_eq!(sort[1], "error-invalid-sort", "{kind}");
        for (name, why) in [
            ("[", "missing terminating ] for character class"),
            ("[]", "missing terminating ] for character class"),
            ("(1", "missing closing parenthesis"),
            ("1)", "unmatched closing parenthesis"),
            ("**", "quantifier does not follow a repeatable item"),
            ("c+++", "quantifier does not follow a repeatable item"),
            ("{2}", "quantifier does not follow a repeatable item"),
            ("c\\", "\\ at end of pattern"),
            (
                "\\u0061",
                "PCRE2 does not support \\F, \\L, \\l, \\N{name}, \\U, or \\u",
            ),
        ] {
            let refusal = not_read(&format!("roomId={rid}&name={}", encoded(name)));
            let expected = bare(&format!("Regular expression is invalid: {why}"));
            assert_eq!(refusal, expected, "{kind} {name}");
        }
        // The database runs these, and the mock says that it is the one that
        // cannot.
        for name in [
            "^a", "a|b", "[a-c]", "(ab)+", "\\d", "a{2}", "(?i)a", "\\Q(", "(?#()",
        ] {
            let refusal = not_read(&format!("roomId={rid}&name={}", encoded(name)));
            assert_eq!(
                refusal,
                bare("this mock cannot run such a pattern"),
                "{kind} {name}"
            );
        }
    }
    let none = |what: &str| {
        let text = "The required \"roomId\" or \"roomName\" param provided does not match any";
        plain(&format!("{text} {what}"), "error-room-not-found")
    };
    for rid in ["none", STORE] {
        let refusal = raw.not_read(&format!("channels.files?roomId={rid}"));
        assert_eq!(refusal, none("channel"), "{rid}");
    }
    for rid in ["none", BOARD, "demo-strongroom"] {
        let refusal = raw.not_read(&format!("groups.files?roomId={rid}"));
        assert_eq!(refusal, none("group"), "{rid}");
    }
    let refusal = raw.not_read(&format!("im.files?roomId={BOARD}"));
    assert_eq!(
        refusal,
        [
            json!("[invalid-channel]"),
            json!("invalid-channel"),
            Value::Null
        ]
    );
}

#[test]
fn discussions_and_a_teams_rooms_are_listed() {
    let p = Program::start();
    let raw = Raw::new(&p.server("search").1);
    let forum = |more: &str| {
        let answer = raw.ok(&format!("chat.getDiscussions?roomId=demo-forum{more}"));
        page(&answer, "messages")
    };
    let (rows, about) = forum("&count=25");
    assert_eq!(about, [25, 0, 30]);
    let drids: Vec<_> = (6..=30)
        .rev()
        .map(|n| format!("demo-forum-{n:02}"))
        .collect();
    assert_eq!(all(&rows, "drid"), drids);
    assert_eq!(rows[0]["t"], "discussion-created");
    assert_eq!(forum("&count=25&offset=25").1, [5, 25, 30]);
    for text in ["OARS", "who%20takes%20the%20oars"] {
        assert_eq!(forum(&format!("&text={text}")).1, [10, 0, 10], "{text}");
    }
    // A part of the title as it stands, no pattern.
    assert_eq!(forum("&text=o.rs").1, [0, 0, 0]);
    let (rows, _) = forum("&text=number%2017");
    assert_eq!(all(&rows, "drid"), ["demo-forum-17"]);

    let (rows, about) = raw.rooms_of(&format!("teamId={TEAM}&count=25"));
    assert_eq!(about, [25, 0, 30]);
    assert!(rows.iter().all(|room| room["teamId"] == TEAM));
    let (rows, about) = raw.rooms_of(&format!("teamId={TEAM}&count=25&offset=25"));
    assert_eq!((rows.len(), about), (5, [5, 25, 30]));
    let (rows, about) = raw.rooms_of(&format!("teamId={TEAM}&filter=LOOM"));
    assert_eq!(about, [6, 0, 6]);
    assert!(all(&rows, "name").iter().all(|name| name.contains("loom")));
    assert_eq!(raw.rooms_of("teamName=Guild").1, [30, 0, 30]);
    // Her private room, and not those of others.
    let private = |n: usize| {
        let (rows, _) = raw.rooms_of(&format!("teamId={TEAM}&filter=-{n}"));
        all(&rows, "t")
    };
    assert_eq!(
        [private(15), private(31), private(32)],
        [vec!["p"], vec![], vec![]]
    );

    let not_read = |query: &str| raw.not_read(&format!("teams.listRooms?{query}"));
    let missing = "must have required property 'teamId'\n must have required property 'teamName'\n \
                   must match exactly one schema in oneOf";
    assert_eq!(not_read(""), unfit(missing));
    for query in ["teamId=none", "teamId="] {
        assert_eq!(not_read(query), bare("team-does-not-exist"), "{query}");
    }
    let refusal = not_read("teamId=demo-strongroom-team");
    assert_eq!(refusal, bare("user-not-on-private-team"));
    let more = unfit("must NOT have additional properties");
    assert_eq!(not_read(&format!("teamId={TEAM}&more=1")), more);
}

#[test]
fn the_lists_are_answered_on_command() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let raw = Raw::new(&url);
    let asks = [
        ("pinned", format!("{}?roomId=", MARKED[0]), BOARD),
        ("starred", format!("{}?roomId=", MARKED[1]), BOARD),
        ("mentioned", format!("{}?roomId=", MARKED[2]), BOARD),
        ("room-files", "channels.files?roomId=".into(), BOARD),
        ("room-files", "groups.files?roomId=".into(), STORE),
        ("room-files", "im.files?roomId=".into(), "demo-dm-ines"),
        (
            "discussions",
            "chat.getDiscussions?roomId=".into(),
            "demo-forum",
        ),
        ("team-rooms", "teams.listRooms?teamId=".into(), TEAM),
    ];
    let who = raw.who.clone();
    let ask = move |path: &str| {
        let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
        http(&url, "GET", &format!("/api/v1/{path}"), &headers, "").map(|(status, _)| status)
    };
    for (on, what, rid) in &asks {
        let path = format!("{what}{rid}");
        for (how, status) in [
            ("cut", None),
            ("not-found", Some(404)),
            ("error", Some(500)),
        ] {
            p.answer(id, on, how);
            assert_eq!(ask(&path), status, "{on} {how}");
        }
        p.answer(id, on, "limit");
        assert_eq!([ask(&path), ask(&path)], [Some(429), Some(200)], "{on}");
        let asked = format!("/api/v1/{}", what.split('?').next().unwrap());
        let before = p.count(id, &asked);
        p.answer(id, on, "hold");
        let held = {
            let (ask, path) = (ask.clone(), path.clone());
            std::thread::spawn(move || ask(&path))
        };
        wait("the request", || p.count(id, &asked) > before);
        assert!(!held.is_finished(), "{on}");
        for (other, what, rid) in asks.iter().filter(|(other, ..)| other != on) {
            assert_eq!(ask(&format!("{what}{rid}")), Some(200), "{on} {other}");
        }
        p.answer(id, on, "ok");
        assert_eq!(join(held), Some(200), "{on}");

        // One room of them.
        let one = format!("/__mock/answer?id={id}&on={on}&rid={rid}&how=");
        let (status, _) = p.call("POST", &format!("{one}error"));
        assert_eq!(status, if *on == "team-rooms" { 400 } else { 200 }, "{on}");
        if status == 200 {
            assert_eq!(ask(&path), Some(500), "{on}");
            assert_ne!(ask(&format!("{what}demo-boathouse")), Some(500), "{on}");
            p.ok("POST", &format!("{one}ok"));
        }
        for how in ["lost", "refused"] {
            let path = format!("/__mock/answer?id={id}&on={on}&how={how}");
            assert_eq!(p.call("POST", &path).0, 400, "{on} {how}");
        }
    }
}

/// The hits of a list, page by page, and how many pages there were.
fn marked(room: &Arc<Room>, kind: MessageListKind) -> (Vec<SearchHit>, usize) {
    let (mut all, mut pages, mut next) = (vec![], 0, Some(0));
    while let Some(offset) = next {
        let room = room.clone();
        let page = on_app(async move { room.message_list(kind, offset).await }).unwrap();
        all.extend(page.hits);
        (pages, next) = (pages + 1, page.next_offset);
    }
    (all, pages)
}

#[test]
fn the_app_lists_what_is_pinned_starred_and_mentions() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let (app, _) = App::listed(&url);
    let board = app.open(BOARD);
    let kinds = [
        MessageListKind::Pinned,
        MessageListKind::Starred,
        MessageListKind::Mentions,
    ];
    let recipes = app.open("demo-recipes");
    for kind in kinds {
        let (all, pages) = marked(&board, kind);
        assert_eq!((all.len(), pages), (32, 2), "{kind:?}");
        let reply = all.iter().find(|hit| hit.message_id.ends_with("-reply"));
        assert!(reply.unwrap().thread_id.is_some(), "{kind:?}");
        let file = all.iter().find(|hit| hit.message_id.ends_with("-file"));
        assert_eq!(file.unwrap().files, 1, "{kind:?}");
        assert_eq!(marked(&recipes, kind).0.len(), 0, "{kind:?}");
    }

    let room = app.open("demo-owner");
    let own = "demo-owner-own";
    let has = |kind| {
        marked(&room, kind)
            .0
            .iter()
            .any(|hit| hit.message_id == own)
    };
    for on in [true, false] {
        for kind in &kinds[..2] {
            let room = room.clone();
            let pins = *kind == MessageListKind::Pinned;
            let done = on_app(async move {
                if pins {
                    room.pin_message(own.into(), on).await
                } else {
                    room.star_message(own.into(), on).await
                }
            });
            done.unwrap();
            assert_eq!(has(*kind), on, "{kind:?}");
        }
    }
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

fn files(room: &Arc<Room>, kind: FileKind, text: &str, offset: u32) -> FilesPage {
    let (room, text) = (room.clone(), text.to_owned());
    let query = FilesQuery { kind, text, offset };
    on_app(async move { room.files(query).await }).unwrap()
}

#[test]
fn the_app_lists_the_files_of_a_room() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let (app, _) = App::listed(&url);
    let store = app.open(STORE);
    for (kind, word) in [
        (FileKind::Images, "crate"),
        (FileKind::Videos, "wheel"),
        (FileKind::Audio, "bell"),
        (FileKind::Texts, "list"),
        (FileKind::Other, "plan"),
    ] {
        let first = files(&store, kind, "", 0);
        let next = first.next_offset.unwrap();
        let second = files(&store, kind, "", next);
        assert_eq!(second.next_offset, None, "{kind:?}");
        let rows: Vec<FileRow> = first.rows.into_iter().chain(second.rows).collect();
        assert_eq!(rows.len(), 27, "{kind:?}");
        let of_word = rows.iter().filter(|f| f.name.starts_with(word)).count();
        let plain = if word == "wheel" { 27 } else { 26 };
        assert_eq!(of_word, plain, "{kind:?}");
        assert!(
            rows.iter()
                .all(|f| f.uploader.is_some() && f.uploaded_ms.is_some())
        );
        let asset = app.asset(rows[1].url.clone()).unwrap();
        assert_eq!(asset.bytes.len() as u64, rows[1].size, "{kind:?}");
    }
    let found = files(&store, FileKind::All, "WHEEL-07.", 0).rows;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "wheel-07.mp4");
    assert_eq!(files(&store, FileKind::Images, "wheel", 0).rows.len(), 0);
    for (rid, name) in [("demo-dm-ines", "oar.jpg"), (BOARD, "notice.jpg")] {
        let rows = files(&app.open(rid), FileKind::All, "", 0).rows;
        assert_eq!(rows[0].name, name);
    }
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

fn discussions(
    room: &Arc<Room>,
    text: &str,
    offset: u32,
) -> (Vec<DiscussionRow>, u64, Option<u32>) {
    let (room, text) = (room.clone(), text.to_owned());
    let page = on_app(async move { room.discussions(RoomsQuery { text, offset }).await });
    let page = page.unwrap();
    (page.rows, page.total, page.next_offset)
}

fn channels(room: &Arc<Room>, text: &str, offset: u32) -> (Vec<TeamChannelRow>, u64, Option<u32>) {
    let (room, text) = (room.clone(), text.to_owned());
    let page = on_app(async move { room.team_channels(RoomsQuery { text, offset }).await });
    let page = page.unwrap();
    (page.rows, page.total, page.next_offset)
}

#[test]
fn the_app_lists_discussions_and_a_teams_rooms() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let (app, _) = App::listed(&url);
    let forum = app.open("demo-forum");
    let (mut rows, total, next) = discussions(&forum, "", 0);
    let (rest, _, end) = discussions(&forum, "", next.unwrap());
    rows.extend(rest);
    assert_eq!((rows.len(), total, end), (30, 30, None));
    assert_eq!(rows.iter().filter(|row| row.joined).count(), 5);
    assert_eq!(rows[29].rid, "demo-forum-01");
    assert_eq!(rows[29].name, "Who takes the oars, number 1?");
    assert_eq!((rows[28].messages, rows[28].last_ms.is_some()), (3, true));
    assert_eq!(discussions(&forum, "sails", 0).0.len(), 10);

    let guild = app.open("demo-guild");
    let (mut rows, total, next) = channels(&guild, "", 0);
    let (rest, _, end) = channels(&guild, "", next.unwrap());
    rows.extend(rest);
    assert_eq!((rows.len(), total, end), (30, 30, None));
    assert_eq!(rows.iter().filter(|row| !row.joined).count(), 9);
    assert_eq!(rows.iter().filter(|row| row.private).count(), 1);
    let (rows, total, _) = channels(&guild, "Kiln", 0);
    assert_eq!((rows.len(), total), (6, 6));

    // The rooms of `details` have theirs.
    let mill = app.open("demo-mill");
    assert_eq!(discussions(&mill, "", 0).0[0].rid, "demo-ovens");
    assert_eq!(channels(&app.open("demo-crew"), "", 0).1, 0);
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}
