//! The rooms of the scene `changes` beside those of `reading`: what Maya may
//! do to a message differs from room to room. The ids of the messages are
//! `<rid>-<word>`.

use serde_json::{Value, json};

use crate::reading::read;
use crate::rows::{
    INES, LEO, MAYA, PRIYA, Row, SAM, TOMAS, User, What, merge, message, paragraphs, quote,
    quote_line,
};

/// How long the messages of the scene may be edited and deleted, in minutes:
/// ten years. The app counts by the machine's clock and the server by the
/// scene's: the old messages of `demo-late` are too old by both, the others by
/// neither until December 2036.
pub const LIMIT: u32 = 10 * 365 * 24 * 60;

/// Reactions of one emoji as the server answers them.
fn by(users: &[User]) -> Value {
    let of = |f: fn(&User) -> &str| users.iter().map(f).collect::<Vec<_>>();
    json!({"usernames": of(|u| &u.username), "names": of(|u| &u.name)})
}

/// A message `<rid>-<word>` of the 21st at `at` (`10:00`), or of a day of its
/// own.
pub fn one(rid: &str, word: &str, from: &User, at: &str, text: &str, more: &Value) -> Value {
    let at = if at.len() == 5 {
        format!("2026-12-21T{at}:00.000Z")
    } else {
        format!("{at}:00.000Z")
    };
    let mut m = message(&format!("{rid}-{word}"), rid, from, &at, &What::Text(text));
    merge(&mut m, more);
    m
}

pub fn rooms(url: &str) -> Vec<Row> {
    vec![
        owner(url),
        member(),
        late(),
        read_only(true),
        read_only(false),
        direct(),
    ]
}

/// Maya owns the room.
fn owner(url: &str) -> Row {
    let rid = "demo-owner";
    let maya = json!({"_id": MAYA.id, "username": MAYA.username});
    let leo = one(
        rid,
        "leo",
        &LEO,
        "10:00",
        "The workbench stands by the door now.",
        &json!({"reactions": {":thumbsup:": by(&[MAYA, SAM]), ":tea_time:": by(&[INES])}}),
    );
    let link = format!("{url}/channel/workshop?msg={rid}-leo");
    let mut answer = one(rid, "quote", &MAYA, "10:08", "", &json!({}));
    let line = "Then the lamp can stay.";
    let mut md = json!([quote_line(&link, "")]);
    if let (Some(md), Value::Array(more)) = (md.as_array_mut(), paragraphs(line)) {
        md.extend(more);
    }
    merge(
        &mut answer,
        &json!({"msg": format!("[ ]({link})\n{line}"), "md": md,
                "urls": [{"url": link, "meta": {}, "ignoreParse": true}],
                "attachments": [quote(&leo, &link)]}),
    );
    let pinned = json!({"pinned": true, "pinnedAt": "2026-12-21T10:30:00.000Z", "pinnedBy": maya});
    let mut file = message(
        &format!("{rid}-file"),
        rid,
        &MAYA,
        "2026-12-21T10:20:00.000Z",
        &What::File("workbench.pdf", "application/pdf"),
    );
    let caption = "The drawing of the workbench";
    file["attachments"][0]["description"] = json!(caption);
    file["attachments"][0]["descriptionMd"] = paragraphs(caption);
    let messages = vec![
        leo,
        one(
            rid,
            "own",
            &MAYA,
            "10:04",
            "I bring the green paint.",
            &json!({}),
        ),
        answer,
        one(
            rid,
            "pinned",
            &PRIYA,
            "10:12",
            "The door code changes on Monday.",
            &pinned,
        ),
        one(
            rid,
            "starred",
            &INES,
            "10:16",
            "The good brushes are in the blue box.",
            &json!({"starred": [{"_id": MAYA.id}]}),
        ),
        file,
        one(
            rid,
            "sam",
            &SAM,
            "10:24",
            "I sweep the floor at four.",
            &json!({}),
        ),
    ];
    let owner = json!({"roles": ["owner"]});
    read(Row::channel("owner"), messages)
        .named("workshop")
        .sub(&owner)
}

/// Maya has no role.
fn member() -> Row {
    let rid = "demo-member";
    let thread = json!({"tcount": 1, "tlm": "2026-12-21T10:12:00.000Z",
                        "replies": [MAYA.id, SAM.id], "_updatedAt": "2026-12-21T10:12:00.000Z"});
    let messages = vec![
        one(
            rid,
            "leo",
            &LEO,
            "10:00",
            "Soup or salad today?",
            &json!({"reactions": {":rocket:": by(&[SAM])}}),
        ),
        one(
            rid,
            "own",
            &MAYA,
            "10:04",
            "Soup, please.",
            &json!({"reactions": {":heart:": by(&[LEO, INES])}}),
        ),
        one(
            rid,
            "parent",
            &MAYA,
            "10:08",
            "Who buys the bread?",
            &thread,
        ),
        one(
            rid,
            "reply",
            &SAM,
            "10:12",
            "I pass the bakery anyway.",
            &json!({"tmid": format!("{rid}-parent")}),
        ),
        one(
            rid,
            "priya",
            &PRIYA,
            "10:16",
            "The big pot is clean.",
            &json!({}),
        ),
        one(
            rid,
            "own-last",
            &MAYA,
            "10:20",
            "Then we start at noon.",
            &json!({}),
        ),
    ];
    read(Row::channel("member"), messages).named("kitchen")
}

/// Half of it is ten years older.
fn late() -> Row {
    let rid = "demo-late";
    let made = json!({"ts": "2016-01-04T08:00:00.000Z"});
    let messages = vec![
        one(
            rid,
            "own-older",
            &MAYA,
            "2016-01-04T08:55",
            "Where is the tape?",
            &json!({}),
        ),
        one(
            rid,
            "leo-old",
            &LEO,
            "2016-01-04T09:00",
            "The first box is packed.",
            &json!({}),
        ),
        one(
            rid,
            "own-old",
            &MAYA,
            "2016-01-04T09:05",
            "I labelled the second one.",
            &json!({}),
        ),
        one(
            rid,
            "priya",
            &PRIYA,
            "10:00",
            "The boxes are still in the cellar.",
            &json!({}),
        ),
        one(
            rid,
            "own",
            &MAYA,
            "10:04",
            "I look for them tomorrow.",
            &json!({}),
        ),
    ];
    read(Row::channel("late"), messages)
        .named("cellar")
        .room(&made)
        .sub(&made)
}

/// Read-only, with or without reactions.
fn read_only(react: bool) -> Row {
    let (slug, name) = if react {
        ("ro-react", "bulletin")
    } else {
        ("ro", "house-rules")
    };
    let rid = format!("demo-{slug}");
    let more = json!({"reactions": {":eyes:": by(&[SAM, TOMAS])}});
    let (first, own, last) = if react {
        (
            "The lift is repaired on Friday.",
            "The stairs are open.",
            "The parcel room moves next week.",
        )
    } else {
        (
            "Please close the windows at night.",
            "The key hangs by the door.",
            "Bicycles go to the yard.",
        )
    };
    let messages = vec![
        one(&rid, "leo", &LEO, "09:30", first, &more),
        one(&rid, "own", &MAYA, "09:34", own, &json!({})),
        one(&rid, "priya", &PRIYA, "09:38", last, &json!({})),
    ];
    let mut room = json!({"ro": true});
    if react {
        room["reactWhenReadOnly"] = json!(true);
    }
    read(Row::channel(slug), messages).named(name).room(&room)
}

fn direct() -> Row {
    let rid = "demo-dm-leo";
    let messages = vec![
        one(
            rid,
            "leo",
            &LEO,
            "09:00",
            "Did you find the ladder?",
            &json!({}),
        ),
        one(
            rid,
            "own",
            &MAYA,
            "09:04",
            "It was behind the shelf.",
            &json!({"reactions": {":thumbsup:": by(&[LEO])}}),
        ),
        one(
            rid,
            "leo-last",
            &LEO,
            "09:08",
            "I take it back tomorrow.",
            &json!({}),
        ),
    ];
    read(Row::direct(&[LEO]), messages)
}
