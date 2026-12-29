//! The room of the scene `threads`, in the place of the `demo-threads` of
//! `reading`: a thread of every kind and more of them than a page of the
//! list. The ids of the messages are `<rid>-<word>`, those of the replies
//! `<rid>-<word>-r1` and up.

use serde_json::{Value, json};

use crate::changeable::one;
use crate::reading::{read, said, talk};
use crate::rows::{INES, LEO, MAYA, Mention, PRIYA, Row, SAM, TOMAS, User, mention, merge};

const RID: &str = "demo-threads";

/// How many threads the room has that are made by a rule.
const MANY: usize = 30;

/// How many replies `demo-threads-long` has.
const LONG: usize = 120;

/// A message with its replies, who and when. `follows`: Maya follows the
/// thread, whether or not she wrote in it.
fn thread(mut parent: Value, replies: Vec<Value>, follows: bool) -> Vec<Value> {
    let mut who = vec![parent["u"]["_id"].clone()];
    let maya = follows.then(|| json!(MAYA.id));
    for id in replies.iter().map(|m| m["u"]["_id"].clone()).chain(maya) {
        if !who.contains(&id) {
            who.push(id);
        }
    }
    let last = replies.last().map(|m| m["ts"].clone());
    merge(
        &mut parent,
        &json!({"tcount": replies.len(), "tlm": last, "replies": who, "_updatedAt": last}),
    );
    let mut all = vec![parent];
    all.extend(replies);
    all
}

fn plain(word: &str, from: &User, at: &str, text: &str) -> Value {
    one(RID, word, from, at, text, &json!({}))
}

/// Reply `word` (`one-r1`) to the message before its last `-`.
fn answer(word: &str, from: &User, at: &str, text: &str) -> Value {
    let parent = word.rsplit_once('-').map_or(word, |(parent, _)| parent);
    let more = json!({"tmid": format!("{RID}-{parent}")});
    one(RID, word, from, at, text, &more)
}

/// Threads `t01` and up, two hours apart from the 15th 08:00, each with one
/// reply; Maya follows every third.
fn many() -> Vec<Value> {
    let people = [LEO, PRIYA, TOMAS, INES, SAM];
    let of = |n: usize| {
        let (day, hour) = (15 + (n - 1) / 6, 8 + (n - 1) % 6 * 2);
        let at = |minute: u32| format!("2026-12-{day:02}T{hour:02}:{minute:02}");
        let (from, by) = (&people[n % 5], &people[(n + 1) % 5]);
        let parent = plain(&format!("t{n:02}"), from, &at(0), &said(n, 1));
        let reply = answer(&format!("t{n:02}-r1"), by, &at(30), &said(n + 7, 1));
        thread(parent, vec![reply], n.is_multiple_of(3))
    };
    (1..=MANY).flat_map(of).collect()
}

fn long() -> Vec<Value> {
    let people = [LEO, MAYA, INES, SAM];
    let of = |n: usize| {
        let minute = 7 * 60 + 9 + n;
        let at = format!("{:02}:{:02}", minute / 60, minute % 60);
        let word = format!("long-r{n:03}");
        answer(&word, &people[(n - 1) % 4], &at, &said(n, 1 + n % 2))
    };
    let parent = plain("long", &LEO, "07:00", "Which shelf goes where?");
    thread(parent, (1..=LONG).map(of).collect(), true)
}

fn removed() -> Vec<Value> {
    let by = json!({"_id": SAM.id, "username": SAM.username});
    let mut parent = plain("removed", &SAM, "10:34", "");
    merge(
        &mut parent,
        &json!({"t": "rm", "editedAt": "2026-12-21T10:39:00.000Z", "editedBy": by,
                "attachments": [], "reactions": {}}),
    );
    let replies = vec![
        answer("removed-r1", &LEO, "10:36", "We need two more hooks."),
        answer("removed-r2", &INES, "10:38", "I have some at home."),
    ];
    thread(parent, replies, false)
}

pub fn room() -> Row {
    let mut far = thread(
        plain(
            "far",
            &INES,
            "2026-12-14T09:00",
            "Where did the old lanterns go?",
        ),
        vec![
            answer("far-r1", &LEO, "11:14", "They hang in the attic."),
            answer("far-r2", &PRIYA, "11:15", "I bring them down."),
        ],
        false,
    );
    let mut messages = many();
    messages.append(&mut far);
    // One message an hour, up to the 20th 21:00.
    let people = [LEO, INES, MAYA, SAM, PRIYA];
    messages.extend(talk(
        RID,
        60,
        ("2026-12-18T10:00:00Z", 3_600),
        &people,
        |n| 1 + n % 2,
    ));
    messages.extend(long());
    messages.extend(thread(
        plain("one", &PRIYA, "10:20", "Is the paint dry?"),
        vec![answer("one-r1", &SAM, "10:24", "Almost.")],
        false,
    ));
    let alone = "The ladder is back in the shed.";
    messages.push(plain("alone", &INES, "10:30", alone));
    messages.extend(removed());
    let mut shown = answer("shown-r2", &TOMAS, "10:44", "On Friday, for everybody.");
    shown["tshow"] = json!(true);
    messages.extend(thread(
        plain("shown", &LEO, "10:40", "When do we open?"),
        vec![
            answer("shown-r1", &PRIYA, "10:42", "This week, I think."),
            shown,
        ],
        false,
    ));
    let mut asked = answer("mention-r1", &INES, "10:55", "do you have the key?");
    mention(&mut asked, Mention::Me, &MAYA);
    messages.extend(thread(
        plain("mention", &TOMAS, "10:50", "The store room is locked."),
        vec![asked],
        true,
    ));
    messages.extend(thread(
        plain("own", &MAYA, "11:00", "I bring cake at three."),
        vec![answer("own-r1", &LEO, "11:05", "Then I make the tea.")],
        true,
    ));
    messages.extend(thread(
        plain("followed", &PRIYA, "11:08", "The plan hangs in the hall."),
        vec![answer("followed-r1", &TOMAS, "11:10", "I took a picture.")],
        true,
    ));
    let last = "See you on Friday.";
    messages.push(plain("last", &SAM, "11:20", last));
    messages.sort_by_key(|m| m["ts"].as_str().map(str::to_owned));

    let unread = ["mention", "own"].map(|word| format!("{RID}-{word}"));
    let mentions = &unread[..1];
    // The mark is that of the two threads.
    let marks = json!({"alert": true, "tunread": unread, "tunreadUser": mentions,
                       "ls": "2026-12-21T11:30:00.000Z"});
    read(Row::channel("threads"), messages)
        .named("roadmap")
        .sub(&marks)
}
