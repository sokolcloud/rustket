//! The rooms of the scene `people` beside those of `threads`: what Maya may do
//! to a member differs from room to room and from member to member. The ids of
//! the messages are `<rid>-<username>`.

use serde_json::json;

use crate::changeable::one;
use crate::reading::read;
use crate::rows::{INES, LEO, MAYA, NILS, PRIYA, Row, SAM, TOMAS, User};

const OWNER: &[&str] = &["owner"];
const MODERATOR: &[&str] = &["moderator"];
const LEADER: &[&str] = &["leader"];

/// `row` with these people and a message by each, Maya's first, every two
/// minutes of `hour` on the 21st.
fn crew(row: Row, hour: u32, role: &[&str], others: &[(User, &[&str], &str)]) -> Row {
    let rid = row.rid().to_owned();
    let say = |n: usize, from: &User, text: &str| {
        let at = format!("{hour:02}:{:02}", n * 2);
        one(&rid, &from.username, from, &at, text, &json!({}))
    };
    let mut messages = vec![say(0, &MAYA, "Good morning, everybody.")];
    let theirs = others.iter().zip(1..);
    messages.extend(theirs.map(|((from, _, text), n)| say(n, from, text)));
    let members: Vec<_> = others.iter().map(|(u, r, _)| (u.clone(), *r)).collect();
    read(row, messages)
        .sub(&json!({"roles": role}))
        .with(&members)
}

pub fn rooms() -> Vec<Row> {
    let made_by = |user: &User| json!({"u": user.json()});
    vec![
        crew(
            Row::channel("people"),
            10,
            OWNER,
            &[
                (PRIYA, OWNER, "The new badges are here."),
                (INES, MODERATOR, "I water the plants on Mondays."),
                (LEO, LEADER, "The bell works again."),
                (SAM, &[], "Who has the spare key?"),
                (TOMAS, &[], "Not me this time."),
                (NILS, &[], "It is in the drawer."),
            ],
        )
        .named("front-desk")
        .room(&made_by(&PRIYA))
        .room(&json!({"muted": [TOMAS.username]})),
        crew(
            Row::new("p", "moderated", 4),
            8,
            MODERATOR,
            &[
                (PRIYA, OWNER, "Three keys, three hooks."),
                (LEO, &[], "I cut one more."),
                (SAM, &[], "The blue one sticks."),
            ],
        )
        .named("office-keys")
        .room(&made_by(&PRIYA)),
        crew(
            Row::new("p", "alone", 3),
            7,
            OWNER,
            &[
                (INES, MODERATOR, "The sea or the hills?"),
                (TOMAS, &[], "The hills, please."),
            ],
        )
        .named("holiday-plans")
        .room(&made_by(&MAYA)),
        crew(
            Row::channel("crew"),
            6,
            OWNER,
            &[
                (LEO, MODERATOR, "We start with the big table."),
                (SAM, &[], "I bring the varnish."),
            ],
        )
        .named("Crew")
        .room(&made_by(&MAYA))
        .room(&json!({"teamId": "demo-crew-team", "teamMain": true})),
    ]
}
