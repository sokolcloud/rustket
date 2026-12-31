//! Message timeline of a room: grouped message rows with day/unread
//! separators, rich bodies (`room::render`), reactions, thread/discussion
//! summaries, hover toolbar and context menu actions, downloads, dialogs.
//! Scrolling is anchored to the bottom; older history loads near the top
//! (`Effect::LoadOlder`), new messages wait below a "jump to latest" button
//! while the user reads older ones. Only a window of the newest loaded
//! messages is built, and every row is a `lazy` widget.
//!
//! The row building ([`list`], [`row`]), the row interactions ([`interact`])
//! and the body interactions ([`viewer`]) are shared with the thread view.
//! Strings: `locales/room_timeline.yml` (`room_timeline.*`).

mod actions;
mod dialogs;
pub mod interact;
pub(crate) mod list;
pub(crate) mod pictures;
mod poll_card;
pub(crate) mod row;
pub(crate) mod select;
pub(crate) mod transfer;
pub mod viewer;

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use crate::i18n::t;
use chrono::Local;
use iced::widget::scrollable::{RelativeOffset, Viewport};
use iced::widget::{button, column, container, row as hrow, scrollable, sensor, space};
use iced::{Alignment, Element, Length, Padding, Subscription, Task};
use rocketchat::RcDate;
use rustket_core::config::IndicatorScheme;
use rustket_core::reads::SeenCount;
use rustket_core::workspace::Changes;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_CAPTION, TEXT_SMALL};
use rustket_ui::widget::{
    BadgeKind, BannerKind, empty_state, keyed_list, loading_placeholder, spinner, text,
};

use super::render::system;
use super::{Action, Effect, UpdateCtx, ViewCtx};

pub use actions::{
    Act, available as available_actions, channel_url, keep_offer, kept_thread_of, permalink,
    star_thread_offer,
};
pub use interact::{Interactions, Msg as ItemMsg, Source};
#[doc(hidden)]
pub use list::rows_counted;
pub use viewer::{Viewer, ViewerMsg, opens_image as viewer_opens_image};

/// History pages loaded at most while looking for a jump target.
const SEEK_PAGES: u32 = 20;
/// How long a jumped-to message stays highlighted: 4 s, Rocket.Chat 2 s
/// (`useTryToJumpToMessage`).
pub(crate) fn selected_for(scheme: IndicatorScheme) -> Duration {
    match scheme {
        IndicatorScheme::Rustket => Duration::from_secs(4),
        IndicatorScheme::RocketChat => Duration::from_secs(2),
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Scrolled near the top: request the next older page.
    ReachedTop,
    Scrolled(Viewport),
    JumpToLatest,
    /// Retry a failed history page.
    LoadOlder,
    Item(ItemMsg),
    /// Scroll the jumped-to message into view (once a frame shows it).
    Reveal(String),
    /// It was scrolled to this offset from the bottom.
    Revealed(String, f32),
    /// The highlight with this stamp ends.
    Unselect(u64),
    /// Whether the row of the message is on the screen, after the viewer closed.
    LookFor(String),
    Looked(String, bool),
    /// Leave selection mode (Cancel, Escape).
    ClearPicks,
    /// Forward the selected messages (asks for the target room).
    ForwardPicked,
    /// Copy the permalinks of the selected messages.
    CopyPickedLinks,
    /// The first unread message's row came into view (its id and the
    /// generation of the built window it was shown in).
    UnreadShown(String, u64),
    /// It went out of view.
    UnreadHidden(String, u64),
    /// The rows on the screen of a view scrolled up over saved rows.
    Looking(Vec<list::Place>),
}

/// A message being looked for in older history: `mid`, or the first unread
/// message (`None`, newer than the last-seen time `ts`).
#[derive(Debug, Clone)]
struct Seek {
    mid: Option<String>,
    ts: i64,
    pages: u32,
}

pub struct Timeline {
    rid: String,
    items: Interactions,
    /// Built window, bottom following and the frozen view while scrolled up.
    follow: list::Follow,
    scroll_id: iced::widget::Id,
    /// Jumped-to message and the stamp of its highlight.
    selected: Option<(String, u64)>,
    stamp: u64,
    /// The message of the picture last seen in the viewer that was closed: its
    /// row is looked for.
    pub(super) returning: Option<list::Returning>,
    /// Keeps the place in saved rows when the first page replaces them.
    reading: list::Reading,
    seek: Option<Seek>,
    /// Selected messages (`None`: not selecting).
    picked: Option<BTreeSet<String>>,
    /// The first unread message in view and the generation of the built
    /// window it was shown in: a sensor reports it, and a rebuilt window
    /// re-arms the sensor (a row moved or dropped by a rebuild reports no
    /// hide, so only the current generation counts).
    unread_in_view: Option<(String, u64)>,
    /// An own message came while scrolled up: the next pass jumps down to it.
    jump: bool,
    /// The messages that count as seen while their read mark waits, is on its
    /// way or failed, by id, with their time (ms), and the subscription's `ls`
    /// they were counted at ([`Self::count_seen`]).
    seen: HashMap<String, i64>,
    seen_ls: Option<i64>,
    /// The subscription's number of unread messages then.
    seen_count: SeenCount,
    /// The first history page waits for the room watch (set by the room
    /// view): a jump waits for it as for a page on its way.
    first_page_waits: bool,
}

/// The first history page is on its way: what the timeline holds came on
/// its own (realtime, a thread's fetched parent) and may go with the page
/// (`prune_below_window`), so a jump waits for it.
fn first_page_pending(tl: &rustket_core::timeline::Timeline) -> bool {
    !tl.pagination.loaded && tl.pagination.loading_before
}

/// The last seen time (ms) of room `rid`.
fn last_seen(ws: &rustket_core::Workspace, rid: &str) -> Option<i64> {
    let ls = ws.subscription(rid)?.ls?;
    Some(ls.timestamp_millis())
}

/// Unread messages of room `rid` may be older than its loaded history
/// (Rocket.Chat's `unreadNotLoaded`).
pub(crate) fn unread_not_loaded(ws: &rustket_core::Workspace, rid: &str) -> bool {
    let Some(ls) = ws.subscription(rid).and_then(|s| s.ls) else {
        return false;
    };
    ws.timeline(rid)
        .is_some_and(|t| t.unloaded_after(ls.timestamp_millis()))
}

/// Id of the container around a jumped-to row.
pub(crate) fn row_id(mid: &str) -> iced::widget::Id {
    iced::widget::Id::from(format!("message-row-{mid}"))
}

impl Timeline {
    pub fn new(rid: &str) -> Self {
        Self {
            rid: rid.to_owned(),
            items: Interactions::new(Source::Room),
            follow: list::Follow::default(),
            scroll_id: iced::widget::Id::unique(),
            selected: None,
            stamp: 0,
            returning: None,
            reading: list::Reading::default(),
            seek: None,
            picked: None,
            unread_in_view: None,
            jump: false,
            seen: HashMap::new(),
            seen_ls: None,
            seen_count: SeenCount::default(),
            first_page_waits: false,
        }
    }

    /// The room view's first history page waits for the room watch (or no
    /// longer).
    pub(crate) fn set_first_page_waits(&mut self, waits: bool) {
        self.first_page_waits = waits;
    }

    #[cfg(test)]
    pub(crate) fn read_state(&self) -> String {
        let mut seen: Vec<_> = self.seen.iter().collect();
        seen.sort();
        // Set with the first of them.
        let since = (!seen.is_empty()).then_some((self.seen_count, self.seen_ls));
        let bottom = self.follow.at_bottom;
        format!("seen {seen:?} {since:?} bottom {bottom}")
    }

    #[cfg(test)]
    pub(crate) fn follow_mut(&mut self) -> &mut list::Follow {
        &mut self.follow
    }

    /// The first unread message of the room: the oldest shown message from
    /// someone else newer than the subscription's last seen time (`ls`), like
    /// Rocket.Chat's read state manager, that does not count as seen yet
    /// ([`Self::count_seen`]). `None` without a subscription or `ls`.
    pub(crate) fn first_unread<'a>(
        &self,
        ws: &'a rustket_core::Workspace,
    ) -> Option<&'a rocketchat::models::Message> {
        let ls = ws.subscription(&self.rid)?.ls?.timestamp_millis();
        let me = ws.user_id().unwrap_or_default();
        let shown = list::visible_in(ws, &self.rid);
        ws.timeline(&self.rid)?
            .first_unread_after(ls, me, |m| shown(m) && !self.seen.contains_key(&m.id))
            .map(|i| &i.message)
    }

    /// The loaded unread messages of the room, those that count as seen too.
    fn loaded_unread<'a>(
        &self,
        ws: &'a rustket_core::Workspace,
    ) -> Vec<&'a rocketchat::models::Message> {
        let Some((t, ls)) = ws.timeline(&self.rid).zip(last_seen(ws, &self.rid)) else {
            return Vec::new();
        };
        let me = ws.user_id().unwrap_or_default();
        t.unread_after(ls, me, list::visible_in(ws, &self.rid))
            .map(|i| &i.message)
            .collect()
    }

    /// The number of loaded unread messages that do not count as seen (see
    /// [`Self::first_unread`]).
    pub(crate) fn unread_loaded_count(&self, ws: &rustket_core::Workspace) -> usize {
        let unread = self.loaded_unread(ws);
        let new = unread.iter().filter(|m| !self.seen.contains_key(&m.id));
        new.count()
    }

    /// The first unread message was on screen: it and what is loaded after it
    /// count as seen, as a read mark sent now covers them. A message that comes
    /// later does not: a mark that has to wait, or fails, never reaches it
    /// before it was on screen in its turn.
    pub(crate) fn count_seen(&mut self, ws: &rustket_core::Workspace) {
        for m in self.loaded_unread(ws) {
            if let Some(ts) = m.ts {
                self.seen.insert(m.id.clone(), ts.timestamp_millis());
            }
        }
        self.seen_ls = last_seen(ws, &self.rid);
        if ws.subscription(&self.rid).is_some() {
            self.seen_count = SeenCount::of_loaded(ws, &self.rid);
        }
    }

    /// Everything loaded counts as seen, and the subscription counts more
    /// unread messages than it did then: the number it has now. Rocket.Chat
    /// sends it before the message.
    pub(crate) fn announced(&self, ws: &rustket_core::Workspace) -> Option<SeenCount> {
        let sub = ws.subscription(&self.rid)?;
        (!self.seen.is_empty() && self.seen_count.exceeded(sub) && self.first_unread(ws).is_none())
            .then(|| SeenCount::of(sub))
    }

    /// The server has no message to show for the number `count`.
    pub(crate) fn nothing_announced(&mut self, count: SeenCount) {
        self.seen_count = count;
    }

    /// The subscription's `ls` moved: what it reached is read and counts no
    /// more, nor does anything once the room was marked unread elsewhere (`ls`
    /// went back, or lies below what counts as seen with unread messages).
    pub(crate) fn follow_last_seen(&mut self, ws: &rustket_core::Workspace) {
        let ls = last_seen(ws, &self.rid);
        if let Some(sub) = ws.subscription(&self.rid) {
            self.seen_count.follow(sub);
        }
        if self.seen.is_empty() || ls == self.seen_ls {
            return;
        }
        let back = ls < self.seen_ls;
        self.seen_ls = ls;
        self.seen.retain(|_, ts| Some(*ts) > ls);
        if back || ws.subscription(&self.rid).is_some_and(|s| s.unread > 0) {
            self.seen.clear();
        }
    }

    /// How many messages count as seen, and the time (ms) of the newest one
    /// older than the first unread message (none while that may be missing).
    pub(crate) fn counted_seen(&self, ws: &rustket_core::Workspace) -> (usize, Option<i64>) {
        let end = self.first_unread(ws).and_then(|m| m.ts);
        let end = end.map_or(i64::MAX, |ts| ts.timestamp_millis());
        let newest = self.seen.values().copied().filter(|ts| *ts < end).max();
        let newest = newest.filter(|_| !unread_not_loaded(ws, &self.rid));
        (self.seen.len(), newest)
    }

    /// The generation of the built window (the sensor key of the first
    /// unread row).
    pub fn generation(&self) -> u64 {
        self.follow.generation()
    }

    /// The number of rows built.
    #[cfg(test)]
    pub(crate) fn window(&self) -> usize {
        self.follow.window
    }

    /// Whether the row of message `mid` (the first unread one) is in view.
    pub fn unread_in_view(&self, mid: &str) -> bool {
        self.unread_in_view
            .as_ref()
            .is_some_and(|(m, g)| m == mid && *g == self.follow.generation())
    }

    /// Whether message `mid` arrived below the frozen view (scrolled up):
    /// it is not built and "jump to latest" counts it.
    pub fn below_view(&self, ws: &rustket_core::Workspace, mid: &str) -> bool {
        ws.timeline(&self.rid)
            .is_some_and(|tl| self.follow.below_frozen(tl, mid))
    }

    /// Selection mode is on.
    pub fn picking(&self) -> bool {
        self.picked.is_some()
    }

    /// Selects or deselects `mid` (starting selection mode); a full
    /// selection refuses more with a warning.
    fn pick(&mut self, mid: &str, ctx: &UpdateCtx<'_>) -> Action<Message> {
        let Some(item) = interact::find_item(ctx.workspace, ctx.rid, self.items.source(), mid)
        else {
            return Action::none();
        };
        let set = self.picked.get_or_insert_with(BTreeSet::new);
        if !set.contains(mid)
            && !select::pickable(
                ctx.workspace,
                self.items.source(),
                &item,
                chrono::Utc::now(),
            )
        {
            return Action::none();
        }
        self.items.menu = None;
        match select::toggle(set, mid, select::MAX_PICKED) {
            Ok(()) => Action::none(),
            Err(select::Full) => Action::effect(Effect::Toast(
                BannerKind::Warning,
                t!("room_timeline.pick_limit", max = select::MAX_PICKED).into_owned(),
                String::new(),
            )),
        }
    }

    /// Whether a read mark would clear anything (unread threads stay).
    fn unread(ctx: &UpdateCtx<'_>) -> bool {
        ctx.workspace
            .subscription(ctx.rid)
            .is_some_and(super::mark_clears)
    }

    fn snap_to_bottom(&self) -> Task<Message> {
        iced::widget::operation::snap_to(self.scroll_id.clone(), RelativeOffset::START)
    }

    /// The view follows the newest messages (not scrolled up, frozen or
    /// held at a jumped-to message).
    pub fn at_bottom(&self) -> bool {
        self.follow.at_bottom
    }

    /// The jumped-to message, if one is highlighted.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_ref().map(|(m, _)| m.as_str())
    }

    pub fn update(&mut self, msg: Message, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        match msg {
            Message::ReachedTop => self.reach_top(ctx),
            Message::LoadOlder => Action::effect(Effect::LoadOlder),
            Message::Scrolled(vp) => self.scrolled(vp, ctx),
            Message::JumpToLatest => {
                self.follow.follow_bottom();
                // A click: the window is focused and this room is visible.
                let mut a = Action::task(self.snap_to_bottom());
                if Self::unread(ctx) {
                    a = a.with(Effect::MarkRead);
                }
                a
            }
            Message::Item(ItemMsg::Act(mid, Act::Select)) => {
                self.items.menu = None;
                self.picked = Some(BTreeSet::new());
                self.pick(&mid, ctx)
            }
            Message::Item(ItemMsg::Pick(mid)) => self.pick(&mid, ctx),
            Message::Item(m) => {
                let was = self.items.viewer.image_open();
                let a = self.items.update(m, ctx).map(Message::Item);
                let a = self.after_viewer(a);
                let looks = self.items.viewer.image_open() || self.returning.is_some();
                self.follow
                    .look_away(was, looks, ctx.workspace.timeline(ctx.rid));
                a
            }
            Message::LookFor(mid) => {
                let task = list::is_on_screen(self.scroll_id.clone(), row_id(&mid));
                Action::task(task.map(move |on| Message::Looked(mid.clone(), on)))
            }
            Message::Looked(mid, on_screen) => {
                if self.returning.take_if(|r| r.mid == mid).is_none() {
                    return Action::none();
                }
                let a = if on_screen {
                    Action::none()
                } else {
                    self.select(&mid, ctx)
                };
                self.follow.looked_back();
                a
            }
            Message::ClearPicks => {
                self.picked = None;
                Action::none()
            }
            Message::ForwardPicked => {
                let Some(set) = self.picked.take() else {
                    return Action::none();
                };
                let refs = select::ordered_refs(ctx.workspace, ctx.rid, &set);
                if refs.is_empty() {
                    return Action::none();
                }
                Action::effect(Effect::Forward(refs))
            }
            Message::CopyPickedLinks => {
                let Some(set) = self.picked.as_ref().filter(|s| !s.is_empty()) else {
                    return Action::none();
                };
                let links = select::links(ctx.server, ctx.workspace, ctx.rid, set);
                Action::task(iced::clipboard::write(links)).with(Effect::Toast(
                    BannerKind::Success,
                    t!("room_timeline.links_copied").into_owned(),
                    String::new(),
                ))
            }
            Message::Reveal(mid) => {
                let task = list::reveal_at(self.scroll_id.clone(), row_id(&mid), true);
                Action::task(task.map(move |y| Message::Revealed(mid.clone(), y)))
            }
            Message::Revealed(mid, y) => {
                // Not for the reveal of an earlier jump.
                if self.selected() != Some(mid.as_str())
                    || !self.follow.revealed(y, ctx.workspace.timeline(ctx.rid))
                {
                    return Action::none();
                }
                // Like scrolling back to the bottom (see `scrolled`).
                if Self::unread(ctx) {
                    Action::effect(Effect::MarkRead)
                } else {
                    Action::none()
                }
            }
            Message::Unselect(stamp) => {
                if self.selected.as_ref().is_some_and(|(_, s)| *s == stamp) {
                    self.selected = None;
                }
                Action::none()
            }
            Message::Looking(places) => {
                self.reading.looked(places);
                Action::none()
            }
            Message::UnreadShown(mid, generation) => {
                // Nothing is seen among rows the first page replaces.
                let tl = ctx.workspace.timeline(ctx.rid);
                if !tl.is_some_and(|t| t.has_seeded()) {
                    self.unread_in_view = Some((mid, generation));
                }
                Action::none()
            }
            Message::UnreadHidden(mid, generation) => {
                if self.unread_in_view.as_ref() == Some(&(mid, generation)) {
                    self.unread_in_view = None;
                }
                Action::none()
            }
        }
    }

    /// What the lightbox asks of its list: the next older page, and once it is
    /// closed the message of the picture last seen.
    fn after_viewer(&mut self, mut action: Action<Message>) -> Action<Message> {
        if self.items.viewer.take_page() && !self.first_page_waits {
            action = action.with(Effect::LoadOlder);
        }
        if let Some(mid) = self.items.viewer.take_last_seen() {
            self.returning = Some(list::Returning::new(mid.clone()));
            // After the frame that gives the row its id.
            let look = Task::perform(tokio::time::sleep(Duration::from_millis(60)), move |_| {
                Message::LookFor(mid.clone())
            });
            action.task = Task::batch([action.task, look]);
        }
        action
    }

    #[cfg(test)]
    pub(crate) fn viewer_zoomed(&self) -> bool {
        self.items.viewer.zoomed()
    }

    /// The list and the row that is looked for after the viewer closed.
    #[cfg(test)]
    pub(crate) fn returning_row(&self) -> Option<(iced::widget::Id, iced::widget::Id)> {
        let r = self.returning.as_ref()?;
        Some((self.scroll_id.clone(), row_id(&r.mid)))
    }

    /// Shows the first unread message ([`Self::first_unread`]), loading older
    /// pages (up to [`SEEK_PAGES`]) while unread messages may be older than
    /// the loaded history. It does not mark the room read.
    pub fn jump_to_first_unread(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let Some(ls) = ctx.workspace.subscription(ctx.rid).and_then(|s| s.ls) else {
            return Action::none();
        };
        self.seek = Some(Seek {
            mid: None,
            ts: ls.timestamp_millis(),
            pages: 0,
        });
        self.continue_seek(ctx)
    }

    /// Shows message `mid` (sent at `ts`): highlighted and scrolled into
    /// view when it is loaded, after loading older pages (up to
    /// [`SEEK_PAGES`]) when it is older than the loaded history.
    pub fn jump_to(
        &mut self,
        mid: &str,
        ts: Option<RcDate>,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        let Some(tl) = ctx.workspace.timeline(ctx.rid) else {
            return Action::none();
        };
        if first_page_pending(tl) || self.first_page_waits {
            self.seek = Some(Seek {
                mid: Some(mid.to_owned()),
                ts: ts.map_or(i64::MAX, |t| t.timestamp_millis()),
                pages: 0,
            });
            return Action::none();
        }
        if tl.contains(mid) {
            self.seek = None;
            return self.select(mid, ctx);
        }
        match ts {
            // Not by the oldest message held: an own one that waits to be sent
            // can stand above history that is not loaded.
            Some(ts) if tl.unloaded_after(ts.timestamp_millis()) => {
                self.seek = Some(Seek {
                    mid: Some(mid.to_owned()),
                    ts: ts.timestamp_millis(),
                    pages: 0,
                });
                self.continue_seek(ctx)
            }
            _ => Action::effect(Effect::Toast(
                BannerKind::Info,
                t!("room_timeline.jump_not_loaded").into_owned(),
                String::new(),
            )),
        }
    }

    /// One more page towards the sought message, or the end of the search.
    fn continue_seek(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let Some(seek) = self.seek.clone() else {
            return Action::none();
        };
        let Some(tl) = ctx.workspace.timeline(ctx.rid) else {
            self.seek = None;
            return Action::none();
        };
        if first_page_pending(tl) || self.first_page_waits {
            return Action::none();
        }
        match &seek.mid {
            Some(mid) if tl.contains(mid) => {
                self.seek = None;
                return self.select(mid, ctx);
            }
            Some(_) => {}
            // Everything newer than the last seen time is loaded.
            None if !tl.unloaded_after(seek.ts) => {
                self.seek = None;
                return match self.first_unread(ctx.workspace).map(|m| m.id.clone()) {
                    Some(mid) => self.select(&mid, ctx),
                    None => Action::none(),
                };
            }
            None => {}
        }
        let p = &tl.pagination;
        if p.loading_before {
            return Action::none();
        }
        if !tl.unloaded_after(seek.ts)
            || !p.has_more_before
            || p.error.is_some()
            || seek.pages >= SEEK_PAGES
        {
            self.seek = None;
            return Action::effect(Effect::Toast(
                BannerKind::Info,
                t!("room_timeline.jump_not_loaded").into_owned(),
                String::new(),
            ));
        }
        if let Some(s) = &mut self.seek {
            s.pages += 1;
        }
        Action::effect(Effect::LoadOlder)
    }

    fn select(&mut self, mid: &str, ctx: &UpdateCtx<'_>) -> Action<Message> {
        let Some(tl) = ctx.workspace.timeline(ctx.rid) else {
            return Action::none();
        };
        // Rows down from the target, kept still while the user looks at it.
        if !self.follow.hold_at(tl, mid) {
            return Action::none();
        }
        // What the view ends above is not in it any more.
        let shown = self.unread_in_view.as_ref();
        if shown.is_some_and(|(m, _)| self.follow.below_frozen(tl, m)) {
            self.unread_in_view = None;
        }
        self.stamp += 1;
        let stamp = self.stamp;
        self.selected = Some((mid.to_owned(), stamp));
        let reveal = mid.to_owned();
        Action::task(Task::batch([
            // After the frame that builds the row.
            Task::perform(tokio::time::sleep(Duration::from_millis(60)), move |_| {
                Message::Reveal(reveal.clone())
            }),
            Task::perform(
                tokio::time::sleep(selected_for(ctx.prefs.indicator_scheme)),
                move |_| Message::Unselect(stamp),
            ),
        ]))
    }

    fn scrolled(&mut self, vp: Viewport, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let s = self.follow.scrolled(&vp, ctx.workspace.timeline(ctx.rid));
        let tl = ctx.workspace.timeline(ctx.rid);
        let look = self.reading.look(&self.scroll_id, &self.follow, tl);
        let mut action = Action::task(look.map(Message::Looking));
        // Back at the bottom; scrolling happens in the visible room of a
        // focused window.
        if s.back_at_bottom && Self::unread(ctx) {
            action = action.with(Effect::MarkRead);
        }
        if s.near_top {
            let more = self.reach_top(ctx);
            action.task = Task::batch([action.task, more.task]);
            action.effects.extend(more.effects);
        }
        action
    }

    /// Near the top: build more of the loaded rows, else load an older page.
    fn reach_top(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let Some(tl) = ctx.workspace.timeline(ctx.rid) else {
            return Action::none();
        };
        if !self.follow.grow(tl) {
            return Action::none();
        }
        let p = &tl.pagination;
        // The first page that waits for the room watch is not started here;
        // the sensor's key holds `loading_before`, so it fires again later.
        if p.has_more_before && !p.loading_before && p.error.is_none() && !self.first_page_waits {
            Action::effect(Effect::LoadOlder)
        } else {
            Action::none()
        }
    }

    pub fn on_changes(&mut self, changes: &Changes, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        self.items.follow_pictures(ctx);
        let a = self.on_messages(changes, ctx);
        self.after_viewer(a)
    }

    /// Whether saved rows came since the last call.
    pub(super) fn saved_rows_came(&mut self) -> bool {
        self.reading.came()
    }

    /// The built rows after the messages changed: with every event of a lot,
    /// as what was in view says nothing about the rows that came after it.
    pub(super) fn follow_rows(&mut self, ws: &rustket_core::Workspace, rid: &str) {
        let Some(tl) = ws.timeline(rid) else {
            return;
        };
        // What was in view among rows the page replaces says nothing after it.
        if tl.has_seeded() {
            self.unread_in_view = None;
        }
        self.jump |= self.follow.on_changes(tl);
    }

    fn on_messages(&mut self, changes: &Changes, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if !changes.timelines.contains(ctx.rid) {
            return Action::none();
        }
        let Some(tl) = ctx.workspace.timeline(ctx.rid) else {
            return Action::none();
        };
        // Forget state of deleted messages.
        self.items.prune(|mid| tl.contains(mid));
        if let Some(set) = &mut self.picked {
            set.retain(|mid| tl.contains(mid));
        }
        // The read receipts dialog's message turned read by everyone.
        let receipts = self.items.follow_receipts(ctx).task.map(Message::Item);
        // An own message written while scrolled up: jump down to it.
        self.follow_rows(ctx.workspace, ctx.rid);
        let jump = std::mem::take(&mut self.jump);
        let place = self.reading.follow(&self.scroll_id, &self.follow, tl);
        // The rows may have moved by it.
        let look = self.reading.look(&self.scroll_id, &self.follow, Some(tl));
        let place = Task::batch([place, look.map(Message::Looking)]);
        if jump {
            self.seek = None;
            return Action::task(Task::batch([receipts, self.snap_to_bottom()]));
        }
        let receipts = Task::batch([receipts, place]);
        if self.seek.is_some() {
            let mut a = self.continue_seek(ctx);
            a.task = Task::batch([receipts, a.task]);
            return a;
        }
        Action::task(receipts)
    }

    /// Window focus is handled by the app (`RoomView::set_visible`), which
    /// knows which server and room are visible.
    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::none()
    }

    /// The look for a closed picture's row took too long
    /// ([`list::Returning`]).
    pub fn stop_looking(&mut self) {
        if self.returning.take_if(|r| r.is_over()).is_some() {
            self.follow.looked_back();
        }
    }

    /// Whether [`Self::overlay`] shows something, or is just closed and the
    /// message seen last in it is looked for.
    pub fn has_overlay(&self) -> bool {
        self.items.has_overlay() || self.returning.is_some()
    }

    /// The open dialog or lightbox (shown over the whole room by the room
    /// view), with its key and the message that dismisses it.
    pub fn overlay<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<(u8, Element<'a, Message>, Message)> {
        self.items
            .overlay(ctx)
            .map(|(k, e, d)| (k, e.map(Message::Item), Message::Item(d)))
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Message> {
        let ws = ctx.workspace;
        let Some(tl) = ws.timeline(&self.rid) else {
            return loading_placeholder(Some(t!("room_timeline.loading").into_owned()));
        };
        if tl.is_empty() && !tl.pagination.loaded {
            if tl.pagination.error.is_some() && !tl.pagination.loading_before {
                return first_page_failed();
            }
            return loading_placeholder(Some(t!("room_timeline.loading").into_owned()));
        }
        let env = row::Env {
            server_id: ctx.server_id,
            server: ctx.server,
            ws,
            images: ctx.images,
            render: &self.items.viewer.render,
            prefs: ctx.prefs,
            rid: &self.rid,
            source: self.items.source(),
            collapse: &self.items.viewer.collapse,
        };
        let me = ws.user_id().unwrap_or_default();
        let grouping = ws.settings().grouping_period_secs();
        let over_saved = list::over_saved_rows(ws, tl);
        let mut plan = list::plan(
            tl,
            list::visible_in(ws, &self.rid),
            self.follow.frozen(),
            self.follow.window,
            me,
            grouping,
            &Local,
        );
        // Like the unread bar and the jumps, it waits for the server's page;
        // one drawn before the connection came stays.
        if tl.seeded_connected() {
            plan.hide_divider(grouping);
        }
        let shown: std::collections::HashSet<&str> = plan
            .rows
            .iter()
            .map(|r| r.item.message.id.as_str())
            .collect();
        self.items.viewer.collapse.retain(|mid| shown.contains(mid));
        if plan.rows.is_empty() && plan.new_below == 0 {
            // Saved rows that are all hidden say nothing about the room.
            if over_saved {
                return if tl.pagination.error.is_some() && !tl.pagination.loading_before {
                    first_page_failed()
                } else {
                    loading_placeholder(Some(t!("room_timeline.loading").into_owned()))
                };
            }
            return empty_state(
                Icon::MessagesSquare,
                t!("room_timeline.empty_title"),
                t!("room_timeline.empty_subtitle"),
            );
        }

        let sub = ws.subscription(&self.rid);
        let common = list::Common::new(ctx, &self.rid);
        let mut col = keyed_list::<u64, Message, _, _>()
            .width(Length::Fill)
            .padding(Padding::ZERO.top(SPACE_2));
        // Near the top (also when nothing scrolls yet): build more rows or
        // load the next page; the key re-arms it after every change.
        let top: Element<'a, Message> = if plan.more_above {
            space().height(1).into()
        } else if tl.shows_cached() {
            top_of_saved(tl, over_saved)
        } else {
            // Rows from before a reload while the server is unreachable: the
            // offline strip explains the failed first page.
            let offline = tl.has_seeded()
                && *ws.connection() != rustket_core::workspace::ConnectionState::Connected;
            top_indicator(tl, offline)
        };
        col = col.push(
            list::TOP_KEY,
            sensor(top)
                .key((tl.len(), self.follow.window, tl.pagination.loading_before))
                .anticipate(list::TOP_THRESHOLD)
                .on_show(|_| Message::ReachedTop),
        );
        let selected = self.selected();
        let first_unread = (!tl.has_seeded())
            .then(|| self.first_unread(ws))
            .flatten()
            .map(|m| m.id.as_str());
        let generation = self.follow.generation();
        let returning = self.returning.as_ref().map(|r| r.mid.as_str());
        for r in &plan.rows {
            let m = &r.item.message;
            let flags = row::RowFlags {
                sequential: r.sequential,
                menu_open: self.items.menu.as_deref() == Some(m.id.as_str()),
                thread_unread: parent_thread_unread(sub, &m.id),
                thread_kind: parent_thread_kind(sub, &m.id, ctx.prefs.indicator_scheme),
                thread_unsent: ws.thread_has_unsent(&m.id),
                selected: selected == Some(m.id.as_str()),
                picking: self.picked.is_some(),
                picked: self.picked.as_ref().is_some_and(|p| p.contains(&m.id)),
                // Set by `list::row`.
                receipt: None,
            };
            let el = list::row(env, &common, r, flags);
            let el = if flags.selected || self.reading.named() || returning == Some(m.id.as_str()) {
                list::anchored(el, &m.id)
            } else {
                el
            };
            let el = el.map(Message::Item);
            // The room's read state waits until this row was seen
            // (`RoomView::readable`).
            let el = if first_unread == Some(m.id.as_str()) {
                let mid = m.id.clone();
                sensor(el)
                    .key((mid.clone(), generation))
                    .on_show(move |_| Message::UnreadShown(mid.clone(), generation))
                    .on_hide(Message::UnreadHidden(m.id.clone(), generation))
                    .into()
            } else {
                el
            };
            col = col.push(list::id_key(&m.id), el);
        }
        let new_below = plan.new_below;
        let scrolled_up = !self.follow.at_bottom || new_below > 0;
        let sign = list::page_sign(ws, tl);
        let failed = t!("room_timeline.history_first_failed").into_owned();
        let end = list::list_end(
            self.reading.room_at_end(),
            sign.filter(|_| !scrolled_up),
            failed.clone(),
            Message::LoadOlder,
        );
        let list = scrollable(col.push(list::END_KEY, end))
            .id(self.scroll_id.clone())
            .anchor_bottom()
            .on_scroll(Message::Scrolled)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::scrollable);
        let jump = scrolled_up.then(|| {
            let label = if new_below > 0 {
                t!("room_timeline.new_messages", count = new_below).into_owned()
            } else {
                t!("room_timeline.jump_to_latest").into_owned()
            };
            (label, Message::JumpToLatest)
        });
        // The bar slot always exists, so the list keeps its tree position
        // (and scroll state) when selection mode starts or ends.
        let bar: Element<'a, Message> = match &self.picked {
            Some(set) => selection_bar(set.len()),
            None => space().height(0).into(),
        };
        let list = list::with_page_sign(
            list.into(),
            sign.filter(|_| scrolled_up),
            failed,
            Message::LoadOlder,
        );
        column![list::with_jump_button(list, jump), bar].into()
    }
}

/// "3 messages selected" with Copy links, Forward and Cancel.
fn selection_bar<'a>(count: usize) -> Element<'a, Message> {
    use rustket_ui::widget::{ButtonSize, ghost_button, primary_button, secondary_button};
    let n = count as u64;
    let some = count > 0;
    let bar = container(
        hrow![
            text(
                t!(
                    format!("room_timeline.picked_{}", super::render::plural(n)),
                    count = n
                )
                .into_owned()
            )
            .size(TEXT_SMALL)
            .width(Length::Fill),
            ghost_button(t!("app.cancel").into_owned(), Some(Message::ClearPicks))
                .size(ButtonSize::Small),
            secondary_button(
                t!("room_timeline.copy_links").into_owned(),
                some.then_some(Message::CopyPickedLinks)
            )
            .icon(Icon::Link)
            .size(ButtonSize::Small),
            primary_button(
                t!("room_timeline.act_forward").into_owned(),
                some.then_some(Message::ForwardPicked)
            )
            .icon(Icon::Forward)
            .size(ButtonSize::Small),
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center),
    )
    .padding([SPACE_2, SPACE_3])
    .width(Length::Fill)
    .style(style::container_composer(false));
    container(bar).padding([SPACE_1, SPACE_4]).into()
}

/// The first history page failed: error with a retry button.
fn first_page_failed<'a>() -> Element<'a, Message> {
    container(
        column![
            icon::sized(Icon::CircleAlert, 28.0).style(style::text_danger),
            text(t!("room_timeline.history_first_failed").into_owned())
                .size(TEXT_SMALL)
                .style(style::text_secondary),
            button(text(t!("room_timeline.retry").into_owned()).size(TEXT_SMALL))
                .padding([4, 12])
                .style(style::button_secondary)
                .on_press(Message::LoadOlder),
        ]
        .spacing(SPACE_2)
        .align_x(Alignment::Center),
    )
    .center(Length::Fill)
    .into()
}

/// Above saved rows until the first page is there: with a connection the room of
/// what will most likely stand there then, so that the rows of a short room stay
/// where they are. Only the page can say that nothing is before them.
fn top_of_saved<'a>(
    tl: &rustket_core::timeline::Timeline,
    over_saved: bool,
) -> Element<'a, Message> {
    let short = tl.len() < rustket_core::timeline::PAGE_SIZE as usize;
    let content = if short && (over_saved || tl.seeded_connected()) {
        head_of_conversation(space().height(28).into(), " ".to_owned())
    } else {
        space().height(24).into()
    };
    container(content)
        .center_x(Length::Fill)
        .padding([SPACE_4, 0.0])
        .into()
}

fn start_of_conversation<'a>() -> Element<'a, Message> {
    head_of_conversation(
        icon::sized(Icon::MessagesSquare, 28.0)
            .style(style::text_hint)
            .into(),
        t!("room_timeline.start_of_conversation").into_owned(),
    )
}

fn head_of_conversation<'a>(icon: Element<'a, Message>, words: String) -> Element<'a, Message> {
    column![
        icon,
        text(words).size(TEXT_SMALL).style(style::text_secondary),
    ]
    .spacing(SPACE_2)
    .align_x(Alignment::Center)
    .into()
}

fn top_indicator<'a>(tl: &rustket_core::timeline::Timeline, offline: bool) -> Element<'a, Message> {
    let p = &tl.pagination;
    let content: Element<'a, Message> = if p.loading_before {
        hrow![
            spinner(16.0),
            text(t!("room_timeline.loading_older").into_owned())
                .size(TEXT_CAPTION)
                .style(style::text_hint)
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center)
        .into()
    } else if p.error.is_some() && !offline {
        hrow![
            text(t!("room_timeline.history_failed").into_owned())
                .size(TEXT_CAPTION)
                .style(style::text_danger),
            button(text(t!("room_timeline.retry").into_owned()).size(TEXT_CAPTION))
                .padding([0, 4])
                .style(style::button_link)
                .on_press(Message::LoadOlder)
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center)
        .into()
    } else if !p.has_more_before && p.loaded {
        start_of_conversation()
    } else {
        space().height(24).into()
    };
    container(content)
        .center_x(Length::Fill)
        .padding([SPACE_4, 0.0])
        .into()
}

/// Whether the thread of parent message `mid` has unread replies (the dot of
/// its thread summary): `tunread` of the room's subscription lists it.
pub(crate) fn parent_thread_unread(
    sub: Option<&rocketchat::models::Subscription>,
    mid: &str,
) -> bool {
    sub.and_then(|s| s.tunread.as_ref())
        .is_some_and(|t| t.iter().any(|x| x == mid))
}

/// The colour of that dot, `Some` iff [`parent_thread_unread`]: Thread, or
/// under Rocket.Chat its thread rule (`tunreadUser` Mention, `tunreadGroup`
/// GroupMention, else Thread).
pub(crate) fn parent_thread_kind(
    sub: Option<&rocketchat::models::Subscription>,
    mid: &str,
    scheme: IndicatorScheme,
) -> Option<BadgeKind> {
    if !parent_thread_unread(sub, mid) {
        return None;
    }
    let marks = rustket_core::indicators::ThreadMarks::of(sub?);
    marks
        .dot(mid, scheme)
        .map(crate::workspace::sidebar::widget_kind)
}

/// Rocket.Chat's tooltip on an unread thread's dot ("Mentions you",
/// "mention-all", "Unread"); none under Rustket.
pub(crate) fn rc_thread_dot_tip(kind: BadgeKind, scheme: IndicatorScheme) -> Option<String> {
    if scheme != IndicatorScheme::RocketChat {
        return None;
    }
    let key = match kind {
        BadgeKind::Mention => "room_timeline.rc_thread_dot_mention",
        BadgeKind::GroupMention => "room_timeline.rc_thread_dot_all",
        _ => "room_timeline.rc_thread_dot_unread",
    };
    Some(t!(key).into_owned())
}

#[cfg(test)]
mod rc_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// H2: the unread thread dot's tooltip, Rocket.Chat only.
    #[test]
    fn thread_dot_tip_follows_the_scheme() {
        let rk = IndicatorScheme::Rustket;
        let rc = IndicatorScheme::RocketChat;
        for kind in [
            BadgeKind::Mention,
            BadgeKind::GroupMention,
            BadgeKind::Thread,
        ] {
            assert_eq!(rc_thread_dot_tip(kind, rk), None);
        }
        for (kind, key, en) in [
            (
                BadgeKind::Mention,
                "room_timeline.rc_thread_dot_mention",
                "Mentions you",
            ),
            (
                BadgeKind::GroupMention,
                "room_timeline.rc_thread_dot_all",
                "Mention All",
            ),
            (
                BadgeKind::Thread,
                "room_timeline.rc_thread_dot_unread",
                "Unread",
            ),
        ] {
            assert_eq!(rc_thread_dot_tip(kind, rc), Some(t!(key).into_owned()));
            assert_eq!(t!(key, locale = "en"), en);
        }
    }

    /// H7: the jump highlight lasts 4 s, 2 s under Rocket.Chat.
    #[test]
    fn jump_highlight_duration_follows_the_scheme() {
        assert_eq!(
            selected_for(IndicatorScheme::Rustket),
            Duration::from_secs(4)
        );
        assert_eq!(
            selected_for(IndicatorScheme::RocketChat),
            Duration::from_secs(2)
        );
    }

    /// H2/H3: the summary dot shows iff `tunread` lists the parent in both
    /// schemes; Rocket.Chat colours it by `tunreadUser` / `tunreadGroup`.
    #[test]
    fn thread_dot_kind_follows_the_scheme() {
        let sub = rocketchat::models::Subscription {
            tunread: Some(vec!["a".into(), "b".into(), "c".into()]),
            tunread_user: Some(vec!["a".into()]),
            tunread_group: Some(vec!["b".into()]),
            // R1–R3 do not matter for the dot.
            disable_notifications: Some(true),
            hide_unread_status: Some(true),
            hide_mention_status: Some(true),
            ..Default::default()
        };
        let rc = IndicatorScheme::RocketChat;
        let rk = IndicatorScheme::Rustket;
        for (mid, kind) in [
            ("a", BadgeKind::Mention),
            ("b", BadgeKind::GroupMention),
            ("c", BadgeKind::Thread),
        ] {
            assert!(parent_thread_unread(Some(&sub), mid));
            assert_eq!(parent_thread_kind(Some(&sub), mid, rc), Some(kind), "{mid}");
            assert_eq!(
                parent_thread_kind(Some(&sub), mid, rk),
                Some(BadgeKind::Thread),
                "{mid}"
            );
        }
        for scheme in [rc, rk] {
            assert_eq!(parent_thread_kind(Some(&sub), "d", scheme), None);
            assert_eq!(parent_thread_kind(None, "a", scheme), None);
        }
    }
}
