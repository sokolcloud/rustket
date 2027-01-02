//! The end of the user's own account: whom the rooms go to, what is refused,
//! what is left afterwards, the controls, and the same in the scene `manage`
//! through the facade.

use rustket_ffi::{DeletionConfirm, DeletionOutcome, Refusal};

use super::inviting::{ALLOTMENT, kind_of};
use super::joining::unfit;
use super::people::{plain, thrown};
use super::profile::digest;
use super::reading::{Raw, list};
use super::sending::{Socket, names};
use super::*;

const DELETE: &str = "users.deleteOwnAccount";
const METHOD: &str = "deleteUserOwnAccount";
/// The digest that is never right.
const WRONG: &str = "8810ad581e59f2bc3928b261707a71308f7e139eb04820366dc4d5c18d980225";

fn end(secret: &str, relinquish: bool) -> Value {
    json!({"password": secret, "confirmRelinquish": relinquish})
}

fn text(v: &Value) -> Vec<String> {
    let mut all: Vec<_> = list(v)
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect();
    all.sort();
    all
}

#[test]
fn a_deletion_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let right = digest("any");
    let text_of = "must have required property 'password'";
    assert_eq!(raw.refused(DELETE, &json!({})), unfit(text_of));
    let more = json!({"password": right, "more": 1});
    let text_of = "must NOT have additional properties";
    assert_eq!(raw.refused(DELETE, &more), unfit(text_of));
    let wrong = thrown("Invalid password", "error-invalid-password", METHOD);
    for secret in [WRONG, "any", ""] {
        assert_eq!(raw.refused(DELETE, &end(secret, true)), wrong);
    }
    // The last owner of two rooms with others in them and of one alone; the
    // rest have another owner.
    let [error, kind, details] = raw.refused(DELETE, &end(&right, false));
    assert_eq!(
        (&error, &kind),
        (&json!("[user-last-owner]"), &json!("user-last-owner"))
    );
    let handed = text(&details["shouldChangeOwner"]);
    for name in ["Crew", "council-seeds", "holiday-plans", "potting-bench"] {
        assert!(handed.contains(&name.to_owned()), "{name}");
    }
    assert!(!handed.contains(&"allotment".to_owned()));
    assert_eq!(text(&details["shouldBeRemoved"]), ["garden-diary"]);
    // Without the word it is asked as well, and nothing changed.
    let bare = raw.refused(DELETE, &json!({"password": right}));
    assert_eq!(bare[1], "user-last-owner");
    assert_eq!(raw.get("me").0, 200);

    p.setting(id, "Accounts_AllowDeleteOwnAccount", "false");
    let not = plain("Not allowed", "error-not-allowed");
    assert_eq!(raw.refused(DELETE, &end(&right, true)), not);
    // Nor in a scene that says nothing of it.
    let other = Raw::new(&p.server("details").1);
    assert_eq!(other.refused(DELETE, &end(&right, true)), not);
    let value = json!({"relinquish": true});
    let writes = p.writes(id);
    assert!(writes.contains(&json!(["deleteOwnAccount", null, value, false])));
    assert!(writes.iter().all(|w| w[3] == false));
}

#[test]
fn a_deleted_account_is_gone() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let other = Raw::new(&raw.url);
    let mut socket = Socket::new(&p, id, &raw);
    socket.also("notify-user", "demo-maya/userData");
    socket.also("notify-logged", "Users:Deleted");
    let answer = raw.done(DELETE, &end(&digest("any"), true));
    assert_eq!(answer, json!({"success": true}));
    let events = socket.heard();
    let all = names(&events);
    assert!(all.contains(&"notify-user subscriptions-changed removed demo-diary-sub"));
    assert!(all.contains(&"notify-user subscriptions-changed removed demo-dm-priya-sub"));
    assert!(all.contains(&"notify-user rooms-changed updated demo-potting"));
    let [.., deleted, own] = &events[..] else {
        panic!("too few events");
    };
    let gone = json!([{"userId": "demo-maya", "messageErasureType": "Delete"}]);
    assert_eq!(
        (&*deleted.0, &deleted.1),
        ("notify-logged Users:Deleted ", &gone)
    );
    assert_eq!(own.1, json!([{"type": "removed", "id": "demo-maya"}]));
    // No login is good any more, and the server closes no socket.
    for who in [&raw, &other] {
        assert_eq!(who.get("me").0, 401);
    }
    let body = r#"{"user":"any","password":"any"}"#;
    let login = http(&raw.url, "POST", "/api/v1/login", &[], body).unwrap();
    assert_eq!(login.0, 401);
    p.wait_sockets(id, &json!({"opened": 1, "live": 1}));
    let mut again = open_ddp(&raw.url);
    assert_eq!(resume(&mut again, &raw.who[1].1)["error"]["error"], 403);
    assert_eq!(p.writes(id).pop().unwrap()[3], true);
}

/// Who has no password says the user name.
#[test]
fn a_user_without_a_password_is_deleted_by_the_name() {
    let p = Program::start();
    let (id, raw) = p.managed();
    // Without a password nobody signs in with one.
    let app = App::listed(&raw.url).0;
    p.ok("POST", &format!("/__mock/own?id={id}&do=no-password"));
    let wrong = thrown("Invalid username", "error-invalid-username", METHOD);
    assert_eq!(raw.refused(DELETE, &end(&digest("any"), true)), wrong);
    let refused = raw.refused(DELETE, &end(&digest("maya"), false));
    assert_eq!(refused[1], "user-last-owner");
    let of = || {
        let a = app.account.clone();
        on_app(async move { a.profile().await }).unwrap().deletion
    };
    wait("the word to say", || {
        of().confirm == DeletionConfirm::Username
    });
    assert!(matches!(
        remove(&app, "maya", true),
        Ok(DeletionOutcome::Deleted)
    ));
}

/// Without rooms of hers the server does not ask.
#[test]
fn an_account_that_owns_nothing_alone_goes_at_once() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let raw = Raw::new(&url);
    let right = digest("any");
    let refusal = raw.refused(DELETE, &end(&right, false))[2].clone();
    let names = ["shouldChangeOwner", "shouldBeRemoved"].map(|key| text(&refusal[key]));
    for room in list(&raw.ok("rooms.get")["update"]) {
        let name = room["fname"].as_str().unwrap_or_default().to_owned();
        if names.iter().any(|all| all.contains(&name)) {
            let rid = room["_id"].as_str().unwrap();
            p.room(id, &format!("do=delete-room&rid={rid}"));
        }
    }
    let app = App::listed(&url).0;
    assert!(matches!(
        remove(&app, "any", false),
        Ok(DeletionOutcome::Deleted)
    ));
}

fn remove(app: &App, secret: &str, relinquish: bool) -> Result<DeletionOutcome, FfiError> {
    let (a, secret) = (app.account.clone(), secret.to_owned());
    on_app(async move { a.delete_own_account(secret, relinquish).await })
}

#[test]
fn the_app_deletes_the_account() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let not = |refusal| Err(FfiError::Refused { refusal });
    assert_eq!(kind_of(remove(&app, "wrong", false)), "TwoFactorInvalid");
    let asked = remove(&app, "any", false).unwrap();
    let DeletionOutcome::LastOwner {
        new_owner, removed, ..
    } = asked
    else {
        panic!("no question about the rooms");
    };
    assert!(new_owner.contains(&"potting-bench".to_owned()));
    assert_eq!(removed, ["garden-diary"]);
    for (how, kind) in [
        ("cut", "Network"),
        ("error", "Server"),
        ("limit", "RateLimited"),
    ] {
        p.answer(id, "delete-account", how);
        assert_eq!(kind_of(remove(&app, "any", true)), kind);
        p.answer(id, "delete-account", "ok");
        assert!(app.row(ALLOTMENT).is_some(), "{how}");
    }
    p.setting(id, "Accounts_AllowDeleteOwnAccount", "false");
    let allowed = || {
        let a = app.account.clone();
        on_app(async move { a.profile().await })
            .unwrap()
            .deletion
            .allowed
    };
    wait("the setting", || !allowed());
    assert_eq!(
        remove(&app, "any", true).map(|_| ()),
        not(Refusal::NotAllowed)
    );
    p.setting(id, "Accounts_AllowDeleteOwnAccount", "true");
    wait("the setting", allowed);
    assert!(matches!(
        remove(&app, "any", true),
        Ok(DeletionOutcome::Deleted)
    ));
    wait("the end", || {
        matches!(
            app.account.state().phase,
            AccountPhase::SignedOut { reason: None }
        )
    });
    assert_eq!(app.login("any"), REFUSED);
}

#[test]
fn a_lost_deletion_is_done() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    p.answer(id, "delete-account", "lost");
    let _ = remove(&app, "any", true);
    assert_eq!(p.writes(id).pop().unwrap()[3], true);
    wait("the end of the session", || {
        matches!(app.account.state().phase, AccountPhase::SignedOut { .. })
    });
    assert_eq!(app.login("any"), REFUSED);
}
