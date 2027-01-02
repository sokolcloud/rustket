//! What the scene `manage` has on top of `details`: rooms that Maya may
//! change, archive, delete and add people to, each in another measure, people
//! to add, and a record of hers with every field filled. All are read. The ids
//! of the messages are `<rid>-<user name>`.

use serde_json::{Value, json};

use crate::changeable::one;
use crate::reading::read;
use crate::rows::{INES, LEO, MAYA, PRIYA, Row, SAM, TOMAS, User, user};

/// Banned from `demo-allotment`.
pub const RUFUS: User = user("demo-rufus", "rufus", "Rufus Crane");
/// A search finds her, and the account is gone.
pub const WANDA: User = user("demo-wanda", "wanda", "Wanda Frost");

/// With the five of `demo` and Maya more than two pages of 25.
const HANDS: usize = 54;
const GUESTS: usize = 64;

const FIRST: [&str; 8] = [
    "Ada", "Bruno", "Clara", "Dmitri", "Elif", "Farid", "Greta", "Hugo",
];
const LAST: [&str; 8] = [
    "Alder", "Birch", "Cedar", "Dell", "Elm", "Fern", "Grove", "Heath",
];

/// `<word>-01` and up, each with a name of their own.
fn crowd(word: &str, count: usize, offset: usize) -> Vec<User> {
    let one = |n: usize| {
        let at = n + offset;
        let name = format!("{} {}", FIRST[at % 8], LAST[(at / 8 + at) % 8]);
        User {
            id: format!("demo-{word}-{:02}", n + 1).into(),
            username: format!("{word}-{:02}", n + 1).into(),
            name: name.into(),
        }
    };
    (0..count).map(one).collect()
}

/// The members of `demo-allotment` who are in no other room.
pub fn hands() -> Vec<User> {
    crowd("hand", HANDS, 0)
}

pub fn people() -> Vec<User> {
    let mut all = hands();
    all.extend(crowd("guest", GUESTS, 3));
    all.extend([RUFUS, WANDA]);
    all
}

/// What goes over Maya's record.
pub fn record() -> Value {
    json!({
        "nickname": "May", "bio": "Keeps the allotment.\nAsk me for a bed.",
        "statusText": "Among the beans",
        "emails": [{"address": "maya@demo.rustket.local", "verified": true},
                   {"address": "maya.chen@example.com", "verified": false}],
        "services": {"password": {"exists": true}, "totp": {"enabled": false},
                     "email2fa": {"enabled": false}},
    })
}

/// `row` with these people and a message by some of them, two minutes apart
/// from `hour` o'clock of the 21st on.
fn kept(row: Row, hour: u32, roles: &[&str], who: &[(User, &[&str])], said: &[&str]) -> Row {
    let rid = row.rid().to_owned();
    let speakers = who.iter().map(|(user, _)| user);
    let say = |((n, text), from): ((usize, &&str), &User)| {
        let at = format!("{hour:02}:{:02}", n * 2);
        one(&rid, &from.username, from, &at, text, &json!({}))
    };
    let messages = said.iter().enumerate().zip(speakers).map(say).collect();
    let row = read(row, messages).with(who);
    if roles.is_empty() {
        return row;
    }
    row.sub(&json!({"roles": roles}))
}

pub fn rooms() -> Vec<Row> {
    const OWNER: &[&str] = &["owner"];
    const NONE: &[&str] = &[];
    let mine = json!({"u": MAYA.json()});
    let mut members: Vec<(User, &[&str])> = vec![
        (PRIYA, OWNER),
        (INES, &["moderator"]),
        (LEO, &["leader"]),
        (TOMAS, NONE),
        (SAM, NONE),
    ];
    members.extend(hands().into_iter().map(|user| (user, NONE)));
    let council = json!({"teamId": "demo-council-team", "teamMain": true});
    vec![
        kept(
            Row::channel("allotment"),
            9,
            OWNER,
            &members,
            &[
                "The water is on again.",
                "Bed twelve is free.",
                "I mend the gate today.",
            ],
        )
        .room(&mine)
        .room(&json!({
            "topic": "Beds, seeds and water",
            "announcement": "Digging day is on Saturday at ten.",
            "description": "Everybody has a bed here. Tools stand in the shed, and the \
                            last one out locks the gate.",
            "muted": [TOMAS.username],
        }))
        .bans(&[RUFUS]),
        kept(
            Row::new("p", "toolshed", 4),
            9,
            &["moderator"],
            &[(PRIYA, OWNER), (LEO, NONE), (SAM, NONE)],
            &["Two spades are missing.", "One is in my car."],
        ),
        kept(
            Row::channel("fountain"),
            9,
            NONE,
            &[(TOMAS, OWNER), (INES, NONE)],
            &["The pump hums again."],
        ),
        kept(
            Row::channel("square"),
            9,
            OWNER,
            &[(TOMAS, OWNER), (PRIYA, NONE), (LEO, NONE), (SAM, NONE)],
            &["The market is on Thursday this week."],
        )
        .named("town-square")
        .room(&json!({"default": true})),
        kept(
            Row::channel("rulebook"),
            9,
            OWNER,
            &[(PRIYA, OWNER), (LEO, NONE), (INES, NONE)],
            &["Rule one: close the gate."],
        )
        .room(&json!({"ro": true, "reactWhenReadOnly": false})),
        kept(
            Row::channel("winter"),
            8,
            OWNER,
            &[(PRIYA, OWNER), (LEO, NONE)],
            &["See you in spring."],
        )
        .named("winter-beds")
        .room(&json!({"archived": true}))
        .sub(&json!({"archived": true, "open": false})),
        kept(
            Row::new("p", "council", 3),
            8,
            OWNER,
            &[(PRIYA, OWNER), (TOMAS, NONE)],
            &["We vote on the new fence."],
        )
        .named("Council")
        .room(&mine)
        .room(&council),
        kept(
            Row::channel("council-seeds"),
            8,
            OWNER,
            &[(PRIYA, NONE)],
            &["The seed list is ready."],
        )
        .room(&mine)
        .room(&json!({"teamId": "demo-council-team"})),
        kept(
            Row::channel("potting"),
            8,
            OWNER,
            &[(INES, NONE), (SAM, NONE)],
            &["The pots are in the blue box."],
        )
        .named("potting-bench")
        .room(&mine),
        {
            let rid = "demo-diary";
            let note = "Sowed the radishes.";
            let own = one(rid, "maya", &MAYA, "08:00", note, &json!({}));
            read(Row::new("p", "diary", 1), vec![own])
                .named("garden-diary")
                .room(&mine)
                .sub(&json!({"roles": OWNER}))
        },
    ]
}
