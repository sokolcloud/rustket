//! Message row interactions shared by the room timeline and the thread
//! view: the actions menu, permission-gated message actions, retry/discard
//! of failed sends, delete/report dialogs and the body [`Viewer`].
//!
//! Composer requests (`Effect::Compose`) are returned to the owner, which
//! routes them to its composer (the room's or the thread's); failed sends
//! are retried and dropped by that composer's outbox
//! (`ComposeIntent::Retry`/`Discard`), the only send path.

use std::cell::Ref;

use chrono::Utc;
use iced::Element;
use rocketchat::models::Message as RcMessage;
use rust_i18n::t;
use rustket_core::Workspace;
use rustket_core::timeline::{DeliveryState, TimelineItem};
use rustket_ui::widget::BannerKind;
use serde_json::json;

use super::actions::{self, Act};
use super::dialogs::{self, Dialog};
use super::viewer::{Viewer, ViewerMsg};
use crate::error::Res;
use crate::room::panel::Kind;
use crate::room::render::{self, RenderMsg};
use crate::room::{Action, ComposeIntent, Effect, UpdateCtx, ViewCtx};

/// Where the rows of a list come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The room timeline.
    Room,
    /// Thread `tmid` (its parent and replies).
    Thread(String),
}

#[derive(Debug, Clone)]
pub enum Msg {
    View(ViewerMsg),
    Act(String, Act),
    /// Open (`Some(mid)`) or close the "more" menu of a message.
    Menu(Option<String>),
    /// Add or remove (the opposite of what the row shows) reaction `emoji`
    /// on message `mid`.
    React(String, String),
    OpenThread(String),
    OpenRoom(String),
    /// `rooms.info` of a room the workspace does not have (a discussion the
    /// user is not in): opened as a preview with the Join bar.
    RoomFetched(Box<Res<crate::screens::directory::open::Opened>>),
    OpenUser(String),
    Retry(String),
    Discard(String),
    ActionDone(Act, Res<()>),
    CloseDialog,
    ConfirmDelete,
    Deleted(String, Res<()>),
    ReportText(String),
    SubmitReport,
    /// Tab of the who-reacted dialog: one emoji or all (`None`).
    ReactionsTab(Option<String>),
    /// Toggle message `mid` in the room timeline's selection (intercepted by
    /// the timeline, like `Act::Select`).
    Pick(String),
    Reported(String, Res<()>),
    /// `moderation.reportUser` of user `uid` finished.
    UserReported(String, Res<()>),
    /// An app action button of the message menu (`crate::uikit::buttons`).
    UiKit(Box<crate::uikit::UiKitMsg>),
    /// The reminder dialog's time picker.
    Remind(crate::later::when::Msg),
}

impl Msg {
    pub fn render(r: RenderMsg) -> Self {
        Msg::View(ViewerMsg::Render(r))
    }
}

pub struct Interactions {
    source: Source,
    pub viewer: Viewer,
    pub menu: Option<String>,
    dialog: Option<Dialog>,
}

fn toast_error(title: String, body: String) -> Effect {
    Effect::Toast(BannerKind::Error, title, body)
}

fn toast_ok(title: String) -> Effect {
    Effect::Toast(BannerKind::Success, title, String::new())
}

/// Message `mid` of `source` (a thread's parent included).
pub fn find_item(ws: &Workspace, rid: &str, source: &Source, mid: &str) -> Option<TimelineItem> {
    match source {
        Source::Room => ws.timeline(rid)?.get(mid).cloned(),
        Source::Thread(tmid) => {
            let t = ws.thread(tmid)?;
            if mid == tmid {
                return t.parent().map(|m| TimelineItem {
                    message: m.clone(),
                    state: DeliveryState::Sent,
                });
            }
            t.get(mid).cloned()
        }
    }
}

/// Message `mid` of `source` (a thread's parent included), borrowed.
fn find_message<'w>(
    ws: &'w Workspace,
    rid: &str,
    source: &Source,
    mid: &str,
) -> Option<&'w RcMessage> {
    match source {
        Source::Room => ws.timeline(rid)?.get(mid).map(|i| &i.message),
        Source::Thread(tmid) => {
            let t = ws.thread(tmid)?;
            if mid == tmid {
                return t.parent();
            }
            t.get(mid).map(|i| &i.message)
        }
    }
}

impl Interactions {
    pub fn new(source: Source) -> Self {
        Self {
            source,
            viewer: Viewer::new(),
            menu: None,
            dialog: None,
        }
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    fn item(&self, ctx: &UpdateCtx<'_>, mid: &str) -> Option<TimelineItem> {
        find_item(ctx.workspace, ctx.rid, &self.source, mid)
    }

    /// Whether a modal (dialog or lightbox) is open.
    pub fn has_overlay(&self) -> bool {
        self.dialog.is_some() || self.viewer.image_open()
    }

    /// The open dialog or lightbox with a key for the modal and the message
    /// that dismisses it.
    pub fn overlay<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<(u8, Element<'a, Msg>, Msg)> {
        match &self.dialog {
            Some(Dialog::Delete { busy, .. }) => {
                Some((1, dialogs::delete(*busy), Msg::CloseDialog))
            }
            Some(Dialog::Report {
                description, busy, ..
            }) => Some((2, dialogs::report(description, *busy), Msg::CloseDialog)),
            Some(Dialog::ReportUser {
                username,
                description,
                busy,
                ..
            }) => Some((
                6,
                dialogs::report_user(username, description, *busy),
                Msg::CloseDialog,
            )),
            Some(Dialog::Remind { mid, picker, .. }) => {
                let excerpt = find_item(ctx.workspace, ctx.rid, &self.source, mid)
                    .map(|i| crate::room::ForwardRef::of(&i.message).excerpt)
                    .unwrap_or_default();
                Some((4, dialogs::remind(excerpt, picker, ctx), Msg::CloseDialog))
            }
            Some(Dialog::Reactions { tab, .. }) => {
                let reacted = self.reacted(ctx.workspace, ctx.rid)?;
                Some((
                    5,
                    dialogs::reactions(&reacted, tab.as_deref(), ctx),
                    Msg::CloseDialog,
                ))
            }
            None => self
                .viewer
                .overlay(ctx)
                .map(|e| (3, e.map(Msg::View), Msg::View(ViewerMsg::CloseImage))),
        }
    }

    /// Who reacted, for the open reactions dialog: brought up to date with
    /// its message as it is now (recomputed only when the message changed).
    fn reacted(&self, ws: &Workspace, rid: &str) -> Option<Ref<'_, dialogs::Reacted>> {
        let Some(Dialog::Reactions { mid, reacted, .. }) = &self.dialog else {
            return None;
        };
        reacted
            .borrow_mut()
            .follow(find_message(ws, rid, &self.source, mid));
        Some(reacted.borrow())
    }

    /// Forgets state of messages that are gone (`contains` tells which exist).
    pub fn prune(&mut self, contains: impl Fn(&str) -> bool) {
        if let Some(
            Dialog::Delete { mid, .. }
            | Dialog::Report { mid, .. }
            | Dialog::Reactions { mid, .. }
            | Dialog::Remind { mid, .. },
        ) = &self.dialog
            && !contains(mid)
        {
            self.dialog = None;
        }
        if self.menu.as_deref().is_some_and(|m| !contains(m)) {
            self.menu = None;
        }
    }

    pub fn update(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        match msg {
            Msg::View(m) => self.viewer.update(m, ctx).map(Msg::View),
            Msg::Act(mid, act) => {
                self.menu = None;
                self.act(&mid, act, ctx)
            }
            Msg::Menu(m) => {
                self.menu = m;
                Action::none()
            }
            Msg::UiKit(m) => {
                self.menu = None;
                Action::effect(Effect::UiKit(m))
            }
            Msg::Remind(m) => {
                let Some(Dialog::Remind { picker, .. }) = &mut self.dialog else {
                    return Action::none();
                };
                let Some(picked) = picker.update(m, chrono::Local::now(), ctx.prefs.morning_hour())
                else {
                    return Action::none();
                };
                let Some(Dialog::Remind { mid, rid, tmid, .. }) = self.dialog.take() else {
                    return Action::none();
                };
                Action::effect(Effect::Reminder(match picked {
                    crate::later::when::Picked::At(at_ms) => {
                        rustket_core::reminders::ReminderEdit::Set {
                            rid,
                            tmid,
                            mid,
                            at_ms,
                        }
                    }
                    crate::later::when::Picked::Clear => {
                        rustket_core::reminders::ReminderEdit::Clear { mid }
                    }
                }))
            }
            Msg::React(mid, emoji) => {
                if !rustket_core::permissions::can_react(ctx.workspace, ctx.rid) {
                    return Action::none();
                }
                let should = rustket_core::reactions::should_react(
                    find_message(ctx.workspace, ctx.rid, &self.source, &mid),
                    ctx.workspace.username(),
                    &emoji,
                );
                Action::task(ctx.rest_task(
                    move |rest| async move { rest.react(&mid, &emoji, should).await },
                    |r| Msg::ActionDone(Act::React, r),
                ))
            }
            Msg::OpenThread(mid) => Action::effect(Effect::OpenPanel(Kind::Thread(mid))),
            Msg::OpenRoom(rid) => {
                if ctx.workspace.room(&rid).is_some() {
                    return Action::effect(Effect::OpenRoom(rid));
                }
                // Members of the parent may read and join its discussions,
                // like in the web client.
                use crate::screens::directory::open;
                Action::task(ctx.rest_task(
                    move |rest| open::resolve(rest, open::Target::Room(rid)),
                    |r| Msg::RoomFetched(Box::new(r)),
                ))
            }
            Msg::RoomFetched(r) => match *r {
                Ok(o) => {
                    let rid = crate::screens::directory::open::apply(ctx.workspace, o);
                    Action::effect(Effect::OpenRoom(rid))
                }
                Err(e) => Action::effect(toast_error(
                    t!("room_timeline.not_a_member").into_owned(),
                    e.user_text(),
                )),
            },
            Msg::OpenUser(u) => {
                if matches!(self.dialog, Some(Dialog::Reactions { .. })) {
                    self.dialog = None;
                }
                Action::effect(Effect::OpenPanel(Kind::UserInfo(u)))
            }
            Msg::ReactionsTab(tab) => {
                if let Some(Dialog::Reactions { tab: t, .. }) = &mut self.dialog {
                    *t = tab;
                }
                Action::none()
            }
            // The room timeline handles selection; nothing to do elsewhere.
            Msg::Pick(_) => Action::none(),
            Msg::Retry(mid) => Action::effect(Effect::Compose(ComposeIntent::Retry(mid))),
            Msg::Discard(mid) => Action::effect(Effect::Compose(ComposeIntent::Discard(mid))),
            Msg::ActionDone(act, r) => match r {
                Ok(()) => Action::none(),
                Err(e) => Action::effect(toast_error(
                    t!("room_timeline.action_failed", action = act.label()).into_owned(),
                    e.user_text(),
                )),
            },
            Msg::CloseDialog => {
                self.dialog = None;
                Action::none()
            }
            Msg::ConfirmDelete => {
                let Some(Dialog::Delete { mid, busy }) = &mut self.dialog else {
                    return Action::none();
                };
                *busy = true;
                let (rid, mid) = (ctx.rid.to_owned(), mid.clone());
                let done = mid.clone();
                Action::task(ctx.rest_task(
                    move |rest| async move { rest.delete_message(&rid, &mid).await },
                    move |r| Msg::Deleted(done.clone(), r),
                ))
            }
            Msg::Deleted(mid, r) => {
                if matches!(&self.dialog, Some(Dialog::Delete { mid: m, .. }) if *m == mid) {
                    self.dialog = None;
                }
                match r {
                    Ok(()) => Action::none(),
                    Err(e) => Action::effect(toast_error(
                        t!("room_timeline.delete_failed").into_owned(),
                        e.user_text(),
                    )),
                }
            }
            Msg::ReportText(s) => {
                if let Some(
                    Dialog::Report { description, .. } | Dialog::ReportUser { description, .. },
                ) = &mut self.dialog
                {
                    *description = s;
                }
                Action::none()
            }
            Msg::SubmitReport if matches!(self.dialog, Some(Dialog::ReportUser { .. })) => {
                let Some(Dialog::ReportUser {
                    uid,
                    description,
                    busy,
                    ..
                }) = &mut self.dialog
                else {
                    return Action::none();
                };
                if description.trim().is_empty() || *busy {
                    return Action::none();
                }
                *busy = true;
                let (uid, text) = (uid.clone(), description.trim().to_owned());
                let done = uid.clone();
                Action::task(ctx.rest_task(
                    move |rest| async move { rest.moderation_report_user(&uid, &text).await },
                    move |r| Msg::UserReported(done.clone(), r),
                ))
            }
            Msg::UserReported(uid, r) => {
                let ours = |d: &Option<Dialog>| matches!(d, Some(Dialog::ReportUser { uid: u, .. }) if *u == uid);
                match r {
                    Ok(()) => {
                        if ours(&self.dialog) {
                            self.dialog = None;
                        }
                        Action::effect(toast_ok(t!("moderation.user_reported").into_owned()))
                    }
                    Err(e) => {
                        if ours(&self.dialog)
                            && let Some(Dialog::ReportUser { busy, .. }) = &mut self.dialog
                        {
                            *busy = false;
                        }
                        Action::effect(toast_error(
                            t!("moderation.report_user_failed").into_owned(),
                            e.user_text(),
                        ))
                    }
                }
            }
            Msg::SubmitReport => {
                let Some(Dialog::Report {
                    mid,
                    description,
                    busy,
                }) = &mut self.dialog
                else {
                    return Action::none();
                };
                if description.trim().is_empty() || *busy {
                    return Action::none();
                }
                *busy = true;
                let body = json!({"messageId": mid, "description": description.trim()});
                let done = mid.clone();
                Action::task(ctx.rest_task(
                    move |rest| async move { rest.post_ok("chat.reportMessage", &body).await },
                    move |r| Msg::Reported(done.clone(), r),
                ))
            }
            Msg::Reported(mid, r) => match r {
                Ok(()) => {
                    if matches!(&self.dialog, Some(Dialog::Report { mid: m, .. }) if *m == mid) {
                        self.dialog = None;
                    }
                    Action::effect(toast_ok(t!("room_timeline.reported").into_owned()))
                }
                Err(e) => {
                    if let Some(Dialog::Report { mid: m, busy, .. }) = &mut self.dialog
                        && *m == mid
                    {
                        *busy = false;
                    }
                    Action::effect(toast_error(
                        t!("room_timeline.report_failed").into_owned(),
                        e.user_text(),
                    ))
                }
            },
        }
    }

    fn act(&mut self, mid: &str, act: Act, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        let Some(item) = self.item(ctx, mid) else {
            return Action::none();
        };
        if item.state != DeliveryState::Sent
            || !available(ctx.workspace, &self.source, &item.message, Utc::now()).contains(&act)
        {
            // The toolbar was built before a time limit or a permission changed.
            return Action::effect(toast_error(
                t!("room_timeline.action_unavailable").into_owned(),
                String::new(),
            ));
        }
        let m = item.message;
        let mid = mid.to_owned();
        // A reply follows its parent thread.
        let thread = m.tmid.clone().unwrap_or_else(|| mid.clone());
        let rest_act = |ctx: &UpdateCtx<'_>, act: Act| {
            let mid = mid.clone();
            let thread = thread.clone();
            Action::task(ctx.rest_task(
                move |rest| async move {
                    match act {
                        Act::Pin => rest.pin_message(&mid).await.map(|_| ()),
                        Act::Unpin => rest.unpin_message(&mid).await,
                        Act::Star => rest.star_message(&mid).await,
                        Act::Unstar => rest.unstar_message(&mid).await,
                        Act::Follow => rest.follow_message(&thread).await,
                        Act::Unfollow => rest.unfollow_message(&thread).await,
                        _ => Ok(()),
                    }
                },
                move |r| Msg::ActionDone(act, r),
            ))
        };
        match act {
            Act::React => Action::effect(Effect::Compose(ComposeIntent::React(mid))),
            Act::ReplyInThread => {
                Action::effect(Effect::Compose(ComposeIntent::ReplyInThread(mid)))
            }
            Act::Quote => Action::effect(Effect::Compose(ComposeIntent::Quote(mid))),
            Act::Edit => Action::effect(Effect::Compose(ComposeIntent::Edit(mid))),
            // The app leaves the room first, like the web client.
            Act::MarkUnread => Action::effect(Effect::MarkUnread(mid)),
            Act::StartDiscussion => Action::effect(Effect::StartDiscussion { pmid: Some(mid) }),
            // The app applies it to the sidebar at once and reverts a failure.
            Act::StarThread | Act::UnstarThread => Action::effect(Effect::StarThread {
                rid: m.rid.clone(),
                tmid: mid,
                on: act == Act::StarThread,
            }),
            Act::KeepInSidebar | Act::RemoveFromSidebar => match actions::kept_thread_of(&m) {
                Some(tmid) => Action::effect(Effect::KeepThread {
                    rid: m.rid.clone(),
                    tmid: tmid.to_owned(),
                    keep: act == Act::KeepInSidebar,
                }),
                None => Action::none(),
            },
            Act::CopyText => Action::task(iced::clipboard::write(render::plain_text(&m)))
                .with(toast_ok(t!("room_timeline.copied").into_owned())),
            Act::CopyLink => Action::task(iced::clipboard::write(actions::permalink(
                ctx.server,
                ctx.workspace,
                &m,
            )))
            .with(toast_ok(t!("room_timeline.link_copied").into_owned())),
            Act::Delete => {
                self.dialog = Some(Dialog::Delete { mid, busy: false });
                Action::none()
            }
            Act::Reactions => {
                self.dialog = Some(Dialog::Reactions {
                    mid,
                    tab: None,
                    reacted: Default::default(),
                });
                Action::none()
            }
            Act::Forward => Action::effect(Effect::Forward(vec![crate::room::ForwardRef::of(&m)])),
            // The room timeline intercepts it before it gets here.
            Act::Select => Action::none(),
            Act::Report => {
                self.dialog = Some(Dialog::Report {
                    mid,
                    description: String::new(),
                    busy: false,
                });
                Action::task(iced::widget::operation::focus(dialogs::REPORT_INPUT_ID))
            }
            Act::ReportUser => {
                self.dialog = Some(Dialog::ReportUser {
                    uid: m.u.id.clone(),
                    username: m.u.username.clone().unwrap_or_default(),
                    description: String::new(),
                    busy: false,
                });
                Action::task(iced::widget::operation::focus(dialogs::REPORT_INPUT_ID))
            }
            Act::Remind | Act::EditReminder => {
                let current = ctx.workspace.reminders().get(&mid).map(|r| r.at_ms);
                self.dialog = Some(Dialog::Remind {
                    rid: m.rid.clone(),
                    tmid: m.tmid.clone(),
                    mid,
                    picker: crate::later::when::WhenPicker::new(
                        crate::later::when::Kind::Reminder,
                        current,
                    ),
                });
                Action::none()
            }
            Act::LaterDone | Act::LaterReopen => {
                Action::effect(Effect::Later(rustket_core::later::LaterEdit::Status {
                    rid: m.rid.clone(),
                    mid,
                    ts_ms: rustket_core::later::ts_ms(&m),
                    status: if act == Act::LaterDone {
                        rustket_core::later::LaterStatus::Done
                    } else {
                        rustket_core::later::LaterStatus::InProgress
                    },
                }))
            }
            // Later follows the star: an older message than Later's seed
            // goes to In progress explicitly, an unstarred one leaves.
            Act::Star => {
                rest_act(ctx, act).with(Effect::Later(rustket_core::later::LaterEdit::Status {
                    rid: m.rid.clone(),
                    mid: mid.clone(),
                    ts_ms: rustket_core::later::ts_ms(&m),
                    status: rustket_core::later::LaterStatus::InProgress,
                }))
            }
            Act::Unstar => {
                rest_act(ctx, act).with(Effect::Later(rustket_core::later::LaterEdit::Forget {
                    mid: mid.clone(),
                }))
            }
            Act::Pin | Act::Unpin | Act::Follow | Act::Unfollow => rest_act(ctx, act),
        }
    }
}

/// Actions on `m` in a list of `source`: the thread view does not offer
/// "reply in thread" (its composer is right there) nor "start a discussion"
/// (the web client's `threads` context does not have it).
pub fn available(
    ws: &Workspace,
    source: &Source,
    m: &RcMessage,
    now: chrono::DateTime<Utc>,
) -> Vec<Act> {
    let mut acts = actions::available(ws, m, now);
    crate::e2e::room::filter_actions(ws, m, &mut acts);
    if matches!(source, Source::Thread(_)) {
        acts.retain(|a| !matches!(a, Act::ReplyInThread | Act::StartDiscussion | Act::Select));
    }
    acts
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::RcDate;
    use rocketchat::models::UserRef;

    fn reply(id: &str, tmid: &str) -> RcMessage {
        RcMessage {
            id: id.into(),
            rid: "r".into(),
            msg: id.into(),
            tmid: Some(tmid.into()),
            ts: RcDate::from_millis(1_800_000_000_000),
            u: UserRef {
                id: "me".into(),
                username: Some("me".into()),
                name: None,
            },
            ..Default::default()
        }
    }

    #[test]
    fn thread_source_finds_parent_and_replies() {
        let mut ws = Workspace::new();
        ws.open_thread("r", "p");
        let mut parent = reply("p", "x");
        parent.tmid = None;
        ws.apply_message(parent);
        ws.apply_message(reply("a", "p"));
        let src = Source::Thread("p".into());
        assert_eq!(
            find_item(&ws, "r", &src, "p").map(|i| i.message.id),
            Some("p".to_owned())
        );
        assert!(find_item(&ws, "r", &src, "a").is_some());
        assert!(find_item(&ws, "r", &Source::Room, "a").is_none());
    }

    #[test]
    fn retry_and_discard_go_to_the_composer() {
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = Workspace::new();
        ws.open_thread("r", "p");
        let mut m = reply("local", "p");
        m.temp = Some(true);
        ws.add_pending(m);
        ws.mark_pending_failed("r", Some("p"), "local", "boom");
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut i = Interactions::new(Source::Thread("p".into()));
        let a = i.update(Msg::Retry("local".into()), &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::Compose(ComposeIntent::Retry(m))] if m == "local"
        ));
        let a = i.update(Msg::Discard("local".into()), &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::Compose(ComposeIntent::Discard(m))] if m == "local"
        ));
        // Nothing changed here: the composer's outbox owns the message.
        assert_eq!(ctx.workspace.pending_messages("r").len(), 1);
    }
    #[test]
    fn discussion_not_joined_opens_as_a_preview() {
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = Workspace::new();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut i = Interactions::new(Source::Room);
        // Unknown room: fetched (no "not a member" dead end).
        let a = i.update(Msg::OpenRoom("d1".into()), &mut ctx);
        assert!(a.effects.is_empty());
        let room: rocketchat::models::Room = serde_json::from_value(json!({
            "_id": "d1", "t": "c", "name": "disc", "prid": "r"
        }))
        .unwrap();
        let a = i.update(
            Msg::RoomFetched(Box::new(Ok(crate::screens::directory::open::Opened {
                room,
                sub: None,
            }))),
            &mut ctx,
        );
        assert!(matches!(a.effects.as_slice(), [Effect::OpenRoom(r)] if r == "d1"));
        assert!(ctx.workspace.room("d1").is_some());
        assert!(ctx.workspace.subscription("d1").is_none());
    }

    #[test]
    fn keep_in_sidebar_on_a_reply_keeps_its_thread() {
        use rocketchat::models::{Room, RoomType, Setting, Subscription, User};
        use rustket_core::config::ThreadsMode;
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let ts = RcDate::from_millis(1_800_000_000_000);
        let mut ws = Workspace::new();
        ws.apply_initial(rustket_core::sync::InitialData {
            me: User {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            },
            subscriptions: vec![Subscription {
                id: "s1".into(),
                rid: "r".into(),
                name: "dev".into(),
                t: RoomType::Channel,
                open: true,
                updated_at: ts,
                ..Default::default()
            }],
            rooms: vec![Room {
                id: "r".into(),
                t: RoomType::Channel,
                name: Some("dev".into()),
                updated_at: ts,
                ..Default::default()
            }],
            settings: vec![Setting {
                id: "Threads_enabled".into(),
                value: json!(true),
                ..Default::default()
            }],
            next_since: ts,
            ..Default::default()
        });
        ws.set_thread_config(ThreadsMode::UnreadKept, []);
        ws.open_thread("r", "p");
        ws.apply_message(reply("a", "p"));
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut i = Interactions::new(Source::Thread("p".into()));
        let a = i.update(Msg::Act("a".into(), Act::KeepInSidebar), &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::KeepThread { rid, tmid, keep: true }] if rid == "r" && tmid == "p"
        ));
        // Not offered (already kept): refused with a toast, no effect.
        ctx.workspace
            .set_thread_config(ThreadsMode::UnreadKept, [("r", "p")]);
        let a = i.update(Msg::Act("a".into(), Act::KeepInSidebar), &mut ctx);
        assert!(matches!(a.effects.as_slice(), [Effect::Toast(..)]));
        let a = i.update(Msg::Act("a".into(), Act::RemoveFromSidebar), &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::KeepThread { tmid, keep: false, .. }] if tmid == "p"
        ));
        // Starring the parent goes through the app (applied to the sidebar
        // at once).
        ctx.workspace.set_starred_threads(true);
        let mut parent = reply("p", "p");
        parent.tmid = None;
        parent.tcount = Some(1);
        ctx.workspace.apply_message(parent);
        let a = i.update(Msg::Act("p".into(), Act::StarThread), &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::StarThread { rid, tmid, on: true }] if rid == "r" && tmid == "p"
        ));
    }

    /// A workspace with room `r` (joined) and its timeline open.
    fn joined() -> Workspace {
        use rocketchat::models::{Room, RoomType, Subscription, User};
        let ts = RcDate::from_millis(1_800_000_000_000);
        let mut ws = Workspace::new();
        ws.apply_initial(rustket_core::sync::InitialData {
            me: User {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            },
            subscriptions: vec![Subscription {
                id: "s1".into(),
                rid: "r".into(),
                name: "dev".into(),
                t: RoomType::Channel,
                open: true,
                updated_at: ts,
                ..Default::default()
            }],
            rooms: vec![Room {
                id: "r".into(),
                t: RoomType::Channel,
                name: Some("dev".into()),
                updated_at: ts,
                ..Default::default()
            }],
            next_since: ts,
            ..Default::default()
        });
        ws.open_room("r");
        ws
    }

    #[test]
    fn who_reacted_and_forward() {
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = joined();
        let mut m = reply("m1", "x");
        m.tmid = None;
        m.u.id = "bob".into();
        m.u.username = Some("bob".into());
        m.msg = "first line\nsecond".into();
        m.reactions =
            Some(serde_json::from_value(json!({":tada:": {"usernames": ["alice"]}})).unwrap());
        ws.apply_message(m);
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut i = Interactions::new(Source::Room);
        let _ = i.update(Msg::Act("m1".into(), Act::Reactions), &mut ctx);
        assert!(i.has_overlay());
        let _ = i.update(Msg::ReactionsTab(Some(":tada:".into())), &mut ctx);
        assert!(matches!(
            &i.dialog,
            Some(Dialog::Reactions { mid, tab: Some(tab), .. }) if mid == "m1" && tab == ":tada:"
        ));
        assert_eq!(i.reacted(ctx.workspace, "r").unwrap().groups.len(), 1);
        // A user's profile replaces the dialog.
        let a = i.update(Msg::OpenUser("alice".into()), &mut ctx);
        assert!(!i.has_overlay());
        assert!(
            matches!(a.effects.as_slice(), [Effect::OpenPanel(Kind::UserInfo(u))] if u == "alice")
        );
        // A deleted message closes it.
        let _ = i.update(Msg::Act("m1".into(), Act::Reactions), &mut ctx);
        i.prune(|_| false);
        assert!(!i.has_overlay());
        // Forward asks the app for a target with the message's reference.
        let a = i.update(Msg::Act("m1".into(), Act::Forward), &mut ctx);
        let [Effect::Forward(refs)] = a.effects.as_slice() else {
            panic!("{:?}", a.effects);
        };
        assert_eq!(
            refs[..],
            [crate::room::ForwardRef {
                rid: "r".into(),
                mid: "m1".into(),
                author: "bob".into(),
                excerpt: "first line".into(),
            }]
        );
    }

    /// A tab of the reactions dialog lists at most 200 reactors and counts
    /// the rest; a short list is whole.
    #[test]
    fn reactions_dialog_lists_at_most_200() {
        let users: Vec<String> = (0..450).map(|i| format!("u{i}")).collect();
        let mut m = reply("m1", "x");
        m.reactions = Some(
            serde_json::from_value(json!({
                ":tada:": {"usernames": users},
                ":eyes:": {"usernames": ["u1", "solo"]},
            }))
            .unwrap(),
        );
        let presence = rustket_core::presence::Presence::new();
        let mut reacted = dialogs::Reacted::default();
        reacted.follow(Some(&m));
        let (rows, more) = dialogs::reactor_rows(&reacted, None, &presence);
        assert_eq!((rows.len(), more), (dialogs::DIALOG_REACTORS, 451 - 200));
        assert_eq!(rows[1].username, "u1");
        assert_eq!(rows[1].emojis, [":tada:".to_owned(), ":eyes:".to_owned()]);
        let (rows, more) = dialogs::reactor_rows(&reacted, Some(":tada:"), &presence);
        assert_eq!((rows.len(), more), (200, 250));
        assert!(rows.iter().all(|r| r.emojis.is_empty()));
        let (rows, more) = dialogs::reactor_rows(&reacted, Some(":eyes:"), &presence);
        assert_eq!((rows.len(), more), (2, 0));
    }

    /// The test workspace of [`joined`] with message `m1` reacted to as
    /// `reactions` says, at `_updatedAt` `at`.
    fn reacted_message(ws: &mut Workspace, reactions: serde_json::Value, at: i64) {
        let mut m = reply("m1", "x");
        m.tmid = None;
        m.updated_at = RcDate::from_millis(at);
        m.reactions = Some(serde_json::from_value(reactions).unwrap());
        ws.apply_message(m);
    }

    /// The usernames the open reactions dialog lists in `tab`, as a view
    /// pass sees them, with their names.
    fn listed(
        i: &Interactions,
        ws: &Workspace,
        tab: Option<&str>,
    ) -> Vec<(String, Option<String>)> {
        let reacted = i.reacted(ws, "r").unwrap();
        let (rows, _) = dialogs::reactor_rows(&reacted, tab, ws.presence());
        rows.iter()
            .map(|r| (r.username.to_owned(), r.name.map(str::to_owned)))
            .collect()
    }

    /// The dialog follows its message while it is open: a reaction added
    /// or removed shows, a message that is gone shows empty groups.
    #[test]
    fn reactions_dialog_follows_the_message() {
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = joined();
        reacted_message(&mut ws, json!({":tada:": {"usernames": ["alice"]}}), 1);
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut i = Interactions::new(Source::Room);
        let _ = i.update(Msg::Act("m1".into(), Act::Reactions), &mut ctx);
        let users = |i: &Interactions, ws: &Workspace, tab| -> Vec<String> {
            listed(i, ws, tab).into_iter().map(|(u, _)| u).collect()
        };
        assert_eq!(users(&i, ctx.workspace, None), ["alice"]);
        // Added: bob to the same emoji in the same server millisecond (the
        // emoji count and `_updatedAt` stay).
        reacted_message(
            ctx.workspace,
            json!({":tada:": {"usernames": ["alice", "bob"]}}),
            1,
        );
        assert_eq!(users(&i, ctx.workspace, None), ["alice", "bob"]);
        // Added: carol to the same emoji, at a new `_updatedAt`.
        reacted_message(
            ctx.workspace,
            json!({":tada:": {"usernames": ["alice", "bob", "carol"]}}),
            2,
        );
        assert_eq!(users(&i, ctx.workspace, None), ["alice", "bob", "carol"]);
        assert_eq!(
            users(&i, ctx.workspace, Some(":tada:")),
            ["alice", "bob", "carol"]
        );
        // Removed: alice's reaction.
        reacted_message(
            ctx.workspace,
            json!({":tada:": {"usernames": ["bob", "carol"]}}),
            3,
        );
        assert_eq!(users(&i, ctx.workspace, None), ["bob", "carol"]);
        assert_eq!(i.reacted(ctx.workspace, "r").unwrap().total, 2);
        // Swapped: carol's reaction for dave's at a new `_updatedAt` (both
        // counts stay).
        reacted_message(
            ctx.workspace,
            json!({":tada:": {"usernames": ["bob", "dave"]}}),
            4,
        );
        assert_eq!(users(&i, ctx.workspace, None), ["bob", "dave"]);
        // Moved: dave's reaction to a new emoji in the same millisecond (the
        // number of reactions stays).
        reacted_message(
            ctx.workspace,
            json!({":tada:": {"usernames": ["bob"]}, ":eyes:": {"usernames": ["dave"]}}),
            4,
        );
        assert_eq!(users(&i, ctx.workspace, Some(":eyes:")), ["dave"]);
        // Gone from the timeline: empty groups, as before the dialog kept them.
        ctx.workspace.apply_message_deleted("r", "m1");
        let reacted = i.reacted(ctx.workspace, "r").unwrap();
        assert!(reacted.groups.is_empty() && reacted.everyone.is_empty());
        assert_eq!(reacted.total, 0);
    }

    /// A real name the client learns after the dialog opened is shown in
    /// the row; the message's own name for a reaction comes first.
    #[test]
    fn reactions_dialog_shows_names_learned_later() {
        let mut ws = joined();
        reacted_message(
            &mut ws,
            json!({
                ":tada:": {"usernames": ["carol", "dave"]},
                ":eyes:": {"usernames": ["dave"], "names": ["Dave D"]},
            }),
            1,
        );
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut i = Interactions::new(Source::Room);
        let _ = i.update(Msg::Act("m1".into(), Act::Reactions), &mut ctx);
        let named = |n: &str, name: Option<&str>| (n.to_owned(), name.map(str::to_owned));
        assert_eq!(
            listed(&i, ctx.workspace, None),
            [named("carol", None), named("dave", Some("Dave D"))]
        );
        let summary = |id: &str, name: &str| rocketchat::models::UserSummary {
            id: format!("u-{id}"),
            username: Some(id.into()),
            name: Some(name.into()),
            ..Default::default()
        };
        ctx.workspace.apply_delta(rustket_core::sync::DeltaData {
            presence: vec![summary("carol", "Carol C"), summary("dave", "Dave P")],
            ..Default::default()
        });
        let computed = i.reacted(ctx.workspace, "r").unwrap().computed();
        // As the dialog always did: dave's first reaction (:tada:) has no
        // name of the message's, so the known one wins in "All".
        assert_eq!(
            listed(&i, ctx.workspace, None),
            [
                named("carol", Some("Carol C")),
                named("dave", Some("Dave P"))
            ]
        );
        assert_eq!(
            listed(&i, ctx.workspace, Some(":eyes:")),
            [named("dave", Some("Dave D"))]
        );
        // Names are read per view pass; the groups are not recomputed.
        assert_eq!(i.reacted(ctx.workspace, "r").unwrap().computed(), computed);
    }

    /// The groups are computed once per change of the message, not on a
    /// view pass that finds it unchanged; a second dialog starts afresh.
    #[test]
    fn reactions_dialog_recomputes_once_per_change() {
        let mut ws = joined();
        reacted_message(&mut ws, json!({":tada:": {"usernames": ["alice"]}}), 1);
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut i = Interactions::new(Source::Room);
        {
            let mut ctx = UpdateCtx {
                server_id: &sid,
                server: &url,
                rid: "r",
                workspace: &mut ws,
                session: None,
                images: &images,
                prefs: &prefs,
            };
            let _ = i.update(Msg::Act("m1".into(), Act::Reactions), &mut ctx);
        }
        let view = |i: &Interactions, ws: &Workspace| {
            let vctx = ViewCtx {
                server_id: &sid,
                server: &url,
                rid: "r",
                workspace: ws,
                images: &images,
                prefs: &prefs,
                connected: true,
                panel: None,
                now: std::time::Instant::now(),
            };
            assert!(matches!(i.overlay(&vctx), Some((5, _, _))));
        };
        let computed = |i: &Interactions| match &i.dialog {
            Some(Dialog::Reactions { reacted, .. }) => reacted.borrow().computed(),
            _ => panic!("no reactions dialog"),
        };
        for _ in 0..5 {
            view(&i, &ws);
        }
        assert_eq!(computed(&i), 1);
        // A new version: once.
        reacted_message(
            &mut ws,
            json!({":tada:": {"usernames": ["alice", "bob"]}}),
            2,
        );
        for _ in 0..3 {
            view(&i, &ws);
        }
        assert_eq!(computed(&i), 2);
        // The same `_updatedAt` with another emoji: once more.
        reacted_message(
            &mut ws,
            json!({":tada:": {"usernames": ["alice", "bob"]}, ":eyes:": {"usernames": ["bob"]}}),
            2,
        );
        view(&i, &ws);
        view(&i, &ws);
        assert_eq!(computed(&i), 3);
        assert_eq!(i.reacted(&ws, "r").unwrap().groups.len(), 2);
        // The same `_updatedAt` with one more reaction to an emoji that
        // stays: once more.
        reacted_message(
            &mut ws,
            json!({":tada:": {"usernames": ["alice", "bob"]}, ":eyes:": {"usernames": ["bob", "alice"]}}),
            2,
        );
        view(&i, &ws);
        view(&i, &ws);
        assert_eq!(computed(&i), 4);
        assert_eq!(i.reacted(&ws, "r").unwrap().total, 4);
        // Gone: once, to empty groups.
        ws.apply_message_deleted("r", "m1");
        view(&i, &ws);
        view(&i, &ws);
        assert_eq!(computed(&i), 5);
    }

    /// Remind me… opens the dialog; a preset sets the reminder. With one
    /// set the entry is Edit reminder… and the dialog's Remove clears it;
    /// a deleted message closes the dialog.
    #[test]
    fn the_reminder_dialog_sets_and_clears() {
        use crate::later::when;
        use rustket_core::reminders::{Preset, ReminderBlob, ReminderEdit};
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = joined();
        let mut m = reply("m1", "x");
        m.tmid = None;
        m.u.id = "bob".into();
        ws.apply_message(m);
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut i = Interactions::new(Source::Room);
        let _ = i.update(Msg::Act("m1".into(), Act::Remind), &mut ctx);
        assert!(matches!(i.dialog, Some(Dialog::Remind { .. })));
        let before = chrono::Utc::now().timestamp_millis();
        let a = i.update(Msg::Remind(when::Msg::Preset(Preset::In1Hour)), &mut ctx);
        let [
            Effect::Reminder(ReminderEdit::Set {
                mid,
                rid,
                tmid,
                at_ms,
            }),
        ] = a.effects.as_slice()
        else {
            panic!("{:?}", a.effects);
        };
        assert_eq!((mid.as_str(), rid.as_str(), tmid), ("m1", "r", &None));
        assert!(*at_ms >= before + 3_600_000 && *at_ms < before + 3_660_000);
        assert!(i.dialog.is_none());
        // Stored: Remind me… is not offered, Edit reminder… is.
        let mut blob = ReminderBlob::default();
        let set = ReminderEdit::Set {
            rid: "r".into(),
            tmid: None,
            mid: "m1".into(),
            at_ms: *at_ms,
        };
        blob.edit(&ReminderBlob::default(), &set, before, "dev")
            .unwrap();
        ctx.workspace.set_reminder_overlay(blob);
        let a = i.update(Msg::Act("m1".into(), Act::Remind), &mut ctx);
        assert!(matches!(a.effects.as_slice(), [Effect::Toast(..)]));
        let _ = i.update(Msg::Act("m1".into(), Act::EditReminder), &mut ctx);
        let a = i.update(Msg::Remind(when::Msg::Clear), &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::Reminder(ReminderEdit::Clear { mid })] if mid == "m1"
        ));
        // A deleted message closes the dialog.
        let _ = i.update(Msg::Act("m1".into(), Act::EditReminder), &mut ctx);
        assert!(i.has_overlay());
        i.prune(|_| false);
        assert!(!i.has_overlay());
    }

    #[test]
    fn threads_offer_forward_but_not_select() {
        let ws = joined();
        let mut m = reply("a", "p");
        m.u.id = "bob".into();
        let now = chrono::DateTime::from_timestamp_millis(1_800_000_000_000).unwrap();
        let room = available(&ws, &Source::Room, &m, now);
        assert!(room.contains(&Act::Forward) && room.contains(&Act::Select));
        let thread = available(&ws, &Source::Thread("p".into()), &m, now);
        assert!(thread.contains(&Act::Forward) && !thread.contains(&Act::Select));
        // No reactions, no "Who reacted".
        assert!(!room.contains(&Act::Reactions));
    }
}
