//! What the scene `search` has on top of `details`: rooms whose messages hold
//! the words to search for, and a room with more than a page of each of its
//! lists. All are read. The words are invented and stand nowhere else; the
//! tables at the head of `scenes.rs` say where.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};

use crate::changeable::one;
use crate::files::{File, long_name, samples};
use crate::reading::{read, said, talk};
use crate::rows::{
    INES, LEO, MAYA, Mention, PRIYA, Row, SAM, TOMAS, User, What, encrypted, mention, merge,
    message, paragraphs,
};

const BOATHOUSE: &str = "demo-boathouse";
/// The messages of the boathouse, one an hour, without the reply.
const MANY: usize = 400;
/// The pinned, the starred and the mentioning messages of the noticeboard.
const LISTED: usize = 30;
/// The files of each kind in the storehouse.
const HELD: usize = 27;
/// The discussions of the forum, and the rooms of the guild that the server
/// lists.
const ROOMS: usize = 30;

const COPPERWICK: &str = "Ask for the copperwick at the gate.";

/// `n` times `minutes` after the 21st 00:00, or before it.
fn at(n: usize, minutes: i64) -> String {
    let day = DateTime::parse_from_rfc3339("2026-12-21T00:00:00Z").unwrap_or_default();
    let n = i64::try_from(n).unwrap_or_default();
    let at: DateTime<Utc> = day.to_utc() + TimeDelta::minutes(n * minutes);
    at.format("%Y-%m-%dT%H:%M").to_string()
}

fn put(m: &mut Value, text: &str) {
    m["msg"] = json!(text);
    m["md"] = paragraphs(text);
}

/// The messages that hold the words of one room.
fn boathouse(files: &mut Vec<File>) -> Row {
    let people = [MAYA, LEO, PRIYA, TOMAS, INES, SAM];
    let first = "2026-12-04T08:00:00Z";
    let mut all = talk(BOATHOUSE, MANY, (first, 3_600), &people, |n| 1 + n % 3);
    for (n, m) in (1..).zip(&mut all) {
        let mut text = said(n, 1 + n % 3);
        if n % 6 == 0 {
            text.push_str("\nThe marrowick goes back on Monday.");
        }
        if n % 13 == 0 {
            text.push_str(&format!("\n{COPPERWICK}"));
        }
        let more = match n {
            140 => "Somebody left a quorley under the stairs.",
            370 => "And at the very end, a thrumble.",
            386 => "The pellowe is mended.",
            388 => "🎉 The larkspire: שלום, ברוכים הבאים 🛶",
            391 => "I hung the grindlow over the door.",
            395 => "There is a tindleby on the roof.",
            _ => "",
        };
        if n == 370 {
            text = said(n, 32);
        }
        if !more.is_empty() {
            text = format!("{text}\n{more}");
        }
        put(m, &text);
    }
    let id = |n: usize| format!("{BOATHOUSE}-h{n:03}");
    if let Some(m) = all.get_mut(385) {
        let by = json!({"_id": m["u"]["_id"], "username": m["u"]["username"]});
        let edited = "2026-12-20T10:00:00.000Z";
        merge(
            m,
            &json!({"editedAt": edited, "editedBy": by, "_updatedAt": edited}),
        );
    }
    // Two messages with nothing but a file.
    let [.., (_, mime, pdf)] = samples();
    for (n, name, caption) in [
        (376, "bow.pdf", Some("A sedgeling for the bow")),
        (379, "ormolute.pdf", None),
    ] {
        let file = File::new(
            &format!("{}-file", id(n)),
            BOATHOUSE,
            name,
            mime,
            pdf.clone(),
        );
        if let Some(m) = all.get_mut(n - 1) {
            m["msg"] = json!("");
            m.as_object_mut().map(|m| m.remove("md"));
            merge(m, &file.fields(None, caption));
        }
        files.push(file);
    }
    let when = "2026-12-20T07:00";
    let more = json!({"tmid": id(382)});
    let reply = one(
        BOATHOUSE,
        "h382-r1",
        &INES,
        when,
        "Under the fennimore.",
        &more,
    );
    if let Some(m) = all.get_mut(381) {
        merge(
            m,
            &json!({"tcount": 1, "tlm": reply["ts"], "_updatedAt": reply["ts"],
                    "replies": [m["u"]["_id"], INES.id]}),
        );
    }
    all.push(reply);
    all.sort_by_key(|m| m["ts"].as_str().map(str::to_owned));
    read(Row::channel("boathouse"), all)
}

/// `h001` to `h030` are pinned, `h011` to `h040` starred and all but every
/// fourth mention Maya; the reply and the file are all three.
fn noticeboard(files: &mut Vec<File>) -> Row {
    let rid = "demo-noticeboard";
    let people = [LEO, PRIYA, TOMAS, INES, SAM];
    let first = "2026-12-18T08:00:00Z";
    let mut all = talk(rid, LISTED + 10, (first, 1_800), &people, |_| 1);
    let parent = all[0]["_id"].clone();
    let extra = |word: &str, more: &Value| {
        let text = "this one too";
        one(rid, word, &LEO, "2026-12-19T10:00", text, more)
    };
    let (_, mime, picture) = samples()[0].clone();
    let file = File::new(
        &format!("{rid}-file-file"),
        rid,
        "notice.jpg",
        mime,
        picture,
    );
    let reply = extra("reply", &json!({"tmid": parent}));
    merge(
        &mut all[0],
        &json!({"tcount": 1, "tlm": reply["ts"], "_updatedAt": reply["ts"],
                "replies": [LEO.id]}),
    );
    let with_file = extra("file", &file.fields(None, None));
    files.push(file);
    let count = all.len();
    all.extend([reply, with_file]);
    for (n, m) in (1..).zip(&mut all) {
        let both = n > count;
        if n % 6 == 0 && !both {
            let text = format!("{} {COPPERWICK}", said(n, 1));
            put(m, &text);
        }
        // The two at the end are beyond the 30.
        if both || n % 4 != 0 {
            mention(m, Mention::Me, &MAYA);
        }
        if both || n <= LISTED {
            let by = json!({"_id": PRIYA.id, "username": PRIYA.username});
            let pinned = json!({"pinned": true, "pinnedAt": "2026-12-20T09:00:00.000Z",
                                "pinnedBy": by});
            merge(m, &pinned);
        }
        if both || n > count - LISTED {
            m["starred"] = json!([{"_id": MAYA.id}]);
        }
    }
    read(Row::channel("noticeboard"), all)
}

/// A private group with [`HELD`] files of each kind, the kinds in turn.
fn storehouse(files: &mut Vec<File>) -> Row {
    let rid = "demo-storehouse";
    let people = [PRIYA, TOMAS, MAYA, INES, SAM, LEO];
    let names = ["crate", "wheel", "bell", "list", "plan"];
    let samples = samples();
    let mut all = vec![];
    for n in 0..HELD * samples.len() {
        let (kind, n) = (n % samples.len(), n / samples.len() + 1);
        let (ext, mime, content) = samples[kind].clone();
        let word = names[kind];
        let name = match (word, n) {
            ("crate", HELD) => String::new(),
            ("list", HELD) => "  ".into(),
            ("plan", HELD) => "\u{202e}\u{2066}\u{200b}".into(),
            ("bell", HELD) => long_name(),
            _ => format!("{word}-{n:02}.{ext}"),
        };
        let word = format!("{word}-{n:02}");
        let file = File::new(&format!("{rid}-{word}-file"), rid, &name, mime, content);
        let when = at(HELD * samples.len() - all.len(), -10);
        let from = &people[all.len() % people.len()];
        all.push(one(rid, &word, from, &when, "", &file.fields(None, None)));
        files.push(file);
    }
    let text = format!("Everything is in here. {COPPERWICK}");
    all.push(one(rid, "last", &TOMAS, "06:30", &text, &json!({})));
    read(Row::new("p", "storehouse", 6), all)
}

/// A direct message with a picture.
fn direct(files: &mut Vec<File>) -> Row {
    let rid = "demo-dm-ines";
    let (_, mime, picture) = samples()[0].clone();
    let file = File::new(&format!("{rid}-oar-file"), rid, "oar.jpg", mime, picture);
    let none = json!({});
    let all = vec![
        one(rid, "ines", &INES, "06:40", COPPERWICK, &none),
        one(rid, "oar", &INES, "06:42", "", &file.fields(None, None)),
        one(rid, "own", &MAYA, "06:44", "I have the copperwick.", &none),
    ];
    files.push(file);
    read(Row::direct(&[INES]), all)
}

/// The channel with its discussions, of which Maya is in every sixth, from
/// the first on.
fn forum() -> Vec<Row> {
    let rid = "demo-forum";
    let things = ["ropes", "oars", "sails"];
    let (mut lines, mut rooms) = (vec![], vec![]);
    for n in 1..=ROOMS {
        let title = format!("Who takes the {}, number {n}?", things[n % things.len()]);
        let (drid, from) = (format!("{rid}-{n:02}"), [TOMAS, LEO, PRIYA][n % 3].clone());
        let name = format!("Rk{n:02}VbQ9sWm5TfJr");
        let word = |i: usize| ["first", "second", "third"][i];
        let mut messages: Vec<_> = (0..1 + n % 3)
            .map(|i| {
                let when = at((ROOMS - n) * 4 + 3 - i, -20);
                let from = [LEO, INES, SAM][i].clone();
                one(&drid, word(i), &from, &when, &said(n + i, 1), &json!({}))
            })
            .collect();
        if n == 1 {
            put(&mut messages[0], COPPERWICK);
        }
        let (count, last) = (messages.len(), messages[messages.len() - 1]["ts"].clone());
        let when = format!("{}:00.000Z", at((ROOMS - n) * 4 + 4, -20));
        let what = What::System("discussion-created", &title);
        let mut line = message(&format!("{rid}-d{n:02}"), rid, &from, &when, &what);
        merge(
            &mut line,
            &json!({"drid": drid, "dcount": count, "dlm": last}),
        );
        lines.push(line);
        let about = json!({"name": name, "fname": title, "prid": rid});
        let row = read(Row::new("c", &format!("forum-{n:02}"), 3), messages)
            .room(&about)
            .room(&json!({"topic": "forum"}))
            .sub(&about);
        rooms.push(if n % 6 == 1 { row } else { row.left() });
    }
    let last = "Thirty questions, and the kettle is on.";
    lines.push(one(rid, "last", &SAM, "06:50", last, &json!({})));
    let mut all = vec![read(Row::channel("forum"), lines)];
    all.append(&mut rooms);
    all
}

/// A team with its rooms. Maya is a member like others: of its private rooms
/// the server lists hers alone.
fn guild() -> Vec<Row> {
    let team = "demo-guild-team";
    let trades = ["loom", "kiln", "forge", "press", "bench"];
    let room = |n: usize| {
        let name = format!("guild-{}-{n:02}", trades[n % trades.len()]);
        // The last two are not hers.
        let private = n > ROOMS || n == 15;
        let row = Row::new(if private { "p" } else { "c" }, &name, 3 + n % 4);
        let rid = row.rid().to_owned();
        let from = [TOMAS, PRIYA, LEO][n % 3].clone();
        let text = match n {
            1..=8 => COPPERWICK.to_owned(),
            12 => "The dunmallow is in the second drawer.".into(),
            _ => said(n, 1),
        };
        let messages = vec![one(&rid, "only", &from, &at(n, -30), &text, &json!({}))];
        let row = read(row, messages).room(&json!({"teamId": team}));
        let inside = n.is_multiple_of(5) || n % 5 == 2 || n < 15;
        if inside && n <= ROOMS {
            row
        } else {
            row.left()
        }
    };
    let none = json!({});
    let main = vec![one(
        "demo-guild",
        "tomas",
        &TOMAS,
        "06:55",
        COPPERWICK,
        &none,
    )];
    let main = read(Row::channel("guild"), main)
        .named("Guild")
        .room(&json!({"teamId": team, "teamMain": true}));
    let mut all = vec![main];
    all.extend((1..=ROOMS + 2).map(room));
    all
}

/// Maya is in neither: she may look at the channel, and nothing tells her of
/// the private team.
fn others() -> Vec<Row> {
    let say = |rid: &str, n: usize, from: &User, text: &str| {
        let when = format!("06:{:02}", n * 2);
        one(rid, &format!("h{n:03}"), from, &when, text, &json!({}))
    };
    let rid = "demo-lookout";
    let lookout = vec![
        say(rid, 1, &LEO, "The hazelwort grows up to the railing."),
        say(rid, 2, &SAM, "You can see the whole river."),
        say(rid, 3, &LEO, "Cut the hazelwort, and it comes back."),
    ];
    let rid = "demo-strongroom";
    let strongroom = vec![say(rid, 1, &PRIYA, "The ironquill is locked away.")];
    vec![
        read(Row::channel("lookout"), lookout).left(),
        read(Row::new("p", "strongroom", 3), strongroom)
            .room(&json!({"teamId": "demo-strongroom-team", "teamMain": true}))
            .left(),
    ]
}

/// An encrypted room with a message from before it was one.
fn attic() -> Row {
    let rid = "demo-attic";
    let text = "The wexcombe stands by the door.";
    let mut all = vec![one(rid, "h001", &SAM, "05:00", text, &json!({}))];
    for (n, from) in [(2, &SAM), (3, &MAYA)] {
        let when = format!("2026-12-21T05:{:02}:00.000Z", n * 2);
        all.push(message(
            &format!("{rid}-h{n:03}"),
            rid,
            from,
            &when,
            &What::Encrypted,
        ));
    }
    encrypted(read(Row::new("p", "attic", 3), all))
}

/// The rooms of the scene and what the server holds for them.
pub fn rooms() -> (Vec<Row>, Vec<File>) {
    let mut files = vec![];
    let mut rows = vec![
        boathouse(&mut files),
        noticeboard(&mut files),
        storehouse(&mut files),
        direct(&mut files),
        attic(),
    ];
    rows.extend(forum());
    rows.extend(guild());
    rows.extend(others());
    (rows, files)
}
