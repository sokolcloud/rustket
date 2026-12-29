#![allow(clippy::unwrap_used)]

use iced::keyboard::{self, Key, Modifiers, key};
use iced::widget::text_editor::{Action as EditorAction, Binding, Edit, KeyPress, Status};
use rocketchat::models::{
    Message as RcMessage, Room, RoomType, SlashCommand, Subscription as Sub, User, UserRef,
};
use rocketchat::{RcDate, ServerUrl};
use rustket_core::config::UiPrefs;
use rustket_core::e2e::memory::Why;
use rustket_core::sync::InitialData;
use rustket_core::timeline::DeliveryState;
use rustket_core::{ServerId, Workspace};

use super::*;
use crate::error::Failure;
use crate::images::Images;

struct Env {
    sid: ServerId,
    server: ServerUrl,
    ws: Workspace,
    images: Images,
    prefs: UiPrefs,
}

impl Env {
    fn new(sid: &str) -> Self {
        let mut ws = Workspace::new();
        ws.apply_initial(InitialData {
            me: User {
                id: "me".into(),
                username: Some("me".into()),
                roles: Some(vec!["user".into()]),
                ..Default::default()
            },
            subscriptions: vec![sub("R1", "general", RoomType::Channel)],
            rooms: vec![
                room("R1", "general", RoomType::Channel),
                room("R2", "random", RoomType::Channel),
            ],
            next_since: RcDate::from_millis(1),
            ..Default::default()
        });
        ws.open_room("R1");
        ws.set_scheduled_storage(true);
        Self {
            sid: ServerId(sid.into()),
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

fn sub(rid: &str, name: &str, t: RoomType) -> Sub {
    Sub {
        id: format!("sub-{rid}"),
        rid: rid.into(),
        name: name.into(),
        t,
        u: UserRef {
            id: "me".into(),
            username: Some("me".into()),
            name: None,
        },
        open: true,
        ..Default::default()
    }
}

fn room(rid: &str, name: &str, t: RoomType) -> Room {
    Room {
        id: rid.into(),
        t,
        name: Some(name.into()),
        ..Default::default()
    }
}

fn msg(id: &str, uid: &str, text: &str) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "R1".into(),
        msg: text.into(),
        ts: Some(RcDate::now()),
        updated_at: Some(RcDate::now()),
        u: UserRef {
            id: uid.into(),
            username: Some(uid.into()),
            name: None,
        },
        ..Default::default()
    }
}

/// Runs a task to completion and returns the messages it produced.
fn outputs<M: Send + 'static>(task: Task<M>) -> Vec<M> {
    use futures::StreamExt;
    let Some(stream) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(
        stream
            .filter_map(|a| async move {
                match a {
                    iced_runtime::Action::Output(m) => Some(m),
                    _ => None,
                }
            })
            .collect::<Vec<_>>(),
    )
}

fn names(ms: &[Message]) -> Vec<String> {
    ms.iter()
        .map(|m| {
            let s = format!("{m:?}");
            s.split(['(', ' ']).next().unwrap_or_default().to_owned()
        })
        .collect()
}

/// The request that saves an edit of `R1` (thread `tmid`) now, and its message.
fn save_in(env: &Env, tmid: Option<&str>) -> Option<(u64, Box<RcMessage>)> {
    let mut kept = env.ws.kept_edits_of("R1", tmid);
    kept.find_map(|k| Some((k.saving?, k.message.clone())))
}

/// The server takes the edit being saved in the room.
fn saved(c: &mut Composer, env: &mut Env) {
    let (number, m) = save_in(env, None).expect("being saved");
    let _ = c.update(Message::Updated(number, Ok(m)), &mut env.ctx());
    assert!(save_in(env, None).is_none());
}

/// ... and here it does not.
fn not_saved(c: &mut Composer, env: &mut Env, tmid: Option<&str>) -> Action<Message> {
    let (number, _) = save_in(env, tmid).expect("being saved");
    let no = Err(Failure::from(rocketchat::Error::Timeout("test")));
    c.update(Message::Updated(number, no), &mut env.ctx())
}

fn type_text(c: &mut Composer, env: &mut Env, s: &str) {
    for ch in s.chars() {
        let edit = if ch == '\n' {
            Edit::Enter
        } else {
            Edit::Insert(ch)
        };
        let _ = c.update(Message::Editor(EditorAction::Edit(edit)), &mut env.ctx());
    }
}

fn press(key: Key, modifiers: Modifiers, k: Keys) -> Option<Binding<Message>> {
    key_binding(
        KeyPress {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            modifiers,
            text: None,
            status: Status::Focused { is_hovered: false },
        },
        k,
    )
}

fn custom(b: Option<Binding<Message>>) -> Option<String> {
    match b {
        Some(Binding::Custom(m)) => Some(format!("{m:?}")),
        _ => None,
    }
}

#[test]
fn enter_sends_shift_enter_breaks_the_line() {
    let k = Keys::default();
    let enter = Key::Named(key::Named::Enter);
    assert_eq!(
        custom(press(enter.clone(), Modifiers::empty(), k)).as_deref(),
        Some("Send")
    );
    assert!(matches!(
        press(enter.clone(), Modifiers::SHIFT, k),
        Some(Binding::Enter)
    ));
    let popup = Keys { popup: true, ..k };
    assert_eq!(
        custom(press(enter, Modifiers::empty(), popup)).as_deref(),
        Some("AcConfirm")
    );
    assert_eq!(
        custom(press(
            Key::Named(key::Named::Tab),
            Modifiers::empty(),
            popup
        ))
        .as_deref(),
        Some("AcConfirm")
    );
    assert_eq!(
        custom(press(
            Key::Named(key::Named::ArrowDown),
            Modifiers::empty(),
            popup
        ))
        .as_deref(),
        Some("AcMove(1)")
    );
}

#[test]
fn up_edits_last_only_when_empty_and_escape_cancels() {
    let up = Key::Named(key::Named::ArrowUp);
    let empty = Keys {
        empty: true,
        ..Keys::default()
    };
    assert_eq!(
        custom(press(up.clone(), Modifiers::empty(), empty)).as_deref(),
        Some("EditLast")
    );
    assert!(matches!(
        press(up, Modifiers::empty(), Keys::default()),
        Some(Binding::Move(_))
    ));
    let esc = Key::Named(key::Named::Escape);
    // Nothing to cancel: a captured unfocus (the right panel stays open).
    assert_eq!(
        custom(press(esc.clone(), Modifiers::empty(), Keys::default())).as_deref(),
        Some("Leave")
    );
    let editing = Keys {
        cancellable: true,
        ..Keys::default()
    };
    assert_eq!(
        custom(press(esc, Modifiers::empty(), editing)).as_deref(),
        Some("Cancel")
    );
}

#[test]
fn ctrl_v_checks_for_files_and_images_before_pasting_text() {
    let b = press(
        Key::Character("v".into()),
        Modifiers::COMMAND,
        Keys::default(),
    );
    assert!(matches!(b, Some(Binding::Custom(Message::PasteCheck))));
    assert_eq!(
        custom(press(
            Key::Character("b".into()),
            Modifiers::COMMAND,
            Keys::default()
        ))
        .as_deref(),
        Some("Format(Bold)")
    );
}

#[test]
fn unfocused_editor_has_no_bindings() {
    let b = key_binding(
        KeyPress {
            key: Key::Named(key::Named::Enter),
            modified_key: Key::Named(key::Named::Enter),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            modifiers: Modifiers::empty(),
            text: None,
            status: Status::Active,
        },
        Keys::default(),
    );
    assert!(b.is_none());
}

#[test]
fn send_goes_through_the_outbox_and_retry() {
    let mut env = Env::new("t-send");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "hello\nworld  ");
    assert_eq!(c.text(), "hello\nworld  ");
    let _ = c.update(Message::Send, &mut env.ctx());
    assert_eq!(c.text(), "");
    let pending = env.ws.pending_messages("R1");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].message.msg, "hello\nworld");
    let id = pending[0].message.id.clone();
    assert!(pending[0].is_waiting(), "no session to send it with");
    assert!(env.ws.timeline("R1").unwrap().contains(&id));

    // A lost connection leaves it to the queue, which looks it up first.
    let err = Failure::from(rocketchat::Error::Timeout("chat.sendMessage"));
    let _ = c.update(Message::Sent(id.clone(), Err(err)), &mut env.ctx());
    assert!(env.ws.pending_messages("R1")[0].is_waiting());
    assert!(env.ws.take_send_notes().unanswered.contains(&id));

    // A proxy's page and an answer nobody can read leave it to the user, but
    // not known to be missing on the server: a retry looks it up first.
    for e in [
        rocketchat::Error::Status {
            status: 404,
            body: String::new(),
        },
        rocketchat::Error::Protocol("boom".into()),
        rocketchat::Error::Tls("alert".into()),
    ] {
        let _ = c.update(Message::Sent(id.clone(), Err(e.into())), &mut env.ctx());
        assert!(env.ws.pending_messages("R1")[0].is_unsent());
        assert!(env.ws.take_send_notes().unanswered.contains(&id));
    }

    // A refusal marks it failed; retry hands it to the queue; the server echo
    // confirms it.
    let err = Failure::from(rocketchat::Error::Api {
        status: 400,
        error: Some("error-not-allowed".into()),
        error_type: None,
        message: None,
        details: None,
    });
    let _ = c.update(Message::Sent(id.clone(), Err(err)), &mut env.ctx());
    assert!(env.ws.pending_messages("R1")[0].is_unsent());
    assert!(env.ws.take_send_notes().unanswered.is_empty());
    let _ = c.intent(ComposeIntent::Retry(id.clone()), &mut env.ctx());
    assert!(env.ws.pending_messages("R1")[0].is_waiting());
    assert!(env.ws.take_send_notes().now.contains_key(&id));
    let mut echo = msg(&id, "me", "hello\nworld");
    echo.updated_at = Some(RcDate::now());
    let _ = c.update(
        Message::Sent(id.clone(), Ok(Box::new(echo))),
        &mut env.ctx(),
    );
    assert!(env.ws.pending_messages("R1").is_empty());
    assert!(
        !env.ws
            .timeline("R1")
            .unwrap()
            .get(&id)
            .unwrap()
            .is_pending()
    );
}

#[test]
fn discard_removes_a_failed_message_and_blank_text_is_not_sent() {
    let mut env = Env::new("t-discard");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "   ");
    let _ = c.update(Message::Send, &mut env.ctx());
    assert!(env.ws.pending_messages("R1").is_empty());
    type_text(&mut c, &mut env, "x");
    let _ = c.update(Message::Send, &mut env.ctx());
    let id = env.ws.pending_messages("R1")[0].message.id.clone();
    let _ = c.intent(ComposeIntent::Discard(id), &mut env.ctx());
    assert!(env.ws.pending_messages("R1").is_empty());
}

#[test]
fn too_long_message_is_kept() {
    let mut env = Env::new("t-long");
    env.ws.apply_setting(
        rustket_core::Change::Updated,
        rocketchat::models::Setting {
            id: "Message_MaxAllowedSize".into(),
            value: serde_json::json!(3),
            ..Default::default()
        },
    );
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "abcd");
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::Toast(BannerKind::Error, _, _)]
    ));
    assert_eq!(c.text(), "abcd");
    assert!(env.ws.pending_messages("R1").is_empty());
}

/// Escape with nothing to cancel: an empty thread composer closes the
/// thread (like the web); one holding a draft, or the room composer, only
/// gives up the focus.
#[test]
fn escape_closes_only_an_empty_thread() {
    let mut env = Env::new("t-leave");
    env.ws.open_thread("R1", "T1");
    let mut c = Composer::for_thread("R1", "T1");
    let a = c.update(Message::Leave, &mut env.ctx());
    assert!(matches!(a.effects.as_slice(), [Effect::ClosePanel]));
    type_text(&mut c, &mut env, "draft");
    let a = c.update(Message::Leave, &mut env.ctx());
    assert!(a.effects.is_empty());
    let mut room = Composer::new("R1");
    let a = room.update(Message::Leave, &mut env.ctx());
    assert!(a.effects.is_empty());
}

#[test]
fn thread_composer_sends_with_tmid() {
    let mut env = Env::new("t-thread");
    env.ws.open_thread("R1", "T1");
    let mut c = Composer::for_thread("R1", "T1");
    type_text(&mut c, &mut env, "reply");
    let _ = c.update(Message::Send, &mut env.ctx());
    let p = env.ws.pending_messages("R1");
    assert_eq!(p[0].message.tmid.as_deref(), Some("T1"));
}

#[test]
fn room_autocomplete_inserts_the_name() {
    let mut env = Env::new("t-rooms");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "see #ran");
    let items = c.popup_items().to_vec();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].replacement(), "#random");
    let _ = c.update(Message::AcConfirm, &mut env.ctx());
    assert_eq!(c.text(), "see #random ");
    assert!(c.popup_items().is_empty());
}

#[test]
fn emoji_autocomplete_and_escape_closes_the_popup() {
    let mut env = Env::new("t-emoji");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, ":thumbsu");
    assert!(!c.popup_items().is_empty());
    let _ = c.update(Message::Cancel, &mut env.ctx());
    assert!(c.popup_items().is_empty());
    type_text(&mut c, &mut env, "p");
    let _ = c.update(Message::AcSelect(0), &mut env.ctx());
    assert_eq!(c.text(), ":thumbsup: ");
    // One character is too short for emoji completion.
    type_text(&mut c, &mut env, ":t");
    assert!(c.popup_items().is_empty());
}

#[test]
fn user_autocomplete_uses_cached_members_and_drops_stale_results() {
    let mut env = Env::new("t-users");
    store_members(
        &env.sid,
        "R1",
        vec![
            UserSummary {
                id: "u1".into(),
                username: Some("alice".into()),
                name: Some("Alice".into()),
                ..Default::default()
            },
            UserSummary {
                id: "u2".into(),
                username: Some("bob".into()),
                ..Default::default()
            },
        ],
    );
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "@a");
    let names: Vec<String> = c.popup_items().iter().map(Item::replacement).collect();
    assert_eq!(names, ["@alice"]);
    let seq_a = c.popup.as_ref().unwrap().seq;
    type_text(&mut c, &mut env, "l");
    // A response for the older "@a" query is ignored.
    let stale = vec![UserSummary {
        id: "u3".into(),
        username: Some("alfred".into()),
        ..Default::default()
    }];
    let _ = c.update(Message::AcUsers(seq_a, Ok(stale.clone())), &mut env.ctx());
    assert_eq!(c.popup_items().len(), 1);
    let seq = c.popup.as_ref().unwrap().seq;
    let _ = c.update(Message::AcUsers(seq, Ok(stale)), &mut env.ctx());
    let names: Vec<String> = c.popup_items().iter().map(Item::replacement).collect();
    assert_eq!(names, ["@alice", "@alfred"]);
    let _ = c.update(Message::AcMove(1), &mut env.ctx());
    let _ = c.update(Message::AcConfirm, &mut env.ctx());
    assert_eq!(c.text(), "@alfred ");
}

/// Unknown commands are not posted unless the server allows it
/// (`Message_AllowUnrecognizedSlashCommand`, default off, like the web).
#[test]
fn slash_commands_run_known_and_refuse_unknown() {
    let mut env = Env::new("t-slash");
    store_commands(
        &env.sid,
        vec![SlashCommand {
            command: "leave".into(),
            ..Default::default()
        }],
    );
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "/lea");
    assert_eq!(c.popup_items()[0].replacement(), "/leave");
    let _ = c.update(Message::AcConfirm, &mut env.ctx());
    assert_eq!(c.text(), "/leave ");
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(
        env.ws.pending_messages("R1").is_empty(),
        "commands are not messages"
    );
    assert_eq!(c.text(), "");
    // `commands.run` is handed to the UIKit controller (app level).
    assert!(runs_command(&a.effects, "leave"));
    type_text(&mut c, &mut env, "/remnd me about card 4111");
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(env.ws.pending_messages("R1").is_empty(), "not posted");
    assert_eq!(c.text(), "/remnd me about card 4111", "kept for a fix");
    assert!(
        a.effects
            .iter()
            .any(|e| matches!(e, Effect::Toast(_, title, _) if title.contains("/remnd")))
    );
    c.content = text_editor::Content::new();
    env.ws.apply_setting(
        rustket_core::Change::Updated,
        rocketchat::models::Setting {
            id: "Message_AllowUnrecognizedSlashCommand".into(),
            value: serde_json::json!(true),
            ..Default::default()
        },
    );
    type_text(&mut c, &mut env, "/shrug me");
    let _ = c.update(Message::Send, &mut env.ctx());
    assert_eq!(env.ws.pending_messages("R1")[0].message.msg, "/shrug me");
}

#[test]
fn uncached_commands_keep_the_text_until_the_list_is_known() {
    let mut env = Env::new("t-slash-uncached");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "/leave");
    let _ = c.update(Message::AcClose, &mut env.ctx());
    // Without a session the list cannot load: the text stays, nothing is sent.
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(a.effects.len(), 1);
    assert_eq!(c.text(), "/leave");
    assert!(env.ws.pending_messages("R1").is_empty());

    // A failed load does not retry on its own and keeps the text.
    let err = Failure::from(rocketchat::Error::Protocol("down".into()));
    let a = c.update(
        Message::CommandsLoaded(Err(err), Some("/leave".into())),
        &mut env.ctx(),
    );
    assert_eq!(a.effects.len(), 1);
    assert!(outputs(a.task).is_empty(), "no new request");
    assert_eq!(c.text(), "/leave");
    assert!(commands_recently_failed(&env.sid));

    // An empty list (Apps-Engine still loading) is not cached either.
    let a = c.update(
        Message::CommandsLoaded(Ok(Vec::new()), Some("/leave".into())),
        &mut env.ctx(),
    );
    assert_eq!(a.effects.len(), 1);
    assert!(cached_commands(&env.sid).is_none());

    // Once the list arrives the waiting text is run as a command.
    let list = vec![SlashCommand {
        command: "leave".into(),
        ..Default::default()
    }];
    let a = c.update(
        Message::CommandsLoaded(Ok(list), Some("/leave".into())),
        &mut env.ctx(),
    );
    assert_eq!(c.text(), "");
    assert!(env.ws.pending_messages("R1").is_empty());
    assert!(runs_command(&a.effects, "leave"));
}

fn runs_command(effects: &[Effect], name: &str) -> bool {
    effects.iter().any(|e| {
        matches!(e, Effect::UiKit(m)
            if matches!(&**m, crate::uikit::UiKitMsg::Command { command, .. } if command == name))
    })
}

#[test]
fn send_results_of_a_closed_room_are_applied_on_reopen() {
    let mut env = Env::new("t-outbox-closed");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "one");
    let _ = c.update(Message::Send, &mut env.ctx());
    let id = env.ws.pending_messages("R1")[0].message.id.clone();
    // As with a session: it is on its way.
    env.ws.mark_pending_sending("R1", None, &id);
    let number = outbox_start(&env.sid, "R1", &id, 0);
    assert!(outbox_in_flight(&env.sid, &id));
    // The room closes before the result arrives; the task still finishes
    // (the failure is recorded) but its message is lost.
    c.on_close(&mut env.ws);
    drop(c);
    let refused = Failure::from(rocketchat::Error::Protocol("boom".into()));
    assert!(cache::outbox_finish(
        &env.sid,
        &id,
        number,
        Some(&Err(refused))
    ));
    assert_eq!(
        env.ws.pending_messages("R1")[0].state,
        DeliveryState::Sending
    );
    let mut reopened = Composer::new("R1");
    let _ = reopened.on_open(&mut env.ctx());
    assert!(env.ws.pending_messages("R1")[0].is_unsent());

    // A message stuck in Sending with no request at all: whether it arrived
    // is not known, the queue looks it up.
    let m = env.ws.new_local_message("R1", "orphan", None, false);
    let orphan = m.id.clone();
    env.ws.add_pending(m);
    let mut again = Composer::new("R1");
    let _ = again.on_open(&mut env.ctx());
    let pending = env.ws.pending_messages("R1");
    let item = pending.iter().find(|i| i.message.id == orphan).unwrap();
    assert!(item.is_waiting());
    assert!(env.ws.take_send_notes().unanswered.contains(&orphan));
}

#[test]
fn mention_and_insert_intents() {
    let mut env = Env::new("t-mention");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "hi");
    let _ = c.intent(ComposeIntent::Mention("bob".into()), &mut env.ctx());
    assert_eq!(c.text(), "hi @bob ");
    let _ = c.intent(ComposeIntent::InsertText("x".into()), &mut env.ctx());
    assert_eq!(c.text(), "hi @bob x");
}

#[test]
fn encrypted_room_without_e2e_settings_sends_nothing() {
    // `settings.public` failed during the load: E2E state unknown.
    let mut env = Env::new("t-e2e-unknown");
    let mut r = room("R1", "general", RoomType::Private);
    r.encrypted = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    env.ws.apply_message(msg("M1", "me", "plain before"));
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "secret");
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(c.text(), "secret", "the text stays");
    assert!(env.ws.pending_messages("R1").is_empty());
    assert_eq!(a.effects.len(), 1);
    // Edits are refused before they start.
    let a = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    assert!(!c.is_editing());
    assert_eq!(a.effects.len(), 1);
}

#[test]
fn edit_intent_and_up_edit_the_last_own_message() {
    let mut env = Env::new("t-edit");
    env.ws.apply_message(msg("M1", "me", "first"));
    env.ws.apply_message(msg("M2", "other", "theirs"));
    let mut c = Composer::new("R1");
    // Up in an empty composer picks the newest own message.
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert_eq!(c.editing_mid(), Some("M1"));
    assert_eq!(c.text(), "first");
    let _ = c.update(Message::Cancel, &mut env.ctx());
    assert!(!c.is_editing());
    assert_eq!(c.text(), "");

    // The draft is stashed while editing and stands there again at Enter.
    type_text(&mut c, &mut env, "draft");
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    assert_eq!(c.text(), "first");
    type_text(&mut c, &mut env, "!");
    let _ = c.update(Message::Send, &mut env.ctx());
    assert_eq!((c.is_editing(), c.text().as_str()), (false, "draft"));
    type_text(&mut c, &mut env, " goes on");
    saved(&mut c, &mut env);
    assert!(!c.is_editing());
    assert_eq!(c.text(), "draft goes on");
    assert!(
        env.ws.pending_messages("R1").is_empty(),
        "edits use chat.update"
    );

    // Messages of others cannot be edited without permission.
    let a = c.intent(ComposeIntent::Edit("M2".into()), &mut env.ctx());
    assert!(!c.is_editing());
    assert_eq!(a.effects.len(), 1);
}

/// Return pressed twice, or held down, while an edit is open: the second press
/// does not send the draft that stands in the field again.
#[test]
fn the_second_return_of_an_edit_leaves_the_draft() {
    let ms = std::time::Duration::from_millis;
    let mut env = Env::new("t-edit-twice");
    env.ws.apply_message(msg("M1", "me", "first"));
    let mut c = undoable(Composer::new("R1"));
    let enter = |c: &mut Composer, env: &mut Env| c.update(Message::Send, &mut env.ctx());
    let edit = |c: &mut Composer, env: &mut Env| {
        let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
        assert!(c.is_editing());
    };
    type_text(&mut c, &mut env, "half a dra");
    edit(&mut c, &mut env);
    // Typed: this Return is meant for it.
    type_text(&mut c, &mut env, "!");
    let a = enter(&mut c, &mut env);
    assert!(names(&outputs(a.task)).contains(&"Updated".to_owned()));
    // The first repeat of a held key may come a second later.
    c.history.advance(ms(1000));
    for _ in 0..50 {
        let _ = enter(&mut c, &mut env);
        c.history.advance(ms(40));
    }
    assert_eq!((c.is_editing(), c.text().as_str()), (false, "half a dra"));
    assert!(env.ws.pending_messages("R1").is_empty());
    // What the person typed since goes at once.
    saved(&mut c, &mut env);
    type_text(&mut c, &mut env, "ft");
    let _ = enter(&mut c, &mut env);
    assert_eq!(env.ws.pending_messages("R1")[0].message.msg, "half a draft");

    // An unchanged edit, and a cancelled one: after a while it goes as it is.
    for end in [Message::Send, Message::CancelEdit] {
        type_text(&mut c, &mut env, "next");
        edit(&mut c, &mut env);
        c.history.advance(ms(1200));
        let _ = c.update(end, &mut env.ctx());
        let before = env.ws.pending_messages("R1").len();
        c.history.advance(ms(400));
        // A key that changes nothing is no other text.
        let _ = c.update(
            Message::Editor(EditorAction::Edit(Edit::Delete)),
            &mut env.ctx(),
        );
        let _ = enter(&mut c, &mut env);
        assert_eq!(c.text(), "next");
        assert_eq!(env.ws.pending_messages("R1").len(), before);
        c.history.advance(ms(800));
        let _ = enter(&mut c, &mut env);
        assert_eq!(c.text(), "");
        assert_eq!(env.ws.pending_messages("R1").len(), before + 1);
    }
}

/// Each other way the field gets a text or says a failure: a Return right after
/// it does nothing, one after a while does.
#[test]
fn a_return_right_after_the_field_changed_does_nothing() {
    let ms = std::time::Duration::from_millis;
    let mut env = Env::new("t-rest-ways");
    env.ws.apply_message(msg("M1", "me", "first"));
    let mut c = undoable(Composer::new("R1"));
    let enter = |c: &mut Composer, env: &mut Env| {
        let _ = c.update(Message::Send, &mut env.ctx());
    };

    // Up.
    let _ = c.update(Message::EditLast, &mut env.ctx());
    enter(&mut c, &mut env);
    assert!(c.is_editing());
    c.history.advance(ms(800));
    enter(&mut c, &mut env);
    assert!(!c.is_editing());

    // An edit left open, in its room again.
    let _ = c.update(Message::EditLast, &mut env.ctx());
    type_text(&mut c, &mut env, "!");
    c.keep_edit(&mut env.ws);
    let mut c = undoable(Composer::new("R1"));
    let _ = c.on_open(&mut env.ctx());
    assert_eq!((c.is_editing(), c.text().as_str()), (true, "first!"));
    enter(&mut c, &mut env);
    assert!(c.is_editing() && save_in(&env, None).is_none());
    c.history.advance(ms(800));
    enter(&mut c, &mut env);
    assert!(save_in(&env, None).is_some());

    // The edit being saved, opened again, was not saved.
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    assert!(c.is_saving());
    c.history.advance(ms(5000));
    let _ = not_saved(&mut c, &mut env, None);
    assert!(c.is_editing() && !c.is_saving());
    enter(&mut c, &mut env);
    assert!(c.is_editing() && save_in(&env, None).is_none());
    c.history.advance(ms(800));
    enter(&mut c, &mut env);
    assert!(save_in(&env, None).is_some());
    saved(&mut c, &mut env);
    assert!(!c.is_editing());

    // A line that was not carried out.
    c.history.advance(ms(5000));
    c.give_back("once more", &mut env.ws);
    enter(&mut c, &mut env);
    assert_eq!(c.text(), "once more");
    assert!(env.ws.pending_messages("R1").is_empty());
    c.history.advance(ms(800));
    enter(&mut c, &mut env);
    assert_eq!(env.ws.pending_messages("R1").len(), 1);
}

/// An own file message whose first attachment has a description `d`.
fn captioned(id: &str, text: &str, d: &str) -> RcMessage {
    let mut m = msg(id, "me", text);
    m.attachments = Some(vec![
        serde_json::from_value(serde_json::json!({
            "type": "file", "title": "a.txt", "description": d,
        }))
        .unwrap(),
    ]);
    m
}

/// The server's edit of a file message with a description replaces the
/// description, so the editor starts from it; saving unchanged sends
/// nothing, a change goes out as `chat.update`.
#[test]
fn editing_a_file_with_a_description_starts_from_it() {
    let mut env = Env::new("t-edit-caption");
    env.ws
        .apply_message(captioned("M1", "the message", "the description"));
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert_eq!(c.editing_mid(), Some("M1"));
    assert_eq!(c.text(), "the description");
    c.rested();
    // Unchanged: the edit ends with no request.
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(!c.is_editing());
    assert!(!names(&outputs(a.task)).contains(&"Updated".to_owned()));

    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert_eq!(c.text(), "the description");
    type_text(&mut c, &mut env, " new");
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(names(&outputs(a.task)), ["Updated", "SaveSlow"]);
    saved(&mut c, &mut env);
    assert!(!c.is_editing());
    assert!(env.ws.pending_messages("R1").is_empty());
}

/// A file with only a description (an empty `msg`, as the web's uploads)
/// opens with that description, not an empty editor.
#[test]
fn editing_a_file_with_only_a_description_starts_from_it() {
    let mut env = Env::new("t-edit-caption-only");
    env.ws
        .apply_message(captioned("M1", "", "only the description"));
    let mut c = Composer::new("R1");
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    assert_eq!(c.editing_mid(), Some("M1"));
    assert_eq!(c.text(), "only the description");
}

/// A message of another program may end its lines with `\r`: the cursor stands
/// where the text says, and typing goes on there.
#[test]
fn any_line_end_keeps_the_cursor() {
    let mut env = Env::new("t-line-ends");
    for text in [
        "a\rb",
        "a\r\nb",
        "a\n\rb",
        "\r",
        "\r\r",
        "й\rй\nй",
        "a\nb\n",
        "ab",
    ] {
        env.ws.apply_message(msg("M1", "me", text));
        let mut c = Composer::new("R1");
        let _ = c.update(Message::EditLast, &mut env.ctx());
        type_text(&mut c, &mut env, "x");
        let lines = |s: &str| {
            let s = s.replace("\r\n", "\n").replace("\n\r", "\n");
            s.replace('\r', "\n")
        };
        assert_eq!(lines(&c.text()), format!("{}x", lines(text)), "{text:?}");
        for (at, _) in text.char_indices() {
            if matches!(&text[..at], t if t.ends_with(['\r', '\n']))
                && text[at..].starts_with(['\r', '\n'])
                && lines(&text[at - 1..=at]).len() == 1
            {
                // Between the two characters of one line end.
                continue;
            }
            let mut c = Composer::new("R1");
            c.reset_text(text, 0..at);
            assert_eq!(c.snapshot().1, 0..lines(&text[..at]).len(), "{text:?} {at}");
        }
    }
}

#[test]
fn quotes_prepend_permalinks() {
    let mut env = Env::new("t-quote");
    env.ws.apply_message(msg("M9", "other", "quoted text"));
    let mut c = Composer::new("R1");
    let _ = c.intent(ComposeIntent::Quote("M9".into()), &mut env.ctx());
    let _ = c.intent(ComposeIntent::Quote("M9".into()), &mut env.ctx());
    assert_eq!(c.quoted(), ["M9"]);
    type_text(&mut c, &mut env, "agreed");
    let _ = c.update(Message::Send, &mut env.ctx());
    let p = env.ws.pending_messages("R1");
    assert_eq!(
        p[0].message.msg,
        "[ ](http://chat.test/channel/general?msg=M9)\nagreed"
    );
    assert!(c.quoted().is_empty());
    // Escape drops quotes.
    let _ = c.intent(ComposeIntent::Quote("M9".into()), &mut env.ctx());
    let _ = c.update(Message::Cancel, &mut env.ctx());
    assert!(c.quoted().is_empty());
}

/// A message not shown decrypted is never quoted (any caller, e.g. the
/// inbox's Reply): its server text would show as the quote.
#[test]
fn undecrypted_messages_are_not_quoted() {
    let mut env = Env::new("t-quote-e2e");
    let mut m = msg("M9", "other", "server plaintext");
    m.t = Some("e2e".into());
    env.ws.apply_message(m);
    let mut c = Composer::new("R1");
    let a = c.intent(ComposeIntent::Quote("M9".into()), &mut env.ctx());
    assert!(c.quoted().is_empty());
    assert!(matches!(a.effects.as_slice(), [Effect::Toast(..)]));
    // Fetched (a room not open yet, e.g. an inbox Reply): decrypted first,
    // and still undecrypted here (no E2E), so not quoted, with a toast.
    let mut f = msg("M10", "other", "server plaintext");
    f.t = Some("e2e".into());
    let a = c.update(
        Message::Fetched(FetchFor::Quote, Ok(Box::new(f))),
        &mut env.ctx(),
    );
    assert!(c.quoted().is_empty());
    assert!(matches!(a.effects.as_slice(), [Effect::Toast(..)]));
    let a = c.update(
        Message::Fetched(FetchFor::Quote, Ok(Box::new(msg("M11", "other", "plain")))),
        &mut env.ctx(),
    );
    assert_eq!(c.quoted().len(), 1);
    assert!(a.effects.is_empty());
}

#[test]
fn react_intent_opens_the_picker_and_reports_the_emoji() {
    let mut env = Env::new("t-react");
    let mut c = Composer::new("R1");
    let _ = c.intent(ComposeIntent::React("M1".into()), &mut env.ctx());
    assert!(c.is_picker_open());
    let a = c.update(
        Message::Picker(emoji_picker::Message::Pick(":tada:".into())),
        &mut env.ctx(),
    );
    assert!(!c.is_picker_open());
    assert!(
        a.effects
            .iter()
            .any(|e| matches!(e, Effect::RecentEmoji(k) if k.starts_with(":tada")))
    );
    assert_eq!(c.text(), "", "reactions do not touch the text");
}

#[test]
fn picker_inserts_into_the_text() {
    let mut env = Env::new("t-pick");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "ok");
    let _ = c.update(Message::TogglePicker, &mut env.ctx());
    assert!(c.is_picker_open());
    let _ = c.update(
        Message::Picker(emoji_picker::Message::Pick(":heart:".into())),
        &mut env.ctx(),
    );
    assert_eq!(c.text(), "ok :heart: ");
}

#[test]
fn formatting_uses_double_click_word_selection() {
    let mut env = Env::new("t-format-word");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "hello world");
    let _ = c.update(
        Message::Editor(EditorAction::Move(text_editor::Motion::Left)),
        &mut env.ctx(),
    );
    let _ = c.update(
        Message::Editor(EditorAction::Move(text_editor::Motion::Left)),
        &mut env.ctx(),
    );
    let _ = c.update(Message::Editor(EditorAction::SelectWord), &mut env.ctx());
    let _ = c.update(Message::Format(Format::Bold), &mut env.ctx());
    assert_eq!(c.text(), "hello *world*");
    let _ = c.update(Message::Editor(EditorAction::SelectLine), &mut env.ctx());
    let _ = c.update(Message::Format(Format::Strike), &mut env.ctx());
    assert_eq!(c.text(), "~hello *world*~");
}

#[test]
fn formatting_wraps_the_selection() {
    let mut env = Env::new("t-format");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "word");
    let _ = c.update(Message::Editor(EditorAction::SelectAll), &mut env.ctx());
    let _ = c.update(Message::Format(Format::Bold), &mut env.ctx());
    assert_eq!(c.text(), "*word*");
    let _ = c.update(Message::Format(Format::Bold), &mut env.ctx());
    assert_eq!(c.text(), "word");
}

#[test]
fn drafts_are_debounced_and_restored() {
    let mut env = Env::new("t-draft");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "unfinished");
    let stamp = c.draft_stamp;
    let _ = c.update(Message::DraftTick(stamp - 1), &mut env.ctx());
    assert_eq!(env.ws.draft("R1", None), None, "stale tick ignored");
    let _ = c.update(Message::DraftTick(stamp), &mut env.ctx());
    assert_eq!(env.ws.draft("R1", None), Some("unfinished"));

    let mut reopened = Composer::new("R1");
    let _ = reopened.on_open(&mut env.ctx());
    assert_eq!(reopened.text(), "unfinished");
    // Sending clears the draft.
    let _ = reopened.update(Message::Send, &mut env.ctx());
    assert_eq!(env.ws.draft("R1", None), None);

    // Closing stores the text right away.
    let mut c2 = Composer::new("R1");
    type_text(&mut c2, &mut env, "later");
    c2.on_close(&mut env.ws);
    assert_eq!(env.ws.draft("R1", None), Some("later"));
}

/// Typing without a pause: the text is stored every few seconds, not at
/// every key.
#[test]
fn typing_without_a_pause_stores_the_draft_now_and_then() {
    let mut env = Env::new("t-draft-long");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "first");
    assert_eq!(env.ws.draft("R1", None), None);
    c.draft_since = c.draft_since.and_then(|t| t.checked_sub(DRAFT_LATEST));
    type_text(&mut c, &mut env, "s");
    assert_eq!(env.ws.draft("R1", None), Some("firsts"));
    type_text(&mut c, &mut env, "econd");
    assert_eq!(env.ws.draft("R1", None), Some("firsts"), "not at every key");
    let _ = c.update(Message::DraftTick(c.draft_stamp), &mut env.ctx());
    assert_eq!(env.ws.draft("R1", None), Some("firstsecond"));
    assert!(c.draft_since.is_none());
}

/// A draft that comes back while a message is being edited waits behind the
/// edit; one that finds a text in the field changes nothing.
#[test]
fn a_late_draft_waits_behind_an_edit() {
    let mut env = Env::new("t-draft-late");
    let mut c = Composer::new("R1");
    c.editing = Some(Editing {
        mid: "m".into(),
        original: "sent".into(),
        stash: String::new(),
        message: Box::default(),
        saving: None,
        maybe_saved: false,
    });
    c.set_text("sent, edited", 0..0);
    env.ws.set_draft("R1", None, "stored");
    c.show_draft(&env.ws);
    assert_eq!(c.text(), "sent, edited");
    c.cancel_edit();
    assert_eq!(c.text(), "stored");
    env.ws.set_draft("R1", None, "another");
    c.show_draft(&env.ws);
    assert_eq!(c.text(), "stored");
}

#[test]
fn files_dropped_open_the_dialog_only_where_uploads_are_allowed() {
    let mut env = Env::new("t-drop");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, b"hello").unwrap();
    let mut c = Composer::new("R1");
    let a = c.update(Message::FilesDropped(vec![path]), &mut env.ctx());
    assert!(a.effects.is_empty());
    // Dropped paths are read off the UI thread, then shown in the dialog.
    for m in outputs(a.task) {
        let _ = c.update(m, &mut env.ctx());
    }
    assert!(c.is_upload_dialog_open());
    let d = c.uploads.dialog.as_ref().unwrap();
    assert_eq!(d.name, "notes.txt");
    assert_eq!(d.current().unwrap().size, 5);

    // Upload without a connection keeps the file in the dialog.
    let a = c.update(Message::Upload(upload::Message::Send), &mut env.ctx());
    assert_eq!(a.effects.len(), 1);
    assert!(c.is_upload_dialog_open());
    let _ = c.update(Message::Upload(upload::Message::Close), &mut env.ctx());
    assert!(!c.is_upload_dialog_open());

    // A room the user is not subscribed to refuses uploads.
    let mut c = Composer::new("R2");
    let mut ctx = env.ctx();
    ctx.rid = "R2";
    let a = c.update(Message::FilesDropped(vec!["/x".into()]), &mut ctx);
    assert_eq!(a.effects.len(), 1);
}

#[test]
fn escape_with_an_empty_popup_cancels_the_edit() {
    let mut env = Env::new("t-esc-empty");
    env.ws.apply_message(msg("M1", "me", "first"));
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    type_text(&mut c, &mut env, " :zzzzqq");
    assert!(c.popup.is_some() && c.popup_items().is_empty());
    let _ = c.update(Message::Cancel, &mut env.ctx());
    assert!(!c.is_editing());
}

/// Review: Up right after sending edited the previous own message (the
/// just-sent one is still pending and cannot be edited yet).
#[test]
fn up_right_after_sending_does_not_edit_an_older_message() {
    let mut env = Env::new("t-up-pending");
    // Older by a second: a pending message in the same millisecond may sort
    // before it.
    let mut old = msg("OLD", "me", "older message");
    old.ts = RcDate::from_millis(RcDate::now().timestamp_millis() - 1000);
    env.ws.apply_message(old);
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "helo wrld");
    let _ = c.update(Message::Send, &mut env.ctx());
    let pending = env.ws.pending_messages("R1")[0].message.clone();
    assert!(env.ws.pending_messages("R1")[0].is_waiting());
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert_eq!(c.editing_mid(), None, "not the older message");
    env.ws.mark_pending_sending("R1", None, &pending.id);
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert_eq!(c.editing_mid(), None, "nor while it is on its way");
    // Delivered: now it is the one edited.
    let mut sent = pending.clone();
    sent.temp = None;
    sent.ts = Some(RcDate::now());
    sent.updated_at = Some(RcDate::now());
    env.ws.apply_message(sent);
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert_eq!(c.editing_mid(), Some(pending.id.as_str()));
}

/// Review: a failed (never delivered) own message blocked Up for good.
#[test]
fn up_skips_a_failed_message() {
    let mut env = Env::new("t-up-failed");
    env.ws.apply_message(msg("OLD", "me", "older message"));
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "helo wrld");
    let _ = c.update(Message::Send, &mut env.ctx());
    let pending = env.ws.pending_messages("R1")[0].message.clone();
    env.ws.mark_pending_failed("R1", None, &pending.id, "boom");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert_eq!(c.editing_mid(), Some("OLD"));
}

#[test]
fn up_skips_thread_replies_in_the_room_composer() {
    let mut env = Env::new("t-up-tshow");
    env.ws.apply_message(msg("M1", "me", "room message"));
    let mut reply = msg("M2", "me", "thread reply");
    reply.tmid = Some("M1".into());
    reply.tshow = Some(true);
    env.ws.apply_message(reply);
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert_eq!(c.editing_mid(), Some("M1"));
}

#[test]
fn emptied_edit_asks_to_delete_and_quotes_need_text() {
    let mut env = Env::new("t-edit-empty");
    env.ws.apply_message(msg("M1", "me", "x"));
    env.ws.apply_message(msg("M9", "other", "quoted"));
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    let _ = c.update(Message::Editor(EditorAction::SelectAll), &mut env.ctx());
    let _ = c.update(
        Message::Editor(EditorAction::Edit(Edit::Backspace)),
        &mut env.ctx(),
    );
    let _ = c.update(Message::Send, &mut env.ctx());
    assert_eq!(c.confirm_delete.as_deref(), Some("M1"));
    let _ = c.update(Message::Cancel, &mut env.ctx());
    assert!(c.confirm_delete.is_none() && c.is_editing());
    let _ = c.update(Message::Send, &mut env.ctx());
    let a = c.update(Message::DeleteConfirmed, &mut env.ctx());
    assert!(!c.is_editing());
    assert!(names(&outputs(a.task)).contains(&"Deleted".to_owned()));

    let _ = c.intent(ComposeIntent::Quote("M9".into()), &mut env.ctx());
    let _ = c.update(Message::Send, &mut env.ctx());
    assert!(
        env.ws.pending_messages("R1").is_empty(),
        "quote-only refused"
    );
    assert_eq!(c.quoted(), ["M9"]);
}

#[test]
fn length_limit_counts_utf16_of_the_final_text() {
    let mut env = Env::new("t-utf16");
    env.ws.apply_setting(
        rustket_core::Change::Updated,
        rocketchat::models::Setting {
            id: "Message_MaxAllowedSize".into(),
            value: serde_json::json!(45),
            ..Default::default()
        },
    );
    env.ws.apply_message(msg("M9", "other", "quoted"));
    let mut c = Composer::new("R1");
    // 23 emoji = 23 chars but 46 UTF-16 units.
    type_text(&mut c, &mut env, &"\u{1F600}".repeat(23));
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(a.effects.len(), 1);
    assert!(env.ws.pending_messages("R1").is_empty());
    // Short text, but the quote link makes it too long.
    let _ = c.update(Message::Editor(EditorAction::SelectAll), &mut env.ctx());
    let _ = c.update(
        Message::Editor(EditorAction::Edit(Edit::Backspace)),
        &mut env.ctx(),
    );
    type_text(&mut c, &mut env, "ok");
    let _ = c.intent(ComposeIntent::Quote("M9".into()), &mut env.ctx());
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(a.effects.len(), 1);
    assert!(env.ws.pending_messages("R1").is_empty());
    assert_eq!(c.text(), "ok");
}

#[test]
fn react_follows_can_react_in_blocked_rooms() {
    let mut env = Env::new("t-react-ro");
    let mut ro = room("R1", "general", RoomType::Channel);
    ro.ro = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, ro);
    assert!(permissions::post_block(&env.ws, "R1").is_some());
    let mut c = Composer::new("R1");
    let _ = c.intent(ComposeIntent::React("M1".into()), &mut env.ctx());
    assert!(!c.is_picker_open(), "read-only without reactWhenReadOnly");

    let mut archived = room("R1", "general", RoomType::Channel);
    archived.archived = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, archived);
    let _ = c.intent(ComposeIntent::React("M1".into()), &mut env.ctx());
    assert!(c.is_picker_open(), "archived rooms accept reactions");
}

#[test]
fn join_code_rooms_need_a_code() {
    let mut env = Env::new("t-join-code");
    let mut r = room("R2", "secret", RoomType::Channel);
    r.join_code_required = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    assert!(needs_join_code(&env.ws, "R2"));
    let mut c = Composer::new("R2");
    let mut ctx = env.ctx();
    ctx.rid = "R2";
    let a = c.update(Message::Join, &mut ctx);
    assert!(outputs(a.task).is_empty(), "no request without a code");
    let _ = c.update(Message::JoinCode("1234".into()), &mut ctx);
    let a = c.update(Message::Join, &mut ctx);
    assert!(names(&outputs(a.task)).contains(&"Joined".to_owned()));
}

#[test]
fn private_discussions_are_joinable() {
    let mut env = Env::new("t-join-discussion");
    let mut d = room("D1", "talk", RoomType::Private);
    d.prid = Some("P1".into());
    env.ws.apply_room(rustket_core::Change::Updated, d);
    env.ws.apply_room(
        rustket_core::Change::Updated,
        room("G1", "group", RoomType::Private),
    );
    assert!(can_join(&env.ws, "D1"));
    assert!(can_join(&env.ws, "R2"));
    assert!(!can_join(&env.ws, "G1"));
    let mut c = Composer::new("D1");
    let mut ctx = env.ctx();
    ctx.rid = "D1";
    let a = c.update(Message::Join, &mut ctx);
    assert!(names(&outputs(a.task)).contains(&"Joined".to_owned()));
}

#[test]
fn leaving_stops_typing_once() {
    let mut env = Env::new("t-leave");
    let mut c = Composer::for_thread("R1", "T1");
    type_text(&mut c, &mut env, "hel");
    assert!(c.typing.is_active());
    // Without a session nothing can be sent, but the indicator is over.
    let _ = c.leave(None);
    assert!(!c.typing.is_active());
    assert_eq!(c.leave(None).units(), 0);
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

/// The typing label, the edit bar and quote chips were children of the
/// column before the editor: each one appearing or disappearing moved the
/// editor to another position and rebuilt its tree (focus lost while
/// typing, e.g. when someone else started typing).
#[test]
fn editor_keeps_its_tree_when_bars_and_popups_come_and_go() {
    use crate::tree_probe::{assert_kept, text_editor_tag};
    use iced::advanced::widget::Tree;
    use std::time::{Duration, Instant};
    let mut env = Env::new("t-tree");
    env.ws.apply_message(msg("M1", "me", "first"));
    let mut c = Composer::new("R1");
    let ed = text_editor_tag();
    let mut tree = Tree::new(c.view(&view_ctx(&env)).as_widget());
    type Change = dyn Fn(&mut Composer, &mut Env);
    let steps: [(&str, &Change); 6] = [
        ("someone types", &|_, env| {
            env.ws.apply_user_activity_at(
                "R1",
                "bob",
                &["user-typing".into()],
                None,
                Instant::now(),
            );
        }),
        ("edit bar", &|c, env| {
            let _ = c.update(Message::EditLast, &mut env.ctx());
            assert!(c.is_editing());
        }),
        ("popup opens", &|c, env| {
            type_text(c, env, " :thumbsu");
            assert!(!c.popup_items().is_empty());
        }),
        ("popup closes", &|c, env| {
            let _ = c.update(Message::Cancel, &mut env.ctx());
            assert!(c.popup_items().is_empty());
        }),
        ("edit cancelled", &|c, env| {
            let _ = c.update(Message::CancelEdit, &mut env.ctx());
            assert!(!c.is_editing());
        }),
        ("typing stops", &|_, env| {
            env.ws
                .expire_typing(Instant::now() + Duration::from_secs(3600));
        }),
    ];
    for (step, change) in steps {
        change(&mut c, &mut env);
        assert_kept(&mut tree, &c.view(&view_ctx(&env)), ed, step);
    }
}

/// The E2E "sent unencrypted" hint shares the bars slot: E2E being switched
/// on for the room (or the room key arriving) must not rebuild the editor.
#[tokio::test]
async fn editor_keeps_its_tree_when_the_e2e_hint_comes_and_goes() {
    use crate::tree_probe::{assert_kept, text_editor_tag};
    use iced::advanced::widget::Tree;
    let mut env = Env::new("t-tree-e2e");
    let set = |env: &mut Env, id: &str, v: bool| {
        env.ws.apply_setting(
            rustket_core::Change::Updated,
            rocketchat::models::Setting {
                id: id.into(),
                value: serde_json::json!(v),
                ..Default::default()
            },
        );
    };
    let encrypted = |env: &mut Env, on: bool| {
        let mut r = room("R1", "general", RoomType::Channel);
        r.encrypted = Some(on);
        env.ws.apply_room(rustket_core::Change::Updated, r);
    };
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "hello");
    let ed = text_editor_tag();
    let mut tree = Tree::new(c.view(&view_ctx(&env)).as_widget());
    set(&mut env, "E2E_Enable", true);
    set(&mut env, "E2E_Allow_Unencrypted_Messages", true);
    env.ws
        .set_e2e(Some(crate::e2e::shown::tests::locked_manager().await));
    encrypted(&mut env, true);
    assert!(env.ws.agree_to_readable("R1", Why::NoKey));
    assert!(crate::e2e::room::composer_hint::<()>(&env.ws, "R1").is_some());
    assert_kept(&mut tree, &c.view(&view_ctx(&env)), ed, "hint appears");
    encrypted(&mut env, false);
    assert!(env.ws.agree_to_readable("R1", Why::RoomOff));
    assert!(crate::e2e::room::composer_hint::<()>(&env.ws, "R1").is_none());
    assert_kept(&mut tree, &c.view(&view_ctx(&env)), ed, "hint goes");
}

fn press_with(
    key: Key,
    physical: keyboard::key::Physical,
    modifiers: Modifiers,
    k: Keys,
) -> Option<Binding<Message>> {
    key_binding(
        KeyPress {
            key: key.clone(),
            modified_key: key,
            physical_key: physical,
            modifiers,
            text: None,
            status: Status::Focused { is_hovered: false },
        },
        k,
    )
}

#[test]
fn slack_formatting_chords_beat_copy_and_cut() {
    let cs = Modifiers::COMMAND | Modifiers::SHIFT;
    let k = Keys::default();
    for (c, want) in [
        ("x", "Format(Strike)"),
        ("c", "Format(Code)"),
        ("u", "Format(Link)"),
        ("9", "Format(Quote)"),
    ] {
        assert_eq!(
            custom(press(Key::Character(c.into()), cs, k)).as_deref(),
            Some(want),
            "{c}"
        );
    }
    assert_eq!(
        custom(press(Key::Character("c".into()), cs | Modifiers::ALT, k)).as_deref(),
        Some("Format(CodeBlock)")
    );
    // Plain Ctrl+C still copies.
    assert!(matches!(
        press(Key::Character("c".into()), Modifiers::COMMAND, k),
        Some(Binding::Copy)
    ));
    // Russian layout: Cyrillic `с` on the C key.
    let on_c = keyboard::key::Physical::Code(keyboard::key::Code::KeyC);
    assert_eq!(
        custom(press_with(Key::Character("с".into()), on_c, cs, k)).as_deref(),
        Some("Format(Code)")
    );
}

#[test]
fn app_wide_chords_are_swallowed_by_the_composer() {
    let popup = Keys {
        popup: true,
        cancellable: true,
        ..Keys::default()
    };
    let swallowed =
        |b: Option<Binding<Message>>| matches!(b, Some(Binding::Sequence(v)) if v.is_empty());
    // Shift+Esc asks for "Mark all as read" instead of closing the popup
    // (the app listener skips captured Shift+Esc).
    assert_eq!(
        custom(press(
            Key::Named(key::Named::Escape),
            Modifiers::SHIFT,
            popup
        ))
        .as_deref(),
        Some("AskReadAll")
    );
    assert!(swallowed(press(
        Key::Character("/".into()),
        Modifiers::COMMAND,
        Keys::default()
    )));
    assert!(swallowed(press(
        Key::Character("k".into()),
        Modifiers::COMMAND,
        Keys::default()
    )));
    assert!(swallowed(press(
        Key::Character(",".into()),
        Modifiers::COMMAND,
        Keys::default()
    )));
    // The composer reacts to its own timeline.
    assert_eq!(
        custom(press(
            Key::Character("\\".into()),
            Modifiers::COMMAND | Modifiers::SHIFT,
            Keys::default()
        ))
        .as_deref(),
        Some("ReactLast")
    );
    // All unreads, Activity, Later and Drafts work from the composer too.
    for c in ["a", "m", "s", "d"] {
        assert!(swallowed(press(
            Key::Character(c.into()),
            Modifiers::COMMAND | Modifiers::SHIFT,
            Keys::default()
        )));
    }
    // Other chords still reach the editor.
    assert!(!swallowed(press(
        Key::Character("y".into()),
        Modifiers::COMMAND | Modifiers::SHIFT,
        Keys::default()
    )));
}

#[test]
fn react_last_targets_the_newest_message_of_room_or_thread() {
    let mut env = Env::new("t-react-last");
    let mut c = Composer::new("R1");
    let _ = c.update(Message::ReactLast, &mut env.ctx());
    assert!(!c.is_picker_open(), "nothing to react to");
    env.ws.apply_message(msg("M1", "other", "first"));
    env.ws.apply_message(msg("M2", "me", "second"));
    let mut reply = msg("M3", "other", "reply shown in the channel");
    reply.tmid = Some("M1".into());
    reply.tshow = Some(true);
    env.ws.apply_message(reply.clone());
    let _ = c.update(Message::ReactLast, &mut env.ctx());
    assert_eq!(c.react_target(), Some("M2"), "thread replies are skipped");

    env.ws.open_thread("R1", "M1");
    env.ws.apply_message(reply);
    let mut t = Composer::for_thread("R1", "M1");
    let _ = t.update(Message::ReactLast, &mut env.ctx());
    assert_eq!(t.react_target(), Some("M3"));
}

#[test]
fn shift_escape_asks_the_app_for_mark_all_read() {
    let mut env = Env::new("t-ask-read-all");
    for mut c in [Composer::new("R1"), Composer::for_thread("R1", "M1")] {
        let a = c.update(Message::AskReadAll, &mut env.ctx());
        assert!(matches!(a.effects.as_slice(), [Effect::AskReadAll]));
    }
}

/// `R1` with `users` members (the sender included) and the mention
/// permissions given to the `user` role.
fn broad_env(name: &str, users: Option<u64>, perms: &[&str]) -> Env {
    use rocketchat::models::Permission;
    let mut env = Env::new(name);
    let mut r = room("R1", "general", RoomType::Channel);
    r.users_count = users;
    env.ws.apply_room(rustket_core::Change::Updated, r);
    for p in perms {
        env.ws.apply_permission(
            rustket_core::Change::Updated,
            Permission {
                id: (*p).into(),
                roles: vec!["user".into()],
                updated_at: None,
            },
        );
    }
    env
}

#[test]
fn broad_mentions_ask_before_sending() {
    let mut env = broad_env("t-broad", Some(11), &["mention-all", "mention-here"]);
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "release is out @all");
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(a.effects.is_empty());
    assert!(
        env.ws.pending_messages("R1").is_empty(),
        "waits for the answer"
    );
    let ask = c.confirm_broad.clone().unwrap();
    assert!(ask.all && !ask.here);
    assert_eq!(ask.members, Some(10));
    assert_eq!(ask.room, "#general");
    assert!(c.is_confirm_open());
    // Cancel keeps the text; Escape does the same.
    let _ = c.update(Message::BroadCancelled, &mut env.ctx());
    assert!(c.confirm_broad.is_none());
    assert_eq!(c.text(), "release is out @all");
    let _ = c.update(Message::Send, &mut env.ctx());
    let _ = c.update(Message::Cancel, &mut env.ctx());
    assert!(c.confirm_broad.is_none());
    assert_eq!(c.text(), "release is out @all");
    // Confirmed: sent once, and the next one asks again.
    let _ = c.update(Message::Send, &mut env.ctx());
    let _ = c.update(Message::BroadConfirmed, &mut env.ctx());
    let p = env.ws.pending_messages("R1");
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].message.msg, "release is out @all");
    assert!(!c.broad_ok);
    type_text(&mut c, &mut env, "@here standup");
    let a = c.update(Message::Send, &mut env.ctx());
    let ask = c.confirm_broad.clone().unwrap();
    assert!(ask.here && !ask.all);
    // The online count comes in for this dialog only (the sender excluded).
    assert!(names(&outputs(a.task)).contains(&"OnlineCount".to_owned()));
    let _ = c.update(Message::OnlineCount(ask.seq + 1, Ok(9)), &mut env.ctx());
    assert_eq!(c.confirm_broad.as_ref().unwrap().online, None);
    let _ = c.update(Message::OnlineCount(ask.seq, Ok(4)), &mut env.ctx());
    assert_eq!(c.confirm_broad.as_ref().unwrap().online, Some(3));
}

#[test]
fn broad_mentions_send_directly_when_not_needed() {
    let sends = |env: &mut Env, text: &str| {
        let mut c = Composer::new("R1");
        type_text(&mut c, env, text);
        let _ = c.update(Message::Send, &mut env.ctx());
        c.confirm_broad.is_none() && c.text().is_empty()
    };
    // Fewer than five other members.
    let mut env = broad_env("t-broad-small", Some(5), &["mention-all"]);
    assert!(sends(&mut env, "@all hi"));
    // No permission: the server would refuse the mention anyway.
    let mut env = broad_env("t-broad-perm", Some(50), &[]);
    assert!(sends(&mut env, "@all hi"));
    // Inside code, or another word.
    let mut env = broad_env("t-broad-code", Some(50), &["mention-all"]);
    assert!(sends(&mut env, "`@all` and @allison"));
    // Switched off in the settings.
    let mut env = broad_env("t-broad-off", Some(50), &["mention-all"]);
    env.prefs.confirm_broad_mentions = false;
    assert!(sends(&mut env, "@all hi"));
    // An unknown member count asks.
    let mut env = broad_env("t-broad-unknown", None, &["mention-all"]);
    assert!(!sends(&mut env, "@all hi"));
    // Edits never ask (the server notifies new messages only).
    let mut env = broad_env("t-broad-edit", Some(50), &["mention-all"]);
    env.ws.apply_message(msg("M1", "me", "hello"));
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    type_text(&mut c, &mut env, " @all");
    let _ = c.update(Message::Send, &mut env.ctx());
    assert!(c.confirm_broad.is_none() && save_in(&env, None).is_some());
}

#[test]
fn direct_messages_never_ask_about_broad_mentions() {
    let mut env = broad_env("t-broad-dm", Some(50), &["mention-all"]);
    let mut r = room("R1", "bob", RoomType::Direct);
    r.users_count = Some(50);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    env.ws.apply_subscription(
        rustket_core::Change::Updated,
        sub("R1", "bob", RoomType::Direct),
    );
    assert!(broad::broad_check(&env.ws, "R1", "@all").is_none());
}

#[test]
fn upload_message_with_broad_mentions_asks_first() {
    let mut env = broad_env("t-broad-upload", Some(20), &["mention-all"]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, b"hello").unwrap();
    let mut c = Composer::new("R1");
    let a = c.update(Message::FilesDropped(vec![path]), &mut env.ctx());
    for m in outputs(a.task) {
        let _ = c.update(m, &mut env.ctx());
    }
    let _ = c.update(
        Message::Upload(upload::Message::Text("@all minutes".into())),
        &mut env.ctx(),
    );
    let a = c.update(Message::Upload(upload::Message::Send), &mut env.ctx());
    assert!(a.effects.is_empty(), "asks before the connection check");
    let d = c.uploads.dialog.as_ref().unwrap();
    assert!(d.confirm.as_ref().is_some_and(|c| c.all));
    assert!(matches!(
        c.uploads.dismiss(),
        upload::Message::BroadCancelled
    ));
    let _ = c.update(
        Message::Upload(upload::Message::BroadCancelled),
        &mut env.ctx(),
    );
    let d = c.uploads.dialog.as_ref().unwrap();
    assert!(d.confirm.is_none() && d.message == "@all minutes");
    // Confirmed: goes on to the upload (refused here: not connected).
    let _ = c.update(Message::Upload(upload::Message::Send), &mut env.ctx());
    let a = c.update(
        Message::Upload(upload::Message::BroadConfirmed),
        &mut env.ctx(),
    );
    assert_eq!(a.effects.len(), 1, "the not-connected toast");
    assert!(c.uploads.dialog.as_ref().unwrap().confirm.is_none());
}

#[test]
fn forwarded_quotes_link_their_room_and_need_no_comment() {
    let mut env = Env::new("t-forward");
    let refs = vec![
        crate::room::ForwardRef {
            rid: "R2".into(),
            mid: "M1".into(),
            author: "bob".into(),
            excerpt: "first".into(),
        },
        crate::room::ForwardRef {
            rid: "R2".into(),
            mid: "M2".into(),
            author: "bob".into(),
            excerpt: "second".into(),
        },
    ];
    let mut c = Composer::new("R1");
    assert!(!c.can_send());
    let _ = c.intent(ComposeIntent::Forward(refs.clone()), &mut env.ctx());
    let _ = c.intent(ComposeIntent::Forward(refs), &mut env.ctx());
    assert!(c.can_send(), "the Send button works without a comment");
    assert_eq!(c.quoted(), ["M1", "M2"], "deduplicated");
    assert!(c.quotes.iter().all(|q| q.forwarded && q.rid == "R2"));
    let _ = c.update(Message::Send, &mut env.ctx());
    let p = env.ws.pending_messages("R1");
    assert_eq!(
        p[0].message.msg,
        "[ ](http://chat.test/channel/random?msg=M1)\n[ ](http://chat.test/channel/random?msg=M2)"
    );
    assert!(c.quoted().is_empty());
    // A plain quote still needs a comment.
    env.ws.apply_message(msg("M9", "other", "quoted"));
    let _ = c.intent(ComposeIntent::Quote("M9".into()), &mut env.ctx());
    assert!(!c.can_send());
    let _ = c.update(Message::Send, &mut env.ctx());
    assert_eq!(env.ws.pending_messages("R1").len(), 1);
    assert_eq!(c.quotes[0].rid, "R1");
    assert!(!c.quotes[0].forwarded);
}

#[test]
fn dm_partner_local_time_is_cached_per_server() {
    let mut env = Env::new("t-peer");
    let mut r = room("D1", "bob", RoomType::Direct);
    r.usernames = Some(vec!["me".into(), "bob".into()]);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    env.ws.apply_subscription(
        rustket_core::Change::Updated,
        sub("D1", "bob", RoomType::Direct),
    );
    let mut c = Composer::new("D1");
    let a = {
        let mut ctx = env.ctx();
        ctx.rid = "D1";
        c.on_open(&mut ctx)
    };
    assert_eq!(
        c.peer.as_ref().map(|(u, i)| (u.as_str(), i.is_none())),
        Some(("bob", true))
    );
    assert!(names(&outputs(a.task)).contains(&"PeerLoaded".to_owned()));
    // Twelve hours away from here always differs by more than 30 minutes.
    let mine = f64::from(chrono::Local::now().offset().local_minus_utc()) / 3600.0;
    let far = if mine > 0.0 { mine - 12.0 } else { mine + 12.0 };
    let user = User {
        id: "u-bob".into(),
        username: Some("bob".into()),
        name: Some("Bob B".into()),
        utc_offset: Some(far),
        ..Default::default()
    };
    let _ = c.update(
        Message::PeerLoaded("bob".into(), Ok(Box::new(user))),
        &mut env.ctx(),
    );
    let (u, info, clock) = c.peer_clock().unwrap();
    assert_eq!((u, info.name.as_deref()), ("bob", Some("Bob B")));
    assert_eq!(clock.offset_secs, (far * 3600.0).round() as i32);
    // Another composer of the same server uses the cache.
    let mut c2 = Composer::new("D1");
    let a = {
        let mut ctx = env.ctx();
        ctx.rid = "D1";
        c2.on_open(&mut ctx)
    };
    assert!(c2.peer_clock().is_some());
    assert!(!names(&outputs(a.task)).contains(&"PeerLoaded".to_owned()));
    // Thread composers and channels have no hint.
    let mut t = Composer::for_thread("D1", "T1");
    let mut ctx = env.ctx();
    ctx.rid = "D1";
    let _ = t.on_open(&mut ctx);
    assert!(t.peer.is_none());
    let mut ch = Composer::new("R1");
    let _ = ch.on_open(&mut env.ctx());
    assert!(ch.peer.is_none());
}

/// The account's mention groups, as pending edits the workspace shows.
fn with_groups(env: &mut Env, groups: &[(&str, &[&str])]) {
    use rustket_core::mention_groups::{MentionGroupBlob, MentionGroupEdit};
    let mut b = MentionGroupBlob::default();
    for (i, (name, members)) in groups.iter().enumerate() {
        let e = MentionGroupEdit::Upsert {
            id: format!("g{i}"),
            name: (*name).into(),
            members: members.iter().map(|m| (*m).to_owned()).collect(),
        };
        b.edit(&MentionGroupBlob::default(), &e, 1, "dev").unwrap();
    }
    env.ws.set_mention_group_overlay(b);
}

#[test]
fn mention_groups_expand_when_sent() {
    let mut env = Env::new("t-groups");
    with_groups(&mut env, &[("backend", &["alice", "bob", "me"])]);
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "ping @backend");
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(a.effects.is_empty());
    let p = env.ws.pending_messages("R1");
    assert_eq!(
        p[0].message.msg, "ping @backend (@alice @bob)",
        "me left out"
    );
    assert!(c.text().is_empty());
    // Thread replies too.
    let mut t = Composer::for_thread("R1", "T1");
    type_text(&mut t, &mut env, "@backend look");
    let _ = t.update(Message::Send, &mut env.ctx());
    let p = env.ws.pending_messages("R1");
    assert!(p.iter().any(|i| i.message.tmid.as_deref() == Some("T1")
        && i.message.msg == "@backend (@alice @bob) look"));
    // Slash commands keep their parameters as typed.
    store_commands(
        &env.sid,
        vec![SlashCommand {
            command: "leave".into(),
            ..Default::default()
        }],
    );
    env.ws.apply_setting(
        rustket_core::Change::Updated,
        rocketchat::models::Setting {
            id: "Message_AllowUnrecognizedSlashCommand".into(),
            value: serde_json::json!(true),
            ..Default::default()
        },
    );
    type_text(&mut c, &mut env, "/invite @backend");
    let _ = c.update(Message::Send, &mut env.ctx());
    let p = env.ws.pending_messages("R1");
    assert!(p.iter().any(|i| i.message.msg == "/invite @backend"));
}

#[test]
fn a_room_member_named_like_a_group_wins() {
    let mut env = Env::new("t-groups-user");
    with_groups(&mut env, &[("backend", &["alice"])]);
    assert!(expand_groups(&env.ws, &env.sid, "R1", "@backend").is_some());
    store_members(
        &env.sid,
        "R1",
        vec![rocketchat::models::UserSummary {
            id: "u1".into(),
            username: Some("backend".into()),
            ..Default::default()
        }],
    );
    assert!(expand_groups(&env.ws, &env.sid, "R1", "@backend").is_none());
}

#[test]
fn edits_expand_groups_once_and_say_nobody_is_notified() {
    let mut env = Env::new("t-groups-edit");
    with_groups(&mut env, &[("backend", &["alice", "bob"])]);
    env.ws.apply_message(msg("M1", "me", "hello"));
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    type_text(&mut c, &mut env, " @backend");
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(save_in(&env, None).is_some());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::Toast(BannerKind::Info, _, _)]
    ));
    // Saving an already expanded message unchanged is no edit at all.
    let mut env = Env::new("t-groups-edit-same");
    with_groups(&mut env, &[("backend", &["alice", "bob"])]);
    env.ws
        .apply_message(msg("M2", "me", "hi @backend (@alice @bob)"));
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert!(c.is_editing());
    c.rested();
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(a.effects.is_empty() && !c.is_editing());
    assert!(names(&outputs(a.task)).iter().all(|n| n != "Updated"));
    // Nor is one whose group was never expanded (sent from another client).
    let mut env = Env::new("t-groups-edit-plain");
    with_groups(&mut env, &[("backend", &["alice", "bob"])]);
    env.ws.apply_message(msg("M3", "me", "hi @backend"));
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert!(c.is_editing());
    c.rested();
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(a.effects.is_empty() && !c.is_editing());
    assert!(names(&outputs(a.task)).iter().all(|n| n != "Updated"));
}

#[test]
fn broad_confirmation_sees_and_keeps_the_expanded_text() {
    let mut env = broad_env("t-groups-broad", Some(20), &["mention-all"]);
    with_groups(&mut env, &[("backend", &["alice", "bob"])]);
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "@all @backend ship it");
    let _ = c.update(Message::Send, &mut env.ctx());
    assert!(c.confirm_broad.is_some());
    assert_eq!(c.text(), "@all @backend ship it", "the editor keeps @group");
    let _ = c.update(Message::BroadConfirmed, &mut env.ctx());
    let p = env.ws.pending_messages("R1");
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].message.msg, "@all @backend (@alice @bob) ship it");
}

#[test]
fn upload_captions_expand_groups_before_the_broad_check() {
    let mut env = broad_env("t-groups-upload", Some(20), &["mention-all"]);
    with_groups(&mut env, &[("backend", &["alice", "bob"])]);
    assert_eq!(
        upload::caption(&env.ws, &env.sid, "R1", " @all @backend "),
        "@all @backend (@alice @bob)"
    );
    assert_eq!(
        upload::caption(&env.ws, &env.sid, "R1", " minutes "),
        "minutes"
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, b"hello").unwrap();
    let mut c = Composer::new("R1");
    let a = c.update(Message::FilesDropped(vec![path]), &mut env.ctx());
    for m in outputs(a.task) {
        let _ = c.update(m, &mut env.ctx());
    }
    let _ = c.update(
        Message::Upload(upload::Message::Text("@all @backend".into())),
        &mut env.ctx(),
    );
    let a = c.update(Message::Upload(upload::Message::Send), &mut env.ctx());
    assert!(a.effects.is_empty());
    let d = c.uploads.dialog.as_ref().unwrap();
    assert!(d.confirm.as_ref().is_some_and(|c| c.all));
    assert_eq!(d.message, "@all @backend", "the dialog keeps @group");
    // Confirmed: sent again, expanded again to the same caption (refused
    // here: not connected, and the dialog keeps the typed text).
    let a = c.update(
        Message::Upload(upload::Message::BroadConfirmed),
        &mut env.ctx(),
    );
    assert_eq!(a.effects.len(), 1, "the not-connected toast");
    let d = c.uploads.dialog.as_ref().unwrap();
    assert!(d.confirm.is_none());
    assert_eq!(d.message, "@all @backend");
}

#[test]
fn the_people_popup_offers_groups_and_their_settings() {
    let mut env = Env::new("t-groups-popup");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "@");
    assert!(matches!(
        c.popup_items().last(),
        Some(Item::ManageGroups { create: true })
    ));
    let _ = c.update(Message::AcClose, &mut env.ctx());
    c.content = text_editor::Content::new();
    with_groups(&mut env, &[("backend", &["alice", "bob"])]);
    type_text(&mut c, &mut env, "hi @ba");
    let items = c.popup_items().to_vec();
    assert!(matches!(&items[0], Item::Group { name, .. } if name == "backend"));
    assert!(matches!(
        items.last(),
        Some(Item::ManageGroups { create: false })
    ));
    let _ = c.update(Message::AcConfirm, &mut env.ctx());
    assert_eq!(c.text(), "hi @backend ");
    type_text(&mut c, &mut env, "@b");
    let last = c.popup_items().len() - 1;
    let a = c.update(Message::AcSelect(last), &mut env.ctx());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::ManageMentionGroups]
    ));
    assert!(c.popup.is_none());
    assert_eq!(c.text(), "hi @backend @b", "nothing inserted");
}

#[test]
fn ctrl_shift_enter_schedules() {
    let enter = Key::Named(key::Named::Enter);
    let schedulable = Keys {
        schedulable: true,
        ..Keys::default()
    };
    assert_eq!(
        custom(press(
            enter.clone(),
            Modifiers::COMMAND | Modifiers::SHIFT,
            schedulable
        ))
        .as_deref(),
        Some("Schedule")
    );
    // Editing, an encrypted room, no offline cache: a line break as before.
    assert!(matches!(
        press(
            enter.clone(),
            Modifiers::COMMAND | Modifiers::SHIFT,
            Keys::default()
        ),
        Some(Binding::Enter)
    ));
    assert_eq!(
        custom(press(enter, Modifiers::COMMAND, Keys::default())).as_deref(),
        Some("Send")
    );
    assert!(crate::keymap::schedule_chord().is_some());
}

#[test]
fn scheduled_messages_wait_outside_the_timeline() {
    use crate::later::when::Msg as When;
    use rustket_core::reminders::Preset;
    let mut env = Env::new("t-schedule");
    let mut c = Composer::new("R1");
    // Nothing to schedule yet.
    let _ = c.update(Message::Schedule, &mut env.ctx());
    assert!(!c.is_confirm_open());
    type_text(&mut c, &mut env, "see you later");
    let _ = c.update(Message::Schedule, &mut env.ctx());
    assert!(c.is_confirm_open(), "the picker is open");
    let before = chrono::Utc::now().timestamp_millis();
    let a = c.update(
        Message::SchedulePicker(When::Preset(Preset::In1Hour)),
        &mut env.ctx(),
    );
    assert!(!c.is_confirm_open());
    assert_eq!(c.text().trim(), "", "the composer is cleared");
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::Toast(BannerKind::Success, ..)]
    ));
    // Not a pending message of the timeline: only in the queue.
    assert!(env.ws.pending_messages("R1").is_empty());
    let q = env.ws.scheduled().sorted();
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].message.msg, "see you later");
    assert_eq!(q[0].message.rid, "R1");
    assert!(q[0].send_at >= before + 3_600_000 - 1_000);
    assert_eq!(env.ws.scheduled().count_in("R1", None), 1);
    // The hint opens the Drafts & scheduled view.
    let a = c.update(Message::OpenScheduled, &mut env.ctx());
    assert!(matches!(a.effects.as_slice(), [Effect::OpenDrafts]));
}

#[test]
fn slash_commands_and_edits_are_not_scheduled() {
    use crate::later::when::Msg as When;
    use rustket_core::reminders::Preset;
    let mut env = Env::new("t-schedule-cmd");
    store_commands(
        &env.sid,
        vec![SlashCommand {
            command: "me".into(),
            ..Default::default()
        }],
    );
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "/me waves");
    let _ = c.update(Message::Schedule, &mut env.ctx());
    let a = c.update(
        Message::SchedulePicker(When::Preset(Preset::In20Min)),
        &mut env.ctx(),
    );
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::Toast(BannerKind::Warning, ..)]
    ));
    assert_eq!(c.text(), "/me waves", "the text stays");
    assert!(env.ws.scheduled().is_empty());
    // An edit offers no scheduling.
    env.ws.apply_message(msg("M1", "me", "mine"));
    let mut c = Composer::new("R1");
    let _ = c.update(Message::EditLast, &mut env.ctx());
    assert!(c.is_editing());
    assert!(!c.can_schedule(&env.ws));
    let _ = c.update(Message::Schedule, &mut env.ctx());
    assert!(!c.is_confirm_open());
}

#[test]
fn encrypted_rooms_cannot_schedule() {
    let mut env = Env::new("t-schedule-e2e");
    let c = Composer::new("R1");
    assert!(c.can_schedule(&env.ws));
    // Without the offline cache a scheduled text would be lost on quitting.
    env.ws.set_scheduled_storage(false);
    assert!(!c.can_schedule(&env.ws));
    env.ws.set_scheduled_storage(true);
    let mut r = room("R1", "general", RoomType::Private);
    r.encrypted = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    assert!(!c.can_schedule(&env.ws));
}

/// A room flagged encrypted on a server whose E2E was turned off sends in
/// plain, but its scheduled text would never be written to disk: no
/// scheduling there (nor in a room that kept its room key, or whose room
/// object is not known).
#[test]
fn rooms_the_cache_keeps_off_disk_cannot_schedule() {
    let mut env = Env::new("t-schedule-e2e-off");
    env.ws.apply_setting(
        rustket_core::Change::Updated,
        rocketchat::models::Setting {
            id: "E2E_Enable".into(),
            value: serde_json::json!(false),
            ..Default::default()
        },
    );
    let mut r = room("R1", "general", RoomType::Private);
    r.encrypted = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    assert!(env.ws.agree_to_readable("R1", Why::ServerOff));
    assert!(matches!(
        crate::e2e::outgoing::mode(&env.ws, "R1"),
        crate::e2e::outgoing::Mode::Plain
    ));
    let c = Composer::new("R1");
    assert!(!c.can_schedule(&env.ws));
    // Encryption turned off in the room, and agreed to.
    env.ws.apply_room(
        rustket_core::Change::Updated,
        room("R1", "general", RoomType::Private),
    );
    assert!(env.ws.agree_to_readable("R1", Why::RoomOff));
    assert!(!c.can_schedule(&env.ws));
    // Never encrypted, then its room key arrives.
    let mut env = Env::new("t-schedule-e2e-key");
    assert!(c.can_schedule(&env.ws));
    let mut s = sub("R1", "general", RoomType::Private);
    s.e2e_key = Some("key".into());
    env.ws.apply_subscription(rustket_core::Change::Updated, s);
    assert!(!c.can_schedule(&env.ws));
    // A subscription without its room object.
    env.ws.apply_subscription(
        rustket_core::Change::Inserted,
        sub("R9", "nine", RoomType::Channel),
    );
    assert!(!Composer::new("R9").can_schedule(&env.ws));
}

#[test]
fn polls_ask_before_mentioning_everyone_and_keep_their_reactions() {
    let mut env = broad_env("t-broad-poll", Some(11), &["mention-all"]);
    let mut c = Composer::new("R1");
    let _ = c.update(Message::OpenPoll, &mut env.ctx());
    let text = "📊 @all lunch?\n1️⃣ Pizza\n2️⃣ Sushi".to_owned();
    let _ = c.send_poll(text.clone(), vec![":one:", ":two:"], &mut env.ctx());
    assert!(c.confirm_broad.is_some(), "typed @all asks as in a message");
    assert!(env.ws.pending_messages("R1").is_empty());
    assert!(c.poll.is_some(), "the dialog stays under the question");
    // Cancel goes back to the dialog.
    let _ = c.update(Message::Cancel, &mut env.ctx());
    assert!(c.confirm_broad.is_none() && c.poll.is_some());
    let _ = c.send_poll(text.clone(), vec![":one:", ":two:"], &mut env.ctx());
    let _ = c.update(Message::BroadConfirmed, &mut env.ctx());
    let p = env.ws.pending_messages("R1");
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].message.msg, text);
    assert!(c.poll.is_none());
    // The reactions outlive a failed send (Retry, the offline queue) and
    // are taken once by the successful one.
    let id = p[0].message.id.clone();
    let lost = rocketchat::Error::Unauthorized {
        message: None,
        code: None,
    };
    let failed = Message::Sent(id.clone(), Err(Failure::from(lost)));
    assert!(send::reactions_after(&env.sid, &failed).is_none());
    let ok = Message::Sent(
        id.clone(),
        Ok(Box::new(rocketchat::models::Message::default())),
    );
    assert_eq!(
        send::reactions_after(&env.sid, &ok),
        Some((id.clone(), vec![":one:", ":two:"]))
    );
    assert!(send::reactions_after(&env.sid, &ok).is_none());
}

// --- undo and redo (`history`) ---------------------------------------------------

/// A composer whose undo clock stands still (runs end only as the test says).
fn undoable(c: Composer) -> Composer {
    let mut c = c;
    c.history.freeze();
    c
}

fn undo(c: &mut Composer, env: &mut Env) {
    let _ = c.update(Message::Undo, &mut env.ctx());
}

fn redo(c: &mut Composer, env: &mut Env) {
    let _ = c.update(Message::Redo, &mut env.ctx());
}

fn editor(c: &mut Composer, env: &mut Env, a: EditorAction) {
    let _ = c.update(Message::Editor(a), &mut env.ctx());
}

/// The text with its selection and cursor.
fn shown(c: &Composer) -> (String, std::ops::Range<usize>, usize) {
    c.snapshot()
}

#[test]
fn undo_keys_bind_in_the_focused_editor() {
    let cmd = Modifiers::COMMAND;
    let cs = cmd | Modifiers::SHIFT;
    let popup = Keys {
        popup: true,
        cancellable: true,
        ..Keys::default()
    };
    for k in [Keys::default(), popup] {
        let z = Key::Character("z".into());
        assert_eq!(custom(press(z.clone(), cmd, k)).as_deref(), Some("Undo"));
        assert_eq!(custom(press(z, cs, k)).as_deref(), Some("Redo"));
        let y = custom(press(Key::Character("y".into()), cmd, k));
        if cfg!(target_os = "macos") {
            assert_eq!(y, None);
        } else {
            assert_eq!(y.as_deref(), Some("Redo"));
        }
        // Russian layout: `я` on the Z key.
        let on_z = keyboard::key::Physical::Code(keyboard::key::Code::KeyZ);
        assert_eq!(
            custom(press_with(Key::Character("я".into()), on_z, cmd, k)).as_deref(),
            Some("Undo")
        );
        assert_eq!(
            custom(press_with(Key::Character("я".into()), on_z, cs, k)).as_deref(),
            Some("Redo")
        );
    }
    // Plain `я` still types.
    let on_z = keyboard::key::Physical::Code(keyboard::key::Code::KeyZ);
    assert!(
        custom(press_with(
            Key::Character("я".into()),
            on_z,
            Modifiers::empty(),
            Keys::default()
        ))
        .is_none()
    );
    // Another widget keeps its Ctrl+Z.
    let b = key_binding(
        KeyPress {
            key: Key::Character("z".into()),
            modified_key: Key::Character("z".into()),
            physical_key: on_z,
            modifiers: cmd,
            text: None,
            status: Status::Active,
        },
        Keys::default(),
    );
    assert!(b.is_none());
}

#[test]
fn typed_words_are_steps() {
    let mut env = Env::new("t-undo-words");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "hello world");
    undo(&mut c, &mut env);
    assert_eq!(shown(&c), ("hello ".into(), 6..6, 6));
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "", "nothing more to undo");
    redo(&mut c, &mut env);
    assert_eq!(c.text(), "hello ");
    redo(&mut c, &mut env);
    assert_eq!(shown(&c), ("hello world".into(), 11..11, 11));
    redo(&mut c, &mut env);
    assert_eq!(c.text(), "hello world");
    // A line break belongs to the line before it.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "a\nb");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "a\n");
}

#[test]
fn a_deleting_run_is_one_step_and_typing_after_it_another() {
    let mut env = Env::new("t-undo-erase");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "hello");
    for _ in 0..2 {
        editor(&mut c, &mut env, EditorAction::Edit(Edit::Backspace));
    }
    type_text(&mut c, &mut env, "p");
    assert_eq!(c.text(), "help");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "hel");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "hello");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "");
}

#[test]
fn cursor_moves_and_pauses_end_a_run() {
    let mut env = Env::new("t-undo-move");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab");
    editor(
        &mut c,
        &mut env,
        EditorAction::Move(text_editor::Motion::Left),
    );
    type_text(&mut c, &mut env, "c");
    assert_eq!(c.text(), "acb");
    undo(&mut c, &mut env);
    assert_eq!(shown(&c), ("ab".into(), 1..1, 1), "the cursor comes back");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "");
    // A scroll is no move.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab");
    editor(&mut c, &mut env, EditorAction::Scroll { lines: 1 });
    type_text(&mut c, &mut env, "c");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "");
    // A pause.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab");
    c.history.advance(history::PAUSE);
    type_text(&mut c, &mut env, "c");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "ab");
}

#[test]
fn pastes_cuts_and_selection_deletes_are_steps() {
    let mut env = Env::new("t-undo-paste");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab");
    let _ = c.update(Message::Pasted(Some("XY".into())), &mut env.ctx());
    type_text(&mut c, &mut env, "c");
    assert_eq!(c.text(), "abXYc");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "abXY");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "ab");
    redo(&mut c, &mut env);
    redo(&mut c, &mut env);
    // Deleting a selection; Cut deletes the same way (`Edit::Delete`).
    for del in [Edit::Backspace, Edit::Delete] {
        editor(&mut c, &mut env, EditorAction::SelectAll);
        editor(&mut c, &mut env, EditorAction::Edit(del));
        assert_eq!(c.text(), "");
        undo(&mut c, &mut env);
        assert_eq!(shown(&c), ("abXYc".into(), 0..5, 5));
    }
    // A one-character paste of the clipboard is a step too.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab");
    let _ = c.update(Message::Pasted(Some("X".into())), &mut env.ctx());
    type_text(&mut c, &mut env, "c");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "abX");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "ab");
    // Input method commits: one character types, more is a step.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab");
    let commit = |s: &str| EditorAction::Edit(Edit::Paste(Arc::new(s.into())));
    editor(&mut c, &mut env, commit("я"));
    editor(&mut c, &mut env, commit("你好"));
    assert_eq!(c.text(), "abя你好");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "abя");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "");
}

#[test]
fn typing_over_a_selection_is_one_step() {
    let mut env = Env::new("t-undo-over");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "hello world");
    editor(
        &mut c,
        &mut env,
        EditorAction::Select(text_editor::Motion::WordLeft),
    );
    type_text(&mut c, &mut env, "there");
    assert_eq!(c.text(), "hello there");
    undo(&mut c, &mut env);
    assert_eq!(shown(&c), ("hello world".into(), 6..11, 6));
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "hello ");
}

/// Review: a double-clicked word (the click inside it, no anchor) came
/// back by undo only partly selected, from its start to the click.
#[test]
fn undo_brings_back_a_whole_double_clicked_word() {
    let mut env = Env::new("t-undo-word");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "hello world");
    for _ in 0..3 {
        editor(
            &mut c,
            &mut env,
            EditorAction::Move(text_editor::Motion::Left),
        );
    }
    editor(&mut c, &mut env, EditorAction::SelectWord);
    assert_eq!(shown(&c), ("hello world".into(), 6..11, 8));
    type_text(&mut c, &mut env, "x");
    assert_eq!(c.text(), "hello x");
    undo(&mut c, &mut env);
    assert_eq!(shown(&c), ("hello world".into(), 6..11, 11));
    type_text(&mut c, &mut env, "y");
    assert_eq!(c.text(), "hello y");
    // The same for a line (triple click) deleted.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "one two");
    editor(
        &mut c,
        &mut env,
        EditorAction::Move(text_editor::Motion::Left),
    );
    editor(&mut c, &mut env, EditorAction::SelectLine);
    editor(&mut c, &mut env, EditorAction::Edit(Edit::Backspace));
    assert_eq!(c.text(), "");
    undo(&mut c, &mut env);
    assert_eq!(shown(&c), ("one two".into(), 0..7, 7));
}

/// Ctrl+Shift+V pastes the clipboard's text like Ctrl+V, as an undo step
/// of its own (iced's own paste of one character counted as typing).
#[test]
fn ctrl_shift_v_pastes_text_as_a_step() {
    let b = press(
        Key::Character("v".into()),
        Modifiers::COMMAND | Modifiers::SHIFT,
        Keys::default(),
    );
    assert!(matches!(b, Some(Binding::Custom(Message::PasteText))));
}

#[test]
fn app_insertions_are_steps() {
    let mut env = Env::new("t-undo-app");
    // Autocomplete gives back what was typed, with its popup.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "see #ran");
    let _ = c.update(Message::AcConfirm, &mut env.ctx());
    assert_eq!(c.text(), "see #random ");
    undo(&mut c, &mut env);
    assert_eq!(shown(&c), ("see #ran".into(), 8..8, 8));
    assert_eq!(c.popup_items().len(), 1);
    redo(&mut c, &mut env);
    assert_eq!(c.text(), "see #random ");
    // The emoji picker.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ok");
    let _ = c.update(Message::TogglePicker, &mut env.ctx());
    let _ = c.update(
        Message::Picker(emoji_picker::Message::Pick(":heart:".into())),
        &mut env.ctx(),
    );
    assert_eq!(c.text(), "ok :heart: ");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "ok");
    // Mentions and inserted text, typed after them.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "hi");
    let _ = c.intent(ComposeIntent::Mention("bob".into()), &mut env.ctx());
    let _ = c.intent(ComposeIntent::InsertText("x".into()), &mut env.ctx());
    type_text(&mut c, &mut env, "y");
    assert_eq!(c.text(), "hi @bob xy");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "hi @bob x");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "hi @bob ");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "hi");
    // A format brings the selection back.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "hi");
    editor(&mut c, &mut env, EditorAction::SelectAll);
    let _ = c.update(Message::Format(Format::Bold), &mut env.ctx());
    assert_eq!(c.text(), "*hi*");
    undo(&mut c, &mut env);
    assert_eq!(shown(&c), ("hi".into(), 0..2, 2));
}

#[test]
fn a_new_edit_drops_redo_and_no_op_edits_are_no_steps() {
    let mut env = Env::new("t-undo-redo");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab cd");
    undo(&mut c, &mut env);
    type_text(&mut c, &mut env, "x");
    redo(&mut c, &mut env);
    assert_eq!(c.text(), "ab x");
    // Backspace at the start changes nothing: no step.
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab");
    editor(
        &mut c,
        &mut env,
        EditorAction::Move(text_editor::Motion::Home),
    );
    editor(&mut c, &mut env, EditorAction::Edit(Edit::Backspace));
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "");
}

#[test]
fn the_history_is_bounded() {
    let mut env = Env::new("t-undo-bound");
    let mut c = undoable(Composer::new("R1"));
    for _ in 0..history::MAX_STEPS + 50 {
        type_text(&mut c, &mut env, "w ");
    }
    for _ in 0..history::MAX_STEPS + 50 {
        undo(&mut c, &mut env);
    }
    assert_eq!(c.text(), "w ".repeat(50), "the oldest steps are gone");
}

#[test]
fn sent_text_does_not_come_back() {
    let mut env = Env::new("t-undo-send");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "hello there");
    let _ = c.update(Message::Send, &mut env.ctx());
    assert_eq!(env.ws.pending_messages("R1").len(), 1);
    assert_eq!(c.text(), "");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "");
    redo(&mut c, &mut env);
    assert_eq!(c.text(), "");
}

#[test]
fn a_restored_draft_starts_the_history() {
    let mut env = Env::new("t-undo-draft");
    let mut c = undoable(Composer::new("R1"));
    // Typed and deleted again: the editor is empty, its history is not.
    type_text(&mut c, &mut env, "ab");
    for _ in 0..2 {
        editor(&mut c, &mut env, EditorAction::Edit(Edit::Backspace));
    }
    env.ws.set_draft("R1", None, "draft text");
    let _ = c.on_open(&mut env.ctx());
    assert_eq!(c.text(), "draft text");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "draft text");
    type_text(&mut c, &mut env, "!");
    undo(&mut c, &mut env);
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "draft text");
}

#[test]
fn editing_a_message_has_its_own_history() {
    let mut env = Env::new("t-undo-edit");
    env.ws.apply_message(msg("M1", "me", "first"));
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "stash");
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    assert_eq!(c.text(), "first");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "first", "the stashed text is not a step");
    type_text(&mut c, &mut env, "!");
    let _ = c.update(Message::Cancel, &mut env.ctx());
    assert_eq!(c.text(), "stash");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "stash", "the edit's steps are gone");
    // Saved.
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    type_text(&mut c, &mut env, "?");
    let _ = c.update(Message::Send, &mut env.ctx());
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "stash", "the edit does not come back");
    saved(&mut c, &mut env);
    assert!(!c.is_editing());
    assert_eq!(c.text(), "stash");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "stash");
}

#[test]
fn the_thread_composer_undoes_too() {
    let mut env = Env::new("t-undo-thread");
    let mut c = undoable(Composer::for_thread("R1", "T1"));
    type_text(&mut c, &mut env, "a b");
    undo(&mut c, &mut env);
    assert_eq!(c.text(), "a ");
}

#[test]
fn undo_saves_the_draft_like_an_edit() {
    let mut env = Env::new("t-undo-draft-save");
    let mut c = undoable(Composer::new("R1"));
    type_text(&mut c, &mut env, "ab cd");
    let stamp = c.draft_stamp;
    undo(&mut c, &mut env);
    assert!(c.draft_stamp > stamp);
    let _ = c.update(Message::DraftTick(c.draft_stamp), &mut env.ctx());
    assert_eq!(env.ws.draft("R1", None), Some("ab "));
}

/// The toast body of an action's single error toast.
#[track_caller]
fn error_body(a: &Action<Message>) -> String {
    match a.effects.as_slice() {
        [Effect::Toast(BannerKind::Error, _, body)] => body.clone(),
        other => panic!("{other:?}"),
    }
}

/// Up in an empty composer stops at a newer own message the gate shortened,
/// with the toast: it neither opens it nor an older one.
#[test]
fn up_stops_at_a_shortened_own_message_with_the_toast() {
    for mark in ["text_cut", "payload_pruned"] {
        let mut env = Env::new("t-up-cut");
        let mut old = msg("OLD", "me", "older message");
        old.ts = RcDate::from_millis(RcDate::now().timestamp_millis() - 1000);
        env.ws.apply_message(old);
        let mut cut = msg("CUT", "me", "the kept beginning");
        match mark {
            "text_cut" => cut.bounded.text_cut = Some(3 << 20),
            _ => cut.bounded.payload_pruned = true,
        }
        env.ws.apply_message(cut);
        let mut c = Composer::new("R1");
        let a = c.update(Message::EditLast, &mut env.ctx());
        assert_eq!(c.editing_mid(), None, "{mark}");
        assert_eq!(c.text(), "", "{mark}");
        assert_eq!(
            error_body(&a),
            t!("room_composer.cannot_edit_too_long"),
            "{mark}"
        );
    }
}

/// Every way into an edit refuses a shortened message: the Edit intent
/// (menu, keyboard), and the send of an edit opened before the message
/// came back shortened (the edit stays open with its text).
#[test]
fn a_shortened_message_is_never_edited() {
    let mut env = Env::new("t-edit-cut");
    let mut cut = msg("CUT", "me", "the kept beginning");
    cut.bounded.text_cut = Some(3 << 20);
    env.ws.apply_message(cut.clone());
    let mut c = Composer::new("R1");
    let a = c.intent(ComposeIntent::Edit("CUT".into()), &mut env.ctx());
    assert!(!c.is_editing());
    assert_eq!(error_body(&a), t!("room_composer.cannot_edit_too_long"));

    // Opened while whole; an edit of it arrives cut before the save.
    env.ws.apply_message(msg("M1", "me", "whole"));
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    assert_eq!(c.editing_mid(), Some("M1"));
    type_text(&mut c, &mut env, "!");
    let mut later = msg("M1", "me", "whole, then cut");
    later.bounded.text_cut = Some(3 << 20);
    env.ws.apply_message(later);
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(error_body(&a), t!("room_composer.cannot_edit_too_long"));
    assert_eq!(c.editing_mid(), Some("M1"));
    assert_eq!(c.text(), "whole!");
}

/// A text past the bytes the gate keeps (1 MiB of UTF-8).
fn over_the_byte_limit() -> String {
    // Two bytes a character: under the character limit set below.
    "é".repeat(rocketchat::bound::MAX_TEXT / 2 + 1)
}

fn big_limit_env(name: &str) -> Env {
    let mut env = Env::new(name);
    env.ws.apply_setting(
        rustket_core::Change::Updated,
        rocketchat::models::Setting {
            id: "Message_MaxAllowedSize".into(),
            value: serde_json::json!(4_000_000),
            ..Default::default()
        },
    );
    env
}

fn set_text(c: &mut Composer, text: &str) {
    c.reset_text(text, text.len()..text.len());
    c.rested();
}

/// Past 1 MiB of UTF-8 a send is refused with its own toast and nothing is
/// lost: a new message, one with a quote, a scheduled one, an edit, a poll,
/// a retry of an older outbox row and an upload caption. Exactly 1 MiB
/// goes out.
#[test]
fn the_byte_limit_refuses_every_send_and_keeps_the_text() {
    let refused = t!("room_composer.cannot_send_too_long").into_owned();
    let big = over_the_byte_limit();
    assert!(text::too_many_bytes(&big) && !text::too_long(&big, 4_000_000));
    let mut env = big_limit_env("t-bytes");
    env.ws.apply_message(msg("M1", "me", "short"));
    env.ws.apply_message(msg("M9", "other", "quoted"));
    let mut c = Composer::new("R1");

    // A new message.
    set_text(&mut c, &big);
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(error_body(&a), refused);
    assert_eq!(c.text(), big);
    assert!(env.ws.pending_messages("R1").is_empty());

    // With a quote: kept too.
    let _ = c.intent(ComposeIntent::Quote("M9".into()), &mut env.ctx());
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(error_body(&a), refused);
    assert_eq!(c.quoted(), ["M9"]);
    let _ = c.update(Message::RemoveQuote("M9".into()), &mut env.ctx());

    // Scheduled.
    let _ = c.update(Message::Schedule, &mut env.ctx());
    assert!(c.is_confirm_open());
    let a = c.update(
        Message::SchedulePicker(crate::later::when::Msg::Preset(
            rustket_core::reminders::Preset::In1Hour,
        )),
        &mut env.ctx(),
    );
    assert_eq!(error_body(&a), refused);
    assert_eq!(c.text(), big);
    assert!(env.ws.scheduled().sorted().is_empty());

    // An edit: stays open with the text.
    set_text(&mut c, "");
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    assert_eq!(c.editing_mid(), Some("M1"));
    set_text(&mut c, &big);
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(error_body(&a), refused);
    assert_eq!(c.editing_mid(), Some("M1"));
    assert_eq!(c.text(), big);
    let _ = c.update(Message::CancelEdit, &mut env.ctx());

    // A poll.
    let a = c.send_poll(big.clone(), Vec::new(), &mut env.ctx());
    assert_eq!(error_body(&a), refused);
    assert!(env.ws.pending_messages("R1").is_empty());

    // A failed outbox row from before the limit stays failed and whole.
    let old = env.ws.new_local_message("R1", &big, None, false);
    let id = old.id.clone();
    env.ws.add_pending(old);
    env.ws.mark_pending_failed("R1", None, &id, "boom");
    let a = c.intent(ComposeIntent::Retry(id.clone()), &mut env.ctx());
    assert_eq!(error_body(&a), refused);
    let row = &env.ws.pending_messages("R1")[0];
    assert!(matches!(row.state, DeliveryState::Failed { .. }));
    assert_eq!(row.message.msg, big);
    env.ws.discard_pending("R1", None, &id);

    // Exactly the limit goes out.
    let fits = "é".repeat(rocketchat::bound::MAX_TEXT / 2);
    set_text(&mut c, &fits);
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(a.effects.is_empty(), "{:?}", a.effects);
    assert_eq!(env.ws.pending_messages("R1")[0].message.msg, fits);
}

/// An upload's caption past the byte limit: refused before the connection
/// check, the dialog keeps it.
#[test]
fn an_upload_caption_past_the_byte_limit_stays_in_the_dialog() {
    let mut env = big_limit_env("t-bytes-upload");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, b"hello").unwrap();
    let mut c = Composer::new("R1");
    let a = c.update(Message::FilesDropped(vec![path]), &mut env.ctx());
    for m in outputs(a.task) {
        let _ = c.update(m, &mut env.ctx());
    }
    let big = over_the_byte_limit();
    let _ = c.update(
        Message::Upload(upload::Message::Text(big.clone())),
        &mut env.ctx(),
    );
    let a = c.update(Message::Upload(upload::Message::Send), &mut env.ctx());
    assert_eq!(
        error_body(&a),
        t!("room_composer.cannot_send_too_long"),
        "not the not-connected toast"
    );
    assert_eq!(c.uploads.dialog.as_ref().unwrap().message, big);
}

/// In an encrypted room a text whose encrypted form the gate would remove
/// (about 800,000 characters, under the byte limit) is refused with the
/// byte limit's toast before anything is cleared: a new message, a poll and
/// an upload caption. A short text goes out.
#[test]
fn too_large_encrypted_text_stays_in_the_editor() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (mgr, _, _) = rt.block_on(crate::e2e::shown::tests::ready_manager_with_key("R1"));
    let mut env = big_limit_env("t-e2e-too-large");
    env.ws.apply_setting(
        rustket_core::Change::Updated,
        rocketchat::models::Setting {
            id: "E2E_Enable".into(),
            value: serde_json::json!(true),
            ..Default::default()
        },
    );
    let mut r = room("R1", "general", RoomType::Private);
    r.encrypted = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    env.ws.set_e2e(Some(mgr));
    assert!(matches!(
        crate::e2e::outgoing::mode(&env.ws, "R1"),
        crate::e2e::outgoing::Mode::Encrypt(_)
    ));
    let refused = t!("room_composer.cannot_send_too_long").into_owned();
    let big = "a".repeat(800_000);
    assert!(!text::too_many_bytes(&big));
    let mut c = Composer::new("R1");

    set_text(&mut c, &big);
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(error_body(&a), refused);
    assert_eq!(c.text(), big);
    assert!(env.ws.pending_messages("R1").is_empty());

    let a = c.send_poll(big.clone(), Vec::new(), &mut env.ctx());
    assert_eq!(error_body(&a), refused);
    assert!(env.ws.pending_messages("R1").is_empty());

    set_text(&mut c, "short");
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(a.effects.is_empty(), "{:?}", a.effects);
    assert_eq!(env.ws.pending_messages("R1")[0].message.msg, "short");
    drop(rt);
}

/// An encrypted upload's caption whose encrypted form would be too large
/// stays in the dialog, refused before the connection check.
#[test]
fn too_large_encrypted_upload_caption_stays_in_the_dialog() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (mgr, _, _) = rt.block_on(crate::e2e::shown::tests::ready_manager_with_key("R1"));
    let mut env = big_limit_env("t-e2e-too-large-upload");
    for (id, v) in [("E2E_Enable", true), ("E2E_Enable_Encrypt_Files", true)] {
        env.ws.apply_setting(
            rustket_core::Change::Updated,
            rocketchat::models::Setting {
                id: id.into(),
                value: serde_json::json!(v),
                ..Default::default()
            },
        );
    }
    let mut r = room("R1", "general", RoomType::Private);
    r.encrypted = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    env.ws.set_e2e(Some(mgr));
    assert!(matches!(
        crate::e2e::outgoing::upload_mode(&env.ws, "R1"),
        crate::e2e::outgoing::UploadMode::Encrypt(_)
    ));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(&path, b"hello").unwrap();
    let mut c = Composer::new("R1");
    let a = c.update(Message::FilesDropped(vec![path]), &mut env.ctx());
    for m in outputs(a.task) {
        let _ = c.update(m, &mut env.ctx());
    }
    let big = "a".repeat(800_000);
    let _ = c.update(
        Message::Upload(upload::Message::Text(big.clone())),
        &mut env.ctx(),
    );
    let a = c.update(Message::Upload(upload::Message::Send), &mut env.ctx());
    assert_eq!(
        error_body(&a),
        t!("room_composer.cannot_send_too_long"),
        "not the not-connected toast"
    );
    assert_eq!(c.uploads.dialog.as_ref().unwrap().message, big);
    // A short caption passes this check (and stops at the connection).
    let _ = c.update(
        Message::Upload(upload::Message::Text("short".into())),
        &mut env.ctx(),
    );
    let a = c.update(Message::Upload(upload::Message::Send), &mut env.ctx());
    assert_eq!(error_body(&a), t!("room_composer.upload.not_connected"));
    drop(rt);
}

mod upload_keys;

/// `rooms.join` succeeded but the room it answers with was refused by the
/// gate: joined all the same (the subscription is fetched, no error toast).
/// Any other failure is still one.
#[test]
fn refused_join_reads_as_joined() {
    let mut env = Env::new("t-join-refused");
    let mut c = Composer::new("R1");
    c.joining = true;
    let refused = Failure::from(rocketchat::Error::Refused);
    let a = c.update(Message::Joined(Err(refused)), &mut env.ctx());
    assert!(!c.joining);
    assert!(a.effects.is_empty(), "no error toast");
    assert!(a.task.units() > 0, "the subscription is fetched");
    let failed = Failure::from(rocketchat::Error::Protocol("boom".into()));
    let a = c.update(Message::Joined(Err(failed)), &mut env.ctx());
    assert!(matches!(
        a.effects.as_slice(),
        [Effect::Toast(BannerKind::Error, _, _)]
    ));
}

/// The empty composer names its room without characters that turn the line's
/// direction; the name itself stays as the server has it.
#[test]
fn the_placeholder_names_the_room_cleaned() {
    let mut env = Env::new("s");
    env.ws.apply_room(
        rustket_core::Change::Updated,
        room("R1", "gen\u{202E}eral", RoomType::Channel),
    );
    env.ws.apply_subscription(
        rustket_core::Change::Updated,
        sub("R1", "gen\u{202E}eral", RoomType::Channel),
    );
    let shown = Composer::new("R1").placeholder_text(&env.ws);
    assert!(shown.contains("#general"), "{shown:?}");
}

fn e2e_setting(env: &mut Env, id: &str, v: bool) {
    env.ws.apply_setting(
        rustket_core::Change::Updated,
        rocketchat::models::Setting {
            id: id.into(),
            value: serde_json::json!(v),
            ..Default::default()
        },
    );
}

fn encrypt_r1(env: &mut Env, on: bool) {
    let mut r = room("R1", "general", RoomType::Private);
    r.encrypted = Some(on);
    env.ws.apply_room(rustket_core::Change::Updated, r);
}

/// A room whose encryption was switched off asks before it takes text: what
/// happened, one button, and the typed text is kept and sent once, by the
/// person, after the answer.
#[test]
fn the_question_has_one_button_and_keeps_the_text() {
    let mut env = Env::new("t-ask");
    env.ws.apply_subscription(
        rustket_core::Change::Inserted,
        sub("R1", "general", RoomType::Private),
    );
    e2e_setting(&mut env, "E2E_Enable", true);
    let mut c = Composer::new("R1");
    let mut thread = Composer::new("R1");
    thread.tmid = Some("T1".into());
    type_text(&mut c, &mut env, "hello");
    encrypt_r1(&mut env, true);
    let texts = |c: &Composer, env: &Env| crate::tree_probe::texts(c.view(&view_ctx(env)));
    let button = t!("e2e.ask_agree").into_owned();
    assert!(!texts(&c, &env).contains(&button), "the room encrypts");
    encrypt_r1(&mut env, false);
    // The typed text stays in sight, where there is some.
    let editors = |c: &Composer, env: &Env| {
        let tree = iced::advanced::widget::Tree::new(c.view(&view_ctx(env)).as_widget());
        crate::tree_probe::states(&tree, crate::tree_probe::text_editor_tag()).len()
    };
    assert_eq!((editors(&c, &env), editors(&thread, &env)), (1, 0));
    for c in [&c, &thread] {
        let shown = texts(c, &env);
        assert!(
            shown.contains(&t!("e2e.ask_room_off").into_owned()),
            "{shown:?}"
        );
        assert_eq!(
            shown.len(),
            3,
            "an icon, the sentence, one button: {shown:?}"
        );
    }
    // Enter sends nothing and loses nothing.
    for _ in 0..2 {
        let a = c.update(Message::Send, &mut env.ctx());
        assert!(matches!(&a.effects[..], [Effect::Toast(..)]));
    }
    assert!(env.ws.pending_messages("R1").is_empty());
    // The button stands where the toolbar was: a click that was meant for
    // that is no answer.
    let click = |after| {
        crate::tree_probe::click_text_after(c.view(&view_ctx(&env)), &button, after).unwrap()
    };
    let seen = rustket_ui::widget::SETTLE;
    assert!(click(seen - std::time::Duration::from_millis(1)).is_empty());
    assert!(matches!(
        click(seen)[..],
        [Message::WriteReadable(Why::RoomOff)]
    ));
    let plain = |c: &Composer, env: &Env| !c.placeholder_text(&env.ws).starts_with("Not encrypted");
    assert!(plain(&c, &env) && plain(&thread, &env));
    // Pressed under another sentence than the one shown now: not an answer.
    let _ = c.update(Message::WriteReadable(Why::ServerOff), &mut env.ctx());
    assert!(texts(&c, &env).contains(&button));
    let _ = thread.update(Message::WriteReadable(Why::RoomOff), &mut env.ctx());
    assert!(
        !texts(&c, &env).contains(&button),
        "asked once for the room"
    );
    assert_eq!(c.content.text().trim(), "hello");
    assert!(
        !plain(&c, &env) && !plain(&thread, &env),
        "the field says that the room is readable"
    );
    assert!(
        env.ws.pending_messages("R1").is_empty(),
        "an answer is no send"
    );
    let _ = c.update(Message::Send, &mut env.ctx());
    assert_eq!(env.ws.pending_messages("R1").len(), 1);
    // The next switch-off asks again.
    encrypt_r1(&mut env, true);
    encrypt_r1(&mut env, false);
    assert!(texts(&c, &env).contains(&button));
    encrypt_r1(&mut env, true);
    assert!(plain(&c, &env), "no answer in use");
}

/// The question fits beside a panel, at a large text size and in every
/// language.
#[test]
fn the_question_fits_a_narrow_composer() {
    for locale in ["en", "ru", "es", "th", "zh"] {
        for why in Why::ALL {
            // 240 px at twice the size is 120 px at one.
            for width in [120.0, 180.0, 240.0, 400.0, 900.0] {
                for help in [
                    None,
                    Some("e2e.ask_key_password"),
                    Some("e2e.ask_key_member"),
                ] {
                    let view = crate::e2e::room::ask_in(why, help, (), ("R1", 0), locale);
                    let o = crate::tree_probe::overflow(view, width, 1200.0);
                    assert!(
                        o.overdrawn.is_empty(),
                        "{locale} {width}: {:?}",
                        o.overdrawn
                    );
                    assert_eq!(o.ink_beyond, 0, "{locale} {width}");
                }
            }
        }
    }
}

/// The text above the question can be read, selected and copied; nothing
/// changes or sends it.
#[test]
fn the_text_above_the_question_only_reads() {
    let mut env = Env::new("t-held");
    let mut c = Composer::new("R1");
    type_text(&mut c, &mut env, "one two");
    let press = |key: Key, modifiers, text: Option<&str>| {
        super::view::held_binding(KeyPress {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            modifiers,
            text: text.map(Into::into),
            status: Status::Focused { is_hovered: false },
        })
    };
    let ch = |c: &str| Key::Character(c.into());
    let none = Modifiers::empty();
    let named = Key::Named;
    assert!(press(named(key::Named::Enter), none, Some("\r")).is_none());
    assert!(press(named(key::Named::Backspace), none, None).is_none());
    assert!(press(named(key::Named::Delete), none, None).is_none());
    assert!(press(ch("x"), none, Some("x")).is_none());
    assert!(press(ch("x"), Modifiers::COMMAND, None).is_none(), "cut");
    assert!(press(ch("v"), Modifiers::COMMAND, None).is_none(), "paste");
    assert!(matches!(
        press(ch("c"), Modifiers::COMMAND, None),
        Some(Binding::Copy)
    ));
    assert!(matches!(
        press(ch("a"), Modifiers::COMMAND, None),
        Some(Binding::SelectAll)
    ));
    // An input method commits its text without a key.
    let _ = c.update(
        Message::Held(EditorAction::Edit(Edit::Insert('x'))),
        &mut env.ctx(),
    );
    assert_eq!(c.text(), "one two");
    let _ = c.update(Message::Held(EditorAction::SelectAll), &mut env.ctx());
    assert_eq!(c.content.selection().as_deref(), Some("one two"));
}

/// Without the key the question names the way to it.
#[tokio::test]
async fn the_question_without_a_key_says_who_has_it() {
    let mut env = Env::new("t-ask-help");
    e2e_setting(&mut env, "E2E_Enable", true);
    e2e_setting(&mut env, "E2E_Allow_Unencrypted_Messages", true);
    encrypt_r1(&mut env, true);
    let locked = crate::e2e::shown::tests::locked_manager().await;
    env.ws.set_e2e(Some(locked));
    let shown = crate::tree_probe::texts(Composer::new("R1").view(&view_ctx(&env)));
    let (ask, help) = (t!("e2e.ask_no_key"), t!("e2e.ask_key_password"));
    let both = |t: &String| t.starts_with(&*ask) && t.ends_with(&*help);
    assert!(shown.iter().any(both), "{shown:?}");
    // The account's keys are here, the room's is another member's to give.
    let (ready, ..) = crate::e2e::shown::tests::ready_manager_with_key("R2").await;
    env.ws.set_e2e(Some(ready));
    let help = |why| crate::e2e::outgoing::ask_help(&env.ws, why);
    assert_eq!(help(Why::NoKey), Some("e2e.ask_key_member"));
    assert_eq!((help(Why::RoomOff), help(Why::ServerOff)), (None, None));
}

/// Files dropped while the question is open: their dialog is in sight at
/// once, with the question and a button of its own; its yes is the room's.
#[test]
fn files_dropped_under_the_question_ask_in_their_dialog() {
    let mut env = Env::new("t-ask-drop");
    e2e_setting(&mut env, "E2E_Enable", true);
    encrypt_r1(&mut env, true);
    encrypt_r1(&mut env, false);
    let mut c = Composer::new("R1");
    let file = upload::load_bytes(
        "a.txt".into(),
        "text/plain".into(),
        std::sync::Arc::new(b"x".to_vec()),
        env.ws.settings(),
    );
    let loaded = Message::Upload(upload::Message::Loaded(vec![file]));
    let _ = c.update(loaded, &mut env.ctx());
    let button = t!("room_composer.upload.send_readable").into_owned();
    let ask = t!("e2e.ask_room_off").into_owned();
    let shown = crate::tree_probe::texts(c.view(&view_ctx(&env)));
    assert!(shown.contains(&button), "{shown:?}");
    assert_eq!(shown.iter().filter(|t| **t == ask).count(), 2, "{shown:?}");
    let covered = crate::tree_probe::texts(c.view_under(&view_ctx(&env), true));
    assert!(!covered.contains(&button), "another composer's dialog");
    // The usual way sends nothing.
    let a = c.update(Message::Upload(upload::Message::Send), &mut env.ctx());
    assert!(matches!(&a.effects[..], [Effect::Toast(_, _, text)] if *text == ask));
    let mut pressed = crate::tree_probe::click_text(c.view(&view_ctx(&env)), &button).unwrap();
    let agreed = pressed.pop().unwrap();
    assert!(matches!(
        agreed,
        Message::Upload(upload::Message::SendAgreed(Why::RoomOff))
    ));
    let _ = c.update(
        Message::Upload(upload::Message::SendAgreed(Why::ServerOff)),
        &mut env.ctx(),
    );
    assert!(crate::e2e::outgoing::open_question(&env.ws, "R1").is_some());
    // Without a session the file stops at "not connected".
    let a = c.update(agreed, &mut env.ctx());
    let offline = t!("room_composer.upload.not_connected").into_owned();
    assert!(matches!(&a.effects[..], [Effect::Toast(_, _, text)] if *text == offline));
    assert!(crate::e2e::outgoing::open_question(&env.ws, "R1").is_none());
}

/// The question's button takes a click only after this very question was in
/// sight: not when the question changed under the pointer, and not when
/// something stood over it. The same for the button in the upload dialog.
#[tokio::test]
async fn a_changed_or_covered_question_counts_anew() {
    use crate::tree_probe::seen_long;
    let seen = rustket_ui::widget::SETTLE;
    let file = |env: &Env| {
        upload::load_bytes(
            "a.txt".into(),
            "text/plain".into(),
            std::sync::Arc::new(b"x".to_vec()),
            env.ws.settings(),
        )
    };
    let asking = |sid: &str, why: Why| {
        let mut env = Env::new(sid);
        e2e_setting(&mut env, "E2E_Enable", true);
        encrypt_r1(&mut env, true);
        match why {
            Why::RoomOff => encrypt_r1(&mut env, false),
            _ => e2e_setting(&mut env, "E2E_Enable", false),
        }
        env
    };
    let off = asking("t-changed-1", Why::RoomOff);
    let server = asking("t-changed-2", Why::ServerOff);
    for dialog in [false, true] {
        let button = if dialog {
            t!("room_composer.upload.send_readable")
        } else {
            t!("e2e.ask_agree")
        };
        let mut c = Composer::new("R1");
        let mut other_room = Composer::new("R2");
        let mut all = asking("t-changed-3", Why::RoomOff);
        all.ws.apply_subscription(
            rustket_core::Change::Inserted,
            sub("R2", "other", RoomType::Private),
        );
        for on in [true, false] {
            let mut r = room("R2", "other", RoomType::Private);
            r.encrypted = Some(on);
            all.ws.apply_room(rustket_core::Change::Updated, r);
        }
        if dialog {
            for c in [&mut c, &mut other_room] {
                let loaded = Message::Upload(upload::Message::Loaded(vec![file(&all)]));
                let _ = c.update(loaded, &mut all.ctx());
            }
        }
        let count = |env, uncovered| ViewCtx {
            uncovered,
            ..view_ctx(env)
        };
        let click =
            |c: &Composer, before: &ViewCtx<'_>, c2: &Composer, now: &ViewCtx<'_>, after| {
                seen_long(c.view(before))
                    .click(c2.view(now), &button, after)
                    .unwrap()
                    .len()
            };
        let zero = std::time::Duration::ZERO;
        let (a, b) = (count(&off, 0), count(&server, 0));
        assert_eq!(click(&c, &a, &c, &a, zero), 1, "the same: {dialog}");
        assert_eq!(click(&c, &a, &c, &b, zero), 0, "another reason: {dialog}");
        assert_eq!(click(&c, &a, &c, &b, seen), 1, "{dialog}");
        let one = count(&all, 0);
        assert_eq!(
            click(&c, &one, &other_room, &one, zero),
            0,
            "another room: {dialog}"
        );
        let uncovered = count(&off, 1);
        assert_eq!(click(&c, &a, &c, &uncovered, zero), 0, "covered: {dialog}");
        assert_eq!(click(&c, &a, &c, &uncovered, seen), 1, "{dialog}");
        if dialog {
            // The upload dialog itself stood over the room's question.
            let closed = Composer::new("R1");
            let ask = t!("e2e.ask_agree");
            let n = |after| {
                seen_long(c.view(&a))
                    .click(closed.view(&a), &ask, after)
                    .unwrap()
                    .len()
            };
            assert_eq!((n(zero), n(seen)), (0, 1));
        }
    }
}

/// The yes of the upload dialog comes after the dialog was closed: no answer.
#[test]
fn the_yes_of_a_closed_dialog_is_none() {
    let mut env = Env::new("t-ask-closed");
    e2e_setting(&mut env, "E2E_Enable", true);
    encrypt_r1(&mut env, true);
    encrypt_r1(&mut env, false);
    let mut c = Composer::new("R1");
    let yes = Message::Upload(upload::Message::SendAgreed(Why::RoomOff));
    let _ = c.update(yes, &mut env.ctx());
    assert!(crate::e2e::outgoing::open_question(&env.ws, "R1").is_some());
}

/// The composer with `/leave` and `/away` known to the server.
fn with_commands(sid: &str) -> Env {
    let env = Env::new(sid);
    let list = ["leave", "away"].map(|c| SlashCommand {
        command: c.into(),
        ..Default::default()
    });
    store_commands(&env.sid, list.into());
    env
}

/// A command goes to the server readable: it runs where a message may go out
/// so, after the yes too, and is never posted there as a message. In a room
/// that must stay encrypted its text is a message like any other; while the
/// question is open it stays in the composer.
#[tokio::test]
async fn commands_run_where_readable_text_may_go() {
    let mut env = with_commands("t-commands-plain");
    let locked = crate::e2e::shown::tests::locked_manager().await;
    let (ready, ..) = crate::e2e::shown::tests::ready_manager_with_key("R1").await;
    let send = |env: &mut Env| {
        let mut c = Composer::new("R1");
        type_text(&mut c, env, "/leave");
        let _ = c.update(Message::AcClose, &mut env.ctx());
        let a = c.update(Message::Send, &mut env.ctx());
        let pending: Vec<String> = env
            .ws
            .pending_messages("R1")
            .iter()
            .map(|i| i.message.id.clone())
            .collect();
        for id in &pending {
            env.ws.discard_pending("R1", None, id);
        }
        (runs_command(&a.effects, "leave"), pending.len(), c.text())
    };
    let kept = || (false, 0, "/leave".to_owned());
    let as_message = || (false, 1, String::new());
    let run = || (true, 0, String::new());
    assert_eq!(send(&mut env), run());
    e2e_setting(&mut env, "E2E_Enable", true);
    e2e_setting(&mut env, "E2E_Allow_Unencrypted_Messages", true);
    assert_eq!(send(&mut env), run(), "a plain room");
    encrypt_r1(&mut env, true);
    env.ws.set_e2e(Some(ready));
    assert_eq!(send(&mut env), as_message(), "encrypted, though allowed");
    e2e_setting(&mut env, "E2E_Allow_Unencrypted_Messages", false);
    assert_eq!(send(&mut env), as_message(), "encrypted");
    e2e_setting(&mut env, "E2E_Allow_Unencrypted_Messages", true);
    env.ws.set_e2e(Some(locked));
    assert_eq!(send(&mut env), kept(), "asked");
    assert!(env.ws.agree_to_readable("R1", Why::NoKey));
    assert_eq!(send(&mut env), run(), "agreed, the room is encrypted");
    encrypt_r1(&mut env, false);
    assert_eq!(send(&mut env), kept(), "asked");
    assert!(env.ws.agree_to_readable("R1", Why::RoomOff));
    assert_eq!(send(&mut env), run(), "agreed, a plain room");
}

/// In a room with an open question no way out takes text, a file or a command
/// (`crate::ways_out` holds the list of the ways).
#[test]
fn every_way_out_is_closed_while_the_question_is_open() {
    let mut env = with_commands("t-ways-out");
    e2e_setting(&mut env, "E2E_Enable", true);
    let old = msg("m1", "me", "old text");
    env.ws.apply_message(old.clone());
    let waiting = env.ws.new_local_message("R1", "waiting", None, false);
    encrypt_r1(&mut env, true);
    encrypt_r1(&mut env, false);
    let nothing_went = |env: &Env, a: &Action<Message>, what: &str| {
        assert!(env.ws.pending_messages("R1").is_empty(), "{what}");
        assert_eq!(env.ws.scheduled().len(), 0, "{what}");
        assert!(
            !a.effects.iter().any(|e| matches!(e, Effect::UiKit(_))),
            "{what}"
        );
    };
    for (what, typed) in [("a message", "hello"), ("a command", "/leave")] {
        let mut c = Composer::new("R1");
        type_text(&mut c, &mut env, typed);
        let _ = c.update(Message::AcClose, &mut env.ctx());
        let a = c.update(Message::Send, &mut env.ctx());
        nothing_went(&env, &a, what);
        assert_eq!(c.text(), typed, "{what} is kept");
        assert!(!c.can_schedule(&env.ws), "{what}");
    }
    let mut c = Composer::new("R1");
    let a = c.send_poll("poll".into(), Vec::new(), &mut env.ctx());
    nothing_went(&env, &a, "a poll");
    use crate::e2e::outgoing::{self, UploadMode};
    let ws = &env.ws;
    assert!(matches!(
        outgoing::prepare_edit(ws, "R1", &old, "new"),
        Some(Err(_))
    ));
    assert!(matches!(outgoing::prepare_send(ws, &waiting), Some(Err(_))));
    assert!(matches!(
        outgoing::upload_mode(ws, "R1"),
        UploadMode::Refused(_)
    ));
    assert!(
        !outgoing::takes_readable_text(ws, "R1"),
        "app buttons, first messages"
    );
    assert!(outgoing::slash_commands_blocked(ws, "R1"));
}

/// An app button's menu was opened over a plain room; the text typed goes with
/// the press only if the room still is one.
#[test]
fn an_app_button_gets_the_text_only_while_the_room_is_plain() {
    use crate::uikit::UiKitMsg;
    let mut env = Env::new("t-app-button");
    e2e_setting(&mut env, "E2E_Enable", true);
    let press = |env: &mut Env, rid: &str| {
        let button = UiKitMsg::Button {
            button: Box::new(
                serde_json::from_value(serde_json::json!({
                    "appId": "app", "actionId": "a", "labelI18n": "l",
                    "context": "messageBoxAction"
                }))
                .unwrap(),
            ),
            rid: Some(rid.into()),
            tmid: None,
            mid: None,
            message: Some("typed".into()),
        };
        let mut c = Composer::new(rid);
        let mut a = c.update(Message::UiKit(Box::new(button)), &mut env.ctx());
        match a.effects.pop() {
            Some(Effect::UiKit(m)) => match *m {
                UiKitMsg::Button { message, .. } => message,
                m => panic!("{m:?}"),
            },
            e => panic!("{e:?}"),
        }
    };
    assert_eq!(press(&mut env, "R1").as_deref(), Some("typed"));
    assert_eq!(press(&mut env, "unknown"), None);
    for on in [true, false] {
        encrypt_r1(&mut env, on);
        assert_eq!(press(&mut env, "R1"), None, "encrypted, then asked");
    }
    assert!(env.ws.agree_to_readable("R1", Why::RoomOff));
    assert_eq!(press(&mut env, "R1").as_deref(), Some("typed"));
}

/// An edit keeps what it began with: opened on an encrypted message it never
/// goes out readable, also after the server put an unencrypted copy in its
/// place and the person agreed to write unencrypted. The text stays.
#[test]
fn an_edit_of_a_swapped_message_is_refused() {
    let mut env = Env::new("t-edit-swapped");
    e2e_setting(&mut env, "E2E_Enable", true);
    encrypt_r1(&mut env, true);
    encrypt_r1(&mut env, false);
    assert!(env.ws.agree_to_readable("R1", Why::RoomOff));
    env.ws.apply_message(msg("M1", "me", "planted"));
    let mut c = Composer::new("R1");
    // As `start_edit` left it, before the copy came.
    let mut encrypted = msg("M1", "me", "my secret");
    encrypted.t = Some("e2e".into());
    c.editing = Some(Editing {
        mid: "M1".into(),
        original: "my secret".into(),
        stash: String::new(),
        message: Box::new(encrypted),
        saving: None,
        maybe_saved: false,
    });
    set_text(&mut c, "my secret, longer");
    let a = c.update(Message::Send, &mut env.ctx());
    assert_eq!(error_body(&a), t!("e2e.edit_unreadable"));
    assert!(c.is_editing());
    assert_eq!(c.text(), "my secret, longer");
    // One that was unencrypted when its edit began goes out.
    let mut c = Composer::new("R1");
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    set_text(&mut c, "planted, longer");
    let a = c.update(Message::Send, &mut env.ctx());
    assert!(a.effects.is_empty(), "{:?}", a.effects);
    assert!(save_in(&env, None).is_some());
}

/// The message field after `event` in a window as wide as `width`: the cursor
/// of the text and the bounds of the field.
fn event_in_view(
    c: &mut Composer,
    env: &mut Env,
    cache: &mut iced_runtime::user_interface::Cache,
    renderer: &mut iced::Renderer,
    width: f32,
    event: iced::Event,
    at: iced::Point,
) -> (Option<iced::Rectangle>, iced::Rectangle) {
    use iced::advanced::InputMethod;
    use iced::advanced::widget::{Id, Operation, operation::Focusable};
    use iced::{Rectangle, Size, mouse, window};
    use iced_runtime::user_interface::{State, UserInterface};

    struct Field<'a>(&'a Id, Rectangle);
    impl Operation for Field<'_> {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
            if id == Some(self.0) {
                self.1 = bounds;
            }
        }
    }

    let redraw = iced::Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
    let mut seen = (None, Rectangle::default());
    for event in [event, redraw] {
        let mut messages = Vec::new();
        {
            let ctx = view_ctx(env);
            let mut ui = UserInterface::build(
                c.view(&ctx),
                Size::new(width, 600.0),
                std::mem::take(cache),
                renderer,
            );
            let (state, _) = ui.update(
                &[event],
                mouse::Cursor::Available(at),
                renderer,
                &mut iced::advanced::clipboard::Null,
                &mut messages,
            );
            let mut field = Field(&c.editor_id, Rectangle::default());
            ui.operate(renderer, &mut field);
            let cursor = match state {
                State::Updated {
                    input_method: InputMethod::Enabled { cursor, .. },
                    ..
                } => Some(cursor),
                _ => None,
            };
            seen = (cursor, field.1);
            *cache = ui.into_cache();
        }
        for message in messages {
            let _ = c.update(message, &mut env.ctx());
        }
    }
    seen
}

/// A message written into the clicked field, key by key: the cursor never
/// leaves the field, whether the text has places to break or not, and also
/// when the window changes its width.
#[test]
fn a_long_message_is_seen_while_it_is_typed() {
    use iced::{Event, Point, mouse};
    let sentence = "Проверяем длинное сообщение, которое не помещается в строку. ";
    let link = "https://example.org/files/2026/reports/".replace('/', "a");
    for text in [sentence.repeat(14), link.repeat(20)] {
        let mut env = Env::new("t-typed-view");
        let mut c = Composer::new("R1");
        let mut cache = iced_runtime::user_interface::Cache::new();
        let mut renderer = crate::tree_probe::renderer();
        let mut send = |c: &mut Composer, width, event, at| {
            event_in_view(c, &mut env, &mut cache, &mut renderer, width, event, at)
        };
        let nothing = Event::Window(iced::window::Event::Focused);
        let mut width = 520.0;
        let (_, field) = send(&mut c, width, nothing.clone(), Point::ORIGIN);
        let at = field.center();
        for click in [
            mouse::Event::ButtonPressed(mouse::Button::Left),
            mouse::Event::ButtonReleased(mouse::Button::Left),
        ] {
            send(&mut c, width, Event::Mouse(click), at);
        }
        let mut last = Point::ORIGIN;
        for (i, ch) in text.chars().enumerate() {
            let mut typed = [0; 4];
            let typed: &str = ch.encode_utf8(&mut typed);
            let key = match ch {
                ' ' => Key::Named(key::Named::Space),
                _ => Key::Character(typed.into()),
            };
            let press = Event::Keyboard(keyboard::Event::KeyPressed {
                key: key.clone(),
                modified_key: key,
                physical_key: key::Physical::Code(key::Code::KeyA),
                location: keyboard::Location::Standard,
                modifiers: Modifiers::empty(),
                text: Some(typed.into()),
                repeat: false,
            });
            if i % 60 == 59 {
                width = if width == 520.0 { 1100.0 } else { 520.0 };
                let (cursor, field) = send(&mut c, width, nothing.clone(), at);
                let cursor = cursor.unwrap();
                assert!(cursor.is_within(&field), "{i}: {cursor:?} in {field:?}");
            }
            let (cursor, field) = send(&mut c, width, press, at);
            let cursor = cursor.unwrap();
            let place = format!("{i} of {text:.20}: {cursor:?} in {field:?}");
            assert!(cursor.is_within(&field), "{place}");
            let same_line = i > 0 && i % 60 != 59 && cursor.x == last.x && ch != ' ';
            assert!(!same_line, "the cursor stands still at {place}");
            last = cursor.position();
        }
        assert_eq!(c.content.text(), text);
    }
}

/// A kept edit of message `M1`, refused when the room was opened.
fn keep_refused(env: &mut Env, text: &str) {
    env.ws.keep_edit(rustket_core::workspace::KeptEdit {
        rid: "R1".into(),
        tmid: None,
        mid: "M1".into(),
        text: text.into(),
        sent: None,
        original: "first".into(),
        message: Box::new(msg("M1", "me", "first")),
        saving: None,
        maybe_saved: false,
        asked: false,
        told: true,
    });
}

/// `M1` edited in `c` and Enter pressed.
fn save_m1(c: &mut Composer, env: &mut Env) {
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    type_text(c, env, " more");
    let _ = c.update(Message::Send, &mut env.ctx());
}

/// The edits of `R1` (thread `tmid`) that a line offers.
fn offered(env: &Env, tmid: Option<&str>) -> Vec<String> {
    let kept = env.ws.kept_edits_of("R1", tmid);
    let kept = kept.filter(|k| k.told && k.saving.is_none());
    kept.map(|k| k.text.clone()).collect()
}

/// An edit that was not saved opens again only in a field nobody uses. Else it
/// is a line, and what was begun since is as it was, the focus too.
#[test]
fn an_edit_that_failed_takes_nobody_the_field() {
    type Begin = dyn Fn(&mut Composer, &mut Env);
    let begun: [(&str, &Begin, bool); 8] = [
        ("nothing", &|_, _| {}, true),
        ("typed", &|c, env| type_text(c, env, "next"), false),
        ("a blank", &|c, env| type_text(c, env, " "), false),
        (
            "another edit",
            &|c, env| {
                let _ = c.intent(ComposeIntent::Edit("M2".into()), &mut env.ctx());
            },
            false,
        ),
        (
            "a quote",
            &|c, env| {
                let _ = c.intent(ComposeIntent::Quote("M2".into()), &mut env.ctx());
            },
            false,
        ),
        (
            "a reaction",
            &|c, env| {
                let _ = c.intent(ComposeIntent::React("M2".into()), &mut env.ctx());
            },
            false,
        ),
        (
            "the room encrypts, and nothing can yet",
            &|_, env| {
                e2e_setting(env, "E2E_Enable", true);
                encrypt_r1(env, true);
            },
            false,
        ),
        (
            "the room is archived",
            &|_, env| {
                let mut r = room("R1", "general", RoomType::Channel);
                r.archived = Some(true);
                env.ws.apply_room(rustket_core::Change::Updated, r);
            },
            false,
        ),
    ];
    for (what, begin, opens) in begun {
        for tmid in [None, Some("T1")] {
            let mut env = Env::new("t-edit-failed");
            for id in ["M1", "M2"] {
                env.ws.apply_message(msg(id, "me", "first"));
            }
            let mut c = match tmid {
                Some(t) => Composer::for_thread("R1", t),
                None => Composer::new("R1"),
            };
            save_m1(&mut c, &mut env);
            assert_eq!((c.is_editing(), c.text().as_str()), (false, ""));
            begin(&mut c, &mut env);
            let state = |c: &Composer| {
                let (mid, quoted) = (c.editing_mid(), c.quoted().join(" "));
                (c.text(), mid.map(str::to_owned), quoted, c.is_picker_open())
            };
            let before = state(&c);
            let a = not_saved(&mut c, &mut env, tmid);
            assert_eq!(a.effects.len(), 1, "{what}: told");
            assert!(
                iced_runtime::task::into_stream(a.task).is_none(),
                "{what}: the focus stays"
            );
            if opens {
                assert_eq!(c.editing_mid(), Some("M1"));
                assert_eq!(c.text(), "first more");
                assert!(!c.edit_is_saving() && offered(&env, tmid).is_empty());
            } else {
                assert_eq!(state(&c), before, "{what}");
                assert_eq!(offered(&env, tmid), ["first more"], "{what}");
            }
        }
    }
}

/// The answer to an edit of a thread that comes to another composer opens
/// nothing there; the text waits for its thread.
#[test]
fn an_answer_opens_no_edit_of_another_thread() {
    let mut env = Env::new("t-edit-elsewhere");
    env.ws.apply_message(msg("M1", "me", "first"));
    let mut thread = Composer::for_thread("R1", "T1");
    save_m1(&mut thread, &mut env);
    let mut c = Composer::new("R1");
    let a = not_saved(&mut c, &mut env, Some("T1"));
    assert_eq!(a.effects.len(), 1);
    assert!(!c.is_editing() && c.text().is_empty());
    assert!(offered(&env, None).is_empty() && offered(&env, Some("T1")).is_empty());
    let _ = thread.on_open(&mut env.ctx());
    assert_eq!(thread.text(), "first more");
}

/// The line of an edit being saved comes only when it takes long, has no
/// buttons, and goes with the answer. An answered one gets none.
#[test]
fn a_slow_save_has_a_line() {
    let mut env = Env::new("t-edit-slow");
    env.ws.apply_message(msg("M1", "me", "first"));
    let mut c = Composer::new("R1");
    let line = |c: &Composer, env: &Env| {
        let shown = crate::tree_probe::texts(c.view(&view_ctx(env)));
        let has = |what: &str| shown.iter().any(|t| t == what);
        assert!(!has(&t!("room_timeline.discard")));
        assert_eq!(has(&t!("room_composer.saving_edit")), has("first more"));
        has("first more")
    };
    save_m1(&mut c, &mut env);
    let (number, _) = save_in(&env, None).unwrap();
    assert!(!line(&c, &env), "not at once");
    let _ = c.update(Message::SaveSlow(number), &mut env.ctx());
    assert!(line(&c, &env));
    saved(&mut c, &mut env);
    assert!(!line(&c, &env));
    let _ = c.update(Message::SaveSlow(number), &mut env.ctx());
    assert!(!line(&c, &env) && c.slow_saves.is_empty());

    // Another view of the room has the line at once, and a free field.
    save_m1(&mut c, &mut env);
    let mut c = Composer::new("R1");
    let _ = c.on_open(&mut env.ctx());
    assert!(!c.is_editing() && c.text().is_empty());
    assert!(line(&c, &env));
}

/// What did not go out stands above the message field and above the notice in
/// its place, with what can be done with it.
#[test]
fn what_did_not_go_out_is_shown_where_nothing_can_be_written() {
    const SID: &str = "t-kept-lines";
    for archived in [false, true] {
        let mut env = Env::new(SID);
        let c = Composer::new("R1");
        let mut r = room("R1", "general", RoomType::Channel);
        r.archived = Some(archived);
        env.ws.apply_room(rustket_core::Change::Updated, r);
        keep_refused(&mut env, "first more\nsecond line");
        upload::register_failed(SID, "R1", "notes.txt", "no way", "typed");
        let shown = crate::tree_probe::texts(c.view(&view_ctx(&env)));
        upload::cancel_server(SID);
        let has = |what: &str| shown.iter().any(|t| t.contains(what));
        assert_eq!(has(&t!("room_composer.block.archived")), archived);
        for what in ["first more", "notes.txt", "no way"] {
            assert!(has(what), "{archived} {what}: {shown:?}");
        }
        let copy = t!("room_timeline.act_copy_text");
        assert_eq!(shown.iter().filter(|t| **t == *copy).count(), 2);
    }
}

/// "Retry" where nothing may be written opens no dialog that nobody sees.
#[test]
fn a_failed_upload_is_not_retried_in_an_archived_room() {
    const SID: &str = "t-kept-retry";
    let mut env = Env::new(SID);
    let mut c = Composer::new("R1");
    let mut r = room("R1", "general", RoomType::Channel);
    r.archived = Some(true);
    env.ws.apply_room(rustket_core::Change::Updated, r);
    upload::register_failed(SID, "R1", "notes.txt", "no way", "typed");
    let id = upload::failed(SID, "R1", None)[0].id;
    let retry = Message::Upload(upload::Message::Retry(id));
    let a = c.update(retry, &mut env.ctx());
    assert!(matches!(&a.effects[..], [Effect::Toast(_, _, why)]
        if *why == t!("room_composer.upload.disabled")));
    assert_eq!(upload::failed(SID, "R1", None).len(), 1);
    upload::cancel_server(SID);
}

/// The line of a kept edit fits a narrow composer in every language.
#[test]
fn the_line_of_a_kept_edit_fits() {
    let mut ws = Env::new("t-kept-fit");
    let long = "Рядом вторая задача: ранбук по снапшотам и ещё много слов до конца строки";
    keep_refused(&mut ws, long);
    let k = ws.ws.kept_edits_of("R1", None).next().unwrap();
    for locale in ["en", "ru", "es", "th", "zh"] {
        for width in [60.0, 120.0, 200.0, 400.0] {
            for line in [super::edits::kept_line, super::edits::saving_line] {
                let o = crate::tree_probe::overflow(line(k, locale), width, 900.0);
                assert!(
                    o.overdrawn.is_empty(),
                    "{locale} {width}: {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{locale} {width}");
            }
        }
    }
}

/// Pictures of an edit being saved and of failed uploads.
#[test]
#[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
fn shots_of_what_is_kept() {
    use rustket_ui::theme::Mode;
    let dir = std::path::PathBuf::from(std::env::var_os("RUSTKET_SHOT_DIR").unwrap());
    let mut env = Env::new("t-shots-kept");
    env.ws
        .apply_message(msg("M1", "me", "The meeting is at ten"));
    let mut c = Composer::new("R1");
    let _ = c.intent(ComposeIntent::Edit("M1".into()), &mut env.ctx());
    type_text(&mut c, &mut env, ", in the large room");
    let _ = c.update(Message::Send, &mut env.ctx());
    let (number, _) = save_in(&env, None).unwrap();
    let _ = c.update(Message::SaveSlow(number), &mut env.ctx());
    type_text(&mut c, &mut env, "I am on my way");
    let mut refused = Env::new("t-shots-kept-edit");
    keep_refused(&mut refused, "The meeting is at ten, in the large room");
    let mut plain = Composer::new("R1");
    type_text(&mut plain, &mut env, "typed since");
    for locale in ["en", "ru", "es", "th", "zh"] {
        rust_i18n::set_locale(locale);
        upload::cancel_server("t-shots-kept");
        let gone = t!("room_composer.upload.file_gone");
        for (name, why) in [
            ("report-2026-12.pdf", &*gone),
            ("photo.jpg", &*t!("errors.timeout")),
        ] {
            upload::register_failed("t-shots-kept", "R1", name, why, "typed");
        }
        // The picture of the notice: an archived room.
        let mut closed = Env::new("t-shots-kept");
        let mut r = room("R1", "general", RoomType::Channel);
        r.archived = Some(true);
        closed.ws.apply_room(rustket_core::Change::Updated, r);
        keep_refused(&mut closed, "The meeting is at ten, in the large room");
        for (what, c, env) in [
            ("saving", &c, &env),
            ("kept", &plain, &refused),
            ("failed", &plain, &env),
            ("closed", &plain, &closed),
        ] {
            for (mode, m) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
                for width in [560.0, 260.0] {
                    let file = format!("{what}-{locale}-{m}-{width}.png");
                    let view = c.view(&view_ctx(env));
                    crate::tree_probe::shoot_in(view, width, 330.0, &dir, &file, mode, None);
                }
            }
        }
    }
    upload::cancel_server("t-shots-kept");
    rust_i18n::set_locale("en");
}
