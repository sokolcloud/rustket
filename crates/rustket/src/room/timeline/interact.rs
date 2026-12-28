//! Message row interactions shared by the room timeline and the thread
//! view: the actions menu, permission-gated message actions, retry/discard
//! of failed sends, delete/report dialogs and the body [`Viewer`].
//!
//! Composer requests (`Effect::Compose`) are returned to the owner, which
//! routes them to its composer (the room's or the thread's); failed sends
//! are retried and dropped by that composer's outbox
//! (`ComposeIntent::Retry`/`Discard`), the only send path.

use std::cell::Ref;

use crate::i18n::t;
use chrono::Utc;
use iced::Element;
use rocketchat::models::Message as RcMessage;
use rustket_core::Workspace;
use rustket_core::moderation::report_description;
use rustket_core::timeline::{DeliveryState, TimelineItem};
use rustket_ui::widget::BannerKind;
use serde_json::json;

use super::actions::{self, Act};
use super::dialogs::{self, Dialog};
use super::pictures;
use super::viewer::{Viewer, ViewerMsg, opens_image};
use crate::error::Res;
use crate::room::panel::Kind;
use crate::room::render::{self, RenderMsg};
use crate::room::{Action, ComposeIntent, Effect, ForwardRef, UpdateCtx, ViewCtx};
use crate::screens::directory::open;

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
    /// "Reply in direct message" to a message of the person `uid`, again.
    ReplyInDm {
        uid: String,
        quote: ForwardRef,
    },
    /// The direct message asked for by "Reply in direct message" `seq`.
    DmReady {
        seq: u64,
        result: Box<Res<open::Direct>>,
    },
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
    /// The readers of `mid`, asked for by the read receipts dialog's load `seq`.
    ReceiptsLoaded {
        mid: String,
        seq: u64,
        result: Res<Vec<rocketchat::models::ReadReceipt>>,
    },
    ReceiptsRetry,
    /// The read receipts dialog's filter.
    ReceiptsFilter(String),
    /// "Show more" in the read receipts dialog.
    ReceiptsMore,
    /// The room's first members and their count, asked for with the read
    /// receipts dialog's load `seq` of `mid`.
    ReceiptsMembers {
        mid: String,
        seq: u64,
        result: Res<(Vec<rocketchat::models::UserSummary>, u64)>,
    },
    /// A tab of the read receipts dialog.
    ReceiptsTab(dialogs::ReceiptsTab),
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
    /// The reply waiting for its direct message.
    dm: Option<DmReply>,
    /// Loads of the read receipts dialog and direct messages asked for so far
    /// (their `seq`), counted from this list's own base ([`RECEIPTS_BASE`]).
    receipts_seq: u64,
}

/// "Reply in direct message" whose direct message is asked of the server.
struct DmReply {
    seq: u64,
    /// The message's author.
    uid: String,
    quote: ForwardRef,
}

/// Lists made so far: each counts its dialog loads from its own base, so a
/// room view opened again never takes an answer meant for the view before it
/// (room tasks carry the room, not the view).
static RECEIPTS_BASE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
            dm: None,
            receipts_seq: RECEIPTS_BASE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) << 32,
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
            Some(Dialog::ReadReceipts {
                mid,
                state,
                filter,
                shown,
                tab,
                members,
                ..
            }) => {
                let m = find_message(ctx.workspace, ctx.rid, &self.source, mid);
                let unread = m.is_some_and(|m| m.unread == Some(true));
                let members = members_view(m, state, members, ctx);
                Some((
                    7,
                    dialogs::read_receipts_with_members(
                        state, unread, filter, *shown, *tab, members, ctx,
                    ),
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

    /// Tells the open lightbox which pictures the list has now.
    pub(crate) fn follow_pictures(&mut self, ctx: &UpdateCtx<'_>) {
        if !self.viewer.goes_along() {
            return;
        }
        let row = pictures::of_source(
            ctx.workspace,
            ctx.rid,
            &self.source,
            ctx.server,
            &self.viewer.render,
            &ctx.prefs.hidden_words,
            &self.viewer.collapse,
        );
        if let Some(row) = row {
            self.viewer.follow(row, ctx);
        }
    }

    /// Forgets state of messages that are gone (`contains` tells which exist).
    pub fn prune(&mut self, contains: impl Fn(&str) -> bool) {
        if let Some(
            Dialog::Delete { mid, .. }
            | Dialog::Report { mid, .. }
            | Dialog::Reactions { mid, .. }
            | Dialog::Remind { mid, .. }
            | Dialog::ReadReceipts { mid, .. },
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
            Msg::View(m) => {
                let opens = opens_image(&m);
                let a = self.viewer.update(m, ctx).map(Msg::View);
                if opens {
                    self.follow_pictures(ctx);
                }
                a
            }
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
            Msg::DmReady { seq, result } => {
                // Not for a list opened since, nor once another reply was
                // asked for.
                let Some(wanted) = self.dm.take_if(|w| w.seq == seq) else {
                    return Action::none();
                };
                let DmReply { uid, quote, .. } = wanted;
                Action::effect(match *result {
                    Ok(d) => match open::direct_room(ctx.workspace, d) {
                        Ok(dm) => Effect::ReplyInDm { dm, quote },
                        Err(text) => Effect::ReplyInDmFailed { text, retry: None },
                    },
                    Err(e) => Effect::ReplyInDmFailed {
                        text: e.user_text(),
                        retry: Some((uid, quote)),
                    },
                })
            }
            Msg::ReplyInDm { uid, quote } => self.reply_in_dm(uid, quote, ctx),
            Msg::OpenUser(u) => {
                if matches!(
                    self.dialog,
                    Some(Dialog::Reactions { .. } | Dialog::ReadReceipts { .. })
                ) {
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
            Msg::ReceiptsLoaded { mid, seq, result } => {
                let Some(Dialog::ReadReceipts {
                    mid: open,
                    seq: current,
                    state,
                    ..
                }) = &mut self.dialog
                else {
                    return Action::none();
                };
                if *open != mid || *current != seq {
                    return Action::none();
                }
                *state = match result {
                    Ok(list) => {
                        let author = find_message(ctx.workspace, ctx.rid, &self.source, &mid)
                            .map(|m| m.u.id.as_str())
                            .unwrap_or_default();
                        dialogs::ReceiptsState::Loaded(rustket_core::receipts::Readers::new(
                            list, author,
                        ))
                    }
                    Err(f) => {
                        let why = rustket_core::receipts::classify(f.error());
                        let text = receipts_error_text(why, f.error(), ctx.session.is_some());
                        dialogs::ReceiptsState::Failed(why, text)
                    }
                };
                // Read by everyone while the list was on its way.
                self.follow_receipts(ctx)
            }
            Msg::ReceiptsRetry => {
                let Some(Dialog::ReadReceipts {
                    mid,
                    seq,
                    state,
                    loaded_unread,
                    members,
                    ..
                }) = &mut self.dialog
                else {
                    return Action::none();
                };
                // A second click while the first retry loads.
                if !matches!(state, dialogs::ReceiptsState::Failed(..)) {
                    return Action::none();
                }
                *loaded_unread = find_message(ctx.workspace, ctx.rid, &self.source, mid)
                    .is_some_and(|m| m.unread == Some(true));
                self.receipts_seq += 1;
                *seq = self.receipts_seq;
                *state = dialogs::ReceiptsState::Loading;
                // The members too when they failed as well.
                let again = *loaded_unread && *members == dialogs::MembersState::Failed;
                if again {
                    *members = dialogs::MembersState::Loading(*seq);
                }
                fetch_receipts_with(ctx, mid.clone(), *seq, again)
            }
            Msg::ReceiptsFilter(text) => {
                if let Some(Dialog::ReadReceipts { filter, shown, .. }) = &mut self.dialog {
                    *filter = text;
                    *shown = dialogs::DIALOG_RECEIPTS;
                }
                Action::none()
            }
            Msg::ReceiptsMore => {
                if let Some(Dialog::ReadReceipts { shown, .. }) = &mut self.dialog {
                    *shown = shown.saturating_add(dialogs::DIALOG_RECEIPTS);
                }
                Action::none()
            }
            Msg::ReceiptsMembers { mid, seq, result } => {
                if let Some(Dialog::ReadReceipts {
                    mid: open, members, ..
                }) = &mut self.dialog
                    && *open == mid
                    && *members == dialogs::MembersState::Loading(seq)
                {
                    *members = match result {
                        Ok((list, total)) => dialogs::MembersState::Loaded(list, total),
                        Err(e) => {
                            tracing::debug!(error = %e, "room members for read receipts failed");
                            dialogs::MembersState::Failed
                        }
                    };
                }
                Action::none()
            }
            Msg::ReceiptsTab(to) => {
                if let Some(Dialog::ReadReceipts { tab, .. }) = &mut self.dialog {
                    *tab = to;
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
                    // The timelines wait for the server's event.
                    Ok(()) => {
                        ctx.workspace.note_deleted(ctx.rid, &mid);
                        Action::none()
                    }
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
                let Some(text) = report_description(description).filter(|_| !*busy) else {
                    return Action::none();
                };
                let (uid, text) = (uid.clone(), text.to_owned());
                *busy = true;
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
                let Some(text) = report_description(description).filter(|_| !*busy) else {
                    return Action::none();
                };
                let body = json!({"messageId": mid, "description": text});
                *busy = true;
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

    /// Opens the direct message with the author `uid` of a message with it
    /// quoted: one the user is in at once, otherwise once the server made it
    /// (or brought a hidden one back). A second message of the same author meanwhile takes
    /// the first one's place without another request; one of another author
    /// lets the first answer go.
    fn reply_in_dm(&mut self, uid: String, quote: ForwardRef, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        if let Some(dm) = open::direct_here(ctx.workspace, &uid) {
            self.dm = None;
            return Action::effect(Effect::ReplyInDm { dm, quote });
        }
        if let Some(w) = self.dm.as_mut().filter(|w| w.uid == uid) {
            w.quote = quote;
            return Action::none();
        }
        self.receipts_seq += 1;
        let seq = self.receipts_seq;
        let task = open::direct(ctx, &uid, move |r| Msg::DmReady {
            seq,
            result: Box::new(r),
        });
        self.dm = Some(DmReply { seq, uid, quote });
        Action::task(task)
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
            Act::ReplyInDm => self.reply_in_dm(m.u.id.clone(), ForwardRef::of(&m), ctx),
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
            // A cut message copies its kept beginning and says so.
            Act::CopyText => Action::task(iced::clipboard::write(render::plain_text(&m)))
                .with(toast_ok(actions::copied_toast(&m))),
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
            Act::ReadReceipts => {
                self.receipts_seq += 1;
                let seq = self.receipts_seq;
                self.dialog = Some(Dialog::ReadReceipts {
                    mid: mid.clone(),
                    seq,
                    state: dialogs::ReceiptsState::Loading,
                    loaded_unread: m.unread == Some(true),
                    filter: String::new(),
                    shown: dialogs::DIALOG_RECEIPTS,
                    tab: dialogs::ReceiptsTab::Read,
                    members: if m.unread == Some(true) {
                        dialogs::MembersState::Loading(seq)
                    } else {
                        dialogs::MembersState::None
                    },
                });
                fetch_receipts_with(ctx, mid, seq, m.unread == Some(true))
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
            // (Not for ids Later cannot record: the star alone.)
            Act::Star if !actions::later_ids(&m) => rest_act(ctx, act),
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

impl Interactions {
    /// Asks the read receipts dialog's list again, once, when its message
    /// turned read by everyone after the list was asked for.
    pub fn follow_receipts(&mut self, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        let Some(Dialog::ReadReceipts {
            mid,
            seq,
            state,
            loaded_unread,
            ..
        }) = &mut self.dialog
        else {
            return Action::none();
        };
        let read = find_message(ctx.workspace, ctx.rid, &self.source, mid)
            .is_some_and(|m| m.unread != Some(true));
        if !*loaded_unread || !read {
            return Action::none();
        }
        *loaded_unread = false;
        self.receipts_seq += 1;
        *seq = self.receipts_seq;
        *state = dialogs::ReceiptsState::Loading;
        fetch_receipts(ctx, mid.clone(), *seq)
    }
}

#[cfg(test)]
impl Interactions {
    /// The read receipts dialog's load `seq` and whether it is loading.
    pub(crate) fn receipts_load(&self) -> Option<(u64, bool)> {
        match &self.dialog {
            Some(Dialog::ReadReceipts { seq, state, .. }) => {
                Some((*seq, *state == dialogs::ReceiptsState::Loading))
            }
            _ => None,
        }
    }
}

/// What the read receipts dialog shows of the members without a receipt
/// for `m` (see [`dialogs::MembersView`]).
fn members_view(
    m: Option<&RcMessage>,
    state: &dialogs::ReceiptsState,
    members: &dialogs::MembersState,
    ctx: &ViewCtx<'_>,
) -> dialogs::MembersView {
    use dialogs::{MembersState as S, MembersView as V};
    let (Some(m), dialogs::ReceiptsState::Loaded(readers)) = (m, state) else {
        return V::Hidden;
    };
    if m.unread != Some(true) {
        return V::Hidden;
    }
    match members {
        // A list cut by the server's count limit is no complete list either.
        S::Loaded(list, total)
            if *total > dialogs::NOT_READ_MEMBERS || (list.len() as u64) < *total =>
        {
            V::TooMany(*total)
        }
        S::Loaded(list, _) => {
            let ws = ctx.workspace;
            // A reply shown only in its thread turns read by thread reads:
            // the receipts decide alone (no room `ls`, no "joined later").
            let (my_ls, ts) = if m.tmid.is_some() && m.tshow != Some(true) {
                (None, None)
            } else {
                (ws.subscription(ctx.rid).and_then(|s| s.ls), m.ts)
            };
            let not_read =
                rustket_core::receipts::not_read(list, readers, &m.u.id, ws.user_id(), my_ls, ts);
            if not_read.is_empty() {
                V::NoneListed
            } else {
                V::Tab(not_read)
            }
        }
        S::Failed => V::Failed,
        S::None | S::Loading(_) => V::Hidden,
    }
}

/// How the read receipts dialog lists a room's members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MembersCall {
    /// `im.members`: `rooms.membersOrderedByRole` refuses DMs.
    ByType,
    /// `rooms.membersOrderedByRole`: its members carry their subscription.
    OrderedByRole,
}

fn members_call(t: Option<rocketchat::models::RoomType>) -> MembersCall {
    if t == Some(rocketchat::models::RoomType::Direct) {
        MembersCall::ByType
    } else {
        MembersCall::OrderedByRole
    }
}

/// [`fetch_receipts`], with `members` also the room's first
/// [`dialogs::NOT_READ_MEMBERS`] members and their count
/// (`Msg::ReceiptsMembers`), both asked at once in one task.
fn fetch_receipts_with(ctx: &UpdateCtx<'_>, mid: String, seq: u64, members: bool) -> Action<Msg> {
    use crate::error::Failure;
    use iced::futures::{FutureExt, stream};
    use rocketchat::models::RoomType;
    if !members {
        return fetch_receipts(ctx, mid, seq);
    }
    let rest = ctx.rest();
    let rid = ctx.rid.to_owned();
    let call = members_call(ctx.workspace.room(ctx.rid).map(|e| e.room_type()));
    let receipts = {
        let (rest, mid) = (rest.clone(), mid.clone());
        async move {
            let result = match rest {
                Some(r) => r.message_read_receipts(&mid).await.map_err(Failure::from),
                None => Err(Failure::from(crate::room::no_session())),
            };
            Msg::ReceiptsLoaded { mid, seq, result }
        }
    };
    let members = async move {
        let result = match rest {
            Some(r) if call == MembersCall::ByType => r
                .room_members_by_type(&rid, RoomType::Direct, 0, dialogs::NOT_READ_MEMBERS)
                .await
                .map(|p| (p.items, p.total))
                .map_err(Failure::from),
            Some(r) => {
                let opts = rocketchat::rest::RoomMembersOptions {
                    count: Some(dialogs::NOT_READ_MEMBERS),
                    offset: Some(0),
                    ..Default::default()
                };
                r.room_members(&rid, &opts)
                    .await
                    .map(|p| (p.items, p.total))
                    .map_err(Failure::from)
            }
            None => Err(Failure::from(crate::room::no_session())),
        };
        Msg::ReceiptsMembers { mid, seq, result }
    };
    Action::task(iced::Task::stream(stream::select(
        receipts.into_stream(),
        members.into_stream(),
    )))
}

/// `chat.getMessageReadReceipts` of `mid` for the dialog's load `seq`.
fn fetch_receipts(ctx: &UpdateCtx<'_>, mid: String, seq: u64) -> Action<Msg> {
    let key = mid.clone();
    Action::task(ctx.rest_task(
        move |rest| async move { rest.message_read_receipts(&key).await },
        move |result| Msg::ReceiptsLoaded { mid, seq, result },
    ))
}

/// What the read receipts dialog says about a failed load: never the
/// server's own text, and a 404 is "no read receipts", not "not a
/// Rocket.Chat server".
fn receipts_error_text(
    why: rustket_core::receipts::ReceiptsFailure,
    e: &rocketchat::Error,
    connected: bool,
) -> String {
    use rocketchat::Error as E;
    use rustket_core::receipts::ReceiptsFailure as F;
    match why {
        F::Unavailable => t!("room_timeline.receipts_unavailable").into_owned(),
        F::MessageGone => t!("room_timeline.receipts_message_gone").into_owned(),
        F::NoAccess => t!("room_timeline.receipts_no_access").into_owned(),
        F::RateLimited => t!("errors.rate_limited").into_owned(),
        F::Other => match e {
            // `rest_task` without a session, or a token the server no longer
            // takes: never "Wrong username or password".
            E::Unauthorized { .. } if !connected => t!("errors.network").into_owned(),
            E::Unauthorized { .. } => t!("app.session_expired").into_owned(),
            E::Timeout(_) | E::Proxy(_) | E::Tls(_) | E::Certificate { .. } => {
                crate::error::user_text(e)
            }
            E::Http(_) if e.is_transient() => crate::error::user_text(e),
            _ => t!("errors.unexpected_answer").into_owned(),
        },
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
            settings: Some(vec![Setting {
                id: "Threads_enabled".into(),
                value: json!(true),
                ..Default::default()
            }]),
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

    /// A reaction list the gate cut counts by its original total: in the
    /// "All" tab, in its own tab and in the dialog's total.
    #[test]
    fn reactions_dialog_counts_cut_lists_by_their_totals() {
        let users: Vec<String> = (0..450).map(|i| format!("u{i}")).collect();
        let mut m = reply("m1", "x");
        m.reactions = Some(
            serde_json::from_value(json!({
                ":tada:": {"usernames": users},
                ":eyes:": {"usernames": ["u1", "solo"]},
            }))
            .unwrap(),
        );
        m.bounded.reaction_totals.insert(":tada:".into(), 12_000);
        let presence = rustket_core::presence::Presence::new();
        let mut reacted = dialogs::Reacted::default();
        reacted.follow(Some(&m));
        assert_eq!(reacted.total, 12_002);
        let (_, more) = dialogs::reactor_rows(&reacted, Some(":tada:"), &presence);
        assert_eq!(more, 11_800);
        let (_, more) = dialogs::reactor_rows(&reacted, None, &presence);
        assert_eq!(more, 251 + 11_550);
        let (_, more) = dialogs::reactor_rows(&reacted, Some(":eyes:"), &presence);
        assert_eq!(more, 0);
        assert_eq!(
            reacted
                .groups
                .iter()
                .map(|g| (g.emoji.as_str(), g.count))
                .collect::<Vec<_>>(),
            [(":tada:", 12_000), (":eyes:", 2)]
        );
        let r = Receipts::new();
        let texts = crate::tree_probe::texts(dialogs::reactions(&reacted, None, &r.view_ctx()));
        assert!(texts.contains(&"12000".to_owned()), "{texts:?}");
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
                uncovered: 0,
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

    /// What an [`UpdateCtx`] and a [`ViewCtx`] borrow: room `r` with read
    /// receipts and lists of readers on, and message `m1` by bob, not read
    /// by everyone yet.
    struct Receipts {
        ws: Workspace,
        images: crate::images::Images,
        prefs: rustket_core::config::UiPrefs,
        sid: rustket_core::ServerId,
        url: rocketchat::ServerUrl,
    }

    impl Receipts {
        fn new() -> Self {
            use rocketchat::models::Setting;
            use rustket_core::workspace::Change;
            let mut ws = joined();
            for id in [
                "Message_Read_Receipt_Enabled",
                "Message_Read_Receipt_Store_Users",
            ] {
                ws.apply_setting(
                    Change::Updated,
                    Setting {
                        id: id.into(),
                        value: json!(true),
                        ..Default::default()
                    },
                );
            }
            let mut r = Self {
                ws,
                images: crate::images::Images::new(None),
                prefs: rustket_core::config::UiPrefs::default(),
                sid: rustket_core::ServerId("s".into()),
                url: rocketchat::ServerUrl::parse("http://localhost:3000").unwrap(),
            };
            r.message("m1", true);
            r.message("m2", true);
            r
        }

        /// Message `mid` by bob; `unread`: not read by everyone yet.
        fn message(&mut self, mid: &str, unread: bool) {
            self.ws.apply_message(by_bob(mid, unread));
        }

        fn ctx(&mut self) -> UpdateCtx<'_> {
            UpdateCtx {
                server_id: &self.sid,
                server: &self.url,
                rid: "r",
                workspace: &mut self.ws,
                session: None,
                images: &self.images,
                prefs: &self.prefs,
            }
        }

        fn view_ctx(&self) -> ViewCtx<'_> {
            ViewCtx {
                server_id: &self.sid,
                server: &self.url,
                rid: "r",
                workspace: &self.ws,
                images: &self.images,
                prefs: &self.prefs,
                connected: true,
                panel: None,
                uncovered: 0,
                now: std::time::Instant::now(),
            }
        }

        /// The texts of the open dialog.
        fn texts(&self, i: &Interactions) -> Vec<String> {
            let ctx = self.view_ctx();
            let (key, el, _) = i.overlay(&ctx).expect("a dialog");
            assert_eq!(key, 7);
            crate::tree_probe::texts(el)
        }
    }

    /// Message `mid` of room `r` by bob; `unread`: not read by everyone yet.
    fn by_bob(mid: &str, unread: bool) -> RcMessage {
        let mut m = reply(mid, "x");
        m.tmid = None;
        m.u.id = "bob".into();
        m.u.username = Some("bob".into());
        m.unread = unread.then_some(true);
        m
    }

    /// The room timeline asks the dialog's list again when its message
    /// turns read (`Timeline::on_changes`).
    #[test]
    fn room_timeline_reloads_the_dialog_when_read() {
        use crate::room::timeline::{Message as Tm, Timeline};
        let mut r = Receipts::new();
        let mut ctx = r.ctx();
        let mut tl = Timeline::new("r");
        let _ = tl.update(Tm::Item(Msg::Act("m1".into(), Act::ReadReceipts)), &mut ctx);
        let seq = receipts_dialog(&tl.items).1;
        let _ = tl.update(
            Tm::Item(Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq,
                result: Ok(readers(1)),
            }),
            &mut ctx,
        );
        let _ = ctx.workspace.take_changes();
        ctx.workspace.apply_message(by_bob("m2", false));
        let ch = ctx.workspace.take_changes();
        assert_eq!(
            tl.on_changes(&ch, &mut ctx).task.units(),
            0,
            "another message"
        );
        ctx.workspace.apply_message(by_bob("m1", false));
        let ch = ctx.workspace.take_changes();
        assert_eq!(tl.on_changes(&ch, &mut ctx).task.units(), 1);
        assert_eq!(receipts_dialog(&tl.items).1, seq + 1);
    }

    /// A reader of `m1`: `user` with username `u` (none: no `user`), read at
    /// `ts` ms.
    fn reader(uid: &str, user: Option<&str>, ts: i64) -> rocketchat::models::ReadReceipt {
        serde_json::from_value(json!({
            "_id": format!("rr-{uid}-{ts}"), "roomId": "r", "messageId": "m1", "userId": uid,
            "ts": {"$date": ts},
            "user": user.map(|u| json!({"_id": uid, "username": u})),
        }))
        .unwrap()
    }

    fn readers(n: usize) -> Vec<rocketchat::models::ReadReceipt> {
        (0..n)
            .map(|k| {
                let u = format!("u{k:04}");
                reader(&u, Some(&u), 1_800_000_000_000 + k as i64)
            })
            .collect()
    }

    fn receipts_dialog(
        i: &Interactions,
    ) -> (&str, u64, &dialogs::ReceiptsState, bool, &str, usize) {
        match &i.dialog {
            Some(Dialog::ReadReceipts {
                mid,
                seq,
                state,
                loaded_unread,
                filter,
                shown,
                ..
            }) => (mid, *seq, state, *loaded_unread, filter, *shown),
            other => panic!("{other:?}"),
        }
    }

    /// Opens the dialog of `mid` and answers its load with `list`.
    fn open_loaded(
        i: &mut Interactions,
        ctx: &mut UpdateCtx<'_>,
        mid: &str,
        list: Vec<rocketchat::models::ReadReceipt>,
    ) {
        let a = i.update(Msg::Act(mid.into(), Act::ReadReceipts), ctx);
        assert_eq!(a.task.units(), 1, "one request");
        let seq = receipts_dialog(i).1;
        let _ = i.update(
            Msg::ReceiptsLoaded {
                mid: mid.into(),
                seq,
                result: Ok(list),
            },
            ctx,
        );
    }

    fn loaded(i: &Interactions) -> &rustket_core::receipts::Readers {
        match receipts_dialog(i).2 {
            dialogs::ReceiptsState::Loaded(r) => r,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn read_receipts_dialog_loads_and_lists() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        let mut ctx = r.ctx();
        let a = i.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut ctx);
        assert_eq!(a.task.units(), 1);
        let (mid, seq, state, loaded_unread, filter, shown) = receipts_dialog(&i);
        assert_eq!(
            (mid, state, loaded_unread, filter, shown),
            (
                "m1",
                &dialogs::ReceiptsState::Loading,
                true,
                "",
                dialogs::DIALOG_RECEIPTS
            )
        );
        let list = vec![
            reader("bob", Some("bob"), 1_800_000_000_000),
            reader("alice", Some("alice"), 1_800_000_000_300),
            reader("carol", Some("carol"), 1_800_000_000_100),
            reader("alice", Some("alice"), 1_800_000_000_200),
        ];
        let a = i.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq,
                result: Ok(list),
            },
            &mut ctx,
        );
        assert_eq!(a.task.units(), 0, "nothing more to ask");
        let shown: Vec<&str> = loaded(&i).rows.iter().map(|r| r.user_id.as_str()).collect();
        assert_eq!(
            shown,
            ["carol", "alice"],
            "oldest first, the author left out"
        );
        let texts = r.texts(&i);
        for t in [
            t!("room_timeline.receipts_title").into_owned(),
            t!("room_timeline.receipt_not_everyone").into_owned(),
            t!("room_timeline.receipts_read", count = 2).into_owned(),
            "carol".into(),
            "alice".into(),
        ] {
            assert!(texts.contains(&t), "{t}: {texts:?}");
        }
        assert!(!texts.contains(&"bob".to_owned()));
    }

    #[test]
    fn late_answer_for_other_message_is_dropped() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        let mut ctx = r.ctx();
        let _ = i.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut ctx);
        let first = receipts_dialog(&i).1;
        let answer = |mid: &str, seq| Msg::ReceiptsLoaded {
            mid: mid.into(),
            seq,
            result: Ok(readers(1)),
        };
        // Another message's answer, and an earlier load's.
        let _ = i.update(answer("m2", first), &mut ctx);
        assert_eq!(receipts_dialog(&i).2, &dialogs::ReceiptsState::Loading);
        let _ = i.update(answer("m1", first.wrapping_sub(1)), &mut ctx);
        assert_eq!(receipts_dialog(&i).2, &dialogs::ReceiptsState::Loading);
        // Closed and opened again: the first dialog's answer is late.
        let _ = i.update(Msg::CloseDialog, &mut ctx);
        let _ = i.update(answer("m1", first), &mut ctx);
        assert!(i.dialog.is_none());
        let _ = i.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut ctx);
        let second = receipts_dialog(&i).1;
        assert_ne!(first, second);
        let _ = i.update(answer("m1", first), &mut ctx);
        assert_eq!(receipts_dialog(&i).2, &dialogs::ReceiptsState::Loading);
        let _ = i.update(answer("m1", second), &mut ctx);
        assert_eq!(loaded(&i).total, 1);
    }

    /// Each failure has its own words; never the server's text, and a 404
    /// is "no read receipts here", not "not a Rocket.Chat server". Retry
    /// asks again.
    #[test]
    fn read_receipts_errors_are_worded() {
        use rocketchat::Error as E;
        use rustket_core::receipts::ReceiptsFailure as F;
        let api = |status: u16, code: &str| E::Api {
            status,
            error: Some(format!("SECRET {code}")),
            error_type: Some(code.into()),
            message: Some("SECRET server text".into()),
            details: None,
        };
        let cases = [
            (
                api(400, "error-action-not-allowed"),
                F::Unavailable,
                t!("room_timeline.receipts_unavailable"),
            ),
            (
                E::Status {
                    status: 404,
                    body: "SECRET page".into(),
                },
                F::Unavailable,
                t!("room_timeline.receipts_unavailable"),
            ),
            (
                api(400, "error-invalid-message"),
                F::MessageGone,
                t!("room_timeline.receipts_message_gone"),
            ),
            (
                api(400, "error-invalid-room"),
                F::NoAccess,
                t!("room_timeline.receipts_no_access"),
            ),
            (
                E::RateLimited {
                    retry_after: None,
                    message: Some("SECRET".into()),
                },
                F::RateLimited,
                t!("errors.rate_limited"),
            ),
            (
                api(400, "error-something-else"),
                F::Other,
                t!("errors.unexpected_answer"),
            ),
            (
                E::Status {
                    status: 500,
                    body: "SECRET".into(),
                },
                F::Other,
                t!("errors.unexpected_answer"),
            ),
            (E::Timeout("SECRET"), F::Other, t!("errors.timeout")),
            // No session yet (`rest_task`): never "Wrong username or password".
            (
                E::Unauthorized {
                    message: Some("SECRET".into()),
                    code: None,
                },
                F::Other,
                t!("errors.network"),
            ),
        ];
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        let mut ctx = r.ctx();
        let _ = i.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut ctx);
        for (e, why, text) in cases {
            let case = format!("{e:?}");
            let seq = receipts_dialog(&i).1;
            let a = i.update(
                Msg::ReceiptsLoaded {
                    mid: "m1".into(),
                    seq,
                    result: Err(e.into()),
                },
                &mut ctx,
            );
            assert_eq!(a.task.units(), 0, "{case}");
            let dialogs::ReceiptsState::Failed(w, shown) = receipts_dialog(&i).2 else {
                panic!("{case}");
            };
            assert_eq!((*w, shown.as_str()), (why, text.as_ref()), "{case}");
            assert!(!shown.contains("SECRET"), "{case}");
            assert_ne!(
                shown.as_str(),
                t!("errors.not_rocketchat").as_ref(),
                "{case}"
            );
            assert_ne!(shown.as_str(), t!("errors.unauthorized").as_ref(), "{case}");
            let a = i.update(Msg::ReceiptsRetry, &mut ctx);
            assert_eq!(a.task.units(), 1, "{case}");
            let (_, again, state, ..) = receipts_dialog(&i);
            assert_eq!((again, state), (seq + 1, &dialogs::ReceiptsState::Loading));
        }
        // The dialog shows the text and Retry.
        let seq = receipts_dialog(&i).1;
        let _ = i.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq,
                result: Err(E::Timeout("t").into()),
            },
            &mut ctx,
        );
        let texts = r.texts(&i);
        assert!(texts.contains(&t!("errors.timeout").into_owned()));
        assert!(texts.contains(&t!("room_timeline.retry").into_owned()));
        let retry = crate::tree_probe::click_text(
            i.overlay(&r.view_ctx()).unwrap().1,
            &t!("room_timeline.retry"),
        );
        assert!(matches!(retry.as_deref(), Some([Msg::ReceiptsRetry])));
    }

    /// An empty list: no receipt yet while not read by everyone; read by
    /// everyone, why no one is listed.
    #[test]
    fn read_receipts_empty_texts() {
        let r = Receipts::new();
        let ctx = r.view_ctx();
        let empty =
            dialogs::ReceiptsState::Loaded(rustket_core::receipts::Readers::new(Vec::new(), "bob"));
        let none_yet = t!("room_timeline.receipts_none_yet").into_owned();
        let no_list = t!("room_timeline.receipts_no_list").into_owned();
        let texts = crate::tree_probe::texts(dialogs::read_receipts(&empty, true, "", 200, &ctx));
        assert!(
            texts.contains(&none_yet) && !texts.contains(&no_list),
            "{texts:?}"
        );
        assert!(texts.contains(&t!("room_timeline.receipt_not_everyone").into_owned()));
        let texts = crate::tree_probe::texts(dialogs::read_receipts(&empty, false, "", 200, &ctx));
        assert!(
            texts.contains(&no_list) && !texts.contains(&none_yet),
            "{texts:?}"
        );
        assert!(texts.contains(&t!("room_timeline.receipt_everyone").into_owned()));
        // Only the author read it: empty too.
        let author = dialogs::ReceiptsState::Loaded(rustket_core::receipts::Readers::new(
            vec![reader("bob", Some("bob"), 1)],
            "bob",
        ));
        let texts = crate::tree_probe::texts(dialogs::read_receipts(&author, true, "", 200, &ctx));
        assert!(texts.contains(&none_yet), "{texts:?}");
    }

    #[test]
    fn reader_time_today_and_older() {
        use chrono::{Duration, Local, TimeZone};
        let mut r = Receipts::new();
        let today = Local::now().date_naive();
        let at = |day: chrono::NaiveDate, h: u32, m: u32| {
            Local
                .from_local_datetime(&day.and_hms_opt(h, m, 0).unwrap())
                .earliest()
                .unwrap()
        };
        let now = at(today, 23, 0);
        let ts = |t: chrono::DateTime<Local>| RcDate::from_millis(t.timestamp_millis());
        let morning = ts(at(today, 9, 5));
        let before = ts(at(today - Duration::days(400), 14, 7));
        r.prefs.clock_24h = true;
        assert_eq!(dialogs::reader_time(morning, now, &r.view_ctx()), "09:05");
        let older = dialogs::reader_time(before, now, &r.view_ctx());
        assert!(
            older.ends_with(" 14:07") && older.len() > " 14:07".len(),
            "{older}"
        );
        assert_eq!(
            older,
            crate::room::panel::common::date_time_label(before.unwrap(), &r.view_ctx())
        );
        r.prefs.clock_24h = false;
        assert_eq!(dialogs::reader_time(morning, now, &r.view_ctx()), "9:05 AM");
        assert!(dialogs::reader_time(before, now, &r.view_ctx()).ends_with(" 2:07 PM"));
        assert_eq!(dialogs::reader_time(None, now, &r.view_ctx()), "");
    }

    #[test]
    fn reader_click_opens_profile_and_closes_dialog() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(
            &mut i,
            &mut r.ctx(),
            "m1",
            vec![reader("alice", Some("alice"), 1)],
        );
        let clicked = crate::tree_probe::click_text(i.overlay(&r.view_ctx()).unwrap().1, "alice");
        let Some([Msg::OpenUser(u)]) = clicked.as_deref() else {
            panic!("{clicked:?}");
        };
        assert_eq!(u, "alice");
        let a = i.update(Msg::OpenUser("alice".into()), &mut r.ctx());
        assert!(!i.has_overlay());
        assert!(
            matches!(a.effects.as_slice(), [Effect::OpenPanel(Kind::UserInfo(u))] if u == "alice")
        );
    }

    /// A reader the server sent without a username (or without a user) is
    /// listed by name or as "Unknown user", and a click does nothing.
    #[test]
    fn reader_without_username_is_not_clickable() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        let mut nameless = reader("dave", None, 2);
        nameless.user = Some(rocketchat::models::UserRef {
            id: "dave".into(),
            username: None,
            name: Some("Dave Named".into()),
        });
        open_loaded(
            &mut i,
            &mut r.ctx(),
            "m1",
            vec![reader("ghost", None, 1), nameless],
        );
        let unknown = t!("room_timeline.receipts_unknown_user").into_owned();
        for label in [unknown.as_str(), "Dave Named"] {
            let clicked = crate::tree_probe::click_text(i.overlay(&r.view_ctx()).unwrap().1, label);
            assert_eq!(clicked.map(|m| m.len()), Some(0), "{label}");
        }
        assert!(i.has_overlay());
    }

    #[test]
    fn dialog_closes_when_message_deleted() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(2));
        i.prune(|mid| mid != "m2");
        assert!(i.has_overlay(), "another message went");
        i.prune(|mid| mid != "m1");
        assert!(!i.has_overlay());
    }

    /// Asked while not read by everyone; once the message turns read the
    /// list is asked again, once.
    #[test]
    fn dialog_reloads_once_when_message_turns_read() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(2));
        let seq = receipts_dialog(&i).1;
        assert_eq!(i.follow_receipts(&r.ctx()).task.units(), 0, "still unread");
        r.message("m1", false);
        let a = i.follow_receipts(&r.ctx());
        assert_eq!(a.task.units(), 1);
        let (_, again, state, loaded_unread, ..) = receipts_dialog(&i);
        assert_eq!(
            (again, state, loaded_unread),
            (seq + 1, &dialogs::ReceiptsState::Loading, false)
        );
        assert_eq!(i.follow_receipts(&r.ctx()).task.units(), 0, "once");
        let a = i.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq: seq + 1,
                result: Ok(readers(3)),
            },
            &mut r.ctx(),
        );
        assert_eq!(a.task.units(), 0);
        assert_eq!(loaded(&i).total, 3);
        assert_eq!(i.follow_receipts(&r.ctx()).task.units(), 0);
        // Opened when already read: never asked again.
        let _ = i.update(Msg::CloseDialog, &mut r.ctx());
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(1));
        assert!(!receipts_dialog(&i).3);
        assert_eq!(i.follow_receipts(&r.ctx()).task.units(), 0);
    }

    /// Read by everyone while the list was on its way: the answer is shown
    /// and the list asked again.
    #[test]
    fn dialog_reloads_when_message_turned_read_while_loading() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        let _ = i.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut r.ctx());
        let seq = receipts_dialog(&i).1;
        r.message("m1", false);
        let a = i.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq,
                result: Ok(readers(1)),
            },
            &mut r.ctx(),
        );
        assert_eq!(a.task.units(), 1);
        let (_, again, state, loaded_unread, ..) = receipts_dialog(&i);
        assert_eq!(
            (again, state, loaded_unread),
            (seq + 1, &dialogs::ReceiptsState::Loading, false)
        );
    }

    /// The usernames the open dialog lists.
    fn listed_readers(r: &Receipts, i: &Interactions) -> Vec<String> {
        r.texts(i)
            .into_iter()
            .filter(|t| t.starts_with('u') && t.len() == 5)
            .collect()
    }

    #[test]
    fn read_receipts_lists_200_then_more() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(250));
        let show_more = t!("room_render.show_more").into_owned();
        let shown = listed_readers(&r, &i);
        assert_eq!(shown.len(), 200);
        assert_eq!((shown[0].as_str(), shown[199].as_str()), ("u0000", "u0199"));
        assert!(r.texts(&i).contains(&show_more));
        let _ = i.update(Msg::ReceiptsMore, &mut r.ctx());
        assert_eq!(listed_readers(&r, &i).len(), 250);
        assert!(!r.texts(&i).contains(&show_more));
        assert!(
            r.texts(&i)
                .contains(&t!("room_timeline.receipts_read", count = 250).into_owned())
        );
    }

    #[test]
    fn read_receipts_filter_finds_reader_beyond_200() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(250));
        assert!(!listed_readers(&r, &i).contains(&"u0240".to_owned()));
        let _ = i.update(Msg::ReceiptsFilter("U024".into()), &mut r.ctx());
        assert_eq!(
            listed_readers(&r, &i),
            (240..250).map(|k| format!("u{k:04}")).collect::<Vec<_>>()
        );
        assert!(
            !r.texts(&i)
                .contains(&t!("room_render.show_more").into_owned())
        );
    }

    #[test]
    fn filter_hidden_up_to_12_readers() {
        let field = |r: &Receipts, i: &Interactions| {
            let (_, el, _) = i.overlay(&r.view_ctx()).unwrap();
            let tree = iced::advanced::widget::Tree::new(&el);
            !crate::tree_probe::states(&tree, crate::tree_probe::text_input_tag()).is_empty()
        };
        for (n, shown) in [
            (dialogs::RECEIPTS_FILTER_FROM, false),
            (dialogs::RECEIPTS_FILTER_FROM + 1, true),
        ] {
            let mut r = Receipts::new();
            let mut i = Interactions::new(Source::Room);
            open_loaded(&mut i, &mut r.ctx(), "m1", readers(n));
            assert_eq!(field(&r, &i), shown, "{n}");
            assert_eq!(listed_readers(&r, &i).len(), n);
        }
    }

    #[test]
    fn filter_resets_the_page() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(450));
        let _ = i.update(Msg::ReceiptsMore, &mut r.ctx());
        assert_eq!(receipts_dialog(&i).5, 2 * dialogs::DIALOG_RECEIPTS);
        let _ = i.update(Msg::ReceiptsFilter("u0".into()), &mut r.ctx());
        assert_eq!(receipts_dialog(&i).4, "u0");
        assert_eq!(receipts_dialog(&i).5, dialogs::DIALOG_RECEIPTS);
        assert_eq!(listed_readers(&r, &i).len(), 200);
    }

    /// A member `id` of room `r` who joined at `joined` ms (`m1` was sent at
    /// 1_800_000_000_000).
    fn member(id: &str, joined: i64) -> rocketchat::models::UserSummary {
        serde_json::from_value(json!({
            "_id": id, "username": id, "name": format!("Name {id}"),
            "subscription": {"_id": format!("s-{id}"), "ts": {"$date": joined}},
        }))
        .unwrap()
    }

    /// The members load the open dialog waits for.
    fn members_seq(i: &Interactions) -> u64 {
        match &i.dialog {
            Some(Dialog::ReadReceipts {
                members: dialogs::MembersState::Loading(seq),
                ..
            }) => *seq,
            other => panic!("{other:?}"),
        }
    }

    fn members_answer(
        i: &mut Interactions,
        ctx: &mut UpdateCtx<'_>,
        result: Res<(Vec<rocketchat::models::UserSummary>, u64)>,
    ) {
        let seq = members_seq(i);
        let _ = i.update(
            Msg::ReceiptsMembers {
                mid: "m1".into(),
                seq,
                result,
            },
            ctx,
        );
    }

    /// bob (the author), alice (read it), carol, dave (joined after `m1`)
    /// and me.
    fn room_members() -> Vec<rocketchat::models::UserSummary> {
        const T0: i64 = 1_800_000_000_000;
        vec![
            member("bob", T0 - 5),
            member("alice", T0 - 4),
            member("carol", T0 - 3),
            member("dave", T0 + 60_000),
            member("me", T0 - 1),
        ]
    }

    fn not_yet(n: usize) -> String {
        t!("room_timeline.receipts_not_read", count = n).into_owned()
    }

    /// Read receipts (S9): opening the dialog of a message not read by
    /// everyone asks the readers and the room's first 100 members in one
    /// task; a message read by everyone asks the readers only.
    #[tokio::test]
    async fn read_receipts_ask_the_members_while_unread() {
        use iced::futures::StreamExt;
        let mut r = Receipts::new();
        r.message("m2", false);
        let mut i = Interactions::new(Source::Room);
        let mut ctx = r.ctx();
        let outputs = |a: Action<Msg>| async move {
            let stream = iced_runtime::task::into_stream(a.task).unwrap();
            stream
                .filter_map(|a| async move {
                    match a {
                        iced_runtime::Action::Output(m) => Some(m),
                        _ => None,
                    }
                })
                .collect::<Vec<_>>()
                .await
        };
        let a = i.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut ctx);
        assert_eq!(a.task.units(), 1);
        let seq = members_seq(&i);
        let got = outputs(a).await;
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.iter().any(|m| matches!(m,
            Msg::ReceiptsLoaded { mid, seq: s, .. } if mid == "m1" && *s == seq)));
        assert!(got.iter().any(|m| matches!(m,
            Msg::ReceiptsMembers { mid, seq: s, .. } if mid == "m1" && *s == seq)));
        // Read by everyone: no members.
        let _ = i.update(Msg::CloseDialog, &mut ctx);
        let a = i.update(Msg::Act("m2".into(), Act::ReadReceipts), &mut ctx);
        assert!(matches!(
            &i.dialog,
            Some(Dialog::ReadReceipts {
                members: dialogs::MembersState::None,
                ..
            })
        ));
        let got = outputs(a).await;
        assert!(
            matches!(got.as_slice(), [Msg::ReceiptsLoaded { .. }]),
            "{got:?}"
        );
    }

    /// The "Not yet" tab lists the members without a receipt in server
    /// order (not the author, not the readers), a later joiner with its
    /// note; a click on a member opens the profile.
    #[test]
    fn not_yet_tab_lists_the_members_without_a_receipt() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(
            &mut i,
            &mut r.ctx(),
            "m1",
            vec![reader("alice", Some("alice"), 1_800_000_100_000)],
        );
        let texts = r.texts(&i);
        assert!(!texts.contains(&not_yet(3)), "before the members");
        members_answer(&mut i, &mut r.ctx(), Ok((room_members(), 5)));
        let texts = r.texts(&i);
        let read = t!("room_timeline.receipts_read", count = 1).into_owned();
        assert!(
            texts.contains(&read) && texts.contains(&not_yet(3)),
            "{texts:?}"
        );
        assert!(texts.contains(&"alice".to_owned()), "the Read tab first");
        let clicked =
            crate::tree_probe::click_text(i.overlay(&r.view_ctx()).unwrap().1, &not_yet(3));
        let Some([Msg::ReceiptsTab(tab)]) = clicked.as_deref() else {
            panic!("{clicked:?}");
        };
        let _ = i.update(Msg::ReceiptsTab(*tab), &mut r.ctx());
        let texts = r.texts(&i);
        let caption = t!("room_timeline.receipts_not_read_caption").into_owned();
        let later = t!("room_timeline.receipts_joined_later").into_owned();
        let at = |s: &str| texts.iter().position(|t| t == s);
        assert!(at(&caption).is_some(), "{texts:?}");
        assert!(
            at("carol") < at("dave") && at("dave") < at("me"),
            "{texts:?}"
        );
        assert!(at("carol").is_some());
        assert!(at("alice").is_none() && at("bob").is_none(), "{texts:?}");
        assert_eq!(texts.iter().filter(|t| **t == later).count(), 1);
        assert_eq!(at(&later), at("dave").map(|k| k + 1), "under dave");
        let clicked = crate::tree_probe::click_text(i.overlay(&r.view_ctx()).unwrap().1, "dave");
        assert!(
            matches!(clicked.as_deref(), Some([Msg::OpenUser(u)]) if u == "dave"),
            "{clicked:?}"
        );
        // Read already (my `ls` after the message): not listed.
        let mut sub = r.ws.subscription("r").unwrap().clone();
        sub.ls = RcDate::from_millis(1_800_000_000_500);
        r.ws.apply_subscription(rustket_core::workspace::Change::Updated, sub);
        let texts = r.texts(&i);
        assert!(texts.contains(&not_yet(2)) && !texts.contains(&"me".to_owned()));
    }

    #[test]
    fn not_yet_tab_hidden_when_read_by_everyone() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(1));
        members_answer(&mut i, &mut r.ctx(), Ok((room_members(), 5)));
        let _ = i.update(
            Msg::ReceiptsTab(dialogs::ReceiptsTab::NotRead),
            &mut r.ctx(),
        );
        assert!(r.texts(&i).contains(&not_yet(4)));
        // Read by everyone now: no tab, whatever tab was chosen.
        r.message("m1", false);
        let texts = r.texts(&i);
        assert!(!texts.iter().any(|t| t.starts_with("Not yet")), "{texts:?}");
        assert!(texts.contains(&t!("room_timeline.receipt_everyone").into_owned()));
        assert!(texts.contains(&"u0000".to_owned()), "the readers");
    }

    /// Final review R1: every member listed has a receipt (the one the
    /// server still waits for is not listed, as a deactivated account): no
    /// empty "Not yet" tab, the readers and a caption that says why.
    #[test]
    fn no_empty_not_yet_tab() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(
            &mut i,
            &mut r.ctx(),
            "m1",
            vec![reader("alice", Some("alice"), 1_800_000_100_000)],
        );
        let members = vec![
            member("bob", 1_799_999_999_995),
            member("alice", 1_799_999_999_996),
        ];
        members_answer(&mut i, &mut r.ctx(), Ok((members, 2)));
        let texts = r.texts(&i);
        assert!(!texts.iter().any(|t| t.starts_with("Not yet")), "{texts:?}");
        let none = t!("room_timeline.receipts_not_read_none").into_owned();
        assert!(texts.contains(&none), "{texts:?}");
        assert!(texts.contains(&"alice".to_owned()), "the readers");
    }

    /// Final review R4: a member list shorter than its `total` (the
    /// server's count limit below 100) is the room's count, not a tab.
    #[test]
    fn cut_member_list_shows_the_count() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(2));
        let fifty: Vec<_> = (0..50).map(|k| member(&format!("x{k:03}"), 1)).collect();
        members_answer(&mut i, &mut r.ctx(), Ok((fifty, 80)));
        let texts = r.texts(&i);
        let count = t!("room_timeline.receipts_room_members", count = 80).into_owned();
        assert!(texts.contains(&count), "{texts:?}");
        assert!(!texts.iter().any(|t| t.starts_with("Not yet")), "{texts:?}");
    }

    /// Final review R3: for a reply shown only in its thread the receipts
    /// decide alone: me with a room `ls` after it is listed, and no member
    /// carries "Joined later" (the server counts thread reads).
    #[test]
    fn not_yet_of_a_thread_reply_follows_the_receipts() {
        let mut r = Receipts::new();
        let mut m = by_bob("m1", true);
        m.tmid = Some("t".into());
        m.tshow = None;
        r.ws.open_thread("r", "t");
        r.ws.apply_message(m);
        let mut sub = r.ws.subscription("r").unwrap().clone();
        sub.ls = RcDate::from_millis(1_800_000_000_500);
        r.ws.apply_subscription(rustket_core::workspace::Change::Updated, sub);
        let mut i = Interactions::new(Source::Thread("t".into()));
        open_loaded(
            &mut i,
            &mut r.ctx(),
            "m1",
            vec![reader("alice", Some("alice"), 1_800_000_100_000)],
        );
        members_answer(&mut i, &mut r.ctx(), Ok((room_members(), 5)));
        let _ = i.update(
            Msg::ReceiptsTab(dialogs::ReceiptsTab::NotRead),
            &mut r.ctx(),
        );
        let texts = r.texts(&i);
        let later = t!("room_timeline.receipts_joined_later").into_owned();
        assert!(texts.contains(&not_yet(3)), "{texts:?}");
        assert!(texts.contains(&"me".to_owned()), "{texts:?}");
        assert!(!texts.contains(&later), "{texts:?}");
    }

    #[test]
    fn not_yet_tab_over_100_members_shows_the_count() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(2));
        let hundred: Vec<_> = (0..100).map(|k| member(&format!("x{k:03}"), 1)).collect();
        members_answer(&mut i, &mut r.ctx(), Ok((hundred.clone(), 250)));
        let texts = r.texts(&i);
        let count = t!("room_timeline.receipts_room_members", count = 250).into_owned();
        assert!(texts.contains(&count), "{texts:?}");
        assert!(!texts.iter().any(|t| t.starts_with("Not yet")));
        assert!(texts.contains(&t!("room_timeline.receipts_read", count = 2).into_owned()));
        // Exactly 100 members: the tab.
        let _ = i.update(Msg::CloseDialog, &mut r.ctx());
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(2));
        members_answer(&mut i, &mut r.ctx(), Ok((hundred, 100)));
        let texts = r.texts(&i);
        assert!(
            texts.contains(&not_yet(100)) && !texts.contains(&count),
            "{texts:?}"
        );
    }

    /// The members call failed (also a broadcast room without
    /// `view-broadcast-member-list`): a caption under the readers; Retry of
    /// a failed list asks the members again too.
    #[test]
    fn not_yet_tab_members_failed_caption() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(2));
        let refused = rocketchat::Error::Api {
            status: 400,
            error: Some("SECRET".into()),
            error_type: Some("error-not-allowed".into()),
            message: None,
            details: None,
        };
        members_answer(&mut i, &mut r.ctx(), Err(refused.into()));
        let failed = t!("room_timeline.receipts_members_failed").into_owned();
        let texts = r.texts(&i);
        assert!(texts.contains(&failed), "{texts:?}");
        assert!(
            !texts
                .iter()
                .any(|t| t.starts_with("Not yet") || t.contains("SECRET"))
        );
        assert!(texts.contains(&"u0001".to_owned()), "the readers stay");
        // The readers fail too; Retry asks both again.
        let seq = receipts_dialog(&i).1;
        let _ = i.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq,
                result: Err(rocketchat::Error::Timeout("t").into()),
            },
            &mut r.ctx(),
        );
        let a = i.update(Msg::ReceiptsRetry, &mut r.ctx());
        assert_eq!(a.task.units(), 1);
        assert_eq!(members_seq(&i), seq + 1);
        let _ = i.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq: seq + 1,
                result: Ok(readers(2)),
            },
            &mut r.ctx(),
        );
        members_answer(&mut i, &mut r.ctx(), Ok((room_members(), 5)));
        let texts = r.texts(&i);
        assert!(
            texts.contains(&not_yet(4)) && !texts.contains(&failed),
            "{texts:?}"
        );
    }

    /// A members answer of another message or an earlier load is dropped.
    #[test]
    fn late_members_answer_is_dropped() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(1));
        let seq = members_seq(&i);
        for (mid, s) in [("m2", seq), ("m1", seq.wrapping_sub(1))] {
            let _ = i.update(
                Msg::ReceiptsMembers {
                    mid: mid.into(),
                    seq: s,
                    result: Ok((room_members(), 5)),
                },
                &mut r.ctx(),
            );
            assert_eq!(members_seq(&i), seq, "{mid} {s}");
        }
        let _ = i.update(Msg::CloseDialog, &mut r.ctx());
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(1));
        let _ = i.update(
            Msg::ReceiptsMembers {
                mid: "m1".into(),
                seq,
                result: Ok((room_members(), 5)),
            },
            &mut r.ctx(),
        );
        assert_ne!(members_seq(&i), seq, "the first dialog's answer");
    }

    /// A 401 with a session: the token is no longer taken, not a wrong
    /// password; without one: the network text.
    #[test]
    fn unauthorized_load_is_no_sign_in_text() {
        use rustket_core::receipts::ReceiptsFailure as F;
        let e = rocketchat::Error::Unauthorized {
            message: Some("SECRET".into()),
            code: None,
        };
        assert_eq!(
            receipts_error_text(F::Other, &e, true),
            t!("app.session_expired")
        );
        assert_eq!(
            receipts_error_text(F::Other, &e, false),
            t!("errors.network")
        );
        let e = rocketchat::Error::Proxy(rocketchat::proxy::ProxyFailure::Refused);
        assert_eq!(
            receipts_error_text(F::Other, &e, true),
            t!("errors.proxy_refused")
        );
    }

    /// No session for the members call either: the caption, no sign-in text.
    #[test]
    fn members_without_a_session_say_no_sign_in_text() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        open_loaded(&mut i, &mut r.ctx(), "m1", readers(2));
        members_answer(
            &mut i,
            &mut r.ctx(),
            Err(crate::error::Failure::from(crate::room::no_session())),
        );
        let texts = r.texts(&i);
        assert!(texts.contains(&t!("room_timeline.receipts_members_failed").into_owned()));
        assert!(!texts.contains(&t!("errors.unauthorized").into_owned()));
    }

    /// A room view opened again (a new `Interactions`) does not take the
    /// answer meant for the view before it: room tasks carry the room, not
    /// the view.
    #[test]
    fn reopened_view_drops_the_earlier_views_answer() {
        let mut r = Receipts::new();
        let mut before = Interactions::new(Source::Room);
        let _ = before.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut r.ctx());
        let early = receipts_dialog(&before).1;
        let mut again = Interactions::new(Source::Room);
        let _ = again.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut r.ctx());
        let _ = again.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq: early,
                result: Ok(readers(1)),
            },
            &mut r.ctx(),
        );
        assert_eq!(receipts_dialog(&again).2, &dialogs::ReceiptsState::Loading);
    }

    /// Final review R6: a view whose list loaded twice (a Retry) does not
    /// reach the seqs of a view opened after it: their seqs lie 2^32 apart.
    #[test]
    fn loads_of_two_views_never_share_a_seq() {
        let mut r = Receipts::new();
        let mut before = Interactions::new(Source::Room);
        let _ = before.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut r.ctx());
        let first = receipts_dialog(&before).1;
        let _ = before.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq: first,
                result: Err(rocketchat::Error::Timeout("t").into()),
            },
            &mut r.ctx(),
        );
        let _ = before.update(Msg::ReceiptsRetry, &mut r.ctx());
        let last = receipts_dialog(&before).1;
        assert_eq!(last, first + 1);
        let mut again = Interactions::new(Source::Room);
        let _ = again.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut r.ctx());
        let next = receipts_dialog(&again).1;
        assert!(next > last && next - last > 1 << 31, "{last} {next}");
    }

    /// Final review R6: DMs are listed by `im.members` (the server refuses
    /// them in `rooms.membersOrderedByRole`); other rooms by
    /// `rooms.membersOrderedByRole`, whose members carry their
    /// subscription ("joined later").
    #[test]
    fn members_call_per_room_type() {
        use rocketchat::models::RoomType as T;
        assert_eq!(members_call(Some(T::Direct)), MembersCall::ByType);
        for t in [Some(T::Channel), Some(T::Private), None] {
            assert_eq!(members_call(t), MembersCall::OrderedByRole, "{t:?}");
        }
    }

    /// Retry only where a second try can help: a rate limit and the other
    /// errors, not "no read receipts", "message gone" or "no access".
    #[test]
    fn retry_only_where_it_can_help() {
        use rocketchat::Error as E;
        let api = |code: &str| E::Api {
            status: 400,
            error: None,
            error_type: Some(code.into()),
            message: None,
            details: None,
        };
        let cases = [
            (api("error-action-not-allowed"), false),
            (api("error-invalid-message"), false),
            (api("error-invalid-room"), false),
            (
                E::RateLimited {
                    retry_after: None,
                    message: None,
                },
                true,
            ),
            (E::Timeout("t"), true),
            (api("error-something-else"), true),
        ];
        let retry = t!("room_timeline.retry").into_owned();
        for (e, offered) in cases {
            let case = format!("{e:?}");
            let mut r = Receipts::new();
            let mut i = Interactions::new(Source::Room);
            let _ = i.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut r.ctx());
            let seq = receipts_dialog(&i).1;
            let _ = i.update(
                Msg::ReceiptsLoaded {
                    mid: "m1".into(),
                    seq,
                    result: Err(e.into()),
                },
                &mut r.ctx(),
            );
            assert!(
                matches!(receipts_dialog(&i).2, dialogs::ReceiptsState::Failed(..)),
                "{case}"
            );
            assert_eq!(r.texts(&i).contains(&retry), offered, "{case}");
        }
    }

    /// Retry acts only from the failed state: a double click sends one
    /// request.
    #[test]
    fn retry_twice_asks_once() {
        let mut r = Receipts::new();
        let mut i = Interactions::new(Source::Room);
        let _ = i.update(Msg::Act("m1".into(), Act::ReadReceipts), &mut r.ctx());
        let seq = receipts_dialog(&i).1;
        let _ = i.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq,
                result: Err(rocketchat::Error::Timeout("t").into()),
            },
            &mut r.ctx(),
        );
        assert_eq!(i.update(Msg::ReceiptsRetry, &mut r.ctx()).task.units(), 1);
        assert_eq!(i.update(Msg::ReceiptsRetry, &mut r.ctx()).task.units(), 0);
        assert_eq!(receipts_dialog(&i).1, seq + 1);
        // Loaded: nothing to retry either.
        let _ = i.update(
            Msg::ReceiptsLoaded {
                mid: "m1".into(),
                seq: seq + 1,
                result: Ok(readers(1)),
            },
            &mut r.ctx(),
        );
        assert_eq!(i.update(Msg::ReceiptsRetry, &mut r.ctx()).task.units(), 0);
        assert_eq!(loaded(&i).total, 1);
    }

    /// "Show more" is a button that asks for more, in the plain dialog and
    /// in the "Read" tab.
    #[test]
    fn show_more_asks_for_more() {
        let r = Receipts::new();
        let state =
            dialogs::ReceiptsState::Loaded(rustket_core::receipts::Readers::new(readers(2), "bob"));
        let more = t!("room_render.show_more").into_owned();
        let clicked = crate::tree_probe::click_text(
            dialogs::read_receipts(&state, true, "", 1, &r.view_ctx()),
            &more,
        );
        assert!(
            matches!(clicked.as_deref(), Some([Msg::ReceiptsMore])),
            "{clicked:?}"
        );
        let tab = dialogs::MembersView::Tab(Vec::new());
        let clicked = crate::tree_probe::click_text(
            dialogs::read_receipts_with_members(
                &state,
                true,
                "",
                1,
                dialogs::ReceiptsTab::Read,
                tab,
                &r.view_ctx(),
            ),
            &more,
        );
        assert!(
            matches!(clicked.as_deref(), Some([Msg::ReceiptsMore])),
            "{clicked:?}"
        );
    }

    /// A filter that matches nobody says so (plain dialog and "Read" tab);
    /// one typed as `@username` finds the reader.
    #[test]
    fn filter_without_match_says_so() {
        let none = t!("room_panel.no_members").into_owned();
        for tab in [false, true] {
            let mut r = Receipts::new();
            let mut i = Interactions::new(Source::Room);
            open_loaded(&mut i, &mut r.ctx(), "m1", readers(20));
            if tab {
                members_answer(&mut i, &mut r.ctx(), Ok((room_members(), 5)));
                assert!(r.texts(&i).iter().any(|t| t.starts_with("Not yet")));
            }
            assert!(!r.texts(&i).contains(&none), "tab={tab}");
            let _ = i.update(Msg::ReceiptsFilter("zzz".into()), &mut r.ctx());
            assert!(listed_readers(&r, &i).is_empty(), "tab={tab}");
            assert!(r.texts(&i).contains(&none), "tab={tab}");
            let _ = i.update(Msg::ReceiptsFilter("@u0003".into()), &mut r.ctx());
            assert_eq!(listed_readers(&r, &i), ["u0003"], "tab={tab}");
            assert!(!r.texts(&i).contains(&none), "tab={tab}");
        }
    }

    /// Copy text of a cut message copies the kept beginning and says so
    /// (decision 4); an ordinary message keeps the plain toast.
    #[test]
    fn copy_text_of_a_cut_message_says_it_is_the_beginning() {
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let mut ws = joined();
        let mut cut = reply("m1", "x");
        cut.tmid = None;
        cut.u.id = "bob".into();
        cut.msg = "the kept beginning".into();
        cut.bounded.text_cut = Some(3 << 20);
        ws.apply_message(cut);
        let mut whole = reply("m2", "x");
        whole.tmid = None;
        whole.u.id = "bob".into();
        whole.msg = "whole".into();
        ws.apply_message(whole);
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
        let toast = |a: Action<Msg>| match a.effects.as_slice() {
            [Effect::Toast(BannerKind::Success, title, _)] => title.clone(),
            other => panic!("{other:?}"),
        };
        let a = i.update(Msg::Act("m1".into(), Act::CopyText), &mut ctx);
        assert_eq!(toast(a), t!("room_timeline.copied_beginning"));
        let a = i.update(Msg::Act("m2".into(), Act::CopyText), &mut ctx);
        assert_eq!(toast(a), t!("room_timeline.copied"));
        assert_ne!(
            t!("room_timeline.copied_beginning"),
            t!("room_timeline.copied")
        );
    }
}
