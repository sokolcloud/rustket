#![allow(clippy::unwrap_used)]

use rocketchat::RcDate;
use rocketchat::models::{
    IdRef, Message as RcMessage, Room, RoomType, Subscription, User, UserRef,
};
use rustket_core::Workspace;
use rustket_core::later::{LaterEdit, LaterStatus};
use rustket_core::reminders::ReminderEdit;
use rustket_core::sync::InitialData;
use rustket_core::workspace::LaterTab;

use super::*;

fn ws() -> Workspace {
    let mut ws = Workspace::new();
    ws.apply_initial(InitialData {
        me: User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        },
        subscriptions: vec![Subscription {
            id: "s1".into(),
            rid: "r1".into(),
            name: "general".into(),
            t: RoomType::Channel,
            open: true,
            ..Default::default()
        }],
        rooms: vec![Room {
            id: "r1".into(),
            t: RoomType::Channel,
            name: Some("general".into()),
            ..Default::default()
        }],
        ..Default::default()
    });
    ws.set_later_tracking(true);
    ws
}

fn starred(id: &str, ts: i64) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "r1".into(),
        msg: format!("text {id}"),
        ts: RcDate::from_millis(ts),
        u: UserRef {
            id: "u".into(),
            username: Some("u".into()),
            name: None,
        },
        starred: Some(vec![IdRef { id: "me".into() }]),
        ..Default::default()
    }
}

fn ctx(ws: &Workspace, online: bool) -> UpdateCtx<'_> {
    UpdateCtx {
        workspace: ws,
        now: chrono::Local::now(),
        morning: 9,
        online,
    }
}

#[test]
fn keys_move_open_and_toggle_done() {
    let mut ws = ws();
    assert!(ws.later_tracking(), "starring is allowed by default");
    ws.apply_message(starred("a", 1_800_000_000_000));
    ws.apply_message(starred("b", 1_800_000_100_000));
    let mut v = LaterView::new(LaterTab::InProgress);
    // Newest first: b, a; the list scrolls to the selection.
    assert!(matches!(
        &v.update(Msg::Key(LaterKey::Down), &ctx(&ws, true))[..],
        [Out::Scroll(mid)] if mid == "b"
    ));
    assert_eq!(v.selected.as_deref(), Some("b"));
    v.update(Msg::Key(LaterKey::Down), &ctx(&ws, true));
    v.update(Msg::Key(LaterKey::Down), &ctx(&ws, true));
    assert_eq!(v.selected.as_deref(), Some("a"));
    let outs = v.update(Msg::Key(LaterKey::Enter), &ctx(&ws, true));
    assert!(matches!(&outs[..], [Out::Open { mid, rid, .. }] if mid == "a" && rid == "r1"));
    let outs = v.update(Msg::Key(LaterKey::E), &ctx(&ws, true));
    assert!(matches!(
        &outs[..],
        [Out::Later(LaterEdit::Status {
            status: LaterStatus::Done,
            ..
        })]
    ));
    v.update(Msg::Key(LaterKey::Up), &ctx(&ws, true));
    assert_eq!(v.selected.as_deref(), Some("b"));
    // Close is the app's.
    assert!(matches!(
        &v.update(Msg::Close, &ctx(&ws, true))[..],
        [Out::Close]
    ));
}

#[test]
fn unstarring_needs_a_connection_and_done_items_clear_after_confirming() {
    let mut ws = ws();
    ws.apply_message(starred("a", 1_800_000_000_000));
    let mut v = LaterView::new(LaterTab::InProgress);
    assert!(
        v.update(Msg::Unstar("a".into()), &ctx(&ws, false))
            .is_empty()
    );
    assert!(matches!(
        &v.update(Msg::Unstar("a".into()), &ctx(&ws, true))[..],
        [Out::Unstar(items)] if items == &[("r1".to_owned(), "a".to_owned())]
    ));
    // Done items: confirm first.
    let mut overlay = ws.later_overlay().clone();
    overlay
        .edit(
            ws.later_blob(),
            &LaterEdit::Status {
                rid: "r1".into(),
                mid: "a".into(),
                ts_ms: None,
                status: LaterStatus::Done,
            },
            1,
            "dev",
        )
        .unwrap();
    ws.set_later_overlay(overlay);
    assert_eq!(ws.later_counts(), [0, 0, 1, 0]);
    v.update(Msg::Tab(LaterTab::Done), &ctx(&ws, true));
    assert!(v.update(Msg::ClearDone, &ctx(&ws, true)).is_empty());
    assert!(matches!(v.dialog, Some(Dialog::ClearDone(_))));
    assert!(v.has_dialog());
    let outs = v.update(Msg::ConfirmClearDone, &ctx(&ws, true));
    assert!(matches!(&outs[..], [Out::Unstar(items)] if items.len() == 1));
    assert!(v.dialog.is_none());
    // Keys do nothing behind a dialog.
    v.update(Msg::ClearDone, &ctx(&ws, true));
    assert!(
        v.update(Msg::Key(LaterKey::Down), &ctx(&ws, true))
            .is_empty()
    );
    assert!(v.selected.is_none());
}

#[test]
fn reminder_and_due_dialogs_emit_edits() {
    let mut ws = ws();
    ws.apply_message(starred("a", 1_800_000_000_000));
    let mut v = LaterView::new(LaterTab::InProgress);
    v.update(Msg::Remind("a".into()), &ctx(&ws, true));
    assert!(matches!(v.dialog, Some(Dialog::Remind { .. })));
    let outs = v.update(
        Msg::Picker(when::Msg::Preset(rustket_core::reminders::Preset::In20Min)),
        &ctx(&ws, true),
    );
    assert!(matches!(
        &outs[..],
        [Out::Reminder(ReminderEdit::Set { mid, rid, .. })] if mid == "a" && rid == "r1"
    ));
    assert!(v.dialog.is_none());
    // A due date with "also remind me".
    v.update(Msg::Due("a".into()), &ctx(&ws, true));
    v.update(Msg::AlsoRemind(true), &ctx(&ws, true));
    let outs = v.update(
        Msg::Picker(when::Msg::Due(when::DuePreset::Tomorrow)),
        &ctx(&ws, true),
    );
    assert!(matches!(
        &outs[..],
        [
            Out::Later(LaterEdit::Due { at_ms: Some(_), .. }),
            Out::Reminder(ReminderEdit::Set { .. })
        ]
    ));
    // "No due date".
    v.update(Msg::Due("a".into()), &ctx(&ws, true));
    let outs = v.update(Msg::Picker(when::Msg::Clear), &ctx(&ws, true));
    assert!(matches!(
        &outs[..],
        [Out::Later(LaterEdit::Due { at_ms: None, .. })]
    ));
    // A message gone (unstarred, no reminder) closes its dialog.
    v.update(Msg::Remind("a".into()), &ctx(&ws, true));
    let mut gone = starred("a", 1_800_000_000_000);
    gone.starred = Some(Vec::new());
    ws.apply_message(gone);
    v.prune(&ws);
    assert!(v.dialog.is_none());
}

/// A starred message dropped for the index's byte budget keeps its row:
/// its Remind and Due dialogs stay open through `prune`, "also remind"
/// takes the thread from the row, and the dialogs close once the row is
/// gone (unstarred elsewhere).
#[test]
fn dialogs_of_a_later_item_dropped_for_its_weight_stay_open() {
    let mut ws = ws();
    let heavy = |id: &str, ts: i64| {
        let mut m = starred(id, ts);
        m.tmid = Some("t1".into());
        m.weight = 40 * 1024 * 1024;
        m
    };
    ws.apply_later_messages(vec![
        heavy("old", 1_700_000_000_000),
        heavy("new", 1_800_000_000_000),
    ]);
    assert!(ws.later_message("old").is_none());
    assert!(ws.later_index().dropped_star("old").is_some());
    let mut v = LaterView::new(LaterTab::InProgress);
    v.update(Msg::Remind("old".into()), &ctx(&ws, true));
    v.prune(&ws);
    assert!(matches!(&v.dialog, Some(Dialog::Remind { mid, .. }) if mid == "old"));
    v.dialog = None;
    v.update(Msg::Due("old".into()), &ctx(&ws, true));
    v.prune(&ws);
    assert!(matches!(&v.dialog, Some(Dialog::Due { mid, .. }) if mid == "old"));
    v.update(Msg::AlsoRemind(true), &ctx(&ws, true));
    let outs = v.update(
        Msg::Picker(when::Msg::Due(when::DuePreset::Tomorrow)),
        &ctx(&ws, true),
    );
    assert!(matches!(
        &outs[..],
        [
            Out::Later(LaterEdit::Due { mid, at_ms: Some(_), .. }),
            Out::Reminder(ReminderEdit::Set { tmid: Some(t), .. })
        ] if mid == "old" && t == "t1"
    ));
    // The stand-in gone: both dialogs close.
    let mut gone = starred("old", 1_700_000_000_000);
    gone.starred = Some(Vec::new());
    ws.apply_message(gone);
    assert!(ws.later_row_of("old").is_none());
    v.dialog = Some(Dialog::Remind {
        picker: WhenPicker::new(Kind::Reminder, None),
        mid: "old".into(),
        rid: "r1".into(),
        tmid: None,
    });
    v.prune(&ws);
    assert!(v.dialog.is_none(), "Remind closes");
    v.dialog = Some(Dialog::Due {
        picker: WhenPicker::new(Kind::Due, None),
        mid: "old".into(),
        rid: "r1".into(),
        also_remind: false,
    });
    v.prune(&ws);
    assert!(v.dialog.is_none(), "Due closes");
}

/// E is the key's Latin letter: the Russian layout's "у" on that key works.
#[test]
fn e_works_on_other_layouts() {
    use iced::keyboard::key::{Code, Physical};
    use iced::keyboard::{Key, Modifiers};
    let ru = Key::Character("у".into());
    assert_eq!(
        LaterKey::of(&ru, Physical::Code(Code::KeyE), Modifiers::empty()),
        Some(LaterKey::E)
    );
    let e = Key::Character("e".into());
    assert_eq!(
        LaterKey::of(&e, Physical::Code(Code::KeyE), Modifiers::empty()),
        Some(LaterKey::E)
    );
    assert_eq!(
        LaterKey::of(&ru, Physical::Code(Code::KeyE), Modifiers::SHIFT),
        None
    );
}

/// A tab shows a window of rows ("Show more" adds a page, keyboard
/// selection below it widens it); rows and counts follow the workspace.
#[test]
fn rows_are_windowed_and_follow_the_workspace() {
    let mut ws = ws();
    let n = PAGE + 5;
    for i in 0..n {
        ws.apply_message(starred(&format!("m{i:03}"), 1_800_000_000_000 + i as i64));
    }
    let mut v = LaterView::new(LaterTab::InProgress);
    assert_eq!(v.rows(&ws).len(), n);
    assert_eq!(v.counts(&ws), [n, 0, 0, 0]);
    assert_eq!(v.shown, PAGE);
    // Up with nothing selected picks the last rendered row.
    v.update(Msg::Key(LaterKey::Up), &ctx(&ws, true));
    assert_eq!(v.shown, PAGE);
    assert_eq!(v.selected, Some(v.rows(&ws)[PAGE - 1].mid.clone()));
    v.selected = None;
    for _ in 0..=PAGE {
        v.update(Msg::Key(LaterKey::Down), &ctx(&ws, true));
    }
    assert_eq!(v.shown, 2 * PAGE, "the selection stays rendered");
    v.update(Msg::Tab(LaterTab::Done), &ctx(&ws, true));
    assert_eq!(v.shown, PAGE);
    v.update(Msg::ShowMore, &ctx(&ws, true));
    assert_eq!(v.shown, 2 * PAGE);
    v.update(Msg::Tab(LaterTab::InProgress), &ctx(&ws, true));
    ws.apply_message(starred("new", 1_900_000_000_000));
    assert_eq!(v.rows(&ws).len(), n + 1);
    assert_eq!(v.counts(&ws), [n + 1, 0, 0, 0]);
    // One-row lookups agree with the tab's rows.
    let rows = v.rows(&ws);
    assert_eq!(ws.later_row_of("new").as_ref(), rows.first());
}

/// Tab goes to "Remove from Later" of a message; once its star is off a second
/// Enter does not take that of the next message.
#[test]
fn removed_twice_the_next_message_stays() {
    use iced::advanced::clipboard::Null;
    use iced::keyboard::{self, key};
    use iced::{Event, Point, Size, mouse};
    use iced_runtime::user_interface::{Cache, UserInterface};
    let enter = {
        let key = keyboard::Key::Named(key::Named::Enter);
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: key::Physical::Code(key::Code::Enter),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })
    };
    let sid = rustket_core::ServerId("s".into());
    let url = rocketchat::ServerUrl::parse("http://chat.test").unwrap();
    let images = crate::images::Images::new(None);
    let prefs = Default::default();
    let mut renderer = crate::tree_probe::renderer();
    let mut ws = ws();
    ws.apply_message(starred("a", 1_800_000_000_000));
    ws.apply_message(starred("b", 1_800_000_100_000));
    let v = LaterView::new(LaterTab::InProgress);
    let mut cache = Cache::default();
    // What Enter says, after a Tab or not.
    let mut press = |ws: &Workspace, tab: bool| {
        let c = view::Ctx {
            server_id: &sid,
            server: &url,
            workspace: ws,
            images: &images,
            prefs: &prefs,
            online: true,
            sync: crate::workspace::service_sync::Status::Synced,
            scanning: None,
            now: std::time::Instant::now(),
            local_now: chrono::Local::now(),
        };
        let size = Size::new(900.0, 700.0);
        let built = std::mem::take(&mut cache);
        let mut ui = UserInterface::build(v.view(&c), size, built, &mut renderer);
        if tab {
            let next = rustket_ui::widget::focus_cycle::<Msg>(true);
            crate::tree_probe::run_operations(&mut ui, &renderer, next);
        }
        let mut said = Vec::new();
        let away = mouse::Cursor::Available(Point::new(-1.0, -1.0));
        let _ = ui.update(
            std::slice::from_ref(&enter),
            away,
            &mut renderer,
            &mut Null,
            &mut said,
        );
        cache = ui.into_cache();
        said
    };
    let on_it = (0..40).any(|_| matches!(&press(&ws, true)[..], [Msg::Unstar(mid)] if mid == "b"));
    assert!(on_it, "no Tab leads there");
    let mut without = starred("b", 1_800_000_100_000);
    without.starred = Some(Vec::new());
    ws.apply_message(without);
    let said = press(&ws, false);
    assert!(
        matches!(&said[..], [Msg::Remind(mid)] if mid == "a"),
        "{said:?}"
    );
}
