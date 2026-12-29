//! The changes of a message and "mark unread": what each does to the records,
//! what the sockets hear, what is refused, the controls, and the scene
//! `changes` through the facade.

use rustket_ffi::{MessageAction, Room};

use super::reading::{Raw, ids, list};
use super::sending::{Socket, names};
use super::*;

const LATE: &str = "Message_AllowEditing_BlockEditInMinutes";
const DELETE_LATE: &str = "Message_AllowDeleting_BlockDeleteInMinutes";

impl Raw {
    /// Asks for a change that the server takes.
    pub fn done(&self, what: &str, body: &Value) -> Value {
        let (status, answer) = self.post(what, body).unwrap();
        assert_eq!((status, &answer["success"]), (200, &json!(true)), "{what}");
        answer
    }

    /// Asks for a change that the server refuses: `error`, `errorType` and
    /// `details`.
    pub fn refused(&self, what: &str, body: &Value) -> [Value; 3] {
        let (status, answer) = self.post(what, body).unwrap();
        assert_eq!((status, &answer["success"]), (400, &json!(false)), "{what}");
        ["error", "errorType", "details"].map(|key| answer[key].clone())
    }

    pub fn message(&self, id: &str) -> Value {
        self.ok(&format!("chat.getMessage?msgId={id}"))["message"].clone()
    }

    pub fn info(&self, rid: &str) -> Value {
        self.ok(&format!("rooms.info?roomId={rid}"))["room"].clone()
    }

    fn react(&self, id: &str, emoji: &str, on: bool) -> Value {
        let body = json!({"messageId": id, "emoji": emoji, "shouldReact": on});
        self.done("chat.react", &body)
    }

    fn edit(&self, id: &str, text: &str) -> Value {
        self.done("chat.update", &change(id, text))["message"].clone()
    }
}

impl Program {
    pub fn changes(&self, id: u64) -> Vec<Value> {
        list(&self.ok("GET", &format!("/__mock/changes?id={id}"))["changes"])
    }

    pub fn setting(&self, id: u64, key: &str, value: &str) {
        let path = format!("/__mock/setting?id={id}&key={key}&value={value}");
        self.ok("POST", &path);
    }

    /// A server of `changes` whose sockets hear before the answer comes, so
    /// that nothing is late.
    fn changeable(&self) -> (u64, Raw) {
        let (id, url) = self.server("changes");
        self.echo(id, "before");
        (id, Raw::new(&url))
    }
}

/// `demo-owner` of `demo-owner-leo`.
fn rid_of(id: &str) -> &str {
    let rooms = [
        "demo-ro-react",
        "demo-dm-leo",
        "demo-owner",
        "demo-member",
        "demo-late",
        "demo-ro",
        "demo-quiet",
        "demo-closed",
        "demo-outside",
    ];
    rooms.into_iter().find(|r| id.starts_with(r)).unwrap()
}

fn change(id: &str, text: &str) -> Value {
    json!({"roomId": rid_of(id), "msgId": id, "text": text})
}

fn gone(id: &str) -> Value {
    json!({"roomId": rid_of(id), "msgId": id})
}

fn about(id: &str) -> Value {
    json!({"messageId": id})
}

fn first(id: &str) -> Value {
    json!({"firstUnreadMessage": {"_id": id}})
}

pub fn of_message(rid: &str, t: &str) -> String {
    format!("room-messages __my_messages__ {rid} {t}")
}

pub fn of_room(rid: &str) -> String {
    format!("notify-user rooms-changed updated {rid}")
}

pub fn of_sub(rid: &str) -> String {
    format!("notify-user subscriptions-changed updated {rid}-sub")
}

fn users(m: &Value, emoji: &str) -> Value {
    m["reactions"][emoji]["usernames"].clone()
}

impl Socket<'_> {
    /// Hears of the messages that are deleted in the room too.
    pub fn deletions(&mut self, rid: &str) {
        let event = format!("{rid}/deleteMessage");
        let frame = json!({"msg": "sub", "id": event, "name": "stream-notify-room",
                           "params": [event, false]});
        assert_eq!(ask(&mut self.ws, &frame)["msg"], "ready");
    }
}

#[test]
fn a_reaction_is_given_and_taken_back() {
    let p = Program::start();
    let (id, raw) = p.changeable();
    let mut socket = Socket::new(&p, id, &raw);
    let (leo, rid) = ("demo-owner-leo", "demo-owner");
    let before = raw.message(leo)["_updatedAt"].clone();

    // A name with colons or without, also the alias of the workspace's own.
    for (emoji, key) in [("tea_time", ":tea_time:"), (":+1:", ":+1:")] {
        assert_eq!(raw.react(leo, emoji, true), json!({"success": true}));
        let m = raw.message(leo);
        assert_eq!(*list(&users(&m, key)).last().unwrap(), "maya");
        assert_eq!(names(&socket.heard()), [of_message(rid, "none")]);
    }
    let m = raw.message(leo);
    assert_eq!(users(&m, ":tea_time:"), json!(["ines", "maya"]));
    let real = &m["reactions"][":tea_time:"]["names"];
    assert_eq!(*real, json!(["Inês Duarte", "Maya Chen"]));
    let stamp = |v: &Value| ms(v.as_str().unwrap());
    assert!(stamp(&m["_updatedAt"]) > stamp(&before));
    // Every way to read it has the same.
    assert_eq!(raw.messages(rid)[0], m);
    let synced = raw.sync(rid, ms("2026-12-21T11:59:59Z"));
    assert_eq!(list(&synced["updated"]), [m]);

    // The same once more changes nothing; the last one takes the emoji along.
    raw.react(leo, "+1", true);
    assert_eq!(names(&socket.heard()), [""; 0]);
    raw.react(leo, "+1", false);
    assert!(raw.message(leo)["reactions"].get(":+1:").is_none());
    raw.react("demo-owner-sam", "teatime", true);
    // The room's copy changes, and nobody is told of the room.
    let last = raw.info(rid)["lastMessage"].clone();
    assert_eq!(users(&last, ":teatime:"), json!(["maya"]));
    raw.react("demo-owner-sam", "teatime", false);
    assert!(raw.message("demo-owner-sam").get("reactions").is_none());
    assert_eq!(names(&socket.heard()), vec![of_message(rid, "none"); 3]);

    // Without `shouldReact` it is the other way each time.
    let toggle = json!({"messageId": leo, "emoji": "rocket"});
    for there in [json!(["maya"]), Value::Null] {
        raw.done("chat.react", &toggle);
        assert_eq!(users(&raw.message(leo), ":rocket:"), there);
    }
    raw.react("demo-ro-react-leo", "eyes", true);
    // A channel one is not in takes it too.
    raw.react("demo-outside-h001", "eyes", true);
    assert_eq!(
        users(&raw.message("demo-outside-h001"), ":eyes:"),
        json!(["maya"])
    );
}

#[test]
fn an_edited_message_has_the_new_text() {
    let p = Program::start();
    let (id, raw) = p.changeable();
    let mut socket = Socket::new(&p, id, &raw);
    let rid = "demo-owner";
    let answer = raw.edit("demo-owner-own", "One\n\nTwo");
    assert_eq!(answer, raw.message("demo-owner-own"));
    let kinds: Vec<_> = list(&answer["md"])
        .iter()
        .map(|p| p["type"].clone())
        .collect();
    assert_eq!(kinds, ["PARAGRAPH", "LINE_BREAK", "PARAGRAPH"]);
    assert_eq!(answer["msg"], "One\n\nTwo");
    assert_eq!(
        answer["editedBy"],
        json!({"_id": "demo-maya", "username": "maya"})
    );
    assert!(answer["editedAt"].is_string());
    let heard = socket.heard();
    assert_eq!(names(&heard), [of_message(rid, "none")]);
    assert_eq!(heard[0].1[0]["msg"], "One\n\nTwo");

    // The room's last one, somebody else's: the owner may.
    raw.edit("demo-owner-sam", "At five");
    assert_eq!(raw.info(rid)["lastMessage"]["msg"], "At five");
    assert_eq!(
        names(&socket.heard()),
        [of_message(rid, "none"), of_room(rid)]
    );
    // The same text is no edit, whoever asks.
    raw.done(
        "chat.update",
        &change("demo-member-leo", "Soup or salad today?"),
    );
    assert!(raw.message("demo-member-leo").get("editedAt").is_none());
    assert_eq!(names(&socket.heard()), [""; 0]);

    // An edited reply tells of its parent again.
    let reply = json!({"_id": "own-reply", "rid": rid, "msg": "x", "tmid": "demo-owner-leo"});
    raw.done("chat.sendMessage", &json!({"message": reply}));
    socket.heard();
    let edit = json!({"roomId": rid, "msgId": "own-reply", "text": "y"});
    raw.done("chat.update", &edit);
    let heard = socket.heard();
    let told: Vec<_> = heard
        .iter()
        .map(|(_, args)| args[0]["_id"].clone())
        .collect();
    assert_eq!(told, ["own-reply", "demo-owner-leo"]);

    // Who may write into a read-only room may edit there.
    p.room(id, &format!("do=state&rid={rid}&ro=1"));
    raw.edit("demo-owner-sam", "At six");
    p.room(id, &format!("do=state&rid={rid}&ro=0"));
    socket.heard();

    // A quote stays while its link does.
    let quoting = raw.message("demo-owner-quote");
    let link = quoting["attachments"][0]["message_link"].as_str().unwrap();
    let m = raw.edit("demo-owner-quote", &format!("[ ]({link})\nIt stays"));
    let quote = &m["attachments"][0];
    assert_eq!(
        (&quote["message_link"], &quote["author_name"]),
        (&json!(link), &json!("Leo Fischer"))
    );
    assert_eq!(list(&m["attachments"]).len(), 1);
    assert_eq!(m["md"][0]["value"][0]["type"], "LINK");
    let m = raw.edit("demo-owner-quote", "It goes");
    assert_eq!((&m["attachments"], &m["urls"]), (&json!([]), &json!([])));

    // Of a file it is the caption.
    let m = raw.edit("demo-owner-file", "The second drawing");
    assert_eq!(
        (&m["attachments"][0]["description"], &m["msg"]),
        (&json!("The second drawing"), &json!(""))
    );
    assert_eq!(m["attachments"][0]["title"], "workbench.pdf");
}

#[test]
fn a_deleted_message_goes_or_says_so() {
    let p = Program::start();
    let (id, raw) = p.changeable();
    let mut socket = Socket::new(&p, id, &raw);
    let rid = "demo-member";
    socket.deletions(rid);
    let msgs = |raw: &Raw| raw.info(rid)["msgs"].as_u64().unwrap();
    assert_eq!(msgs(&raw), 6);
    let answer = raw.done("chat.delete", &gone("demo-member-own-last"));
    assert_eq!(answer["_id"], "demo-member-own-last");
    assert!(answer["ts"].as_str().unwrap().parse::<i64>().is_ok());
    assert_eq!(answer["message"]["u"]["username"], "maya");
    assert_eq!(raw.get("chat.getMessage?msgId=demo-member-own-last").0, 400);
    let heard = socket.heard();
    assert_eq!(
        names(&heard),
        [format!("notify-room {rid}/deleteMessage "), of_room(rid)]
    );
    assert_eq!(heard[0].1, json!([{"_id": "demo-member-own-last"}]));
    let room = raw.info(rid);
    assert_eq!(
        (&room["lastMessage"]["_id"], &room["msgs"]),
        (&json!("demo-member-priya"), &json!(5))
    );
    let synced = raw.sync(rid, ms("2026-12-21T11:59:59Z"));
    assert_eq!(ids(&list(&synced["deleted"])), ["demo-member-own-last"]);

    // One with replies keeps its place.
    raw.done("chat.delete", &gone("demo-member-parent"));
    let m = raw.message("demo-member-parent");
    assert_eq!(
        (&m["t"], &m["msg"], &m["tcount"]),
        (&json!("rm"), &json!(""), &json!(1))
    );
    assert!(m.get("md").is_none());
    assert_eq!(
        names(&socket.heard()),
        [of_room(rid), of_message(rid, "rm")]
    );

    // So does any while the server shows what was deleted.
    p.setting(id, "Message_ShowDeletedStatus", "true");
    raw.done("chat.delete", &gone("demo-member-own"));
    let m = raw.message("demo-member-own");
    assert_eq!((&m["t"], &m["reactions"]), (&json!("rm"), &json!({})));
    assert_eq!(
        names(&socket.heard()).split_off(1),
        [of_room(rid), of_message(rid, "rm")]
    );
    assert_eq!(msgs(&raw), 3);

    // A reply goes from its parent's count.
    let reply =
        json!({"_id": "own-reply", "rid": "demo-owner", "msg": "x", "tmid": "demo-owner-leo"});
    raw.done("chat.sendMessage", &json!({"message": reply}));
    assert_eq!(raw.message("demo-owner-leo")["tcount"], 1);
    p.setting(id, "Message_ShowDeletedStatus", "false");
    raw.done(
        "chat.delete",
        &json!({"roomId": "demo-owner", "msgId": "own-reply"}),
    );
    assert_eq!(raw.message("demo-owner-leo")["tcount"], 0);
    // An owner deletes what others wrote, and its thread is unread no more.
    p.ok(
        "POST",
        &format!("/__mock/push?id={id}&kind=thread&room=demo-owner&from=leo&text=x"),
    );
    let reply = raw.messages("demo-owner").pop().unwrap();
    assert_eq!(raw.sub("demo-owner")["tunread"], json!([reply["tmid"]]));
    raw.done(
        "chat.delete",
        &json!({"roomId": "demo-owner", "msgId": reply["_id"]}),
    );
    assert_eq!(raw.sub("demo-owner")["tunread"], json!([]));
}

#[test]
fn a_pin_puts_a_line_into_the_room() {
    let p = Program::start();
    let (id, raw) = p.changeable();
    let mut socket = Socket::new(&p, id, &raw);
    let (rid, sam) = ("demo-owner", "demo-owner-sam");
    let line = raw.done("chat.pinMessage", &about(sam))["message"].clone();
    assert_eq!(
        (&line["t"], &line["msg"], &line["u"]["username"]),
        (&json!("message_pinned"), &json!(""), &json!("maya"))
    );
    let part = &line["attachments"][0];
    assert_eq!(
        (&part["text"], &part["author_name"]),
        (&json!("I sweep the floor at four."), &json!("sam"))
    );
    let m = raw.message(sam);
    assert_eq!(
        (&m["pinned"], &m["pinnedBy"]["username"]),
        (&json!(true), &json!("maya"))
    );
    assert!(m["pinnedAt"].is_string());
    assert_eq!(*raw.messages(rid).last().unwrap(), line);
    let room = raw.info(rid);
    assert_eq!(
        (
            &room["lastMessage"]["_id"],
            &room["lastMessage"]["pinned"],
            &room["msgs"]
        ),
        (&json!(sam), &json!(true), &json!(8))
    );
    // Of the message itself nobody is told.
    let heard = socket.heard();
    assert_eq!(
        names(&heard),
        [of_message(rid, "message_pinned"), of_room(rid)]
    );
    assert!(heard[1].1[1]["lastMessage"]["pinnedAt"]["$date"].is_i64());
    // Pinned already: the message comes back, and nothing changes.
    assert_eq!(raw.done("chat.pinMessage", &about(sam))["message"], m);
    assert_eq!(names(&socket.heard()), [""; 0]);

    raw.done("chat.unPinMessage", &about(sam));
    assert_eq!(raw.message(sam)["pinned"], false);
    let heard = socket.heard();
    assert_eq!(names(&heard), [of_room(rid), of_message(rid, "none")]);
    assert!(heard[1].1[0]["pinnedAt"]["$date"].is_i64());
    raw.done("chat.unPinMessage", &about("demo-owner-pinned"));
    assert_eq!(names(&socket.heard()), [of_message(rid, "none")]);
    assert_eq!(raw.messages(rid).len(), 8);
}

#[test]
fn a_star_is_the_users_own() {
    let p = Program::start();
    let (id, raw) = p.changeable();
    let mut socket = Socket::new(&p, id, &raw);
    let mine = json!([{"_id": "demo-maya"}]);
    raw.done("chat.starMessage", &about("demo-ro-leo"));
    assert_eq!(raw.message("demo-ro-leo")["starred"], mine);
    assert_eq!(names(&socket.heard()), [of_message("demo-ro", "none")]);
    raw.done("chat.starMessage", &about("demo-ro-priya"));
    assert_eq!(raw.info("demo-ro")["lastMessage"]["starred"], mine);
    assert_eq!(
        names(&socket.heard()),
        [of_room("demo-ro"), of_message("demo-ro", "none")]
    );
    raw.done("chat.unStarMessage", &about("demo-owner-starred"));
    assert_eq!(raw.message("demo-owner-starred")["starred"], json!([]));
    // Somebody who is not in the room hears that it is done.
    raw.done("chat.starMessage", &about("demo-outside-h001"));
    assert!(raw.message("demo-outside-h001").get("starred").is_none());
}

#[test]
fn a_room_is_marked_unread() {
    let p = Program::start();
    let (id, raw) = p.changeable();
    let mut socket = Socket::new(&p, id, &raw);
    let mark = |body: &Value| raw.done("subscriptions.unread", body);
    let seen = |rid: &str| {
        let sub = raw.sub(rid);
        assert_eq!((&sub["unread"], &sub["alert"]), (&json!(1), &json!(true)));
        ms(sub["ls"].as_str().unwrap())
    };
    let rid = "demo-member";
    mark(&first("demo-member-leo"));
    assert_eq!(names(&socket.heard()), [of_sub(rid)]);
    assert_eq!(seen(rid), ms("2026-12-21T10:00:00Z") - 1);
    // From a later one it is unread already.
    mark(&first("demo-member-priya"));
    assert_eq!(names(&socket.heard()), [""; 0]);
    // The room alone: from its newest message on.
    mark(&json!({"roomId": "demo-owner"}));
    assert_eq!(seen("demo-owner"), ms("2026-12-21T10:24:00Z") - 1);
    assert_eq!(names(&socket.heard()), [of_sub("demo-owner")]);
}

/// The server's words, for each rule and for which of two speaks.
#[test]
fn a_change_that_may_not_be_is_refused_in_the_servers_words() {
    let p = Program::start();
    let (id, raw) = p.changeable();
    let react =
        |id: &str, emoji: &str| json!({"messageId": id, "emoji": emoji, "shouldReact": true});
    let method = |method: &str| json!({"method": method});
    let action = |method: &str, action: &str| json!({"method": method, "action": action});
    let none = Value::Null;
    let is = |what: &str, body: Value, error: &str, kind: &str, details: &Value| {
        let kind = if kind.is_empty() {
            Value::Null
        } else {
            json!(kind)
        };
        let expected = [json!(error), kind, details.clone()];
        assert_eq!(raw.refused(what, &body), expected, "{what} {body}");
    };
    const UNKNOWN: &str =
        "The provided \"messageId\" does not match any existing message. [error-message-not-found]";
    const READONLY: &str = "You can't send messages because the room is readonly.";
    const EDIT: &str = "Message editing not allowed [error-action-not-allowed]";
    const NOT: &str = "error-action-not-allowed";

    for what in [
        "chat.pinMessage",
        "chat.unPinMessage",
        "chat.starMessage",
        "chat.unStarMessage",
    ] {
        is(
            what,
            about("nope"),
            UNKNOWN,
            "error-message-not-found",
            &none,
        );
    }
    is(
        "chat.react",
        react("nope", "tada"),
        UNKNOWN,
        "error-message-not-found",
        &none,
    );
    let set = method("setReaction");
    is(
        "chat.react",
        react("demo-owner-leo", "party_parrot"),
        "Invalid emoji provided. [error-not-allowed]",
        "error-not-allowed",
        &set,
    );
    is(
        "chat.react",
        react("demo-ro-leo", "tada"),
        READONLY,
        "",
        &none,
    );
    is(
        "chat.react",
        react("demo-closed-h001", "tada"),
        "Not Authorized [not-authorized]",
        "not-authorized",
        &set,
    );
    p.room(id, "do=state&rid=demo-member&muted=1");
    is(
        "chat.react",
        react("demo-member-leo", "tada"),
        "You have been muted and cannot speak in this room [error-not-allowed]",
        "error-not-allowed",
        &json!({"rid": "demo-member"}),
    );
    is(
        "chat.update",
        change("demo-member-own", "x"),
        "You_have_been_muted",
        "",
        &none,
    );
    p.room(id, "do=state&rid=demo-member&muted=0");

    let unknown = |id: &str| format!("No message found with the id of \"{id}\".");
    let nope = json!({"roomId": "demo-owner", "msgId": "nope", "text": "x"});
    let elsewhere = json!({"roomId": "demo-member", "msgId": "demo-owner-own", "text": "x"});
    for what in ["chat.update", "chat.delete"] {
        is(what, nope.clone(), &unknown("nope"), "", &none);
        is(
            what,
            elsewhere.clone(),
            "The room id provided does not match where the message is from.",
            "",
            &none,
        );
    }
    let editing = action("updateMessage", "Message_editing");
    is(
        "chat.update",
        change("demo-member-leo", "x"),
        EDIT,
        NOT,
        &editing,
    );
    is(
        "chat.update",
        change("demo-late-own-old", "x"),
        "Message editing is blocked [error-message-editing-blocked]",
        "error-message-editing-blocked",
        &method("updateMessage"),
    );
    is(
        "chat.update",
        change("demo-ro-own", "x"),
        READONLY,
        "",
        &none,
    );
    const DELETE: &str = "Not allowed [error-action-not-allowed]";
    for id in ["demo-member-leo", "demo-late-own-old", "demo-closed-h001"] {
        is("chat.delete", gone(id), DELETE, NOT, &none);
    }
    // While there is a time limit nothing but the time counts.
    raw.done("chat.delete", &gone("demo-ro-react-own"));
    p.setting(id, DELETE_LATE, "0");
    is(
        "chat.delete",
        gone("demo-ro-own"),
        "You can't delete messages because the room is readonly.",
        "",
        &none,
    );
    raw.done("chat.delete", &gone("demo-late-own-old"));
    p.setting(id, LATE, "0");
    raw.edit("demo-late-own-older", "Here is the tape.");

    for (what, method) in [
        ("chat.pinMessage", "pinMessage"),
        ("chat.unPinMessage", "unpinMessage"),
    ] {
        is(
            what,
            about("demo-member-own"),
            "Not Authorized [not-authorized]",
            "not-authorized",
            &json!({"method": method}),
        );
    }
    is(
        "chat.unPinMessage",
        about("demo-outside-h001"),
        "Message you are unpinning was not found [error-invalid-message]",
        "error-invalid-message",
        &action("unpinMessage", "Message_pinning"),
    );

    let marking = action("unreadMessages", "Unread_messages");
    for id in ["demo-member-own", "nope"] {
        is("subscriptions.unread", first(id), DELETE, NOT, &marking);
    }
    is(
        "subscriptions.unread",
        json!({"roomId": "demo-empty"}),
        "There are no messages to mark unread [error-no-message-for-unread]",
        "error-no-message-for-unread",
        &marking,
    );
    is(
        "subscriptions.unread",
        first("demo-outside-h001"),
        "Subscription not found [error-subscription-not-found]",
        "error-subscription-not-found",
        &marking,
    );

    // Switched off, for the owner too where the server asks no more.
    p.setting(id, "Message_AllowEditing", "false");
    is(
        "chat.update",
        change("demo-member-own", "x"),
        EDIT,
        NOT,
        &editing,
    );
    raw.edit("demo-owner-own", "The owner may");
    p.setting(id, "Message_AllowDeleting", "false");
    is("chat.delete", gone("demo-member-own"), DELETE, NOT, &none);
    p.setting(id, "Message_AllowPinning", "false");
    for (what, method) in [
        ("chat.pinMessage", "pinMessage"),
        ("chat.unPinMessage", "unpinMessage"),
    ] {
        is(
            what,
            about("demo-owner-own"),
            "Message pinning not allowed [error-action-not-allowed]",
            NOT,
            &action(method, "Message_pinning"),
        );
    }
    p.setting(id, "Message_AllowStarring", "false");
    is(
        "chat.starMessage",
        about("demo-owner-own"),
        "Message starring not allowed [error-action-not-allowed]",
        NOT,
        &action("starMessage", "Message_starring"),
    );

    // Nothing of what was refused was done.
    let refused: Vec<_> = p
        .changes(id)
        .into_iter()
        .filter(|c| c["done"] == true)
        .collect();
    let done: Vec<_> = refused.iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(
        done,
        [
            "demo-ro-react-own",
            "demo-late-own-old",
            "demo-late-own-older",
            "demo-owner-own"
        ]
    );
    for query in [
        "key=Message_AllowEditing&value=1",
        "key=Message_ShowDeletedStatus&value=",
        "key=Message_AllowEditing_BlockEditInMinutes&value=-1",
        "key=Message_KeepHistory&value=true",
    ] {
        assert_eq!(
            p.call("POST", &format!("/__mock/setting?id={id}&{query}"))
                .0,
            400,
            "{query}"
        );
    }
}

/// Every kind of request under every answer, what stays of it and what is
/// listed.
#[test]
fn a_change_is_answered_on_command() {
    let p = Program::start();
    let kinds: [(&str, &str, Value, &str); 8] = [
        (
            "react",
            "chat.react",
            json!({"messageId": "demo-owner-own", "emoji": ":tada:", "shouldReact": true}),
            "react",
        ),
        (
            "edit",
            "chat.update",
            change("demo-owner-own", "Grüße 👋"),
            "update",
        ),
        ("delete", "chat.delete", gone("demo-owner-own"), "delete"),
        (
            "pin",
            "chat.pinMessage",
            about("demo-owner-own"),
            "pinMessage",
        ),
        (
            "pin",
            "chat.unPinMessage",
            about("demo-owner-pinned"),
            "unPinMessage",
        ),
        (
            "star",
            "chat.starMessage",
            about("demo-owner-own"),
            "starMessage",
        ),
        (
            "star",
            "chat.unStarMessage",
            about("demo-owner-starred"),
            "unStarMessage",
        ),
        (
            "unread",
            "subscriptions.unread",
            first("demo-owner-leo"),
            "unread",
        ),
    ];
    for (on, what, body, listed) in kinds {
        let (id, url) = p.server("changes");
        let raw = Arc::new(Raw::new(&url));
        let rows = || (raw.messages("demo-owner"), raw.sub("demo-owner"));
        let before = rows();
        let start = now_ms();
        // Under its own name and under the one for all.
        for (how, status) in [
            ("cut", None),
            ("error", Some(500)),
            ("refused", Some(400)),
            ("limit", Some(429)),
        ] {
            for on in [on, "change"] {
                p.answer(id, on, how);
                let answer = raw.post(what, &body);
                assert_eq!(answer.map(|(status, _)| status), status, "{on} {how}");
                p.answer(id, on, "ok");
            }
            assert!(rows() == before, "{what} {how}");
        }
        // Its own answer goes first; another kind's is not its.
        p.answer(id, "change", "error");
        p.answer(id, on, "lost");
        p.answer(id, if on == "star" { "pin" } else { "star" }, "refused");
        assert_eq!(raw.post(what, &body), None, "{what}");
        assert!(rows() != before, "{what}");

        let mut all = p.changes(id);
        assert_eq!(all.len(), 9, "{what}");
        assert!(all[..8].iter().all(|c| c["done"] == false), "{what}");
        let mut last = all.pop().unwrap();
        let last = last.as_object_mut().unwrap();
        let at = last.remove("atMs").unwrap().as_i64().unwrap();
        assert!((start - 1..=now_ms()).contains(&at));
        let m = body["messageId"].as_str().or(body["msgId"].as_str());
        let m = m.unwrap_or("demo-owner-leo");
        let mut expected = json!({"what": listed, "rid": "demo-owner", "id": m, "done": true});
        match on {
            "react" => expected["on"] = json!(true),
            "edit" => {
                expected["length"] = json!(8);
                expected["digest"] = json!("8629aa184d93a085");
            }
            _ => {}
        }
        assert_eq!(json!(last), expected);
        for how in ["not-found", "late"] {
            let path = format!("/__mock/answer?id={id}&on={on}&how={how}");
            assert_eq!(p.call("POST", &path).0, 400);
        }
    }
}

/// A held change is done; `echo` says when the sockets hear of it, and `lost`
/// and `cut` break its answer off.
#[test]
fn a_held_change_is_done_and_waits() {
    let p = Program::start();
    let (id, url) = p.server("changes");
    let raw = Arc::new(Raw::new(&url));
    let path = "/api/v1/chat.starMessage";
    let hold = |on: &str, mid: &'static str| {
        p.answer(id, on, "hold");
        let before = p.count(id, path);
        let held = raw.clone();
        let thread = std::thread::spawn(move || held.post("chat.starMessage", &about(mid)));
        wait("the held change", || p.count(id, path) > before);
        wait("the star", || raw.message(mid)["starred"][0].is_object());
        thread
    };
    let mut socket = Socket::new(&p, id, &raw);
    // From the start: once the answer is written.
    let held = hold("change", "demo-owner-leo");
    assert_eq!(names(&socket.heard()), [""; 0]);
    assert!(!held.is_finished());
    p.answer(id, "change", "ok");
    assert_eq!(join(held).unwrap().0, 200);
    assert_eq!(names(&socket.some(1)), [of_message("demo-owner", "none")]);

    p.echo(id, "before");
    let held = hold("star", "demo-owner-own");
    assert_eq!(names(&socket.some(1)), [of_message("demo-owner", "none")]);
    assert!(!held.is_finished());
    p.answer(id, "star", "lost");
    assert_eq!(join(held), None);

    p.echo(id, "never");
    p.answer(id, "star", "ok");
    let held = hold("change", "demo-owner-pinned");
    p.answer(id, "change", "cut");
    assert_eq!(join(held), None);
    assert_eq!(names(&socket.heard()), [""; 0]);
    let all = p.changes(id);
    assert!(all.iter().all(|c| c["done"] == true));

    // One of which only a part came is not listed.
    let host = url.strip_prefix("http://").unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    let head = format!("POST {path} HTTP/1.1\r\nhost: {host}\r\ncontent-length: 900\r\n\r\n");
    s.write_all(format!("{head}{{\"messageId\"").as_bytes())
        .unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let _ = s.read_to_end(&mut vec![]);
    assert_eq!(p.changes(id), all);
}

#[test]
fn somebody_else_reacts() {
    let p = Program::start();
    let (id, raw) = p.changeable();
    let mut socket = Socket::new(&p, id, &raw);
    let own = "demo-dm-leo-own";
    let react = |more: &str| p.room(id, &format!("do=react&rid=demo-dm-leo&id={own}&{more}"));
    react("from=leo&emoji=tea_time");
    react("from=leo&emoji=:tea_time:");
    assert_eq!(users(&raw.message(own), ":tea_time:"), json!(["leo"]));
    react("from=leo&emoji=thumbsup&on=0");
    assert!(raw.message(own)["reactions"].get(":thumbsup:").is_none());
    assert_eq!(
        names(&socket.heard()),
        vec![of_message("demo-dm-leo", "none"); 2]
    );
    // It is no request of the user's.
    assert!(p.changes(id).is_empty());
    for query in [
        "id=demo-dm-leo-own&from=leo",
        "id=demo-dm-leo-own&from=leo&emoji=party_parrot",
        "id=demo-dm-leo-own&from=sam&emoji=tada",
        "id=demo-dm-leo-own&from=maya&emoji=tada",
        "id=demo-dm-leo-own&from=leo&emoji=tada&on=2",
        "id=nope&from=leo&emoji=tada",
        "from=leo&emoji=tada",
    ] {
        let path = format!("/__mock/rooms?id={id}&do=react&rid=demo-dm-leo&{query}");
        assert_eq!(p.call("POST", &path).0, 400, "{query}");
    }
}

/// The other scenes take the requests too, but know no permission to pin or
/// to delete, as they tell the app.
#[test]
fn every_scene_with_rows_changes_messages() {
    let p = Program::start();
    for (scene, m) in [
        ("reading", "demo-quiet-h002"),
        ("many-messages", "demo-quiet-h002"),
    ] {
        let raw = Raw::new(&p.server(scene).1);
        raw.react(m, "thumbsup", true);
        raw.edit(m, "Another text");
        raw.done("chat.starMessage", &about(m));
        raw.done("subscriptions.unread", &json!({"roomId": "demo-quiet"}));
        assert_eq!(
            raw.refused("chat.pinMessage", &about(m))[1],
            "not-authorized",
            "{scene}"
        );
        assert_eq!(
            raw.refused("chat.delete", &gone(m))[1],
            "error-action-not-allowed",
            "{scene}"
        );
    }
    let (id, url) = p.server("empty");
    let raw = Raw::new(&url);
    p.room(id, "do=add&name=one");
    let m = raw.messages("demo-one")[0]["_id"]
        .as_str()
        .unwrap()
        .to_owned();
    raw.react(&m, "tada", true);
    assert_eq!(users(&raw.message(&m), ":tada:"), json!(["alice"]));
}

#[rustfmt::skip]
const MAY: [(&str, &str); 27] = [
    // What the menu offers of: react, edit, delete, pin (P: take it off), star
    // (S: take it off), unread.
    ("demo-owner-leo", "r e d p s u"),
    ("demo-owner-own", "r e d p s -"),
    ("demo-owner-quote", "r e d p s -"),
    ("demo-owner-pinned", "r e d P s u"),
    ("demo-owner-starred", "r e d p S u"),
    ("demo-owner-file", "r e d p s -"),
    ("demo-owner-sam", "r e d p s u"),
    ("demo-member-leo", "r - - - s u"),
    ("demo-member-own", "r e d - s -"),
    ("demo-member-parent", "r e d - s -"),
    ("demo-member-priya", "r - - - s u"),
    ("demo-member-own-last", "r e d - s -"),
    ("demo-late-own-older", "r - - - s -"),
    ("demo-late-leo-old", "r - - - s u"),
    ("demo-late-own-old", "r - - - s -"),
    ("demo-late-priya", "r - - - s u"),
    ("demo-late-own", "r e d - s -"),
    ("demo-ro-react-leo", "r - - - s u"),
    ("demo-ro-react-own", "r - d - s -"),
    ("demo-ro-react-priya", "r - - - s u"),
    ("demo-ro-leo", "- - - - s u"),
    ("demo-ro-own", "- - d - s -"),
    ("demo-ro-priya", "- - - - s u"),
    ("demo-dm-leo-leo", "r - - - s u"),
    ("demo-dm-leo-own", "r e d - s -"),
    ("demo-dm-leo-leo-last", "r - - - s u"),
    // As in every other room of `reading`.
    ("demo-quiet-h005", "r e d - s -"),
];

fn offered(room: &Arc<Room>, id: &str) -> String {
    let (room, id) = (room.clone(), id.to_owned());
    let all = on_app(async move { room.message_actions(id).await }).unwrap();
    let one = |of: &[(MessageAction, &'static str)]| {
        let hit = of.iter().find(|(action, _)| all.contains(action));
        hit.map_or("-", |(_, letter)| letter)
    };
    use MessageAction as A;
    [
        one(&[(A::React, "r")]),
        one(&[(A::Edit, "e")]),
        one(&[(A::Delete, "d")]),
        one(&[(A::Pin, "p"), (A::Unpin, "P")]),
        one(&[(A::Star, "s"), (A::Unstar, "S")]),
        one(&[(A::MarkUnread, "u")]),
    ]
    .join(" ")
}

/// The table at the head of `scenes.rs`: every message of the rooms is there,
/// and the app offers what the server takes.
#[test]
fn the_app_offers_what_each_room_of_changes_allows() {
    let p = Program::start();
    let (_, url) = p.server("changes");
    let raw = Raw::new(&url);
    let (app, _) = App::listed(&url);
    for (rid, name) in [
        ("demo-owner", "workshop"),
        ("demo-member", "kitchen"),
        ("demo-late", "cellar"),
        ("demo-ro-react", "bulletin"),
        ("demo-ro", "house-rules"),
        ("demo-dm-leo", "Leo Fischer"),
        ("demo-quiet", "quiet-corner"),
    ] {
        let row = app.row(rid).unwrap();
        assert_eq!(row.name, name, "{rid}");
        assert_eq!(raw.sub(rid)["alert"], false, "{rid}");
        let may = MAY.iter().filter(|(id, _)| rid_of(id) == rid);
        let room = app.open(rid);
        for (id, may) in may.clone() {
            assert_eq!(offered(&room, id), *may, "{id}");
        }
        if rid != "demo-quiet" {
            let there = ids(&raw.messages(rid));
            let there = there.iter().filter(|id| *id != "demo-member-reply");
            assert!(there.eq(may.map(|(id, _)| *id)), "{rid}");
        }
    }
    let picture = format!("{url}/emoji-custom/tea_time.png?etag=demo-1");
    assert_eq!(
        app.asset(picture).unwrap().content_type.as_deref(),
        Some("image/png")
    );
}

/// The app's own changes, and what its rows say then.
#[test]
fn the_app_changes_messages() {
    let p = Program::start();
    let (id, url) = p.server("changes");
    let raw = Raw::new(&url);
    let (app, _) = App::listed(&url);
    let room = app.open("demo-owner");
    let row = |id: &str| room.snapshot().rows.into_iter().find(|r| r.id == id);
    let own = "demo-owner-own";
    let act = |f: fn(Arc<Room>) -> futures::future::BoxFuture<'static, Result<(), FfiError>>| {
        on_app(f(room.clone())).unwrap();
    };
    let reactions = |id: &str| row(id).unwrap().reactions.len();
    assert_eq!(reactions("demo-owner-leo"), 2);
    act(|r| {
        Box::pin(async move {
            r.react("demo-owner-own".into(), ":tea_time:".into(), true)
                .await
        })
    });
    wait("the reaction", || reactions(own) == 1);
    act(|r| {
        Box::pin(async move {
            r.edit("demo-owner-own".into(), "Blue paint".into(), None)
                .await
        })
    });
    wait("the edit", || row(own).unwrap().edited);
    act(|r| Box::pin(async move { r.pin_message("demo-owner-own".into(), true).await }));
    assert_eq!(offered(&room, own), "r e d P s -");
    act(|r| Box::pin(async move { r.star_message("demo-owner-own".into(), true).await }));
    assert_eq!(offered(&room, own), "r e d P S -");
    act(|r| Box::pin(async move { r.delete_message("demo-owner-own".into()).await }));
    wait("the deletion", || row(own).is_none());
    act(|r| Box::pin(async move { r.mark_unread("demo-owner-starred".into()).await }));
    assert_eq!(raw.sub("demo-owner")["unread"], 1);
    let all = p.changes(id);
    let what: Vec<_> = all.iter().map(|c| c["what"].as_str().unwrap()).collect();
    assert_eq!(
        what,
        [
            "react",
            "update",
            "pinMessage",
            "starMessage",
            "delete",
            "unread"
        ]
    );
    assert!(all.iter().all(|c| c["done"] == true));
}
