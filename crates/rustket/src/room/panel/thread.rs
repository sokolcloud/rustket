//! Thread view (`Kind::Thread(tmid)`): the parent message on top, then the
//! replies (newest page first, older pages when scrolled to the top), with
//! the room timeline's row rendering and message actions
//! (`room::timeline::{list, row, interact}`), pending/failed replies, its
//! own composer (`Composer::for_thread`) with "Also send to channel", and
//! read marking (`chat.readThread`) while the thread is open at the bottom.
//! Strings: `locales/room_panel.yml` (`room_panel.thread_*`).

use std::time::Duration;

use crate::i18n::t;
use chrono::{Local, Utc};
use iced::widget::scrollable::Viewport;
use iced::widget::{button, checkbox, column, container, row, scrollable, sensor, space};
use iced::{Alignment, Element, Length, Padding, Subscription, Task};
use rocketchat::models::{Message as RcMessage, Paginated};
use rustket_core::compose::{also_send_default, also_send_preference};
use rustket_core::timeline::thread::page_count;
use rustket_core::timeline::{DeliveryState, FailedFirstPage, PAGE_SIZE, PageTicket, TimelineItem};
use rustket_core::workspace::{Changes, ConnectionState};
use rustket_core::{Workspace, reads};
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_4, TEXT_CAPTION, TEXT_SMALL, font_semibold};
use rustket_ui::widget::{divider, icon_button_with, keyed_list, spinner, text};

use super::common;
use crate::error::Res;
use crate::room::composer::{self, Composer};
use crate::room::render;
use crate::room::timeline::interact::{self, Interactions, Msg as ItemMsg, Source};
use crate::room::timeline::{Act, keep_offer, list, row as trow, row_id, star_thread_offer};
use crate::room::{
    Action, ComposeIntent, Effect, PageFailure, UpdateCtx, ViewCtx, first_page_later,
};
use crate::session::SessionHandle;

/// Width of the thread panel, and the maximum width when expanded (drawn
/// over the room column, like the web's `max-width: 855px`).
pub const WIDTH: f32 = 440.0;
pub const WIDTH_EXPANDED: f32 = 855.0;

#[derive(Debug, Clone)]
pub enum Msg {
    Item(ItemMsg),
    Composer(composer::Message),
    Parent(Res<Box<RcMessage>>),
    Page(PageTicket, Result<Paginated<RcMessage>, PageFailure>),
    /// The wait after a failed first page is over: it is asked again.
    FirstPageAgain(FailedFirstPage),
    /// Retry the parent or the failed page.
    Retry,
    ReachedTop,
    Scrolled(Viewport),
    AlsoSend(bool),
    ToggleFollow,
    Followed(Res<()>),
    /// Keep the thread in the sidebar or remove it.
    ToggleKeep,
    /// Star the parent (the thread joins Favorites) or unstar it.
    ToggleStar,
    /// Open or close the flag menu.
    ToggleFlagMenu,
    CloseFlagMenu,
    /// Set the thread's flag (`None`: remove it).
    Flag(Option<rustket_core::flags::FlagColor>),
    ToggleExpand,
    MarkedRead(Res<()>),
    Reveal(String),
    /// It was scrolled to this offset from the bottom.
    Revealed(String, f32),
    /// The highlight with this stamp ends.
    Unselect(u64),
    /// Whether the row of the message is on the screen, after the viewer closed.
    LookFor(String),
    Looked(String, bool),
    /// The rows on the screen of a view scrolled up over saved replies.
    Looking(Vec<list::Place>),
    JumpToLatest,
}

pub struct Thread {
    tmid: String,
    items: Interactions,
    composer: Composer,
    /// The parent as a row item (refreshed from the workspace).
    parent: Option<TimelineItem>,
    parent_loading: bool,
    parent_error: Option<String>,
    /// "Also send to channel".
    tshow: bool,
    /// The default of `tshow` was applied (needs the parent's `tcount`).
    tshow_set: bool,
    scroll_id: iced::widget::Id,
    /// Built window, bottom following and the frozen view while scrolled up.
    follow: list::Follow,
    expanded: bool,
    follow_busy: bool,
    reading: bool,
    /// Unread replies arrived while `chat.readThread` was in flight.
    read_again: bool,
    /// Newest reply from someone else (`ts` ms) covered by a read mark: with
    /// read receipts on, newer ones are marked even when the thread is not
    /// in `tunread` ([`reads::thread_read_due`]).
    read_upto: Option<i64>,
    /// `read_upto` before the read mark in flight: restored when it fails.
    read_undo: Option<Option<i64>>,
    /// The room is on screen: only then does the thread mark itself read.
    visible: bool,
    /// Reply to scroll to and highlight once loaded (notification, search
    /// result); taken when the reveal is scheduled.
    focus: Option<String>,
    /// The revealed reply and the stamp of its highlight.
    selected: Option<(String, u64)>,
    stamp: u64,
    /// The message of the picture last seen in the viewer that was closed: its
    /// row is looked for.
    pub(in crate::room) returning: Option<list::Returning>,
    /// Keeps the place in saved replies when the first page replaces them.
    place: list::Reading,
    /// The first page that was asked again for more replies, once
    /// ([`Self::reach_saved`]).
    reached: Option<PageTicket>,
    /// The server gave the first message ([`Self::fetch_parent`], or the
    /// room's page): not only a saved copy or the index's.
    parent_known: bool,
    /// `open_thread` ran: `close_thread` is due when the view goes away.
    opened: bool,
    /// The last page request.
    ticket: Option<PageTicket>,
    /// The flag menu of the header is open.
    flag_menu: bool,
    /// The follow request last sent from this panel, for a parent whose
    /// followers list was cut without the user in its tail (`OwnState::Unknown`).
    follow_sent: Option<bool>,
}

fn page_failure(e: &crate::error::Failure) -> PageFailure {
    PageFailure::new(e.error(), e.user_text())
}

impl Thread {
    pub fn new(rid: &str, tmid: &str) -> Self {
        Self {
            tmid: tmid.to_owned(),
            items: Interactions::new(Source::Thread(tmid.to_owned())),
            composer: Composer::for_thread(rid, tmid),
            parent: None,
            parent_loading: false,
            parent_error: None,
            tshow: false,
            tshow_set: false,
            scroll_id: iced::widget::Id::unique(),
            follow: list::Follow::default(),
            expanded: false,
            follow_busy: false,
            reading: false,
            read_again: false,
            read_upto: None,
            read_undo: None,
            visible: false,
            focus: None,
            returning: None,
            place: list::Reading::default(),
            reached: None,
            parent_known: false,
            selected: None,
            stamp: 0,
            opened: false,
            ticket: None,
            flag_menu: false,
            follow_sent: None,
        }
    }

    pub fn tmid(&self) -> &str {
        &self.tmid
    }

    pub fn width(&self) -> f32 {
        if self.expanded { WIDTH_EXPANDED } else { WIDTH }
    }

    /// Expanded: drawn over the room column (like the web).
    pub fn expanded(&self) -> bool {
        self.expanded
    }

    pub fn set_expanded(&mut self, on: bool) {
        self.expanded = on;
    }

    pub fn tshow(&self) -> bool {
        self.tshow
    }

    /// The reply to highlight.
    pub fn focus(&self) -> Option<&str> {
        self.focus.as_deref()
    }

    /// Highlights reply `mid` once it is loaded.
    pub fn set_focus(&mut self, mid: Option<String>) {
        self.focus = mid;
    }

    /// Whether the room (and so this thread) is on screen.
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Shows reply `mid` of this (loaded) thread: scrolls to it now, or
    /// loads older pages until it is there.
    pub fn focus_reply(&mut self, mid: &str, ctx: &mut UpdateCtx<'_>) -> Task<Msg> {
        self.focus = Some(mid.to_owned());
        let reveal = self.reveal_focus(ctx);
        Task::batch([reveal, self.seek_focus(ctx)])
    }

    /// Files dropped onto the window while this thread is shown.
    pub fn files_dropped(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Msg> {
        Self::with_composer(
            self.composer
                .update(composer::Message::FilesDropped(paths), ctx),
        )
    }

    /// Opens the thread timeline, restores the draft, loads the parent
    /// (unless the room timeline holds it: a copy from the sidebar's thread
    /// index may be out of date and is only shown until the fetch returns)
    /// and the newest replies.
    pub fn activate(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        // A saved row of the room may be out of date as well.
        let in_room = ctx
            .workspace
            .timeline(ctx.rid)
            .is_some_and(|t| !t.shows_cached() && t.get(&self.tmid).is_some());
        self.parent_known |= in_room;
        ctx.workspace.open_thread(ctx.rid, &self.tmid);
        self.opened = true;
        self.refresh_parent(ctx.workspace);
        let mut tasks = Vec::new();
        let mut effects = Vec::new();
        let c = self.composer.on_open(ctx);
        tasks.push(c.task.map(Msg::Composer));
        effects.extend(c.effects);
        if self.parent.is_none() || !in_room {
            tasks.push(self.fetch_parent(ctx));
        }
        tasks.push(self.load_page(ctx));
        Action {
            task: Task::batch(tasks),
            effects,
        }
    }

    /// Stops the typing indicator of the thread composer (the view goes
    /// away or is no longer shown).
    pub fn leave(&mut self, session: Option<&SessionHandle>) -> Task<Msg> {
        self.composer.leave(session).map(Msg::Composer)
    }

    /// Stores the composer's text as the thread's draft now (an activated
    /// view only).
    pub fn store_draft(&self, ws: &mut Workspace) {
        if self.opened {
            self.composer.on_close(ws);
        }
    }

    /// Shows the thread's stored draft if the composer holds no text (an
    /// activated view only: activating loads it).
    pub fn show_draft(&mut self, ws: &Workspace) {
        if self.opened {
            self.composer.show_draft(ws);
        }
    }

    /// The view goes away: keep the draft, forget the thread timeline. A
    /// view that never activated leaves both alone (its composer never
    /// loaded the draft).
    pub fn on_close(&mut self, ws: &mut Workspace) {
        if self.opened {
            self.composer.on_close(ws);
            self.composer.keep_edit(ws);
            ws.close_thread(&self.tmid);
            self.opened = false;
        }
    }

    /// See [`crate::room::RoomView::give_back`]; an activated view only.
    pub fn give_back(&mut self, text: &str, ws: &mut Workspace) -> bool {
        if self.opened {
            self.composer.give_back(text, ws);
        }
        self.opened
    }

    /// The answer to an edit begun in an earlier view of this thread is in.
    pub fn settle_edit(&mut self, ws: &mut Workspace) {
        self.composer.settle_edit(ws);
    }

    /// Whether request `number` saves an edit of this thread; an activated view
    /// only.
    pub fn has_save(&self, number: u64, ws: &Workspace) -> bool {
        self.opened && self.composer.has_save(number, ws)
    }

    pub fn focus_composer(&self) -> Task<Msg> {
        self.composer.focus().map(Msg::Composer)
    }

    /// The composer is drawn (`view` draws it once the parent and the
    /// thread's timeline are there) with a dialog of its own: its upload
    /// dialog, its poll, its schedule dialog or one of its questions.
    pub fn shows_dialog(&self, ws: &Workspace) -> bool {
        self.parent.is_some()
            && ws.thread(&self.tmid).is_some()
            && (self.composer.is_upload_dialog_open() || self.composer.is_confirm_open())
    }

    #[cfg(test)]
    pub(super) fn rested(&mut self) {
        self.composer.rested();
    }

    #[cfg(test)]
    pub(crate) fn upload_files(&self) -> usize {
        self.composer.upload_files()
    }

    fn fetch_parent(&mut self, ctx: &UpdateCtx<'_>) -> Task<Msg> {
        self.parent_loading = true;
        self.parent_error = None;
        let tmid = self.tmid.clone();
        ctx.rest_task(
            move |rest| async move { rest.get_message(&tmid).await.map(Box::new) },
            Msg::Parent,
        )
    }

    /// The session is connected again: a page that failed or never came is
    /// asked again (as the room's, `RoomView::on_reconnect`).
    pub fn on_reconnect(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Msg> {
        let missing = ctx
            .workspace
            .thread(&self.tmid)
            .is_some_and(|t| !t.pagination.loaded || t.pagination.error.is_some());
        if self.opened && missing {
            self.load_page(ctx)
        } else {
            Task::none()
        }
    }

    /// Requests the next (older) page of replies, if any.
    fn load_page(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Msg> {
        let Some((offset, ticket)) = ctx.workspace.begin_load_thread_ticket(&self.tmid) else {
            return Task::none();
        };
        self.ticket = Some(ticket);
        let tmid = self.tmid.clone();
        ctx.rest_task(
            move |rest| async move {
                let count = page_count(offset, u64::from(PAGE_SIZE));
                rest.thread_messages_latest(&tmid, offset, count).await
            },
            move |r| Msg::Page(ticket, r.map_err(|e| page_failure(&e))),
        )
    }

    /// The first page has come while the user reads up in the saved replies,
    /// and it does not reach down to them all: a larger one first, so that
    /// what is read does not go with it (as `RoomView::reach_saved`).
    fn reach_saved(
        &mut self,
        ticket: PageTicket,
        page: &Paginated<RcMessage>,
        ctx: &UpdateCtx<'_>,
    ) -> Option<Task<Msg>> {
        let t = ctx.workspace.thread(&self.tmid)?;
        let to = t.oldest_seeded().filter(|_| t.shows_cached())?;
        let oldest = page.items.iter().filter_map(|m| m.ts).min()?;
        if self.follow.at_bottom
            || t.pagination.loaded
            || !t.is_outstanding(ticket)
            || self.reached == Some(ticket)
            || !page.has_more()
            || oldest.timestamp_millis() <= to
        {
            return None;
        }
        self.reached = Some(ticket);
        let (tmid, page) = (self.tmid.clone(), page.clone());
        Some(ctx.rest_task(
            move |rest| async move {
                let more = 2 * u64::from(PAGE_SIZE);
                Ok(rest
                    .thread_messages_latest(&tmid, 0, more)
                    .await
                    .unwrap_or(page))
            },
            move |r| Msg::Page(ticket, r.map_err(|e| page_failure(&e))),
        ))
    }

    /// The server does not let the user read this thread (any more): nothing
    /// saved of it stays.
    fn refused(&mut self, text: String, ws: &mut Workspace) {
        let rid = ws.thread(&self.tmid).map(|t| t.rid().to_owned());
        let Some(rid) = rid else { return };
        ws.refuse_page(&rid, Some(&self.tmid), !self.parent_known);
        if !self.parent_known {
            self.parent = None;
            self.parent_error = Some(text);
        }
    }

    fn refresh_parent(&mut self, ws: &Workspace) {
        let parent = ws.thread(&self.tmid).and_then(|t| t.parent()).cloned();
        if let Some(p) = &parent
            && !self.tshow_set
        {
            self.tshow = also_send_default(ws, p.tcount);
            self.tshow_set = true;
        }
        self.parent = parent.map(|message| TimelineItem {
            message,
            state: DeliveryState::Sent,
        });
    }

    fn thread_unread(&self, ws: &Workspace, rid: &str) -> bool {
        ws.subscription(rid)
            .and_then(|s| s.tunread.as_ref())
            .is_some_and(|l| l.contains(&self.tmid))
    }

    /// `chat.readThread` when the thread is due a read mark (unread replies,
    /// or with read receipts on a new reply from someone else), is on screen
    /// and the view is at the bottom.
    pub fn mark_read(&mut self, ctx: &UpdateCtx<'_>) -> Task<Msg> {
        // Not while the offline cache is shown (the server's state is unknown).
        // Nor before the first page, which reads: nothing was shown yet, or
        // only replies that it replaces.
        let ws = &*ctx.workspace;
        let replaced = ws
            .thread(&self.tmid)
            .is_some_and(|t| t.has_seeded() || !t.pagination.loaded);
        if !self.visible || ws.from_cache() || replaced || !self.follow.at_bottom {
            return Task::none();
        }
        let newest = reads::newest_reply_from_others(ctx.workspace, &self.tmid);
        if !reads::thread_read_due(
            self.thread_unread(ctx.workspace, ctx.rid),
            ctx.workspace.settings().read_receipts_enabled(),
            newest,
            self.read_upto,
        ) {
            return Task::none();
        }
        if self.reading {
            // Checked again when the request in flight ends.
            self.read_again = true;
            return Task::none();
        }
        self.reading = true;
        self.read_undo = Some(self.read_upto);
        self.read_upto = self.read_upto.max(newest);
        let tmid = self.tmid.clone();
        ctx.rest_task(
            move |rest| async move { rest.read_thread(&tmid).await },
            Msg::MarkedRead,
        )
    }

    fn following(&self, ws: &Workspace) -> bool {
        use rustket_core::own_state::{self, OwnState};
        self.parent
            .as_ref()
            .is_some_and(|p| match own_state::follow(&p.message, ws.user_id()) {
                OwnState::Yes => true,
                OwnState::No => false,
                OwnState::Unknown => self.follow_sent == Some(true),
            })
    }

    /// Follow/unfollow is offered when the parent's actions offer it.
    fn can_follow(&self, ws: &Workspace) -> bool {
        self.parent.as_ref().is_some_and(|p| {
            interact::available(ws, self.items.source(), &p.message, Utc::now())
                .iter()
                .any(|a| matches!(a, Act::Follow | Act::Unfollow))
        })
    }

    /// The star toggle, once the parent is loaded (see [`star_thread_offer`]).
    fn star_offer(&self, ws: &Workspace) -> Option<bool> {
        self.parent
            .as_ref()
            .and_then(|p| star_thread_offer(ws, &p.message))
    }

    /// Pending replies in this thread (a send adds one).
    fn pending_count(&self, ws: &Workspace) -> usize {
        ws.thread(&self.tmid).map_or(0, |t| t.pending().count())
    }

    fn with_composer(a: Action<composer::Message>) -> Action<Msg> {
        let mut out = a.map(Msg::Composer);
        // Composer effects stay inside the thread: its own intents never
        // reach the room composer.
        out.effects.retain(|e| !matches!(e, Effect::Compose(_)));
        out
    }

    /// Routes composer requests of the rows to the thread composer.
    fn route(&mut self, a: Action<ItemMsg>, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        let mut out = Action {
            task: a.task.map(Msg::Item),
            effects: Vec::new(),
        };
        for e in a.effects {
            match e {
                Effect::Compose(ComposeIntent::ReplyInThread(_)) => {
                    out.task = Task::batch([out.task, self.focus_composer()]);
                }
                Effect::Compose(intent) => {
                    let c = Self::with_composer(self.composer.intent(intent, ctx));
                    out.task = Task::batch([out.task, c.task]);
                    out.effects.extend(c.effects);
                }
                other => out.effects.push(other),
            }
        }
        out
    }

    pub fn update(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        match msg {
            Msg::Item(m) => {
                let was = self.items.viewer.image_open();
                let a = self.items.update(m, ctx);
                let viewer = self.after_viewer(ctx);
                let looks = self.items.viewer.image_open() || self.returning.is_some();
                self.follow
                    .look_away(was, looks, ctx.workspace.thread(&self.tmid));
                let mut a = self.route(a, ctx);
                a.task = Task::batch([a.task, viewer]);
                a
            }
            Msg::Composer(m) => {
                let before = self.pending_count(ctx.workspace);
                self.composer.set_tshow(self.tshow);
                let a = self.composer.update(m, ctx);
                // A reply was sent: with the `default` preference the box
                // unchecks itself (like the web).
                if self.pending_count(ctx.workspace) > before
                    && also_send_preference(ctx.workspace) == "default"
                {
                    self.tshow = false;
                }
                let mut a = Self::with_composer(a);
                if self.pending_count(ctx.workspace) > before {
                    self.follow.follow_bottom();
                    a.task = Task::batch([a.task, self.snap_to_bottom()]);
                }
                a
            }
            Msg::Parent(r) => {
                self.parent_loading = false;
                match r {
                    Ok(m) => {
                        if m.tmid.is_some() {
                            // A reply, not a parent: show its thread instead.
                            let tmid = m.tmid.clone().unwrap_or_default();
                            return Action::effect(Effect::OpenPanel(super::Kind::Thread(tmid)));
                        }
                        self.parent_known = true;
                        ctx.workspace.apply_message(*m);
                        self.refresh_parent(ctx.workspace);
                    }
                    Err(e) => self.parent_error = Some(common::failure_text(&e)),
                }
                Action::none()
            }
            Msg::Page(ticket, r) => {
                if let Err(e) = &r {
                    tracing::debug!(tmid = %self.tmid, error = %e.text, "thread page failed");
                }
                if let Ok(page) = &r
                    && let Some(task) = self.reach_saved(ticket, page, ctx)
                {
                    return Action::task(task);
                }
                let first = ctx
                    .workspace
                    .thread(&self.tmid)
                    .is_some_and(|t| !t.pagination.loaded);
                let applied = ctx.workspace.finish_load_thread_ticket(
                    &self.tmid,
                    ticket,
                    r.clone().map_err(|e| e.text),
                );
                if applied
                    && first
                    && let Err(e) = r.as_ref()
                    && e.refused
                {
                    self.refused(e.text.clone(), ctx.workspace);
                }
                let mut tasks = Vec::new();
                let loaded = ctx
                    .workspace
                    .thread(&self.tmid)
                    .is_some_and(|t| t.pagination.loaded);
                if applied && r.is_ok() {
                    // A dropped page (it did not adjoin the loaded replies), or
                    // one that brought no older reply: ask again.
                    let again = ctx.workspace.thread(&self.tmid).is_some_and(|t| {
                        let p = &t.pagination;
                        let none = p.last_page_added == 0 && p.has_more_before;
                        (none || p.asks_again()) && !first
                    });
                    if again {
                        tasks.push(self.load_page(ctx));
                    }
                    if first && loaded {
                        // Opening the thread reads it (like the web).
                        tasks.push(self.mark_read(ctx));
                    }
                }
                // The page was stale after a reset: load the newest replies
                // again.
                tasks.push(self.ensure_loaded(ctx));
                tasks.push(first_page_later(
                    ctx.workspace.thread(&self.tmid),
                    Msg::FirstPageAgain,
                ));
                tasks.push(self.reveal_focus(ctx));
                tasks.push(self.seek_focus(ctx));
                Action::task(Task::batch(tasks))
            }
            // Without a connection the next one asks (`on_reconnect`).
            Msg::FirstPageAgain(failed) => {
                let t = ctx.workspace.thread(&self.tmid);
                if t.and_then(|t| t.failed_first_page()) == Some(failed)
                    && *ctx.workspace.connection() == ConnectionState::Connected
                {
                    Action::task(self.load_page(ctx))
                } else {
                    Action::none()
                }
            }
            Msg::Retry => {
                let mut tasks = Vec::new();
                if self.parent.is_none() {
                    tasks.push(self.fetch_parent(ctx));
                }
                tasks.push(self.load_page(ctx));
                Action::task(Task::batch(tasks))
            }
            Msg::ReachedTop => Action::task(self.reach_top(ctx)),
            Msg::Scrolled(vp) => {
                let tl = ctx.workspace.thread(&self.tmid);
                let s = self.follow.scrolled(&vp, tl);
                let look = self.place.look(&self.scroll_id, &self.follow, tl);
                let mut tasks = vec![look.map(Msg::Looking)];
                if s.back_at_bottom {
                    tasks.push(self.mark_read(ctx));
                }
                if s.near_top {
                    tasks.push(self.reach_top(ctx));
                }
                Action::task(Task::batch(tasks))
            }
            Msg::Looking(places) => {
                self.place.looked(places);
                Action::none()
            }
            Msg::JumpToLatest => {
                self.follow.follow_bottom();
                // A click: the window is focused and the thread visible.
                Action::task(Task::batch([self.snap_to_bottom(), self.mark_read(ctx)]))
            }
            Msg::AlsoSend(on) => {
                self.tshow = on;
                self.tshow_set = true;
                self.composer.set_tshow(on);
                Action::none()
            }
            Msg::ToggleFollow => {
                if self.follow_busy || !self.can_follow(ctx.workspace) {
                    return Action::none();
                }
                self.follow_busy = true;
                let follow = !self.following(ctx.workspace);
                self.follow_sent = Some(follow);
                let tmid = self.tmid.clone();
                Action::task(ctx.rest_task(
                    move |rest| async move {
                        if follow {
                            rest.follow_message(&tmid).await
                        } else {
                            rest.unfollow_message(&tmid).await
                        }
                    },
                    Msg::Followed,
                ))
            }
            Msg::Followed(r) => {
                self.follow_busy = false;
                match r {
                    Ok(()) => Action::none(),
                    Err(e) => {
                        self.follow_sent = None;
                        Action::effect(common::error_toast(
                            &t!("room_panel.thread_follow_failed"),
                            &e,
                        ))
                    }
                }
            }
            Msg::ToggleKeep => {
                let Some(kept) = keep_offer(ctx.workspace, ctx.rid, &self.tmid) else {
                    return Action::none();
                };
                Action::effect(Effect::KeepThread {
                    rid: ctx.rid.to_owned(),
                    tmid: self.tmid.clone(),
                    keep: !kept,
                })
            }
            Msg::ToggleStar => {
                let Some(starred) = self.star_offer(ctx.workspace) else {
                    return Action::none();
                };
                Action::effect(Effect::StarThread {
                    rid: ctx.rid.to_owned(),
                    tmid: self.tmid.clone(),
                    on: !starred,
                })
            }
            Msg::ToggleFlagMenu => {
                self.flag_menu = !self.flag_menu;
                Action::none()
            }
            Msg::CloseFlagMenu => {
                self.flag_menu = false;
                Action::none()
            }
            Msg::Flag(color) => {
                self.flag_menu = false;
                if !crate::workspace::flag_menu::can_flag_thread(ctx.workspace, ctx.rid, &self.tmid)
                {
                    return Action::none();
                }
                Action::effect(Effect::SetFlag(rustket_core::flags::FlagEdit::Thread {
                    rid: ctx.rid.to_owned(),
                    tmid: self.tmid.clone(),
                    color,
                }))
            }
            Msg::ToggleExpand => {
                self.expanded = !self.expanded;
                Action::none()
            }
            Msg::MarkedRead(r) => {
                self.reading = false;
                let undo = self.read_undo.take();
                if let Err(e) = r {
                    tracing::debug!(tmid = %self.tmid, error = %e, "chat.readThread failed");
                    // Not marked: the next change asks again.
                    if let Some(upto) = undo {
                        self.read_upto = upto;
                    }
                }
                // A reply that arrived meanwhile may have marked it unread
                // again (still gated by the read rule and bottom).
                if std::mem::take(&mut self.read_again) {
                    return Action::task(self.mark_read(ctx));
                }
                Action::none()
            }
            Msg::Reveal(mid) => {
                let task = list::reveal_at(self.scroll_id.clone(), row_id(&mid), true);
                Action::task(task.map(move |y| Msg::Revealed(mid.clone(), y)))
            }
            Msg::Revealed(mid, y) => {
                // Not for the reveal of an earlier focus.
                let current = self.selected.as_ref().is_some_and(|(m, _)| *m == mid);
                if current && self.follow.revealed(y, ctx.workspace.thread(&self.tmid)) {
                    // Like scrolling back to the bottom (`Msg::Scrolled`).
                    Action::task(self.mark_read(ctx))
                } else {
                    Action::none()
                }
            }
            Msg::LookFor(mid) => {
                let task = list::is_on_screen(self.scroll_id.clone(), row_id(&mid));
                Action::task(task.map(move |on| Msg::Looked(mid.clone(), on)))
            }
            Msg::Looked(mid, on_screen) => {
                if self.returning.take_if(|r| r.mid == mid).is_none() {
                    return Action::none();
                }
                if on_screen {
                    self.follow.looked_back();
                    return Action::none();
                }
                if mid == self.tmid {
                    // The parent stands at the top.
                    if let Some(t) = ctx.workspace.thread(&self.tmid) {
                        self.follow.hold_end(t);
                    }
                    return Action::task(iced::widget::operation::snap_to(
                        self.scroll_id.clone(),
                        iced::widget::scrollable::RelativeOffset::END,
                    ));
                }
                self.focus = Some(mid);
                let reveal = self.reveal(ctx);
                // Not one to look for when it has gone meanwhile.
                self.focus = None;
                self.follow.looked_back();
                Action::task(reveal)
            }
            Msg::Unselect(stamp) => {
                if self.selected.as_ref().is_some_and(|(_, s)| *s == stamp) {
                    self.selected = None;
                }
                Action::none()
            }
        }
    }

    fn snap_to_bottom(&self) -> Task<Msg> {
        iced::widget::operation::snap_to(
            self.scroll_id.clone(),
            iced::widget::scrollable::RelativeOffset::START,
        )
    }

    /// Near the top: builds more of the loaded replies, else requests the
    /// next older page.
    fn reach_top(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Msg> {
        let Some(t) = ctx.workspace.thread(&self.tmid) else {
            return Task::none();
        };
        if !self.follow.grow(t) {
            return Task::none();
        }
        let p = &t.pagination;
        if p.loaded && p.has_more_before && !p.loading_before && p.error.is_none() {
            self.load_page(ctx)
        } else {
            Task::none()
        }
    }

    /// The thread timeline was reset (resync, history import): load the
    /// newest replies again, following the bottom.
    fn ensure_loaded(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Msg> {
        if !self.opened {
            return Task::none();
        }
        let idle = ctx.workspace.thread(&self.tmid).is_some_and(|t| {
            let p = &t.pagination;
            !p.loaded && !p.loading_before && p.error.is_none()
        });
        if !idle {
            return Task::none();
        }
        self.follow.follow_bottom();
        Task::batch([self.load_page(ctx), self.snap_to_bottom()])
    }

    /// The reply to reveal is not loaded yet: requests the next older page,
    /// or forgets it when the whole thread is loaded (a reply that is not
    /// there must not jump the view later).
    fn seek_focus(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Msg> {
        if self.focus.is_none() {
            return Task::none();
        }
        let Some(p) = ctx.workspace.thread(&self.tmid).map(|t| &t.pagination) else {
            return Task::none();
        };
        if !p.loaded || p.loading_before {
            return Task::none();
        }
        if p.has_more_before && p.error.is_none() {
            self.load_page(ctx)
        } else {
            self.focus = None;
            Task::none()
        }
    }

    /// [`Self::reveal`], but not among saved replies the first page is to
    /// replace: it reveals once it is there.
    fn reveal_focus(&mut self, ctx: &UpdateCtx<'_>) -> Task<Msg> {
        let t = ctx.workspace.thread(&self.tmid);
        if t.is_some_and(|t| t.cached_awaits_page()) {
            return Task::none();
        }
        self.reveal(ctx)
    }

    /// Scrolls to the focused reply once it is loaded and highlights it for
    /// a moment (like the room timeline).
    fn reveal(&mut self, ctx: &UpdateCtx<'_>) -> Task<Msg> {
        let Some(mid) = self.focus.clone() else {
            return Task::none();
        };
        let Some(t) = ctx.workspace.thread(&self.tmid) else {
            return Task::none();
        };
        if !self.follow.hold_at(t, &mid) {
            return Task::none();
        }
        self.focus = None;
        self.stamp += 1;
        let stamp = self.stamp;
        self.selected = Some((mid.clone(), stamp));
        Task::batch([
            // After the frame that builds the row.
            Task::perform(tokio::time::sleep(Duration::from_millis(60)), move |_| {
                Msg::Reveal(mid.clone())
            }),
            Task::perform(
                tokio::time::sleep(crate::room::timeline::selected_for(
                    ctx.prefs.indicator_scheme,
                )),
                move |_| Msg::Unselect(stamp),
            ),
        ])
    }

    /// What the lightbox asks of its list (as in the room's timeline).
    fn after_viewer(&mut self, ctx: &mut UpdateCtx<'_>) -> Task<Msg> {
        let mut tasks = Vec::new();
        if self.items.viewer.take_page() {
            tasks.push(self.load_page(ctx));
        }
        if let Some(mid) = self.items.viewer.take_last_seen() {
            self.returning = Some(list::Returning::new(mid.clone()));
            // After the frame that gives the row its id.
            tasks.push(Task::perform(
                tokio::time::sleep(Duration::from_millis(60)),
                move |_| Msg::LookFor(mid.clone()),
            ));
        }
        Task::batch(tasks)
    }

    #[cfg(test)]
    pub(super) fn marked(&self) -> Option<i64> {
        self.read_upto
    }

    #[cfg(test)]
    pub(super) fn read_state(&self, ws: &Workspace) -> String {
        let parent = self.parent.as_ref().map(|p| &p.message.id);
        let due = reads::thread_read_due(
            ws.thread(&self.tmid)
                .is_some_and(|t| self.thread_unread(ws, t.rid())),
            ws.settings().read_receipts_enabled(),
            reads::newest_reply_from_others(ws, &self.tmid),
            self.read_upto,
        );
        format!("{} parent {parent:?} due {due}", self.tmid)
    }

    pub fn on_changes(&mut self, changes: &Changes, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        self.items.follow_pictures(ctx);
        let viewer = self.after_viewer(ctx);
        let mut a = self.on_messages(changes, ctx);
        a.task = Task::batch([a.task, viewer]);
        a
    }

    fn on_messages(&mut self, changes: &Changes, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        let mut tasks = Vec::new();
        let mut effects = Vec::new();
        let c = Self::with_composer(self.composer.on_changes(changes, ctx));
        tasks.push(c.task);
        effects.extend(c.effects);
        if changes.threads.contains(&self.tmid) || changes.timelines.contains(ctx.rid) {
            let had_parent = self.parent.is_some();
            self.refresh_parent(ctx.workspace);
            let mut snap = false;
            if let Some(t) = ctx.workspace.thread(&self.tmid) {
                let parent = self.tmid.clone();
                self.items.prune(|mid| mid == parent || t.contains(mid));
                tasks.push(self.items.follow_receipts(ctx).task.map(Msg::Item));
                // An own reply written while scrolled up: jump down.
                snap = self.follow.on_changes(t);
                tasks.push(self.place.follow(&self.scroll_id, &self.follow, t));
                // The rows may have moved by it.
                let look = self.place.look(&self.scroll_id, &self.follow, Some(t));
                tasks.push(look.map(Msg::Looking));
                // The first page failed before the saved replies came.
                if self.place.came() {
                    tasks.push(first_page_later(Some(t), Msg::FirstPageAgain));
                }
            }
            // The parent was deleted: the web closes the thread.
            if had_parent && self.parent.is_none() && ctx.workspace.thread(&self.tmid).is_some() {
                effects.push(Effect::ClosePanel);
            }
            // New replies while at the bottom: keep following them.
            if snap || self.follow.at_bottom {
                tasks.push(self.snap_to_bottom());
            }
            tasks.push(self.ensure_loaded(ctx));
        }
        // New replies with read receipts on (the rule decides whether
        // anything is sent).
        if changes.threads.contains(&self.tmid) && ctx.workspace.settings().read_receipts_enabled()
        {
            tasks.push(self.mark_read(ctx));
        }
        Action {
            task: Task::batch(tasks),
            effects,
        }
    }

    pub fn subscription(&self) -> Subscription<Msg> {
        self.composer.subscription().map(Msg::Composer)
    }

    /// The look for a closed picture's row took too long
    /// ([`list::Returning`]).
    pub fn stop_looking(&mut self) {
        if self.returning.take_if(|r| r.is_over()).is_some() {
            self.follow.looked_back();
        }
    }

    /// Whether [`Self::overlay`] shows something, or is just closed and the
    /// reply seen last in it is looked for.
    pub fn has_overlay(&self) -> bool {
        self.items.has_overlay() || self.returning.is_some()
    }

    /// The open dialog or lightbox.
    pub fn overlay<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<(u8, Element<'a, Msg>, Msg)> {
        self.items
            .overlay(ctx)
            .map(|(k, e, d)| (k, e.map(Msg::Item), Msg::Item(d)))
    }

    /// Header title: an excerpt of the parent message, read from a bounded
    /// prefix (the header is drawn every frame; a parent may hold 1 MiB).
    pub fn title(&self) -> String {
        const TITLE_SOURCE_CHARS: usize = 1024;
        let s = self
            .parent
            .as_ref()
            .map(|p| render::excerpt(&p.message, TITLE_SOURCE_CHARS))
            .unwrap_or_default();
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if s.is_empty() {
            return t!("room_panel.thread").into_owned();
        }
        if s.chars().count() > 80 {
            let cut: String = s.chars().take(80).collect();
            format!("{cut}…")
        } else {
            s
        }
    }

    /// Expand, follow, star, keep-in-sidebar and flag buttons for the panel
    /// header.
    pub fn header_actions<'a>(&'a self, ctx: &ViewCtx<'a>) -> Vec<Element<'a, Msg>> {
        let mut out = Vec::new();
        out.push(icon_button_with(
            if self.expanded {
                Icon::Minimize2
            } else {
                Icon::Maximize2
            },
            Some(Msg::ToggleExpand),
            if self.expanded {
                t!("room_panel.thread_collapse").into_owned()
            } else {
                t!("room_panel.thread_expand").into_owned()
            },
            false,
            32.0,
        ));
        if self.can_follow(ctx.workspace) {
            let following = self.following(ctx.workspace);
            out.push(icon_button_with(
                if following { Icon::Bell } else { Icon::BellOff },
                (!self.follow_busy).then_some(Msg::ToggleFollow),
                if following {
                    t!("room_panel.thread_following").into_owned()
                } else {
                    t!("room_panel.thread_not_following").into_owned()
                },
                following,
                32.0,
            ));
        }
        if let Some(starred) = self.star_offer(ctx.workspace) {
            out.push(icon_button_with(
                if starred { Icon::StarOff } else { Icon::Star },
                Some(Msg::ToggleStar),
                if starred {
                    t!("sidebar.unstar_thread").into_owned()
                } else {
                    t!("sidebar.star_thread").into_owned()
                },
                starred,
                32.0,
            ));
        }
        if let Some(kept) = keep_offer(ctx.workspace, ctx.rid, &self.tmid) {
            out.push(icon_button_with(
                if kept {
                    Icon::BookmarkX
                } else {
                    Icon::Bookmark
                },
                Some(Msg::ToggleKeep),
                if kept {
                    t!("sidebar.unkeep_thread").into_owned()
                } else {
                    t!("sidebar.keep_thread").into_owned()
                },
                kept,
                32.0,
            ));
        }
        if self.parent.is_some()
            && crate::workspace::flag_menu::can_flag_thread(ctx.workspace, ctx.rid, &self.tmid)
        {
            out.push(self.flag_button(ctx.workspace));
        }
        out
    }

    /// The flag button: the current flag's name as its tooltip; opens the
    /// flag block as a menu.
    fn flag_button<'a>(&'a self, ws: &Workspace) -> Element<'a, Msg> {
        let flags = ws.flags();
        let current = ws.thread_flag(&self.tmid);
        let tip = match current {
            Some(c) => crate::workspace::flag_menu::flag_name(flags, c),
            None => t!("sidebar.menu_flag").into_owned(),
        };
        let trigger = icon_button_with(
            Icon::Flag,
            Some(Msg::ToggleFlagMenu),
            tip,
            current.is_some(),
            32.0,
        );
        let entries = crate::workspace::flag_menu::entries(flags, current, Msg::Flag);
        rustket_ui::widget::popover_menu(
            trigger,
            &entries,
            self.flag_menu,
            Msg::CloseFlagMenu,
            rustket_ui::widget::Placement::BelowEnd,
        )
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let ws = ctx.workspace;
        let Some(parent) = &self.parent else {
            if let Some(e) = &self.parent_error {
                return common::error_state(e, Msg::Retry);
            }
            return common::loading();
        };
        let Some(tl) = ws.thread(&self.tmid) else {
            return common::loading();
        };
        let env = trow::Env {
            server_id: ctx.server_id,
            server: ctx.server,
            ws,
            images: ctx.images,
            render: &self.items.viewer.render,
            prefs: ctx.prefs,
            rid: ctx.rid,
            source: self.items.source(),
            collapse: &self.items.viewer.collapse,
        };
        let common_ = list::Common::new(ctx, ctx.rid);
        let me = ws.user_id().unwrap_or_default();
        let menu = self.items.menu.as_deref();
        let selected = self.selected.as_ref().map(|(m, _)| m.as_str());
        let flags = |m: &RcMessage, sequential: bool| trow::RowFlags {
            sequential,
            menu_open: menu == Some(m.id.as_str()),
            thread_unread: false,
            selected: selected == Some(m.id.as_str()),
            ..trow::RowFlags::default()
        };
        let mut col = keyed_list::<u64, Msg, _, _>()
            .width(Length::Fill)
            .padding(Padding::ZERO.top(SPACE_2));
        let parent_row = list::PlannedRow {
            item: parent,
            new_day: parent.message.ts.is_some(),
            unread_before: false,
            sequential: false,
        };
        let parent_el =
            list::row(env, &common_, &parent_row, flags(&parent.message, false)).map(Msg::Item);
        let returning = self.returning.as_ref().map(|r| &r.mid);
        let parent_el = if self.place.named() || returning == Some(&self.tmid) {
            list::anchored(parent_el, &self.tmid)
        } else {
            parent_el
        };
        col = col.push(list::id_key(&parent.message.id), parent_el);
        let count = parent.message.tcount.unwrap_or(0).max(
            tl.iter()
                .filter(|i| !i.is_pending())
                .count()
                .try_into()
                .unwrap_or(0),
        );
        col = col.push(
            list::TOP_KEY,
            sensor(self.replies_head(tl, count, tl.shows_cached()))
                .key((tl.len(), self.follow.window, tl.pagination.loading_before))
                .anticipate(list::TOP_THRESHOLD)
                .on_show(|_| Msg::ReachedTop),
        );
        let mut plan = list::plan(
            tl,
            list::visible_in(ws, ctx.rid),
            self.follow.frozen(),
            self.follow.window,
            me,
            ws.settings().grouping_period_secs(),
            &Local,
        );
        let shown: std::collections::HashSet<&str> = plan
            .rows
            .iter()
            .map(|r| r.item.message.id.as_str())
            .chain([parent.message.id.as_str()])
            .collect();
        self.items.viewer.collapse.retain(|mid| shown.contains(mid));
        // The parent's day separator covers replies of the same day.
        let more_above = plan.more_above;
        if let Some(first) = plan.rows.first_mut().filter(|_| !more_above) {
            first.new_day = first.item.message.ts.is_some()
                && rustket_core::timeline::is_new_day(
                    Some(&parent.message),
                    &first.item.message,
                    &Local,
                );
        }
        for r in &plan.rows {
            let m = &r.item.message;
            let f = flags(m, r.sequential);
            let el = list::row(env, &common_, r, f).map(Msg::Item);
            let el = if f.selected || self.place.named() || returning == Some(&m.id) {
                list::anchored(el, &m.id)
            } else {
                el
            };
            col = col.push(list::id_key(&m.id), el);
        }
        let new_below = plan.new_below;
        let scrolled_up = !self.follow.at_bottom || new_below > 0;
        let sign = list::page_sign(ws, tl);
        let failed = t!("room_panel.thread_failed").into_owned();
        let end = list::list_end(
            self.place.room_at_end(),
            sign.filter(|_| !scrolled_up),
            failed.clone(),
            Msg::Retry,
        );
        let list = scrollable(col.push(list::END_KEY, end))
            .id(self.scroll_id.clone())
            .anchor_bottom()
            .on_scroll(Msg::Scrolled)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::scrollable);
        let jump = scrolled_up.then(|| {
            let label = if new_below > 0 {
                t!("room_panel.thread_new_replies", count = new_below).into_owned()
            } else {
                t!("room_timeline.jump_to_latest").into_owned()
            };
            (label, Msg::JumpToLatest)
        });
        let list = list::with_page_sign(
            list.into(),
            sign.filter(|_| scrolled_up),
            failed,
            Msg::Retry,
        );
        let list = list::with_jump_button(list, jump);
        let mut bottom = column![].spacing(0);
        if rustket_core::permissions::post_block(ws, ctx.rid).is_none() {
            bottom = bottom.push(
                container(
                    checkbox(self.tshow)
                        .label(t!("room_panel.thread_also_send").into_owned())
                        .on_toggle(Msg::AlsoSend)
                        .size(16)
                        .text_size(TEXT_SMALL)
                        .style(style::checkbox),
                )
                .padding([SPACE_1, SPACE_4]),
            );
        }
        bottom = bottom.push(self.composer.view(ctx).map(Msg::Composer));
        column![
            container(list).width(Length::Fill).height(Length::Fill),
            bottom
        ]
        .height(Length::Fill)
        .into()
    }

    /// "N replies" with the older-replies state below the parent; `over_saved`:
    /// the sign under the replies, or the offline strip, says how it stands with
    /// the first page.
    fn replies_head<'a>(
        &self,
        tl: &rustket_core::timeline::Timeline,
        count: u64,
        over_saved: bool,
    ) -> Element<'a, Msg> {
        let p = &tl.pagination;
        let label = t!(
            format!("room_panel.thread_replies_{}", render::plural(count)),
            count = count
        )
        .into_owned();
        let state: Element<'a, Msg> = if over_saved {
            space().height(0).into()
        } else if p.loading_before {
            row![
                spinner(14.0),
                text(t!("room_panel.thread_loading").into_owned())
                    .size(TEXT_CAPTION)
                    .style(style::text_hint)
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .into()
        } else if p.error.is_some() {
            row![
                text(t!("room_panel.thread_failed").into_owned())
                    .size(TEXT_CAPTION)
                    .style(style::text_danger),
                button(text(t!("room_panel.retry").into_owned()).size(TEXT_CAPTION))
                    .padding([0, 4])
                    .style(style::button_link)
                    .on_press(Msg::Retry)
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .into()
        } else if p.loaded && p.has_more_before {
            button(text(t!("room_panel.thread_older").into_owned()).size(TEXT_CAPTION))
                .padding([0, 4])
                .style(style::button_link)
                .on_press(Msg::ReachedTop)
                .into()
        } else {
            space().height(0).into()
        };
        column![
            row![
                text(label)
                    .size(TEXT_CAPTION)
                    .font(font_semibold())
                    .style(style::text_secondary),
                container(divider()).width(Length::Fill),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center),
            container(state).center_x(Length::Fill),
        ]
        .spacing(SPACE_1)
        .padding([SPACE_2, SPACE_4])
        .into()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
