#![allow(clippy::unwrap_used)]

use std::path::Path;

use iced::Task;
use rocketchat::Credentials;
use rocketchat::models::Message as RcMessage;
use rustket_core::ServerId;
use rustket_core::config::TokenKind;
use rustket_core::secrets::SecretBackend;

use crate::app::StarJob;
use crate::app::session::tests::{login_result, signed_in, started, started_from};
use crate::app::{App, Modal, Screen};
use crate::error::Failure;
use crate::login_mock::{LoginMock, run};
use crate::message::{Message, Tie};
use crate::screens::account::two_factor::{Done, Op};
use crate::screens::account::{self, Account};
use crate::screens::admin::{self, Admin, users};
use crate::screens::directory::{self, Directory};
use crate::screens::{login, settings};
use crate::workspace::{sidebar, status_menu};

fn failed() -> Failure {
    Failure::from(rocketchat::Error::Protocol("x".into()))
}

fn signed_in_app(dir: &Path) -> (App, ServerId) {
    let (mut app, sid, _) = started(dir, Some("U1"), false, SecretBackend::Keyring);
    app.toasts.clear();
    assert_eq!(signed_in(&app, &sid).as_deref(), Some("U1"));
    (app, sid)
}

/// The page a kind of answer is for, opened by whoever is signed in.
fn open_page(app: &mut App, sid: &ServerId, name: &str) {
    match name {
        "account" => app.screen = Screen::Account(sid.clone(), Box::new(Account::new())),
        "directory" => app.screen = Screen::Directory(sid.clone(), Box::new(Directory::new())),
        "admin" => {
            let mut a = Box::new(Admin::new());
            a.page = admin::Page::Users(Box::default());
            app.screen = Screen::Admin(sid.clone(), a);
        }
        _ => app.screen = Screen::Server,
    }
    app.toasts.clear();
}

type Seen = fn(&App, &ServerId) -> bool;

/// Every kind of answer that carries no session of its own, and what shows
/// that it was taken.
fn kinds(sid: &ServerId) -> Vec<(&'static str, Message, Seen)> {
    let s = || sid.clone();
    let toast: Seen = |app, _| !app.toasts.is_empty();
    let group = crate::screens::settings::MentionGroupCheck {
        seq: 1,
        id: None,
        name: "team".into(),
        check_name: false,
        lookup: vec![],
        save: Some(vec!["bob".into()]),
    };
    let message = RcMessage {
        id: "m".into(),
        rid: "r".into(),
        ..Default::default()
    };
    vec![
        (
            "account",
            Message::Account(s(), {
                let policy = rustket_core::profile::PasswordPolicy {
                    enabled: true,
                    ..Default::default()
                };
                account::Message::PolicyLoaded(Ok(policy))
            }),
            |app, _| matches!(&app.screen, Screen::Account(_, a) if a.policy.enabled),
        ),
        (
            "directory",
            Message::Directory(s(), directory::Message::Opened(Box::new(Err(failed())))),
            toast,
        ),
        (
            "admin",
            Message::Admin(
                s(),
                admin::Message::Users(users::Msg::AdminToggled(Err(failed()))),
            ),
            toast,
        ),
        (
            "status menu",
            Message::StatusMenu(
                s(),
                status_menu::Message::StatusSet(None, None, Err(failed())),
            ),
            toast,
        ),
        (
            "room link",
            Message::RoomLinkResolved(s(), None, None, Box::new(Err(failed()))),
            toast,
        ),
        (
            "marked unread",
            Message::MarkedUnread(s(), "r1".into(), None, Ok(())),
            toast,
        ),
        (
            "sidebar thread",
            Message::SidebarThreadDone(
                s(),
                "r1".into(),
                sidebar::ThreadCall::MarkRead,
                Err(failed()),
            ),
            toast,
        ),
        (
            "sidebar favorite",
            Message::SidebarFavoriteDone(s(), true, Err(failed())),
            toast,
        ),
        (
            "mention group",
            Message::MentionGroupChecked(s(), Box::new(group), Default::default()),
            |app, sid| !app.servers[sid].workspace.mention_groups().all().is_empty(),
        ),
        (
            "call",
            Message::Calls(crate::videoconf::Message::Capabilities(
                s(),
                "r".into(),
                Ok(Default::default()),
            )),
            |app, _| app.calls.dialog.is_some(),
        ),
        (
            "message star",
            Message::MessageStarred {
                sid: s(),
                epoch: 0,
                m: Box::new(message),
                on: true,
                job: None,
                result: Err(failed()),
            },
            toast,
        ),
        (
            "thread star",
            Message::ThreadStarred {
                sid: s(),
                epoch: 0,
                rid: "r".into(),
                tmid: "m".into(),
                queued: false,
                on: true,
                result: Err(failed()),
            },
            toast,
        ),
    ]
}

/// `m` as it was asked for in session `at`.
fn asked_in(sid: &ServerId, at: u64, m: Message) -> Message {
    match m {
        Message::MessageStarred {
            sid,
            m,
            on,
            job,
            result,
            ..
        } => Message::MessageStarred {
            sid,
            epoch: at,
            m,
            on,
            job,
            result,
        },
        Message::ThreadStarred {
            sid,
            rid,
            tmid,
            queued,
            on,
            result,
            ..
        } => Message::ThreadStarred {
            sid,
            epoch: at,
            rid,
            tmid,
            queued,
            on,
            result,
        },
        m => Message::Answer(sid.clone(), at, Box::new(m)),
    }
}

/// An answer asked for by the user before is taken in their session, and
/// changes nothing for the user signed in after them.
#[tokio::test]
async fn an_answer_from_before_the_sign_out_changes_nothing() {
    let count = kinds(&ServerId("s".into())).len();
    for i in 0..count {
        for ended in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, sid) = signed_in_app(dir.path());
            let at = app.servers[&sid].generation;
            let (name, m, taken) = kinds(&sid).swap_remove(i);
            if ended {
                let _ = app.logout(&sid, false);
                let _ = app.logged_in(&sid, login_result("U2", "T2"), TokenKind::Login);
            }
            open_page(&mut app, &sid, name);
            let _ = app.update(asked_in(&sid, at, m));
            assert_eq!(taken(&app, &sid), !ended, "{name}, ended: {ended}");
        }
    }
}

/// The kinds that must be marked are dropped when they are not.
#[tokio::test]
async fn an_unmarked_answer_is_dropped() {
    let count = kinds(&ServerId("s".into())).len();
    let mut dropped = 0;
    for i in 0..count {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = signed_in_app(dir.path());
        let (name, m, taken) = kinds(&sid).swap_remove(i);
        if m.tie() != Tie::Answer {
            continue;
        }
        dropped += 1;
        open_page(&mut app, &sid, name);
        let _ = app.update(m);
        assert!(!taken(&app, &sid), "{name}");
    }
    assert_eq!(dropped, 6);
}

/// Retry starts another session of the same sign-in: what was asked before
/// it still counts.
#[tokio::test]
async fn a_retry_keeps_the_answers_of_its_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = signed_in_app(dir.path());
    let at = app.servers[&sid].generation;
    let _ = app.update(Message::RetryConnection(sid.clone()));
    let s = &app.servers[&sid];
    assert_ne!(s.generation, at);
    assert!(s.is_current(at) && !s.is_current(s.generation + 1));
    let _ = app.update(asked_in(
        &sid,
        at,
        Message::MarkedUnread(sid.clone(), "r1".into(), None, Ok(())),
    ));
    assert_eq!(app.toasts.len(), 1);
    let _ = app.logout(&sid, false);
    assert!(!app.servers[&sid].is_current(at));
}

/// A change of a star that still waits goes with its user: neither made nor
/// taken back in the view of the next one.
#[tokio::test]
async fn a_waiting_star_goes_with_its_account() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = signed_in_app(dir.path());
    let starred = |app: &App| {
        let ws = &app.servers[&sid].workspace;
        ws.later_index().starred().any(|m| m.id == "m")
    };
    // The account is known and its Later view is kept.
    let known = |app: &mut App, uid: &str| {
        let _ = app.update(Message::Noop);
        let ws = &mut app.servers.get_mut(&sid).unwrap().workspace;
        ws.apply_me(login_result(uid, "T").me.unwrap());
        assert!(ws.later_tracking());
    };
    known(&mut app, "U1");
    let m = RcMessage {
        id: "m".into(),
        rid: "r".into(),
        ..Default::default()
    };
    let ws = &mut app.servers.get_mut(&sid).unwrap().workspace;
    ws.set_message_starred(&m, true);
    assert!(starred(&app));
    let _ = app.queue_unstar(&sid, vec![("r".to_owned(), "m".to_owned())]);
    assert!(!starred(&app) && app.star_kept.has_job(StarJob::ClearDone));
    let _ = app.logout(&sid, false);
    let _ = app.logged_in(&sid, login_result("U2", "T2"), TokenKind::Login);
    known(&mut app, "U2");
    let _ = app.update(Message::StarKeptNext);
    assert!(!app.star_kept.has_job(StarJob::ClearDone));
    assert!(!starred(&app));
}

/// A change asked again after a new sign-in is made in it, though the one of
/// the sign-in before still waits.
#[tokio::test]
async fn a_star_asked_again_is_queued_again() {
    for uid in ["U1", "U2"] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = signed_in_app(dir.path());
        let item = || vec![("r".to_owned(), "m".to_owned())];
        let _ = app.queue_unstar(&sid, item());
        let _ = app.logout(&sid, false);
        let _ = app.logged_in(&sid, login_result(uid, "T2"), TokenKind::Login);
        let _ = app.queue_unstar(&sid, item());
        assert_eq!(app.star_kept.waiting(), [app.epoch_of(&sid)], "{uid}");
        // One that waits is not queued twice.
        let _ = app.queue_unstar(&sid, item());
        assert_eq!(app.star_kept.waiting().len(), 1, "{uid}");
    }
}

/// A status call under way at the sign-out leaves the next user's menu free.
#[tokio::test]
async fn a_new_sign_in_finds_the_status_menu_free() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = signed_in_app(dir.path());
    let set = status_menu::Message::SetStatus(rocketchat::models::UserStatus::Busy);
    let _ = app.update(Message::StatusMenu(sid.clone(), set));
    assert!(app.servers[&sid].status_menu.busy);
    let _ = app.logout(&sid, false);
    let _ = app.logged_in(&sid, login_result("U2", "T2"), TokenKind::Login);
    assert!(!app.servers[&sid].status_menu.busy);
}

/// The group editor, which outlives the session, stops waiting for a check
/// whose sign-in has ended.
#[tokio::test]
async fn the_group_editor_does_not_wait_for_an_ended_sign_in() {
    use crate::screens::settings::{MentionGroupCheck, MentionIssue, MentionsMessage};
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = signed_in_app(dir.path());
    let at = app.epoch_of(&sid);
    app.screen = Screen::Settings(Box::default());
    let new = MentionsMessage::New(sid.clone());
    let _ = app.update(Message::Settings(settings::Message::Mentions(new)));
    let draft = |app: &mut App| match &mut app.screen {
        Screen::Settings(s) => s.mention_draft.take().unwrap(),
        _ => panic!("the settings"),
    };
    let mut waits = draft(&mut app);
    waits.checking = true;
    if let Screen::Settings(s) = &mut app.screen {
        s.mention_draft = Some(waits);
    }
    let _ = app.logout(&sid, false);
    let check = MentionGroupCheck {
        seq: 0,
        id: None,
        name: "team".into(),
        check_name: false,
        lookup: vec![],
        save: Some(vec!["bob".into()]),
    };
    let m = Message::MentionGroupChecked(sid.clone(), Box::new(check), Default::default());
    let _ = app.update(asked_in(&sid, at, m));
    let told = draft(&mut app);
    assert!(!told.checking);
    assert_eq!(told.issue, Some(MentionIssue::Offline));
}

// --- the places that ask -----------------------------------------------------

#[path = "../../../rustket-ffi/tests/support/mock_rc.rs"]
pub(in crate::app) mod mock_rc;

type Ask = fn(&mut App, &ServerId) -> Task<Message>;

/// Every place that marks what it asks for ([`App::answers`]), and what its
/// answer starts with.
///
/// Not here: the login screen of a server just added. Its options came with
/// the check of the address, so it asks nothing.
fn places() -> Vec<(&'static str, &'static str, Ask)> {
    use crate::app::Modal;
    use crate::dialogs::{create_room, quick_switcher};
    use crate::videoconf::{self, CallAction};
    use rocketchat::rest::LoginRequest;
    fn check(seq: u64) -> crate::screens::settings::MentionGroupCheck {
        crate::screens::settings::MentionGroupCheck {
            seq,
            id: None,
            name: "team".into(),
            check_name: true,
            lookup: vec![],
            save: None,
        }
    }
    fn login(app: &mut App, sid: &ServerId) {
        let _ = app.logout(sid, false);
        assert!(app.servers[sid].login.is_some());
    }
    fn saml() -> LoginRequest {
        let credential_token = "c".into();
        LoginRequest::Saml { credential_token }
    }
    fn sidebar(app: &mut App, sid: &ServerId, m: sidebar::Message) -> Task<Message> {
        app.update(Message::Sidebar(sid.clone(), m))
    }
    vec![
        ("the account page", "Account(", |app, sid| {
            open_page(app, sid, "account");
            app.update(Message::Account(sid.clone(), account::Message::Init))
        }),
        ("the directory", "Directory(", |app, sid| {
            open_page(app, sid, "directory");
            app.update(Message::Directory(sid.clone(), directory::Message::Init))
        }),
        ("administration opens", "Admin(", |app, sid| {
            app.open_admin(sid.clone())
        }),
        ("administration", "Admin(", |app, sid| {
            open_page(app, sid, "admin");
            let open = admin::Message::Users(users::Msg::Open("a".into()));
            app.update(Message::Admin(sid.clone(), open))
        }),
        ("a new room", "Dialog(", |app, sid| {
            let dialog = Box::new(create_room::CreateRoom::default());
            app.modals.push(Modal::CreateRoom(sid.clone(), dialog));
            let name = create_room::Message::Name("news".into());
            app.update(Message::CreateRoom(sid.clone(), name))
        }),
        ("the quick switcher", "Dialog(", |app, sid| {
            let dialog = Box::new(quick_switcher::QuickSwitcher::default());
            app.modals.push(Modal::QuickSwitcher(sid.clone(), dialog));
            let query = quick_switcher::Message::Query("bob".into());
            app.update(Message::QuickSwitcher(sid.clone(), query))
        }),
        ("the status menu", "StatusMenu(", |app, sid| {
            let set = status_menu::Message::SetStatus(rocketchat::models::UserStatus::Busy);
            app.update(Message::StatusMenu(sid.clone(), set))
        }),
        ("the login screen opens", "Login(", |app, sid| {
            login(app, sid);
            app.show_login(sid, None)
        }),
        ("the login screen", "Login(", |app, sid| {
            login(app, sid);
            let failed = login::Message::MetaLoaded(Err(failed()));
            let _ = app.update(Message::Login(sid.clone(), failed));
            app.update(Message::Login(sid.clone(), login::Message::RetryMeta))
        }),
        ("a login from a link", "Login(", |app, sid| {
            login(app, sid);
            app.complete_login(sid, saml())
        }),
        ("an unconfirmed login", "Login(", |app, sid| {
            login(app, sid);
            app.complete_link_login(sid, saml())
        }),
        ("a room's link", "RoomLinkResolved(", |app, sid| {
            let url = app.servers[sid].url.join("channel/nowhere?msg=m1");
            app.open_room_url(sid, url.to_string())
        }),
        ("a thread's row", "SidebarThreadDone(", |app, sid| {
            let act = sidebar::ThreadAct::Unfollow;
            let (rid, tmid) = ("r1".into(), "t".into());
            sidebar(app, sid, sidebar::Message::ThreadAct { rid, tmid, act })
        }),
        ("a room's row", "SidebarFavoriteDone(", |app, sid| {
            let act = sidebar::RoomAct::Favorite(true);
            let rid = "r1".into();
            sidebar(app, sid, sidebar::Message::RoomAct { rid, act })
        }),
        ("mark unread", "MarkedUnread(", |app, sid| {
            let mark = crate::room::Effect::MarkUnread("m".into());
            app.handle_effects(sid, "r1", vec![mark])
        }),
        ("a mention group", "MentionGroupChecked(", |app, sid| {
            app.check_mention_group(sid.clone(), check(1))
        }),
        ("a group's members", "Settings(", |app, sid| {
            app.suggest_mention_members(sid, 1, "bo".into())
        }),
        ("a notification", "NotificationRecheck(", |app, sid| {
            let n = serde_json::from_value(serde_json::json!({
                "title": "bob", "text": "hi",
                "payload": {
                    "_id": "m1", "rid": "r1", "tmid": "t", "type": "c",
                    "sender": {"_id": "bobid", "username": "bob"},
                    "message": {"msg": "hi"}
                }
            }));
            app.show_notification(sid, n.unwrap(), true)
        }),
        ("a call", "Calls(", |app, sid| {
            let join = CallAction::Join("c".into());
            app.update(Message::Calls(videoconf::Message::Action(
                sid.clone(),
                join,
            )))
        }),
    ]
}

/// A session on `mock` while what comes with it is kept; its events are
/// dropped.
pub(in crate::app) async fn live_session(
    mock: &mock_rc::MockRc,
) -> (crate::session::SessionHandle, impl Send + use<>) {
    use mock_rc::{TOKEN, UID, WAIT};
    use rustket_core::session::runner::{self, RunnerEvent};
    let spec = crate::session::SessionSpec {
        server_id: ServerId("s".into()),
        url: rocketchat::ServerUrl::parse(&mock.url()).unwrap(),
        credentials: Credentials::new(UID, TOKEN),
        pins: Vec::new(),
        generation: 0,
        config: Default::default(),
    };
    let (runner, mut events) = runner::spawn(&tokio::runtime::Handle::current(), spec);
    let ready = async {
        loop {
            match events.recv().await.unwrap() {
                RunnerEvent::Ready(handle) => break handle,
                RunnerEvent::StartFailed(e) => panic!("{e}"),
                _ => {}
            }
        }
    };
    let session = tokio::time::timeout(WAIT, ready).await.unwrap();
    tokio::spawn(async move { while events.recv().await.is_some() {} });
    (session, runner)
}

/// What a place asked for comes with the session it was asked in: a mark that
/// is missing lets the answer in for whoever is signed in by then, or loses
/// it for everybody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_place_marks_what_it_asks_for() {
    use mock_rc::{MockRc, TOKEN, UID, WAIT};
    use rocketchat::models::{Room, RoomType, Subscription};
    use rustket_core::Change;
    let mock = MockRc::start();
    let (session, _runner) = live_session(&mock).await;

    let mut wrong = Vec::new();
    for (what, brings, ask) in places() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = app_of(dir.path(), &mock.url(), UID, TOKEN);
        let s = app.servers.get_mut(&sid).unwrap();
        s.session = Some(session.clone());
        s.workspace.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "r1".into(),
                t: RoomType::Channel,
                open: true,
                ..Default::default()
            },
        );
        let room = Room {
            id: "r1".into(),
            t: RoomType::Channel,
            ..Default::default()
        };
        s.workspace.apply_room(Change::Updated, room);
        let _ = app.update(Message::WindowFocused(true));
        let _ = app.open_room(&sid, "r1");
        let task = ask(&mut app, &sid);
        let now = app.epoch_of(&sid);
        let brought = tokio::time::timeout(WAIT, run(task)).await;
        let brought = brought
            .unwrap_or_else(|_| panic!("{what}: no end"))
            .unwrap();
        let mut marked = false;
        for m in brought {
            match m {
                Message::Answer(of, at, m) if of == sid && at == now => {
                    marked |= format!("{m:?}").starts_with(brings);
                }
                Message::Answer(..) => wrong.push(format!("{what}: another session's")),
                m if matches!(m.tie(), Tie::Answer | Tie::Part) => {
                    wrong.push(format!("{what}: bare {m:?}"));
                }
                _ => {}
            }
        }
        if !marked {
            wrong.push(format!("{what}: no answer"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

// --- tokens ------------------------------------------------------------------

pub(in crate::app) fn app_at(dir: &Path, url: &str) -> (App, ServerId) {
    app_of(dir, url, "U1", "T1")
}

pub(in crate::app) fn app_of(dir: &Path, url: &str, uid: &str, token: &str) -> (App, ServerId) {
    let mut cfg = rustket_core::AppConfig::default();
    crate::legal::accept_terms(&mut cfg);
    let mut entry = rustket_core::config::ServerEntry::new(url, "Corp");
    entry.user_id = Some(uid.into());
    let sid = cfg.add_server(entry);
    cfg.save(dir).unwrap();
    let mut app = started_from(dir, Some(token));
    app.toasts.clear();
    assert_eq!(signed_in(&app, &sid).as_deref(), Some(uid));
    (app, sid)
}

pub(in crate::app) fn token_made(sid: &ServerId, at: u64) -> Message {
    let op = Op::GenerateToken {
        name: "ci".into(),
        bypass: false,
    };
    let done = Done::Token {
        name: "ci".into(),
        made: Credentials::new("U1", "PAT"),
    };
    let m = account::Message::Guarded(op, Ok(done));
    Message::Answer(sid.clone(), at, Box::new(Message::Account(sid.clone(), m)))
}

/// Handles `m` and what comes of it.
async fn settle(app: &mut App, m: Message) {
    for m in run(app.update(m)).await.unwrap() {
        let _ = app.update(m);
    }
}

/// A personal access token whose answer finds no page to show it is revoked
/// with itself, once; one that finds its page stays.
#[tokio::test]
async fn a_token_nobody_sees_is_revoked() {
    type End = fn(&mut App, &ServerId);
    let ends: [(&str, End); 4] = [
        ("the page was left", |app, _| app.screen = Screen::Server),
        ("signed out", |app, sid| {
            let _ = app.logout(sid, false);
        }),
        ("another user, on their page", |app, sid| {
            let _ = app.logout(sid, false);
            let _ = app.logged_in(sid, login_result("U2", "T2"), TokenKind::Login);
            open_page(app, sid, "account");
        }),
        ("the server was removed", |app, sid| {
            let _ = app.remove_server(sid);
        }),
    ];
    let mut mock = LoginMock::start().await;
    for (what, end) in ends {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = app_at(dir.path(), mock.url.as_str());
        open_page(&mut app, &sid, "account");
        let at = app.servers[&sid].generation;
        end(&mut app, &sid);
        settle(&mut app, token_made(&sid, at)).await;
        let want = ("logout".into(), "U1".into(), "PAT".into());
        assert_eq!(mock.next().await, want, "{what}");
        assert!(app.toasts.is_empty(), "{what}");
    }
    mock.nothing_more().await;

    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = app_at(dir.path(), mock.url.as_str());
    open_page(&mut app, &sid, "account");
    let at = app.servers[&sid].generation;
    let _ = app.update(token_made(&sid, at));
    let Screen::Account(_, page) = &app.screen else {
        panic!("the page");
    };
    let shown = page.tokens.shown.as_ref().map(|(_, t)| t.as_str());
    assert_eq!(shown, Some("PAT"));
    mock.nothing_more().await;
}

/// The user is told about a token that could not be revoked, by its name
/// and never by its value.
#[tokio::test]
async fn a_token_that_stays_is_told() {
    let dir = tempfile::tempdir().unwrap();
    // Nobody listens there.
    let (mut app, sid) = app_at(dir.path(), "http://127.0.0.1:9");
    let at = app.servers[&sid].generation;
    let _ = app.logout(&sid, false);
    app.toasts.clear();
    let m = token_made(&sid, at);
    assert!(!format!("{m:?}").contains("PAT"));
    settle(&mut app, m).await;
    let [toast] = app.toasts.as_slice() else {
        panic!("{}", app.toasts.len());
    };
    let said = format!("{} {}", toast.title, toast.body);
    assert!(said.contains("ci") && !said.contains("PAT"), "{said}");
}

/// A gateway's 401 page is no word of the server: the token stays, and the
/// user is told.
#[tokio::test]
async fn a_token_a_gateway_kept_from_the_server_is_told() {
    let mock = mock_rc::MockRc::start();
    // Before the server looks at any token.
    mock.intercept(|r| {
        if r.path == "/api/v1/logout" {
            let page = "<html>sign in</html>";
            mock_rc::Take::Instead(mock_rc::Reply::raw(401, "text/html", page))
        } else {
            mock_rc::Take::Route
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = app_at(dir.path(), &mock.url());
    let at = app.epoch_of(&sid);
    let _ = app.logout(&sid, false);
    app.toasts.clear();
    settle(&mut app, token_made(&sid, at)).await;
    assert_eq!(mock.requests_to("POST", "/api/v1/logout").len(), 1);
    assert_eq!(app.toasts.len(), 1);
}

/// A token the server does not know any more is ended: no word about it.
#[tokio::test]
async fn a_token_that_is_gone_is_not_told() {
    let mock = mock_rc::MockRc::start();
    mock.route(
        "POST",
        "/api/v1/logout",
        mock_rc::Reply::fixture(401, "error_not_logged_in.json"),
    );
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = app_at(dir.path(), &mock.url());
    let at = app.epoch_of(&sid);
    let _ = app.logout(&sid, false);
    app.toasts.clear();
    settle(&mut app, token_made(&sid, at)).await;
    assert_eq!(mock.requests_to("POST", "/api/v1/logout").len(), 1);
    assert!(app.toasts.is_empty());
}

/// A suspended server is asked nothing, a revocation neither: the user is
/// told that the token stays.
#[tokio::test]
async fn a_suspended_server_gets_no_revocation() {
    use rustket_core::policy::{RawValue, Snapshot, SourceId, Trust, resolve};
    let mut mock = LoginMock::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = app_at(dir.path(), mock.url.as_str());
    let at = app.epoch_of(&sid);
    let version = RawValue::String("999.0.0".into());
    let snap =
        Snapshot::new(SourceId::Test("admin".into()), Trust::Full).with("MinimumVersion", version);
    let policy = resolve(&[snap], &crate::policy::context());
    let _ = app.set_policy(std::sync::Arc::new(policy));
    assert!(app.is_suspended(&sid));
    app.toasts.clear();
    settle(&mut app, token_made(&sid, at)).await;
    mock.nothing_more().await;
    assert_eq!(app.toasts.len(), 1);
}

/// A login that ends for a login screen that is gone is signed out, also
/// when its server was removed.
#[tokio::test]
async fn a_login_of_an_earlier_screen_is_signed_out() {
    let mut mock = LoginMock::start().await;
    for removed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = app_at(dir.path(), mock.url.as_str());
        let _ = app.logout(&sid, false);
        let at = app.servers[&sid].generation;
        let done = login::Message::LoginDone(Ok(login_result("U9", "T9")));
        let done = Message::Login(sid.clone(), done);
        if removed {
            let _ = app.remove_server(&sid);
        } else {
            let _ = app.show_login(&sid, None);
        }
        let done = Message::Answer(sid.clone(), at, Box::new(done));
        settle(&mut app, done).await;
        let want = ("logout".into(), "U9".into(), "T9".into());
        assert_eq!(mock.next().await, want, "removed: {removed}");
        assert!(removed || signed_in(&app, &sid).is_none());
    }
    mock.nothing_more().await;
}

// --- pictures ----------------------------------------------------------------

/// Another user starts without the pictures of the one before, in memory and
/// on the disk, and what was under way for that one brings none back.
#[tokio::test]
async fn another_user_finds_no_pictures() {
    use crate::images::{FetchResult, Fetched, Loaded, disk_paths};
    for (uid, stays) in [("U1", true), ("U2", false)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = signed_in_app(dir.path());
        let url = app.servers[&sid].url.join("avatar/bob");
        let at = app.images.generation(&sid);
        let shown = Fetched::Image(Loaded {
            handle: iced::widget::image::Handle::from_rgba(1, 1, vec![0; 4]),
            width: 1,
            height: 1,
        });
        let first = Ok(shown.clone());
        assert!(app.images.finish(&sid, at, url.clone(), first));
        assert!(app.images.contains(&url));
        let files = app.images.server_dir(&sid).unwrap();
        std::fs::create_dir_all(&files).unwrap();
        let picture = disk_paths(&files, &url)[1].clone();
        std::fs::write(&picture, b"png").unwrap();
        let task = app.logged_in(&sid, login_result(uid, "T2"), TokenKind::Login);
        run(task).await.unwrap();
        assert_eq!(picture.exists(), stays, "{uid}: on the disk");
        assert_eq!(app.images.contains(&url), stays, "{uid}: in memory");
        // A fetch and a write that began before.
        let fetched = FetchResult {
            fetched: Ok(shown),
            write: Some((picture.clone(), b"png".to_vec())),
        };
        settle(
            &mut app,
            Message::ImageLoaded(sid.clone(), at, url.clone(), fetched),
        )
        .await;
        assert_eq!(picture.exists(), stays, "{uid}: a late fetch");
        assert_eq!(app.images.contains(&url), stays, "{uid}: a late picture");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(&picture, b"png").unwrap();
        settle(&mut app, Message::ImageStored(sid, at, picture.clone())).await;
        assert_eq!(picture.exists(), stays, "{uid}: a late write");
    }
}

/// The first sign-in to a workspace leaves the media opened from the others.
#[tokio::test]
async fn a_first_sign_in_keeps_the_opened_media() {
    for (before, stays) in [(None, true), (Some("U1"), false)] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = signed_in_app(dir.path());
        app.config.server_mut(&sid).unwrap().user_id = before.map(str::to_owned);
        let media = crate::room::timeline::transfer::media_dir(app.images.disk_dir()).unwrap();
        std::fs::create_dir_all(&media).unwrap();
        let opened = media.join("film.mp4");
        std::fs::write(&opened, b"x").unwrap();
        let task = app.logged_in(&sid, login_result("U2", "T2"), TokenKind::Login);
        run(task).await.unwrap();
        assert_eq!(opened.exists(), stays, "{before:?}");
    }
}

// --- the question of a sign-in -----------------------------------------------

/// The confirmation of a sign-in is not answered while something stands over
/// it, and its time begins anew when that goes.
#[tokio::test]
async fn a_covered_question_is_disarmed() {
    type Do = fn(&mut App, &ServerId);
    let covers: [(&str, Do, Do); 3] = [
        (
            "a call's dialog",
            |app, sid| {
                let call_id = "c".into();
                app.calls.dialog = Some((sid.clone(), crate::videoconf::Dialog::Info { call_id }));
            },
            |app, _| app.calls.dialog = None,
        ),
        (
            "a call's card",
            |app, sid| {
                let call = serde_json::from_value(serde_json::json!({
                    "_id": "c1", "type": "direct", "rid": "dm", "status": 0,
                    "createdBy": {"_id": "B", "username": "bob"}, "providerName": "jitsi",
                }));
                app.calls.inject_incoming(sid, "U1", &call.unwrap());
            },
            |app, _| app.calls = Default::default(),
        ),
        (
            "a toast",
            |app, _| {
                let _ = app.toast(rustket_ui::widget::BannerKind::Info, "one", "");
            },
            |app, _| app.toasts.clear(),
        ),
    ];
    let state = |app: &App| match app.modals.last() {
        Some(Modal::ConfirmToken { armed, stamp, .. }) => (*armed, *stamp),
        _ => panic!("the question"),
    };
    for (what, comes, goes) in covers {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = signed_in_app(dir.path());
        app.modals.push(Modal::ConfirmToken {
            server_id: sid.clone(),
            credentials: Credentials::new("EVE", "WEB"),
            user: Box::new(login_result("EVE", "WEB").me.unwrap()),
            armed: false,
            stamp: 0,
        });
        let _ = app.update(Message::Noop);
        let (_, first) = state(&app);
        let _ = app.update(Message::ArmConfirm(first));
        assert_eq!(state(&app), (true, first), "{what}: free");
        comes(&mut app, &sid);
        let _ = app.update(Message::Noop);
        assert_eq!(state(&app), (false, 0), "{what}: covered");
        let _ = app.update(Message::ArmConfirm(first));
        assert!(!state(&app).0, "{what}: the count of before");
        goes(&mut app, &sid);
        let _ = app.update(Message::Noop);
        let (armed, second) = state(&app);
        assert!(!armed && second > first, "{what}: counts anew");
        let _ = app.update(Message::ArmConfirm(second));
        assert!(state(&app).0, "{what}: free again");
    }
}

// --- the secret store under a block ------------------------------------------

/// While the policy cannot be read no secret moves to the file, whatever the
/// user's own preference says; once it can, the store follows it.
#[cfg(not(feature = "mas"))]
#[tokio::test]
async fn an_unreadable_policy_writes_no_file() {
    use std::sync::Arc;

    use rustket_core::policy::{
        RawValue, Snapshot, SourceError, SourceErrorKind, SourceId, Trust, resolve,
    };
    use rustket_core::secrets::{MemoryStore, SECRETS_FILE, SecretStore, SwitchableStore};
    let resolved = |s: Snapshot| Arc::new(resolve(&[s], &crate::policy::context()));
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _) = signed_in_app(dir.path());
    let files = dir.path().join("data");
    std::fs::create_dir_all(&files).unwrap();
    let memory = MemoryStore::new();
    memory.set("k", "v").unwrap();
    let store = Arc::new(SwitchableStore::new(
        Box::new(memory),
        SecretBackend::MemoryByPolicy,
        Some(files.clone()),
    ));
    let no_file = Snapshot::new(SourceId::Test("admin".into()), Trust::Full)
        .with("AllowSecretsFile", RawValue::Bool(false));
    let _ = app.set_policy(resolved(no_file));
    app.secrets = Some(store.clone());
    app.secret_switch = Some(store.clone());
    app.secrets_switching = false;

    let unreadable = Snapshot::unreadable(
        SourceId::Test("admin".into()),
        SourceError::new(SourceErrorKind::TooLarge),
    );
    let task = app.set_policy(resolved(unreadable));
    assert!(app.policy.is_blocked() && !app.config.ui.secrets_memory_only);
    for m in run(task).await.unwrap() {
        let _ = app.update(m);
    }
    assert_eq!(store.backend(), SecretBackend::MemoryByPolicy);
    assert!(!files.join(SECRETS_FILE).exists());

    let task = app.set_policy(Arc::default());
    run(task).await.unwrap();
    assert_eq!(store.backend(), SecretBackend::File);
    assert!(files.join(SECRETS_FILE).exists());
}
