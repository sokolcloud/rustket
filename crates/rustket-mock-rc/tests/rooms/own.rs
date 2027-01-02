//! The user's own status: what it does to the records, what the sockets hear,
//! what is refused, the workspace's own statuses and another client's change,
//! and the same through the facade.

use rustket_ffi::{ClearAfter, Me, Refusal, StatusClear, StatusOptions};

use super::joining::{unfit, unknown};
use super::people::{bare, thrown};
use super::reading::{Raw, list};
use super::sending::{Socket, names};
use super::*;

const HOUR: i64 = 3_600_000;

fn iso(ms: i64) -> String {
    let at = chrono::DateTime::from_timestamp_millis(ms).unwrap();
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

impl Raw {
    fn set(&self, body: &Value) -> Value {
        self.done("users.setStatus", body)
    }

    /// Status, chosen status, text, source and end.
    fn status(&self) -> [Value; 5] {
        let me = self.ok("me");
        [
            "status",
            "statusDefault",
            "statusText",
            "statusSource",
            "statusExpiresAt",
        ]
        .map(|key| me[key].clone())
    }
}

/// The two events of a status as the sockets have them.
fn told_of(events: &[(String, Value)]) -> (Value, Value) {
    let [(data, change), (_, args)] = events else {
        panic!("{:?}", names(events));
    };
    assert!(data.starts_with("notify-user userData updated "));
    let about = json!({"diff": change[0]["diff"], "unset": change[0]["unset"]});
    (about, args[0].clone())
}

#[test]
fn a_status_is_set_with_its_text_and_end() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    socket.also("notify-user", "demo-maya/userData");
    socket.also("notify-logged", "user-status");
    let none = Value::Null;
    assert_eq!(
        raw.status(),
        [
            json!("online"),
            none.clone(),
            none.clone(),
            none.clone(),
            none.clone()
        ]
    );

    // Half an hour and more: the end is the machine's time, not the scene's.
    let end = now_ms() + HOUR;
    let body = json!({"status": "busy", "message": "  At the oven ", "expiresAt": iso(end)});
    assert_eq!(raw.set(&body), json!({"success": true}));
    let all = [
        json!("busy"),
        json!("busy"),
        json!("At the oven"),
        json!("manual"),
        json!(iso(end)),
    ];
    assert_eq!(raw.status(), all);
    let (data, args) = told_of(&socket.heard());
    let until = json!({"$date": end});
    assert_eq!(
        data,
        json!({"diff": {"status": "busy", "statusText": "At the oven", "statusSource": "manual",
                        "statusExpiresAt": until}, "unset": {}})
    );
    assert_eq!(
        args,
        json!([
            "demo-maya",
            "maya",
            3,
            "At the oven",
            "Maya Chen",
            ["user"],
            "manual",
            until
        ])
    );
    // Everybody sees it.
    let user = raw.ok("users.info?userId=demo-maya")["user"].clone();
    let presence = raw.ok("users.presence?ids=demo-maya")["users"][0].clone();
    for of in [&user, &presence] {
        assert_eq!(of["statusText"], "At the oven");
        assert_eq!(of["statusExpiresAt"], iso(end));
        assert_eq!(of["status"], "busy");
    }
    let (_, login) = http(
        &raw.url,
        "POST",
        "/api/v1/login",
        &[],
        r#"{"user":"any","password":"any"}"#,
    )
    .unwrap();
    let login: Value = serde_json::from_str(&login).unwrap();
    assert_eq!(login["data"]["me"]["statusText"], "At the oven");

    // A text alone keeps the chosen status and ends the end.
    raw.set(&json!({"message": "Out"}));
    assert_eq!(
        raw.status()[..3],
        [json!("busy"), json!("busy"), json!("Out")]
    );
    assert_eq!(raw.status()[4], none);
    let (data, args) = told_of(&socket.heard());
    assert_eq!(data["unset"], json!({"statusExpiresAt": 1}));
    assert_eq!(args[7], none);
    // A status alone keeps the text.
    raw.set(&json!({"status": "away", "userId": "demo-maya"}));
    assert_eq!(
        raw.status()[..3],
        [json!("away"), json!("away"), json!("Out")]
    );
    socket.heard();
    // An empty text is none: `userData` takes it away, `user-status` has it.
    raw.set(&json!({"message": "", "username": "maya"}));
    assert_eq!(raw.status()[2], "");
    let (data, args) = told_of(&socket.heard());
    assert_eq!(
        data,
        json!({"diff": {"status": "away", "statusSource": "manual"},
               "unset": {"statusText": 1, "statusExpiresAt": 1}})
    );
    assert_eq!(args[3], "");

    // 120 UTF-16 units are kept; the half of a character becomes U+FFFD.
    raw.set(&json!({"message": format!("{}🎉🎉", "a".repeat(117))}));
    assert_eq!(raw.status()[2], format!("{}🎉\u{fffd}", "a".repeat(117)));
    raw.set(&json!({"message": "b".repeat(121)}));
    assert_eq!(raw.status()[2], "b".repeat(120));

    // No text in the list, only its length as it was sent.
    let value = |status: Value, length: Value, end: Value| {
        json!(["setStatus", null,
               {"status": status, "length": length, "expiresAtMs": end}, true])
    };
    let null = Value::Null;
    assert_eq!(
        p.writes(id),
        [
            value(json!("busy"), json!(14), json!(end)),
            value(null.clone(), json!(3), null.clone()),
            value(json!("away"), null.clone(), null.clone()),
            value(null.clone(), json!(0), null.clone()),
            value(null.clone(), json!(121), null.clone()),
            value(null.clone(), json!(121), null),
        ]
    );
    assert!(!json!(p.listed(id, "writes")).to_string().contains("oven"));
}

#[test]
fn online_without_a_text_keeps_nothing() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    socket.also("notify-user", "demo-maya/userData");
    socket.also("notify-logged", "user-status");
    let end = iso(now_ms() + HOUR);
    let none = Value::Null;
    let on = json!("online");
    let full = json!({"status": "online", "message": "z", "expiresAt": end});
    let kept = [
        on.clone(),
        on.clone(),
        json!("z"),
        json!("manual"),
        json!(end),
    ];
    let bare = [
        on.clone(),
        on.clone(),
        json!(""),
        none.clone(),
        none.clone(),
    ];
    for body in [
        // An end that comes with it goes too.
        json!({"status": "online", "message": "", "expiresAt": end}),
        json!({"status": "online"}),
        json!({"message": "", "expiresAt": end}),
    ] {
        raw.set(&full);
        assert_eq!(raw.status(), kept);
        socket.heard();
        raw.set(&body);
        assert_eq!(raw.status(), bare, "{body}");
        let (data, args) = told_of(&socket.heard());
        let unset = json!({"statusText": 1, "statusSource": 1, "statusExpiresAt": 1});
        assert_eq!(data, json!({"diff": {"status": "online"}, "unset": unset}));
        let maya = json!([
            "demo-maya",
            "maya",
            1,
            "",
            "Maya Chen",
            ["user"],
            null,
            null
        ]);
        assert_eq!(args, maya);
    }
    // Blanks are a text that was sent.
    raw.set(&json!({"message": "  ", "expiresAt": end}));
    let blank = [on.clone(), on, json!(""), json!("manual"), json!(end)];
    assert_eq!(raw.status(), blank);
    // The same from another client.
    let set = format!("/__mock/presence?id={id}&user=maya&status=online&text=&expires={end}");
    p.ok("POST", &set);
    assert_eq!(raw.status(), bare);
}

#[test]
fn the_sockets_hear_of_a_status_as_the_echo_says() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    socket.also("notify-logged", "user-status");
    p.echo(id, "never");
    raw.set(&json!({"status": "busy"}));
    assert_eq!(names(&socket.heard()), [""; 0]);
    p.echo(id, "after");
    raw.set(&json!({"status": "away"}));
    let events = socket.some(2);
    assert_eq!(events[1].0, "notify-logged user-status maya 2");
}

#[test]
fn a_status_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    socket.also("notify-logged", "user-status");
    let set = |body: &Value| raw.refused("users.setStatus", body);
    for (body, what) in [
        (
            json!({"status": "gone"}),
            "must be equal to one of the allowed values",
        ),
        (json!({"message": {}}), "must be string"),
        (
            json!({"status": "busy", "more": 1}),
            "must NOT have additional properties",
        ),
    ] {
        assert_eq!(set(&body), unfit(what));
    }
    let neither = "Match error: Failed Match.OneOf, Match.Maybe or Match.Optional validation";
    for body in [
        json!({}),
        json!({"expiresAt": iso(now_ms() + HOUR)}),
        // The schema lets a null through.
        json!({"message": null, "status": "busy"}),
    ] {
        assert_eq!(set(&body), bare(neither));
    }
    for (key, who) in [("userId", "demo-leo"), ("username", "leo"), ("user", "leo")] {
        let answer = raw.post("users.setStatus", &json!({"status": "busy", key: who}));
        let refusal = json!({"success": false, "error": "unauthorized"});
        assert_eq!(answer, Some((403, refusal)), "{key}");
    }
    let says = |text: &str, kind: &str| thrown(text, kind, "users.setStatus");
    let bad = says("Invalid expiresAt date string", "error-invalid-date");
    let past = says("expiresAt must be a future date", "error-invalid-date");
    assert_eq!(set(&json!({"status": "busy", "expiresAt": "soon"})), bad);
    let old = json!({"status": "busy", "expiresAt": iso(now_ms() - 1_000)});
    assert_eq!(set(&old), past);

    // The text comes before the end, the end before the invisible status.
    p.setting(id, "Accounts_AllowInvisibleStatusOption", "false");
    let invisible = says("Invisible status is disabled", "error-status-not-allowed");
    assert_eq!(set(&json!({"status": "offline"})), invisible);
    let body = json!({"status": "offline", "expiresAt": "soon"});
    assert_eq!(set(&body), bad);
    p.setting(id, "Accounts_AllowUserStatusMessageChange", "false");
    let no_text = says("Change status is not allowed", "error-not-allowed");
    let body = json!({"message": "x", "expiresAt": "soon"});
    assert_eq!(set(&body), no_text);
    let heard = names(&socket.heard()).len();
    assert_eq!(heard, 2, "the two settings alone");
    assert!(p.writes(id).iter().all(|w| w[3] == false));
    // No text is none to refuse. An empty name is none, and one of the user's
    // own is enough.
    raw.set(&json!({"status": "busy", "message": "", "userId": "", "username": "", "user": ""}));
    raw.set(&json!({"status": "busy", "username": "maya", "user": "leo"}));
    p.setting(id, "Accounts_AllowInvisibleStatusOption", "true");
    raw.set(&json!({"status": "offline"}));
    // A text alone: the status that was chosen, which is not shown.
    p.setting(id, "Accounts_AllowInvisibleStatusOption", "false");
    assert_eq!(set(&json!({"message": ""})), invisible);
}

#[test]
fn the_workspace_has_statuses_of_its_own() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let list_of = |query: &str| raw.ok(&format!("custom-user-status.list{query}"));
    let all = list_of("");
    let counts = ["count", "offset", "total"].map(|key| all[key].clone());
    assert_eq!(counts, [2, 0, 2]);
    let all = list(&all["statuses"]);
    let one = json!({"_id": "demo-status-market", "name": "At the market", "statusType": "away",
                     "_updatedAt": "2026-12-01T08:00:00.000Z"});
    assert_eq!(all[0], one);
    let long = all[1]["name"].as_str().unwrap().chars().count();
    assert!((55..=65).contains(&long), "{long}");
    for (query, count, total) in [
        ("?name=MARKET", 1, 1),
        ("?_id=demo-status-oven", 1, 1),
        ("?count=1", 1, 2),
        ("?offset=2", 0, 2),
    ] {
        let page = list_of(query);
        assert_eq!(
            (&page["count"], &page["total"]),
            (&json!(count), &json!(total)),
            "{query}"
        );
    }
    for (how, status) in [("error", 500), ("limit", 429), ("not-found", 404)] {
        p.answer(id, "statuses", how);
        assert_eq!(raw.get("custom-user-status.list").0, status, "{how}");
    }
    let path = format!("/__mock/answer?id={id}&on=statuses&how=lost");
    assert_eq!(p.call("POST", &path).0, 400);
}

#[test]
fn another_client_sets_the_status() {
    let p = Program::start();
    let (id, raw) = p.detailed();
    let mut socket = Socket::new(&p, id, &raw);
    socket.also("notify-user", "demo-maya/userData");
    socket.also("notify-logged", "user-status");
    let end = now_ms() + HOUR;
    let set = |query: &str| {
        p.ok(
            "POST",
            &format!("/__mock/presence?id={id}&user=maya&{query}"),
        )
    };
    set(&format!(
        "status=busy&text=In%20the%20cellar&expires={}",
        iso(end)
    ));
    assert_eq!(raw.status()[2], "In the cellar");
    assert_eq!(raw.status()[4], iso(end));
    let (data, _) = told_of(&socket.heard());
    assert_eq!(data["diff"]["statusExpiresAt"], json!({"$date": end}));
    // Taken away.
    set("status=busy&text=");
    assert_eq!(raw.status()[2], "");
    assert_eq!(raw.status()[4], Value::Null);
    socket.heard();
    // Without the two it is as from the start.
    set("status=away");
    let none = Value::Null;
    assert_eq!(
        raw.status(),
        [
            json!("away"),
            none.clone(),
            none.clone(),
            none.clone(),
            none
        ]
    );
    let (data, args) = told_of(&socket.heard());
    assert_eq!(
        data,
        json!({"diff": {"status": "away"},
               "unset": {"statusText": 1, "statusSource": 1, "statusExpiresAt": 1}})
    );
    assert_eq!(
        args,
        json!([
            "demo-maya",
            "maya",
            2,
            null,
            "Maya Chen",
            ["user"],
            null,
            null
        ])
    );
    assert_eq!(p.writes(id), [Value::Null; 0]);
}

impl App {
    fn me(&self) -> Me {
        self.account.state().me.unwrap()
    }

    fn statuses(&self) -> StatusOptions {
        let a = self.account.clone();
        on_app(async move { a.status_options().await }).unwrap()
    }

    fn pick(&self, status: PresenceStatus, clear: StatusClear) -> Result<(), FfiError> {
        let a = self.account.clone();
        on_app(async move { a.set_status(status, clear).await })
    }

    fn say(&self, text: &str, clear: StatusClear) -> Result<(), FfiError> {
        let (a, text) = (self.account.clone(), text.to_owned());
        on_app(async move { a.set_status_text(text, clear).await })
    }

    fn keep(&self) -> Result<(), FfiError> {
        let a = self.account.clone();
        on_app(async move { a.keep_status().await })
    }
}

#[test]
fn the_app_sets_a_status() {
    let p = Program::start();
    let (id, url) = p.server("details");
    let (app, _) = App::listed(&url);
    wait("the workspace's own", || app.statuses().custom.len() == 2);
    let options = app.statuses();
    assert!(options.can_send && options.text_allowed && options.clear_after);
    assert_eq!(options.text_max, 120);
    assert_eq!(options.offered.len(), 4);
    assert_eq!(options.chosen, Some(PresenceStatus::Online));

    let soon = StatusClear::After {
        after: ClearAfter::Min30,
        utc_offset_min: 0,
    };
    let before = now_ms();
    assert_eq!(app.pick(PresenceStatus::Away, soon), Ok(()));
    let me = app.me();
    assert_eq!(me.status, PresenceStatus::Away);
    let end = me.status_expires_at_ms.unwrap();
    assert!((before + HOUR / 2 - 1_000..=now_ms() + HOUR / 2).contains(&end));
    // A text with the end that is there.
    assert_eq!(app.say("In the yard", StatusClear::Current), Ok(()));
    let me = app.me();
    assert_eq!(me.status_text.as_deref(), Some("In the yard"));
    assert_eq!(me.status_expires_at_ms, Some(end));
    assert_eq!(app.keep(), Ok(()));
    let me = app.me();
    assert_eq!(me.status_expires_at_ms, None);
    assert_eq!(me.status_text.as_deref(), Some("In the yard"));
    assert_eq!(me.status, PresenceStatus::Away);

    let custom = app.statuses().custom[1].clone();
    let at_ms = now_ms() + 2 * HOUR;
    let a = app.account.clone();
    on_app(async move {
        a.set_custom_status(custom.id, StatusClear::At { at_ms })
            .await
    })
    .unwrap();
    let me = app.me();
    assert_eq!(me.status, PresenceStatus::Busy);
    assert_eq!(me.status_text, Some(custom.name));
    assert_eq!(me.status_expires_at_ms, Some(at_ms));

    // After a new session it is the same.
    let synced = p.count(id, "/api/v1/me");
    p.ok("POST", &format!("/__mock/kill?id={id}"));
    wait("another session", || {
        p.count(id, "/api/v1/me") > synced
            && app.account.state().connection == Connection::Online
            && app.account.state().sync == SyncStatus::Idle
    });
    let me = app.me();
    assert_eq!(me.status_expires_at_ms, Some(at_ms));
    assert_eq!(me.status, PresenceStatus::Busy);
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn an_online_status_of_the_app_has_no_end_and_keeps_its_text() {
    let p = Program::start();
    let (id, url) = p.server("details");
    let raw = Raw::new(&url);
    // No event puts right what the app shows after the answer.
    p.echo(id, "never");
    let (app, _) = App::listed(&url);
    let none = Value::Null;
    let on = json!("online");
    let bare = [on.clone(), on.clone(), json!(""), none.clone(), none];
    let soon = StatusClear::After {
        after: ClearAfter::Min30,
        utc_offset_min: 0,
    };
    let shown = || {
        let me = app.me();
        (me.status_text, me.status_expires_at_ms)
    };
    assert_eq!(app.pick(PresenceStatus::Online, soon), Ok(()));
    assert_eq!(raw.status(), bare);
    assert_eq!(shown(), (None, None));

    let at_ms = now_ms() + HOUR;
    assert_eq!(app.say("z", StatusClear::At { at_ms }), Ok(()));
    let kept = [
        on.clone(),
        on,
        json!("z"),
        json!("manual"),
        json!(iso(at_ms)),
    ];
    assert_eq!(raw.status(), kept);
    assert_eq!(app.keep(), Ok(()));
    let [status, default, text, source, _] = kept;
    assert_eq!(raw.status(), [status, default, text, source, Value::Null]);
    assert_eq!(shown(), (Some("z".to_owned()), None));

    // Without the text nothing is left that could end.
    assert_eq!(app.say("z", StatusClear::At { at_ms }), Ok(()));
    assert_eq!(app.say("", StatusClear::At { at_ms }), Ok(()));
    assert_eq!(raw.status(), bare);
    assert_eq!(shown(), (None, None));
}

#[test]
fn the_app_is_refused_a_status() {
    let p = Program::start();
    let (id, url) = p.server("details");
    let (app, _) = App::listed(&url);
    p.answer(id, "status", "limit");
    let error = app
        .pick(PresenceStatus::Busy, StatusClear::Never)
        .unwrap_err();
    assert!(
        matches!(
            error,
            FfiError::RateLimited {
                retry_after_ms: Some(0..=2_000)
            }
        ),
        "{error:?}"
    );
    assert_eq!(app.me().status, PresenceStatus::Online);
    p.answer(id, "status", "lost");
    assert!(app.pick(PresenceStatus::Busy, StatusClear::Never).is_err());
    wait("the lost one", || app.me().status == PresenceStatus::Busy);
    p.answer(id, "status", "ok");

    p.setting(id, "Accounts_AllowInvisibleStatusOption", "false");
    wait("no invisible status", || app.statuses().offered.len() == 3);
    let invisible = app.pick(PresenceStatus::Offline, StatusClear::Never);
    let refused = Err(FfiError::Refused {
        refusal: Refusal::NotAllowed,
    });
    assert_eq!(invisible, refused);
    p.setting(id, "Accounts_AllowUserStatusMessageChange", "false");
    wait("no texts", || !app.statuses().text_allowed);
    assert!(app.statuses().custom.is_empty());
    assert_eq!(app.say("x", StatusClear::Never), refused);
    assert_eq!(p.writes(id).len(), 2);

    // What was set from elsewhere.
    let end = now_ms() + HOUR;
    let query = format!("status=away&text=Here&expires={}", iso(end));
    p.ok(
        "POST",
        &format!("/__mock/presence?id={id}&user=maya&{query}"),
    );
    wait("the status from elsewhere", || {
        let me = app.me();
        me.status == PresenceStatus::Away
            && me.status_text.as_deref() == Some("Here")
            && me.status_expires_at_ms == Some(end)
    });
}
