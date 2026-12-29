//! "Remove workspace" where nobody is signed in: pressed and answered in the
//! window, as a person does it.

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::Ordering::SeqCst;

use iced::keyboard::key::Named;
use rustket_core::accounts::account_e2e_pending_key;
use rustket_core::policy::{Policy, RawValue, Snapshot, SourceId, Trust, resolve};

use super::*;
use crate::app::keyring::tests::{Home, Run};
use crate::e2e::{self, Modal as Question, SignOut};
use crate::tree_probe;
use crate::workspace::status_menu;

const WORDS: &str = "twelve words";

fn https_only() -> Policy {
    let snap = Snapshot::new(SourceId::Test("t".into()), Trust::Full)
        .with("RequireHttps", RawValue::Bool(true));
    resolve(&[snap], &crate::policy::context())
}

/// The app's window: what has the focus in it stays from frame to frame.
struct Window {
    cache: iced_runtime::user_interface::Cache,
    renderer: iced::Renderer,
}

impl Window {
    fn new() -> Self {
        Self {
            cache: Default::default(),
            renderer: tree_probe::renderer(),
        }
    }

    /// Presses `key` and hands what comes of it to the app, which draws its
    /// next frame.
    fn press(&mut self, run: &mut Run, key: Named) {
        use iced::keyboard::{self, key::Physical};
        let mut messages = Vec::new();
        let key = keyboard::Key::Named(key);
        let event = iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: Physical::Unidentified(keyboard::key::NativeCode::Unidentified),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        });
        self.frame(run, &[event], &mut messages);
        for m in messages {
            let task = run.app.update(m);
            run.tasks.add(task);
        }
        self.frame(run, &[], &mut Vec::new());
    }

    fn frame(&mut self, run: &Run, events: &[iced::Event], messages: &mut Vec<Message>) {
        let mut ui = iced_runtime::user_interface::UserInterface::build(
            run.app.view(),
            iced::Size::new(1280.0, 800.0),
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        let _ = ui.update(
            events,
            iced::mouse::Cursor::Unavailable,
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            messages,
        );
        self.cache = ui.into_cache();
    }
}

fn shows(app: &App, text: &str) -> bool {
    tree_probe::texts(app.view()).iter().any(|t| t == text)
}

/// Clicks on `label` in the window.
fn click(run: &mut Run, label: &str) {
    let messages = tree_probe::click_text(run.app.view(), label);
    let messages = messages.unwrap_or_else(|| panic!("no {label:?} in the window"));
    assert!(!messages.is_empty(), "{label:?} does nothing");
    for m in messages {
        let task = run.app.update(m);
        run.tasks.add(task);
    }
}

/// "Remove workspace" on the page, then "Remove" in the dialog.
fn remove(run: &mut Run) {
    click(run, &t!("status_menu.remove_server"));
    click(run, &t!("app.remove_confirm"));
}

fn asked(sid: &ServerId) -> impl Fn(&App) -> bool + use<> {
    let sid = sid.clone();
    move |a| {
        let s = a.servers.get(&sid).expect("removed without a question");
        s.e2e.sign_out_question() == Some(SignOut::RemoveServer)
    }
}

fn gone(sid: &ServerId) -> impl Fn(&App) -> bool + use<> {
    let sid = sid.clone();
    move |a| !a.servers.contains_key(&sid)
}

/// A workspace with an unsaved end-to-end password, the keyring open.
fn home_with_words() -> (Home, ServerId, String) {
    let mut home = Home::new();
    home.ring.locked.store(false, SeqCst);
    let sid = home.saved(1, "U1", "T1");
    let words = account_e2e_pending_key(&sid, "U1");
    home.ring.put(&words, WORDS);
    (home, sid, words)
}

/// On the page of a suspended workspace "Remove" shows the password that is
/// not saved. "Cancel", Escape and the cross keep everything, "Remove anyway"
/// removes the workspace and the password.
#[tokio::test]
async fn a_suspended_workspace_is_removed_after_the_question() {
    let (home, sid, words) = home_with_words();
    let mut run = home.start(https_only()).await;
    run.settle().await;
    assert!(run.app.is_suspended(&sid) && run.token(&sid).is_none());
    for way in ["Cancel", "Escape"] {
        remove(&mut run);
        run.tasks.until(&mut run.app, asked(&sid)).await;
        assert!(shows(&run.app, WORDS));
        assert!(shows(&run.app, &t!("e2e.remove_warning_body")));
        click(&mut run, &t!("e2e.copy"));
        assert!(run.app.toasts.iter().any(|t| t.title == t!("e2e.copied")));
        match way {
            "Cancel" => click(&mut run, &t!("e2e.cancel")),
            _ => Window::new().press(&mut run, Named::Escape),
        }
        assert!(!shows(&run.app, WORDS), "{way}");
        run.a_while().await;
        assert!(run.app.servers.contains_key(&sid), "{way}");
        assert_eq!(home.ring.has(&words).as_deref(), Some(WORDS));
    }
    remove(&mut run);
    run.tasks.until(&mut run.app, asked(&sid)).await;
    click(&mut run, &t!("e2e.remove_anyway"));
    assert!(run.app.servers.is_empty() && run.app.config.servers.is_empty());
    run.settle().await;
    run.a_while().await;
    assert!(home.ring.map.lock().unwrap().is_empty(), "nothing stays");
}

/// The same with the keys alone: the Enter that asks does not answer too.
#[tokio::test]
async fn the_question_is_answered_with_the_keys() {
    let (home, sid, _) = home_with_words();
    let mut run = home.start(https_only()).await;
    run.settle().await;
    click(&mut run, &t!("status_menu.remove_server"));
    // The cross, "Cancel", "Remove".
    let mut window = Window::new();
    for _ in 0..3 {
        window.press(&mut run, Named::Tab);
    }
    window.press(&mut run, Named::Enter);
    assert!(run.app.modals.is_empty());
    run.tasks.until(&mut run.app, asked(&sid)).await;
    window.press(&mut run, Named::Enter);
    run.a_while().await;
    assert!(asked(&sid)(&run.app), "not answered yet");
    // The cross, "Copy", "Cancel", "Remove anyway".
    for _ in 0..4 {
        window.press(&mut run, Named::Tab);
    }
    window.press(&mut run, Named::Enter);
    assert!(gone(&sid)(&run.app));
}

/// The question that opens in place of the dialog, with no frame between, does
/// not take over its focus.
#[tokio::test]
async fn the_question_does_not_inherit_the_focus() {
    let (home, sid, _) = home_with_words();
    let mut run = home.start(https_only()).await;
    run.settle().await;
    let question = Question::SignOutWarning {
        passphrase: rocketchat::e2e::Zeroizing::new(WORDS.into()),
        action: SignOut::RemoveServer,
    };
    click(&mut run, &t!("status_menu.remove_server"));
    let mut window = Window::new();
    for _ in 0..3 {
        window.press(&mut run, Named::Tab);
    }
    run.app.modals.clear();
    run.app.servers.get_mut(&sid).unwrap().e2e.modal = Some(question);
    window.press(&mut run, Named::Enter);
    assert!(asked(&sid)(&run.app));
}

/// Without such a password a suspended workspace goes at once, whatever is
/// pressed how often.
#[tokio::test]
async fn a_suspended_workspace_without_a_password_goes_at_once() {
    let mut home = Home::new();
    home.ring.locked.store(false, SeqCst);
    let sid = home.saved(1, "U1", "T1");
    let other = home.saved(2, "U2", "T2");
    let mut run = home.start(https_only()).await;
    run.settle().await;
    let asked = home.ring.asked.load(SeqCst);
    remove(&mut run);
    remove(&mut run);
    run.tasks.until(&mut run.app, gone(&sid)).await;
    run.settle().await;
    run.a_while().await;
    assert_eq!(run.app.servers.keys().collect::<Vec<_>>(), [&other]);
    assert!(home.ring.asked.load(SeqCst) > asked);
    let left = home.ring.map.lock().unwrap().len();
    assert_eq!(left, 1, "only the other one's token");
}

/// The keyring is locked: the person is asked, and what lies there goes once it
/// opens.
#[tokio::test]
async fn a_suspended_workspace_with_a_locked_keyring_is_asked_about() {
    let (home, sid, words) = home_with_words();
    home.ring.locked.store(true, SeqCst);
    let mut run = home.start(https_only()).await;
    run.settle().await;
    remove(&mut run);
    run.tasks.until(&mut run.app, asked(&sid)).await;
    assert!(shows(&run.app, &t!("e2e.sign_out_unread_title")));
    assert!(shows(&run.app, &t!("e2e.remove_unread_body")));
    click(&mut run, &t!("e2e.remove_anyway"));
    assert!(gone(&sid)(&run.app));
    run.settle().await;
    assert_eq!(home.ring.has(&words).as_deref(), Some(WORDS));
    home.unlock(&run);
    run.focus();
    run.settle().await;
    run.a_while().await;
    assert_eq!(home.ring.has(&words), None);
}

/// The dialog stands while the session ends: "Remove" on the page to sign in,
/// and on the one that waits for the keyring.
#[tokio::test]
async fn a_workspace_whose_session_ended_under_the_dialog_is_removed() {
    // Signed out by the server.
    let (home, sid, _) = home_with_words();
    let mut run = home.plain_start().await;
    run.settle().await;
    assert_eq!(run.token(&sid), Some("T1"));
    run.app.modals.push(Modal::ConfirmRemove(sid.clone()));
    let task = run.app.logged_out(&sid, None);
    run.tasks.add(task);
    run.settle().await;
    assert!(run.at_login(&sid));
    click(&mut run, &t!("app.remove_confirm"));
    run.tasks.until(&mut run.app, asked(&sid)).await;
    assert!(shows(&run.app, WORDS));
    click(&mut run, &t!("e2e.remove_anyway"));
    assert!(gone(&sid)(&run.app));

    // Suspended, and allowed again while the keyring is locked.
    let (home, sid, _) = home_with_words();
    home.ring.locked.store(true, SeqCst);
    let mut run = home.start(https_only()).await;
    run.settle().await;
    click(&mut run, &t!("status_menu.remove_server"));
    let task = run.app.set_policy(Arc::default());
    run.tasks.add(task);
    run.settle().await;
    assert!(run.waits(&sid));
    click(&mut run, &t!("app.remove_confirm"));
    run.tasks.until(&mut run.app, asked(&sid)).await;
    assert!(shows(&run.app, &t!("e2e.remove_unread_body")));
    click(&mut run, &t!("e2e.remove_anyway"));
    assert!(gone(&sid)(&run.app));
}

/// The status menu of a workspace that has neither a session nor a page to sign
/// in (one could not be made): "Remove workspace" and "Log out" both answer.
#[tokio::test]
async fn the_menu_without_a_session_answers() {
    for action in [SignOut::RemoveServer, SignOut::Logout { everywhere: false }] {
        let (home, sid, words) = home_with_words();
        let mut run = home.plain_start().await;
        run.settle().await;
        let task = run.app.logged_out(&sid, None);
        run.tasks.add(task);
        run.settle().await;
        run.app.servers.get_mut(&sid).unwrap().login = None;
        let mut menu = |m| {
            let task = run.app.update(Message::StatusMenu(sid.clone(), m));
            run.tasks.add(task);
        };
        let answer = if action == SignOut::RemoveServer {
            menu(status_menu::Message::RemoveServer);
            click(&mut run, &t!("app.remove_confirm"));
            t!("e2e.remove_anyway")
        } else {
            menu(status_menu::Message::Logout);
            t!("e2e.sign_out_anyway")
        };
        let id = sid.clone();
        let question = move |a: &App| a.servers[&id].e2e.sign_out_question() == Some(action);
        run.tasks.until(&mut run.app, question).await;
        assert!(shows(&run.app, WORDS));
        click(&mut run, &answer);
        run.settle().await;
        run.a_while().await;
        assert_eq!(home.ring.has(&words), None);
        let removed = gone(&sid)(&run.app);
        assert_eq!(removed, action == SignOut::RemoveServer);
        assert!(removed || run.at_login(&sid));
    }
}

/// An answer that comes after the workspace went, after somebody was signed in
/// from the saved token, or after a new session began does nothing.
#[tokio::test]
async fn a_late_answer_removes_nothing() {
    for then in ["removed", "resumed", "signed in", "signed in and out"] {
        let mut home = Home::new();
        home.ring.locked.store(false, SeqCst);
        let sid = home.saved(1, "U1", "T1");
        let other = home.saved(2, "U2", "T2");
        let mut run = home.start(https_only()).await;
        run.settle().await;
        let epoch = run.app.servers[&sid].generation;
        // The answer is held back.
        let late = first_message(run.app.sign_out(&sid, SignOut::RemoveServer)).await;
        assert!(matches!(&late, Message::E2e(_, at, m) if *at == epoch && m.is_of_sign_out()));
        match then {
            "removed" => {
                let task = run.app.remove_server(&sid);
                run.tasks.add(task);
            }
            "resumed" => {
                let task = run.app.set_policy(Arc::default());
                run.tasks.add(task);
                run.settle().await;
                assert_eq!(run.token(&sid), Some("T1"));
            }
            _ => {
                let result = crate::app::session::tests::login_result("U1", "new");
                let task = run
                    .app
                    .logged_in(&sid, result, rustket_core::config::TokenKind::Login);
                run.tasks.add(task);
                if then == "signed in and out" {
                    let task = run.app.logged_out(&sid, None);
                    run.tasks.add(task);
                }
            }
        }
        run.settle().await;
        let task = run.app.update(late);
        run.tasks.add(task);
        run.a_while().await;
        assert_eq!(gone(&sid)(&run.app), then == "removed", "{then}");
        assert!(run.app.servers.contains_key(&other), "{then}");
        if then == "removed" {
            continue;
        }
        assert!(run.app.servers[&sid].e2e.modal.is_none(), "{then}");
        // And it stands in nobody's way.
        let task = run.app.sign_out(&sid, SignOut::RemoveServer);
        run.tasks.add(task);
        run.tasks.until(&mut run.app, gone(&sid)).await;
    }
}

async fn first_message(task: Task<Message>) -> Message {
    use futures::StreamExt as _;
    let mut actions = iced_runtime::task::into_stream(task).unwrap();
    loop {
        if let iced_runtime::Action::Output(m) = actions.next().await.unwrap() {
            return m;
        }
    }
}

/// A question that is open when the policy starts to keep the workspace goes,
/// and its answer removes nothing.
#[tokio::test]
async fn a_question_goes_when_the_workspace_may_not_be_removed() {
    let (home, sid, words) = home_with_words();
    let mut run = home.start(https_only()).await;
    run.settle().await;
    remove(&mut run);
    run.tasks.until(&mut run.app, asked(&sid)).await;
    let snap = Snapshot::new(SourceId::Test("t".into()), Trust::Full)
        .with("RequireHttps", RawValue::Bool(true))
        .with("AllowUserServers", RawValue::Bool(false));
    let policy = resolve(&[snap], &crate::policy::context());
    let task = run.app.set_policy(Arc::new(policy));
    run.tasks.add(task);
    assert!(!shows(&run.app, WORDS));
    run.send_e2e(&sid, e2e::Message::ConfirmSignOut);
    run.a_while().await;
    assert!(run.app.servers.contains_key(&sid));
    assert_eq!(home.ring.has(&words).as_deref(), Some(WORDS));
}

/// ... and none opens when the keyring answers only then. Once the removal is
/// allowed again only the answer to the new "Remove" counts.
#[tokio::test]
async fn no_question_opens_when_the_workspace_may_not_be_removed() {
    let (home, sid, _) = home_with_words();
    let mut run = home.start(https_only()).await;
    run.settle().await;
    let late = first_message(run.app.sign_out(&sid, SignOut::RemoveServer)).await;
    let snap = Snapshot::new(SourceId::Test("t".into()), Trust::Full)
        .with("RequireHttps", RawValue::Bool(true))
        .with("AllowUserServers", RawValue::Bool(false));
    let policy = resolve(&[snap], &crate::policy::context());
    let task = run.app.set_policy(Arc::new(policy));
    run.tasks.add(task);
    let task = run.app.update(late.clone());
    run.tasks.add(task);
    assert!(!shows(&run.app, WORDS));
    let task = run.app.set_policy(Arc::new(https_only()));
    run.tasks.add(task);
    let new = first_message(run.app.sign_out(&sid, SignOut::RemoveServer)).await;
    let task = run.app.update(late);
    run.tasks.add(task);
    assert!(!shows(&run.app, WORDS));
    let task = run.app.update(new);
    run.tasks.add(task);
    assert!(asked(&sid)(&run.app));
}

/// The question about one workspace takes the place of another's: the focus on
/// "Remove anyway" does not go on to it.
#[tokio::test]
async fn an_enter_for_one_workspace_does_not_remove_another() {
    let (mut home, one, _) = home_with_words();
    let two = home.saved(2, "U2", "T2");
    home.ring
        .put(&account_e2e_pending_key(&two, "U2"), "others");
    let mut run = home.start(https_only()).await;
    run.settle().await;
    let mut answers = Vec::new();
    for sid in [&one, &two] {
        answers.push(first_message(run.app.sign_out(sid, SignOut::RemoveServer)).await);
    }
    let later = answers.pop().unwrap();
    let task = run.app.update(answers.pop().unwrap());
    run.tasks.add(task);
    assert!(shows(&run.app, WORDS));
    let mut window = Window::new();
    for _ in 0..4 {
        window.press(&mut run, Named::Tab);
    }
    let task = run.app.update(later);
    run.tasks.add(task);
    assert!(shows(&run.app, "others"));
    window.press(&mut run, Named::Enter);
    assert!(asked(&one)(&run.app) && asked(&two)(&run.app));
}

/// The dialog opened again while the keyring is read goes with the workspace.
#[tokio::test]
async fn a_second_dialog_goes_with_the_workspace() {
    let mut home = Home::new();
    home.ring.locked.store(false, SeqCst);
    let sid = home.saved(1, "U1", "T1");
    let other = home.saved(2, "U2", "T2");
    let mut run = home.start(https_only()).await;
    run.settle().await;
    remove(&mut run);
    click(&mut run, &t!("status_menu.remove_server"));
    run.app.modals.push(Modal::ConfirmRemove(other.clone()));
    run.tasks.until(&mut run.app, gone(&sid)).await;
    let left = &run.app.modals[..];
    assert!(matches!(left, [Modal::ConfirmRemove(s)] if *s == other));
}

/// A question about a workspace without a session goes when one starts from the
/// saved token.
#[tokio::test]
async fn a_question_goes_when_the_session_starts() {
    let (home, sid, _) = home_with_words();
    let mut run = home.start(https_only()).await;
    run.settle().await;
    remove(&mut run);
    run.tasks.until(&mut run.app, asked(&sid)).await;
    let task = run.app.set_policy(Arc::default());
    run.tasks.add(task);
    run.settle().await;
    assert_eq!(run.token(&sid), Some("T1"));
    assert!(run.app.servers[&sid].e2e.modal.is_none());
    run.send_e2e(&sid, e2e::Message::ConfirmSignOut);
    run.a_while().await;
    assert!(run.app.servers.contains_key(&sid));
}
