//! Threads: what is read, listed, followed and refused, what a reply and a
//! deletion do and tell, the controls, and the scene `threads` through the
//! facade.

use rustket_ffi::{
    Delivery, FollowState, Room, RoomClosedReason, SendOptions, ThreadFilter, ThreadList,
    ThreadListObserver, ThreadListSnapshot,
};

use super::changes::{of_message, of_room, of_sub};
use super::reading::{Quiet, Raw, date, ids, list};
use super::sending::{Socket, names};
use super::*;

const RID: &str = "demo-threads";
const READ: &str = "/api/v1/chat.readThread";

/// `demo-threads-<word>`.
fn of(word: &str) -> String {
    format!("{RID}-{word}")
}

fn all_of(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| of(word)).collect()
}

/// The list as it is at the start: `far`, the words, `t30` to `t01`.
fn listed() -> Vec<String> {
    let mut all = all_of(&[
        "far", "followed", "own", "mention", "shown", "removed", "one", "long",
    ]);
    all.extend((1..=30).rev().map(|n| of(&format!("t{n:02}"))));
    all
}

impl Raw {
    fn replies(&self, tmid: &str, more: &str) -> Value {
        self.ok(&format!("chat.getThreadMessages?tmid={tmid}{more}"))
    }

    fn threads(&self, rid: &str, more: &str) -> Value {
        self.ok(&format!("chat.getThreadsList?rid={rid}{more}"))
    }

    fn follow(&self, id: &str, on: bool) {
        let what = if on {
            "chat.followMessage"
        } else {
            "chat.unfollowMessage"
        };
        self.done(what, &json!({"mid": id}));
    }

    /// The followers of a parent.
    fn followers(&self, id: &str) -> Vec<Value> {
        list(&self.message(id)["replies"])
    }

    /// `tunread`, `tunreadUser` and `tunreadGroup`.
    fn unread(&self, rid: &str) -> [Vec<Value>; 3] {
        let sub = self.sub(rid);
        ["tunread", "tunreadUser", "tunreadGroup"].map(|key| list_or_none(&sub[key]))
    }

    fn reply(&self, id: &str, tmid: &str, tshow: bool) -> Value {
        let m = json!({"_id": id, "rid": RID, "msg": "Mine", "tmid": tmid, "tshow": tshow});
        self.done("chat.sendMessage", &json!({"message": m}))["message"].clone()
    }
}

fn list_or_none(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

fn page(answer: &Value) -> [&Value; 3] {
    ["count", "offset", "total"].map(|key| &answer[key])
}

impl Program {
    /// A server of `threads` whose sockets hear before the answer comes.
    fn threaded(&self) -> (u64, Raw) {
        let (id, url) = self.server("threads");
        self.echo(id, "before");
        (id, Raw::new(&url))
    }

    /// The id of somebody's reply.
    fn replies(&self, id: u64, to: &str, from: &str, more: &str) -> String {
        let query = format!("do=reply&rid={RID}&tmid={to}&from={from}&text=Hello{more}");
        let made = self.room(id, &query);
        made["id"].as_str().unwrap().to_owned()
    }

    fn prefer(&self, id: u64, value: &str) {
        let key = "alsoSendThreadToChannel";
        let path = format!("/__mock/preference?id={id}&key={key}&value={value}");
        self.ok("POST", &path);
    }
}

/// The table at the head of `scenes.rs`.
#[test]
fn the_room_of_threads_is_as_its_table_says() {
    let p = Program::start();
    let (_, raw) = p.threaded();
    let sub = raw.sub(RID);
    assert_eq!(
        (&sub["name"], &sub["alert"]),
        (&json!("roadmap"), &json!(true))
    );
    let mention = json!([of("mention")]);
    assert_eq!(sub["tunread"], json!([of("mention"), of("own")]));
    assert_eq!((&sub["tunreadUser"], &sub["unread"]), (&mention, &json!(0)));

    let me = json!("demo-maya");
    #[rustfmt::skip]
    let table = [
        // The word, whose, its replies, whether Maya follows.
        ("far", "ines", 2, false), ("long", "leo", 120, true), ("one", "priya", 1, false),
        ("removed", "sam", 2, false), ("shown", "leo", 2, false), ("mention", "tomas", 1, true),
        ("own", "maya", 1, true), ("followed", "priya", 1, true), ("t01", "priya", 1, false),
        ("t30", "leo", 1, true),
    ];
    for (word, from, count, follows) in table {
        let m = raw.message(&of(word));
        assert_eq!(m["u"]["username"], from, "{word}");
        assert_eq!(m["tcount"], count, "{word}");
        assert_eq!(list(&m["replies"]).contains(&me), follows, "{word}");
        // The parent knows its replies.
        let replies = list(&raw.replies(&of(word), "&count=100&sort={\"ts\":-1}")["messages"]);
        assert_eq!(replies.len(), count.min(100), "{word}");
        assert_eq!(m["tlm"], replies[0]["ts"], "{word}");
        for reply in &replies {
            assert!(list(&m["replies"]).contains(&reply["u"]["_id"]), "{word}");
        }
    }
    assert!(raw.message(&of("alone")).get("tcount").is_none());
    assert_eq!(raw.message(&of("removed"))["t"], "rm");
    assert_eq!(raw.message(&of("shown-r2"))["tshow"], true);
    assert_eq!(raw.message(&of("mention-r1"))["tmid"], of("mention"));

    // The oldest parent is on none of the first pages; the room shows one
    // reply alone.
    let first = raw.ok(&format!(
        "rooms.history?roomId={RID}&count=100&showThreadMessages=false"
    ));
    let first = list(&first["messages"]);
    assert_eq!(first[0]["_id"], of("last"));
    assert!(!ids(&first).contains(&of("far")));
    let shown = first.iter().filter(|m| m.get("tmid").is_some());
    let shown: Vec<_> = shown.map(|m| m["_id"].clone()).collect();
    assert_eq!(shown, [of("shown-r2")]);
    let room = raw.info(RID);
    assert_eq!(room["lastMessage"]["_id"], of("last"));
    // 101 that the room shows and the other replies.
    assert_eq!(room["msgs"], 260);

    // `reading` and `changes` keep theirs.
    let (_, url) = p.server("changes");
    assert_eq!(Raw::new(&url).messages(RID).len(), 8);
}

#[test]
fn a_thread_comes_in_pages() {
    let p = Program::start();
    let (_, raw) = p.threaded();
    let long = of("long");
    let number = |n: usize| of(&format!("long-r{n:03}"));
    // The oldest first, 50 without a count, the parent not among them.
    let first = raw.replies(&long, "");
    assert_eq!(page(&first), [50, 0, 120]);
    assert!(
        ids(&list(&first["messages"]))
            .into_iter()
            .eq((1..=50).map(number))
    );
    let newest = "&sort={\"ts\":-1}&offset=50&count=60";
    let second = raw.replies(&long, newest);
    assert_eq!(page(&second), [60, 50, 120]);
    assert!(
        ids(&list(&second["messages"]))
            .into_iter()
            .eq((11..=70).rev().map(number))
    );
    let end = raw.replies(&long, "&offset=100&count=0");
    assert_eq!(page(&end), [20, 100, 120]);
    assert_eq!(page(&raw.replies(&long, "&count=500")), [100, 0, 120]);
    assert_eq!(page(&raw.replies(&long, "&offset=500")), [0, 500, 120]);
    // Neither a message without replies nor a reply has any.
    for word in ["alone", "one-r1"] {
        assert_eq!(page(&raw.replies(&of(word), "")), [0, 0, 0], "{word}");
    }
}

#[test]
fn the_list_of_threads_is_filtered_and_paged() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    let words = |more: &str| ids(&list(&raw.threads(RID, more)["threads"]));
    assert_eq!(words(""), listed());
    let second = raw.threads(RID, "&offset=25&count=25");
    assert_eq!(page(&second), [13, 25, 38]);
    assert_eq!(ids(&list(&second["threads"])), listed()[25..]);

    let mut follows = all_of(&["followed", "own", "mention", "long"]);
    follows.extend((1..=10).rev().map(|n| of(&format!("t{:02}", n * 3))));
    assert_eq!(words("&type=following"), follows);
    let some = raw.threads(RID, "&type=following&count=3&offset=2");
    assert_eq!(page(&some), [3, 2, 14]);
    assert_eq!(words("&type=unread"), all_of(&["own", "mention"]));
    // Whatever the case; only the parent's text counts, and as it is.
    assert_eq!(words("&text=LANTERNS"), [of("far")]);
    assert_eq!(words("&text=lanterns&type=following"), [""; 0]);
    assert_eq!(words("&text=attic"), [""; 0]);
    assert_eq!(words("&text=.*"), [""; 0]);
    // An empty parameter is none.
    assert_eq!(words("&type=&text=").len(), 38);

    // A reply moves its thread to the front.
    p.replies(id, &of("t02"), "sam", "");
    assert_eq!(words("&count=2"), all_of(&["t02", "far"]));
    // One whose reply is deleted stays, with a count of none.
    p.room(id, &format!("do=delete&rid={RID}&id={}", of("one-r1")));
    assert!(words("").contains(&of("one")));
    assert_eq!(raw.message(&of("one"))["tcount"], 0);
    // A channel's threads can be read by who is not in it.
    assert_eq!(page(&raw.threads("demo-outside", "")), [0, 0, 0]);
}

#[test]
fn a_thread_is_read_alone() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    let mut socket = Socket::new(&p, id, &raw);
    let read = |word: &str| raw.done("chat.readThread", &json!({"tmid": of(word)}));
    let before = raw.sub(RID)["ls"].clone();
    assert_eq!(read("mention"), json!({"success": true}));
    let own = vec![json!(of("own"))];
    assert_eq!(raw.unread(RID), [own, vec![], vec![]]);
    assert_eq!(raw.sub(RID)["alert"], true);
    assert_eq!(names(&socket.heard()), [of_sub(RID)]);
    // The last one takes the mark along; what was seen of the room stays.
    read("own");
    let sub = raw.sub(RID);
    assert_eq!((&sub["alert"], &sub["ls"]), (&json!(false), &before));
    assert_eq!(names(&socket.heard()), [of_sub(RID)]);

    let mut reads = list(&p.ok("GET", &format!("/__mock/reads?id={id}"))["reads"]);
    for read in &mut reads {
        assert!(
            read.as_object_mut()
                .unwrap()
                .remove("atMs")
                .unwrap()
                .is_i64()
        );
    }
    let entry = |word: &str| {
        json!({"rid": RID, "tmid": of(word), "readThreads": false,
               "newest": of(&format!("{word}-r1"))})
    };
    assert_eq!(reads, [entry("mention"), entry("own")]);

    p.answer(id, "read", "error");
    let tmid = json!({"tmid": of("own")});
    assert_eq!(raw.post("chat.readThread", &tmid).unwrap().0, 500);
    p.answer(id, "read", "cut");
    assert!(raw.post("chat.readThread", &tmid).is_none());
    assert_eq!(
        list(&p.ok("GET", &format!("/__mock/reads?id={id}"))["reads"]).len(),
        2
    );
}

#[test]
fn a_thread_is_followed_and_left() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    let mut socket = Socket::new(&p, id, &raw);
    let me = json!("demo-maya");
    let message = of_message(RID, "none");
    // By a reply too: its thread is meant.
    for (word, by) in [("one", "one"), ("shown", "shown-r1"), ("alone", "alone")] {
        raw.follow(&of(by), true);
        assert_eq!(raw.followers(&of(word)).last(), Some(&me), "{word}");
        let heard = socket.heard();
        assert_eq!(names(&heard), [message.as_str()], "{word}");
        assert_eq!(heard[0].1[0]["_id"], of(word), "{word}");
    }
    // Twice is once.
    raw.follow(&of("one"), true);
    assert_eq!(
        raw.followers(&of("one"))
            .iter()
            .filter(|id| **id == me)
            .count(),
        1
    );
    socket.heard();

    // Left, it is unread no more.
    raw.follow(&of("mention-r1"), false);
    assert!(!raw.followers(&of("mention")).contains(&me));
    assert_eq!(raw.unread(RID), [vec![json!(of("own"))], vec![], vec![]]);
    let mut heard = socket.heard();
    heard.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(names(&heard), [of_sub(RID), message]);

    let all = p.changes(id);
    let what: Vec<_> = all.iter().map(|c| c["what"].clone()).collect();
    let follow = "followMessage";
    assert_eq!(what, [follow, follow, follow, follow, "unfollowMessage"]);
    assert_eq!(all[4]["id"], of("mention-r1"));
    assert!(all.iter().all(|c| c["done"] == true && c["rid"] == RID));

    // As another change on command: lost it is done, refused it is not.
    p.answer(id, "follow", "lost");
    let mid = json!({"mid": of("far")});
    assert!(raw.post("chat.followMessage", &mid).is_none());
    assert!(raw.followers(&of("far")).contains(&me));
    p.answer(id, "follow", "refused");
    assert_eq!(
        raw.refused("chat.unfollowMessage", &mid)[0],
        "error-not-allowed"
    );
    assert!(raw.followers(&of("far")).contains(&me));
}

fn refusal(text: &str, kind: &str, details: Value) -> [Value; 3] {
    [json!(format!("{text} [{kind}]")), json!(kind), details]
}

#[test]
fn requests_about_threads_are_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    let before = (lists(&raw.url), raw.messages(RID));
    let asks = |path: &str| {
        let (status, body) = raw.get(path);
        assert_eq!(status, 400, "{path}");
        ["error", "errorType", "details"].map(|key| body[key].clone())
    };
    let not = "error-not-allowed";
    let unknown = refusal("Invalid Message", "error-invalid-message", Value::Null);
    let closed = refusal("Not Allowed", not, Value::Null);
    let messages = |tmid: &str| asks(&format!("chat.getThreadMessages?tmid={tmid}"));
    assert_eq!(messages("nothing"), unknown);
    assert_eq!(messages("demo-closed-h001"), closed);
    assert_eq!(asks("chat.getThreadsList?rid=demo-closed"), closed);
    assert_eq!(asks("chat.getThreadsList?rid=nowhere"), closed);
    for path in [
        "chat.getThreadMessages",
        "chat.getThreadMessages?tmid=",
        "chat.getThreadsList",
        "chat.getThreadsList?rid=demo-threads&type=all",
        "chat.getThreadsList?rid=demo-threads&count=many",
    ] {
        assert_eq!(asks(path)[1], "invalid-params", "{path}");
    }
    let sort = format!("chat.getThreadMessages?tmid={}&sort=ts", of("one"));
    assert_eq!(asks(&sort)[1], "error-invalid-sort");

    let read = "chat.readThread";
    assert_eq!(raw.refused(read, &json!({"tmid": "nothing"})), unknown);
    assert_eq!(
        raw.refused(read, &json!({"tmid": "demo-closed-h001"})),
        closed
    );
    for body in [json!({}), json!({"tmid": ""})] {
        assert_eq!(raw.refused(read, &body)[1], "invalid-params");
    }
    for method in ["followMessage", "unfollowMessage"] {
        let what = format!("chat.{method}");
        let of_method = || json!({"method": method});
        let ask = |mid: &str| raw.refused(&what, &json!({"mid": mid}));
        let gone = refusal("Invalid message", "error-invalid-message", of_method());
        assert_eq!(ask("nothing"), gone);
        let closed = refusal("not-allowed", not, of_method());
        assert_eq!(ask("demo-closed-h001"), closed);
        assert_eq!(ask("")[1], "invalid-params");
        assert_eq!(raw.refused(&what, &json!({}))[1], "invalid-params");
    }
    let send = |m: Value| raw.refused("chat.sendMessage", &json!({"message": m}));
    let of_send = || json!({"method": "sendMessage"});
    let alone = json!({"_id": "a", "rid": RID, "msg": "x", "tshow": true});
    let text = "tshow provided but missing tmid";
    assert_eq!(send(alone), refusal(text, "invalid-params", of_send()));

    // Threads switched off come before all that is wrong besides.
    p.setting(id, "Threads_enabled", "false");
    let off = refusal("Threads Disabled", not, Value::Null);
    assert_eq!(messages(&of("one")), off);
    assert_eq!(messages("nothing"), off);
    assert_eq!(asks("chat.getThreadsList?rid=demo-threads"), off);
    assert_eq!(raw.refused(read, &json!({"tmid": of("own")})), off);
    for method in ["followMessage", "unfollowMessage"] {
        let answer = raw.refused(&format!("chat.{method}"), &json!({"mid": of("one")}));
        let expected = refusal("not-allowed", not, json!({"method": method}));
        assert_eq!(answer, expected);
    }
    let long = "x".repeat(5_001);
    let reply = json!({"_id": "b", "rid": RID, "msg": long, "tmid": of("one")});
    assert_eq!(send(reply), refusal("not-allowed", not, of_send()));
    let control = format!(
        "/__mock/rooms?id={id}&do=reply&rid={RID}&tmid={}&from=leo&text=x",
        of("one")
    );
    assert_eq!(p.call("POST", &control).0, 400);
    assert!((lists(&raw.url), raw.messages(RID)) == before);

    // On again, all is as before.
    p.setting(id, "Threads_enabled", "true");
    assert_eq!(page(&raw.threads(RID, "")), [38, 0, 38]);
}

#[test]
fn an_own_reply_follows_and_reads_nothing() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    let mut socket = Socket::new(&p, id, &raw);
    let before = raw.sub(RID);
    // To a reply: the parent is meant.
    let m = raw.reply("mine", &of("one-r1"), false);
    assert_eq!(m["tmid"], of("one"));
    assert!(m.get("tshow").is_none());
    let parent = raw.message(&of("one"));
    assert_eq!((&parent["tcount"], &parent["tlm"]), (&json!(2), &m["ts"]));
    let followers = json!(["demo-priya", "demo-sam", "demo-maya"]);
    assert_eq!(parent["replies"], followers);
    let sub = raw.sub(RID);
    for key in ["ls", "alert", "unread", "tunread", "tunreadUser"] {
        assert_eq!(sub[key], before[key], "{key}");
    }
    assert_eq!(raw.info(RID)["lastMessage"]["_id"], of("last"));
    let message = of_message(RID, "none");
    let events = [message.clone(), message, of_room(RID), of_sub(RID)];
    let heard = socket.heard();
    assert_eq!(names(&heard), events);
    assert_eq!(heard[0].1[0]["_id"], "mine");
    assert_eq!(heard[1].1[0]["_id"], of("one"));

    // Shown in the room, it is the last message there.
    raw.reply("both", &of("alone"), true);
    assert_eq!(raw.info(RID)["lastMessage"]["_id"], "both");
    let parent = raw.message(&of("alone"));
    assert_eq!(parent["tcount"], 1);
    assert_eq!(parent["replies"], json!(["demo-ines", "demo-maya"]));
    let sent: Vec<_> = p.sent(id);
    let of_sent = |i: usize| ["tmid", "tshow", "stored"].map(|key| sent[i][key].clone());
    assert_eq!(of_sent(0), [json!(of("one-r1")), json!(false), json!(true)]);
    assert_eq!(of_sent(1), [json!(of("alone")), json!(true), json!(true)]);
    let plain = json!({"message": {"_id": "plain", "rid": RID, "msg": "x"}});
    raw.done("chat.sendMessage", &plain);
    let plain = p.sent(id)[2].clone();
    assert!(plain.get("tmid").is_none() && plain.get("tshow").is_none());
}

/// What a reply of somebody else does, by who follows and who is mentioned.
#[test]
fn a_reply_of_somebody_else_is_unread_for_who_follows() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    p.room(id, &format!("do=read&rid={RID}"));
    let mut socket = Socket::new(&p, id, &raw);
    let read = raw.sub(RID);
    let message = of_message(RID, "none");
    let untold = [message.clone(), message.clone(), of_room(RID)];
    let told = [of_sub(RID), message.clone(), message.clone(), of_room(RID)];

    // Nobody tells Maya of a thread that is not hers.
    let r = p.replies(id, &of("one"), "leo", "");
    assert_eq!(names(&socket.heard()), untold);
    assert_eq!(raw.sub(RID), read);
    let parent = raw.message(&of("one"));
    let m = raw.message(&r);
    assert_eq!((&parent["tcount"], &parent["tlm"]), (&json!(2), &m["ts"]));
    let followers = json!(["demo-priya", "demo-sam", "demo-leo"]);
    assert_eq!(parent["replies"], followers);
    // Nor when the room is told of it: it is unread by no number and no mark.
    let r = p.replies(id, &of("one-r1"), "leo", "&shown=1");
    assert_eq!(raw.message(&r)["tmid"], of("one"));
    assert_eq!(raw.info(RID)["lastMessage"]["_id"], r);
    assert_eq!(raw.sub(RID), read);
    socket.heard();

    // The first reply is told to the author alone: for who followed the
    // message before, the thread is unread and the room is not marked.
    raw.follow(&of("alone"), true);
    p.replies(id, &of("alone"), "leo", "");
    assert_eq!(raw.unread(RID)[0], [json!(of("alone"))]);
    assert_eq!(raw.sub(RID)["alert"], false);
    raw.done("chat.readThread", &json!({"tmid": of("alone")}));
    socket.heard();

    // A thread she follows, one that she began, one that mentions her, one
    // that mentions everybody: each once, however often.
    let mine = of("own");
    for (to, more, unread) in [
        ("followed", "", [vec!["followed"], vec![], vec![]]),
        ("followed", "", [vec!["followed"], vec![], vec![]]),
        ("own", "", [vec!["followed", "own"], vec![], vec![]]),
        (
            "far",
            "&mention=me",
            [vec!["followed", "own", "far"], vec!["far"], vec![]],
        ),
        (
            "long",
            "&mention=all",
            [
                vec!["followed", "own", "far", "long"],
                vec!["far"],
                vec!["long"],
            ],
        ),
    ] {
        p.replies(id, &of(to), "leo", more);
        assert_eq!(names(&socket.heard()), told, "{to}");
        let unread = unread.map(|all| all.into_iter().map(|w| json!(of(w))).collect::<Vec<_>>());
        assert_eq!(raw.unread(RID), unread, "{to}");
        let sub = raw.sub(RID);
        assert_eq!((&sub["alert"], &sub["unread"]), (&json!(true), &json!(0)));
        assert!(date(&json!({"ts": sub["lr"]})) > 0, "{to}");
    }
    assert!(raw.followers(&of("far")).contains(&json!("demo-maya")));
    assert!(raw.followers(&mine).contains(&json!("demo-leo")));
    // @all tells who does not follow of nothing.
    let before = raw.sub(RID);
    p.replies(id, &of("t01"), "sam", "&mention=all");
    assert_eq!(raw.sub(RID), before);
    // The first reply to a message of hers.
    let m = json!({"message": {"_id": "new", "rid": RID, "msg": "x"}});
    raw.done("chat.sendMessage", &m);
    p.replies(id, "new", "leo", "");
    assert_eq!(raw.unread(RID)[0].last(), Some(&json!("new")));
    assert_eq!(
        raw.message("new")["replies"],
        json!(["demo-maya", "demo-leo"])
    );
    // In a direct message everybody in it is told of the first reply.
    p.room(
        id,
        "do=reply&rid=demo-dm-leo&tmid=demo-dm-leo-leo&from=leo&text=x",
    );
    assert_eq!(raw.unread("demo-dm-leo")[0], [json!("demo-dm-leo-leo")]);

    for query in [
        "tmid=nothing&from=leo&text=x",
        "tmid=demo-quiet-h001&from=leo&text=x",
        "from=leo&text=x",
        "tmid=demo-threads-one&from=nobody&text=x",
        "tmid=demo-threads-one&from=leo",
        "tmid=demo-threads-one&from=leo&text=x&shown=yes",
        "tmid=demo-threads-one&from=leo&text=x&mention=leo",
    ] {
        let path = format!("/__mock/rooms?id={id}&do=reply&rid={RID}&{query}");
        assert_eq!(p.call("POST", &path).0, 400, "{query}");
    }
}

#[test]
fn a_reply_and_a_parent_are_deleted() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    let mut socket = Socket::new(&p, id, &raw);
    socket.deletions(RID);
    let delete = |word: &str| p.room(id, &format!("do=delete&rid={RID}&id={}", of(word)));
    let deleted = "notify-room demo-threads/deleteMessage ";
    // The parent is told of only when it has no reply left.
    delete("shown-r1");
    assert_eq!(raw.message(&of("shown"))["tcount"], 1);
    let heard = socket.heard();
    assert_eq!(names(&heard), [deleted, of_room(RID).as_str()]);
    assert_eq!(heard[0].1[0]["_id"], of("shown-r1"));
    delete("shown-r2");
    assert_eq!(raw.message(&of("shown"))["tcount"], 0);
    assert!(names(&socket.heard()).contains(&of_message(RID, "none").as_str()));
    // The thread of a deleted reply is unread no more.
    delete("mention-r1");
    assert_eq!(raw.unread(RID), [vec![json!(of("own"))], vec![], vec![]]);

    // A parent keeps its place while it has replies.
    delete("far");
    let m = raw.message(&of("far"));
    assert_eq!(
        (&m["t"], &m["msg"], &m["tcount"]),
        (&json!("rm"), &json!(""), &json!(2))
    );
    assert_eq!(m["editedBy"]["username"], "ines");
    assert_eq!(page(&raw.replies(&of("far"), "")), [2, 0, 2]);
    assert!(ids(&list(&raw.threads(RID, "")["threads"])).contains(&of("far")));
    delete("alone");
    assert_eq!(
        raw.get(&format!("chat.getMessage?msgId={}", of("alone"))).0,
        400
    );
    for word in ["far", "alone", "nothing"] {
        let path = format!("/__mock/rooms?id={id}&do=delete&rid={RID}&id={}", of(word));
        assert_eq!(p.call("POST", &path).0, 400, "{word}");
    }

    // Her own, by the request.
    let gone = json!({"roomId": RID, "msgId": of("own")});
    raw.done("chat.delete", &gone);
    assert_eq!(raw.message(&of("own"))["editedBy"]["username"], "maya");
}

#[test]
fn the_requests_of_threads_are_answered_on_command() {
    let p = Program::start();
    let (id, url) = p.server("threads");
    let raw = Arc::new(Raw::new(&url));
    let one = format!("chat.getThreadMessages?tmid={}", of("one"));
    for (on, path) in [
        ("thread", one),
        ("threads", format!("chat.getThreadsList?rid={RID}")),
    ] {
        for (how, status) in [("error", 500), ("not-found", 404), ("limit", 429)] {
            p.answer(id, on, how);
            assert_eq!(raw.get(&path).0, status, "{on} {how}");
        }
        assert_eq!(raw.get(&path).0, 200, "{on}: one request is limited");
        p.answer(id, on, "cut");
        let headers = raw.who.each_ref().map(|(k, v)| (*k, v.as_str()));
        let of_api = format!("/api/v1/{path}");
        assert!(http(&url, "GET", &of_api, &headers, "").is_none(), "{on}");

        p.answer(id, on, "hold");
        let endpoint = of_api.split('?').next().unwrap();
        let before = p.count(id, endpoint);
        let (asker, held) = (raw.clone(), path.clone());
        let thread = std::thread::spawn(move || asker.get(&held));
        wait("the held request", || p.count(id, endpoint) > before);
        assert!(!thread.is_finished(), "{on}");
        p.answer(id, on, "ok");
        assert_eq!(join(thread).0, 200, "{on}");
        for how in ["lost", "refused"] {
            let path = format!("/__mock/answer?id={id}&on={on}&how={how}");
            assert_eq!(p.call("POST", &path).0, 400, "{on} {how}");
        }
    }
    let path = format!("/__mock/answer?id={id}&on=follow&how=not-found");
    assert_eq!(p.call("POST", &path).0, 400);
}

#[test]
fn the_preference_and_the_setting_are_told() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    let mut socket = Socket::new(&p, id, &raw);
    let event = "demo-maya/userData";
    let frame = json!({"msg": "sub", "id": "me", "name": "stream-notify-user",
                       "params": [event, false]});
    assert_eq!(ask(&mut socket.ws, &frame)["msg"], "ready");
    let kept = || raw.ok("me")["settings"]["preferences"]["alsoSendThreadToChannel"].clone();
    for value in ["always", "never", "default"] {
        p.prefer(id, value);
        assert_eq!(kept(), value);
        let diff = json!({"settings.preferences.alsoSendThreadToChannel": value});
        let told = format!("notify-user userData updated {diff}");
        assert_eq!(names(&socket.heard()), [told]);
    }
    for query in [
        "",
        "&key=alsoSendThreadToChannel",
        "&key=alsoSendThreadToChannel&value=sometimes",
        "&key=language&value=default",
    ] {
        let path = format!("/__mock/preference?id={id}{query}");
        assert_eq!(p.call("POST", &path).0, 400, "{query}");
    }
    assert_eq!(kept(), "default");
    p.setting(id, "Threads_enabled", "false");
    let heard = socket.heard();
    assert_eq!(names(&heard), ["notify-all public-settings-changed "]);
    assert_eq!(heard[0].1[1]["_id"], "Threads_enabled");
    assert_eq!(heard[0].1[1]["value"], false);
    let path = format!("/__mock/setting?id={id}&key=Threads_enabled&value=0");
    assert_eq!(p.call("POST", &path).0, 400);
    let (plain, _) = p.server("fixtures");
    let path = format!("/__mock/preference?id={plain}&key=alsoSendThreadToChannel&value=never");
    assert_eq!(p.call("POST", &path).0, 400);
}

/// A notification of a reply in a thread that is there.
#[test]
fn a_notification_names_the_thread_it_was_asked_for() {
    let p = Program::start();
    let (id, raw) = p.threaded();
    let before = p.replies(id, &of("t05"), "leo", "");
    assert!(!raw.unread(RID)[0].contains(&json!(of("t05"))));
    let push = |tmid: &str| {
        let query = format!("kind=thread&room={RID}&from=sam&text=Hello&tmid={tmid}");
        p.call("POST", &format!("/__mock/push?id={id}&{query}"))
    };
    // By the parent and by a reply; the user follows from then on.
    for tmid in [of("t05"), before] {
        let (status, note) = push(&tmid);
        assert_eq!(status, 200);
        assert!(note.to_string().contains(&of("t05")));
        let last = raw.messages(RID).last().unwrap().clone();
        assert_eq!(last["tmid"], of("t05"));
        assert!(note.to_string().contains(last["_id"].as_str().unwrap()));
    }
    assert_eq!(raw.message(&of("t05"))["tcount"], 4);
    assert!(raw.followers(&of("t05")).contains(&json!("demo-maya")));
    assert!(raw.unread(RID)[0].contains(&json!(of("t05"))));
    let count = raw.info(RID)["msgs"].clone();
    assert_eq!(push("nothing").0, 400);
    assert_eq!(push("demo-quiet-h001").0, 400);
    assert_eq!(raw.info(RID)["msgs"], count);
}

/// Every scene with rows has the requests, not only `threads`.
#[test]
fn every_scene_with_rows_has_threads() {
    let p = Program::start();
    for (scene, rid, tmid, count) in [
        ("reading", "demo-blocks", "demo-blocks-thread", 3),
        ("changes", "demo-member", "demo-member-parent", 1),
    ] {
        let (_, url) = p.server(scene);
        let raw = Raw::new(&url);
        assert_eq!(page(&raw.replies(tmid, "")), [count, 0, count], "{scene}");
        let threads = raw.threads(rid, "");
        assert_eq!(ids(&list(&threads["threads"])), [tmid], "{scene}");
    }
    let (id, url) = p.server("empty");
    let raw = Raw::new(&url);
    p.room(id, "do=add&name=one");
    let m = raw.messages("demo-one")[0]["_id"]
        .as_str()
        .unwrap()
        .to_owned();
    p.room(
        id,
        &format!("do=reply&rid=demo-one&tmid={m}&from=leo&text=x"),
    );
    raw.follow(&m, true);
    assert_eq!(page(&raw.threads("demo-one", "&type=following")), [1, 0, 1]);
}

impl ThreadListObserver for Quiet {
    fn on_threads(&self, _: ThreadListSnapshot) -> Result<(), FfiError> {
        Ok(())
    }

    fn on_closed(&self, _: RoomClosedReason) -> Result<(), FfiError> {
        Ok(())
    }
}

impl App {
    /// The thread with its first page and its parent.
    fn thread(&self, id: &str) -> Arc<Room> {
        let (a, id) = (self.account.clone(), id.to_owned());
        let room = on_app(async move { a.open_thread(RID.into(), id, Arc::new(Quiet)).await });
        let room = room.unwrap();
        wait("the thread", || {
            let shown = room.snapshot();
            shown.first_page_loaded && shown.thread.is_some_and(|t| t.parent.is_some())
        });
        room
    }
}

fn threads_of(room: &Arc<Room>, filter: ThreadFilter, text: &str) -> Arc<ThreadList> {
    let (room, text) = (room.clone(), text.to_owned());
    let all = on_app(async move { room.thread_list(filter, text, Arc::new(Quiet)).await });
    let all = all.unwrap();
    wait("the list", || all.snapshot().is_some_and(|l| !l.loading));
    all
}

fn rows_of(all: &ThreadList) -> Vec<String> {
    let rows = all.snapshot().unwrap().rows;
    rows.into_iter().map(|row| row.id).collect()
}

fn shown(room: &Room) -> Vec<String> {
    let rows = room.snapshot().rows;
    rows.into_iter().map(|row| row.id).collect()
}

fn answer_in(thread: &Arc<Room>, text: &str, also_to_room: bool) -> String {
    let (room, text) = (thread.clone(), text.to_owned());
    let options = SendOptions {
        also_to_room,
        ..Default::default()
    };
    let id = on_app(async move { room.send(text, options).await }).unwrap();
    wait("the sent reply", || {
        let rows = thread.snapshot().rows;
        let row = rows.iter().find(|row| row.id == id);
        row.is_some_and(|row| row.delivery == Delivery::Sent)
    });
    id
}

#[test]
fn the_app_pages_a_thread_and_answers() {
    let p = Program::start();
    let (id, url) = p.server("threads");
    let raw = Raw::new(&url);
    let (app, _) = App::listed(&url);
    let long = app.thread(&of("long"));
    let info = long.snapshot().thread.unwrap();
    assert_eq!((info.tmid.clone(), info.replies), (of("long"), 120));
    assert_eq!(info.parent.unwrap().id, of("long"));
    assert_eq!(info.following, Some(FollowState::Following));
    // The whole of it, the oldest first, each once.
    while on_app({
        let long = long.clone();
        async move { long.load_older().await }
    })
    .unwrap()
    {}
    let all = (1..=120).map(|n| of(&format!("long-r{n:03}")));
    assert!(shown(&long).into_iter().eq(all));
    assert!(p.count(id, "/api/v1/chat.getThreadMessages") >= 3);

    // A thread is opened by its reply too; the parent may be a removed one or
    // far from the room's first page.
    assert_eq!(app.thread(&of("one-r1")).tmid(), Some(of("one")));
    let removed = app.thread(&of("removed"));
    assert_eq!(shown(&removed), all_of(&["removed-r1", "removed-r2"]));
    assert_eq!(removed.snapshot().thread.unwrap().following, None);
    let far = app.thread(&of("far"));
    assert_eq!(shown(&far), all_of(&["far-r1", "far-r2"]));

    // The first reply to a message, in the room too, then one that is not.
    let alone = app.thread(&of("alone"));
    let also = || alone.snapshot().thread.unwrap().also_send_default;
    assert_eq!(also(), Some(true));
    let first = answer_in(&alone, "A first one", true);
    wait("the count", || {
        let info = alone.snapshot().thread.unwrap();
        info.replies == 1 && info.following == Some(FollowState::Following)
    });
    assert_eq!(also(), Some(false));
    let second = answer_in(&alone, "A second one", false);
    let room = app.open(RID);
    wait("the reply in the room", || shown(&room).contains(&first));
    assert!(!shown(&room).contains(&second));
    assert!(shown(&room).contains(&of("shown-r2")));
    let sent = p.sent(id);
    let of_sent: Vec<_> = sent.iter().map(|s| (&s["tmid"], &s["tshow"])).collect();
    let tmid = json!(of("alone"));
    assert_eq!(of_sent, [(&tmid, &json!(true)), (&tmid, &json!(false))]);
    assert_eq!(raw.message(&of("alone"))["tcount"], 2);

    // What the user chose elsewhere.
    p.prefer(id, "always");
    let one = app.thread(&of("t01"));
    let also = || one.snapshot().thread.unwrap().also_send_default;
    wait("always", || also() == Some(true));
    p.prefer(id, "never");
    wait("never", || also() == Some(false));
    p.prefer(id, "default");
    let quiet = app.thread(&of("last"));
    let also = || quiet.snapshot().thread.unwrap().also_send_default;
    wait("default", || also() == Some(true));
    assert_eq!(
        one.snapshot().thread.unwrap().also_send_default,
        Some(false)
    );
}

#[test]
fn the_app_lists_and_follows_threads() {
    let p = Program::start();
    let (id, url) = p.server("threads");
    let raw = Raw::new(&url);
    let (app, _) = App::listed(&url);
    let room = app.open(RID);
    let all = threads_of(&room, ThreadFilter::All, "");
    let first = all.snapshot().unwrap();
    assert_eq!(
        (first.rows.len(), first.total, first.has_more),
        (25, 38, true)
    );
    let more = all.clone();
    assert!(on_app(async move { more.load_more().await }).unwrap());
    assert!(!all.snapshot().unwrap().has_more);
    assert_eq!(rows_of(&all), listed());
    let row = |all: &ThreadList, word: &str| {
        let rows = all.snapshot().unwrap().rows;
        rows.into_iter().find(|row| row.id == of(word)).unwrap()
    };
    assert_eq!(row(&all, "long").replies, 120);
    assert_eq!(row(&all, "long").follower_count, 4);
    assert!(row(&all, "mention").unread.is_some());
    assert!(row(&all, "far").unread.is_none());

    let following = threads_of(&room, ThreadFilter::Following, "");
    assert_eq!(following.snapshot().unwrap().total, 14);
    let unread = threads_of(&room, ThreadFilter::Unread, "");
    assert_eq!(rows_of(&unread), all_of(&["own", "mention"]));
    let found = threads_of(&room, ThreadFilter::All, "lanterns");
    assert_eq!(rows_of(&found), [of("far")]);

    for (on, state) in [
        (true, FollowState::Following),
        (false, FollowState::NotFollowing),
    ] {
        let list = all.clone();
        on_app(async move { list.follow_thread(of("far"), on).await }).unwrap();
        assert_eq!(row(&all, "far").following, state);
        let me = json!("demo-maya");
        assert_eq!(raw.followers(&of("far")).contains(&me), on);
    }
    let what: Vec<_> = p.changes(id).iter().map(|c| c["what"].clone()).collect();
    assert_eq!(what, ["followMessage", "unfollowMessage"]);
}

#[test]
fn the_app_reads_a_thread_and_hears_of_replies() {
    let p = Program::start();
    let (id, url) = p.server("threads");
    let (app, _) = App::listed(&url);
    let room = app.open(RID);
    let unread = || room.snapshot().header.unread_threads;
    assert_eq!(unread(), all_of(&["mention", "own"]));

    // Seen to its end, the thread is read, and the room is not.
    let read = |word: &str| {
        let thread = app.thread(&of(word));
        let before = thread.snapshot().viewing;
        thread.set_visible(true);
        wait("the viewing", || thread.snapshot().viewing != before);
        let last = shown(&thread).pop().unwrap();
        thread.message_shown(last, thread.snapshot().viewing);
        wait("the read thread", || !unread().contains(&of(word)));
        thread
    };
    read("mention");
    assert_eq!(unread(), [of("own")]);
    let own = read("own");
    assert_eq!(p.count(id, READ), 2);
    let reads = list(&p.ok("GET", &format!("/__mock/reads?id={id}"))["reads"]);
    let of_reads: Vec<_> = reads.iter().map(|r| r["tmid"].clone()).collect();
    assert_eq!(of_reads, all_of(&["mention", "own"]));
    own.set_visible(false);

    // Somebody replies: in the open thread, in the room's mark, and not in
    // the room unless it is shown there.
    let made = p.replies(id, &of("own"), "leo", "");
    wait("the reply", || shown(&own).contains(&made));
    wait("the mark", || unread() == [of("own")]);
    wait("the count", || own.snapshot().thread.unwrap().replies == 2);
    let both = p.replies(id, &of("own"), "leo", "&shown=1");
    wait("the reply in the room", || shown(&room).contains(&both));
    assert!(!shown(&room).contains(&made));
    p.room(id, &format!("do=delete&rid={RID}&id={made}"));
    wait("the deletion", || !shown(&own).contains(&made));

    // Threads off: the room has none, and nothing about them is asked for.
    p.setting(id, "Threads_enabled", "false");
    wait("no threads", || !room.snapshot().header.threads);
    assert!(unread().is_empty());
    p.setting(id, "Threads_enabled", "true");
    wait("threads", || room.snapshot().header.threads);
}
