//! Building a message list (room timeline or thread): which rows to show
//! with day separators, the unread divider and grouping ([`plan`]), and the
//! `lazy` row widgets with everything they depend on in their key ([`row`]).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use crate::i18n::t;
use chrono::{DateTime, Datelike, Local, Utc};
use iced::advanced::widget::operation::{Operation, Outcome};
use iced::widget::scrollable::Viewport;
use iced::widget::{column, lazy};
use iced::{Element, Length, Rectangle, Task, Vector};
use rocketchat::models::Message as RcMessage;
use rustket_core::Workspace;
use rustket_core::moderation::AuthorMark;
use rustket_core::timeline::{
    DeliveryState, Timeline as CoreTimeline, TimelineItem, WaitFor, is_new_day, is_sequential,
};
use rustket_core::workspace::Dirty;
use rustket_ui::widget::{date_separator, off_screen, unread_separator};

use super::interact::Msg;
use super::row::{self, Env, RowFlags};
use super::system;
use crate::room::ViewCtx;
use crate::room::render;

pub(crate) fn item_key(item: &TimelineItem) -> (i64, &str) {
    let m = &item.message;
    (
        m.ts.or(m.updated_at).map_or(0, |d| d.timestamp_millis()),
        m.id.as_str(),
    )
}

/// Key of the top sensor in a keyed column (rows use [`id_key`]).
pub(crate) const TOP_KEY: u64 = 0;
/// Key of the end of the list ([`list_end`]).
pub(crate) const END_KEY: u64 = 1;

pub(crate) fn id_key(id: &str) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    id.hash(&mut h);
    h.finish().max(2)
}

/// Whether system message `m` is shown in room `rid` (hidden types).
pub(crate) fn visible_in<'a>(ws: &'a Workspace, rid: &str) -> impl Fn(&RcMessage) -> bool + 'a {
    let hidden = ws.settings().hide_system_messages();
    let room_sys = ws
        .room(rid)
        .and_then(|e| e.room.as_ref())
        .and_then(|r| r.sys_mes.as_ref());
    move |m: &RcMessage| {
        !m.t.as_deref()
            .is_some_and(|t| m.is_system() && system::is_hidden(t, &hidden, room_sys))
            && !crate::omnichannel::system::hidden(m)
    }
}

/// Room/subscription state the rows depend on (read-only, muted, room
/// roles, the `@all` highlight muted by R4 …); `Dirty::ROOMS` would change
/// with every new message.
pub(super) fn room_state_key(ws: &Workspace, rid: &str) -> u64 {
    use rustket_core::permissions as perm;
    let mut h = std::hash::DefaultHasher::new();
    (
        perm::can_post(ws, rid),
        perm::can_react(ws, rid),
        perm::can_pin(ws, rid),
        perm::can_star(ws, rid),
        perm::is_read_only(ws, rid),
        // The open lock (`crate::e2e::view::open_lock`).
        rustket_core::e2e::outgoing::room_encrypted(ws, rid),
    )
        .hash(&mut h);
    let sub = ws.subscription(rid);
    sub.is_some().hash(&mut h);
    sub.and_then(|s| s.roles.as_ref()).hash(&mut h);
    sub.and_then(|s| s.mute_group_mentions).hash(&mut h);
    h.finish()
}

fn locale_key() -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    crate::i18n::cache_tag().hash(&mut h);
    h.finish()
}

/// One row to build, with its separators and grouping.
#[derive(Debug)]
pub(crate) struct PlannedRow<'a> {
    pub item: &'a TimelineItem,
    pub new_day: bool,
    pub unread_before: bool,
    pub sequential: bool,
}

/// What a list shows.
#[derive(Debug)]
pub(crate) struct Plan<'a> {
    pub rows: Vec<PlannedRow<'a>>,
    /// Visible messages newer than the frozen view (behind "jump to latest").
    pub new_below: usize,
    /// More visible loaded messages exist above the window.
    pub more_above: bool,
}

/// Picks the newest `window` visible messages (skipping what waits below a
/// frozen view), with day separators, the unread divider (above the first
/// visible unread message) and grouping. One extra older row is used as
/// grouping context only.
pub(crate) fn plan<'a, Tz: chrono::TimeZone>(
    tl: &'a CoreTimeline,
    visible: impl Fn(&RcMessage) -> bool,
    frozen: Option<(i64, &str)>,
    window: usize,
    me: &str,
    grouping_secs: i64,
    tz: &Tz,
) -> Plan<'a> {
    let divider_key = tl
        .unread_divider(me)
        .and_then(|id| tl.get(id))
        .map(item_key);
    let mut divider: Option<&'a str> = None;
    let mut reached_divider = divider_key.is_none();
    let mut new_below = 0usize;
    let mut picked: Vec<&'a TimelineItem> = Vec::with_capacity(window.min(1024) + 1);
    let mut exhausted = true;
    for item in tl.iter().rev() {
        let key = item_key(item);
        if let Some(dk) = divider_key
            && key <= dk
        {
            reached_divider = true;
        }
        if !visible(&item.message) {
            continue;
        }
        if let Some(dk) = divider_key
            && key >= dk
            && !item.is_pending()
            && item.message.u.id != me
        {
            divider = Some(item.message.id.as_str());
        }
        if let Some(f) = frozen
            && key > f
        {
            new_below += 1;
            continue;
        }
        if picked.len() > window {
            exhausted = false;
            break;
        }
        picked.push(item);
    }
    if !(reached_divider || exhausted) {
        divider = None;
    }
    let more_above = picked.len() > window;
    picked.reverse();
    let mut rows = Vec::with_capacity(picked.len());
    for (i, item) in picked.iter().enumerate() {
        if more_above && i == 0 {
            continue;
        }
        let m = &item.message;
        let prev = i.checked_sub(1).map(|p| &picked[p].message);
        rows.push(PlannedRow {
            item,
            new_day: m.ts.is_some() && is_new_day(prev, m, tz),
            unread_before: divider == Some(m.id.as_str()),
            sequential: prev.is_some_and(|p| is_sequential(p, m, grouping_secs, tz, divider)),
        });
    }
    Plan {
        rows,
        new_below,
        more_above,
    }
}

impl Plan<'_> {
    /// The same rows without the unread divider: it waits for the server's
    /// page.
    pub fn hide_divider(&mut self, grouping_secs: i64) {
        for i in 0..self.rows.len() {
            if !std::mem::take(&mut self.rows[i].unread_before) {
                continue;
            }
            let prev = i.checked_sub(1).map(|p| &self.rows[p].item.message);
            let m = &self.rows[i].item.message;
            self.rows[i].sequential =
                prev.is_some_and(|p| is_sequential(p, m, grouping_secs, &Local, None));
        }
    }
}

/// View-wide inputs of every row key, computed once per frame.
#[derive(Clone, Copy)]
pub(crate) struct Common {
    /// Dark mode and the theme generation (colours baked into rich text).
    look: (bool, u64),
    revs: (u64, u64, u64, u64),
    prefs: (bool, bool),
    locale: u64,
    pub now: DateTime<Utc>,
    minute: i64,
    now_local: DateTime<Local>,
    today: i32,
    /// The room's rows show read marks (`receipts::room_allows`).
    pub receipts: bool,
}

impl Common {
    pub fn new(ctx: &ViewCtx<'_>, rid: &str) -> Self {
        let ws = ctx.workspace;
        let now = Utc::now();
        let now_local = Local::now();
        Self {
            look: (
                render::mode() == rustket_ui::theme::Mode::Dark,
                rustket_ui::theme::generation(),
            ),
            revs: (
                ws.revision(Dirty::SETTINGS | Dirty::PERMISSIONS | Dirty::ROLES | Dirty::ME),
                ws.revision(Dirty::EMOJI),
                room_state_key(ws, rid),
                ctx.images.generation(ctx.server_id),
            ),
            prefs: (
                ctx.prefs.clock_24h,
                ws.use_real_names(ctx.prefs.use_real_names),
            ),
            locale: locale_key(),
            now,
            // Edit/delete limits are time based: own rows rebuild every minute.
            minute: now.timestamp() / 60,
            now_local,
            today: now_local.date_naive().num_days_from_ce(),
            receipts: rustket_core::receipts::room_allows(ws, rid),
        }
    }
}

impl Common {
    /// The same for the rows of room `rid`, in a list of several rooms.
    pub fn in_room(&self, ws: &Workspace, rid: &str) -> Self {
        let mut c = *self;
        c.revs.2 = room_state_key(ws, rid);
        c.receipts = rustket_core::receipts::room_allows(ws, rid);
        c
    }

    /// `lazy` key of a message body shown outside a timeline (the panels,
    /// the omnichannel history, All unreads, Catch up, Activity and Later): the
    /// message ([`render::message_key`]), its render state `render`, its UIKit
    /// and call state, its loaded images and what every body reads of the view.
    pub fn body_key(&self, ctx: &ViewCtx<'_>, m: &RcMessage, render: u64) -> u64 {
        let ws = ctx.workspace;
        let mut h = std::hash::DefaultHasher::new();
        render::message_key(m, ws.username(), ws.user_id()).hash(&mut h);
        render.hash(&mut h);
        crate::uikit::row_key(ws, ctx.images, ctx.server, m).hash(&mut h);
        crate::videoconf::block::key(ws, ctx.images, ctx.server, m).hash(&mut h);
        row::body_images_key(ctx.images, ws, ctx.server, m).hash(&mut h);
        self.view_key().hash(&mut h);
        h.finish()
    }

    /// What every row reads of the view: the look, the language, the settings,
    /// and the minute for relative timestamps.
    pub fn view_key(&self) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        self.look.hash(&mut h);
        self.revs.hash(&mut h);
        self.prefs.hash(&mut h);
        self.locale.hash(&mut h);
        self.minute.hash(&mut h);
        h.finish()
    }
}

/// `lazy` dependency of a row.
#[derive(Clone, Copy)]
struct RowKey {
    msg: u64,
    /// Delivery state and what is shown of it ([`delivery_key`]).
    state: (u8, u64),
    render: u64,
    /// `video_conf` block state (`crate::videoconf::block::key`).
    call: u64,
    /// UIKit state of the row (`crate::uikit::row_key`).
    uikit: u64,
    flags: RowFlags,
    /// Day separator, unread divider above the row.
    separators: (bool, bool),
    /// Dark mode and the theme generation (colours baked into rich text).
    look: (bool, u64),
    prefs: (bool, bool),
    revs: (u64, u64, u64, u64),
    /// Which of the row's images are loaded.
    images: u64,
    locale: u64,
    /// Current minute for own rows (time-limited edit/delete), else 0.
    minute: i64,
    /// Current day for rows with a day separator ("Today"/"Yesterday").
    today: i32,
    /// Collapsed (and why), unless the row was revealed.
    collapse: Option<Collapse>,
    /// Thread-parent excerpt of a `tshow` reply (`row::thread_parent_excerpt`).
    thread_parent: u64,
    /// Keep-in-sidebar entry of the context menu: 0 none, 1 keep, 2 remove.
    keep: u8,
}

impl Hash for RowKey {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.msg.hash(h);
        self.state.hash(h);
        self.render.hash(h);
        self.call.hash(h);
        self.uikit.hash(h);
        self.flags.hash(h);
        self.separators.hash(h);
        self.look.hash(h);
        self.prefs.hash(h);
        self.revs.hash(h);
        self.images.hash(h);
        self.locale.hash(h);
        self.minute.hash(h);
        self.today.hash(h);
        self.collapse.hash(h);
        self.thread_parent.hash(h);
        self.keep.hash(h);
    }
}

/// `RowKey::keep` of `m`: the context menu's keep/remove and thread star
/// entries depend on the thread index, which no view-wide revision covers.
pub(super) fn keep_key(ws: &Workspace, m: &RcMessage) -> u8 {
    let state = |on: Option<bool>| on.map_or(0, |on| if on { 2 } else { 1 });
    let keep = state(
        super::actions::kept_thread_of(m)
            .and_then(|tmid| super::actions::keep_offer(ws, &m.rid, tmid)),
    );
    keep + 3 * state(super::actions::star_thread_offer(ws, m))
}

/// `RenderState` toggle index of "show the collapsed message" (the toggles
/// of attachments use small indices).
pub(crate) const IGNORED_REVEAL: usize = usize::MAX;

/// Why a message is collapsed behind a "show" line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Collapse {
    /// The author is ignored in this room.
    Ignored,
    /// The author is the DM partner the user blocked.
    Blocked,
    /// The text contains one of the user's hidden words.
    Filtered,
}

/// Whether `m` comes from a user the current user ignores in room `rid`
/// (the core's rule).
#[cfg(test)]
pub(crate) use rustket_core::moderation::is_ignored_author as is_ignored;

/// Whether the hidden words match a message, per message id with the key
/// of what the match read ([`CollapseCache::key`]): the match reads the
/// whole text and its attachments, so it runs once per message version
/// and hidden-words list, not on every view pass. The owner keeps only the
/// messages it shows ([`CollapseCache::retain`]).
#[derive(Debug, Default)]
pub(crate) struct CollapseCache {
    entries: RefCell<HashMap<String, (u64, bool)>>,
    /// Matches run so far.
    computed: Cell<u64>,
}

impl CollapseCache {
    /// What a cached match of `m` against `words` depends on: the
    /// message's version and E2E state, the sizes of what is read and the
    /// hidden words.
    fn key(m: &RcMessage, words: &rustket_core::word_filter::HiddenWords) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        m.updated_at.map(|d| d.timestamp_millis()).hash(&mut h);
        m.e2e.as_deref().map(str::len).hash(&mut h);
        m.e2e
            .as_deref()
            .map(|e| e.as_bytes().get(..64).unwrap_or(e.as_bytes()))
            .hash(&mut h);
        m.msg.len().hash(&mut h);
        m.md.as_ref().map(Vec::len).hash(&mut h);
        m.attachments.as_ref().map(Vec::len).hash(&mut h);
        words.phrases.hash(&mut h);
        words.whole_word.hash(&mut h);
        h.finish()
    }

    /// Whether `words` match `m`, computed by `matches` when not cached.
    fn get(
        &self,
        m: &RcMessage,
        words: &rustket_core::word_filter::HiddenWords,
        matches: impl FnOnce() -> bool,
    ) -> bool {
        let key = Self::key(m, words);
        if let Some((k, hit)) = self.entries.borrow().get(&m.id)
            && *k == key
        {
            return *hit;
        }
        let hit = matches();
        self.computed.set(self.computed.get() + 1);
        self.entries.borrow_mut().insert(m.id.clone(), (key, hit));
        hit
    }

    /// Keeps the entries of the messages `keep` names.
    pub fn retain(&self, keep: impl Fn(&str) -> bool) {
        self.entries.borrow_mut().retain(|mid, _| keep(mid));
    }
}

/// Why `m` is collapsed, if it is: an ignored or blocked author, or one of
/// the hidden `words` in someone else's message. System messages never are.
/// The word match is kept in `cache`.
pub(crate) fn collapse_reason(
    ws: &Workspace,
    rid: &str,
    m: &RcMessage,
    words: &rustket_core::word_filter::HiddenWords,
    cache: &CollapseCache,
) -> Option<Collapse> {
    if m.is_system() {
        return None;
    }
    match rustket_core::moderation::author_mark(ws, rid, m) {
        Some(AuthorMark::Ignored) => return Some(Collapse::Ignored),
        Some(AuthorMark::Blocked) => return Some(Collapse::Blocked),
        None => {}
    }
    if words.is_empty() || ws.user_id() == Some(m.u.id.as_str()) {
        return None;
    }
    cache
        .get(m, words, || {
            let mut attachments = m.attachments.iter().flatten().flat_map(|a| {
                [
                    a.description.as_deref(),
                    a.text.as_deref(),
                    a.title.as_deref(),
                ]
                .into_iter()
                .flatten()
            });
            words.matches(&m.plain_text()) || attachments.any(|t| words.matches(t))
        })
        .then_some(Collapse::Filtered)
}

/// The `lazy` widget of planned row `r` (with its day separator and the
/// unread divider above it).
pub(crate) fn row<'a>(
    env: Env<'a>,
    common: &Common,
    r: &PlannedRow<'a>,
    mut flags: RowFlags,
) -> Element<'a, Msg> {
    let item: &'a TimelineItem = r.item;
    let m = &item.message;
    let collapse = collapse_reason(env.ws, env.rid, m, &env.prefs.hidden_words, env.collapse)
        .filter(|_| !env.render.is_toggled(&m.id, IGNORED_REVEAL));
    flags.receipt = receipt(env.ws, common.receipts, item, collapse);
    let state = delivery_key(&item.state);
    let own = env.ws.user_id().is_some_and(|me| m.u.id == me);
    let day = r
        .new_day
        .then(|| m.ts.map(|ts| row::day_label(ts, common.now_local)));
    let dep = RowKey {
        msg: render::message_key(m, env.ws.username(), env.ws.user_id()),
        state,
        render: env.render.key(&m.id),
        call: crate::videoconf::block::key(env.ws, env.images, env.server, m),
        uikit: crate::uikit::row_key(env.ws, env.images, env.server, m),
        flags,
        separators: (r.new_day, r.unread_before),
        look: common.look,
        prefs: common.prefs,
        revs: common.revs,
        images: row::images_key(&env, m),
        locale: common.locale,
        minute: if own { common.minute } else { 0 },
        today: if r.new_day { common.today } else { 0 },
        collapse,
        thread_parent: row::thread_parent_excerpt(&env, m).map_or(0, |s| {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            s.hash(&mut h);
            h.finish() | 1
        }),
        keep: keep_key(env.ws, m),
    };
    let unread_before = r.unread_before;
    let now = common.now;
    kept_row(dep, env.prefs.zoom, move |_| {
        let row = row::build(&env, item, flags, collapse, now);
        if day.is_none() && !unread_before {
            return row;
        }
        let mut c = column![].width(Length::Fill);
        if let Some(Some(label)) = &day {
            c = c.push(date_separator(label.clone()));
        }
        if unread_before {
            c = c.push(unread_separator(t!("room_timeline.unread").into_owned()));
        }
        c.push(row).into()
    })
}

#[cfg(debug_assertions)]
thread_local! {
    static ROWS: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

/// How many rows were asked of [`kept_row`] on this thread, and how many of
/// them were built (for tests). Only a build with `debug_assertions` counts.
#[doc(hidden)]
pub fn rows_counted() -> Option<(u64, u64)> {
    #[cfg(debug_assertions)]
    return Some(ROWS.get());
    #[cfg(not(debug_assertions))]
    None
}

#[cfg(debug_assertions)]
fn count_rows(asked: u64, built: u64) {
    let (a, b) = ROWS.get();
    ROWS.set((a + asked, b + built));
}

/// A row of a list of messages in a window zoomed by `zoom`. It is built again
/// only when `dep` changes, which therefore holds whatever `build` reads, and
/// rests out of sight ([`off_screen`]).
pub(crate) fn kept_row<'a, D: Hash + 'a, M: 'static>(
    dep: D,
    zoom: f32,
    build: impl Fn(&D) -> Element<'static, M> + 'a,
) -> Element<'a, M> {
    #[cfg(debug_assertions)]
    count_rows(1, 0);
    let key = off_screen_key(&dep, zoom);
    let row = lazy(dep, move |dep: &D| {
        #[cfg(debug_assertions)]
        count_rows(0, 1);
        build(dep)
    });
    off_screen(row, key)
}

/// The key of a row that rests out of sight: that of its content (`dep`) and
/// the window's zoom.
fn off_screen_key(dep: &impl Hash, zoom: f32) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    dep.hash(&mut h);
    zoom.to_bits().hash(&mut h);
    h.finish()
}

/// The part of a row's key for its delivery state: a failed row draws the
/// reason, and a waiting one looks different.
fn delivery_key(state: &DeliveryState) -> (u8, u64) {
    match state {
        DeliveryState::Sent => (0, 0),
        DeliveryState::Sending
        | DeliveryState::Failed {
            waiting: Some(WaitFor::InFlight),
            ..
        } => (1, 0),
        DeliveryState::Failed { error, waiting } => {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (error, waiting).hash(&mut h);
            (2, h.finish())
        }
    }
}

/// The read mark of `item` in a list whose room shows marks (`receipts`):
/// none on a collapsed row.
fn receipt(
    ws: &Workspace,
    receipts: bool,
    item: &TimelineItem,
    collapse: Option<Collapse>,
) -> Option<rustket_ui::widget::ReadMark> {
    if !receipts || collapse.is_some() {
        return None;
    }
    rustket_core::receipts::mark(ws, item).map(|m| match m {
        rustket_core::receipts::ReadMark::NotEveryone => rustket_ui::widget::ReadMark::NotEveryone,
        rustket_core::receipts::ReadMark::Everyone => rustket_ui::widget::ReadMark::Everyone,
    })
}

/// Row `el` of message `mid` as a jump target: in a container with
/// [`super::row_id`] so [`reveal`] finds it. Full width on purpose: a `lazy`
/// row hints `Shrink`, and a `Shrink` container compresses its child, which
/// then collapses to its side padding.
pub(crate) fn anchored<'a, M: 'a>(el: Element<'a, M>, mid: &str) -> Element<'a, M> {
    iced::widget::container(el)
        .id(super::row_id(mid))
        .width(Length::Fill)
        .into()
}

/// Finds the bounds of a scrollable's viewport and content and of a row in it.
struct Locate {
    scroll: iced::widget::Id,
    row: iced::widget::Id,
    viewport: Option<(Rectangle, Rectangle)>,
    found: Option<Rectangle>,
}

impl Operation<(Rectangle, Rectangle, Rectangle)> for Locate {
    fn traverse(
        &mut self,
        operate: &mut dyn FnMut(&mut dyn Operation<(Rectangle, Rectangle, Rectangle)>),
    ) {
        operate(self);
    }

    fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
        if id == Some(&self.row) {
            self.found = Some(bounds);
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&iced::widget::Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        _translation: Vector,
        _state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&self.scroll) {
            self.viewport = Some((bounds, content_bounds));
        }
    }

    fn finish(&self) -> Outcome<(Rectangle, Rectangle, Rectangle)> {
        match (self.viewport, self.found) {
            (Some((v, c)), Some(r)) => Outcome::Some((v, c, r)),
            _ => Outcome::None,
        }
    }
}

/// Offset (from the start, or from the end when `anchor_bottom`) that
/// centres `row` in the viewport of a scrollable.
pub(crate) fn centre_offset(
    viewport: Rectangle,
    content: Rectangle,
    row: Rectangle,
    anchor_bottom: bool,
) -> f32 {
    let max = (content.height - viewport.height).max(0.0);
    let from_top =
        (row.y - content.y - (viewport.height - row.height).max(0.0) / 2.0).clamp(0.0, max);
    if anchor_bottom {
        max - from_top
    } else {
        from_top
    }
}

/// Scrolls row `row` (a container with that id) of scrollable `scroll`
/// into the middle of the view.
pub(crate) fn reveal<M: Send + 'static>(
    scroll: iced::widget::Id,
    row: iced::widget::Id,
    anchor_bottom: bool,
) -> Task<M> {
    reveal_at(scroll, row, anchor_bottom).discard()
}

/// [`reveal`], then the offset it scrolled to (nothing when the row or the
/// scrollable is not there).
pub(crate) fn reveal_at(
    scroll: iced::widget::Id,
    row: iced::widget::Id,
    anchor_bottom: bool,
) -> Task<f32> {
    let target = scroll.clone();
    iced::advanced::widget::operate(Locate {
        scroll,
        row,
        viewport: None,
        found: None,
    })
    .then(move |(viewport, content, row)| {
        let y = centre_offset(viewport, content, row, anchor_bottom);
        iced::widget::operation::scroll_to(
            target.clone(),
            iced::widget::operation::AbsoluteOffset {
                x: None,
                y: Some(y),
            },
        )
        .chain(Task::done(y))
    })
}

/// Whether at least half of row `row` (or of the view, for a taller one) is to
/// be seen in scrollable `scroll`; `false` also for a row that is not built.
pub(crate) fn is_on_screen(scroll: iced::widget::Id, row: iced::widget::Id) -> Task<bool> {
    iced::advanced::widget::operate(look_for(scroll, row))
}

/// The row that a closed viewer goes back to is looked for ([`is_on_screen`]).
#[derive(Debug)]
pub(crate) struct Returning {
    pub mid: String,
    /// The answer may be lost: then the view stands as it is.
    pub until: Instant,
}

impl Returning {
    pub fn new(mid: String) -> Self {
        let until = Instant::now() + Duration::from_secs(2);
        Self { mid, until }
    }

    pub fn is_over(&self) -> bool {
        Instant::now() >= self.until
    }
}

/// The operation of [`is_on_screen`].
pub(crate) fn look_for(scroll: iced::widget::Id, row: iced::widget::Id) -> OnScreen {
    let locate = Locate {
        scroll,
        row,
        viewport: None,
        found: None,
    };
    OnScreen(locate, 0.0)
}

/// Looks with [`Locate`] and at the offset from the top.
pub(crate) struct OnScreen(Locate, f32);

impl Operation<bool> for OnScreen {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<bool>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
        self.0.container(id, bounds);
    }

    fn scrollable(
        &mut self,
        id: Option<&iced::widget::Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&self.0.scroll) {
            self.1 = translation.y;
        }
        self.0
            .scrollable(id, bounds, content_bounds, translation, state);
    }

    fn finish(&self) -> Outcome<bool> {
        let (Some((view, content)), Some(row)) = (self.0.viewport, self.0.found) else {
            return Outcome::Some(false);
        };
        let top = row.y - content.y - self.1;
        let seen = (top + row.height).min(view.height) - top.max(0.0);
        Outcome::Some(seen >= row.height.min(view.height) / 2.0)
    }
}

/// A row and its place (px) below the top of the view.
pub(crate) type Place = (String, f32);

/// The place of what is read while a list scrolled up shows saved rows: the
/// first page may take rows away, change them or put the unread divider
/// between them, and the view is put back to it.
#[derive(Debug, Default)]
pub(crate) struct Reading {
    /// Saved rows were shown: every row has its id, for good, so that no row
    /// is built anew when the page is there.
    named: bool,
    /// The first page has not replaced them yet.
    waits: bool,
    came: bool,
    places: Vec<Place>,
}

impl Reading {
    pub fn named(&self) -> bool {
        self.named
    }

    /// The height under the last row: once saved rows were shown, for good, room
    /// for the sign ([`list_end`]), so that no row moves when it comes or goes.
    pub fn room_at_end(&self) -> f32 {
        if self.named {
            SIGN_ROOM
        } else {
            rustket_ui::theme::SPACE_2
        }
    }

    /// Whether saved rows came since the last call.
    pub fn came(&mut self) -> bool {
        std::mem::take(&mut self.came)
    }

    /// After a scroll: where the rows on the screen are, unless nothing will
    /// move them.
    pub fn look(
        &mut self,
        scroll: &iced::widget::Id,
        follow: &Follow,
        tl: Option<&CoreTimeline>,
    ) -> Task<Vec<Place>> {
        let Some(tl) = tl.filter(|_| self.waits && !follow.at_bottom) else {
            self.places.clear();
            return Task::none();
        };
        iced::advanced::widget::operate(on_screen(scroll.clone(), rows_of(tl)))
    }

    pub fn looked(&mut self, places: Vec<Place>) {
        if self.waits {
            self.places = places;
        }
    }

    /// After the list changed: puts the view back once the page is there.
    pub fn follow<M: Send + 'static>(
        &mut self,
        scroll: &iced::widget::Id,
        follow: &Follow,
        tl: &CoreTimeline,
    ) -> Task<M> {
        let waited = std::mem::replace(&mut self.waits, tl.shows_cached());
        self.named |= self.waits;
        self.came |= self.waits && !waited;
        if self.waits || !waited {
            return Task::none();
        }
        let places = std::mem::take(&mut self.places);
        if follow.at_bottom || places.is_empty() {
            return Task::none();
        }
        put_back(scroll.clone(), places)
    }
}

fn rows_of(tl: &CoreTimeline) -> Vec<String> {
    let parent = tl.tmid().map(str::to_owned);
    let rows = tl.iter().map(|i| i.message.id.clone());
    parent.into_iter().chain(rows).collect()
}

/// Finds the rows `ids` (containers with their [`super::row_id`]) that are on
/// the screen of a scrollable, top first.
pub(crate) fn on_screen(scroll: iced::widget::Id, ids: Vec<String>) -> Places {
    let ids = ids.into_iter().map(|m| (super::row_id(&m), m)).collect();
    Places {
        scroll,
        ids,
        view: None,
        rows: Vec::new(),
    }
}

pub(crate) struct Places {
    scroll: iced::widget::Id,
    ids: HashMap<iced::widget::Id, String>,
    /// The height of the view and the top of its content, scrolled.
    view: Option<(f32, f32)>,
    rows: Vec<(String, Rectangle)>,
}

impl Operation<Vec<Place>> for Places {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<Vec<Place>>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
        if let Some(mid) = id.and_then(|id| self.ids.get(id)) {
            self.rows.push((mid.clone(), bounds));
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&iced::widget::Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&self.scroll) {
            self.view = Some((bounds.height, content_bounds.y + translation.y));
        }
    }

    fn finish(&self) -> Outcome<Vec<Place>> {
        let Some((height, top)) = self.view else {
            return Outcome::None;
        };
        let place = |(mid, r): &(String, Rectangle)| {
            let y = r.y - top;
            (y + r.height > 0.0 && y < height).then(|| (mid.clone(), y))
        };
        Outcome::Some(self.rows.iter().filter_map(place).collect())
    }
}

/// Scrolls the bottom-anchored `scroll` so that the first row of `places` that
/// is still there is where it was; nothing when none is.
pub(crate) fn put_back<M: Send + 'static>(scroll: iced::widget::Id, places: Vec<Place>) -> Task<M> {
    iced::advanced::widget::operate::<()>(PutBack {
        ids: places.iter().map(|(m, _)| super::row_id(m)).collect(),
        scroll,
        places,
        view: None,
        rows: Vec::new(),
    })
    .discard()
}

pub(crate) struct PutBack {
    scroll: iced::widget::Id,
    ids: Vec<iced::widget::Id>,
    places: Vec<Place>,
    /// The view, its content and the offset from the top.
    view: Option<(Rectangle, Rectangle, f32)>,
    /// The rows found: which of `places`, and where they are.
    rows: Vec<(usize, Rectangle)>,
}

impl PutBack {
    /// The offset from the bottom that puts the row back, if it is off.
    fn offset(&self) -> Option<f32> {
        let (view, content, from_top) = self.view?;
        let (i, row) = self.rows.iter().min_by_key(|(i, _)| *i)?;
        let (_, was) = self.places.get(*i)?;
        let max = (content.height - view.height).max(0.0);
        let to = (row.y - content.y - was).clamp(0.0, max);
        ((to - from_top).abs() > 0.1).then_some(max - to)
    }
}

impl<T: 'static> Operation<T> for PutBack {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
        if let Some(i) = id.and_then(|id| self.ids.iter().position(|r| r == id)) {
            self.rows.push((i, bounds));
        }
    }

    fn scrollable(
        &mut self,
        id: Option<&iced::widget::Id>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        _state: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        if id == Some(&self.scroll) {
            self.view = Some((bounds, content_bounds, translation.y));
        }
    }

    fn finish(&self) -> Outcome<T> {
        let Some(y) = self.offset() else {
            return Outcome::None;
        };
        let to = iced::widget::operation::AbsoluteOffset {
            x: None,
            y: Some(y),
        };
        Outcome::Chain(Box::new(
            iced::advanced::widget::operation::scrollable::scroll_to(self.scroll.clone(), to),
        ))
    }
}

/// What the list says of the first page under rows that are saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PageSign {
    /// Newer messages are on their way.
    Loading,
    Failed,
}

/// The sign under saved rows while the server is connected: none when they are
/// as new as the room or the thread is known to be
/// ([`CoreTimeline::saved_rows_behind`]), and none without a connection (the strip says
/// so).
pub(crate) fn page_sign(ws: &Workspace, tl: &CoreTimeline) -> Option<PageSign> {
    if !over_saved_rows(ws, tl) {
        return None;
    }
    let p = &tl.pagination;
    if p.error.is_some() && !p.loading_before {
        return Some(PageSign::Failed);
    }
    tl.saved_rows_behind().then_some(PageSign::Loading)
}

/// Saved rows stand in place of the first page, and the server is connected.
pub(crate) fn over_saved_rows(ws: &Workspace, tl: &CoreTimeline) -> bool {
    tl.shows_cached()
        && !tl.pagination.loaded
        && !ws.from_cache()
        && *ws.connection() == rustket_core::workspace::ConnectionState::Connected
}

/// What the sign takes at the end of a list ([`list_end`]).
const SIGN_ROOM: f32 = 24.0;

/// The end of a list, `height` high ([`Reading::room_at_end`]), with `sign` at
/// the left under the last row: it scrolls along with the rows.
pub(crate) fn list_end<'a, M: Clone + 'a>(
    height: f32,
    sign: Option<PageSign>,
    failed: String,
    retry: M,
) -> Element<'a, M> {
    use iced::widget::{container, space};
    use rustket_ui::theme::{SPACE_1, SPACE_4};
    let Some(sign) = sign else {
        return space().height(height).into();
    };
    container(sign_body(sign, failed, retry))
        .width(Length::Fill)
        .height(SIGN_ROOM)
        .align_y(iced::Alignment::End)
        .padding(iced::Padding::from([0.0, SPACE_4]).bottom(SPACE_1))
        .into()
}

/// `list`, scrolled up, with `sign` at the left above the "Jump to latest"
/// button. Always a stack, so the list keeps its place in the tree.
pub(crate) fn with_page_sign<'a, M: Clone + 'a>(
    list: Element<'a, M>,
    sign: Option<PageSign>,
    failed: String,
    retry: M,
) -> Element<'a, M> {
    use iced::widget::{container, space, stack};
    use rustket_ui::theme::{SPACE_1, SPACE_4};
    let Some(sign) = sign else {
        return stack![list, space()].into();
    };
    /// The button and the space under it.
    const JUMP: f32 = 48.0;
    let over_rows = container(sign_body(sign, failed, retry))
        .padding([4, 12])
        .style(rustket_ui::style::container_popover);
    let layer = container(over_rows)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::Alignment::Start)
        .align_y(iced::Alignment::End)
        .padding(iced::Padding::from([0.0, SPACE_4]).bottom(JUMP + SPACE_1));
    stack![list, layer].into()
}

fn sign_body<'a, M: Clone + 'a>(sign: PageSign, failed: String, retry: M) -> Element<'a, M> {
    use iced::widget::{button, row as hrow};
    use rustket_ui::style;
    use rustket_ui::theme::{SPACE_1, TEXT_CAPTION};
    use rustket_ui::widget::{spinner, text};
    let body = match sign {
        PageSign::Loading => hrow![
            spinner(12.0),
            text(t!("room_timeline.loading_newer").into_owned())
                .size(TEXT_CAPTION)
                .style(style::text_secondary)
        ],
        PageSign::Failed => hrow![
            text(failed).size(TEXT_CAPTION).style(style::text_danger),
            button(text(t!("room_timeline.retry").into_owned()).size(TEXT_CAPTION))
                .padding([0, 4])
                .style(style::button_link)
                .on_press(retry)
        ],
    };
    body.spacing(SPACE_1)
        .align_y(iced::Alignment::Center)
        .into()
}

/// Rows built initially and added per step when scrolling up.
pub(crate) const WINDOW: usize = 60;
pub(crate) const WINDOW_STEP: usize = 40;
/// Distance from the top (px) that builds more rows or loads a page.
pub(crate) const TOP_THRESHOLD: f32 = 400.0;
/// Distance from the bottom (px) that still counts as "at the bottom".
pub(crate) const BOTTOM_THRESHOLD: f32 = 24.0;

fn newest_key(tl: &CoreTimeline) -> Option<(i64, String)> {
    tl.iter().next_back().map(|i| {
        let (ts, id) = item_key(i);
        (ts, id.to_owned())
    })
}

/// Scroll state of a bottom-anchored message list (room timeline, thread):
/// how many of the newest rows are built, whether the view follows the
/// bottom, and while scrolled up the newest row shown, so arriving messages
/// wait below a "jump to latest" button instead of moving what is read.
#[derive(Debug)]
pub(crate) struct Follow {
    pub window: usize,
    pub at_bottom: bool,
    frozen: Option<(i64, String)>,
    /// The end of the view at the bottom when the viewer was opened over it
    /// ([`Follow::look_away`]): a view held after it ends there, and what came
    /// meanwhile waits below.
    left: Option<(i64, String)>,
    /// Held at a jumped-to row ([`Follow::hold_at`]): not scrolled away
    /// from the bottom since, and not revealed at the bottom
    /// ([`Follow::revealed`]).
    held: bool,
    /// Newest item seen by [`Follow::on_changes`] (grows the window instead
    /// of shifting it when messages arrive at the bottom).
    newest: Option<(i64, String)>,
    /// Own messages not sent yet in the frozen view, by id. The server stamps
    /// one it stored with a later time: the frozen view follows it.
    pending: HashSet<String>,
    /// Bumped whenever `window` changes; never repeats (unlike `window`,
    /// which cycles), so a sensor keyed on it re-arms on every rebuild.
    generation: u64,
}

/// What a scroll event means for the list owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scrolled {
    /// The view just came back to the bottom.
    pub back_at_bottom: bool,
    /// Near the top, or nothing scrolls yet: build or load more.
    pub near_top: bool,
}

impl Default for Follow {
    fn default() -> Self {
        Self {
            window: WINDOW,
            at_bottom: true,
            frozen: None,
            left: None,
            held: false,
            newest: None,
            pending: HashSet::new(),
            generation: 0,
        }
    }
}

impl Follow {
    /// Changes of the built window so far (see the field).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn set_window(&mut self, window: usize) {
        if window != self.window {
            self.window = window;
            self.generation += 1;
        }
    }

    /// The frozen newest row, for [`plan`].
    pub fn frozen(&self) -> Option<(i64, &str)> {
        self.frozen.as_ref().map(|(ts, id)| (*ts, id.as_str()))
    }

    /// Follow the bottom again (jump to latest, own message sent, reload).
    pub fn follow_bottom(&mut self) {
        self.frozen = None;
        self.left = None;
        self.held = false;
        self.at_bottom = true;
        self.set_window(WINDOW);
    }

    /// The viewer covers the view (`covered`; `was` before) or no longer does.
    pub fn look_away(&mut self, was: bool, covered: bool, tl: Option<&CoreTimeline>) {
        if !covered {
            self.left = None;
        } else if !was && self.frozen.is_none() {
            self.left = tl.and_then(newest_key);
            if let Some(tl) = tl {
                self.note_pending(tl);
            }
        }
    }

    /// The view is as the person left it for the viewer, or held elsewhere.
    pub fn looked_back(&mut self) {
        self.left = None;
    }

    /// The end of the view that stands still or is covered.
    fn end(&self) -> Option<(i64, &str)> {
        let end = self.frozen.as_ref().or(self.left.as_ref());
        end.map(|(ts, id)| (*ts, id.as_str()))
    }

    pub fn scrolled(&mut self, vp: &Viewport, tl: Option<&CoreTimeline>) -> Scrolled {
        let short = vp.content_bounds().height <= vp.bounds().height + 1.0;
        self.scrolled_at(
            vp.absolute_offset().y,
            vp.absolute_offset_reversed().y,
            short,
            tl,
        )
    }

    /// [`Follow::scrolled`] at `from_bottom`/`from_top` px; `short`: the
    /// content fits the viewport.
    fn scrolled_at(
        &mut self,
        from_bottom: f32,
        from_top: f32,
        short: bool,
        tl: Option<&CoreTimeline>,
    ) -> Scrolled {
        let near_top = from_top < TOP_THRESHOLD || short;
        // The scrollable reports every change of its size at the offset it
        // keeps (0 from the bottom): after a jump that is the grown list or
        // a panel opening beside it, not the user coming back. The hold
        // lasts until the view has left the bottom (the reveal scrolled) or
        // the reveal found the row at the bottom ([`Follow::revealed`]).
        if self.held {
            if from_bottom <= BOTTOM_THRESHOLD {
                return Scrolled {
                    back_at_bottom: false,
                    near_top,
                };
            }
            self.held = false;
        }
        let was = self.at_bottom;
        self.at_bottom = from_bottom <= BOTTOM_THRESHOLD;
        let back_at_bottom = self.at_bottom && !was;
        if back_at_bottom {
            // Show what arrived meanwhile.
            self.frozen = None;
            self.set_window(WINDOW);
        } else if !self.at_bottom && self.frozen.is_none() {
            self.frozen = tl.and_then(newest_key);
            if let Some(tl) = tl {
                self.note_pending(tl);
            }
        }
        Scrolled {
            back_at_bottom,
            near_top,
        }
    }

    /// Near the top: builds more of the loaded rows when there are some;
    /// `true` when an older page is due instead.
    pub fn grow(&mut self, tl: &CoreTimeline) -> bool {
        if tl.len() > self.window {
            self.set_window(self.window + WINDOW_STEP);
            false
        } else {
            true
        }
    }

    /// Builds rows down from `mid` (with context above it) and holds the
    /// view still while the user looks at it; `false` when not loaded.
    pub fn hold_at(&mut self, tl: &CoreTimeline, mid: &str) -> bool {
        let Some(target) = tl.get(mid).map(item_key) else {
            return false;
        };
        let newer = tl.iter().rev().take_while(|i| item_key(i) > target).count();
        self.set_window(self.window.max(newer + WINDOW_STEP));
        // A target newer than the frozen view (it arrived while scrolled
        // up) would never be built: freeze at the newest row instead.
        if self.frozen.is_none() {
            self.frozen = self.left.take();
        }
        if self.frozen.is_none() || self.below_frozen(tl, mid) {
            self.frozen = newest_key(tl);
            self.note_pending(tl);
        }
        self.at_bottom = false;
        self.held = true;
        true
    }

    /// Holds the view, scrolled to its top, at the end it has or had when the
    /// viewer was opened.
    pub fn hold_end(&mut self, tl: &CoreTimeline) {
        if self.frozen.is_none() {
            self.frozen = self.left.take().or_else(|| newest_key(tl));
            self.note_pending(tl);
        }
        self.at_bottom = false;
        self.held = true;
    }

    /// The reveal of the held row ended `from_bottom` px from the bottom.
    /// At the bottom (the row is in the last screen) nothing will move the
    /// view: the hold ends as a report at the bottom ended it before
    /// [`Follow::held`] existed, the built rows stay. `true`: back at the
    /// bottom.
    pub fn revealed(&mut self, from_bottom: f32, tl: Option<&CoreTimeline>) -> bool {
        if !self.held || from_bottom > BOTTOM_THRESHOLD {
            return false;
        }
        // Newer rows wait below the frozen view: its end is not the bottom.
        if let Some(f) = &self.frozen
            && tl.and_then(newest_key).is_some_and(|n| n > *f)
        {
            return false;
        }
        self.held = false;
        self.at_bottom = true;
        self.frozen = None;
        true
    }

    /// Whether message `mid` is newer than the frozen view (not built: it
    /// waits behind "jump to latest").
    pub fn below_frozen(&self, tl: &CoreTimeline, mid: &str) -> bool {
        match (tl.get(mid), self.frozen()) {
            (Some(item), Some(f)) => item_key(item) > f,
            _ => false,
        }
    }

    fn note_pending(&mut self, tl: &CoreTimeline) {
        let shown = |i: &TimelineItem| self.end().is_none_or(|f| item_key(i) <= f);
        self.pending = tl
            .iter()
            .filter(|i| i.is_pending() && shown(i))
            .map(|i| i.message.id.clone())
            .collect();
    }

    /// Keeps a message of the frozen view in it that was stored with a later
    /// time than the view's end; one behind a newer message waits below.
    fn follow_stored(&mut self, tl: &CoreTimeline) {
        let Some(frozen) = self.end() else {
            return;
        };
        let below: Vec<_> = tl
            .iter()
            .rev()
            .map(item_key)
            .take_while(|k| *k > frozen)
            .collect();
        let end = below
            .into_iter()
            .rev()
            .take_while(|(_, id)| self.pending.contains(*id))
            .last();
        if let Some((ts, id)) = end {
            let end = Some((ts, id.to_owned()));
            if self.frozen.is_some() {
                self.frozen = end;
            } else {
                self.left = end;
            }
        }
    }

    /// After the timeline changed. `true` when an own message was written
    /// while the view was frozen, being sent or waiting: it follows the
    /// bottom again and the owner snaps down. One that is only sent again
    /// moves nothing.
    pub fn on_changes(&mut self, tl: &CoreTimeline) -> bool {
        self.follow_stored(tl);
        self.note_pending(tl);
        let newest = newest_key(tl);
        if let (Some(prev), Some(_)) = (&self.newest, &newest)
            && self.at_bottom
            && self.frozen.is_none()
        {
            let added = tl
                .iter()
                .rev()
                .take_while(|i| item_key(i) > (prev.0, prev.1.as_str()))
                .count();
            // Trimmed back once in a while.
            let window = self.window + added;
            self.set_window(if window > WINDOW + WINDOW_STEP {
                WINDOW
            } else {
                window
            });
        }
        let new = newest > self.newest;
        self.newest = newest;
        let own_pending = new && tl.iter().next_back().is_some_and(TimelineItem::is_pending);
        if self.frozen.is_some() && own_pending {
            self.follow_bottom();
            return true;
        }
        false
    }
}

/// `list` with the "jump to latest" button (`jump`: its label, with the
/// count of what waits below, and message) over its bottom right corner.
/// Always a stack, with an empty layer while there is no button: the list's
/// tree keeps its place, so its scroll offset and rows survive the button
/// appearing (scrolling up, a message arriving below) and disappearing.
pub(crate) fn with_jump_button<'a, M: Clone + 'a>(
    list: Element<'a, M>,
    jump: Option<(String, M)>,
) -> Element<'a, M> {
    use iced::widget::{button, container, row as hrow, space, stack};
    use rustket_ui::icon::{self, Icon};
    use rustket_ui::style;
    use rustket_ui::theme::{SPACE_2, SPACE_4, TEXT_SMALL};
    use rustket_ui::widget::text;
    let layer: Element<'a, M> = match jump {
        Some((label, on_press)) => {
            let jump = button(
                hrow![
                    icon::sized(Icon::ArrowDown, 14.0),
                    text(label).size(TEXT_SMALL)
                ]
                .spacing(SPACE_2)
                .align_y(iced::Alignment::Center),
            )
            .padding([6, 12])
            .style(style::button_primary)
            .on_press(on_press);
            container(jump)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(iced::Alignment::End)
                .align_y(iced::Alignment::End)
                .padding(SPACE_4)
                .into()
        }
        None => space().into(),
    };
    stack![list, layer].into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Another content and another zoom end a kept layout.
    #[test]
    fn the_key_of_a_resting_row() {
        let key = off_screen_key(&1, 1.0);
        assert_eq!(key, off_screen_key(&1, 1.0));
        assert_ne!(key, off_screen_key(&2, 1.0));
        assert_ne!(key, off_screen_key(&1, 1.25));
    }

    /// The highlighted (jumped-to) row keeps the list width: wrapped in a
    /// plain `container` it collapsed to its side padding and grew very
    /// tall, so the timeline showed only a tinted strip until the highlight
    /// ended.
    #[test]
    fn anchored_row_keeps_the_list_width() {
        use iced::widget::{container, scrollable, space};
        use iced_runtime::user_interface::{Cache, UserInterface};
        use rustket_ui::widget::{MessageRowProps, keyed_list, message_row, text};

        struct Find(iced::widget::Id, Option<Rectangle>);
        impl Operation for Find {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn container(&mut self, id: Option<&iced::widget::Id>, bounds: Rectangle) {
                if id == Some(&self.0) {
                    self.1 = Some(bounds);
                }
            }
        }
        fn body() -> Element<'static, ()> {
            message_row(MessageRowProps::new(
                space().width(36).height(36),
                "alice",
                "12:00",
                text("a message body of a few words"),
            ))
        }
        // Like `row`: a lazy message row, with or without a separator.
        fn lazy_row(n: u8, separator: bool) -> Element<'static, ()> {
            lazy((n, separator), move |_| -> Element<'static, ()> {
                if separator {
                    iced::widget::column![unread_separator("unread"), body()]
                        .width(Length::Fill)
                        .into()
                } else {
                    body()
                }
            })
            .into()
        }
        let bounds = |separator: bool, wrap: fn(Element<'static, ()>) -> Element<'static, ()>| {
            let list = keyed_list::<u64, (), _, _>()
                .width(Length::Fill)
                .push(1, lazy_row(1, false))
                .push(2, wrap(lazy_row(2, separator)))
                .push(3, lazy_row(3, false));
            let view: Element<'_, ()> = scrollable(list)
                .anchor_bottom()
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
            let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                iced::Pixels(rustket_ui::theme::TEXT_BODY),
            ));
            let mut ui = UserInterface::build(
                view,
                iced::Size::new(600.0, 400.0),
                Cache::default(),
                &mut renderer,
            );
            let mut find = Find(super::super::row_id("m2"), None);
            ui.operate(&renderer, &mut find);
            find.1.expect("row found")
        };
        let plain = |el| container(el).id(super::super::row_id("m2")).into();
        for separator in [false, true] {
            // The cause: a plain wrapper compresses the row.
            let collapsed = bounds(separator, plain);
            assert!(collapsed.width < 300.0, "{separator}: {collapsed:?}");
            let fixed = bounds(separator, |el| anchored(el, "m2"));
            assert!(fixed.width >= 580.0, "{separator}: {fixed:?}");
            assert!(fixed.height < 100.0, "{separator}: {fixed:?}");
        }
        assert_eq!(bounds(true, plain).width, 40.0, "its side padding");
    }

    /// Turning R4 on or off rebuilds the rows: their `@all` highlight
    /// depends on it.
    #[test]
    fn row_state_follows_muted_group_mentions() {
        use rocketchat::models::{RoomType, Subscription, UserRef};
        use rustket_core::workspace::Change;
        let mut ws = Workspace::new();
        let sub = |mute: Option<bool>| Subscription {
            id: "s".into(),
            rid: "r".into(),
            name: "r".into(),
            t: RoomType::Channel,
            mute_group_mentions: mute,
            u: UserRef {
                id: "me".into(),
                username: None,
                name: None,
            },
            ..Default::default()
        };
        ws.apply_subscription(Change::Inserted, sub(None));
        let before = room_state_key(&ws, "r");
        ws.apply_subscription(Change::Updated, sub(Some(true)));
        let muted = room_state_key(&ws, "r");
        assert_ne!(before, muted);
        ws.apply_subscription(Change::Updated, sub(Some(false)));
        assert_ne!(muted, room_state_key(&ws, "r"));
    }

    #[test]
    fn ignored_authors_are_collapsed_until_revealed() {
        use rocketchat::models::{RoomType, Subscription, UserRef};
        use rustket_core::workspace::Change;
        let mut ws = Workspace::new();
        ws.apply_subscription(
            Change::Inserted,
            Subscription {
                id: "s".into(),
                rid: "r".into(),
                name: "r".into(),
                t: RoomType::Channel,
                ignored: Some(vec!["troll".into()]),
                u: UserRef {
                    id: "me".into(),
                    username: None,
                    name: None,
                },
                ..Default::default()
            },
        );
        let msg = |user: &str, t: Option<&str>| RcMessage {
            id: "m".into(),
            rid: "r".into(),
            t: t.map(str::to_owned),
            u: UserRef {
                id: user.into(),
                username: Some(user.into()),
                name: None,
            },
            ..Default::default()
        };
        assert!(is_ignored(&ws, "r", &msg("troll", None)));
        assert!(!is_ignored(&ws, "r", &msg("bob", None)));
        // System messages stay (e.g. "troll joined").
        assert!(!is_ignored(&ws, "r", &msg("troll", Some("uj"))));
        assert!(!is_ignored(&ws, "other", &msg("troll", None)));
        // "Show" toggles the row open; the row key changes with it.
        let mut st = render::RenderState::new();
        let before = st.key("m");
        assert!(st.handle(&render::RenderMsg::ToggleCollapsed(
            "m".into(),
            IGNORED_REVEAL
        )));
        assert!(st.is_toggled("m", IGNORED_REVEAL));
        assert_ne!(st.key("m"), before);
    }

    #[test]
    fn blocked_and_filtered_messages_collapse() {
        use rocketchat::models::{RoomType, Subscription, UserRef};
        use rustket_core::word_filter::HiddenWords;
        use rustket_core::workspace::Change;
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value(serde_json::json!({"_id": "me", "username": "me"})).unwrap(),
        );
        let dm = |blocker: Option<bool>| Subscription {
            id: "s".into(),
            rid: "d".into(),
            name: "bob".into(),
            t: RoomType::Direct,
            blocker,
            u: UserRef {
                id: "me".into(),
                username: None,
                name: None,
            },
            ..Default::default()
        };
        ws.apply_subscription(Change::Inserted, dm(None));
        let fresh = CollapseCache::default;
        let msg = |user: &str, text: &str, t: Option<&str>| RcMessage {
            id: "m".into(),
            rid: "d".into(),
            msg: text.into(),
            t: t.map(str::to_owned),
            u: UserRef {
                id: user.into(),
                username: Some(user.into()),
                name: None,
            },
            ..Default::default()
        };
        let none = HiddenWords::default();
        assert_eq!(
            collapse_reason(&ws, "d", &msg("bob", "hi", None), &none, &fresh()),
            None
        );
        let mut words = HiddenWords::default();
        words.add("spoiler").unwrap();
        assert_eq!(
            collapse_reason(&ws, "d", &msg("bob", "a SPOILER!", None), &words, &fresh()),
            Some(Collapse::Filtered)
        );
        // Own messages and system messages are never filtered.
        assert_eq!(
            collapse_reason(&ws, "d", &msg("me", "spoiler", None), &words, &fresh()),
            None
        );
        assert_eq!(
            collapse_reason(
                &ws,
                "d",
                &msg("bob", "spoiler", Some("uj")),
                &words,
                &fresh()
            ),
            None
        );
        // Attachment descriptions count too.
        let mut with_file = msg("bob", "", None);
        with_file.attachments = Some(vec![rocketchat::models::MessageAttachment {
            description: Some("spoiler pic".into()),
            ..Default::default()
        }]);
        assert_eq!(
            collapse_reason(&ws, "d", &with_file, &words, &fresh()),
            Some(Collapse::Filtered)
        );
        // Blocking hides the partner's messages, not the user's own.
        ws.apply_subscription(Change::Updated, dm(Some(true)));
        assert_eq!(
            collapse_reason(&ws, "d", &msg("bob", "hi", None), &none, &fresh()),
            Some(Collapse::Blocked)
        );
        assert_eq!(
            collapse_reason(&ws, "d", &msg("me", "hi", None), &none, &fresh()),
            None
        );
    }

    /// The hidden-word match runs once per message version and hidden
    /// words, not per view pass; a new version, other words or a message
    /// that left the list run it again.
    #[test]
    fn collapse_match_is_computed_once_per_version() {
        use rustket_core::word_filter::HiddenWords;
        let ws = Workspace::new();
        let mut words = HiddenWords::default();
        words.add("spoiler").unwrap();
        let m = |text: &str, at: i64| RcMessage {
            id: "m1".into(),
            rid: "r".into(),
            msg: text.into(),
            updated_at: rocketchat::RcDate::from_millis(at),
            u: rocketchat::models::UserRef {
                id: "bob".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let cache = CollapseCache::default();
        let v1 = m("a spoiler", 1);
        for _ in 0..5 {
            assert_eq!(
                collapse_reason(&ws, "r", &v1, &words, &cache),
                Some(Collapse::Filtered)
            );
        }
        assert_eq!(cache.computed.get(), 1);
        let v2 = m("clean now", 2);
        assert_eq!(collapse_reason(&ws, "r", &v2, &words, &cache), None);
        assert_eq!(collapse_reason(&ws, "r", &v2, &words, &cache), None);
        assert_eq!(cache.computed.get(), 2);
        words.add("clean").unwrap();
        assert_eq!(
            collapse_reason(&ws, "r", &v2, &words, &cache),
            Some(Collapse::Filtered)
        );
        assert_eq!(cache.computed.get(), 3);
        cache.retain(|mid| mid != "m1");
        assert!(cache.entries.borrow().is_empty());
        collapse_reason(&ws, "r", &v2, &words, &cache);
        assert_eq!(cache.computed.get(), 4);
        // The match reads `md` first: an `md` that appears at the same
        // version and text length is matched again.
        let mut parsed = m("a clear ", 3);
        assert_eq!(collapse_reason(&ws, "r", &parsed, &words, &cache), None);
        parsed.md = Some(
            serde_json::from_value(serde_json::json!([{"type": "PARAGRAPH", "value": [
                {"type": "PLAIN_TEXT", "value": "a spoiler"}
            ]}]))
            .unwrap(),
        );
        assert_eq!(
            collapse_reason(&ws, "r", &parsed, &words, &cache),
            Some(Collapse::Filtered)
        );
    }

    #[test]
    fn follow_freezes_grows_and_holds() {
        let mut tl = timeline();
        let mut f = Follow::default();
        assert!(!f.on_changes(&tl));
        // Arrivals at the bottom grow the window instead of shifting it.
        tl.extend([m("f", "bob", T0 + 6_000, None)]);
        assert!(!f.on_changes(&tl));
        assert_eq!(f.window, WINDOW + 1);
        // Holding at a message freezes the view at the newest one.
        assert!(f.hold_at(&tl, "c"));
        assert!(!f.at_bottom);
        assert_eq!(f.frozen(), Some((T0 + 6_000, "f")));
        assert!(!f.hold_at(&tl, "missing"));
        // Review: a message that arrived while frozen is not built; holding
        // at it moves the frozen view down to include it.
        tl.extend([m("h", "bob", T0 + 6_500, None)]);
        assert!(!f.on_changes(&tl));
        assert!(f.below_frozen(&tl, "h") && !f.below_frozen(&tl, "c"));
        assert!(f.hold_at(&tl, "h"));
        assert_eq!(f.frozen(), Some((T0 + 6_500, "h")));
        assert!(!f.below_frozen(&tl, "h"));
        // An own message being sent unfreezes.
        tl.insert_pending(m("g", "me", T0 + 7_000, None));
        assert!(f.on_changes(&tl));
        assert!(f.at_bottom && f.frozen().is_none());
        // More loaded rows than built: grow first, then ask for a page.
        f.window = 2;
        assert!(!f.grow(&tl));
        assert_eq!(f.window, 2 + WINDOW_STEP);
        assert!(f.grow(&tl));
    }

    /// An own new message is shown to a reader who scrolled up also when it
    /// has to wait; one that is only sent again moves nothing.
    #[test]
    fn an_own_new_message_is_followed_and_a_resend_is_not() {
        for waiting in [WaitFor::Earlier, WaitFor::InFlight, WaitFor::Connection] {
            let mut tl = timeline();
            let mut f = Follow::default();
            assert!(!f.on_changes(&tl));
            assert!(f.hold_at(&tl, "c"));
            tl.insert_pending(m("g", "me", T0 + 7_000, None));
            assert!(tl.mark_waiting("g", waiting));
            assert!(f.on_changes(&tl), "{waiting:?}");
            assert!(f.at_bottom && f.frozen().is_none());
            assert!(f.hold_at(&tl, "c"));
            assert!(tl.mark_sending("g"));
            assert!(!f.on_changes(&tl), "{waiting:?}");
            assert!(!f.at_bottom && f.frozen().is_some());
        }
    }

    /// An own waiting message a scrolled-up reader sees stays in the view when
    /// it is stored with the server's later time; behind a newer message it
    /// waits below with that one.
    #[test]
    fn a_stored_message_stays_in_the_frozen_view() {
        for foreign in [false, true] {
            let mut tl = timeline();
            let mut f = Follow::default();
            for (id, at) in [("g", 7_000), ("h", 8_000)] {
                tl.insert_pending(m(id, "me", T0 + at, None));
                assert!(tl.mark_waiting(id, WaitFor::NextTry));
            }
            assert!(!f.on_changes(&tl));
            assert!(f.hold_at(&tl, "c"));
            if foreign {
                tl.extend([m("x", "bob", T0 + 20_000, None)]);
                assert!(!f.on_changes(&tl));
            }
            for (id, at) in [("g", 30_000), ("h", 31_000)] {
                assert!(tl.mark_sending(id));
                assert!(!f.on_changes(&tl));
                tl.extend([m(id, "me", T0 + at, None)]);
                assert!(!f.on_changes(&tl));
                assert!(!f.at_bottom);
                assert_eq!(f.below_frozen(&tl, id), foreign, "{id}");
            }
            assert_eq!(f.below_frozen(&tl, "x"), foreign);
            // One that arrives now waits below as before.
            tl.extend([m("y", "bob", T0 + 40_000, None)]);
            assert!(!f.on_changes(&tl));
            assert!(f.below_frozen(&tl, "y"));
        }
    }

    /// After a jump the scrollable reports the grown list (or a panel
    /// opening beside it) at offset 0 from the bottom: that is not the user
    /// coming back, the hold stays until the view has left the bottom.
    #[test]
    fn a_hold_survives_reports_at_the_bottom() {
        let tl = timeline();
        let mut f = Follow::default();
        assert!(f.hold_at(&tl, "c"));
        let window = f.window;
        let s = f.scrolled_at(0.0, 3000.0, false, Some(&tl));
        assert!(!s.back_at_bottom);
        assert!(!f.at_bottom && f.frozen().is_some() && f.window == window);
        // The reveal scrolled up to the row; scrolling back down releases.
        let s = f.scrolled_at(800.0, 2200.0, false, Some(&tl));
        assert!(!s.back_at_bottom && !f.at_bottom);
        let s = f.scrolled_at(0.0, 3000.0, false, Some(&tl));
        assert!(s.back_at_bottom && f.at_bottom && f.frozen().is_none());
        // "Jump to latest" ends a hold too.
        assert!(f.hold_at(&tl, "c"));
        f.follow_bottom();
        let s = f.scrolled_at(0.0, 3000.0, false, Some(&tl));
        assert!(!s.back_at_bottom && f.at_bottom);
        // Without a hold, scrolling up and back down is as before.
        let s = f.scrolled_at(300.0, 2700.0, false, Some(&tl));
        assert!(!s.back_at_bottom && !f.at_bottom && f.frozen().is_some());
        let s = f.scrolled_at(10.0, 2990.0, false, Some(&tl));
        assert!(s.back_at_bottom);
    }

    /// Review: a row in the lower half of the last screen is
    /// revealed at offset 0 from the bottom, so no report ever leaves the
    /// bottom; the reveal ends the hold there (as a report did before the
    /// hold), and only there.
    #[test]
    fn a_hold_revealed_at_the_bottom_ends() {
        let r = |y: f32, h: f32| Rectangle {
            x: 0.0,
            y,
            width: 600.0,
            height: h,
        };
        let (v, c) = (r(0.0, 700.0), r(0.0, 3000.0));
        assert_eq!(centre_offset(v, c, r(2900.0, 60.0), true), 0.0);
        let tl = timeline();
        let mut f = Follow::default();
        assert!(f.hold_at(&tl, "c"));
        let _ = f.scrolled_at(0.0, 2300.0, false, Some(&tl));
        assert!(!f.at_bottom);
        assert!(f.revealed(0.0, Some(&tl)), "back at the bottom");
        assert!(f.at_bottom && f.frozen().is_none());
        assert!(!f.revealed(0.0, Some(&tl)), "once");
        let s = f.scrolled_at(0.0, 2300.0, false, Some(&tl));
        assert!(!s.back_at_bottom && f.at_bottom);
        // Revealed above the bottom: the hold stays until a report leaves it.
        assert!(f.hold_at(&tl, "c"));
        assert!(!f.revealed(centre_offset(v, c, r(1000.0, 60.0), true), Some(&tl)));
        let _ = f.scrolled_at(0.0, 2300.0, false, Some(&tl));
        assert!(!f.at_bottom && f.frozen().is_some());
        // No hold (the user scrolled meanwhile): nothing to end.
        f.follow_bottom();
        assert!(!f.revealed(0.0, Some(&tl)));
    }

    /// Review: with newer messages waiting below a frozen view, the end of
    /// the built rows is not the bottom; a reveal there keeps the hold, or
    /// the view would jump to the newest messages, away from its target.
    #[test]
    fn a_hold_revealed_above_waiting_rows_stays() {
        let mut tl = timeline();
        let mut f = Follow::default();
        assert!(f.hold_at(&tl, "c"));
        let _ = f.scrolled_at(0.0, 2300.0, false, Some(&tl));
        let frozen = f.frozen().map(|(ts, id)| (ts, id.to_owned()));
        tl.extend([m("f", "bob", T0 + 6_000, None)]);
        assert!(!f.revealed(0.0, Some(&tl)), "newer rows wait below");
        assert!(!f.at_bottom);
        assert_eq!(f.frozen().map(|(ts, id)| (ts, id.to_owned())), frozen);
        // Without the timeline at hand nothing is known to wait.
        assert!(f.revealed(0.0, None));
    }

    #[test]
    fn centring() {
        let r = |y: f32, h: f32| Rectangle {
            x: 0.0,
            y,
            width: 100.0,
            height: h,
        };
        // Content 1000 px tall from y=50 in a 200 px viewport; row at 500.
        let (v, c, row) = (r(50.0, 200.0), r(50.0, 1000.0), r(550.0, 40.0));
        assert_eq!(centre_offset(v, c, row, false), 420.0);
        assert_eq!(centre_offset(v, c, row, true), 800.0 - 420.0);
        // Clamped at both ends.
        assert_eq!(centre_offset(v, c, r(50.0, 40.0), false), 0.0);
        assert_eq!(centre_offset(v, c, r(1040.0, 10.0), false), 800.0);
    }

    use rocketchat::RcDate;
    use rocketchat::models::UserRef;

    fn m(id: &str, uid: &str, ts: i64, t: Option<&str>) -> RcMessage {
        RcMessage {
            id: id.into(),
            rid: "r".into(),
            msg: id.into(),
            t: t.map(Into::into),
            ts: RcDate::from_millis(ts),
            u: UserRef {
                id: uid.into(),
                username: Some(uid.into()),
                name: None,
            },
            ..Default::default()
        }
    }

    fn ids<'a>(p: &Plan<'a>) -> Vec<&'a str> {
        p.rows.iter().map(|r| r.item.message.id.as_str()).collect()
    }

    const T0: i64 = 1_800_000_000_000;

    fn timeline() -> CoreTimeline {
        let mut tl = CoreTimeline::new_room("r");
        tl.extend([
            m("a", "bob", T0, None),
            m("b", "bob", T0 + 1_000, None),
            m("j", "carol", T0 + 2_000, Some("uj")),
            m("c", "carol", T0 + 3_000, None),
            m("d", "me", T0 + 4_000, None),
            m("e", "bob", T0 + 5_000, None),
        ]);
        tl
    }

    #[test]
    fn plan_groups_and_hides() {
        let tl = timeline();
        let visible = |m: &RcMessage| m.t.as_deref() != Some("uj");
        let p = plan(&tl, visible, None, 60, "me", 300, &Utc);
        assert_eq!(ids(&p), ["a", "b", "c", "d", "e"]);
        assert!(!p.more_above);
        assert_eq!(p.new_below, 0);
        let seq: Vec<bool> = p.rows.iter().map(|r| r.sequential).collect();
        assert_eq!(seq, [false, true, false, false, false]);
        assert!(p.rows[0].new_day && !p.rows[1].new_day);
        // Window of 2: one extra row of context, not shown.
        let p = plan(&tl, visible, None, 2, "me", 300, &Utc);
        assert_eq!(ids(&p), ["d", "e"]);
        assert!(p.more_above);
        assert!(!p.rows[0].new_day, "the context row continues the day");
        // Frozen at "c": newer ones wait below.
        let p = plan(&tl, visible, Some((T0 + 3_000, "c")), 60, "me", 300, &Utc);
        assert_eq!(ids(&p), ["a", "b", "c"]);
        assert_eq!(p.new_below, 2);
    }

    #[test]
    fn plan_of_a_thread() {
        // Thread timelines hold replies only (grouped like room messages);
        // pending replies are planned too, and there is no unread divider.
        let mut tl = CoreTimeline::new_thread("r", "p");
        let reply = |id: &str, uid: &str, ts: i64| {
            let mut x = m(id, uid, ts, None);
            x.tmid = Some("p".into());
            x
        };
        tl.extend([reply("a", "bob", T0), reply("b", "bob", T0 + 1_000)]);
        tl.insert_pending(reply("c", "me", T0 + 2_000));
        let p = plan(&tl, |_| true, None, usize::MAX - 1, "me", 300, &Utc);
        assert_eq!(ids(&p), ["a", "b", "c"]);
        assert!(p.rows.iter().all(|r| !r.unread_before));
        // Replies of one author group like room messages.
        let seq: Vec<bool> = p.rows.iter().map(|r| r.sequential).collect();
        assert_eq!(seq, [false, true, false]);
    }

    #[test]
    fn unread_divider_skips_hidden_messages() {
        let mut tl = timeline();
        // Last seen after "b": the first unread is the hidden join.
        tl.set_unread_since(RcDate::from_millis(T0 + 1_500));
        assert_eq!(tl.unread_divider("me"), Some("j"));
        let visible = |m: &RcMessage| m.t.as_deref() != Some("uj");
        let p = plan(&tl, visible, None, 60, "me", 300, &Utc);
        let marked: Vec<&str> = p
            .rows
            .iter()
            .filter(|r| r.unread_before)
            .map(|r| r.item.message.id.as_str())
            .collect();
        assert_eq!(marked, ["c"]);
        // Shown when the join is visible.
        let p = plan(&tl, |_| true, None, 60, "me", 300, &Utc);
        assert!(
            p.rows
                .iter()
                .any(|r| r.unread_before && r.item.message.id == "j")
        );
        // Older than the window: no divider (and no wrong one).
        let p = plan(&tl, visible, None, 1, "me", 300, &Utc);
        assert!(p.rows.iter().all(|r| !r.unread_before));
    }

    /// A panel body rebuilds when one of its images arrives: its key reads
    /// which of the body's images are loaded.
    #[test]
    fn body_key_follows_the_body_images() {
        use crate::images::{Fetched, Images};
        use rocketchat::ServerUrl;
        use rustket_core::ServerId;
        use rustket_core::config::UiPrefs;
        let ws = Workspace::new();
        let sid = ServerId("list-tests".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let mut images = Images::new(None);
        let prefs = UiPrefs::default();
        let m: RcMessage = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "r", "msg": "", "u": {"_id": "u", "username": "u"},
            "attachments": [{"image_url": "/file-upload/x/pic.png"}],
        }))
        .unwrap();
        macro_rules! ctx {
            ($images:expr) => {
                ViewCtx {
                    server_id: &sid,
                    server: &url,
                    rid: "r",
                    workspace: &ws,
                    images: $images,
                    prefs: &prefs,
                    connected: true,
                    panel: None,
                    uncovered: 0,
                    now: std::time::Instant::now(),
                }
            };
        }
        let common = Common::new(&ctx!(&images), "r");
        let key = |images: &Images| common.body_key(&ctx!(images), &m, 0);
        let before = key(&images);
        // Another URL does not touch it; the body's image does.
        images.finish(
            &sid,
            0,
            "http://chat.test/other.png".into(),
            Ok(Fetched::Initials),
        );
        let other = key(&images);
        images.finish(
            &sid,
            0,
            "http://chat.test/file-upload/x/pic.png".into(),
            Ok(Fetched::Initials),
        );
        assert_eq!(before, other);
        assert_ne!(other, key(&images));
    }

    /// So it does when what is known of its call changes.
    #[test]
    fn body_key_follows_the_call() {
        use rocketchat::models::VideoConference;
        use rustket_core::config::UiPrefs;
        let mut ws = Workspace::new();
        let sid = rustket_core::ServerId("list-tests".into());
        let url = rocketchat::ServerUrl::parse("http://chat.test").unwrap();
        let (images, prefs) = (crate::images::Images::new(None), UiPrefs::default());
        let m: RcMessage = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "r", "msg": "", "u": {"_id": "u", "username": "u"},
            "t": "videoconf", "blocks": [{"type": "video_conf", "callId": "c1"}],
        }))
        .unwrap();
        let mut common = None;
        let mut key = |ws: &Workspace| {
            let ctx = ViewCtx {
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
            common
                .get_or_insert_with(|| Common::new(&ctx, "r"))
                .body_key(&ctx, &m, 0)
        };
        let before = key(&ws);
        assert_eq!(before, key(&ws));
        let now = std::time::Instant::now();
        assert!(ws.videoconf().want("c1"));
        assert_eq!(ws.videoconf_mut().take_wanted(now), ["c1"]);
        ws.videoconf_mut()
            .finish("c1", Ok(VideoConference::default()), now);
        assert_ne!(before, key(&ws));
    }

    /// `messagesRead` changes only `unread`, which the message key does not
    /// read: the mark follows `unread` and reaches the hashed flags. A
    /// collapsed row and a room without marks show none. That the rebuilt
    /// row shows it: `row_key_follows_the_read_mark`.
    #[test]
    fn receipt_follows_unread_and_reaches_the_flags() {
        use rustket_ui::widget::ReadMark;
        let ws = Workspace::new();
        let mut item = TimelineItem {
            message: serde_json::from_value(serde_json::json!({
                "_id": "m", "rid": "r", "msg": "hi", "u": {"_id": "u", "username": "u"},
                "ts": "2026-12-07T10:00:00.000Z", "unread": true,
            }))
            .unwrap(),
            state: DeliveryState::Sent,
        };
        let key = |item: &TimelineItem| {
            let flags = RowFlags {
                receipt: receipt(&ws, true, item, None),
                ..RowFlags::default()
            };
            let mut h = std::hash::DefaultHasher::new();
            flags.hash(&mut h);
            (render::message_key(&item.message, None, None), h.finish())
        };
        let before = key(&item);
        assert_eq!(receipt(&ws, true, &item, None), Some(ReadMark::NotEveryone));
        item.message.unread = None;
        let after = key(&item);
        assert_eq!(receipt(&ws, true, &item, None), Some(ReadMark::Everyone));
        assert_eq!(before.0, after.0, "the message key ignores `unread`");
        assert_ne!(before.1, after.1);
        assert_eq!(receipt(&ws, false, &item, None), None);
        assert_eq!(receipt(&ws, true, &item, Some(Collapse::Filtered)), None);
    }

    /// What `row` borrows, owned by a test: a channel `r` with the read
    /// receipts setting `receipts`, signed in as `me`.
    struct Rows {
        ws: Workspace,
        sid: rustket_core::ServerId,
        url: rocketchat::ServerUrl,
        images: crate::images::Images,
        render: render::RenderState,
        prefs: rustket_core::config::UiPrefs,
        source: super::super::interact::Source,
        collapse: CollapseCache,
    }

    impl Rows {
        fn new(receipts: bool, t: rocketchat::models::RoomType) -> Self {
            use rocketchat::models::{Room, Setting, Subscription};
            use rustket_core::workspace::Change;
            let mut ws = Workspace::new();
            ws.apply_me(
                serde_json::from_value(serde_json::json!({"_id": "me", "username": "me"})).unwrap(),
            );
            ws.apply_subscription(
                Change::Inserted,
                Subscription {
                    id: "s".into(),
                    rid: "r".into(),
                    name: "room".into(),
                    t,
                    u: UserRef {
                        id: "me".into(),
                        username: Some("me".into()),
                        name: None,
                    },
                    ..Default::default()
                },
            );
            ws.apply_room(
                Change::Inserted,
                Room {
                    id: "r".into(),
                    t,
                    name: Some("room".into()),
                    ..Default::default()
                },
            );
            ws.apply_setting(
                Change::Updated,
                Setting {
                    id: "Message_Read_Receipt_Enabled".into(),
                    value: serde_json::json!(receipts),
                    ..Default::default()
                },
            );
            Self {
                ws,
                sid: rustket_core::ServerId("list-tests".into()),
                url: rocketchat::ServerUrl::parse("http://chat.test").unwrap(),
                images: crate::images::Images::new(None),
                render: render::RenderState::default(),
                prefs: rustket_core::config::UiPrefs::default(),
                source: super::super::interact::Source::Room,
                collapse: CollapseCache::default(),
            }
        }

        fn ctx(&self) -> ViewCtx<'_> {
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

        fn env(&self) -> Env<'_> {
            Env {
                server_id: &self.sid,
                server: &self.url,
                ws: &self.ws,
                images: &self.images,
                render: &self.render,
                prefs: &self.prefs,
                rid: "r",
                source: &self.source,
                collapse: &self.collapse,
            }
        }

        /// The `lazy` row of `item` as the room timeline builds it.
        fn row<'a>(&'a self, item: &'a TimelineItem) -> Element<'a, Msg> {
            let planned = PlannedRow {
                item,
                new_day: false,
                unread_before: false,
                sequential: false,
            };
            row(
                self.env(),
                &Common::new(&self.ctx(), "r"),
                &planned,
                RowFlags::default(),
            )
        }
    }

    fn sent(id: &str, uid: &str, unread: bool) -> TimelineItem {
        let mut message = m(id, uid, T0, None);
        message.unread = unread.then_some(true);
        TimelineItem {
            message,
            state: DeliveryState::Sent,
        }
    }

    /// One check, two checks in the texts of a built row.
    fn marks(texts: &[String]) -> (bool, bool) {
        use rustket_ui::icon::Icon;
        let has = |i: Icon| texts.contains(&char::from(i).to_string());
        (has(Icon::Check), has(Icon::CheckCheck))
    }

    /// `messagesRead` changes only `unread`: the rebuilt row shows the new
    /// mark, since `row` puts the mark into the flags before it builds the
    /// `RowKey` (set after it, the `lazy` row would keep its old mark).
    #[test]
    fn row_key_follows_the_read_mark() {
        let rows = Rows::new(true, rocketchat::models::RoomType::Channel);
        let (unread, read) = (sent("m", "me", true), sent("m", "me", false));
        let seen = crate::tree_probe::texts_in_turn([
            rows.row(&unread),
            rows.row(&read),
            rows.row(&unread),
        ]);
        assert_eq!(marks(&seen[0]), (true, false));
        assert_eq!(marks(&seen[1]), (false, true), "rebuilt when read");
        assert_eq!(marks(&seen[2]), (true, false));
    }

    /// The reason of a failure and whether the message waits are in the
    /// `RowKey`: the `lazy` row is rebuilt when only one of them changes.
    #[test]
    fn row_key_follows_the_reason_of_a_failure() {
        let rows = Rows::new(false, rocketchat::models::RoomType::Channel);
        let failed = |error: &str, waiting| TimelineItem {
            state: DeliveryState::Failed {
                error: error.into(),
                waiting,
            },
            ..sent("m", "me", false)
        };
        let (a, b, c) = (
            failed("A", None),
            failed("B", None),
            failed("B", Some(WaitFor::Connection)),
        );
        let seen = crate::tree_probe::texts_in_turn([rows.row(&a), rows.row(&b), rows.row(&c)]);
        let has = |i: usize, s: &str| seen[i].iter().any(|t| t == s);
        assert!(has(0, "A") && has(1, "B") && !has(1, "A"), "{seen:?}");
        assert!(has(1, "Retry") && !has(2, "Retry") && has(2, "Send now"));
    }

    /// A server without read receipts, and an omnichannel room on a server
    /// with them, show no mark on any row, own or not, read or not.
    #[test]
    fn no_mark_where_the_room_has_no_receipts() {
        use rocketchat::models::RoomType;
        let items = [
            sent("a", "me", true),
            sent("b", "me", false),
            sent("c", "bob", true),
            sent("d", "bob", false),
        ];
        for (receipts, t, shown) in [
            (true, RoomType::Channel, true),
            (false, RoomType::Channel, false),
            (false, RoomType::Direct, false),
            (true, RoomType::Livechat, false),
        ] {
            let rows = Rows::new(receipts, t);
            assert_eq!(Common::new(&rows.ctx(), "r").receipts, shown, "{t:?}");
            for item in &items {
                let texts = crate::tree_probe::texts(rows.row(item));
                let (one, two) = marks(&texts);
                let case = format!("{receipts} {t:?} {}", item.message.id);
                assert_eq!(one || two, shown, "{case}");
            }
        }
    }

    /// The card of a call shows the face of a member that comes later than
    /// the row, whoever sent the message.
    #[test]
    fn a_call_card_shows_a_face_that_comes_later() {
        let mut item = sent("m", "me", false);
        item.message.t = Some("videoconf".into());
        item.message.blocks = Some(serde_json::json!([{"type": "video_conf", "callId": "c1"}]));
        let rows = |images: crate::images::Images| {
            let mut rows = Rows::new(false, rocketchat::models::RoomType::Channel);
            let call = serde_json::from_value(serde_json::json!({
                "_id": "c1", "rid": "r", "type": "videoconference", "status": 1,
                "users": [{"_id": "u9", "username": "zoe", "name": "Zoe"}],
            }))
            .unwrap();
            let store = rows.ws.videoconf_mut();
            store.finish("c1", Ok(call), std::time::Instant::now());
            rows.images = images;
            rows
        };
        let before = rows(crate::images::Images::new(None));
        let face = crate::images::Images::with_face(&before.sid, &before.url, "zoe");
        let after = rows(face);
        let seen = crate::tree_probe::texts_in_turn([before.row(&item), after.row(&item)]);
        let initials = |i: usize| seen[i].iter().any(|t| t == "Z");
        assert!(initials(0) && !initials(1), "{seen:?}");
    }
}
