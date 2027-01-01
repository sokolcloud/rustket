//! What the scene `find` has beside `people`: people and rooms that Maya's
//! account does not hold, for the searches and the directory. The ids of the
//! messages are `<rid>-<word>`, or `<rid>-h001` and up.

use serde_json::json;

use crate::changeable::one;
use crate::reading::{read, talk};
use crate::rows::{INES, LEO, PRIYA, Row, SAM, TOMAS, User, user};

/// Shares the beginning of her names with the rooms called "garden…".
pub const GARDENIA: User = user("demo-gardenia", "gardenia", "Gardenia Holt");
/// The longest name here.
pub const BARNABY: User = user(
    "demo-barnaby",
    "barnaby",
    "Barnaby Octavian Featherstone-Applewhite of Lower Willowbrook",
);
pub const OTTO: User = user("demo-otto", "otto", "Otto Lindqvist");
/// Has no name but the user name.
pub const WREN: User = user("demo-wren", "wren", "");
/// The account is switched off.
pub const EDWIN: User = user("demo-edwin", "edwin", "Edwin Marsh");

/// What `demo-greenhouse` asks for.
pub const CODE: &str = "tulip-42";

/// `plot-01` and up: with the other channels more than two pages of the
/// directory.
const PLOTS: usize = 60;

pub fn people() -> Vec<User> {
    vec![GARDENIA, BARNABY, OTTO, WREN, EDWIN]
}

/// Maya is in these.
fn own() -> Vec<Row> {
    let say = |rid: &str, word: &str, from: &User, at: &str, text: &str| {
        one(rid, word, from, at, text, &json!({}))
    };
    let rid = "demo-garden-tools";
    let tools = vec![
        say(rid, "sam", &SAM, "06:10", "The rake has a new handle."),
        say(rid, "ines", &INES, "06:20", "Thank you, Sam."),
    ];
    let rid = "demo-garden";
    let garden = vec![
        say(rid, "ines", &INES, "08:40", "The beans are up."),
        say(rid, "leo", &LEO, "08:44", "I bring the poles."),
    ];
    let harvest = talk(
        "demo-harvest",
        3,
        ("2026-12-02T09:00:00Z", 600),
        &[PRIYA, TOMAS],
        |_| 1,
    );
    vec![
        read(Row::channel("garden"), garden),
        read(Row::channel("garden-tools"), tools).sub(&json!({"open": false})),
        // As the server archives a room, the subscription is hidden too.
        read(Row::channel("harvest"), harvest)
            .room(&json!({"archived": true}))
            .sub(&json!({"archived": true, "open": false})),
    ]
}

/// Maya is in none of these.
fn others() -> Vec<Row> {
    let party = talk(
        "demo-garden-party",
        12,
        ("2026-12-20T09:00:00Z", 900),
        &[GARDENIA, LEO, OTTO],
        |n| 1 + n % 2,
    );
    let words = |rid: &str, all: &[(&str, &User, &str)]| {
        let one = |(n, (word, from, text)): (usize, &(&str, &User, &str))| {
            let at = format!("07:{:02}", n * 2);
            one(rid, word, from, &at, text, &json!({}))
        };
        all.iter().enumerate().map(one).collect::<Vec<_>>()
    };
    let greenhouse = [
        ("barnaby", &BARNABY, "Who left the door open?"),
        ("wren", &WREN, "It was the wind."),
    ];
    let gazette = [
        ("priya", &PRIYA, "The gate closes at eight."),
        ("tomas", &TOMAS, "The path is clear again."),
    ];
    let long = [("otto", &OTTO, "We take the early train.")];
    let orchard = [("gardenia", &GARDENIA, "Twelve baskets today.")];
    let ladders = [("leo", &LEO, "Two ladders, one short.")];
    let benches = [
        ("gardenia", &GARDENIA, "Along the wall?"),
        ("leo", &LEO, "Two fit there."),
    ];
    let pond = [("sam", &SAM, "The pond is frozen.")];
    let safe = [("priya", &PRIYA, "The new safe is in.")];
    let team = "demo-orchard-team";
    let long_name = "a-trip-to-the-coast-with-everybody-who-helped-us-in-the-fields-and-in-the-\
                     kitchen-through-the-long-wet-summer";
    let question = "Where do the benches go?";
    let row = |row: Row, all: &[(&str, &User, &str)]| {
        let messages = words(row.rid(), all);
        read(row, messages).left()
    };
    vec![
        read(Row::channel("garden-party"), party).left(),
        row(Row::channel("greenhouse"), &greenhouse).asks(CODE),
        row(Row::channel("gazette"), &gazette).room(&json!({"ro": true})),
        row(Row::channel("coast"), &long).named(long_name),
        row(Row::new("c", "orchard", 4), &orchard)
            .named("Orchard")
            .room(&json!({"teamId": team, "teamMain": true})),
        row(Row::channel("ladders"), &ladders).room(&json!({"teamId": team})),
        row(Row::new("c", "benches", 3), &benches).room(
            &json!({"name": "Wm4RzKc8TnYp2LxQd", "fname": question, "prid": "demo-garden-party",
                    "topic": "garden-party"}),
        ),
        row(Row::channel("pond"), &pond).room(&json!({"archived": true})),
        row(Row::new("p", "safe", 3), &safe).named("safe-keys"),
    ]
}

pub fn rooms() -> Vec<Row> {
    let plot = |n: usize| Row::new("c", &format!("plot-{n:02}"), 1 + n % 5).left();
    let mut all = own();
    all.extend(others());
    all.extend((1..=PLOTS).map(plot));
    all
}
