#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use iced::Task;
use rocketchat::models::{LoginServiceConfig, User};
use rustket_core::ServerId;

use super::*;
use crate::app::App;
use crate::app::answers::tests::{app_at, token_made};
use crate::app::session::tests::login_result;
use crate::login_mock::{LoginMock, run};
use crate::message::Message;
use crate::screens::login::{self, Login, LoginMeta};

/// Longer than anything here takes; a wait that ends by it fails the test.
const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(200);

/// A sign-out of the desktop, made for a server that `app` is signed in to.
type Made = fn(&mut App, &ServerId) -> Task<Message>;

/// All that tell a server over REST that a login or a token ends.
const MADE: [(&str, Made); 5] = [
    ("sign out", |app, sid| app.logout(sid, true)),
    ("remove the server", |app, sid| {
        let kind = rustket_core::config::TokenKind::Login;
        app.config.server_mut(sid).unwrap().token_kind = Some(kind);
        app.remove_server(sid)
    }),
    ("a late login", |app, sid| {
        let done = login::Message::LoginDone(Ok(login_result("U9", "T9")));
        app.update(Message::Login(sid.clone(), done))
    }),
    ("a login of an old session", |app, sid| {
        let done = login::Message::LoginDone(Ok(login_result("U9", "T9")));
        let done = Box::new(Message::Login(sid.clone(), done));
        app.update(Message::Answer(sid.clone(), u64::MAX, done))
    }),
    ("a token nobody saw", |app, sid| {
        app.update(token_made(sid, u64::MAX))
    }),
];

fn app(dir: &Path, server: &LoginMock) -> (App, ServerId) {
    let (mut app, sid) = app_at(dir, server.url.as_str());
    app.revocations.limit = LONG;
    (app, sid)
}

/// Lets the held logout of `server` go after a while.
fn release_later(server: &LoginMock) {
    let logouts = server.logouts.clone();
    tokio::spawn(async move {
        tokio::time::sleep(SHORT).await;
        logouts.add_permits(1);
    });
}

/// Quits the ways the program can; both do the same work first.
fn quit(app: &mut App, close: bool) {
    let _ = if close {
        app.update(Message::CloseRequested(iced::window::Id::unique()))
    } else {
        app.quit_now()
    };
}

/// A server that takes its time is told before the program ends.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_waits_for_every_sign_out() {
    for (what, made) in MADE {
        for close in [false, true] {
            let mut server = LoginMock::start().await;
            server.hold_logouts();
            let dir = tempfile::tempdir().unwrap();
            let (mut app, sid) = app(dir.path(), &server);
            let task = run(made(&mut app, &sid));
            release_later(&server);
            quit(&mut app, close);
            assert_eq!(server.ended.load(Ordering::SeqCst), 1, "{what}");
            assert_eq!(server.next().await.0, "logout", "{what}");
            assert_eq!(app.revocations.running(), 0, "{what}");
            task.await.unwrap();
        }
    }
}

/// Counted from the moment the task is made; one that never ran is not
/// waited for.
#[tokio::test]
async fn a_dropped_task_frees_its_place() {
    let server = LoginMock::start().await;
    for (what, made) in MADE {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = app(dir.path(), &server);
        let task = made(&mut app, &sid);
        assert_eq!(app.revocations.running(), 1, "{what}");
        drop(task);
        assert_eq!(app.revocations.running(), 0, "{what}");
        quit(&mut app, false);
    }
    // Nor one that panicked.
    let r = Revocations::default();
    let failed = tokio::spawn(r.track(async { panic!("on purpose") }));
    assert!(failed.await.is_err());
    assert_eq!(r.running(), 0);
}

/// The sign-out of an open session, an Omnichannel agent's too.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_waits_for_a_session_that_signs_out() {
    use crate::workspace::service_sync::tests::{session_of, session_server};
    let server = LoginMock::start().await;
    for role in ["user", "livechat-agent"] {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = app(dir.path(), &server);
        let s = app.servers.get_mut(&sid).unwrap();
        s.workspace.apply_me(User {
            id: "U1".into(),
            roles: Some(vec![role.into()]),
            ..Default::default()
        });
        s.session = Some(session_of(&session_server().await).await);
        let task = app.logout(&sid, true);
        assert_eq!(app.revocations.running(), 1, "{role}");
        let task = run(task);
        quit(&mut app, false);
        assert_eq!(app.revocations.running(), 0, "{role}");
        task.await.unwrap();
    }
}

/// An agent's sign-out over the socket that gets no answer leaves the time to
/// revoke the token over REST within what quitting waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_socket_does_not_use_the_time_of_quitting_up() {
    use crate::workspace::service_sync::tests::{session_of, session_server_with};
    let server = LoginMock::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = app(dir.path(), &server);
    app.revocations.limit = QUIT_REVOKE;
    let s = app.servers.get_mut(&sid).unwrap();
    s.workspace.apply_me(User {
        id: "U1".into(),
        roles: Some(vec!["livechat-agent".into()]),
        ..Default::default()
    });
    let logouts = std::sync::Arc::default();
    let url = session_server_with(Some(std::sync::Arc::clone(&logouts))).await;
    s.session = Some(session_of(&url).await);
    let task = run(app.logout(&sid, true));
    quit(&mut app, false);
    assert_eq!(logouts.load(Ordering::SeqCst), 1);
    task.await.unwrap();
}

/// A browser login that was given up while its poll was asking: the login it
/// brings is being signed out when the program ends.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_waits_for_the_sign_out_of_a_stopped_poll() {
    let mut server = LoginMock::start().await;
    server.hold_logouts();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = app(dir.path(), &server);
    let meta = LoginMeta {
        show_form: true,
        services: vec![LoginServiceConfig {
            service: Some("saml".into()),
            ..Default::default()
        }],
        ..Default::default()
    };
    let tls = rocketchat::TlsConfig::new().build().unwrap();
    let l = Login::new(sid.clone(), server.url.clone(), tls, Some(meta), None);
    let s = app.servers.get_mut(&sid).unwrap();
    s.credentials = None;
    s.login = Some(l.unwrap().0);
    app.open_urls = false;
    let login = |m| Message::Login(sid.clone(), m);
    let _ = app.update(login(login::Message::HttpGoOn));
    let poll = run(app.update(login(login::Message::Service(0))));
    assert_eq!(server.next().await.0, "login");
    assert_eq!(app.revocations.running(), 0, "a poll alone is none");
    let _ = app.update(login(login::Message::CancelPending));
    server.answers.add_permits(1);
    assert_eq!(server.next().await.0, "logout");
    release_later(&server);
    quit(&mut app, false);
    assert_eq!(server.ended.load(Ordering::SeqCst), 1);
    poll.await.unwrap();
}

/// A server that never answers holds the end no longer than the limit, also
/// where nothing else can run meanwhile.
#[tokio::test]
async fn quitting_waits_no_longer_than_the_limit() {
    let server = LoginMock::start().await;
    server.hold_logouts();
    let dir = tempfile::tempdir().unwrap();
    let (mut app, sid) = app(dir.path(), &server);
    // Without one it does not wait at all.
    let start = Instant::now();
    app.revocations.wait();
    assert!(start.elapsed() < LONG / 2);

    app.revocations.limit = SHORT;
    let task = run(app.logout(&sid, true));
    let start = Instant::now();
    quit(&mut app, false);
    assert!((SHORT..LONG / 2).contains(&start.elapsed()));
    assert_eq!(app.revocations.running(), 1);
    assert_eq!(server.ended.load(Ordering::SeqCst), 0);
    task.abort();
    assert_eq!(Revocations::default().limit, QUIT_REVOKE);
}
