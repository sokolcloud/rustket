//! The rooms that the scene `details` has on top of `files`: what a room says
//! of itself, and what the user set for it. All are read. The ids of the
//! messages are `<rid>-<word>`.

use serde_json::json;

use crate::changeable::one;
use crate::reading::{read, said};
use crate::rows::{INES, LEO, MAYA, PRIYA, Row, SAM, TOMAS, User, What, merge, message};

/// A discussion has an id for its name; people see [`QUESTION`].
const DISCUSSION: &str = "Kx3VbQ9sWm5TfJr7N";
const QUESTION: &str = "Which oven first?";

/// `row` with what these say in it from `hour` o'clock of the 21st on, two
/// minutes apart.
fn spoken(row: Row, hour: u32, all: &[(&User, &str)]) -> Row {
    let rid = row.rid().to_owned();
    let say = |(n, (from, text)): (usize, &(&User, &str))| {
        let at = format!("{hour:02}:{:02}", n * 2);
        one(&rid, &from.username, from, &at, text, &json!({}))
    };
    let messages = all.iter().enumerate().map(say).collect();
    read(row, messages)
}

/// The mill with the line that the server writes for the discussion in it,
/// before the two messages of either.
fn with_discussion(mut mill: Row) -> Row {
    let rid = mill.rid().to_owned();
    let what = What::System("discussion-created", QUESTION);
    let id = format!("{rid}-discussion");
    let mut line = message(&id, &rid, &TOMAS, "2026-12-21T04:58:00.000Z", &what);
    let about = json!({"drid": "demo-ovens", "dcount": 2, "dlm": "2026-12-21T05:02:00.000Z"});
    merge(&mut line, &about);
    mill.messages.insert(0, line);
    let count = mill.messages.len();
    mill.room(&json!({"msgs": count}))
}

pub fn rooms() -> Vec<Row> {
    let topic = "Flour, water and patience. Opening hours: https://example.com/mill/hours";
    let announcement = "The mill is closed on Friday.\n\
                        Orders until Wednesday: https://flour@example.org/orders\n\
                        Ask Tomás for a bag.";
    // About 1,500 characters.
    let description = format!(
        "How the mill works: https://example.com/mill/handbook\n\n{}\n\n{}",
        said(1, 31),
        said(2, 13)
    );
    vec![
        with_discussion(spoken(
            Row::channel("mill"),
            5,
            &[
                (&TOMAS, "The new stone turns."),
                (&MAYA, "It sounds better too."),
            ],
        ))
        .room(&json!({"topic": topic, "announcement": announcement,
                      "description": description})),
        spoken(
            Row::new("c", "ovens", 3),
            5,
            &[
                (&INES, "The small one is warm already."),
                (&TOMAS, "Then the small one."),
            ],
        )
        .room(
            &json!({"name": DISCUSSION, "fname": QUESTION, "prid": "demo-mill",
                      "topic": "mill"}),
        )
        .sub(&json!({"name": DISCUSSION, "fname": QUESTION, "prid": "demo-mill"})),
        spoken(
            Row::direct(&[LEO, PRIYA]),
            5,
            &[(&LEO, "Shall we meet at the gate?"), (&PRIYA, "At nine.")],
        ),
        spoken(
            Row::channel("rota"),
            4,
            &[(&SAM, "I take the early shift.")],
        )
        .sub(
            &json!({"mobilePushNotifications": "mentions", "mobilePrefOrigin": "subscription",
                    "muteGroupMentions": true, "hideMentionStatus": true}),
        ),
        spoken(
            Row::channel("night-shift"),
            4,
            &[(&LEO, "All quiet, the lights are off.")],
        )
        .sub(&json!({"disableNotifications": true})),
        spoken(
            Row::channel("recipes"),
            4,
            &[(&INES, "Less salt in the rye bread.")],
        )
        .sub(&json!({"f": true})),
    ]
}
