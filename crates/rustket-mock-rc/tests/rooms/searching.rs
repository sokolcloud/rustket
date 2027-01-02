//! Messages searched for: the words, the operators and the patterns as the
//! server reads them, its two ways, the refusals, the commands and the list,
//! and the scene `search` through the facade, in one room and in all. No text
//! of a search stands in a failure's text but for those of the tables.

use rustket_ffi::{
    Account, MessageSearch, MessageSearchObserver, MessageSearchSnapshot, Refusal, Reveal, Room,
    SearchClosedReason, SearchHit, SearchPhase,
};

use super::finding::{all, encoded, missing, unfit};
use super::joining::unknown;
use super::people::{bare, plain};
use super::reading::{Quiet, Raw, ids, list};
use super::*;

const BOATHOUSE: &str = "demo-boathouse";
const SEARCH: &str = "rocketchatSearch.search";
const PROVIDER: &str = "rocketchatSearch.getProvider";
const GLOBAL: &str = "Search.defaultProvider.GlobalSearchEnabled";

/// The words of one message alone, with what it is: `<word>`, the room and
/// the end of the id.
const ONCE: [(&str, &str, &str); 11] = [
    ("quorley", BOATHOUSE, "h140"),
    ("thrumble", BOATHOUSE, "h370"),
    ("file-desc:sedgeling", BOATHOUSE, "h376"),
    ("file-title:ormolute", BOATHOUSE, "h379"),
    ("fennimore", BOATHOUSE, "h382-r1"),
    ("pellowe", BOATHOUSE, "h386"),
    ("larkspire", BOATHOUSE, "h388"),
    ("grindlow", BOATHOUSE, "h391"),
    ("tindleby", BOATHOUSE, "h395"),
    ("wexcombe", "demo-attic", "h001"),
    ("dunmallow", "demo-guild-forge-12", "only"),
];

impl Raw {
    fn search(&self, rid: &str, text: &str, more: &str) -> (u16, Value) {
        let text = encoded(text);
        self.get(&format!("chat.search?roomId={rid}&searchText={text}{more}"))
    }

    /// The ends of the ids that are found in a room.
    fn hits(&self, rid: &str, text: &str, more: &str) -> Vec<String> {
        let (status, page) = self.search(rid, text, more);
        assert_eq!((status, &page["success"]), (200, &json!(true)), "{text}");
        ends(rid, &list(&page["messages"]))
    }

    /// How many messages a search of a room finds.
    pub fn found(&self, rid: &str, text: &str) -> usize {
        self.hits(rid, text, "").len()
    }

    fn method(&self, name: &str, params: &Value) -> Value {
        let frame = json!({"msg": "method", "id": "1", "method": name, "params": params});
        let body = json!({"message": frame.to_string()});
        let (status, answer) = self.post(&format!("method.call/{name}"), &body).unwrap();
        assert_eq!(status, 200);
        serde_json::from_str(answer["message"].as_str().unwrap()).unwrap()
    }

    /// The documents of the provider's search; an empty `rid`: in every room.
    fn provided(&self, text: &str, rid: &str, options: &Value) -> Vec<Value> {
        let params = json!([text, {"rid": rid}, options]);
        list(&self.method(SEARCH, &params)["result"]["message"]["docs"])
    }

    /// Writes a message and gives its id back.
    fn says(&self, rid: &str, text: &str) -> String {
        let body = json!({"message": {"rid": rid, "msg": text}});
        let answer = self.done("chat.sendMessage", &body);
        answer["message"]["_id"].as_str().unwrap().to_owned()
    }
}

fn ends(rid: &str, all: &[Value]) -> Vec<String> {
    let rid = format!("{rid}-");
    let end = |id: String| id.strip_prefix(&rid).unwrap_or(&id).to_owned();
    ids(all).into_iter().map(end).collect()
}

/// What [`World::searches`] has of each, but the times.
fn searches(p: &Program, id: u64) -> Vec<Value> {
    let of = |v: &Value| {
        assert!(v["atMs"].is_i64());
        assert_eq!(v.as_object().unwrap().len(), 6);
        json!([v["what"], v["rid"], v["offset"], v["length"], v["done"]])
    };
    p.listed(id, "searches").iter().map(of).collect()
}

#[test]
fn the_words_of_the_scene_are_where_its_table_says() {
    let p = Program::start();
    let raw = Raw::new(&p.server("search").1);
    for (word, rid, end) in ONCE {
        assert_eq!(raw.hits(rid, word, ""), [end], "{word}");
    }
    assert_eq!(raw.hits("demo-lookout", "hazelwort", ""), ["h003", "h001"]);
    let rooms = raw.ok("rooms.get");
    let mut many = vec![];
    for room in ids(&list(&rooms["update"])) {
        for word in [
            "copperwick",
            "zorrowby",
            "ironquill",
            "sedgeling",
            "ormolute",
        ] {
            let n = raw.hits(&room, word, "&count=100").len();
            if word == "copperwick" && n > 0 {
                many.push((room.clone(), n));
            } else {
                assert_eq!(n, 0, "{word} in {room}");
            }
        }
        for (word, rid, _) in ONCE {
            let here = !raw.hits(&room, word, "").is_empty();
            assert_eq!(here, room == rid, "{word} in {room}");
        }
    }
    many.sort();
    let guild = [
        "bench-04", "forge-02", "forge-07", "kiln-01", "kiln-06", "loom-05", "press-03", "press-08",
    ];
    let guild = guild.map(|name| (format!("demo-guild-{name}"), 1));
    let mut expected = vec![
        (BOATHOUSE.to_owned(), 30),
        ("demo-dm-ines".into(), 2),
        ("demo-forum-01".into(), 1),
        ("demo-guild".into(), 1),
    ];
    expected.extend(guild);
    expected.extend([
        ("demo-noticeboard".into(), 6),
        ("demo-storehouse".into(), 1),
    ]);
    assert_eq!(many, expected);
}

#[test]
fn a_search_comes_in_pages() {
    let p = Program::start();
    let raw = Raw::new(&p.server("search").1);
    let page = |more: &str| raw.hits(BOATHOUSE, "marrowick", more);
    let every: Vec<_> = (1..=66).rev().map(|n| format!("h{:03}", n * 6)).collect();
    // Without `count` 50, at most 100, and 0 is none.
    assert_eq!(page(""), every[..50]);
    assert_eq!(page("&count=0"), every[..50]);
    assert_eq!(page("&count=500"), every);
    assert_eq!(page("&count=25"), every[..25]);
    assert_eq!(page("&count=25&offset=25"), every[25..50]);
    assert_eq!(page("&count=25&offset=50"), every[50..]);
    for offset in [66, 1000] {
        assert_eq!(page(&format!("&offset={offset}")), [""; 0]);
    }
    assert_eq!(page("&count=-2"), every[..2]);
    // The server names no total.
    let (_, answer) = raw.search(BOATHOUSE, "pellowe", "");
    let keys: Vec<_> = answer.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["messages", "success"]);
    let m = &answer["messages"][0];
    assert_eq!(m["rid"], BOATHOUSE);
    assert!(m["editedAt"].is_string() && m["score"].is_f64());
}

/// A server of `search` with texts of one's own in a room without the words.
fn own_texts(p: &Program) -> (u64, Raw) {
    let (id, url) = p.server("search");
    (id, Raw::new(&url))
}

#[test]
fn words_are_found_as_the_text_index_has_them() {
    let p = Program::start();
    let (_, raw) = own_texts(&p);
    let rid = "demo-recipes";
    let texts = [
        "Zibblet and the Café of Tomás isn't here again",
        "zibblet_one zibblet-two, snorvel",
        "snorvel, and \u{1f389}zibblet",
        "snorvel plumquat snorvel",
        "plumquat dry-dock",
        "dock, wobbit",
        "brindle\u{ff0c}thorn\u{ff01}gorse\u{30fb}heath\u{ad}fern",
        "Vi\u{1ec7}t \u{3bf}\u{3b4}\u{3cc}\u{3c2} \u{1e83}en \u{5e9}\u{5dc}\u{5d5}\u{5b9}\u{5dd} \
         \u{627}\u{628}\u{64e} \u{304c}\u{3093} \u{439}\u{43e}\u{434}",
    ];
    let all = texts.map(|text| raw.says(rid, text));
    for (text, expected) in [
        // Any of the words, whole, in any letters and without accents.
        ("zibblet", &[1, 0][..]),
        ("ZIBBLET", &[1, 0]),
        ("zibb", &[]),
        ("cafe", &[0]),
        ("CAFÉ tomas", &[0]),
        ("zibblet plumquat", &[4, 3, 1, 0]),
        ("zibblet_one", &[1]),
        ("two", &[1]),
        ("\u{1f389}zibblet", &[2]),
        // Without a word, and a phrase beside one.
        ("snorvel -plumquat", &[2, 1]),
        ("-plumquat", &[]),
        ("\"zibblet and the\"", &[0]),
        ("\"zibblet or the\"", &[]),
        ("snorvel -\"plumquat snorvel\"", &[2, 1]),
        ("\"plumquat", &[4, 3]),
        // The minus counts until a white space, which is one of ASCII.
        ("plumquat -dry-dock", &[3]),
        ("-dry-dock", &[]),
        ("dock -wobbit,dry", &[]),
        ("dock -dry wobbit", &[5]),
        ("dock -dry ,wobbit", &[5]),
        ("dock -dry\u{a0}wobbit", &[]),
        ("dock --wobbit", &[4]),
        ("dock - wobbit", &[5, 4]),
        ("dock -\"plumquat dry\"wobbit", &[]),
        ("dock -zibb\"wobbit\"", &[4]),
        ("dock \"-wobbit\"", &[]),
        // Signs of other scripts that end a word, and accents.
        ("brindle", &[6]),
        ("thorn", &[6]),
        ("gorse", &[6]),
        ("heath", &[6]),
        ("fern", &[6]),
        ("viet", &[7]),
        ("\u{3bf}\u{3b4}\u{3bf}\u{3c2}", &[7]),
        ("\u{39f}\u{394}\u{39f}\u{3a3}", &[7]),
        ("\u{3bf}\u{3b4}\u{3bf}\u{3c3}", &[7]),
        ("wen", &[7]),
        ("\u{5e9}\u{5dc}\u{5d5}\u{5dd}", &[7]),
        ("\u{627}\u{628}", &[7]),
        ("\u{304b}\u{3093}", &[7]),
        ("\u{438}\u{43e}\u{434}", &[7]),
        // Words that are in no index.
        ("the", &[]),
        ("isn't", &[]),
        ("isn", &[]),
        ("again", &[]),
        ("   ", &[]),
    ] {
        let expected: Vec<_> = expected
            .iter()
            .map(|n: &usize| all[*n].replace("demo-recipes-", ""))
            .collect();
        assert_eq!(raw.hits(rid, text, ""), expected, "{text}");
    }
    // One word in three, without those that are in no index.
    for text in ["plumquat", "tomas"] {
        let (_, page) = raw.search(rid, text, "");
        let score = page["messages"][0]["score"].as_f64().unwrap();
        assert!((score - 2.0 / 3.0).abs() < 1e-9, "{text}");
    }
}

#[test]
fn operators_are_taken_out_of_a_text() {
    let p = Program::start();
    let (id, raw) = own_texts(&p);
    let board = "demo-noticeboard";
    let count = |rid: &str, text: &str| raw.hits(rid, text, "&count=100").len();
    for (text, n) in [
        ("is:pinned", 32),
        ("has:pin", 32),
        ("has:star", 32),
        ("has:star is:pinned", 22),
        ("has:star copperwick", 5),
        ("mention:maya", 32),
        ("mention:MAY", 32),
        ("mention:leo", 0),
        ("from:me", 0),
        ("from:leo", 10),
        ("from:ines", 8),
        ("from:leo from:ines", 18),
        ("FROM:LEO", 10),
        ("file-title:notice", 1),
        ("file-title:\"NOTICE.JPG\"", 1),
        ("has:url", 0),
        ("has:link", 0),
        ("has:location", 0),
        ("has:map", 0),
        ("label:dog", 0),
        // None of the server's.
        ("has:file", 0),
        ("in:noticeboard", 0),
        ("order:asc", 0),
    ] {
        assert_eq!(count(board, text), n, "{text}");
    }
    let only_link = raw.hits("demo-blocks", "has:link", "&count=100");
    assert!(only_link.contains(&"preview".to_owned()));
    let found = raw.hits(BOATHOUSE, "from:me grindlow", "");
    assert_eq!(found, ["h391"]);
    assert_eq!(
        raw.hits(BOATHOUSE, "file-desc:\"gEling for\"", ""),
        ["h376"]
    );
    assert_eq!(raw.hits(BOATHOUSE, "file-desc:gone sedgeling", ""), [""; 0]);

    // The boathouse has one an hour from 4 December 08:00 on.
    for (text, n, first) in [
        ("on:5/12/2026", 24, "h040"),
        ("on:05.12.2026 order:asc", 24, "h017"),
        ("before:5-12-2026", 17, "h017"),
        ("after:5/12/2026 sort:asc", 100, "h041"),
        ("after:5/12/2026 before:7/12/2026", 25, "h065"),
        // The day alone is asked for.
        ("after:9/12/2026 on:5/12/2026", 24, "h040"),
        ("before:1/12/2026 on:5/12/2026", 24, "h040"),
        ("marrowick order:asc", 66, "h006"),
        ("marrowick order:desc", 66, "h396"),
    ] {
        let found = raw.hits(BOATHOUSE, text, "&count=100");
        assert_eq!((found.len(), &*found[0]), (n, first), "{text}");
    }

    // Lines of the server are found, a removed message is not, also where its
    // row stays.
    let every = raw.hits("demo-blocks", "before:1/1/2027", "&count=100");
    assert!(every.contains(&"system".to_owned()) && !every.contains(&"removed".to_owned()));
    assert_eq!(raw.hits("demo-forum", "\"number 7\"", ""), ["d07"]);
    p.room(
        id,
        &format!("do=delete&rid={BOATHOUSE}&id={BOATHOUSE}-h140"),
    );
    assert_eq!(raw.hits(BOATHOUSE, "quorley", ""), [""; 0]);
    // Nothing of an encrypted message but what it is.
    assert_eq!(raw.hits("demo-attic", "from:sam", ""), ["h002", "h001"]);
}

#[test]
fn a_pattern_stands_between_slashes() {
    let p = Program::start();
    let (id, raw) = own_texts(&p);
    let failed = || bare("error-while-finding-messages");
    for (text, n) in [
        ("/quorl/", 1),
        ("/QUORL/", 0),
        ("/QUORL/i", 1),
        ("/quor.ey/", 1),
        ("/quor\\.ey/", 0),
        ("/a quorley under the/", 1),
        ("//x/", 100),
        ("/quorl/x", 1),
        ("/quo[xr]ley/", 1),
        ("/quo(r)l/", 1),
        ("/quorx*ley?/", 1),
        ("/quo+?rl/", 1),
        ("/quox+rl/", 0),
        // Only what is between the first two counts, and the next as flags.
        ("/quorl/b/", 0),
        ("/QUORL/i/", 1),
        ("quorl/", 0),
        // JavaScript cannot read these, so nothing is found.
        ("/[/", 0),
        ("/(/", 0),
        ("/quorl)/", 0),
        ("/*/", 0),
        ("/quorl**/", 0),
        ("/quorl++/", 0),
        ("/(?i)quorl/", 0),
        ("/quorl/ii", 0),
    ] {
        let found = raw.hits(BOATHOUSE, text, "&count=100");
        assert_eq!(found.len(), n, "{text}");
    }
    // These it can, and the database cannot.
    for text in ["/(?<=a+)b/", "/\\u0061/"] {
        let path = format!(
            "chat.search?roomId={BOATHOUSE}&searchText={}",
            encoded(text)
        );
        assert_eq!(raw.not_read(&path), failed(), "{text}");
    }
    // And these only the mock cannot.
    let ours = bare("this mock cannot run such a pattern");
    for text in [
        "/^The/",
        "/a|b/",
        "/(ab)+/",
        "/[a-c]/",
        "/a{2}?/",
        "/\\d/",
        "/(?<name>a)/",
    ] {
        let path = format!(
            "chat.search?roomId={BOATHOUSE}&searchText={}",
            encoded(text)
        );
        assert_eq!(raw.not_read(&path), ours, "{text}");
    }
    // A dot stands for the end of a line under `s` alone.
    let two = raw.says("demo-recipes", "zibblet\nsnorvel");
    for (text, there) in [
        ("/zibblet.snorvel/", false),
        ("/zibblet.snorvel/i", false),
        ("/zibblet.snorvel/s", true),
        ("/ZIBBLET.snorvel/is", true),
    ] {
        let found = raw.hits("demo-recipes", text, "");
        let expected = there.then(|| two.replace("demo-recipes-", ""));
        assert_eq!(found, Vec::from_iter(expected), "{text}");
    }
    // The first line alone has the scores of words.
    let (_, page) = raw.search(BOATHOUSE, "/quorl/", "");
    assert!(page["messages"][0].get("score").is_none());

    // Every text is one, by a setting that no client hears of.
    p.setting(id, "Message_AlwaysSearchRegExp", "true");
    assert_eq!(raw.hits(BOATHOUSE, "QUORL", ""), ["h140"]);
    assert_eq!(raw.hits(BOATHOUSE, "/QUORL/", ""), [""; 0]);
    p.setting(id, "Message_AlwaysSearchRegExp", "false");
    assert_eq!(raw.hits(BOATHOUSE, "QUORL", ""), [""; 0]);
}

#[test]
fn a_search_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = own_texts(&p);
    for (query, refusal) in [
        ("", missing("roomId")),
        ("roomId=demo-boathouse", missing("searchText")),
        (
            "roomId=demo-boathouse&searchText=a&sort={}",
            unfit("must NOT have additional properties"),
        ),
        (
            "roomId=demo-boathouse&searchText=a&count=x",
            unfit("must be number"),
        ),
        (
            "roomId=&searchText=a",
            plain(
                "The required \"roomId\" query param is missing.",
                "error-roomId-param-not-provided",
            ),
        ),
        (
            "roomId=demo-boathouse&searchText=",
            plain(
                "The required \"searchText\" query param is missing.",
                "error-searchText-param-not-provided",
            ),
        ),
        (
            "roomId=demo-boathouse&searchText=quorley&offset=-1",
            bare("error-while-finding-messages"),
        ),
    ] {
        assert_eq!(
            raw.not_read(&format!("chat.search?{query}")),
            refusal,
            "{query}"
        );
    }
    // No word about a room that the user may not read, or that is none.
    for rid in ["demo-strongroom", "demo-closed", "none"] {
        let answer = raw.search(rid, "ironquill", "");
        assert_eq!(answer, (400, json!({"success": false})), "{rid}");
    }
    // Each is in the list, with the characters of its text.
    raw.search(BOATHOUSE, "né \u{1f389}", "&offset=25");
    let listed = searches(&p, id);
    assert_eq!(listed.len(), 11);
    assert_eq!(listed[0], json!(["chat.search", null, 0, 0, false]));
    assert_eq!(
        listed[7],
        json!(["chat.search", "demo-strongroom", 0, 9, false])
    );
    assert_eq!(listed[10], json!(["chat.search", BOATHOUSE, 25, 4, true]));
}

#[test]
fn the_provider_searches_one_room_or_all() {
    let p = Program::start();
    let (id, raw) = own_texts(&p);
    let provider = raw.method(PROVIDER, &json!([]));
    assert_eq!(
        provider["result"],
        json!({
            "key": "defaultProvider", "description": "You_can_search_using_RegExp_eg",
            "icon": "magnifier", "resultTemplate": "DefaultSearchResultTemplate",
            "supportsSuggestions": false,
            "suggestionItemTemplate": "DefaultSuggestionItemTemplate",
            "settings": {"GlobalSearchEnabled": false, "PageSize": 10}
        })
    );
    let limit = json!({"limit": 25});
    let docs = raw.provided("pellowe", BOATHOUSE, &limit);
    let doc = &docs[0];
    let about = ["_id", "user", "username", "r", "valid"].map(|key| doc[key].clone());
    let room = json!({"name": "boathouse", "t": "c"});
    let id_of = json!("demo-boathouse-h386");
    assert_eq!(
        about,
        [id_of, json!("demo-leo"), json!("leo"), room, json!(true)]
    );
    assert!(doc["ts"]["$date"].is_i64() && doc["editedAt"]["$date"].is_i64());

    let found = |rid: &str, options: &Value| raw.provided("copperwick", rid, options).len();
    assert_eq!(found(BOATHOUSE, &limit), 25);
    assert_eq!(found(BOATHOUSE, &json!({"limit": 100})), 30);
    assert_eq!(found(BOATHOUSE, &json!({})), 10);
    assert_eq!(found("demo-lookout", &limit), 0);
    assert_eq!(raw.provided("hazelwort", "demo-lookout", &limit).len(), 2);
    assert_eq!(raw.provided(" ", BOATHOUSE, &limit).len(), 0);

    // In all of them by a setting alone, and only in those of the user.
    let every = json!({"searchAll": true, "limit": 100});
    assert_eq!(found("", &every), 0);
    p.setting(id, GLOBAL, "true");
    let provider = raw.method(PROVIDER, &json!([]));
    assert_eq!(provider["result"]["settings"]["GlobalSearchEnabled"], true);
    assert_eq!(found("", &every), 49);
    assert_eq!(found(BOATHOUSE, &every), 49);
    assert_eq!(found("", &json!({"searchAll": true, "limit": 20})), 20);
    for word in ["hazelwort", "ironquill", "zorrowby"] {
        assert_eq!(raw.provided(word, "", &every).len(), 0, "{word}");
    }
    let docs = raw.provided("copperwick", "", &every);
    let times: Vec<_> = docs.iter().map(|m| m["ts"]["$date"].as_i64()).collect();
    assert!(times.is_sorted_by(|a, b| a >= b));

    let listed = searches(&p, id);
    assert_eq!(listed[0], json!(["provider", BOATHOUSE, 0, 7, true]));
    assert_eq!(listed[7], json!(["provider", null, 0, 10, true]));

    p.setting(id, "Search.Provider", "chatpalProvider");
    let other = raw.method(PROVIDER, &json!([]));
    assert_eq!(other["result"]["key"], "chatpalProvider");
}

/// As on the server: what goes wrong is thrown into the log there alone.
#[test]
fn the_provider_is_silent_about_what_it_cannot_search() {
    let p = Program::start();
    let (id, raw) = own_texts(&p);
    let rooms = ["demo-strongroom", "none", BOATHOUSE];
    let texts = ["ironquill", "ironquill", "/(?<=a+)b/"];
    let asks = || rooms.into_iter().zip(texts);
    for (rid, text) in asks() {
        let raw = Raw {
            url: raw.url.clone(),
            who: raw.who.clone(),
        };
        // Waits for an answer until the program ends.
        std::thread::spawn(move || {
            let frame = json!({"msg": "method", "id": "1", "method": SEARCH,
                               "params": [text, {"rid": rid}, {"limit": 25}]});
            let body = json!({"message": frame.to_string()});
            raw.post(&format!("method.call/{SEARCH}"), &body)
        });
    }
    wait("the searches", || searches(&p, id).len() == 3);
    // A search after them is answered, and they are not.
    assert_eq!(raw.provided("quorley", BOATHOUSE, &json!({})).len(), 1);
    let done: Vec<_> = searches(&p, id).iter().map(|one| one[4].clone()).collect();
    assert_eq!(done, [false, false, false, true]);
}

#[test]
fn a_text_stands_in_no_list() {
    let p = Program::start();
    let (id, raw) = own_texts(&p);
    raw.search(BOATHOUSE, "quorley", "&count=7");
    raw.search("none", "quorley", "");
    raw.provided("quorley", BOATHOUSE, &json!({}));
    for name in ["searches", "requests", "changes", "writes"] {
        let all = p.ok("GET", &format!("/__mock/{name}?id={id}")).to_string();
        assert!(
            !all.contains("quorley") && !all.contains("searchText"),
            "{name}"
        );
    }
    let asked = p.asked(id, "/api/v1/chat.search", "count");
    assert_eq!(asked, [Some("7".into()), None]);
}

#[test]
fn searches_are_answered_on_command() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let raw = Arc::new(Raw::new(&url));
    let method = |name: &str, params: Value| {
        let frame = json!({"msg": "method", "id": "1", "method": name, "params": params});
        let body = json!({"message": frame.to_string()});
        (format!("method.call/{name}"), Some(body))
    };
    let of_room = |rid: &str| method(SEARCH, json!(["quorley", {"rid": rid}, {}]));
    let chat = |rid: &str| (format!("chat.search?roomId={rid}&searchText=quorley"), None);
    type Ask = (String, Option<Value>);
    let ask = |(path, body): Ask| {
        let raw = raw.clone();
        move || {
            let (method, body) = match &body {
                Some(body) => ("POST", body.to_string()),
                None => ("GET", String::new()),
            };
            let headers = [
                (raw.who[0].0, raw.who[0].1.as_str()),
                (raw.who[1].0, raw.who[1].1.as_str()),
            ];
            let path = format!("/api/v1/{path}");
            http(&raw.url, method, &path, &headers, &body).map(|(status, _)| status)
        }
    };
    let status = |one: Ask| ask(one)();
    for (on, one) in [
        ("search", chat(BOATHOUSE)),
        ("search", of_room(BOATHOUSE)),
        ("provider", method(PROVIDER, json!([]))),
    ] {
        for (how, expected) in [
            ("cut", None),
            ("not-found", Some(404)),
            ("error", Some(500)),
        ] {
            p.answer(id, on, how);
            assert_eq!(status(one.clone()), expected, "{on} {how}");
        }
        p.answer(id, on, "limit");
        let twice = [status(one.clone()), status(one.clone())];
        assert_eq!(twice, [Some(429), Some(200)], "{on}");
        let path = format!("/api/v1/{}", one.0.split('?').next().unwrap());
        let before = p.count(id, &path);
        p.answer(id, on, "hold");
        let held = std::thread::spawn(ask(one.clone()));
        wait("the request", || p.count(id, &path) > before);
        assert!(!held.is_finished(), "{on}");
        p.answer(id, on, "ok");
        assert_eq!(join(held), Some(200), "{on}");
        for how in ["lost", "refused"] {
            let path = format!("/__mock/answer?id={id}&on={on}&how={how}");
            assert_eq!(p.call("POST", &path).0, 400, "{on} {how}");
        }
    }
    // A search that the command answered is in the list, not done.
    let listed = searches(&p, id);
    assert_eq!(listed.len(), 12);
    let done: Vec<_> = listed[..6].iter().map(|one| one[4] == true).collect();
    assert_eq!(done, [false, false, false, false, true, true]);

    // One room alone: the others answer, and what is said of it goes first.
    let other = "demo-noticeboard";
    p.answer(id, &format!("search&rid={other}"), "error");
    for one in [&chat, &of_room] as [&dyn Fn(&str) -> Ask; 2] {
        let both = [other, BOATHOUSE].map(|rid| status(one(rid)));
        assert_eq!(both, [Some(500), Some(200)]);
    }
    p.answer(id, "search", "not-found");
    let both = [other, BOATHOUSE].map(|rid| status(chat(rid)));
    assert_eq!(both, [Some(500), Some(404)]);
    p.answer(id, &format!("search&rid={other}"), "ok");
    assert_eq!(status(chat(other)), Some(404));
    let path = format!("/__mock/answer?id={id}&on=provider&rid={other}&how=error");
    assert_eq!(p.call("POST", &path).0, 400);
    for (key, value) in [(GLOBAL, "yes"), ("Search.Provider", "none")] {
        let path = format!("/__mock/setting?id={id}&key={key}&value={value}");
        assert_eq!(p.call("POST", &path).0, 400, "{key}");
    }
}

fn search(
    room: &Arc<Room>,
    text: &str,
    offset: u32,
) -> Result<(Vec<SearchHit>, Option<u32>), FfiError> {
    let (room, text) = (room.clone(), text.to_owned());
    let page = on_app(async move { room.search(text, offset).await })?;
    Ok((page.hits, page.next_offset))
}

/// Every hit, page by page, and how many pages there were.
fn search_all(room: &Arc<Room>, text: &str) -> (Vec<SearchHit>, usize) {
    let (mut all, mut pages, mut next) = (vec![], 0, Some(0));
    while let Some(offset) = next {
        let (hits, more) = search(room, text, offset).unwrap();
        all.extend(hits);
        (pages, next) = (pages + 1, more);
    }
    (all, pages)
}

fn reveal(room: &Arc<Room>, hit: &SearchHit) -> Reveal {
    let (room, id, at) = (room.clone(), hit.message_id.clone(), hit.ts_ms);
    on_app(async move { room.reveal(id, Some(at)).await }).unwrap()
}

fn shows(room: &Room, id: &str) -> bool {
    room.snapshot().rows.iter().any(|row| row.id == id)
}

#[test]
fn the_app_searches_a_room_to_the_end() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let (app, _) = App::listed(&url);
    let room = app.open(BOATHOUSE);
    for (word, hits, pages) in [
        ("marrowick", 66, 3),
        ("copperwick", 30, 2),
        ("zorrowby", 0, 1),
    ] {
        let (all, n) = search_all(&room, word);
        assert_eq!((all.len(), n), (hits, pages), "{word}");
        let newest_first = all.is_sorted_by(|a, b| a.ts_ms > b.ts_ms);
        assert!(newest_first, "{word}");
        assert!(all.iter().all(|hit| hit.text.contains(word)), "{word}");
    }
    let one = |word: &str| {
        let (mut all, _) = search_all(&room, word);
        assert_eq!(all.len(), 1, "{word}");
        all.remove(0)
    };
    for (word, rid, end) in ONCE.into_iter().filter(|(_, rid, _)| *rid == BOATHOUSE) {
        assert_eq!(one(word).message_id, format!("{rid}-{end}"), "{word}");
    }
    assert!(one("pellowe").edited && !one("quorley").edited);
    assert_eq!(one("grindlow").author.user_id, "demo-maya");
    assert!(one("larkspire").text.contains("שלום"));
    let long = one("thrumble").text;
    assert!(long.chars().count() > 1_000 || long.ends_with('…'));
    for (text, name) in [
        ("file-desc:sedgeling", "bow"),
        ("file-title:ormolute", "ormolute"),
    ] {
        let hit = one(text);
        assert_eq!((hit.files, &*hit.text), (1, ""), "{name}");
    }
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_shows_what_it_found() {
    let p = Program::start();
    let (_, url) = p.server("search");
    let (app, _) = App::listed(&url);
    let room = app.open(BOATHOUSE);
    let one = |word: &str| search(&room, word, 0).unwrap().0.remove(0);
    // On the first page, and five pages back.
    for word in ["tindleby", "quorley"] {
        let hit = one(word);
        assert_eq!(shows(&room, &hit.message_id), word == "tindleby");
        assert_eq!(reveal(&room, &hit), Reveal::Shown);
        assert!(shows(&room, &hit.message_id), "{word}");
    }
    // A reply is in its thread.
    let hit = one("fennimore");
    assert!(!shows(&room, &hit.message_id));
    let tid = hit.thread_id.clone().unwrap();
    assert_eq!(tid, format!("{BOATHOUSE}-h382"));
    let account: Arc<Account> = app.account.clone();
    let thread = on_app(async move {
        account
            .open_thread(BOATHOUSE.into(), tid, Arc::new(Quiet))
            .await
    });
    let thread = thread.unwrap();
    assert_eq!(reveal(&thread, &hit), Reveal::Shown);
    assert!(shows(&thread, &hit.message_id));
}

#[test]
fn the_app_is_told_why_a_search_is_refused() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let (app, _) = App::listed(&url);
    // An encrypted room asks the server nothing.
    let attic = app.open("demo-attic");
    assert!(search(&attic, "wexcombe", 0).is_err());
    assert_eq!(searches(&p, id), [""; 0]);

    let room = app.open("demo-lookout");
    assert_eq!(search(&room, "hazelwort", 0).unwrap().0.len(), 2);
    let bad = search(&room, "/(?<=a+)b/", 0).err().unwrap();
    assert!(matches!(bad, FfiError::InvalidArgument { .. }), "{bad:?}");
    assert_eq!(search(&room, "/[/", 0).unwrap().0.len(), 0);

    let moderated = app.open("demo-moderated");
    p.room(id, "do=leave&rid=demo-moderated");
    let gone = search(&moderated, "a", 0).err().unwrap();
    // The server refuses, unless the socket told the app of the end before.
    let refused = FfiError::Refused {
        refusal: Refusal::NotAllowed,
    };
    assert!(gone == refused || gone == FfiError::UnknownRoom, "{gone:?}");
}

#[derive(Default)]
struct Watcher(Mutex<Vec<SearchPhase>>);

impl MessageSearchObserver for Watcher {
    fn on_search(&self, snapshot: MessageSearchSnapshot) -> Result<(), FfiError> {
        self.0.lock().unwrap().push(snapshot.phase);
        Ok(())
    }

    fn on_closed(&self, _: SearchClosedReason) -> Result<(), FfiError> {
        Ok(())
    }
}

impl App {
    fn search_everywhere(&self) -> (Arc<MessageSearch>, Arc<Watcher>) {
        let (a, watcher) = (self.account.clone(), Arc::new(Watcher::default()));
        let observer = watcher.clone();
        let search = on_app(async move { a.open_message_search(observer).await });
        (search.unwrap(), watcher)
    }
}

fn query(search: &Arc<MessageSearch>, text: &str) -> u64 {
    let (search, text) = (search.clone(), text.to_owned());
    on_app(async move { search.set_query(text).await }).unwrap()
}

/// Waits for the end of a run; the pauses between the rooms are the core's.
fn ended(search: &Arc<MessageSearch>, serial: u64) -> MessageSearchSnapshot {
    let over = || {
        let now = search.snapshot();
        now.serial == serial && !matches!(now.phase, SearchPhase::Searching | SearchPhase::Waiting)
    };
    wait("the end of the search", over);
    search.snapshot()
}

/// The groups as the room, how many hits it has and whether there may be more.
fn groups(now: &MessageSearchSnapshot) -> Vec<(&str, u32, bool)> {
    let of = |g: &'_ rustket_ffi::SearchGroup| (g.count, g.cut);
    let all = now.groups.iter();
    let all = all.map(|g| (g.rid.as_str(), of(g).0, of(g).1));
    all.collect()
}

#[test]
fn the_app_searches_every_room_at_once_where_the_server_may() {
    let p = Program::start();
    let (id, url) = p.server("search");
    p.setting(id, GLOBAL, "true");
    let (app, _) = App::listed(&url);
    let (search, _) = app.search_everywhere();
    let serial = query(&search, "copperwick");
    let now = ended(&search, serial);
    assert_eq!(now.phase, SearchPhase::Done);
    assert_eq!((now.hits_total, now.groups.len()), (49, 14));
    let found = groups(&now);
    assert!(found.contains(&(BOATHOUSE, 30, false)), "{found:?}");
    assert!(found.contains(&("demo-dm-ines", 2, false)), "{found:?}");
    assert_eq!(search.room_hits(BOATHOUSE.into(), serial).len(), 30);
    assert_eq!(searches(&p, id), [json!(["provider", null, 0, 10, true])]);

    let serial = query(&search, "dunmallow");
    assert_eq!(
        groups(&ended(&search, serial)),
        [("demo-guild-forge-12", 1, false)]
    );
    let serial = query(&search, "zorrowby");
    assert_eq!(groups(&ended(&search, serial)), []);
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_searches_the_rooms_it_is_told_to() {
    let p = Program::start();
    let (id, url) = p.server("search");
    let (app, _) = App::listed(&url);
    let (search, watcher) = app.search_everywhere();
    let serial = query(&search, "copperwick in:boathouse in:storehouse in:attic");
    let now = ended(&search, serial);
    assert_eq!(now.phase, SearchPhase::Done);
    let mut found = groups(&now);
    found.sort_unstable();
    // The server is asked for 25 of a room.
    assert_eq!(
        found,
        [(BOATHOUSE, 25, true), ("demo-storehouse", 1, false)]
    );
    assert_eq!((now.rooms_done, now.rooms_total), (2, 2));
    assert_eq!(now.rooms_encrypted, 1);
    let mut asked = searches(&p, id);
    asked.sort_by_key(Value::to_string);
    assert_eq!(
        asked,
        [BOATHOUSE, "demo-storehouse"].map(|rid| json!(["provider", rid, 0, 10, true]))
    );

    // One room fails and the other answers.
    p.answer(id, "search&rid=demo-storehouse", "not-found");
    let serial = query(&search, "copperwick in:boathouse in:storehouse");
    let now = ended(&search, serial);
    assert_eq!(now.phase, SearchPhase::Done);
    assert_eq!((now.rooms_done, now.rooms_failed), (2, 1));
    assert_eq!(groups(&now), [(BOATHOUSE, 25, true)]);

    // The server asks for a pause, and the run goes on by itself.
    p.answer(id, "search&rid=demo-storehouse", "ok");
    p.answer(id, "search&rid=demo-noticeboard", "limit");
    watcher.0.lock().unwrap().clear();
    let serial = query(&search, "copperwick in:noticeboard");
    let now = ended(&search, serial);
    assert_eq!(now.phase, SearchPhase::Done);
    assert_eq!(groups(&now), [("demo-noticeboard", 6, false)]);
    assert!(watcher.0.lock().unwrap().contains(&SearchPhase::Waiting));
    let last = searches(&p, id).split_off(4);
    let done = |on: bool| json!(["provider", "demo-noticeboard", 0, 10, on]);
    assert_eq!(last, [done(false), done(true)]);
}

/// With another provider than the default one the app asks `chat.search`, and
/// so it does after a lookup that failed.
#[test]
fn the_app_searches_a_room_the_other_way() {
    let p = Program::start();
    for how in ["setting", "answer"] {
        let (id, url) = p.server("search");
        if how == "setting" {
            p.setting(id, "Search.Provider", "chatpalProvider");
        } else {
            p.answer(id, "provider", "error");
        }
        let (app, _) = App::listed(&url);
        let (search, _) = app.search_everywhere();
        let serial = query(&search, "copperwick in:noticeboard");
        let now = ended(&search, serial);
        assert_eq!(groups(&now), [("demo-noticeboard", 6, false)], "{how}");
        let asked = searches(&p, id);
        assert_eq!(
            asked,
            [json!(["chat.search", "demo-noticeboard", 0, 10, true])],
            "{how}"
        );
    }
}

/// In another scene as well: the routes are not the scene's.
#[test]
fn every_scene_with_rows_can_be_searched() {
    let p = Program::start();
    for scene in ["rooms", "many-rooms", "reading", "details", "keys"] {
        let raw = Raw::new(&p.server(scene).1);
        let rooms = list(&raw.ok("rooms.get")["update"]);
        let rid = all(&rooms[..1], "_id").remove(0);
        assert_eq!(raw.hits(&rid, "zorrowby", ""), [""; 0], "{scene}");
        assert_eq!(
            raw.provided("zorrowby", &rid, &json!({})).len(),
            0,
            "{scene}"
        );
    }
    let raw = Raw::new(&p.server("reading").1);
    assert_eq!(
        raw.hits("demo-long", "\"Shall we close the list today\"", ""),
        ["h280"]
    );
}
