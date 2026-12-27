use iced::widget::text_editor::{Action as EditorAction, Edit};
use rocketchat::models::{Room, RoomType, Setting, Subscription as Sub, User, UserRef};
use rocketchat::{RcDate, ServerUrl};
use rustket_core::config::UiPrefs;
use rustket_core::sync::InitialData;
use rustket_core::timeline::WaitFor;
use rustket_core::{ServerId, Workspace};
use serde_json::json;

use super::*;
use crate::images::Images;
use crate::room::panel::{Kind, Panel};

const T0: i64 = 1_800_000_000_000;

struct Env {
    sid: ServerId,
    server: ServerUrl,
    ws: Workspace,
    images: Images,
    prefs: UiPrefs,
}

impl Env {
    fn new(preference: Option<&str>) -> Self {
        let mut me = User {
            id: "me".into(),
            username: Some("me".into()),
            roles: Some(vec!["user".into()]),
            ..Default::default()
        };
        if let Some(p) = preference {
            me = serde_json::from_value(json!({
                "_id": "me", "username": "me", "roles": ["user"],
                "settings": {"preferences": {"alsoSendThreadToChannel": p}}
            }))
            .unwrap();
        }
        let mut ws = Workspace::new();
        ws.apply_initial(InitialData {
            me,
            subscriptions: vec![Sub {
                id: "s1".into(),
                rid: "R1".into(),
                name: "general".into(),
                t: RoomType::Channel,
                u: UserRef {
                    id: "me".into(),
                    username: Some("me".into()),
                    name: None,
                },
                open: true,
                ..Default::default()
            }],
            rooms: vec![Room {
                id: "R1".into(),
                t: RoomType::Channel,
                name: Some("general".into()),
                ..Default::default()
            }],
            settings: Some(vec![Setting {
                id: "Threads_enabled".into(),
                value: json!(true),
                ..Default::default()
            }]),
            ..Default::default()
        });
        ws.open_room("R1");
        Self {
            sid: ServerId("thread-tests".into()),
            server: ServerUrl::parse("http://chat.test").unwrap(),
            ws,
            images: Images::new(None),
            prefs: UiPrefs::default(),
        }
    }

    fn ctx(&mut self) -> UpdateCtx<'_> {
        UpdateCtx {
            server_id: &self.sid,
            server: &self.server,
            rid: "R1",
            workspace: &mut self.ws,
            session: None,
            images: &self.images,
            prefs: &self.prefs,
        }
    }
}

fn message(id: &str, uid: &str, ms: i64, tmid: Option<&str>) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "R1".into(),
        msg: format!("text {id}"),
        ts: RcDate::from_millis(ms),
        updated_at: RcDate::from_millis(ms),
        tmid: tmid.map(Into::into),
        u: UserRef {
            id: uid.into(),
            username: Some(uid.into()),
            name: None,
        },
        ..Default::default()
    }
}

fn page(items: Vec<RcMessage>, offset: u64, total: u64) -> Paginated<RcMessage> {
    Paginated {
        raw_len: items.len(),
        count: items.len() as u64,
        items,
        offset,
        total,
        refused: 0,
        dropped: 0,
    }
}

fn parent(tcount: u64) -> RcMessage {
    let mut p = message("P", "bob", T0, None);
    p.tcount = Some(tcount);
    p.replies = Some(vec!["bob".into()]);
    p
}

#[test]
fn also_send_defaults_follow_the_preference() {
    let env = Env::new(None);
    assert!(also_send_default(&env.ws, None), "first reply");
    assert!(also_send_default(&env.ws, Some(0)));
    assert!(!also_send_default(&env.ws, Some(3)));
    let env = Env::new(Some("always"));
    assert!(also_send_default(&env.ws, Some(3)));
    let env = Env::new(Some("never"));
    assert!(!also_send_default(&env.ws, Some(0)));
    // Unset: the server's default user preference.
    let mut env = Env::new(None);
    env.ws.apply_setting(
        rustket_core::workspace::Change::Inserted,
        Setting {
            id: "Accounts_Default_User_Preferences_alsoSendThreadToChannel".into(),
            value: json!("always"),
            ..Default::default()
        },
    );
    assert_eq!(also_send_preference(&env.ws), "always");
    assert!(also_send_default(&env.ws, Some(5)));
}

#[test]
fn loading_pages_and_realtime_replies() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(3));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    // The parent comes from the room timeline; the first page is requested.
    assert!(t.parent.is_some());
    assert!(t.tshow_set && !t.tshow, "the thread has replies already");
    let first = t.ticket.expect("first page requested");
    assert!(env.ws.thread("P").unwrap().pagination.loading_before);
    // The first (newest) page.
    let _ = t.update(
        Msg::Page(
            first,
            Ok(page(vec![message("r2", "bob", T0 + 3, Some("P"))], 0, 3)),
        ),
        &mut env.ctx(),
    );
    let tl = env.ws.thread("P").unwrap();
    assert!(tl.pagination.loaded && tl.pagination.has_more_before);
    assert_eq!(tl.len(), 1);
    // Older replies when scrolled to the top: the offset follows the loaded
    // replies.
    let _ = t.update(Msg::ReachedTop, &mut env.ctx());
    let second = t.ticket.expect("second page requested");
    assert_ne!(first, second);
    let _ = t.update(Msg::Page(first, Ok(page(vec![], 0, 3))), &mut env.ctx());
    assert!(
        env.ws.thread("P").unwrap().pagination.loading_before,
        "an old ticket does not end the request"
    );
    let _ = t.update(
        Msg::Page(
            second,
            Ok(page(
                vec![
                    message("r1", "alice", T0 + 2, Some("P")),
                    message("r0", "alice", T0 + 1, Some("P")),
                ],
                1,
                3,
            )),
        ),
        &mut env.ctx(),
    );
    let tl = env.ws.thread("P").unwrap();
    assert!(!tl.pagination.has_more_before);
    let ids: Vec<&str> = tl.messages().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["r0", "r1", "r2"]);
    // A realtime reply reaches the open thread, and the parent's counters.
    env.ws.take_changes();
    env.ws
        .apply_message(message("r3", "bob", T0 + 10, Some("P")));
    let mut p = parent(4);
    p.updated_at = RcDate::from_millis(T0 + 10);
    env.ws.apply_message(p);
    let changes = env.ws.take_changes();
    assert!(changes.threads.contains("P"));
    let _ = t.on_changes(&changes, &mut env.ctx());
    assert!(env.ws.thread("P").unwrap().contains("r3"));
    assert_eq!(t.parent.as_ref().unwrap().message.tcount, Some(4));
    // A reply to another thread does not.
    env.ws
        .apply_message(message("x", "bob", T0 + 11, Some("Q")));
    assert!(!env.ws.thread("P").unwrap().contains("x"));
}

/// A page that does not adjoin the loaded replies is asked for again at once,
/// without an error; nothing is asked once the thread is whole.
#[test]
fn a_page_that_does_not_adjoin_is_asked_again() {
    let replies = |r: std::ops::Range<i64>| -> Vec<RcMessage> {
        let r = r.rev();
        r.map(|i| message(&format!("r{i}"), "bob", T0 + i, Some("P")))
            .collect()
    };
    let mut env = Env::new(None);
    env.ws.apply_message(parent(20));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let newest = page(replies(10..20), 0, 20);
    let _ = t.update(Msg::Page(t.ticket.unwrap(), Ok(newest)), &mut env.ctx());
    let _ = t.update(Msg::ReachedTop, &mut env.ctx());
    let missed = t.ticket.unwrap();
    let _ = t.update(
        Msg::Page(missed, Ok(page(replies(0..9), 11, 20))),
        &mut env.ctx(),
    );
    let p = &env.ws.thread("P").unwrap().pagination;
    assert!(p.loading_before && p.error.is_none());
    assert_eq!(env.ws.thread("P").unwrap().len(), 10);
    assert_ne!(t.ticket.unwrap(), missed);
    let _ = t.update(
        Msg::Page(t.ticket.unwrap(), Ok(page(replies(0..13), 7, 20))),
        &mut env.ctx(),
    );
    let tl = env.ws.thread("P").unwrap();
    assert_eq!(tl.len(), 20);
    assert!(!tl.pagination.loading_before && !tl.pagination.has_more_before);
}

/// An own new reply that has to wait is shown to a reader who scrolled up; one
/// that is only sent again moves nothing.
#[test]
fn an_own_waiting_reply_is_shown_and_a_resend_moves_nothing() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    env.ws
        .apply_message(message("r1", "bob", T0 + 1, Some("P")));
    let _ = t.on_changes(&env.ws.take_changes(), &mut env.ctx());
    let mut m = env.ws.new_local_message("R1", "mine", Some("P"), false);
    m.ts = RcDate::from_millis(T0 + 5);
    let id = m.id.clone();
    assert!(t.follow.hold_at(env.ws.thread("P").unwrap(), "r1"));
    env.ws.add_pending(m);
    env.ws
        .mark_pending_waiting("R1", Some("P"), &id, WaitFor::Earlier);
    let _ = t.on_changes(&env.ws.take_changes(), &mut env.ctx());
    assert!(t.follow.at_bottom && t.follow.frozen().is_none());
    assert!(t.follow.hold_at(env.ws.thread("P").unwrap(), "r1"));
    env.ws.mark_pending_sending("R1", Some("P"), &id);
    let _ = t.on_changes(&env.ws.take_changes(), &mut env.ctx());
    assert!(!t.follow.at_bottom && t.follow.frozen().is_some());
    // Stored with the server's time: still in the view.
    env.ws
        .apply_message(message(&id, "me", T0 + 500, Some("P")));
    let _ = t.on_changes(&env.ws.take_changes(), &mut env.ctx());
    assert!(!t.follow.at_bottom);
    let tl = env.ws.thread("P").unwrap();
    assert!(!tl.get(&id).unwrap().is_pending());
    assert!(!t.follow.below_frozen(tl, &id));
}

#[test]
fn parent_is_fetched_when_unknown_and_deletion_closes() {
    let mut env = Env::new(None);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    assert!(t.parent.is_none() && t.parent_loading);
    let _ = t.update(Msg::Parent(Ok(Box::new(parent(0)))), &mut env.ctx());
    assert!(t.parent.is_some());
    assert!(t.tshow, "first reply of a thread: also send to channel");
    env.ws.take_changes();
    env.ws.apply_message_deleted("R1", "P");
    let changes = env.ws.take_changes();
    let a = t.on_changes(&changes, &mut env.ctx());
    assert!(a.effects.iter().any(|e| matches!(e, Effect::ClosePanel)));
    // A reply id opens its thread instead.
    let mut t = Thread::new("R1", "r1");
    let _ = t.activate(&mut env.ctx());
    let a = t.update(
        Msg::Parent(Ok(Box::new(message("r1", "bob", T0, Some("P"))))),
        &mut env.ctx(),
    );
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::OpenPanel(Kind::Thread(p))] if p == "P"
    ));
}

/// Review: a parent copy from the sidebar's thread index (possibly restored
/// from the offline cache and out of date) is shown but fetched again; one
/// from the room timeline is current.
#[test]
fn index_parent_is_shown_but_fetched_again() {
    let mut env = Env::new(None);
    env.ws
        .set_thread_config(rustket_core::config::ThreadsMode::UnreadKept, [("R1", "P")]);
    env.ws.apply_thread_parents(vec![parent(1)]);
    assert!(env.ws.thread_index().parent("P").is_some());
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    assert!(t.parent.is_some(), "the index copy is shown meanwhile");
    assert!(t.parent_loading, "and fetched again");
    let mut edited = parent(1);
    edited.msg = "edited".into();
    edited.updated_at = RcDate::from_millis(T0 + 10);
    let _ = t.update(Msg::Parent(Ok(Box::new(edited))), &mut env.ctx());
    assert_eq!(t.parent.as_ref().unwrap().message.msg, "edited");
    t.on_close(&mut env.ws);
    // The room timeline holds it: not fetched.
    env.ws.apply_message(parent(1));
    assert!(env.ws.timeline("R1").unwrap().get("P").is_some());
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    assert!(t.parent.is_some() && !t.parent_loading);
}

#[test]
fn sending_uses_tshow_and_the_default_unchecks() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(0));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    assert!(t.tshow);
    for ch in "hi".chars() {
        let _ = t.update(
            Msg::Composer(composer::Message::Editor(EditorAction::Edit(Edit::Insert(
                ch,
            )))),
            &mut env.ctx(),
        );
    }
    let _ = t.update(Msg::Composer(composer::Message::Send), &mut env.ctx());
    let pending = env.ws.pending_messages("R1");
    assert_eq!(pending.len(), 1);
    let m = &pending[0].message;
    assert_eq!(m.tmid.as_deref(), Some("P"));
    assert_eq!(m.tshow, Some(true));
    assert!(env.ws.thread("P").unwrap().contains(&m.id));
    assert!(
        env.ws.timeline("R1").unwrap().contains(&m.id),
        "shown in the channel"
    );
    assert!(!t.tshow, "the default preference unchecks after a send");
    // "always" keeps it.
    let mut env = Env::new(Some("always"));
    env.ws.apply_message(parent(2));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let _ = t.update(
        Msg::Composer(composer::Message::Editor(EditorAction::Edit(Edit::Insert(
            'x',
        )))),
        &mut env.ctx(),
    );
    let _ = t.update(Msg::Composer(composer::Message::Send), &mut env.ctx());
    assert!(t.tshow);
    // Unchecked by the user: a plain reply.
    let _ = t.update(Msg::AlsoSend(false), &mut env.ctx());
    let _ = t.update(
        Msg::Composer(composer::Message::Editor(EditorAction::Edit(Edit::Insert(
            'y',
        )))),
        &mut env.ctx(),
    );
    let _ = t.update(Msg::Composer(composer::Message::Send), &mut env.ctx());
    let last = env
        .ws
        .pending_messages("R1")
        .into_iter()
        .find(|i| i.message.msg == "y")
        .map(|i| i.message.clone())
        .unwrap();
    assert_eq!(last.tshow, None);
    assert!(!env.ws.timeline("R1").unwrap().contains(&last.id));
}

#[test]
fn failed_reply_retry_in_the_thread() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let mut m = env.ws.new_local_message("R1", "oops", Some("P"), false);
    m.ts = RcDate::from_millis(T0 + 5);
    let id = m.id.clone();
    env.ws.add_pending(m);
    env.ws.mark_pending_failed("R1", Some("P"), &id, "boom");
    let _ = t.update(Msg::Item(ItemMsg::Retry(id.clone())), &mut env.ctx());
    let state = |ws: &Workspace| ws.thread("P").unwrap().get(&id).map(|i| i.state.clone());
    assert!(matches!(
        state(&env.ws),
        Some(DeliveryState::Failed {
            waiting: Some(_),
            ..
        })
    ));
    assert!(env.ws.take_send_notes().now.contains_key(&id));
    let mut echo = env
        .ws
        .thread("P")
        .unwrap()
        .get(&id)
        .unwrap()
        .message
        .clone();
    echo.temp = None;
    echo.updated_at = echo.ts;
    let _ = t.update(
        Msg::Composer(composer::Message::Sent(id.clone(), Ok(Box::new(echo)))),
        &mut env.ctx(),
    );
    assert_eq!(state(&env.ws), Some(DeliveryState::Sent));
    assert!(env.ws.pending_messages("R1").is_empty());
}

#[test]
fn failed_reply_is_handled_by_the_thread_composer_only() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let mut m = env.ws.new_local_message("R1", "oops", Some("P"), false);
    m.ts = RcDate::from_millis(T0 + 5);
    let id = m.id.clone();
    env.ws.add_pending(m);
    env.ws.mark_pending_failed("R1", Some("P"), &id, "boom");
    // Another thread's composer leaves it alone.
    let mut other = Composer::for_thread("R1", "Q");
    let _ = other.intent(ComposeIntent::Discard(id.clone()), &mut env.ctx());
    let _ = other.intent(ComposeIntent::Retry(id.clone()), &mut env.ctx());
    assert_eq!(env.ws.pending_messages("R1").len(), 1);
    // The row action reaches this thread's composer, never the room's.
    let a = t.update(Msg::Item(ItemMsg::Discard(id.clone())), &mut env.ctx());
    assert!(a.effects.iter().all(|e| !matches!(e, Effect::Compose(_))));
    assert!(env.ws.pending_messages("R1").is_empty());
    assert!(env.ws.thread("P").unwrap().get(&id).is_none());
}

#[test]
fn row_actions_route_to_the_thread_composer() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let mut own = message(
        "r1",
        "me",
        chrono::Utc::now().timestamp_millis() - 1000,
        Some("P"),
    );
    own.updated_at = own.ts;
    env.ws.apply_message(own);
    // Quote goes to the thread composer, never up to the room composer.
    let a = t.update(
        Msg::Item(ItemMsg::Act("r1".into(), Act::Quote)),
        &mut env.ctx(),
    );
    assert!(a.effects.iter().all(|e| !matches!(e, Effect::Compose(_))));
    assert_eq!(t.composer.quoted(), vec!["r1"]);
    // No "reply in thread" inside the thread.
    let acts = interact::available(
        &env.ws,
        &Source::Thread("P".into()),
        &env.ws.thread("P").unwrap().get("r1").unwrap().message,
        chrono::Utc::now(),
    );
    assert!(!acts.contains(&Act::ReplyInThread));
    assert!(!acts.contains(&Act::StartDiscussion));
    assert!(acts.contains(&Act::Quote));
}

#[test]
fn closing_the_panel_releases_the_thread() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut p = Panel::new("R1");
    p.open(Kind::Thread("P".into()));
    let g = p.generation();
    let _ = p.update(super::super::Message::Activate(g), &mut env.ctx());
    assert!(env.ws.thread("P").is_some());
    assert_eq!(p.thread_tmid(), Some("P"));
    assert_eq!(p.width(), WIDTH);
    p.close();
    let _ = p.retire(&mut env.ws, None);
    assert!(env.ws.thread("P").is_none());
    // Back from a thread to the threads list releases it too.
    p.open(Kind::Threads);
    let g = p.generation();
    let _ = p.update(super::super::Message::Activate(g), &mut env.ctx());
    p.open(Kind::Thread("P".into()));
    let g = p.generation();
    let _ = p.update(super::super::Message::Activate(g), &mut env.ctx());
    assert!(env.ws.thread("P").is_some());
    let _ = p.update(super::super::Message::Back, &mut env.ctx());
    let _ = p.retire(&mut env.ws, None);
    assert_eq!(p.kind(), Some(&Kind::Threads));
    assert!(env.ws.thread("P").is_none());
}

#[test]
fn mark_read_needs_unread_visible_and_bottom() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    t.set_visible(true);
    let _ = t.mark_read(&env.ctx());
    assert!(!t.reading, "nothing unread");
    let mut sub = env.ws.subscription("R1").unwrap().clone();
    sub.tunread = Some(vec!["P".into()]);
    env.ws
        .apply_subscription(rustket_core::workspace::Change::Updated, sub);
    t.set_visible(false);
    let _ = t.mark_read(&env.ctx());
    assert!(!t.reading, "not on screen");
    t.set_visible(true);
    t.follow.at_bottom = false;
    let _ = t.mark_read(&env.ctx());
    assert!(!t.reading, "scrolled up");
    t.follow.at_bottom = true;
    // Replies kept over a reload are not read: its page may bring others.
    env.ws
        .apply_message(message("r1", "bob", T0 + 3, Some("P")));
    env.ws.reset_room_timelines("R1");
    assert!(env.ws.thread("P").unwrap().has_seeded());
    let _ = t.mark_read(&env.ctx());
    assert!(!t.reading, "replies not trusted");
    let (_, ticket) = env.ws.begin_load_thread_ticket("P").unwrap();
    let replies = page(vec![message("r1", "bob", T0 + 3, Some("P"))], 0, 1);
    assert!(env.ws.finish_load_thread_ticket("P", ticket, Ok(replies)));
    let _ = t.mark_read(&env.ctx());
    assert!(t.reading);
    let _ = t.update(Msg::MarkedRead(Ok(())), &mut env.ctx());
    assert!(!t.reading);
}

#[test]
fn reply_arriving_during_read_is_read_again() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    t.set_visible(true);
    let mut sub = env.ws.subscription("R1").unwrap().clone();
    sub.tunread = Some(vec!["P".into()]);
    env.ws
        .apply_subscription(rustket_core::workspace::Change::Updated, sub);
    let _ = t.mark_read(&env.ctx());
    assert!(!t.reading, "nothing of it was shown yet");
    let first = t.ticket.unwrap();
    let replies = vec![message("r1", "bob", T0 + 1, Some("P"))];
    let _ = t.update(Msg::Page(first, Ok(page(replies, 0, 1))), &mut env.ctx());
    assert!(t.reading);
    // Unread again while the request is in flight: skipped, then retried.
    let _ = t.mark_read(&env.ctx());
    assert!(t.read_again);
    let _ = t.update(Msg::MarkedRead(Ok(())), &mut env.ctx());
    assert!(t.reading, "read again after the request in flight");
    assert!(!t.read_again);
}

/// Read receipts (S0): an unfollowed thread (not in `tunread`) on screen
/// at the bottom is read at its first page and once per new reply from
/// someone else; never while hidden or scrolled up, nor for own replies;
/// a failed mark is asked again at the next change.
#[test]
fn receipts_read_an_unfollowed_thread_per_new_reply() {
    let mut env = Env::new(None);
    crate::room::tests::receipts_on(&mut env.ws);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    t.set_visible(true);
    let first = t.ticket.unwrap();
    let replies = vec![message("r1", "bob", T0 + 1, Some("P"))];
    let _ = t.update(Msg::Page(first, Ok(page(replies, 0, 1))), &mut env.ctx());
    assert!(t.reading, "the first page is read");
    // The page's changes reach the view while the mark is in flight.
    let ch = env.ws.take_changes();
    let _ = t.on_changes(&ch, &mut env.ctx());
    let _ = t.update(Msg::MarkedRead(Ok(())), &mut env.ctx());
    assert!(!t.reading, "nothing new since the mark");
    fn reply(env: &mut Env, t: &mut Thread, id: &str, uid: &str, ms: i64) {
        env.ws.apply_message(message(id, uid, T0 + ms, Some("P")));
        let ch = env.ws.take_changes();
        assert!(ch.threads.contains("P"));
        let _ = t.on_changes(&ch, &mut env.ctx());
    }
    reply(&mut env, &mut t, "r2", "bob", 2);
    assert!(t.reading, "a new reply from bob is read");
    let _ = t.update(Msg::MarkedRead(Ok(())), &mut env.ctx());
    reply(&mut env, &mut t, "r3", "me", 3);
    assert!(!t.reading, "own replies never count");
    // Hidden, then scrolled up: not read; read once back.
    t.set_visible(false);
    reply(&mut env, &mut t, "r4", "bob", 4);
    assert!(!t.reading, "hidden");
    t.set_visible(true);
    t.follow.at_bottom = false;
    reply(&mut env, &mut t, "r5", "bob", 5);
    assert!(!t.reading, "scrolled up");
    t.follow.at_bottom = true;
    let _ = t.mark_read(&env.ctx());
    assert!(t.reading, "back at the bottom");
    // A failed mark: the next change asks again.
    let failed = Err(crate::error::Failure::from(crate::room::no_session()));
    let _ = t.update(Msg::MarkedRead(failed), &mut env.ctx());
    assert!(!t.reading);
    let mut p = parent(5);
    p.updated_at = RcDate::from_millis(T0 + 10);
    env.ws.apply_message(p);
    let ch = env.ws.take_changes();
    assert!(ch.threads.contains("P"));
    let _ = t.on_changes(&ch, &mut env.ctx());
    assert!(t.reading, "asked again after the failure");
}

/// Read receipts (S6): the dialog of a thread reply asks its readers again,
/// once, when the reply turns read by everyone (`Thread::on_changes`).
#[test]
fn receipts_dialog_of_a_reply_reloads_once_when_read() {
    let mut env = Env::new(None);
    crate::room::tests::receipts_on(&mut env.ws);
    env.ws.apply_setting(
        rustket_core::workspace::Change::Updated,
        Setting {
            id: "Message_Read_Receipt_Store_Users".into(),
            value: json!(true),
            ..Default::default()
        },
    );
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let reply = |unread: bool, at: i64| {
        let mut m = message("r1", "bob", T0 + 1, Some("P"));
        m.unread = unread.then_some(true);
        m.updated_at = RcDate::from_millis(T0 + at);
        m
    };
    env.ws.apply_message(reply(true, 1));
    let _ = t.update(
        Msg::Item(ItemMsg::Act("r1".into(), Act::ReadReceipts)),
        &mut env.ctx(),
    );
    let (seq, loading) = t.items.receipts_load().expect("the dialog");
    assert!(loading);
    let _ = t.update(
        Msg::Item(ItemMsg::ReceiptsLoaded {
            mid: "r1".into(),
            seq,
            result: Ok(Vec::new()),
        }),
        &mut env.ctx(),
    );
    assert_eq!(t.items.receipts_load(), Some((seq, false)));
    // Another reply changes the thread: nothing to ask.
    let _ = env.ws.take_changes();
    env.ws
        .apply_message(message("r2", "bob", T0 + 2, Some("P")));
    let ch = env.ws.take_changes();
    let _ = t.on_changes(&ch, &mut env.ctx());
    assert_eq!(t.items.receipts_load(), Some((seq, false)));
    // The reply turns read: asked again, once.
    env.ws.apply_message(reply(false, 3));
    let ch = env.ws.take_changes();
    assert!(ch.threads.contains("P"));
    let _ = t.on_changes(&ch, &mut env.ctx());
    assert_eq!(t.items.receipts_load(), Some((seq + 1, true)));
    env.ws
        .apply_message(message("r3", "bob", T0 + 4, Some("P")));
    let ch = env.ws.take_changes();
    let _ = t.on_changes(&ch, &mut env.ctx());
    assert_eq!(t.items.receipts_load(), Some((seq + 1, true)), "once");
}

/// Review R2: without read receipts a followed thread is read once at its
/// first page, as before them; the page's changes ask nothing more.
#[test]
fn without_receipts_a_followed_thread_is_read_once() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut sub = env.ws.subscription("R1").unwrap().clone();
    sub.tunread = Some(vec!["P".into()]);
    env.ws
        .apply_subscription(rustket_core::workspace::Change::Updated, sub);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    t.set_visible(true);
    let first = t.ticket.unwrap();
    let replies = vec![message("r1", "bob", T0 + 1, Some("P"))];
    let _ = t.update(Msg::Page(first, Ok(page(replies, 0, 1))), &mut env.ctx());
    assert!(t.reading, "the first page is read");
    let ch = env.ws.take_changes();
    assert!(ch.threads.contains("P"));
    let _ = t.on_changes(&ch, &mut env.ctx());
    // The answer comes before the subscription change that drops `P`.
    let _ = t.update(Msg::MarkedRead(Ok(())), &mut env.ctx());
    assert!(!t.reading, "asked a second time");
}

/// Read receipts (S0): nothing is read while the offline cache is shown.
#[test]
fn receipts_do_not_read_a_thread_from_the_cache() {
    let mut env = Env::new(None);
    let mut ws = Workspace::new();
    let me = UserRef {
        id: "me".into(),
        username: Some("me".into()),
        name: None,
    };
    assert!(ws.apply_cached(rustket_core::cache::CachedState {
        me: Some(User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        }),
        subscriptions: vec![Sub {
            id: "s1".into(),
            rid: "R1".into(),
            name: "general".into(),
            t: RoomType::Channel,
            u: me,
            open: true,
            ..Default::default()
        }],
        rooms: vec![Room {
            id: "R1".into(),
            t: RoomType::Channel,
            name: Some("general".into()),
            ..Default::default()
        }],
        settings: vec![Setting {
            id: "Threads_enabled".into(),
            value: json!(true),
            ..Default::default()
        }],
        ..Default::default()
    }));
    crate::room::tests::receipts_on(&mut ws);
    ws.open_room("R1");
    env.ws = ws;
    assert!(env.ws.from_cache());
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    t.set_visible(true);
    env.ws
        .apply_message(message("r1", "bob", T0 + 1, Some("P")));
    let ch = env.ws.take_changes();
    assert!(ch.threads.contains("P"));
    let _ = t.on_changes(&ch, &mut env.ctx());
    let _ = t.mark_read(&env.ctx());
    assert!(!t.reading, "read from the cache");
}

#[test]
fn without_receipts_an_unfollowed_thread_is_not_read() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    t.set_visible(true);
    let first = t.ticket.unwrap();
    let replies = vec![message("r1", "bob", T0 + 1, Some("P"))];
    let _ = t.update(Msg::Page(first, Ok(page(replies, 0, 1))), &mut env.ctx());
    assert!(!t.reading, "first page");
    env.ws
        .apply_message(message("r2", "bob", T0 + 2, Some("P")));
    let ch = env.ws.take_changes();
    let _ = t.on_changes(&ch, &mut env.ctx());
    assert!(!t.reading, "new reply");
}

/// Review: a reset of the room's timelines (resync, history import) left
/// the open thread empty for good.
#[test]
fn reset_reloads_the_open_thread() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(2));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let first = t.ticket.unwrap();
    let _ = t.update(
        Msg::Page(
            first,
            Ok(page(vec![message("r1", "bob", T0 + 3, Some("P"))], 0, 2)),
        ),
        &mut env.ctx(),
    );
    assert!(env.ws.thread("P").unwrap().pagination.loaded);
    t.follow.at_bottom = false;
    env.ws.take_changes();
    env.ws.reset_room_timelines("R1");
    let changes = env.ws.take_changes();
    let _ = t.on_changes(&changes, &mut env.ctx());
    let p = &env.ws.thread("P").unwrap().pagination;
    assert!(p.loading_before, "the newest replies are requested again");
    assert!(t.follow.at_bottom);
    let again = t.ticket.unwrap();
    assert_ne!(again, first);
    // A first page dropped because a reply was deleted in flight: again.
    env.ws.apply_message_deleted("R1", "r1");
    let _ = t.update(
        Msg::Page(
            again,
            Ok(page(vec![message("r2", "bob", T0 + 4, Some("P"))], 0, 2)),
        ),
        &mut env.ctx(),
    );
    let tl = env.ws.thread("P").unwrap();
    assert!(tl.pagination.loaded || tl.pagination.loading_before);
}

/// Review: the focused reply was revealed again with every older page and
/// stayed highlighted forever.
#[tokio::test]
async fn focused_reply_is_revealed_once() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(3));
    let mut t = Thread::new("R1", "P");
    t.set_focus(Some("r2".into()));
    let _ = t.activate(&mut env.ctx());
    let first = t.ticket.unwrap();
    let _ = t.update(
        Msg::Page(
            first,
            Ok(page(
                vec![
                    message("r3", "bob", T0 + 4, Some("P")),
                    message("r2", "bob", T0 + 3, Some("P")),
                ],
                0,
                4,
            )),
        ),
        &mut env.ctx(),
    );
    assert!(!t.follow.at_bottom);
    assert!(t.focus.is_none(), "taken once revealed");
    let stamp = t.selected.as_ref().map(|(m, s)| {
        assert_eq!(m, "r2");
        *s
    });
    // Back at the bottom; an older page does not move the view again.
    t.follow.at_bottom = true;
    let _ = t.update(Msg::ReachedTop, &mut env.ctx());
    let second = t.ticket.unwrap();
    let _ = t.update(
        Msg::Page(
            second,
            Ok(page(vec![message("r1", "bob", T0 + 2, Some("P"))], 2, 4)),
        ),
        &mut env.ctx(),
    );
    assert!(t.follow.at_bottom);
    // The highlight ends.
    let _ = t.update(Msg::Unselect(stamp.unwrap()), &mut env.ctx());
    assert!(t.selected.is_none());
}

/// Review: closing a thread that never activated wiped its saved draft.
#[test]
fn unactivated_thread_keeps_the_draft() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    env.ws.set_draft("R1", Some("P"), "my unsent reply");
    let mut p = Panel::new("R1");
    p.open(Kind::Thread("P".into()));
    p.close();
    let _ = p.retire(&mut env.ws, None);
    assert_eq!(env.ws.draft("R1", Some("P")), Some("my unsent reply"));
}

#[test]
fn scrolled_up_thread_freezes_and_jumps_back() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let first = t.ticket.unwrap();
    let _ = t.update(
        Msg::Page(
            first,
            Ok(page(vec![message("r1", "bob", T0 + 3, Some("P"))], 0, 1)),
        ),
        &mut env.ctx(),
    );
    let _ = t.on_changes(&env.ws.take_changes(), &mut env.ctx());
    // Scrolled up: a new reply waits below the view.
    t.follow.at_bottom = false;
    t.follow
        .hold_at(env.ws.thread("P").unwrap(), "r1")
        .then_some(())
        .unwrap();
    env.ws
        .apply_message(message("r2", "bob", T0 + 9, Some("P")));
    let _ = t.on_changes(&env.ws.take_changes(), &mut env.ctx());
    assert_eq!(t.follow.frozen(), Some((T0 + 3, "r1")));
    let _ = t.update(Msg::JumpToLatest, &mut env.ctx());
    assert!(t.follow.at_bottom && t.follow.frozen().is_none());
}

#[test]
fn expanded_state_carries_over_to_the_next_thread() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut p = Panel::new("R1");
    p.open(Kind::Thread("P".into()));
    let g = p.generation();
    let _ = p.update(super::super::Message::Activate(g), &mut env.ctx());
    assert!(!p.expanded());
    let _ = p.update(
        super::super::Message::Body(g, super::super::BodyMsg::Thread(Msg::ToggleExpand)),
        &mut env.ctx(),
    );
    assert!(p.expanded());
    p.open(Kind::Thread("Q".into()));
    assert!(p.expanded());
}

/// User report: opening another thread while one was shown made the keyed
/// column's search (only one changed run, first key changed) diff the new
/// parent's `lazy` row against the top sensor's tree: "Downcast widget state".
#[test]
fn switching_threads_and_selection_rebuild_the_view_without_panicking() {
    use iced::advanced::widget::Tree;

    fn loaded(env: &mut Env, tmid: &str, replies: &[&str]) -> Thread {
        let mut p = message(tmid, "bob", T0, None);
        p.tcount = Some(replies.len() as u64);
        env.ws.apply_message(p);
        let mut t = Thread::new("R1", tmid);
        let _ = t.activate(&mut env.ctx());
        let ticket = t.ticket.unwrap();
        let items = (0i64..)
            .zip(replies)
            .map(|(i, id)| message(id, "alice", T0 + 10 - i, Some(tmid)))
            .collect();
        let total = replies.len() as u64;
        let _ = t.update(Msg::Page(ticket, Ok(page(items, 0, total))), &mut env.ctx());
        t
    }

    let mut env = Env::new(None);
    let mut t = loaded(&mut env, "P", &["r3", "r2", "r1"]);
    let other = loaded(&mut env, "Q", &["q2", "q1"]);
    let ctx = ViewCtx {
        server_id: &env.sid,
        server: &env.server,
        rid: "R1",
        workspace: &env.ws,
        images: &env.images,
        prefs: &env.prefs,
        connected: true,
        panel: None,
        uncovered: 0,
        now: std::time::Instant::now(),
    };
    let mut tree = Tree::new(t.view(&ctx).as_widget());
    for sel in [Some("r2"), None, Some("P"), Some("r3"), Some("r1"), None] {
        t.selected = sel.map(|m| (m.to_string(), 1));
        let view = t.view(&ctx);
        tree.diff(view.as_widget());
        let again = t.view(&ctx);
        tree.diff(again.as_widget());
    }
    // Another thread in the same panel (first key changes, fewer rows).
    tree.diff(other.view(&ctx).as_widget());
    tree.diff(t.view(&ctx).as_widget());
}

fn view_ctx(env: &Env) -> ViewCtx<'_> {
    ViewCtx {
        server_id: &env.sid,
        server: &env.server,
        rid: "R1",
        workspace: &env.ws,
        images: &env.images,
        prefs: &env.prefs,
        connected: true,
        panel: None,
        uncovered: 0,
        now: std::time::Instant::now(),
    }
}

/// The trees of the keyed message list somewhere in `tree`, by row key (the
/// address of each row's widget state).
fn row_states(tree: &iced::advanced::widget::Tree) -> Option<Vec<(u64, usize)>> {
    use iced::advanced::widget::tree::State;
    if let Some(keys) = rustket_ui::widget::keyed_list_keys::<u64>(tree) {
        let rows = keys.iter().zip(&tree.children).map(|(k, t)| {
            let addr = match &t.state {
                State::Some(s) => (&raw const **s).cast::<()>() as usize,
                State::None => 0,
            };
            (*k, addr)
        });
        return Some(rows.collect());
    }
    tree.children.iter().find_map(row_states)
}

fn tags_match(tree: &iced::advanced::widget::Tree, fresh: &iced::advanced::widget::Tree) -> bool {
    tree.tag == fresh.tag
        && tree.children.len() == fresh.children.len()
        && tree
            .children
            .iter()
            .zip(&fresh.children)
            .all(|(a, b)| tags_match(a, b))
}

/// Diffs `view` over `tree` and checks the result is what a fresh tree of
/// `view` would be (no row diffed against another widget's state) and that
/// every row that was already there kept its own tree.
fn diff_keeps_rows<M>(tree: &mut iced::advanced::widget::Tree, view: &Element<'_, M>) {
    use iced::advanced::widget::Tree;
    let before = row_states(tree).unwrap();
    tree.diff(view.as_widget());
    assert!(tags_match(tree, &Tree::new(view.as_widget())));
    let after = row_states(tree).unwrap();
    assert!(after.len() > before.len(), "{before:?} -> {after:?}");
    for (key, addr) in &before {
        let kept = after.iter().find(|(k, _)| k == key).map(|(_, a)| a);
        assert_eq!(kept, Some(addr), "row {key:x}: {before:?} -> {after:?}");
    }
}

/// A new message used to make iced's keyed column diff the new rows against
/// their neighbours' trees: the panic of a `lazy` row meeting the sensor's
/// state, and (without the panic) widget state such as an open context menu
/// moving to another message.
#[test]
fn new_room_message_keeps_every_row_tree() {
    use iced::advanced::widget::Tree;
    let mut env = Env::new(None);
    env.ws.apply_message(message("a", "bob", T0, None));
    env.ws.apply_message(message("b", "bob", T0 + 1, None));
    let tl = crate::room::timeline::Timeline::new("R1");
    let mut tree = Tree::new(tl.view(&view_ctx(&env)).as_widget());
    env.ws.apply_message(message("c", "alice", T0 + 2, None));
    diff_keeps_rows(&mut tree, &tl.view(&view_ctx(&env)));
    env.ws.apply_message(message("d", "carol", T0 + 3, None));
    diff_keeps_rows(&mut tree, &tl.view(&view_ctx(&env)));
}

#[test]
fn new_thread_reply_keeps_every_row_tree() {
    use iced::advanced::widget::Tree;
    let mut env = Env::new(None);
    let mut p = message("P", "bob", T0, None);
    p.tcount = Some(0);
    env.ws.apply_message(p);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let ticket = t.ticket.unwrap();
    let _ = t.update(Msg::Page(ticket, Ok(page(vec![], 0, 0))), &mut env.ctx());
    let mut tree = Tree::new(t.view(&view_ctx(&env)).as_widget());
    // The first reply, then another one.
    for (i, id) in [(1, "r1"), (2, "r2")] {
        env.ws
            .apply_message(message(id, "alice", T0 + i, Some("P")));
        diff_keeps_rows(&mut tree, &t.view(&view_ctx(&env)));
    }
}

/// The "jump to latest" button used to wrap the timeline's scrollable in a
/// stack only while it was shown: scrolling up, a message arriving below and
/// jumping back down each rebuilt the scrollable (offset back to the bottom)
/// and every row.
#[test]
fn jump_button_keeps_the_timeline_scrollable() {
    use crate::room::timeline::{Message as TlMsg, Timeline};
    use crate::tree_probe::{assert_kept, scrollable_tag};
    use iced::advanced::widget::Tree;
    let mut env = Env::new(None);
    env.ws.apply_message(message("a", "bob", T0, None));
    env.ws.apply_message(message("b", "bob", T0 + 1, None));
    let mut tl = Timeline::new("R1");
    // `jump_to` starts timers.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _rt = rt.enter();
    let s = scrollable_tag();
    let mut tree = Tree::new(tl.view(&view_ctx(&env)).as_widget());
    // Scrolled away from the bottom (held at a message, like a scroll up).
    let _ = tl.jump_to("a", None, &mut env.ctx());
    assert_kept(&mut tree, &tl.view(&view_ctx(&env)), s, "scrolled up");
    // A message arrives below while scrolled up.
    env.ws.apply_message(message("c", "alice", T0 + 2, None));
    let mut changes = rustket_core::workspace::Changes::default();
    changes.timelines.insert("R1".into());
    let _ = tl.on_changes(&changes, &mut env.ctx());
    assert_kept(&mut tree, &tl.view(&view_ctx(&env)), s, "new message below");
    let _ = tl.update(TlMsg::JumpToLatest, &mut env.ctx());
    assert_kept(
        &mut tree,
        &tl.view(&view_ctx(&env)),
        s,
        "back at the bottom",
    );
}

/// The same for the thread panel's list (and its composer).
#[test]
fn jump_button_keeps_the_thread_scrollable_and_editor() {
    use crate::tree_probe::{assert_kept, scrollable_tag, text_editor_tag};
    use iced::advanced::widget::Tree;
    let mut env = Env::new(None);
    env.ws.apply_message(parent(2));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let ticket = t.ticket.unwrap();
    let replies = vec![
        message("r2", "alice", T0 + 2, Some("P")),
        message("r1", "alice", T0 + 1, Some("P")),
    ];
    let _ = t.update(Msg::Page(ticket, Ok(page(replies, 0, 2))), &mut env.ctx());
    let (s, ed) = (scrollable_tag(), text_editor_tag());
    let mut tree = Tree::new(t.view(&view_ctx(&env)).as_widget());
    type Change = dyn Fn(&mut Thread, &mut Env);
    let steps: [(&str, &Change); 3] = [
        ("scrolled up", &|t, env| {
            assert!(t.follow.hold_at(env.ws.thread("P").unwrap(), "r1"));
        }),
        ("new reply below", &|_, env| {
            env.ws
                .apply_message(message("r3", "bob", T0 + 3, Some("P")));
        }),
        ("back at the bottom", &|t, env| {
            let _ = t.update(Msg::JumpToLatest, &mut env.ctx());
        }),
    ];
    for (step, change) in steps {
        let before = crate::tree_probe::states(&tree, ed);
        change(&mut t, &mut env);
        let view = t.view(&view_ctx(&env));
        assert_kept(&mut tree, &view, s, step);
        assert_eq!(crate::tree_probe::states(&tree, ed), before, "{step}");
    }
}

/// Review: showing a reply of the thread that is already open did not
/// scroll to it, and the leftover focus jumped the view later.
#[tokio::test]
async fn reply_of_the_open_thread_is_revealed_right_away() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(4));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let first = t.ticket.unwrap();
    let replies = vec![
        message("r3", "bob", T0 + 4, Some("P")),
        message("r2", "bob", T0 + 3, Some("P")),
    ];
    let _ = t.update(Msg::Page(first, Ok(page(replies, 0, 4))), &mut env.ctx());
    assert!(t.follow.at_bottom && t.selected.is_none());
    let _ = t.focus_reply("r2", &mut env.ctx());
    assert_eq!(t.selected.as_ref().map(|(m, _)| m.as_str()), Some("r2"));
    assert!(t.focus.is_none() && !t.follow.at_bottom);
    // Not loaded yet: older pages are requested until it is there.
    let _ = t.focus_reply("r0", &mut env.ctx());
    let second = t.ticket.unwrap();
    assert_ne!(first, second, "an older page is requested");
    let older = vec![message("r1", "bob", T0 + 2, Some("P"))];
    let _ = t.update(Msg::Page(second, Ok(page(older, 2, 4))), &mut env.ctx());
    let third = t.ticket.unwrap();
    assert_ne!(second, third, "still not there: the next page");
    let older = vec![message("r0", "bob", T0 + 1, Some("P"))];
    let _ = t.update(Msg::Page(third, Ok(page(older, 3, 4))), &mut env.ctx());
    assert_eq!(t.selected.as_ref().map(|(m, _)| m.as_str()), Some("r0"));
    // A reply that is not in the (fully loaded) thread is forgotten.
    let _ = t.focus_reply("gone", &mut env.ctx());
    assert!(t.focus.is_none());
}

/// Review: a focused reply in the last screen is revealed at the
/// bottom, so no scroll report ever ended the hold and the thread stayed
/// unread with its newest reply on screen. The reveal's offset ends it.
#[tokio::test]
async fn a_focused_reply_revealed_at_the_bottom_is_read() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(3));
    let mut sub = env.ws.subscription("R1").unwrap().clone();
    sub.tunread = Some(vec!["P".into()]);
    env.ws
        .apply_subscription(rustket_core::workspace::Change::Updated, sub);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let first = t.ticket.unwrap();
    let replies = vec![
        message("r3", "bob", T0 + 3, Some("P")),
        message("r2", "bob", T0 + 2, Some("P")),
        message("r1", "bob", T0 + 1, Some("P")),
    ];
    let _ = t.update(Msg::Page(first, Ok(page(replies, 0, 3))), &mut env.ctx());
    let _ = t.focus_reply("r3", &mut env.ctx());
    t.set_visible(true);
    let _ = t.mark_read(&env.ctx());
    assert!(!t.reading && !t.follow.at_bottom, "held at the reply");
    // The reveal of an earlier focus, or one that scrolled up: still held.
    let _ = t.update(Msg::Revealed("r1".into(), 0.0), &mut env.ctx());
    let _ = t.update(Msg::Revealed("r3".into(), 300.0), &mut env.ctx());
    assert!(!t.reading && !t.follow.at_bottom);
    let _ = t.update(Msg::Revealed("r3".into(), 0.0), &mut env.ctx());
    assert!(t.follow.at_bottom);
    assert!(t.reading, "read like scrolling back to the bottom");
}

/// Review: the first page (also reloaded after a reset) marked the thread
/// read while the room was not on screen.
#[test]
fn hidden_thread_is_not_read_by_its_first_page() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut sub = env.ws.subscription("R1").unwrap().clone();
    sub.tunread = Some(vec!["P".into()]);
    env.ws
        .apply_subscription(rustket_core::workspace::Change::Updated, sub);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let first = t.ticket.unwrap();
    let replies = vec![message("r1", "bob", T0 + 1, Some("P"))];
    let _ = t.update(Msg::Page(first, Ok(page(replies, 0, 1))), &mut env.ctx());
    assert!(!t.reading, "hidden: not read");
    t.set_visible(true);
    let _ = t.mark_read(&env.ctx());
    assert!(t.reading, "read once shown");
}

#[test]
fn keep_toggle_keeps_or_removes_the_thread() {
    use rustket_core::config::ThreadsMode;
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    // Only offered while the sidebar lists kept threads.
    let a = t.update(Msg::ToggleKeep, &mut env.ctx());
    assert!(a.effects.is_empty());
    env.ws.set_thread_config(ThreadsMode::UnreadKept, []);
    let a = t.update(Msg::ToggleKeep, &mut env.ctx());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::KeepThread { rid, tmid, keep: true }] if rid == "R1" && tmid == "P"
    ));
    env.ws
        .set_thread_config(ThreadsMode::UnreadKept, [("R1", "P")]);
    let a = t.update(Msg::ToggleKeep, &mut env.ctx());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::KeepThread { keep: false, .. }]
    ));
}

/// Review: the header offered Keep in a previewed (unsubscribed) room, where
/// a kept thread is never listed; it now matches the message menu.
#[test]
fn keep_toggle_needs_a_subscription_unless_already_kept() {
    use rustket_core::config::ThreadsMode;
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    env.ws.set_thread_config(ThreadsMode::UnreadKept, []);
    let t = Thread::new("R1", "P");
    let subscribed = t.header_actions(&view_ctx(&env)).len();
    let sub = env.ws.subscription("R1").unwrap().clone();
    env.ws
        .apply_subscription(rustket_core::workspace::Change::Removed, sub);
    assert!(env.ws.subscription("R1").is_none());
    let mut t = Thread::new("R1", "P");
    assert_eq!(
        t.header_actions(&view_ctx(&env)).len(),
        subscribed - 1,
        "no keep button"
    );
    let a = t.update(Msg::ToggleKeep, &mut env.ctx());
    assert!(a.effects.is_empty(), "no keep effect");
    // A thread kept earlier can still be removed.
    env.ws
        .set_thread_config(ThreadsMode::UnreadKept, [("R1", "P")]);
    assert_eq!(t.header_actions(&view_ctx(&env)).len(), subscribed);
    let a = t.update(Msg::ToggleKeep, &mut env.ctx());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::KeepThread { keep: false, .. }]
    ));
}

/// The star button stars the parent (the thread joins Favorites); it is
/// offered once the parent is loaded and while starred threads are listed.
#[test]
fn star_toggle_stars_the_parent() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    assert!(t.parent.is_some());
    let buttons = t.header_actions(&view_ctx(&env)).len();
    let a = t.update(Msg::ToggleStar, &mut env.ctx());
    assert!(a.effects.is_empty(), "starred threads are off");
    env.ws.set_starred_threads(true);
    assert_eq!(t.header_actions(&view_ctx(&env)).len(), buttons + 1);
    let a = t.update(Msg::ToggleStar, &mut env.ctx());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::StarThread { rid, tmid, on: true }] if rid == "R1" && tmid == "P"
    ));
    env.ws.set_thread_starred("R1", "P", true);
    let a = t.update(Msg::ToggleStar, &mut env.ctx());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::StarThread { on: false, .. }]
    ));
    // Not before the parent is known.
    let mut t = Thread::new("R1", "Q");
    let a = t.update(Msg::ToggleStar, &mut env.ctx());
    assert!(a.effects.is_empty());
}

/// With a followers list the gate cut and the user not in its tail, the
/// bell follows the request last sent from the panel: a click follows, the
/// next unfollows, a failed request leaves the bell off.
#[test]
fn the_bell_unfollows_a_cut_followers_list() {
    let mut env = Env::new(None);
    let mut p = parent(1);
    p.replies = Some(vec!["u1".into(), "u2".into()]);
    p.bounded.replies_total = Some(30_000);
    env.ws.apply_message(p);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    assert!(t.parent.is_some());
    assert!(!t.following(&env.ws));
    let _ = t.update(Msg::ToggleFollow, &mut env.ctx());
    assert!(t.following(&env.ws), "a click follows");
    let _ = t.update(Msg::Followed(Ok(())), &mut env.ctx());
    assert!(t.following(&env.ws));
    let _ = t.update(Msg::ToggleFollow, &mut env.ctx());
    assert!(!t.following(&env.ws), "the next click unfollows");
    let failed = Err(crate::error::Failure::from(crate::room::no_session()));
    let _ = t.update(Msg::Followed(failed), &mut env.ctx());
    assert!(!t.following(&env.ws));
}

/// A failed follow of a cut followers list leaves the bell off.
#[test]
fn a_failed_follow_leaves_the_bell_off() {
    let mut env = Env::new(None);
    let mut p = parent(1);
    p.replies = Some(vec!["u1".into(), "u2".into()]);
    p.bounded.replies_total = Some(30_000);
    env.ws.apply_message(p);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let _ = t.update(Msg::ToggleFollow, &mut env.ctx());
    assert!(t.following(&env.ws));
    let failed = Err(crate::error::Failure::from(crate::room::no_session()));
    let _ = t.update(Msg::Followed(failed), &mut env.ctx());
    assert!(!t.following(&env.ws), "a failed follow leaves the bell off");
}

/// The flag button opens the flag block; a choice sets the thread's flag
/// (the menu closes), and only while the parent is known.
#[test]
fn flag_menu_sets_the_thread_flag() {
    use rustket_core::flags::{FlagColor, FlagEdit};
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let before = t.header_actions(&view_ctx(&env)).len();
    let _ = t.activate(&mut env.ctx());
    assert!(t.parent.is_some());
    // Star (off) is not offered: expand, follow, flag.
    assert!(t.header_actions(&view_ctx(&env)).len() > before);
    let _ = t.update(Msg::ToggleFlagMenu, &mut env.ctx());
    assert!(t.flag_menu);
    let a = t.update(Msg::Flag(Some(FlagColor::Orange)), &mut env.ctx());
    assert!(!t.flag_menu);
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::SetFlag(FlagEdit::Thread { rid, tmid, color: Some(FlagColor::Orange) })]
            if rid == "R1" && tmid == "P"
    ));
    let _ = t.update(Msg::ToggleFlagMenu, &mut env.ctx());
    let _ = t.update(Msg::CloseFlagMenu, &mut env.ctx());
    assert!(!t.flag_menu);
    // Not in a room the user is not in.
    let mut other = Thread::new("R2", "P");
    let mut ctx = env.ctx();
    ctx.rid = "R2";
    let a = other.update(Msg::Flag(None), &mut ctx);
    assert!(a.effects.is_empty());
}

/// User report: links in thread replies and room messages did not open, the
/// thread root did. The content of a scrolled list sees a translated cursor
/// while `CursorMoved` carries window coordinates, so with the list anchored
/// at the bottom one motion event between press and release (real mice send
/// one) cancelled the click; the root, at the top, was not scrolled.
#[test]
fn links_open_in_scrolled_thread_and_room() {
    use iced::{Event, Point, Size, mouse};
    use iced_runtime::user_interface::{Cache, State, UserInterface};

    struct Clip;
    impl iced::advanced::Clipboard for Clip {
        fn read(&self, _: iced::advanced::clipboard::Kind) -> Option<String> {
            None
        }
        fn write(&mut self, _: iced::advanced::clipboard::Kind, _: String) {}
    }

    /// A window: the view rebuilt from the cache for every event.
    struct Window<'v, M> {
        view: Box<dyn Fn() -> Element<'v, M> + 'v>,
        cache: Option<Cache>,
        renderer: iced::Renderer,
        size: Size,
        cursor: Point,
        interaction: mouse::Interaction,
        msgs: Vec<M>,
        last_click: Option<(Point, std::time::Instant)>,
    }

    impl<'v, M: std::fmt::Debug> Window<'v, M> {
        fn new(size: Size, view: impl Fn() -> Element<'v, M> + 'v) -> Self {
            let mut w = Self {
                view: Box::new(view),
                cache: Some(Cache::default()),
                renderer: iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                    rustket_ui::theme::font_regular(),
                    iced::Pixels(rustket_ui::theme::TEXT_BODY),
                )),
                size,
                cursor: Point::new(-100.0, -100.0),
                interaction: mouse::Interaction::None,
                msgs: Vec::new(),
                last_click: None,
            };
            w.events(&[]);
            w
        }

        fn events(&mut self, events: &[Event]) {
            let cache = self.cache.take().unwrap_or_default();
            let mut ui = UserInterface::build((self.view)(), self.size, cache, &mut self.renderer);
            let (state, _) = ui.update(
                events,
                mouse::Cursor::Available(self.cursor),
                &mut self.renderer,
                &mut Clip,
                &mut self.msgs,
            );
            if let State::Updated {
                mouse_interaction, ..
            } = state
            {
                self.interaction = mouse_interaction;
            }
            self.cache = Some(ui.into_cache());
        }

        fn move_to(&mut self, p: Point) {
            self.cursor = p;
            self.events(&[Event::Mouse(mouse::Event::CursorMoved { position: p })]);
        }

        /// Press, move 1 px, release: the messages published, as text.
        fn click(&mut self, at: Point) -> String {
            // Not a double click (iced: within 6 px and 300 ms).
            if let Some((p, t)) = self.last_click
                && p.distance(at) < 8.0
            {
                let wait = std::time::Duration::from_millis(350);
                std::thread::sleep(wait.saturating_sub(t.elapsed()));
            }
            self.last_click = Some((at, std::time::Instant::now()));
            self.msgs.clear();
            self.move_to(at);
            self.events(&[Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))]);
            self.move_to(Point::new(at.x + 1.0, at.y));
            self.events(&[Event::Mouse(mouse::Event::ButtonReleased(
                mouse::Button::Left,
            ))]);
            format!("{:?}", std::mem::take(&mut self.msgs))
        }

        /// Scans the window (rows in `ys` order) for a pointer that a
        /// click turns into `OpenUrl(url)`. Links start after the avatar
        /// and the author; the right end is left to the hover toolbar.
        fn opens(&mut self, ys: impl Iterator<Item = u32>, url: &str) -> bool {
            let link = rustket_core::links::Link::beside_its_host(url);
            let want = format!("OpenUrl({link:?})");
            for y in ys.step_by(4) {
                let mut x = 100.0;
                while x < 260.0 {
                    let p = Point::new(x, y as f32);
                    self.move_to(p);
                    if self.interaction == mouse::Interaction::Pointer {
                        let q = Point::new(x + 4.0, p.y);
                        self.move_to(q);
                        if self.interaction == mouse::Interaction::Pointer
                            && self.click(q).contains(&want)
                        {
                            return true;
                        }
                    }
                    x += 8.0;
                }
            }
            false
        }
    }

    fn with_link(id: &str, uid: &str, ms: i64, tmid: Option<&str>) -> RcMessage {
        let mut m = message(id, uid, ms, tmid);
        m.msg = format!("{id} see https://example.com/{id} now");
        m
    }

    let mut env = Env::new(None);
    let mut p = with_link("P", "bob", T0, None);
    p.tcount = Some(30);
    env.ws.apply_message(p);
    for i in 0..30i64 {
        let uid = if i % 2 == 0 { "bob" } else { "alice" };
        env.ws
            .apply_message(with_link(&format!("m{i:02}"), uid, T0 + 100 + i, None));
    }
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let ticket = t.ticket.unwrap();
    let items = (0..30i64)
        .rev()
        .map(|i| {
            let uid = if i % 2 == 0 { "alice" } else { "carol" };
            with_link(&format!("r{i:02}"), uid, T0 + 1 + i, Some("P"))
        })
        .collect();
    let _ = t.update(Msg::Page(ticket, Ok(page(items, 0, 30))), &mut env.ctx());

    let ctx = view_ctx(&env);
    let t = &t;
    let mut w = Window::new(Size::new(420.0, 700.0), move || t.view(&ctx));
    assert!(
        w.opens((0..700).rev(), "https://example.com/r29"),
        "the last reply opens its link"
    );
    // Scrolled to the top: the root still opens.
    w.move_to(Point::new(200.0, 300.0));
    for _ in 0..40 {
        w.events(&[Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: 10.0 },
        })]);
    }
    assert!(
        w.opens(0..700, "https://example.com/P"),
        "the root opens its link"
    );

    let tl = crate::room::timeline::Timeline::new("R1");
    let ctx = view_ctx(&env);
    let tl = &tl;
    let mut w = Window::new(Size::new(800.0, 700.0), move || tl.view(&ctx));
    assert!(
        w.opens((0..700).rev(), "https://example.com/m29"),
        "the last room message opens its link"
    );
}

/// User report: the "…" menu of a message vanished on the first mouse move
/// when it opened upward (the last replies) and blinked when it opened
/// downward (the root). Over the menu card iced gives the row no cursor, so
/// the row lost its hover and with it the toolbar's overlays. Driven like
/// iced_winit: one interface lives until a message is published, every
/// input is followed by redraw frames while they are requested.
#[test]
fn message_menu_stays_open_under_the_pointer() {
    use iced::{Event, Point, Size, mouse, window};
    use iced_runtime::user_interface::{Cache, State, UserInterface};

    const MAX_FRAMES: usize = 8;

    struct Clip;
    impl iced::advanced::Clipboard for Clip {
        fn read(&self, _: iced::advanced::clipboard::Kind) -> Option<String> {
            None
        }
        fn write(&mut self, _: iced::advanced::clipboard::Kind, _: String) {}
    }

    /// A window with a persistent interface; published messages are
    /// collected, the caller applies them and rebuilds.
    struct Driver<'a> {
        ui: UserInterface<'a, Msg, iced::Theme, iced::Renderer>,
        renderer: iced::Renderer,
        cursor: Point,
        interaction: mouse::Interaction,
        msgs: Vec<Msg>,
        /// Inputs whose redraw frames did not settle.
        loops: usize,
    }

    impl<'a> Driver<'a> {
        fn new(view: Element<'a, Msg>, cache: Cache, cursor: Point) -> Self {
            let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                iced::Pixels(rustket_ui::theme::TEXT_BODY),
            ));
            let ui = UserInterface::build(view, Size::new(420.0, 700.0), cache, &mut renderer);
            let mut d = Self {
                ui,
                renderer,
                cursor,
                interaction: mouse::Interaction::None,
                msgs: Vec::new(),
                loops: 0,
            };
            d.settle();
            d
        }

        fn into_cache(self) -> Cache {
            self.ui.into_cache()
        }

        /// One `update`: whether a redraw is due.
        fn update(&mut self, events: &[Event]) -> bool {
            let before = self.msgs.len();
            let (state, _) = self.ui.update(
                events,
                mouse::Cursor::Available(self.cursor),
                &mut self.renderer,
                &mut Clip,
                &mut self.msgs,
            );
            match state {
                State::Updated {
                    mouse_interaction,
                    redraw_request,
                    ..
                } => {
                    self.interaction = mouse_interaction;
                    redraw_request != window::RedrawRequest::Wait || self.msgs.len() > before
                }
                State::Outdated => true,
            }
        }

        /// Redraw frames while requested (a published message stops them:
        /// the app would rebuild).
        fn settle(&mut self) {
            let theme = rustket_ui::theme(rustket_ui::Mode::Light);
            for _ in 0..MAX_FRAMES {
                let more = self.update(&[Event::Window(window::Event::RedrawRequested(
                    std::time::Instant::now(),
                ))]);
                self.ui.draw(
                    &mut self.renderer,
                    &theme,
                    &iced::advanced::renderer::Style {
                        text_color: iced::Color::BLACK,
                    },
                    mouse::Cursor::Available(self.cursor),
                );
                if !more || !self.msgs.is_empty() {
                    return;
                }
            }
            self.loops += 1;
        }

        fn input(&mut self, events: &[Event]) {
            if self.update(events) && self.msgs.is_empty() {
                self.settle();
            }
        }

        fn move_to(&mut self, p: Point) {
            self.cursor = p;
            self.input(&[Event::Mouse(mouse::Event::CursorMoved { position: p })]);
        }

        fn click(&mut self) -> Vec<Msg> {
            self.input(&[Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))]);
            self.input(&[Event::Mouse(mouse::Event::ButtonReleased(
                mouse::Button::Left,
            ))]);
            std::mem::take(&mut self.msgs)
        }

        /// Hovers rows in `ys` order and clicks the rightmost pointer of the
        /// row's toolbar until a click opens a message menu: its id and the
        /// trigger point. Other clicks are dropped.
        fn open_menu(&mut self, ys: impl Iterator<Item = u32>) -> Option<(String, Point)> {
            for y in ys.step_by(4) {
                self.move_to(Point::new(200.0, y as f32));
                let mut x = 416.0;
                while x > 250.0 {
                    let p = Point::new(x, y as f32);
                    self.move_to(p);
                    if self.interaction == mouse::Interaction::Pointer {
                        if let [Msg::Item(ItemMsg::Menu(Some(mid)))] = self.click().as_slice() {
                            return Some((mid.clone(), p));
                        }
                        break;
                    }
                    x -= 2.0;
                }
            }
            None
        }
    }

    let mut env = Env::new(None);
    env.ws.apply_message(parent(30));
    for i in 0..30i64 {
        let uid = if i % 2 == 0 { "bob" } else { "alice" };
        env.ws
            .apply_message(message(&format!("m{i:02}"), uid, T0 + 100 + i, None));
    }
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let ticket = t.ticket.unwrap();
    let items = (0..30i64)
        .rev()
        .map(|i| {
            let uid = if i % 2 == 0 { "alice" } else { "carol" };
            message(&format!("r{i:02}"), uid, T0 + 1 + i, Some("P"))
        })
        .collect();
    let _ = t.update(Msg::Page(ticket, Ok(page(items, 0, 30))), &mut env.ctx());

    // The last reply, at the bottom: its menu flips up.
    let ctx = view_ctx(&env);
    let mut d = Driver::new(t.view(&ctx), Cache::default(), Point::new(-100.0, -100.0));
    let (mid, at) = d.open_menu((0..700).rev()).expect("a reply menu opens");
    assert_eq!(mid, "r29");
    let cache = d.into_cache();
    let _ = t.update(Msg::Item(ItemMsg::Menu(Some(mid))), &mut env.ctx());
    let ctx = view_ctx(&env);
    let mut d = Driver::new(t.view(&ctx), cache, at);
    // The card is clamped to the narrow window: walk left of the trigger.
    let x = at.x - 40.0;
    let mut y = at.y;
    while y > at.y - 60.0 {
        y -= 3.0;
        d.move_to(Point::new(x, y));
    }
    assert_ne!(
        d.interaction,
        mouse::Interaction::None,
        "over the menu card"
    );
    let clicked = d.click();
    assert!(
        matches!(clicked.as_slice(), [Msg::Item(ItemMsg::Act(m, _))] if m == "r29"),
        "a click on the upward menu: {clicked:?}"
    );
    assert_eq!(d.loops, 0, "the frames settle");
    let cache = d.into_cache();
    for m in clicked {
        let _ = t.update(m, &mut env.ctx());
    }

    // Scrolled to the top: the root's menu opens down over its own row.
    let ctx = view_ctx(&env);
    let mut d = Driver::new(t.view(&ctx), cache, Point::new(200.0, 300.0));
    for _ in 0..40 {
        d.input(&[Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: 10.0 },
        })]);
    }
    d.msgs.clear();
    let (mid, at) = d.open_menu(0..700).expect("the root menu opens");
    assert_eq!(mid, "P");
    let cache = d.into_cache();
    let _ = t.update(Msg::Item(ItemMsg::Menu(Some(mid))), &mut env.ctx());
    let ctx = view_ctx(&env);
    let mut d = Driver::new(t.view(&ctx), cache, at);
    // The card is clamped to the narrow window: walk left of the trigger.
    let x = at.x - 40.0;
    let mut y = at.y;
    while y < at.y + 60.0 {
        y += 3.0;
        d.move_to(Point::new(x, y));
        assert_eq!(d.loops, 0, "the frames settle at y {y}");
    }
    assert_ne!(
        d.interaction,
        mouse::Interaction::None,
        "over the menu card"
    );
    let clicked = d.click();
    assert!(
        matches!(clicked.as_slice(), [Msg::Item(ItemMsg::Act(m, _))] if m == "P"),
        "a click on the downward menu: {clicked:?}"
    );
}

/// The title of a thread whose parent quotes a message is the parent's
/// text, without the quote's link.
#[test]
fn the_title_leaves_quote_links_out() {
    let mut env = Env::new(None);
    let mut p = parent(1);
    p.msg = "[ ](https://chat.example.com/channel/x?msg=abc) agreed".into();
    env.ws.apply_message(p);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    assert_eq!(t.title(), "agreed");
}

/// The header title reads a bounded prefix of the parent and shows the
/// same excerpt as before: 80 characters, whitespace runs as one space.
#[test]
fn the_title_is_an_excerpt_of_a_bounded_prefix() {
    let mut env = Env::new(None);
    let mut p = parent(1);
    p.msg = "word\n  ".repeat(50_000);
    env.ws.apply_message(p);
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let expected = format!(
        "{}…",
        "word ".repeat(16).chars().take(80).collect::<String>()
    );
    assert_eq!(t.title(), expected);
}

/// The page of a thread that is loaded again fails: it is asked again after
/// a while, at once by nobody, and only with a connection: without one
/// nothing waits, the next one asks.
#[test]
fn a_failed_page_of_a_thread_loaded_again_is_asked_again() {
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut t = Thread::new("R1", "P");
    let _ = t.activate(&mut env.ctx());
    let replies = || page(vec![message("r1", "bob", T0 + 1, Some("P"))], 0, 1);
    let _ = t.update(Msg::Page(t.ticket.unwrap(), Ok(replies())), &mut env.ctx());
    env.ws.reset_room_timelines("R1");
    let changes = env.ws.take_changes();
    let _ = t.on_changes(&changes, &mut env.ctx());
    let ticket = t.ticket.unwrap();
    let waits = t.update(Msg::Page(ticket, Err("busy".into())), &mut env.ctx());
    assert_eq!(waits.task.units(), 1);
    let failed = env.ws.thread("P").unwrap().failed_first_page().unwrap();
    let loading = |env: &Env| env.ws.thread("P").unwrap().pagination.loading_before;
    assert!(!loading(&env));
    env.ws.apply_connection(ConnectionState::Disconnected);
    let waits = t.update(Msg::FirstPageAgain(failed), &mut env.ctx());
    assert_eq!(waits.task.units(), 0, "waits on");
    assert!(!loading(&env));
    env.ws.apply_connection(ConnectionState::Connected);
    let _ = t.on_reconnect(&mut env.ctx());
    assert!(loading(&env));
    let _ = t.update(
        Msg::Page(t.ticket.unwrap(), Err("busy".into())),
        &mut env.ctx(),
    );
    let failed = env.ws.thread("P").unwrap().failed_first_page().unwrap();
    let _ = t.update(Msg::FirstPageAgain(failed), &mut env.ctx());
    assert!(loading(&env));
    let _ = t.update(
        Msg::Page(t.ticket.unwrap(), Err("busy".into())),
        &mut env.ctx(),
    );
    let _ = t.update(Msg::FirstPageAgain(failed), &mut env.ctx());
    assert!(!loading(&env), "an earlier failure's wait");
    let _ = t.update(Msg::Retry, &mut env.ctx());
    let _ = t.update(Msg::Page(t.ticket.unwrap(), Ok(replies())), &mut env.ctx());
    let _ = t.on_reconnect(&mut env.ctx());
    assert!(!loading(&env), "nothing is missing");
}

/// The panel asks on the next connection for the page that its open thread
/// misses.
#[test]
fn the_next_connection_asks_for_a_threads_failed_page() {
    use crate::room::panel::Body;
    let mut env = Env::new(None);
    env.ws.apply_message(parent(1));
    let mut p = Panel::new("R1");
    p.open(Kind::Thread("P".into()));
    p.pending = None;
    let Some(Body::Thread(t)) = &mut p.body else {
        panic!("a thread is open");
    };
    let _ = t.activate(&mut env.ctx());
    let replies = page(vec![message("r1", "bob", T0 + 1, Some("P"))], 0, 1);
    let _ = t.update(Msg::Page(t.ticket.unwrap(), Ok(replies)), &mut env.ctx());
    env.ws.reset_room_timelines("R1");
    let changes = env.ws.take_changes();
    let _ = t.on_changes(&changes, &mut env.ctx());
    let _ = t.update(
        Msg::Page(t.ticket.unwrap(), Err("busy".into())),
        &mut env.ctx(),
    );
    let loading = |env: &Env| env.ws.thread("P").unwrap().pagination.loading_before;
    assert!(!loading(&env));
    let _ = p.on_reconnect(&mut env.ctx());
    assert!(loading(&env));
}

/// Hidden replies (`n` system messages from `from` on, newest last).
fn hidden(from: i64, n: i64) -> Vec<RcMessage> {
    (from..from + n)
        .map(|i| {
            let mut m = message(&format!("h{i}"), "bob", T0 + i, Some("P"));
            m.t = Some("uj".into());
            m
        })
        .collect()
}

fn hide_joins(env: &mut Env) {
    env.ws.apply_setting(
        rustket_core::workspace::Change::Updated,
        Setting {
            id: "Hide_System_Messages".into(),
            value: json!(["uj"]),
            ..Default::default()
        },
    );
}

/// Draws `t` and lets it have what it asks for by itself, page after page of
/// `pages`, until nothing more is on its way; how many it asked for.
fn drawn_with(env: &mut Env, t: &mut Thread, pages: &[Vec<RcMessage>]) -> usize {
    use iced::{Event, Size, mouse, window};
    use iced_runtime::user_interface::{Cache, UserInterface};
    let total = pages.iter().map(Vec::len).sum::<usize>() as u64;
    let mut renderer = crate::tree_probe::renderer();
    let mut cache = Cache::default();
    let (mut asked, mut idle) = (0, 0);
    // A frame without a message or an answer changes nothing in the next.
    while idle < 3 {
        idle += 1;
        let mut told = Vec::new();
        {
            let ctx = view_ctx(env);
            let size = Size::new(420.0, 700.0);
            let mut ui = UserInterface::build(t.view(&ctx), size, cache, &mut renderer);
            let frame = Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
            let clipboard = &mut iced::advanced::clipboard::Null;
            let cursor = mouse::Cursor::Unavailable;
            let _ = ui.update(&[frame], cursor, &mut renderer, clipboard, &mut told);
            cache = ui.into_cache();
        }
        for m in told {
            idle = 0;
            let _ = t.update(m, &mut env.ctx());
        }
        if env.ws.thread("P").unwrap().pagination.loading_before {
            idle = 0;
            // An older page repeats the last loaded replies.
            let before = pages[..asked].concat();
            let again = pages[..asked].last().map_or(0, |p| 3.min(p.len() / 2));
            let offset = before.len() - again;
            let items = [&before[offset..], &pages[asked]].concat();
            let answer = page(items, offset as u64, total);
            asked += 1;
            let _ = t.update(Msg::Page(t.ticket.unwrap(), Ok(answer)), &mut env.ctx());
        }
    }
    asked
}

/// Pages of hidden replies only show nothing: the panel, whose top is in
/// sight then, goes on to the replies it shows.
#[test]
fn pages_of_hidden_replies_lead_to_the_shown_ones() {
    let shown = || {
        (0..50)
            .map(|i| message(&format!("r{i}"), "bob", T0 + 1 + i, Some("P")))
            .collect::<Vec<_>>()
    };
    let few = vec![message("late", "bob", T0 + 900, Some("P"))];
    let (a, b) = (hidden(200, 50), hidden(150, 50));
    for (what, live, pages, want) in [
        (
            "from the first on",
            false,
            vec![a.clone(), b.clone(), shown(), shown()],
            3,
        ),
        (
            "under a live reply",
            true,
            vec![a.clone(), b.clone(), shown(), shown()],
            3,
        ),
        (
            "under a short page",
            false,
            vec![few, a, b, shown(), shown()],
            4,
        ),
    ] {
        let mut env = Env::new(None);
        hide_joins(&mut env);
        let total = pages.iter().map(Vec::len).sum::<usize>() as u64;
        env.ws.apply_message(parent(total));
        let mut t = Thread::new("R1", "P");
        let _ = t.activate(&mut env.ctx());
        if live {
            env.ws
                .apply_message(message("live", "bob", T0 + 1_000, Some("P")));
        }
        assert_eq!(drawn_with(&mut env, &mut t, &pages), want, "{what}");
        assert!(env.ws.thread("P").unwrap().get("r49").is_some(), "{what}");
    }
}

/// A first page that was refused is asked again on the next connection, also
/// when nothing or only a live reply stands in its place.
#[test]
fn a_refused_first_page_is_asked_on_the_next_connection() {
    for live in [false, true] {
        let mut env = Env::new(None);
        env.ws.apply_message(parent(1));
        let mut t = Thread::new("R1", "P");
        let _ = t.activate(&mut env.ctx());
        let _ = t.update(
            Msg::Page(t.ticket.unwrap(), Err("busy".into())),
            &mut env.ctx(),
        );
        if live {
            env.ws
                .apply_message(message("r1", "bob", T0 + 1, Some("P")));
        }
        let loading = |env: &Env| env.ws.thread("P").unwrap().pagination.loading_before;
        assert!(!loading(&env));
        let _ = t.on_reconnect(&mut env.ctx());
        assert!(loading(&env), "live {live}");
    }
}
