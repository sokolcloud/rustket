//! The own status (`Me`'s status fields, `Account.status_options`,
//! `set_status`, `set_custom_status`, `set_status_text`, `keep_status`)
//! against the mock server of `support/mock_rc.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, FixedOffset, Utc};
use rocketchat::RcDate;
use rustket_ffi::{
    Account, ClearAfter, FfiError, Me, PresenceStatus, Refusal, Rustket, StatusClear, StatusOptions,
};
use serde_json::{Value, json};
use support::account::*;
use support::block_on_foreign;
use support::mock_rc::{Gate, MockRc, Reply, fixture};

const SET_STATUS: &str = "/api/v1/users.setStatus";

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

struct Setup {
    mock: MockRc,
    rk: Arc<Rustket>,
    account: Arc<Account>,
    _rec: Arc<Recorder>,
    /// The answers `users.setStatus` gets in turn; `ok` after them.
    answers: Arc<Mutex<Vec<Reply>>>,
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

/// `/me` of the fixture with `extra`'s fields over it.
fn me_with(mock: &MockRc, extra: &Value) {
    let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap();
    for (k, v) in extra.as_object().unwrap() {
        me[k] = v.clone();
    }
    mock.route("GET", "/api/v1/me", Reply::json(200, me));
}

fn iso(ms: i64) -> String {
    RcDate::from_millis(ms).unwrap().to_iso()
}

fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

/// The custom statuses of the mock: "Focus" (busy) and "Hidden"
/// (invisible), and one with an id longer than the facade keeps.
fn customs(mock: &MockRc) {
    let statuses = json!([
        {"_id": "c-hidden", "name": "Hidden", "statusType": "offline"},
        {"_id": "c-focus", "name": "Focus", "statusType": "busy"},
        {"_id": "x".repeat(300), "name": "Long id", "statusType": "away"},
    ]);
    mock.route(
        "GET",
        "/api/v1/custom-user-status.list",
        Reply::json(
            200,
            json!({"statuses": statuses, "count": 3, "offset": 0, "total": 3, "success": true}),
        ),
    );
}

/// A signed-in account on a mock whose `/me` is alice online (chosen) with
/// the text "Lunch" and `extra` over it; `prepare` runs before the sign-in.
/// `None` when a proxy hides the mock.
fn setup(name: &str, extra: Value, prepare: impl FnOnce(&MockRc)) -> Option<Setup> {
    let mock = MockRc::start();
    let mut me = json!({"status": "online", "statusDefault": "online", "statusText": "Lunch"});
    for (k, v) in extra.as_object().unwrap() {
        me[k] = v.clone();
    }
    me_with(&mock, &me);
    customs(&mock);
    let answers: Arc<Mutex<Vec<Reply>>> = Arc::default();
    let a = answers.clone();
    mock.route_fn("POST", SET_STATUS, move |_| {
        let mut a = a.lock().unwrap();
        if a.is_empty() { ok() } else { a.remove(0) }
    });
    prepare(&mock);
    let (rk, account, _dirs) = account_on(&mock, name);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    Some(Setup {
        mock,
        rk,
        account,
        _rec: rec,
        answers,
    })
}

impl Setup {
    fn answer_next(&self, reply: Reply) {
        self.answers.lock().unwrap().push(reply);
    }

    fn me(&self) -> Me {
        self.account.state().me.expect("signed in")
    }

    /// The bodies of the `users.setStatus` requests so far.
    fn sent(&self) -> Vec<Value> {
        self.mock
            .requests_to("POST", SET_STATUS)
            .iter()
            .map(|r| r.json())
            .collect()
    }

    fn options(&self) -> StatusOptions {
        let a = self.account.clone();
        block_on_foreign(async move { a.status_options().await }).unwrap()
    }

    fn set(&self, status: PresenceStatus, clear: StatusClear) -> Result<(), FfiError> {
        let a = self.account.clone();
        block_on_foreign(async move { a.set_status(status, clear).await })
    }

    fn custom(&self, id: &str, clear: StatusClear) -> Result<(), FfiError> {
        let (a, id) = (self.account.clone(), id.to_owned());
        block_on_foreign(async move { a.set_custom_status(id, clear).await })
    }

    fn text(&self, text: &str, clear: StatusClear) -> Result<(), FfiError> {
        let (a, text) = (self.account.clone(), text.to_owned());
        block_on_foreign(async move { a.set_status_text(text, clear).await })
    }

    fn keep(&self) -> Result<(), FfiError> {
        let a = self.account.clone();
        block_on_foreign(async move { a.keep_status().await })
    }

    fn suspend(&self) {
        let rk = self.rk.clone();
        block_on_foreign(async move { rk.suspend().await }).unwrap();
    }
}

fn not_allowed() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::NotAllowed,
    }
}

fn expires_ms(body: &Value) -> Option<i64> {
    body["expiresAt"]
        .as_str()
        .map(|s| DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis())
}

/// `Me` carries the own text (a label), a future server expiry and whether
/// the text was cut; a past expiry is not shown.
#[test]
fn me_carries_the_status_text_and_a_future_expiry() {
    let at = now_ms() / 1000 * 1000 + 3_600_000;
    let Some(s) = setup(
        "own-me",
        json!({"status": "busy", "statusDefault": "busy", "statusText": "In  a\nmeeting",
               "statusExpiresAt": iso(at)}),
        |_| {},
    ) else {
        return;
    };
    let me = s.me();
    assert_eq!(me.status, PresenceStatus::Busy);
    assert_eq!(me.status_text.as_deref(), Some("In a meeting"));
    assert_eq!(me.status_expires_at_ms, Some(at));
    assert!(!me.status_text_cut);

    let Some(s) = setup(
        "own-me-cut",
        json!({"statusText": "s".repeat(600), "statusExpiresAt": iso(now_ms() - 60_000)}),
        |_| {},
    ) else {
        return;
    };
    let me = s.me();
    let text = me.status_text.unwrap();
    assert!(text.chars().count() <= 300, "{}", text.len());
    assert!(text.ends_with('…'));
    assert!(me.status_text_cut);
    assert_eq!(me.status_expires_at_ms, None);
    let blank = setup("own-me-blank", json!({"statusText": "  "}), |_| {}).unwrap();
    assert_eq!(blank.me().status_text, None);
}

/// What can be chosen follows the server's settings: invisible and the
/// custom statuses, the text permission.
#[test]
fn status_options_follow_the_server_settings() {
    let Some(s) = setup("own-options", json!({}), |_| {}) else {
        return;
    };
    let o = s.options();
    assert!(o.can_send);
    assert_eq!(
        o.offered,
        [
            PresenceStatus::Online,
            PresenceStatus::Away,
            PresenceStatus::Busy,
            PresenceStatus::Offline
        ]
    );
    assert_eq!(o.chosen, Some(PresenceStatus::Online));
    let custom: Vec<(&str, &str, PresenceStatus)> = o
        .custom
        .iter()
        .map(|c| (c.id.as_str(), c.name.as_str(), c.status))
        .collect();
    assert_eq!(
        custom,
        [
            ("c-focus", "Focus", PresenceStatus::Busy),
            ("c-hidden", "Hidden", PresenceStatus::Offline)
        ]
    );
    assert!(o.text_allowed);
    assert_eq!(o.text_max, 120);
    assert!(o.clear_after);
    assert!(o.recent_texts.is_empty());

    let s = setup("own-options-invisible", json!({}), |m| {
        m.set_setting("Accounts_AllowInvisibleStatusOption", json!(false));
    })
    .unwrap();
    let o = s.options();
    assert_eq!(
        o.offered,
        [
            PresenceStatus::Online,
            PresenceStatus::Away,
            PresenceStatus::Busy
        ]
    );
    assert_eq!(o.custom.len(), 1);
    assert_eq!(o.custom[0].id, "c-focus");

    let s = setup("own-options-text", json!({}), |m| {
        m.set_setting("Accounts_AllowUserStatusMessageChange", json!(false));
    })
    .unwrap();
    let o = s.options();
    assert!(!o.text_allowed);
    assert!(o.custom.is_empty());
    assert_eq!(s.text("Hi", StatusClear::Never), Err(not_allowed()));
    // A preset sends no text where texts are not allowed.
    assert_eq!(s.set(PresenceStatus::Away, StatusClear::Never), Ok(()));
    assert_eq!(s.sent(), [json!({"status": "away"})]);
    assert_eq!(s.me().status_text.as_deref(), Some("Lunch"));
}

/// A status, a custom status or a text the server does not offer is
/// refused before anything is sent.
#[test]
fn a_status_not_offered_is_refused_before_sending() {
    let Some(s) = setup("own-not-offered", json!({}), |m| {
        m.set_setting("Accounts_AllowInvisibleStatusOption", json!(false));
    }) else {
        return;
    };
    assert_eq!(
        s.set(PresenceStatus::Offline, StatusClear::Never),
        Err(not_allowed())
    );
    assert_eq!(s.custom("c-hidden", StatusClear::Never), Err(not_allowed()));
    assert_eq!(s.custom("unknown", StatusClear::Never), Err(not_allowed()));
    assert_eq!(
        s.custom(&"x".repeat(300), StatusClear::Never),
        Err(not_allowed())
    );
    assert!(s.sent().is_empty());
    assert_eq!(s.me().status, PresenceStatus::Online);
}

/// A preset sends its status with an empty text, which clears the text; the
/// pick is the chosen status.
#[test]
fn a_preset_status_clears_the_text() {
    let Some(s) = setup("own-preset", json!({}), |_| {}) else {
        return;
    };
    assert_eq!(s.set(PresenceStatus::Away, StatusClear::Never), Ok(()));
    assert_eq!(s.sent(), [json!({"status": "away", "message": ""})]);
    let me = s.me();
    assert_eq!(me.status, PresenceStatus::Away);
    assert_eq!(me.status_text, None);
    assert_eq!(s.options().chosen, Some(PresenceStatus::Away));
    // A custom status: its type and its name.
    assert_eq!(s.custom("c-focus", StatusClear::Never), Ok(()));
    assert_eq!(s.sent()[1], json!({"status": "busy", "message": "Focus"}));
    let me = s.me();
    assert_eq!(me.status, PresenceStatus::Busy);
    assert_eq!(me.status_text.as_deref(), Some("Focus"));
}

/// A text alone sends no status: the server keeps the chosen one, and so
/// does the state.
#[test]
fn a_text_alone_keeps_the_chosen_status() {
    let Some(s) = setup(
        "own-text",
        json!({"status": "busy", "statusDefault": "busy"}),
        |_| {},
    ) else {
        return;
    };
    assert_eq!(s.text("  Focus time  ", StatusClear::Never), Ok(()));
    assert_eq!(s.sent(), [json!({"message": "Focus time"})]);
    let me = s.me();
    assert_eq!(me.status, PresenceStatus::Busy);
    assert_eq!(me.status_text.as_deref(), Some("Focus time"));
    assert_eq!(s.options().chosen, Some(PresenceStatus::Busy));
    // An empty text clears it.
    assert_eq!(s.text(" ", StatusClear::Never), Ok(()));
    assert_eq!(s.sent()[1], json!({"message": ""}));
    assert_eq!(s.me().status_text, None);
    // Longer than 120 UTF-16 code units after trimming: nothing sent
    // (61 emoji are 122 units).
    for long in [format!("  {}  ", "é".repeat(121)), "😀".repeat(61)] {
        assert!(matches!(
            s.text(&long, StatusClear::Never),
            Err(FfiError::InvalidArgument { .. })
        ));
    }
    assert_eq!(s.text(&"é".repeat(120), StatusClear::Never), Ok(()));
    assert_eq!(s.sent().len(), 3);
}

/// A cut text passed back unchanged (as the account holds it or as `Me`
/// shows it) sends nothing; a new text is sent.
#[test]
fn a_cut_text_sent_back_sends_nothing() {
    let long = "s".repeat(600);
    let Some(s) = setup("own-cut", json!({"statusText": long}), |_| {}) else {
        return;
    };
    let shown = s.me().status_text.unwrap();
    assert_eq!(s.text(&shown, StatusClear::Current), Ok(()));
    assert!(s.sent().is_empty());
    assert_eq!(s.text("Short", StatusClear::Current), Ok(()));
    assert_eq!(s.sent(), [json!({"message": "Short"})]);
    let me = s.me();
    assert_eq!(me.status_text.as_deref(), Some("Short"));
    assert!(!me.status_text_cut);
}

/// The marks Hebrew and Arabic need stay in the own status, so that an edit
/// of it keeps them; a cut one passed back unchanged still sends nothing.
#[test]
fn a_status_keeps_its_direction_marks() {
    let words = "\u{200F}C++ \u{200F}!";
    let Some(s) = setup("own-marks", json!({"statusText": words}), |_| {}) else {
        return;
    };
    assert_eq!(s.me().status_text.as_deref(), Some(words));
    let long = words.repeat(100);
    let s = setup("own-marks-cut", json!({"statusText": long}), |_| {}).unwrap();
    let me = s.me();
    assert!(me.status_text_cut);
    let shown = me.status_text.unwrap();
    assert!(
        shown.starts_with(words) && shown.ends_with('…'),
        "{shown:?}"
    );
    assert_eq!(s.text(&shown, StatusClear::Current), Ok(()));
    assert!(s.sent().is_empty());
}

/// "Clear after" goes as `expiresAt` where the server clears statuses, and
/// the state shows it; a time not in the future and an offset out of range
/// are refused before sending.
#[test]
fn clear_after_is_sent_where_the_server_clears() {
    let Some(s) = setup("own-clear", json!({}), |_| {}) else {
        return;
    };
    let before = now_ms();
    let after_30 = StatusClear::After {
        after: ClearAfter::Min30,
        utc_offset_min: 0,
    };
    assert_eq!(s.set(PresenceStatus::Away, after_30), Ok(()));
    let after = now_ms();
    let at = expires_ms(&s.sent()[0]).unwrap();
    assert!(
        (before + 1_800_000 - 1000..=after + 1_800_000).contains(&at),
        "{at}"
    );
    assert_eq!(s.me().status_expires_at_ms, Some(at));

    let at = now_ms() / 1000 * 1000 + 7_200_000;
    assert_eq!(
        s.set(PresenceStatus::Busy, StatusClear::At { at_ms: at }),
        Ok(())
    );
    assert_eq!(expires_ms(&s.sent()[1]), Some(at));
    assert_eq!(s.sent()[1]["status"], "busy");
    assert_eq!(s.me().status_expires_at_ms, Some(at));

    for clear in [
        StatusClear::At {
            at_ms: now_ms() - 1000,
        },
        StatusClear::After {
            after: ClearAfter::Today,
            utc_offset_min: 24 * 60,
        },
        StatusClear::After {
            after: ClearAfter::Today,
            utc_offset_min: 18 * 60 + 1,
        },
        StatusClear::After {
            after: ClearAfter::Today,
            utc_offset_min: -(18 * 60 + 1),
        },
        StatusClear::At { at_ms: i64::MAX },
    ] {
        assert!(
            matches!(
                s.set(PresenceStatus::Away, clear),
                Err(FfiError::InvalidArgument { .. })
            ),
            "{clear:?}"
        );
    }
    assert_eq!(s.sent().len(), 2);
    // ±18 hours is the widest offset taken.
    for utc_offset_min in [18 * 60, -18 * 60] {
        let clear = StatusClear::After {
            after: ClearAfter::Today,
            utc_offset_min,
        };
        assert_eq!(s.set(PresenceStatus::Away, clear), Ok(()));
    }
    assert_eq!(s.sent().len(), 4);
    // `Never` drops the expiry.
    assert_eq!(s.set(PresenceStatus::Online, StatusClear::Never), Ok(()));
    assert_eq!(expires_ms(&s.sent()[4]), None);
    assert_eq!(s.me().status_expires_at_ms, None);
}

/// Before Rocket.Chat 8.6 the server does not clear statuses: a time is
/// `Unsupported` with nothing sent, a status without one works.
#[test]
fn clear_after_is_unsupported_on_older_servers() {
    let Some(s) = setup("own-old", json!({}), |m| {
        let info = fixture("info.json").replace(r#""version": "8.9""#, r#""version": "8.5""#);
        assert!(info.contains(r#""version": "8.5""#));
        m.route(
            "GET",
            "/api/info",
            Reply::raw(200, "application/json", info),
        );
    }) else {
        return;
    };
    assert!(!s.options().clear_after);
    let unsupported = |r: Result<(), FfiError>| {
        assert!(matches!(r, Err(FfiError::Unsupported { .. })), "{r:?}");
    };
    unsupported(s.set(
        PresenceStatus::Away,
        StatusClear::After {
            after: ClearAfter::Hour1,
            utc_offset_min: 0,
        },
    ));
    unsupported(s.set(
        PresenceStatus::Away,
        StatusClear::At {
            at_ms: now_ms() + 3_600_000,
        },
    ));
    unsupported(s.text(
        "Back soon",
        StatusClear::After {
            after: ClearAfter::Today,
            utc_offset_min: 0,
        },
    ));
    assert!(s.sent().is_empty());
    assert_eq!(s.set(PresenceStatus::Away, StatusClear::Never), Ok(()));
    assert_eq!(s.text("Back soon", StatusClear::Current), Ok(()));
    assert_eq!(s.keep(), Ok(()));
    assert_eq!(
        s.sent(),
        [
            json!({"status": "away", "message": ""}),
            json!({"message": "Back soon"})
        ]
    );
}

/// "Today" ends at the next midnight at the offset the host passes, not at
/// the device's or UTC's.
#[test]
fn today_uses_the_given_offset() {
    let Some(s) = setup("own-today", json!({}), |_| {}) else {
        return;
    };
    let midnight = |tz: FixedOffset| {
        let local = Utc::now().with_timezone(&tz);
        local
            .date_naive()
            .succ_opt()
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(tz)
            .unwrap()
            .timestamp_millis()
    };
    for (i, offset) in [420, -300].into_iter().enumerate() {
        let tz = FixedOffset::east_opt(offset * 60).unwrap();
        let before = midnight(tz);
        let clear = StatusClear::After {
            after: ClearAfter::Today,
            utc_offset_min: offset,
        };
        assert_eq!(s.set(PresenceStatus::Busy, clear), Ok(()));
        let after = midnight(tz);
        let at = expires_ms(&s.sent()[i]).unwrap();
        assert!(at == before || at == after, "{offset}: {at}");
        assert_eq!(s.me().status_expires_at_ms, Some(at));
    }
}

/// `Current` sends the current expiry again with a new text; another
/// choice replaces it.
#[test]
fn current_keeps_the_expiry_with_a_new_text() {
    let at = now_ms() / 1000 * 1000 + 3_600_000;
    let Some(s) = setup("own-current", json!({"statusExpiresAt": iso(at)}), |_| {}) else {
        return;
    };
    assert_eq!(s.me().status_expires_at_ms, Some(at));
    assert_eq!(s.text("Still out", StatusClear::Current), Ok(()));
    assert_eq!(
        s.sent(),
        [json!({"message": "Still out", "expiresAt": iso(at)})]
    );
    let me = s.me();
    assert_eq!(me.status_text.as_deref(), Some("Still out"));
    assert_eq!(me.status_expires_at_ms, Some(at));
    assert_eq!(s.text("Back", StatusClear::Never), Ok(()));
    assert_eq!(s.sent()[1], json!({"message": "Back"}));
    assert_eq!(s.me().status_expires_at_ms, None);
    // Without an expiry `Current` sends none.
    assert_eq!(s.set(PresenceStatus::Away, StatusClear::Current), Ok(()));
    assert_eq!(s.sent()[2], json!({"status": "away", "message": ""}));
}

/// "Keep this status" sends the chosen status alone, without `expiresAt`:
/// the expiry goes, the text stays. Without an expiry it sends nothing.
#[test]
fn keep_status_drops_the_expiry() {
    let at = now_ms() + 3_600_000;
    let Some(s) = setup(
        "own-keep",
        json!({"status": "busy", "statusDefault": "busy", "statusExpiresAt": iso(at)}),
        |_| {},
    ) else {
        return;
    };
    assert!(s.me().status_expires_at_ms.is_some());
    assert_eq!(s.keep(), Ok(()));
    assert_eq!(s.sent(), [json!({"status": "busy"})]);
    let me = s.me();
    assert_eq!(me.status_expires_at_ms, None);
    assert_eq!(me.status, PresenceStatus::Busy);
    assert_eq!(me.status_text.as_deref(), Some("Lunch"));
    assert_eq!(s.keep(), Ok(()));
    assert_eq!(s.sent().len(), 1);
}

/// The server gives online without a text no expiry and clears the text of
/// one that is set without it: no time is sent, and the text goes along.
#[test]
fn online_has_an_expiry_only_with_a_text() {
    let at = now_ms() + 3_600_000;
    let Some(s) = setup("own-online", json!({"statusExpiresAt": iso(at)}), |_| {}) else {
        return;
    };
    let clear = StatusClear::At { at_ms: at };
    assert_eq!(s.me().status_expires_at_ms, Some(at));
    assert_eq!(s.keep(), Ok(()));
    let shown = || {
        let me = s.me();
        (me.status_text, me.status_expires_at_ms)
    };
    assert_eq!(shown(), (Some("Lunch".to_owned()), None));
    assert_eq!(s.text("Out", clear), Ok(()));
    assert_eq!(shown(), (Some("Out".to_owned()), Some(at)));
    assert_eq!(s.text("", clear), Ok(()));
    assert_eq!(shown(), (None, None));
    assert_eq!(s.set(PresenceStatus::Online, clear), Ok(()));
    assert_eq!(shown(), (None, None));
    let past = StatusClear::At { at_ms: 1 };
    let refused = s.set(PresenceStatus::Online, past);
    assert!(matches!(refused, Err(FfiError::InvalidArgument { .. })));
    assert_eq!(
        s.sent(),
        [
            json!({"status": "online", "message": "Lunch"}),
            json!({"message": "Out", "expiresAt": iso(at)}),
            json!({"message": ""}),
            json!({"status": "online", "message": ""}),
        ]
    );
}

/// The text would be lost, and it cannot be sent: nothing is.
#[test]
fn an_online_status_whose_text_cannot_be_sent_is_not_kept() {
    let at = now_ms() + 3_600_000;
    let extra = json!({"statusText": "s".repeat(600), "statusExpiresAt": iso(at)});
    let Some(s) = setup("own-online-cut", extra, |_| {}) else {
        return;
    };
    assert!(matches!(s.keep(), Err(FfiError::Unsupported { .. })));
    assert_eq!(s.sent().len(), 0);
    assert_eq!(s.me().status_expires_at_ms, Some(at));
}

/// When a write answers `Ok`, the state the caller reads already shows it.
#[test]
fn the_state_is_published_before_the_answer() {
    let Some(s) = setup("own-published", json!({}), |_| {}) else {
        return;
    };
    // The publish follows the answer within microseconds when the order is
    // broken: each check catches it only sometimes, so it runs 60 times.
    let rounds = [
        (PresenceStatus::Away, "One"),
        (PresenceStatus::Busy, "Two"),
        (PresenceStatus::Online, "Three"),
    ];
    for (status, text) in rounds.into_iter().cycle().take(30) {
        assert_eq!(s.set(status, StatusClear::Never), Ok(()));
        assert_eq!(s.account.state().me.unwrap().status, status);
        assert_eq!(s.text(text, StatusClear::Never), Ok(()));
        assert_eq!(
            s.account.state().me.unwrap().status_text.as_deref(),
            Some(text)
        );
    }
}

/// An error applies nothing: a server failure and a lost connection (the
/// answer is not known), a refusal.
#[test]
fn an_unknown_answer_applies_nothing() {
    let Some(s) = setup("own-unknown", json!({}), |_| {}) else {
        return;
    };
    let before = s.me();
    s.answer_next(Reply::json(500, json!({"success": false})));
    assert!(matches!(
        s.set(PresenceStatus::Away, StatusClear::Never),
        Err(FfiError::Server { .. })
    ));
    s.answer_next(Reply::cut());
    let r = s.text("Gone", StatusClear::Never);
    assert!(matches!(r, Err(FfiError::Network { .. })), "{r:?}");
    s.answer_next(Reply::json(
        400,
        json!({"success": false, "error": "Change status is not allowed [error-not-allowed]",
               "errorType": "error-not-allowed"}),
    ));
    assert_eq!(s.text("Nope", StatusClear::Never), Err(not_allowed()));
    s.answer_next(Reply::rate_limited(30_000));
    let r = s.set(PresenceStatus::Busy, StatusClear::Never);
    assert!(matches!(r, Err(FfiError::RateLimited { .. })), "{r:?}");
    assert_eq!(s.sent().len(), 4);
    assert_eq!(s.me(), before);
    assert!(s.options().recent_texts.is_empty());
}

/// The server's `error-status-not-allowed` (invisible is off) is
/// `Refused { NotAllowed }`.
#[test]
fn status_not_allowed_maps_to_not_allowed() {
    let Some(s) = setup("own-invisible-refused", json!({}), |_| {}) else {
        return;
    };
    s.answer_next(Reply::json(
        400,
        json!({"success": false, "error": "Invisible status is disabled [error-status-not-allowed]",
               "errorType": "error-status-not-allowed"}),
    ));
    assert_eq!(
        s.set(PresenceStatus::Offline, StatusClear::Never),
        Err(not_allowed())
    );
    assert_eq!(s.me().status, PresenceStatus::Online);
}

/// While the app is suspended a write is `NotConnected` and nothing is
/// sent; `can_send` says so.
#[test]
fn nothing_is_sent_while_suspended() {
    let Some(s) = setup("own-suspended", json!({}), |_| {}) else {
        return;
    };
    s.suspend();
    assert!(!s.options().can_send);
    assert_eq!(
        s.set(PresenceStatus::Away, StatusClear::Never),
        Err(FfiError::NotConnected)
    );
    assert_eq!(
        s.text("Asleep", StatusClear::Never),
        Err(FfiError::NotConnected)
    );
    assert_eq!(
        s.custom("c-focus", StatusClear::Never),
        Err(FfiError::NotConnected)
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.sent().is_empty());
    s.rk.resume();
}

/// A waiting write is checked at its turn: a suspension while the first
/// runs lets the first finish and answers the second `NotConnected`, with
/// one request sent.
#[test]
fn a_queued_write_is_checked_at_its_turn() {
    let Some(s) = setup("own-queued", json!({}), |_| {}) else {
        return;
    };
    let gate = Gate::new();
    s.answer_next(ok().held(&gate));
    let a = s.account.clone();
    let first = begun(async move { a.set_status(PresenceStatus::Away, StatusClear::Never).await });
    s.mock.wait_request(|r| r.is("POST", SET_STATUS));
    let a = s.account.clone();
    let second = begun(async move { a.set_status_text("Queued".into(), StatusClear::Never).await });
    s.suspend();
    gate.open();
    assert_eq!(join_within(first), Ok(()));
    assert_eq!(join_within(second), Err(FfiError::NotConnected));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.sent(), [json!({"status": "away", "message": ""})]);
    s.rk.resume();
}

/// Before the first load of the sign-in is applied nothing is sent:
/// `can_send` is false and a write is `NotConnected`.
#[test]
fn nothing_is_sent_before_the_first_load() {
    let mock = MockRc::start();
    me_with(
        &mock,
        &json!({"status": "online", "statusDefault": "online", "statusText": "Lunch"}),
    );
    customs(&mock);
    mock.route("POST", SET_STATUS, ok());
    let gate = Gate::new();
    let held = Reply::fixture(200, "subscriptions_get.json").held(&gate);
    let first = std::sync::atomic::AtomicBool::new(true);
    mock.route_fn("GET", "/api/v1/subscriptions.get", move |_| {
        if first.swap(false, Ordering::SeqCst) {
            held.clone()
        } else {
            Reply::fixture(200, "subscriptions_get.json")
        }
    });
    let (_rk, account, _dirs) = account_on(&mock, "own-first-load");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(
        login(&account, "alice", "pw"),
        Ok(rustket_ffi::LoginOutcome::SignedIn)
    );
    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
    let options = || {
        let a = account.clone();
        block_on_foreign(async move { a.status_options().await }).unwrap()
    };
    assert!(!options().can_send);
    let a = account.clone();
    assert_eq!(
        block_on_foreign(
            async move { a.set_status(PresenceStatus::Away, StatusClear::Never).await }
        ),
        Err(FfiError::NotConnected)
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(mock.requests_to("POST", SET_STATUS).is_empty());
    gate.open();
    wait_until("the first load", || options().can_send);
}

/// No status text, custom name or server text reaches an error text or a
/// log line.
#[test]
fn no_status_text_in_errors_or_logs() {
    const TYPED: &str = "status-text-5e1d";
    const NAME: &str = "custom-name-9b4c";
    const SERVER: &str = "server-text-a7f2";
    let logs = logs();
    let Some(s) = setup("own-logs", json!({}), |mock| {
        mock.route(
            "GET",
            "/api/v1/custom-user-status.list",
            Reply::json(
                200,
                json!({"statuses": [{"_id": "c-mark", "name": NAME, "statusType": "busy"}],
                       "count": 1, "offset": 0, "total": 1, "success": true}),
            ),
        );
    }) else {
        return;
    };
    let refusal = || {
        Reply::json(
            400,
            json!({"success": false, "error": format!("{SERVER} {TYPED} {NAME}"),
                   "errorType": format!("{SERVER}-type")}),
        )
    };
    let mut errors = Vec::new();
    errors.push(s.text(&TYPED.repeat(20), StatusClear::Never).unwrap_err());
    errors.push(s.custom(TYPED, StatusClear::Never).unwrap_err());
    s.answer_next(refusal());
    errors.push(s.text(TYPED, StatusClear::Never).unwrap_err());
    s.answer_next(refusal());
    errors.push(s.custom("c-mark", StatusClear::Never).unwrap_err());
    s.answer_next(Reply::json(500, json!({"success": false, "error": SERVER})));
    errors.push(s.set(PresenceStatus::Away, StatusClear::Never).unwrap_err());
    assert_eq!(s.sent().len(), 3);
    for e in &errors {
        for text in [format!("{e}"), format!("{e:?}")] {
            for secret in [TYPED, NAME, SERVER] {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
        }
    }
    wait_log(&logs, &s.account.server_id(), "a status write failed");
    for out in logs.flushed() {
        for secret in [TYPED, NAME, SERVER] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}

/// Writes run one at a time, in the order asked: the second is sent only
/// after the first was answered, and answers after it.
#[test]
fn own_writes_run_in_order() {
    let Some(s) = setup("own-order", json!({}), |_| {}) else {
        return;
    };
    // Each answer has a gate of its own: the callers finish on threads of
    // their own, so the order in which they wake says nothing.
    let gates = [Gate::new(), Gate::new(), Gate::new()];
    for gate in &gates {
        s.answer_next(ok().held(gate));
    }
    let a = s.account.clone();
    let first = begun(async move { a.set_status(PresenceStatus::Away, StatusClear::Never).await });
    s.mock.wait_request(|r| r.is("POST", SET_STATUS));
    let a = s.account.clone();
    let second = begun(async move { a.set_status_text("Later".into(), StatusClear::Never).await });
    let a = s.account.clone();
    let third = begun(async move { a.set_status(PresenceStatus::Busy, StatusClear::Never).await });
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.sent().len(), 1, "a second write went out early");
    gates[0].open();
    assert_eq!(join_within(first), Ok(()));
    wait_until("the second write", || s.sent().len() == 2);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.sent().len(), 2, "the third write went out early");
    assert!(!second.is_finished(), "answered before the server did");
    gates[1].open();
    assert_eq!(join_within(second), Ok(()));
    wait_until("the third write", || s.sent().len() == 3);
    gates[2].open();
    assert_eq!(join_within(third), Ok(()));
    assert_eq!(
        s.sent(),
        [
            json!({"status": "away", "message": ""}),
            json!({"message": "Later"}),
            json!({"status": "busy", "message": ""})
        ]
    );
    let me = s.me();
    assert_eq!(me.status, PresenceStatus::Busy);
    assert_eq!(me.status_text, None);
}

/// A caller that stops waiting does not stop its write: it is sent once and
/// applied when the server answers.
#[test]
fn a_cancelled_caller_does_not_stop_the_write() {
    let Some(s) = setup("own-cancelled", json!({}), |_| {}) else {
        return;
    };
    let gate = Gate::new();
    s.answer_next(ok().held(&gate));
    let a = s.account.clone();
    poll_once_and_drop(async move { a.set_status(PresenceStatus::Busy, StatusClear::Never).await });
    s.mock.wait_request(|r| r.is("POST", SET_STATUS));
    gate.open();
    wait_until("the busy status", || {
        s.account
            .state()
            .me
            .is_some_and(|m| m.status == PresenceStatus::Busy)
    });
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.sent().len(), 1);
}

/// Texts and custom statuses set here are remembered, newest first, five
/// at most; one that failed or was refused is not.
#[test]
fn recent_texts_are_remembered_and_bounded() {
    let Some(s) = setup("own-recent", json!({}), |_| {}) else {
        return;
    };
    for t in ["One", "Two", "Three", "Two", "Four", "Five", "Six"] {
        assert_eq!(s.text(t, StatusClear::Never), Ok(()));
    }
    assert_eq!(
        s.options().recent_texts,
        ["Six", "Five", "Four", "Two", "Three"]
    );
    assert_eq!(s.custom("c-focus", StatusClear::Never), Ok(()));
    s.answer_next(Reply::json(500, json!({"success": false})));
    assert!(s.text("Failed", StatusClear::Never).is_err());
    assert!(s.text(&"x".repeat(121), StatusClear::Never).is_err());
    assert_eq!(s.text("", StatusClear::Never), Ok(()));
    assert_eq!(
        s.options().recent_texts,
        ["Focus", "Six", "Five", "Four", "Two"]
    );
}

/// A sign-out answers the running write and the waiting one `NotSignedIn`.
#[test]
fn a_sign_out_answers_the_writes() {
    let Some(s) = setup("own-signout", json!({}), |_| {}) else {
        return;
    };
    let gate = Gate::new();
    s.answer_next(ok().held(&gate));
    let a = s.account.clone();
    let first = begun(async move { a.set_status(PresenceStatus::Away, StatusClear::Never).await });
    s.mock.wait_request(|r| r.is("POST", SET_STATUS));
    let a = s.account.clone();
    let second = begun(async move { a.set_status_text("x".into(), StatusClear::Never).await });
    std::thread::sleep(QUIET_WINDOW);
    let a = s.account.clone();
    block_on_foreign(async move { a.logout(false).await }).unwrap();
    assert_eq!(join_within(first), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(second), Err(FfiError::NotSignedIn));
    gate.open();
    assert_eq!(
        s.set(PresenceStatus::Away, StatusClear::Never),
        Err(FfiError::NotSignedIn)
    );
    let a = s.account.clone();
    assert_eq!(
        block_on_foreign(async move { a.status_options().await }),
        Err(FfiError::NotSignedIn)
    );
    assert_eq!(s.sent().len(), 1);
}
