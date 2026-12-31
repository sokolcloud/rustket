//! Sidebar of the active server: user header with the account menu, search,
//! collapsible sections of rooms. Strings: `locales/sidebar.yml`,
//! `locales/preview.yml`, `locales/typing.yml`.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use crate::i18n::t;
use iced::widget::{Column, column, container, lazy, row, scrollable, text_input};
use iced::{Alignment, Element, Length};
use rocketchat::ServerUrl;
use rocketchat::models::UserStatus;
use rustket_core::config::{Density, UiPrefs};
use rustket_core::config::{SidebarSort, ThreadsMode};
use rustket_core::flags::{FlagColor, FlagEdit};
use rustket_core::indicators::{self, IndicatorScheme, RcBadge, UnreadInfo, UnreadTitle};
use rustket_core::room_list::{
    self, Avatar, BadgeVariant, Preview, PreviewKind, RoomKind, RoomListItem, RoomListOptions,
    Section, SectionKind, ThreadListItem,
};
use rustket_core::sidebar_layout::{Layout, LayoutEdit, SectionId};
use rustket_core::typing::TypingLabel;
use rustket_core::{ServerId, Workspace};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_BODY};
use rustket_ui::widget::{
    BadgeCap, BadgeKind, BadgePlace, MenuEntry, MenuItem, Presence, RoomListItemProps,
    TooltipPosition, badge_in, context_menu, empty_state, icon_button, keyed_list, reorder_area,
    room_list_item, section_header_full, section_header_rc, shown_name, spinner, tooltip,
};

use crate::format::{count_u32, short_time};
use crate::i18n::tr_dyn;
use crate::images::Images;

pub const SEARCH_INPUT_ID: &str = "sidebar-search";
/// The room list's scrollable (scrolled by [`Sidebar::reveal`]).
pub const LIST_ID: &str = "sidebar-list";

#[derive(Debug, Clone)]
pub enum Message {
    Filter(String),
    /// Enter in the search field: nothing to do, but the field takes the
    /// key (left uncaptured it would reach the catch-up view's Enter).
    SubmitFilter,
    ClearFilter,
    Toggle(SectionId),
    Open(String),
    /// The status menu in the header (`workspace/status_menu.rs`).
    Status(super::status_menu::Message),
    Directory,
    Create,
    /// Omnichannel groups and buttons (`crate::omnichannel::sidebar`).
    Omni(crate::omnichannel::sidebar::Msg),
    /// The room list scrolled or was resized.
    Scrolled(scrollable::Viewport),
    /// A thread row (Threads, Favorites or a flag section).
    OpenThread {
        rid: String,
        tmid: String,
    },
    /// An item of a thread row's context menu.
    ThreadAct {
        rid: String,
        tmid: String,
        act: ThreadAct,
    },
    /// An item of a room row's context menu.
    RoomAct {
        rid: String,
        act: RoomAct,
    },
    /// An item of a section header's context menu.
    Header(HeaderAct),
    /// A header was dragged before another one (`None`: to the end); keys
    /// from [`section_key`].
    Reorder {
        dragged: u64,
        before: Option<u64>,
    },
    /// A header drag is at the list's edge: scroll by this much.
    AutoScroll(f32),
    /// A pinned row (All unreads, Activity; Later is `Later`).
    Inbox(crate::inbox::InboxKind),
    /// The Later pinned row.
    Later,
    /// The Drafts & scheduled pinned row.
    Drafts,
    /// The Search pinned row.
    Search,
}

/// Context menu actions of a section header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderAct {
    /// Built when the menu is built (Move anchors are the neighbours it
    /// showed, not the ones at click time).
    Layout(LayoutEdit),
    /// Load the Threads section again.
    Refresh,
    /// Scan every room for starred threads again (Favorites).
    RefreshStarred,
    /// Settings, with the deletion of this group to confirm.
    Ungroup(String),
    /// Settings, at this flag's name.
    RenameFlag(FlagColor),
    /// Settings, scrolled to the Sidebar card.
    OpenSettings,
    /// Catch up with the unread rooms (the Unread section).
    CatchUp,
}

/// Context menu actions of a thread row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadAct {
    OpenRoom,
    MarkRead,
    /// For rows whose parent is unavailable (`chat.readThread` needs it).
    MarkRoomRead,
    /// Star the parent: the thread joins Favorites.
    Star,
    Unstar,
    Keep,
    Unkeep,
    Unfollow,
    /// Set the thread's flag (`None`: remove it).
    Flag(Option<FlagColor>),
}

/// Context menu actions of a room row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomAct {
    Favorite(bool),
    /// Set the room's flag (`None`: remove it).
    Flag(Option<FlagColor>),
}

/// Server calls made for a thread row (see [`Out::ThreadCall`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadCall {
    /// `chat.readThread`.
    MarkRead,
    /// `subscriptions.read` with `readThreads`.
    MarkRoomRead,
    /// `chat.unfollowMessage`.
    Unfollow,
}

#[derive(Debug, Clone)]
pub enum Out {
    None,
    OpenRoom(String),
    /// Collapsed state of a section changed (`SectionId::collapse_key`).
    ToggleSection(String),
    Status(super::status_menu::Message),
    Directory,
    Create,
    Omni(crate::omnichannel::sidebar::Msg),
    /// Open the room with the thread in its panel; `head`: a starred
    /// thread of Favorites, the room also shows its first message.
    OpenThread {
        rid: String,
        tmid: String,
        head: bool,
    },
    /// Keep the thread in the sidebar, or stop keeping it (server config).
    KeepThread {
        rid: String,
        tmid: String,
        keep: bool,
    },
    /// Star or unstar the thread's parent message.
    StarThread {
        rid: String,
        tmid: String,
        on: bool,
    },
    ThreadCall {
        rid: String,
        tmid: String,
        call: ThreadCall,
    },
    /// Add the room to Favorites or remove it (`rooms.favorite`).
    Favorite {
        rid: String,
        on: bool,
    },
    /// Set or remove a flag (the flag sync stores it).
    Flag(FlagEdit),
    /// Edit the sidebar layout (`sidebar_layout::apply`) and save.
    Layout(LayoutEdit),
    RefreshThreads,
    /// Scan every room for starred threads again.
    RefreshStarred,
    /// Open the Sidebar settings (`ungroup`: with that group's deletion to
    /// confirm; `flag`: at that flag's name).
    OpenSettings {
        ungroup: Option<String>,
        flag: Option<FlagColor>,
    },
    /// Scroll the room list ([`LIST_ID`]) by this much.
    ScrollBy(f32),
    /// Open an inbox view (pinned rows, "Catch up").
    Inbox(crate::inbox::InboxKind),
    /// Open the Later view (its pinned row).
    Later,
    /// Open the Drafts & scheduled view (its pinned row).
    Drafts,
    /// Open the search view (its pinned row).
    Search,
}

#[derive(Clone, Copy)]
pub struct SidebarCtx<'a> {
    pub server_id: &'a ServerId,
    pub server: &'a ServerUrl,
    pub workspace: &'a Workspace,
    pub images: &'a Images,
    pub prefs: &'a UiPrefs,
    pub collapsed: &'a BTreeSet<String>,
    pub active_room: Option<&'a str>,
    /// The thread open in the active room's panel.
    pub active_thread: Option<&'a str>,
    /// The inbox view in place of the room area (its pinned row is
    /// highlighted).
    pub inbox_open: Option<crate::inbox::InboxKind>,
    /// The Later view is in place of the room area.
    pub later_open: bool,
    /// The Drafts & scheduled view is in place of the room area.
    pub drafts_open: bool,
    /// The search view is in place of the room area.
    pub search_open: bool,
    pub now: Instant,
}

#[derive(Default)]
pub struct Sidebar {
    pub filter: String,
    pub sections: Vec<Section>,
    /// Revision of the inputs the sections were computed from.
    computed_for: Option<SectionsKey>,
    /// Presence revision the DM partners' statuses were last read at.
    presence_seen: u64,
    /// Bumped whenever `sections` change (recomputed or patched).
    sections_rev: u64,
    /// Last reported scroll position of the list: (offset, viewport height,
    /// content height).
    viewport: Option<(f32, f32, f32)>,
    /// The open room, kept in the Unread section after it was read.
    kept_unread: Option<String>,
    /// The open room, kept only in the unread block of unread-first sections
    /// (it had a counter or dot without counting as unread).
    kept_unread_first: Option<String>,
    /// `(rid, tmid)` of the open thread, kept in the Threads section after it
    /// was read until another thread or room opens.
    kept_thread: Option<(String, String)>,
    /// `(rid, tmid)` of the thread open in the panel: never cut by the
    /// section's row limit.
    open_thread: Option<(String, String)>,
    /// Following crawl progress `(done, rooms)` shown in the Threads header.
    thread_progress: Option<(usize, usize)>,
    /// Starred threads are tracked (Favorites offers a refresh); set by
    /// [`Self::refresh`], whose inputs cover it.
    starred_tracked: bool,
    /// Collapse keys of the sections collapsed during the current search; in
    /// place of the persisted collapsed state while filtering (every section
    /// starts expanded), dropped when the search is cleared.
    search_collapsed: BTreeSet<String>,
}

/// Height of a section header slot (the header is centred in it; its own
/// height is about 26.3 px).
const HEADER_H: f32 = 27.0;
/// Viewport height assumed before the scrollable reported one.
const DEFAULT_VIEWPORT_H: f32 = 1600.0;
/// Rows are built this far above and below the viewport.
const OVERSCAN_PX: f32 = 400.0;
/// The built slot range snaps to multiples of this, so scrolling rebuilds the
/// list only every few rows.
const WINDOW_STEP: usize = 16;

/// Height of a room row; `rustket_ui::widget::room_list_item` has these
/// fixed heights.
fn row_height(d: Density) -> f32 {
    match d {
        Density::Condensed => 32.0,
        Density::Extended => 56.0,
    }
}

/// Inputs of [`room_list::compute`]. Presence only matters for the sorted
/// list while filtering (names of DM partners); the DM status dots are
/// patched in place, so another user's status change does not re-sort the
/// whole list.
#[derive(Debug, Clone, PartialEq)]
struct SectionsKey {
    filter: String,
    rooms: u64,
    settings: u64,
    drafts_me: u64,
    presence: u64,
    /// Thread index revision; 0 while nothing lists threads (the Threads
    /// section is off and starred threads are not tracked).
    threads: u64,
    /// Synced flags (routing, flag section titles).
    flags: u64,
    /// Rooms marked as holding a message that was not sent.
    unsent: BTreeMap<String, bool>,
    opts: RoomListOptions,
}

/// Everything the room rows read besides `sections` (see [`Sidebar::row`]):
/// the rows are rebuilt only when this or the sections change, not on every
/// message of the app (timeline scroll, composer keystrokes…).
#[derive(Hash)]
struct BodyKey<'k> {
    server: &'k str,
    sections: u64,
    filter: &'k str,
    collapsed: &'k BTreeSet<String>,
    active: Option<&'k str>,
    active_thread: Option<&'k str>,
    /// Thread rows offer "Keep in sidebar".
    kept_enabled: bool,
    thread_progress: Option<(usize, usize)>,
    /// Sort overrides ("Use default" in the header menus); the resolved
    /// layout is part of the sections' inputs.
    section_prefs:
        &'k std::collections::BTreeMap<String, rustket_core::sidebar_layout::SectionPrefs>,
    density: u8,
    clock_24h: bool,
    /// What the built rows show of their faces ([`Sidebar::faces`]).
    images: u64,
    /// Built slot range (see [`Sidebar::window`]).
    window: (usize, usize),
    /// ROOMS, SETTINGS, ME, DRAFTS, TYPING revisions.
    workspace: [u64; 5],
    locale: String,
    day: chrono::NaiveDate,
    over_mac: bool,
    /// Theme generation (radii and colours given to the row widgets).
    theme: u64,
}

#[cfg(test)]
thread_local! {
    /// (section bodies, rows) built, for the rebuild-count tests.
    static BUILDS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

fn count_build(body: usize, rows: usize) {
    #[cfg(test)]
    BUILDS.with(|b| {
        let (x, y) = b.get();
        b.set((x + body, y + rows));
    });
    let _ = (body, rows);
}

fn hash_of(v: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

/// Stable key of a section's header (list key and drag handle).
fn section_key(id: &SectionId) -> u64 {
    hash_of(("section", id.collapse_key()))
}

/// Hash of everything a row shows: the row's widgets are rebuilt (and its
/// texts reshaped) only when it changes.
fn row_key(rid: &str, p: &RoomListItemProps<Message>) -> u64 {
    let mut h = DefaultHasher::new();
    rid.hash(&mut h);
    p.avatar.name.hash(&mut h);
    p.avatar.key.hash(&mut h);
    p.avatar
        .image
        .as_ref()
        .map(iced::widget::image::Handle::id)
        .hash(&mut h);
    p.title.hash(&mut h);
    p.subtitle.hash(&mut h);
    p.time.hash(&mut h);
    (p.badge, p.count, p.bold, p.cap, &p.badge_tip).hash(&mut h);
    (p.is_muted, p.is_selected, p.typing).hash(&mut h);
    p.presence.hash(&mut h);
    p.icon.as_ref().map(std::mem::discriminant).hash(&mut h);
    p.flag.hash(&mut h);
    p.unsent.hash(&mut h);
    p.typing_label.hash(&mut h);
    std::mem::discriminant(&p.density).hash(&mut h);
    h.finish()
}

/// Header title: the group name, else the built-in's translated name.
fn section_title(s: &Section) -> String {
    match (&s.title, s.id.i18n_key()) {
        (Some(t), _) => t.clone(),
        (None, Some(k)) => t!(k).into_owned(),
        (None, None) => String::new(),
    }
}

pub fn presence(s: UserStatus) -> Presence {
    match s {
        UserStatus::Online => Presence::Online,
        UserStatus::Away => Presence::Away,
        UserStatus::Busy => Presence::Busy,
        UserStatus::Offline => Presence::Offline,
        _ => Presence::Unknown,
    }
}

impl Sidebar {
    pub fn update(&mut self, msg: Message) -> Out {
        match msg {
            Message::Filter(s) => {
                self.filter = s;
                if !self.filtering() {
                    self.search_collapsed.clear();
                }
                Out::None
            }
            Message::ClearFilter => {
                self.filter.clear();
                self.search_collapsed.clear();
                Out::None
            }
            Message::SubmitFilter => Out::None,
            Message::Toggle(id) => self.toggle(id.collapse_key().into_owned()),
            Message::Open(rid) => Out::OpenRoom(rid),
            Message::Status(super::status_menu::Message::Omni(
                crate::omnichannel::status::Msg::ContactCenter,
            )) => Out::Omni(crate::omnichannel::sidebar::Msg::ContactCenter),
            Message::Status(m) => Out::Status(m),
            Message::Directory => Out::Directory,
            Message::Create => Out::Create,
            Message::Omni(crate::omnichannel::sidebar::Msg::Toggle(key)) => self.toggle(key),
            Message::Omni(m) => Out::Omni(m),
            Message::Scrolled(v) => {
                self.viewport = Some((
                    v.absolute_offset().y,
                    v.bounds().height,
                    v.content_bounds().height,
                ));
                Out::None
            }
            Message::OpenThread { rid, tmid } => {
                // Sections list a thread once at most (starred ones leave
                // Threads, flagged ones leave Favorites).
                let head = self.sections.iter().any(|s| {
                    s.is(SectionKind::Favorites) && s.threads.iter().any(|t| t.tmid == tmid)
                });
                Out::OpenThread { rid, tmid, head }
            }
            Message::Reorder { dragged, before } => self.reorder(dragged, before),
            Message::AutoScroll(dy) => Out::ScrollBy(dy),
            Message::Inbox(kind) => Out::Inbox(kind),
            Message::Later => Out::Later,
            Message::Drafts => Out::Drafts,
            Message::Search => Out::Search,
            Message::Header(act) => match act {
                HeaderAct::Layout(e) => Out::Layout(e),
                HeaderAct::Refresh => Out::RefreshThreads,
                HeaderAct::RefreshStarred => Out::RefreshStarred,
                HeaderAct::Ungroup(id) => Out::OpenSettings {
                    ungroup: Some(id),
                    flag: None,
                },
                HeaderAct::RenameFlag(c) => Out::OpenSettings {
                    ungroup: None,
                    flag: Some(c),
                },
                HeaderAct::OpenSettings => Out::OpenSettings {
                    ungroup: None,
                    flag: None,
                },
                HeaderAct::CatchUp => Out::Inbox(crate::inbox::InboxKind::CatchUp),
            },
            Message::ThreadAct { rid, tmid, act } => match act {
                ThreadAct::OpenRoom => Out::OpenRoom(rid),
                ThreadAct::MarkRead => Out::ThreadCall {
                    rid,
                    tmid,
                    call: ThreadCall::MarkRead,
                },
                ThreadAct::MarkRoomRead => Out::ThreadCall {
                    rid,
                    tmid,
                    call: ThreadCall::MarkRoomRead,
                },
                ThreadAct::Unfollow => Out::ThreadCall {
                    rid,
                    tmid,
                    call: ThreadCall::Unfollow,
                },
                ThreadAct::Star | ThreadAct::Unstar => Out::StarThread {
                    rid,
                    tmid,
                    on: act == ThreadAct::Star,
                },
                ThreadAct::Keep | ThreadAct::Unkeep => Out::KeepThread {
                    rid,
                    tmid,
                    keep: act == ThreadAct::Keep,
                },
                ThreadAct::Flag(color) => Out::Flag(FlagEdit::Thread { rid, tmid, color }),
            },
            Message::RoomAct { rid, act } => match act {
                RoomAct::Favorite(on) => Out::Favorite { rid, on },
                RoomAct::Flag(color) => Out::Flag(FlagEdit::Room { rid, color }),
            },
        }
    }

    /// The search field has a query: the sections are search results.
    fn filtering(&self) -> bool {
        !self.filter.trim().is_empty()
    }

    /// The collapse keys in effect: `persisted` (the user's saved state), or
    /// while filtering the sections collapsed during this search.
    pub fn collapsed<'s>(&'s self, persisted: &'s BTreeSet<String>) -> &'s BTreeSet<String> {
        if self.filtering() {
            &self.search_collapsed
        } else {
            persisted
        }
    }

    /// A header arrow: saves the collapsed state, or while filtering only
    /// collapses the section for this search.
    fn toggle(&mut self, key: String) -> Out {
        if !self.filtering() {
            return Out::ToggleSection(key);
        }
        if !self.search_collapsed.remove(&key) {
            self.search_collapsed.insert(key);
        }
        Out::None
    }

    /// Resolves a drop against the current sections: a section that is gone
    /// by now cancels it.
    fn reorder(&self, dragged: u64, before: Option<u64>) -> Out {
        if self.filtering() {
            return Out::None;
        }
        let ids: Vec<&SectionId> = self
            .sections
            .iter()
            .filter(|s| !s.is(SectionKind::Omnichannel))
            .map(|s| &s.id)
            .collect();
        let find = |key: u64| ids.iter().copied().find(|id| section_key(id) == key);
        let Some(id) = find(dragged) else {
            return Out::None;
        };
        let (anchor, after) = match before {
            Some(key) => match find(key) {
                Some(a) => (a, false),
                None => return Out::None,
            },
            None => match ids.last() {
                Some(a) => (*a, true),
                None => return Out::None,
            },
        };
        if anchor == id {
            return Out::None;
        }
        Out::Layout(LayoutEdit::MoveTo {
            id: id.clone(),
            anchor: anchor.clone(),
            after,
        })
    }

    /// Following crawl progress for the Threads header (`None`: not loading).
    pub fn set_thread_progress(&mut self, progress: Option<(usize, usize)>) {
        self.thread_progress = progress;
    }

    /// How often the sections were computed or patched.
    #[cfg(test)]
    pub(crate) fn computed(&self) -> u64 {
        self.sections_rev
    }

    #[cfg(test)]
    pub(crate) fn kept(&self) -> String {
        format!(
            "{:?} {:?} {:?}",
            self.kept_unread, self.kept_unread_first, self.kept_thread
        )
    }

    /// A room opened while unread is kept as unread until another room is
    /// opened: it stays in the Unread section, and in the unread block of a
    /// section that lists unread rooms first, so reading it does not move its
    /// row away. The same holds for the open thread in the Threads section.
    /// Call before [`Self::refresh`].
    pub fn track_active(
        &mut self,
        ws: &Workspace,
        active: Option<&str>,
        active_thread: Option<&str>,
        prefs: &UiPrefs,
    ) {
        self.track_thread(ws, active, active_thread, prefs.sidebar_threads);
        let layout = rustket_core::sidebar_layout::Layout::from_prefs(prefs);
        let needed = prefs.unread_on_top
            || layout
                .unread_first
                .iter()
                .any(|id| id != &SectionId::Builtin(SectionKind::Threads));
        let Some(rid) = active.filter(|_| needed) else {
            self.kept_unread = None;
            self.kept_unread_first = None;
            return;
        };
        if self.kept_unread.as_deref() == Some(rid)
            || self.kept_unread_first.as_deref() == Some(rid)
        {
            return;
        }
        // The sections are from before the room was opened (and maybe already
        // marked read).
        let listed = |pred: &dyn Fn(&Section, &RoomListItem) -> bool| {
            self.sections
                .iter()
                .any(|s| s.items.iter().any(|i| i.rid == rid && pred(s, i)))
        };
        let unread = listed(&|s, _| s.is(SectionKind::Unread))
            || ws.room(rid).is_some_and(room_list::room_is_unread);
        // A counter or dot without counting as unread (e.g. a mention in a room
        // with hidden unread status) keeps the row in an unread-first block
        // only, never moves it to the Unread section.
        let badged = !unread
            && listed(&|s, i| layout.is_unread_first(&s.id) && i.marked(prefs.indicator_scheme));
        self.kept_unread = unread.then(|| rid.to_owned());
        self.kept_unread_first = badged.then(|| rid.to_owned());
    }

    /// An open thread listed unread in the Threads section (or unread) stays listed,
    /// and in its unread block, until another thread or room opens; closing
    /// the panel while the room stays open keeps it.
    fn track_thread(
        &mut self,
        ws: &Workspace,
        room: Option<&str>,
        thread: Option<&str>,
        mode: rustket_core::config::ThreadsMode,
    ) {
        self.open_thread = room
            .zip(thread)
            .filter(|_| mode != rustket_core::config::ThreadsMode::Off)
            .map(|(r, t)| (r.to_owned(), t.to_owned()));
        let Some(rid) = room.filter(|_| mode != rustket_core::config::ThreadsMode::Off) else {
            self.kept_thread = None;
            return;
        };
        let Some(tmid) = thread else {
            if self.kept_thread.as_ref().is_some_and(|(r, _)| r != rid) {
                self.kept_thread = None;
            }
            return;
        };
        if self
            .kept_thread
            .as_ref()
            .is_some_and(|(r, t)| r == rid && t == tmid)
        {
            return;
        }
        // The sections are from before the thread was opened (and maybe
        // already marked read).
        // Only an unread row: a read one stays where it is (it is listed
        // anyway, followed or kept), and kept it would sort into the unread
        // block.
        let listed = self.sections.iter().any(|s| {
            s.threads
                .iter()
                .any(|t| t.tmid == tmid && t.unread.is_some())
        });
        let unread = ws
            .room(rid)
            .and_then(|e| e.sub.as_ref())
            .is_some_and(|s| room_list::thread_unread(s, tmid).is_some());
        self.kept_thread = (listed || unread).then(|| (rid.to_owned(), tmid.to_owned()));
    }

    /// Recomputes the sections when the workspace or the filter changed and asks
    /// the image service for the avatars of all rows.
    pub fn refresh(
        &mut self,
        ws: &Workspace,
        prefs: &UiPrefs,
        images: &Images,
        sid: &ServerId,
        server: &ServerUrl,
        prefetch: usize,
    ) {
        use rustket_core::Dirty;
        self.starred_tracked = ws.thread_index().pins_enabled();
        let mut opts = RoomListOptions::from_prefs(prefs, ws);
        opts.kept_unread.clone_from(&self.kept_unread);
        opts.kept_unread_first.clone_from(&self.kept_unread_first);
        opts.kept_thread.clone_from(&self.kept_thread);
        opts.open_thread.clone_from(&self.open_thread);
        let presence = ws.revision(Dirty::PRESENCE);
        let key = SectionsKey {
            filter: self.filter.clone(),
            rooms: ws.revision(Dirty::ROOMS),
            settings: ws.revision(Dirty::SETTINGS),
            drafts_me: ws.revision(Dirty::DRAFTS) ^ ws.revision(Dirty::ME).rotate_left(32),
            presence: if self.filter.trim().is_empty() {
                0
            } else {
                presence
            },
            threads: if ws.thread_index().indexing() {
                ws.revision(Dirty::THREAD_INDEX)
            } else {
                0
            },
            flags: ws.revision(Dirty::FLAGS),
            unsent: ws.rooms_with_unsent(),
            opts,
        };
        if self.computed_for.as_ref() == Some(&key) {
            if presence != self.presence_seen {
                self.presence_seen = presence;
                if self.patch_presence(ws) {
                    self.sections_rev = self.sections_rev.wrapping_add(1);
                }
            }
            return;
        }
        self.sections = room_list::compute(ws, &key.opts, &self.filter);
        self.computed_for = Some(key);
        self.presence_seen = presence;
        self.sections_rev = self.sections_rev.wrapping_add(1);
        // Prefetch the first rows' avatars (and the user's own); the rest are
        // requested when they are shown.
        if let Some(me) = ws.username() {
            images.want(crate::images::ImageRequest::new(
                sid.clone(),
                Images::avatar_url(
                    server,
                    &Avatar::User {
                        username: me.to_owned(),
                    },
                ),
            ));
        }
        for item in self
            .sections
            .iter()
            .flat_map(|s| s.items.iter())
            .take(prefetch)
        {
            images.want(crate::images::ImageRequest::new(
                sid.clone(),
                Images::avatar_url(server, &item.avatar),
            ));
        }
    }

    /// Re-reads the status of 1:1 DM partners (as `room_list` derives
    /// `dm_status`). Returns whether any changed.
    fn patch_presence(&mut self, ws: &Workspace) -> bool {
        let mut changed = false;
        for item in self.sections.iter_mut().flat_map(|s| s.items.iter_mut()) {
            if item.kind != RoomKind::Direct {
                continue;
            }
            let status = item
                .participants
                .first()
                .map(|u| ws.presence().status_by_username(u));
            if item.dm_status != status {
                item.dm_status = status;
                changed = true;
            }
        }
        changed
    }

    pub fn room_count(&self) -> usize {
        self.sections.iter().map(|s| s.items.len()).sum()
    }

    /// `status`: the status menu (avatar trigger and popover) for the header.
    pub fn view<'a>(
        &'a self,
        ctx: &SidebarCtx<'a>,
        status: Element<'a, super::status_menu::Message>,
    ) -> Element<'a, Message> {
        let header = self.header(status);
        let search = container(
            row![
                icon::sized(Icon::Search, 16.0).style(style::text_hint),
                text_input(&t!("sidebar.search"), &self.filter)
                    .id(SEARCH_INPUT_ID)
                    .on_input(Message::Filter)
                    .on_submit(Message::SubmitFilter)
                    .style(style::text_input_bare)
                    .size(TEXT_BODY)
                    .padding([6, 0]),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .padding([0.0, SPACE_2]),
        )
        .style(|theme: &iced::Theme| {
            let t = rustket_ui::theme::tokens(theme);
            container::Style {
                background: Some(t.surface_sunken.into()),
                border: iced::border::rounded(rustket_ui::theme::radius_md())
                    .width(1)
                    .color(t.border),
                ..container::Style::default()
            }
        })
        .padding([0.0, SPACE_1]);
        let search =
            rustket_ui::widget::focus_within(search).radius(rustket_ui::theme::radius_md());
        let queue = crate::omnichannel::sidebar::queue_group(ctx, &self.filter);
        let body: Element<'a, Message> = if self.sections.is_empty() && queue.is_none() {
            if self.filter.trim().is_empty() {
                empty_state(Icon::Inbox, t!("sidebar.no_rooms"), String::new())
            } else {
                empty_state(Icon::Search, t!("sidebar.no_results"), String::new())
            }
        } else {
            let mut omni = Column::new()
                .spacing(0)
                .padding([0.0, SPACE_2])
                .width(Length::Fill);
            // Omnichannel groups first (queue, in progress, on hold).
            let row = |item: &'a RoomListItem| -> Element<'a, Message> { self.row(item, ctx) };
            let omni_ctx = SidebarCtx {
                collapsed: self.collapsed(ctx.collapsed),
                ..*ctx
            };
            omni = crate::omnichannel::sidebar::push_groups(
                omni,
                queue,
                &self.sections,
                &omni_ctx,
                &self.filter,
                &row,
            );
            let ws = ctx.workspace;
            let revs = [
                rustket_core::Dirty::ROOMS,
                rustket_core::Dirty::SETTINGS,
                rustket_core::Dirty::ME,
                rustket_core::Dirty::DRAFTS,
                rustket_core::Dirty::TYPING,
            ]
            .map(|d| ws.revision(d));
            let window = self.window(ctx);
            let key = BodyKey {
                server: ctx.server_id.as_str(),
                sections: self.sections_rev,
                filter: &self.filter,
                collapsed: self.collapsed(ctx.collapsed),
                active: ctx.active_room,
                active_thread: ctx.active_thread,
                kept_enabled: ws.thread_index().kept_enabled(),
                thread_progress: self.thread_progress,
                section_prefs: &ctx.prefs.sidebar_section_prefs,
                density: ctx.prefs.density as u8,
                clock_24h: ctx.prefs.clock_24h,
                images: self.faces(ctx, window),
                window,
                workspace: revs,
                locale: crate::i18n::cache_tag(),
                day: chrono::Local::now().date_naive(),
                over_mac: crate::omnichannel::shared::get(ctx.server_id)
                    .is_some_and(|o| o.over_mac),
                theme: rustket_ui::theme::generation(),
            };
            let ctx = *ctx;
            let sections = lazy(key, move |_| self.sections_list(&ctx, window));
            scrollable(column![omni, sections].width(Length::Fill))
                .id(LIST_ID)
                .on_scroll(Message::Scrolled)
                .height(Length::Fill)
                .style(style::scrollable)
                .into()
        };
        let mut top = column![header, container(search).padding([0.0, SPACE_3])].spacing(SPACE_2);
        if ctx.prefs.sidebar_pinned_views {
            top = top.push(pinned_rows(ctx));
        }
        container(column![top, body].spacing(SPACE_2).height(Length::Fill))
            .id(crate::focus::SIDEBAR)
            .height(Length::Fill)
            .width(Length::Fill)
            .style(style::container_sidebar)
            .into()
    }

    /// Scrolls the list so that the row of `rid` is visible (after
    /// Alt+Up/Down opened it). Rooms of the omnichannel groups, and rows
    /// already in view, need no scroll.
    pub fn reveal<M: Send + 'static>(
        &self,
        rid: &str,
        prefs: &UiPrefs,
        collapsed: &BTreeSet<String>,
    ) -> iced::Task<M> {
        match self.reveal_offset(rid, prefs.density, collapsed) {
            Some(y) => iced::widget::operation::scroll_to(
                LIST_ID,
                scrollable::AbsoluteOffset { x: 0.0, y },
            ),
            None => iced::Task::none(),
        }
    }

    /// Scroll offset that shows the row of `rid`, if it is not in view.
    fn reveal_offset(
        &self,
        rid: &str,
        density: Density,
        collapsed: &BTreeSet<String>,
    ) -> Option<f32> {
        let row_h = row_height(density);
        let mut y = 0.0f32;
        let mut found = None;
        let mut total = 0.0f32;
        for (s, is_collapsed) in self.listed_with(collapsed) {
            total += HEADER_H;
            let n = if is_collapsed { 0 } else { s.len() };
            if found.is_none() {
                y += HEADER_H;
                // Room rows come first; thread rows never match.
                match s.items.iter().take(n).position(|i| i.rid == rid) {
                    Some(k) => found = Some(y + k as f32 * row_h),
                    None => y += n as f32 * row_h,
                }
            }
            total += n as f32 * row_h;
        }
        let row_top = found?;
        let (offset, height, content) = self.viewport.unwrap_or((0.0, DEFAULT_VIEWPORT_H, total));
        let above = (content - total).max(0.0);
        let top = above + row_top;
        if top >= offset && top + row_h <= offset + height {
            return None;
        }
        // Up: the row at the top; down: at the bottom.
        let to = if top < offset {
            top
        } else {
            top + row_h - height
        };
        Some(to.clamp(0.0, (content - height).max(0.0)))
    }

    fn header<'a>(
        &'a self,
        status: Element<'a, super::status_menu::Message>,
    ) -> Element<'a, Message> {
        let menu = status.map(Message::Status);
        container(
            row![
                container(menu).width(Length::Fill),
                icon_button(
                    Icon::Globe,
                    Some(Message::Directory),
                    t!("sidebar.directory")
                ),
                icon_button(Icon::SquarePen, Some(Message::Create), t!("sidebar.create")),
            ]
            .spacing(SPACE_1)
            .align_y(Alignment::Center),
        )
        .padding([SPACE_2, SPACE_2])
        .into()
    }

    /// The listed sections (not omnichannel) and whether each is collapsed.
    fn listed<'s>(
        &'s self,
        ctx: &'s SidebarCtx<'_>,
    ) -> impl Iterator<Item = (&'s Section, bool)> + 's {
        self.listed_with(ctx.collapsed)
    }

    /// `collapsed`: the persisted state (see [`Self::collapsed`]).
    fn listed_with<'s>(
        &'s self,
        collapsed: &'s BTreeSet<String>,
    ) -> impl Iterator<Item = (&'s Section, bool)> + 's {
        let collapsed = self.collapsed(collapsed);
        self.sections
            .iter()
            .filter(|s| !s.is(SectionKind::Omnichannel))
            .map(move |s| (s, collapsed.contains(s.id.collapse_key().as_ref())))
    }

    /// Slot range `[start, end)` of the list (a slot is a section header or a
    /// room row) that covers the viewport plus [`OVERSCAN_PX`]; only these
    /// are built, laid out, drawn and have their avatars requested.
    fn window(&self, ctx: &SidebarCtx<'_>) -> (usize, usize) {
        let row_h = row_height(ctx.prefs.density);
        let (mut slots, mut total) = (0usize, 0.0f32);
        for (s, collapsed) in self.listed(ctx) {
            let n = if collapsed { 0 } else { s.len() };
            slots += 1 + n;
            total += HEADER_H + n as f32 * row_h;
        }
        let (offset, height, content) = self.viewport.unwrap_or((0.0, DEFAULT_VIEWPORT_H, total));
        // The omnichannel groups are drawn above the list in the same scrollable.
        let above = (content - total).max(0.0);
        let top = (offset - above).clamp(0.0, (total - height).max(0.0));
        let (lo, hi) = (top - OVERSCAN_PX, top + height + OVERSCAN_PX);
        let (mut y, mut slot) = (0.0f32, 0usize);
        let (mut first, mut last) = (None, 0usize);
        for (s, collapsed) in self.listed(ctx) {
            if first.is_none() && y + HEADER_H > lo {
                first = Some(slot);
            }
            if y < hi {
                last = slot + 1;
            }
            y += HEADER_H;
            slot += 1;
            let n = if collapsed { 0 } else { s.len() };
            if n > 0 {
                let k0 = (((lo - y) / row_h).floor().max(0.0) as usize).min(n);
                let k1 = (((hi - y) / row_h).ceil().max(0.0) as usize).min(n);
                if first.is_none() && k0 < n {
                    first = Some(slot + k0);
                }
                if k1 > 0 {
                    last = slot + k1;
                }
            }
            y += n as f32 * row_h;
            slot += n;
        }
        let start = first.unwrap_or(0) / WINDOW_STEP * WINDOW_STEP;
        let end = (last.div_ceil(WINDOW_STEP) * WINDOW_STEP).min(slots);
        (start.min(end), end)
    }

    /// What the rows in `window` show of their faces: asked in every pass, so
    /// that the list is built again when one is due, and the faces count as shown.
    fn faces(&self, ctx: &SidebarCtx<'_>, (start, end): (usize, usize)) -> u64 {
        let mut h = DefaultHasher::new();
        let mut slot = 0usize;
        for (section, collapsed) in self.listed(ctx) {
            slot += 1;
            let n = if collapsed { 0 } else { section.len() };
            let rooms = section.items.iter().map(|i| &i.avatar);
            let faces = rooms.chain(section.threads.iter().map(|t| &t.avatar));
            let first = start.saturating_sub(slot).min(n);
            for avatar in faces.take(n.min(end.saturating_sub(slot))).skip(first) {
                let url = Images::avatar_url(ctx.server, avatar);
                ctx.images.face_state(&url).hash(&mut h);
            }
            slot += n;
        }
        h.finish()
    }

    /// The sections other than omnichannel, rows keyed by room (a room moving
    /// to the top keeps its widgets) and each row memoised on what it shows.
    /// Only the slots in `window` are built; spacers stand for the rest.
    fn sections_list(
        &self,
        ctx: &SidebarCtx<'_>,
        (start, end): (usize, usize),
    ) -> Element<'static, Message> {
        count_build(1, 0);
        let row_h = row_height(ctx.prefs.density);
        let (mut before, mut after) = (0.0f32, 0.0f32);
        let mut built: Vec<(u64, Element<'static, Message>)> = Vec::new();
        let mut slot = 0usize;
        let from_prefs;
        let layout = match &self.computed_for {
            Some(k) => &k.opts.layout,
            None => {
                from_prefs = Layout::from_prefs(ctx.prefs);
                &from_prefs
            }
        };
        let ids: Vec<&SectionId> = self.listed(ctx).map(|(s, _)| &s.id).collect();
        let filtering = self.filtering();
        // Drag handles of every header, built or not (same slot math).
        let mut handles = Vec::new();
        let mut y = 0.0f32;
        for (i, (section, collapsed)) in self.listed(ctx).enumerate() {
            if !filtering {
                handles.push((section_key(&section.id), y, HEADER_H));
            }
            y += HEADER_H
                + if collapsed {
                    0.0
                } else {
                    section.len() as f32 * row_h
                };
            if slot < start {
                before += HEADER_H;
            } else if slot >= end {
                after += HEADER_H;
            } else {
                let header = if ctx.prefs.indicator_scheme == IndicatorScheme::RocketChat {
                    self.header_rc(section, collapsed, layout, ctx)
                } else {
                    self.header_rustket(section, collapsed, layout)
                };
                let menu = self.header_menu_at(section, i, &ids, collapsed, layout, ctx.prefs);
                built.push((
                    section_key(&section.id),
                    context_menu(container(header).center_y(HEADER_H), menu),
                ));
            }
            slot += 1;
            if collapsed {
                continue;
            }
            let n = section.len();
            let lo = start.clamp(slot, slot + n) - slot;
            let hi = end.clamp(slot, slot + n) - slot;
            before += lo as f32 * row_h;
            after += (n - hi) as f32 * row_h;
            // Room rows, then thread rows (Favorites may have both).
            let rooms = section.items.len();
            for item in &section.items[lo.min(rooms)..hi.min(rooms)] {
                built.push((hash_of(&item.rid), self.row(item, ctx)));
            }
            for t in &section.threads[lo.max(rooms) - rooms..hi.max(rooms) - rooms] {
                built.push((hash_of(("thread", &t.tmid)), thread_row(t, ctx)));
            }
            slot += n;
        }
        let mut list = keyed_list::<u64, Message, _, _>()
            .spacing(0)
            .padding([0.0, SPACE_2])
            .width(Length::Fill)
            .push(hash_of("above"), iced::widget::space().height(before));
        for (key, el) in built {
            list = list.push(key, el);
        }
        let list = list.push(hash_of("below"), iced::widget::space().height(after));
        reorder_area(list, handles, |dragged, before| Message::Reorder {
            dragged,
            before,
        })
        .on_auto_scroll(Message::AutoScroll)
        .into()
    }

    /// "+N" thread rows left out of `section` by its limit, if any.
    fn hidden_threads(section: &Section, layout: &Layout) -> Option<Element<'static, Message>> {
        let limit = if section.is(SectionKind::Threads) {
            layout.threads_limit
        } else {
            rustket_core::sidebar_layout::MAX_STARRED_THREADS as u32
        };
        (section.threads_hidden > 0).then(|| hidden_status(section.threads_hidden, limit))
    }

    /// A section header under the Rocket.Chat scheme: no row count (search
    /// results show their number); a collapsed section with something unread
    /// shows the counter and a bold title; the Threads header shows the
    /// counter, then the loading progress (only while drawn expanded).
    fn header_rc(
        &self,
        section: &Section,
        collapsed: bool,
        layout: &Layout,
        ctx: &SidebarCtx<'_>,
    ) -> Element<'static, Message> {
        let unread = collapsed
            .then(|| collapsed_rc(section, ctx.workspace))
            .flatten();
        let emphasis = unread.is_some();
        let counter = unread.as_ref().map(collapsed_rc_status);
        let progress = section
            .is(SectionKind::Threads)
            .then_some(self.thread_progress)
            .flatten()
            .filter(|_| !collapsed)
            .map(progress_status);
        let unsent = collapsed
            .then(|| collapsed_unsent(&section.items))
            .flatten();
        let status = side_by_side(unsent, side_by_side(counter, progress))
            .or_else(|| Self::hidden_threads(section, layout));
        section_header_rc(
            section_title(section),
            collapsed,
            self.header_count(section, IndicatorScheme::RocketChat),
            section.id.flag().map(FlagColor::index),
            status,
            emphasis,
            Message::Toggle(section.id.clone()),
        )
    }

    /// A section header under the Rustket scheme.
    fn header_rustket(
        &self,
        section: &Section,
        collapsed: bool,
        layout: &Layout,
    ) -> Element<'static, Message> {
        // A collapsed section still shows that something in it is unread or
        // was not sent.
        let unread = collapsed
            .then(|| {
                side_by_side(
                    collapsed_unsent(&section.items),
                    collapsed_unread_status(section),
                )
            })
            .flatten();
        let status = if section.is(SectionKind::Threads) {
            // The progress shows only while the section is drawn expanded
            // (also when collapsed just for a search).
            self.thread_progress
                .filter(|_| !collapsed)
                .map(progress_status)
                .or(unread)
                .or_else(|| Self::hidden_threads(section, layout))
        } else {
            unread.or_else(|| Self::hidden_threads(section, layout))
        };
        section_header_full(
            section_title(section),
            collapsed,
            self.header_count(section, IndicatorScheme::Rustket),
            section.id.flag().map(FlagColor::index),
            status,
            Message::Toggle(section.id.clone()),
        )
    }

    /// The row count in `section`'s header: always under the Rustket scheme;
    /// under the Rocket.Chat one only for search results (the number of
    /// matches, also of a section collapsed during the search).
    fn header_count(&self, section: &Section, scheme: IndicatorScheme) -> Option<u32> {
        (scheme == IndicatorScheme::Rustket || self.filtering())
            .then(|| u32::try_from(section.len()).unwrap_or(u32::MAX))
    }

    /// Context menu of `section`, the `i`-th of the listed sections `ids`.
    fn header_menu_at(
        &self,
        section: &Section,
        i: usize,
        ids: &[&SectionId],
        collapsed: bool,
        layout: &Layout,
        prefs: &UiPrefs,
    ) -> Vec<MenuEntry<Message>> {
        header_menu(&HeaderMenu {
            section,
            prev: i.checked_sub(1).and_then(|j| ids.get(j).copied()),
            next: ids.get(i + 1).copied(),
            collapsed,
            filtering: self.filtering(),
            layout,
            prefs,
            starred_tracked: self.starred_tracked,
        })
    }

    fn row(&self, item: &RoomListItem, ctx: &SidebarCtx<'_>) -> Element<'static, Message> {
        let p = self.row_props(item, ctx);
        let menu = RoomMenu::of(item, ctx.workspace);
        let key = hash_of((
            row_key(&item.rid, &p),
            &menu,
            menu.flag
                .then(|| super::flag_menu::names_key(ctx.workspace.flags())),
            crate::i18n::cache_tag(),
            rustket_ui::theme::generation(),
        ));
        let entries = menu.entries(&item.rid, ctx.workspace);
        lazy(key, move |_| {
            count_build(0, 1);
            if entries.is_empty() {
                room_list_item(p.clone())
            } else {
                context_menu(room_list_item(p.clone()), entries.clone())
            }
        })
        .into()
    }

    fn row_props(&self, item: &RoomListItem, ctx: &SidebarCtx<'_>) -> RoomListItemProps<Message> {
        let src = ctx
            .images
            .avatar(ctx.server_id, ctx.server, &item.avatar, &item.display_name);
        let mut p = RoomListItemProps::new(
            src,
            item.display_name.clone(),
            Message::Open(item.rid.clone()),
        );
        p.density = match ctx.prefs.density {
            Density::Extended => rustket_ui::widget::Density::Extended,
            Density::Condensed => rustket_ui::widget::Density::Condensed,
        };
        p.subtitle = item
            .preview
            .as_ref()
            .map(preview_text)
            .or_else(|| crate::teams::sidebar_caption(ctx.workspace, &item.rid));
        p.time = item
            .last_activity
            .map(|ts| short_time(ts, chrono::Local::now(), ctx.prefs.clock_24h));
        match ctx.prefs.indicator_scheme {
            IndicatorScheme::Rustket => set_row_badge(&mut p, &item.badge),
            IndicatorScheme::RocketChat => set_row_badge_rc(&mut p, &item.rc),
        }
        p.is_muted = item.muted;
        p.is_selected = ctx.active_room == Some(item.rid.as_str());
        p.presence = item.dm_status.map(presence);
        p.icon = Some(room_icon(item.kind));
        p.flag = item
            .flag
            .map(|c| super::flag_menu::mark(ctx.workspace.flags(), c));
        p.unsent = item.has_unsent.then(|| {
            if item.unsent_in_thread {
                t!("room_timeline.not_sent_in_thread")
            } else {
                t!("room_timeline.not_sent")
            }
            .into_owned()
        });
        crate::omnichannel::sidebar::decorate(&mut p, item, ctx);
        if let Some(label) = ctx.workspace.typing_label(&item.rid, None, ctx.now) {
            p.typing = true;
            p.typing_label = typing_text(&label);
        }
        p
    }
}

/// What a room row's context menu offers (hashed into the row's key).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RoomMenu {
    /// "Add to Favorites" (`Some(false)`) or "Remove from Favorites".
    favorite: Option<bool>,
    /// The flag block, with the current color.
    flag: bool,
    current: Option<FlagColor>,
}

impl RoomMenu {
    /// Omnichannel rows keep their own actions (the room's header).
    fn of(item: &RoomListItem, ws: &Workspace) -> Self {
        if item.kind == RoomKind::Omnichannel {
            return Self {
                favorite: None,
                flag: false,
                current: None,
            };
        }
        let favorite = crate::room::panel::common::room_action_allowed(
            ws,
            &item.rid,
            crate::room::panel::common::RoomAction::Favorite(!item.favorite),
        )
        .then_some(item.favorite);
        Self {
            favorite,
            flag: super::flag_menu::can_flag_room(ws, &item.rid),
            current: item.flag,
        }
    }

    /// Favorites, then the flag block.
    fn entries(&self, rid: &str, ws: &Workspace) -> Vec<MenuEntry<Message>> {
        let act = |act: RoomAct| Message::RoomAct {
            rid: rid.to_owned(),
            act,
        };
        let mut v: Vec<MenuEntry<Message>> = Vec::new();
        if let Some(fav) = self.favorite {
            use crate::room::panel::common::RoomActionView as _;
            let a = crate::room::panel::common::RoomAction::Favorite(!fav);
            v.push(
                MenuItem::new(a.label(), act(RoomAct::Favorite(!fav)))
                    .icon(a.icon())
                    .into(),
            );
        }
        if self.flag {
            if !v.is_empty() {
                v.push(MenuEntry::Separator);
            }
            v.extend(super::flag_menu::entries(ws.flags(), self.current, |c| {
                act(RoomAct::Flag(c))
            }));
        }
        v
    }
}

/// "Loading followed threads… n/m" as a spinner and "n/m", the full text in
/// a tooltip.
fn progress_status((done, total): (usize, usize)) -> Element<'static, Message> {
    let full = t!(
        "sidebar.threads_loading_progress",
        done = done,
        total = total
    )
    .into_owned();
    let content = row![
        spinner(10.0),
        rustket_ui::widget::text(format!("{done}/{total}"))
            .size(rustket_ui::theme::TEXT_MICRO + 1.0)
            .style(style::text_hint),
    ]
    .spacing(SPACE_1)
    .align_y(Alignment::Center);
    tooltip(content, full, TooltipPosition::Bottom)
}

/// Two optional statuses of a section header next to each other.
pub(crate) fn side_by_side<'a>(
    a: Option<Element<'a, Message>>,
    b: Option<Element<'a, Message>>,
) -> Option<Element<'a, Message>> {
    match (a, b) {
        (Some(a), Some(b)) => Some(
            row![a, b]
                .spacing(SPACE_1)
                .align_y(Alignment::Center)
                .into(),
        ),
        (a, b) => a.or(b),
    }
}

/// The mark of a collapsed section whose rooms `items` hold messages that
/// were not sent, with the number of those rooms as its hover text.
pub(crate) fn collapsed_unsent<'i, 'a>(
    items: impl IntoIterator<Item = &'i RoomListItem>,
) -> Option<Element<'a, Message>> {
    let count = items.into_iter().filter(|i| i.has_unsent).count();
    (count > 0).then(|| {
        rustket_ui::widget::unsent_mark(
            t!("sidebar.not_sent_collapsed", count = count).into_owned(),
        )
    })
}

/// A dot for the counted unread rows of a collapsed section (the strongest
/// kind), their number in a tooltip.
fn collapsed_unread_status(section: &Section) -> Option<Element<'static, Message>> {
    collapsed_unread_dot(
        section
            .items
            .iter()
            .map(room_badge_kind)
            .chain(section.threads.iter().map(thread_badge_kind)),
    )
}

/// The status of a collapsed section whose rows show badge kinds `kinds`:
/// the [`collapsed_unread`] dot with the "Unread: N" tooltip.
pub(crate) fn collapsed_unread_dot(
    kinds: impl IntoIterator<Item = Option<BadgeKind>>,
) -> Option<Element<'static, Message>> {
    let (kind, count) = collapsed_unread(kinds)?;
    let full = t!("sidebar.unread_collapsed", count = count).into_owned();
    Some(tooltip(
        rustket_ui::widget::dot(kind, 8.0),
        full,
        TooltipPosition::Bottom,
    ))
}

/// What a collapsed section with rows of badge kinds `kinds` shows
/// (`room_list::collapsed_unread`): the dot of the strongest counted row and
/// the number of counted rows.
pub(crate) fn collapsed_unread(
    kinds: impl IntoIterator<Item = Option<BadgeKind>>,
) -> Option<(BadgeKind, usize)> {
    room_list::collapsed_unread(kinds.into_iter().map(|k| k.map(core_kind)))
        .map(|(k, n)| (widget_kind(k), n))
}

/// The Rocket.Chat counter of collapsed `section` (`rc_collapsed`): its room
/// rows, and each unread thread row as one unread thread (a thread mention
/// when its dot is red). A thread of a room listed in the section is already
/// in that room's `tunread`. `None` when nothing counts.
pub(crate) fn collapsed_rc(section: &Section, ws: &Workspace) -> Option<RcBadge> {
    let threads = section
        .threads
        .iter()
        .filter(|t| !section.items.iter().any(|i| i.rid == t.rid))
        .filter_map(|t| {
            thread_kind_in(ws, t, IndicatorScheme::RocketChat)
                .map(|k| UnreadInfo::thread(core_kind(k)))
        });
    indicators::rc_collapsed(section.items.iter().map(|i| i.rc.info).chain(threads))
}

/// The status of a collapsed section under the Rocket.Chat scheme: the full
/// counter in the sidebar palette, the itemised text in a tooltip.
pub(crate) fn collapsed_rc_status(b: &RcBadge) -> Element<'static, Message> {
    tooltip(
        badge_in(
            b.count,
            widget_kind(b.variant),
            BadgePlace::Sidebar,
            BadgeCap::None,
        ),
        rc_unread_title(&b.title),
        TooltipPosition::Bottom,
    )
}

/// Rocket.Chat's itemised badge text (`getUnreadTitle`) in the current
/// locale: "3 mentions, 2 unread threaded messages, 1 unread message".
pub(crate) fn rc_unread_title(t: &UnreadTitle) -> String {
    rc_unread_title_in(t, &rust_i18n::locale())
}

/// [`rc_unread_title`] in `locale`.
pub(crate) fn rc_unread_title_in(t: &UnreadTitle, locale: &str) -> String {
    let sep = t!("sidebar.rc_title_separator", locale = locale);
    [
        ("sidebar.rc_mentions", t.mentions),
        ("sidebar.rc_threads", t.threads),
        ("sidebar.rc_group", t.group_mentions),
        ("sidebar.rc_unread", t.rest),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(key, n)| {
        let form = crate::room::render::plural_for(locale, n);
        t!(format!("{key}_{form}"), locale = locale, count = n).into_owned()
    })
    .collect::<Vec<_>>()
    .join(&sep)
}

/// One pinned row: icon, label, the badge (counter or dot) and its
/// tooltip with the shortcut; highlighted while its view is open.
pub(crate) fn pinned_row<'a, M: Clone + 'a>(
    icon_: Icon,
    label: String,
    shortcut: Option<String>,
    badge: Option<(u64, BadgeKind)>,
    selected: bool,
    on: M,
) -> Element<'a, M> {
    pinned_row_in(icon_, label, shortcut, badge, BadgeCap::At99, selected, on)
}

/// [`pinned_row`] with the counter printed under `cap`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn pinned_row_in<'a, M: Clone + 'a>(
    icon_: Icon,
    label: String,
    shortcut: Option<String>,
    badge: Option<(u64, BadgeKind)>,
    cap: BadgeCap,
    selected: bool,
    on: M,
) -> Element<'a, M> {
    let mut r = row![
        icon::sized(icon_, 16.0).style(style::text_secondary),
        rustket_ui::widget::text(label.clone())
            .size(TEXT_BODY)
            .width(Length::Fill),
    ]
    .spacing(SPACE_2)
    .align_y(Alignment::Center);
    match badge {
        Some((n, kind)) if n > 0 && cap == BadgeCap::At99 => {
            r = r.push(rustket_ui::widget::badge(count_u32(n), kind));
        }
        Some((n, kind)) if n > 0 => r = r.push(badge_in(n, kind, BadgePlace::Sidebar, cap)),
        Some((_, kind)) => r = r.push(rustket_ui::widget::dot(kind, 8.0)),
        None => {}
    }
    let b = iced::widget::button(r)
        .width(Length::Fill)
        .padding([6.0, SPACE_2])
        .style(style::button_list_item(selected))
        .on_press(on);
    match shortcut {
        Some(k) => tooltip(b, format!("{label} ({k})"), TooltipPosition::Right),
        None => b.into(),
    }
}

/// The badge of the All unreads row: a counter of the rooms it lists.
pub(crate) fn unreads_badge(unread_rooms: u64) -> Option<(u64, BadgeKind)> {
    (unread_rooms > 0).then_some((unread_rooms, BadgeKind::Unread))
}

/// The badge of the Activity row: red counter of direct mentions, else an
/// orange one of group mentions, else a quiet dot for unread threads.
pub(crate) fn activity_badge(c: &rustket_core::inbox::InboxCounts) -> Option<(u64, BadgeKind)> {
    if c.mentions > 0 {
        Some((c.mentions, BadgeKind::Mention))
    } else if c.group_mentions > 0 {
        Some((c.group_mentions, BadgeKind::GroupMention))
    } else if c.threads > 0 {
        Some((0, BadgeKind::Thread))
    } else {
        None
    }
}

/// The Activity row under the Rocket.Chat scheme: one counter of `total`
/// (`inbox::rc_activity_total`: unread threads and main-timeline mentions),
/// coloured by Rocket.Chat's order on `c` (mentions, then threads, then
/// group mentions).
pub(crate) fn activity_badge_rc(
    c: &rustket_core::inbox::InboxCounts,
    total: u64,
) -> Option<(u64, BadgeKind)> {
    let n = total;
    (n > 0).then(|| {
        let v = indicators::rc_variant(c.mentions, c.threads, c.group_mentions);
        (n, widget_kind(v))
    })
}

/// The badge of the Later row: a red counter of overdue reminders.
pub(crate) fn later_badge(overdue: usize) -> Option<(u64, BadgeKind)> {
    (overdue > 0).then_some((overdue as u64, BadgeKind::Mention))
}

/// The badge of the Drafts & scheduled row: a red counter of scheduled
/// messages not sent on time, else a quiet one of the scheduled messages.
pub(crate) fn drafts_badge(scheduled: usize, missed: usize) -> Option<(u64, BadgeKind)> {
    if missed > 0 {
        Some((missed as u64, BadgeKind::Mention))
    } else {
        (scheduled > 0).then_some((scheduled as u64, BadgeKind::Muted))
    }
}

/// The Drafts & scheduled row under the Rocket.Chat scheme: missed sends
/// in red, else the scheduled messages in grey.
pub(crate) fn drafts_badge_rc(scheduled: usize, missed: usize) -> Option<(u64, BadgeKind)> {
    drafts_badge(scheduled, missed).map(|(n, k)| match k {
        BadgeKind::Muted => (n, BadgeKind::Unread),
        k => (n, k),
    })
}

/// The badges of the pinned All unreads, Activity, Later and Drafts rows
/// under `scheme`, and their cap. `rc_activity` is
/// `inbox::rc_activity_total`, used under Rocket.Chat only.
pub(crate) fn pinned_badges(
    scheme: IndicatorScheme,
    c: &rustket_core::inbox::InboxCounts,
    rc_activity: impl FnOnce() -> u64,
    overdue: usize,
    scheduled: usize,
    missed: usize,
) -> ([Option<(u64, BadgeKind)>; 4], BadgeCap) {
    match scheme {
        IndicatorScheme::Rustket => (
            [
                unreads_badge(c.unread_rooms),
                activity_badge(c),
                later_badge(overdue),
                drafts_badge(scheduled, missed),
            ],
            BadgeCap::At99,
        ),
        IndicatorScheme::RocketChat => (
            [
                unreads_badge(c.unread_rooms),
                activity_badge_rc(c, rc_activity()),
                later_badge(overdue),
                drafts_badge_rc(scheduled, missed),
            ],
            BadgeCap::None,
        ),
    }
}

/// The rows pinned under the search (`UiPrefs::sidebar_pinned_views`).
fn pinned_rows<'a>(ctx: &SidebarCtx<'a>) -> Element<'a, Message> {
    use crate::inbox::InboxKind;
    use crate::keymap::{Shortcut, chord_of};
    let c = rustket_core::inbox::counts(ctx.workspace);
    let open = ctx.inbox_open;
    let overdue = ctx
        .workspace
        .overdue_reminders(chrono::Utc::now().timestamp_millis());
    let queue = ctx.workspace.scheduled();
    let ([unreads_b, activity_b, later_b, drafts_b], cap) = pinned_badges(
        ctx.prefs.indicator_scheme,
        &c,
        || rustket_core::inbox::rc_activity_total(ctx.workspace),
        overdue,
        queue.len(),
        queue.missed().len(),
    );
    let pinned_row = |icon_, label, shortcut, badge, selected, on| {
        pinned_row_in(icon_, label, shortcut, badge, cap, selected, on)
    };
    let unreads = pinned_row(
        Icon::Inbox,
        t!("inbox.all_unreads").into_owned(),
        chord_of(Shortcut::AllUnreads),
        unreads_b,
        matches!(open, Some(InboxKind::Unreads | InboxKind::CatchUp)),
        Message::Inbox(InboxKind::Unreads),
    );
    let activity = pinned_row(
        Icon::AtSign,
        t!("inbox.activity").into_owned(),
        chord_of(Shortcut::Activity),
        activity_b,
        open == Some(InboxKind::Activity),
        Message::Inbox(InboxKind::Activity),
    );
    let later = pinned_row(
        Icon::BookmarkCheck,
        t!("later.title").into_owned(),
        chord_of(Shortcut::Later),
        later_b,
        ctx.later_open,
        Message::Later,
    );
    let drafts = pinned_row(
        Icon::NotebookPen,
        t!("scheduled.title").into_owned(),
        chord_of(Shortcut::Drafts),
        drafts_b,
        ctx.drafts_open,
        Message::Drafts,
    );
    let search = pinned_row(
        Icon::TextSearch,
        t!("search.title").into_owned(),
        chord_of(Shortcut::Search),
        None,
        ctx.search_open,
        Message::Search,
    );
    column![unreads, activity, later, drafts, search]
        .spacing(0)
        .padding([0.0, SPACE_2])
        .into()
}

/// The colour of a core badge kind (one to one).
pub(crate) fn widget_kind(v: BadgeVariant) -> BadgeKind {
    match v {
        BadgeVariant::Mention => BadgeKind::Mention,
        BadgeVariant::GroupMention => BadgeKind::GroupMention,
        BadgeVariant::Unread => BadgeKind::Unread,
        BadgeVariant::Thread => BadgeKind::Thread,
        BadgeVariant::Muted => BadgeKind::Muted,
    }
}

/// The core kind of a badge colour (the inverse of [`widget_kind`]).
pub(crate) fn core_kind(k: BadgeKind) -> BadgeVariant {
    match k {
        BadgeKind::Mention => BadgeVariant::Mention,
        BadgeKind::GroupMention => BadgeVariant::GroupMention,
        BadgeKind::Unread => BadgeVariant::Unread,
        BadgeKind::Thread => BadgeVariant::Thread,
        BadgeKind::Muted => BadgeVariant::Muted,
    }
}

/// Fills the badge fields of a room row's props from the room's badge: the
/// core kind, the counter (0: a dot) and the bold name (`highlighted`).
pub(crate) fn set_row_badge<M>(p: &mut RoomListItemProps<M>, badge: &room_list::Badge) {
    p.badge = badge_kind(badge);
    p.count = count_u32(badge.count);
    p.bold = badge.highlighted;
}

/// Fills the badge fields of a room row's props from its Rocket.Chat badge:
/// the variant with the full counter (never a dot), the highlighted name
/// (`highlighted`) and the itemised tooltip.
pub(crate) fn set_row_badge_rc<M>(p: &mut RoomListItemProps<M>, rc: &RcBadge) {
    p.badge = rc.kind().map(widget_kind);
    p.count = count_u32(rc.count);
    p.cap = BadgeCap::None;
    p.bold = rc.highlighted;
    p.badge_tip = (rc.count > 0).then(|| rc_unread_title(&rc.title));
}

/// The badge kind of a room row (the same as [`RoomListItemProps::badge_kind`]).
fn room_badge_kind(item: &RoomListItem) -> Option<BadgeKind> {
    badge_kind(&item.badge)
}

/// The badge kind of a room with badge `b`, as its sidebar row shows it.
pub(crate) fn badge_kind(b: &room_list::Badge) -> Option<BadgeKind> {
    b.kind().map(widget_kind)
}

/// The dot of a thread row (`room_list::thread_unread`).
pub(crate) fn thread_badge_kind(t: &ThreadListItem) -> Option<BadgeKind> {
    thread_unread_kind(t.unread)
}

/// The dot kind of a thread row with unread state `unread`
/// (`room_list::thread_unread`).
pub(crate) fn thread_unread_kind(unread: Option<BadgeVariant>) -> Option<BadgeKind> {
    unread.map(widget_kind)
}

/// The dot of thread row `t` under `scheme`. Whether it shows is the row's
/// own state in both schemes; under Rocket.Chat its colour follows the
/// subscription (`rc_thread_kind`: a thread mention red, an @all orange,
/// else blue), blue when the subscription no longer lists the thread.
pub(crate) fn thread_kind_in(
    ws: &Workspace,
    t: &ThreadListItem,
    scheme: IndicatorScheme,
) -> Option<BadgeKind> {
    match scheme {
        IndicatorScheme::Rustket => thread_badge_kind(t),
        IndicatorScheme::RocketChat => t.unread.map(|_| {
            let v = ws
                .subscription(&t.rid)
                .and_then(|s| indicators::rc_thread_kind(s, &t.tmid))
                .unwrap_or(BadgeVariant::Thread);
            widget_kind(v)
        }),
    }
}

/// "+N": thread rows left out by the limit, explained in a tooltip.
fn hidden_status(hidden: usize, limit: u32) -> Element<'static, Message> {
    let full = t!("sidebar.threads_hidden_tip", count = hidden, limit = limit).into_owned();
    let content =
        rustket_ui::widget::text(t!("sidebar.threads_hidden", count = hidden).into_owned())
            .size(rustket_ui::theme::TEXT_MICRO + 1.0)
            .style(style::text_hint);
    tooltip(content, full, TooltipPosition::Bottom)
}

/// "20", or "Unlimited" for 0 (a thread limit).
pub fn threads_limit_label(n: u32) -> String {
    if n == 0 {
        t!("sidebar.threads_limit_none").into_owned()
    } else {
        n.to_string()
    }
}

/// A row of the Threads section: the parent's text (its author's avatar),
/// the room and replies, the last reply's time; a dot while unread. Opens
/// the thread; the context menu reads it, keeps it or unfollows it.
fn thread_row(t: &ThreadListItem, ctx: &SidebarCtx<'_>) -> Element<'static, Message> {
    let p = thread_row_props(t, ctx);
    let kept_enabled = ctx.workspace.thread_index().kept_enabled();
    let star_enabled = can_star_thread(ctx.workspace, &t.rid);
    let flags = super::flag_menu::can_flag_thread(ctx.workspace, &t.rid, &t.tmid)
        .then(|| ctx.workspace.flags());
    let key = hash_of((
        "thread",
        row_key(&t.tmid, &p),
        (
            t.kept,
            t.starred,
            t.flag,
            t.unread.is_some(),
            t.following,
            std::mem::discriminant(&t.title),
        ),
        (kept_enabled, star_enabled),
        flags.map(super::flag_menu::names_key),
        crate::i18n::cache_tag(),
        rustket_ui::theme::generation(),
    ));
    let entries = thread_menu(t, kept_enabled, star_enabled, flags);
    lazy(key, move |_| {
        count_build(0, 1);
        context_menu(room_list_item(p.clone()), entries.clone())
    })
    .into()
}

/// The title a list shows of a thread: never blank.
pub(crate) fn thread_title_text(t: &ThreadListItem) -> String {
    match (t.title.text(), t.title.i18n_key()) {
        // As the thread's own panel names one whose parent says nothing.
        (Some(s), _) if s.trim().is_empty() => t!("room_panel.thread").into_owned(),
        (Some(s), _) => s.to_owned(),
        (None, Some(k)) => t!(k).into_owned(),
        (None, None) => String::new(),
    }
}

fn thread_row_props(t: &ThreadListItem, ctx: &SidebarCtx<'_>) -> RoomListItemProps<Message> {
    let name = t.author.as_deref().unwrap_or(&t.room_name);
    let src = ctx
        .images
        .avatar(ctx.server_id, ctx.server, &t.avatar, name);
    let title = thread_title_text(t);
    let condensed = ctx.prefs.density == Density::Condensed;
    // Condensed rows have no subtitle: the room goes into the title.
    let title = if condensed {
        t!("sidebar.thread_in_room", room = t.room_name, title = title).into_owned()
    } else {
        title
    };
    let mut p = RoomListItemProps::new(
        src,
        title,
        Message::OpenThread {
            rid: t.rid.clone(),
            tmid: t.tmid.clone(),
        },
    );
    p.density = if condensed {
        rustket_ui::widget::Density::Condensed
    } else {
        rustket_ui::widget::Density::Extended
    };
    p.title_is_prose = true;
    p.subtitle = Some(if t.tcount > 0 {
        let replies = t!("sidebar.thread_replies", count = t.tcount).into_owned();
        t!(
            "sidebar.thread_subtitle",
            room = t.room_name,
            replies = replies
        )
        .into_owned()
    } else {
        t.room_name.clone()
    });
    p.time = t
        .tlm
        .map(|ts| short_time(ts, chrono::Local::now(), ctx.prefs.clock_24h));
    p.icon = Some(Icon::MessageCircle);
    p.flag = t
        .flag
        .map(|c| super::flag_menu::mark(ctx.workspace.flags(), c));
    p.badge = thread_kind_in(ctx.workspace, t, ctx.prefs.indicator_scheme);
    p.bold = p.badge.is_some();
    p.is_selected = ctx.active_thread == Some(t.tmid.as_str());
    if let Some(label) = ctx.workspace.typing_label(&t.rid, Some(&t.tmid), ctx.now) {
        p.typing = true;
        p.typing_label = typing_text(&label);
    }
    p
}

/// Thread rows of `rid` offer "Add thread to Favorites": starred threads are
/// tracked and the user may star messages there.
fn can_star_thread(ws: &Workspace, rid: &str) -> bool {
    ws.thread_index().pins_enabled() && rustket_core::permissions::can_star(ws, rid)
}

/// Open the room, mark read, star, keep, unfollow; then the flag block
/// (`flags`: the thread can carry a flag).
fn thread_menu(
    t: &ThreadListItem,
    kept_enabled: bool,
    star_enabled: bool,
    flags: Option<&rustket_core::flags::Flags>,
) -> Vec<MenuEntry<Message>> {
    let act = |act: ThreadAct| Message::ThreadAct {
        rid: t.rid.clone(),
        tmid: t.tmid.clone(),
        act,
    };
    let loaded = t.is_loaded() && t.title != room_list::ThreadTitle::Removed;
    let mut entries: Vec<MenuEntry<Message>> = vec![
        MenuItem::new(t!("sidebar.thread_open_room"), act(ThreadAct::OpenRoom))
            .icon(room_icon(t.room_kind))
            .into(),
    ];
    if t.unread.is_some() {
        // `chat.readThread` fails for a parent that is not found: only
        // reading the whole room (with its threads) clears the row.
        let (label, a) = if t.title == room_list::ThreadTitle::Unavailable {
            (t!("sidebar.thread_mark_room_read"), ThreadAct::MarkRoomRead)
        } else {
            (t!("sidebar.thread_mark_read"), ThreadAct::MarkRead)
        };
        entries.push(MenuItem::new(label, act(a)).icon(Icon::CheckCheck).into());
    }
    if star_enabled && t.starred {
        entries.push(
            MenuItem::new(t!("sidebar.unstar_thread"), act(ThreadAct::Unstar))
                .icon(Icon::StarOff)
                .into(),
        );
    } else if star_enabled && loaded && t.tcount > 0 {
        entries.push(
            MenuItem::new(t!("sidebar.star_thread"), act(ThreadAct::Star))
                .icon(Icon::Star)
                .into(),
        );
    }
    if t.kept {
        entries.push(
            MenuItem::new(t!("sidebar.unkeep_thread"), act(ThreadAct::Unkeep))
                .icon(Icon::BookmarkX)
                .into(),
        );
    } else if kept_enabled && loaded {
        entries.push(
            MenuItem::new(t!("sidebar.keep_thread"), act(ThreadAct::Keep))
                .icon(Icon::Bookmark)
                .into(),
        );
    }
    // A parent dropped for its weight shows as unavailable and can still
    // be unfollowed (`following` comes from what it was).
    if t.following && (loaded || t.title == room_list::ThreadTitle::Unavailable) {
        entries.push(
            MenuItem::new(t!("room_timeline.act_unfollow"), act(ThreadAct::Unfollow))
                .icon(Icon::BellOff)
                .into(),
        );
    }
    if let Some(flags) = flags {
        entries.push(MenuEntry::Separator);
        entries.extend(super::flag_menu::entries(flags, t.flag, |c| {
            act(ThreadAct::Flag(c))
        }));
    }
    entries
}

/// What a section header's context menu is built from.
struct HeaderMenu<'a> {
    section: &'a Section,
    /// The visible sections above and below (anchors of Move up/down).
    prev: Option<&'a SectionId>,
    next: Option<&'a SectionId>,
    collapsed: bool,
    /// Sections are search results: no moving.
    filtering: bool,
    layout: &'a Layout,
    prefs: &'a UiPrefs,
    /// Favorites lists starred threads: offer scanning for them again.
    starred_tracked: bool,
}

pub(crate) fn sort_label(sort: SidebarSort, threads: bool) -> String {
    let label = match (sort, threads) {
        (SidebarSort::Activity, false) => t!("sidebar.sort_newest"),
        (SidebarSort::ActivityAsc, false) => t!("sidebar.sort_oldest"),
        (SidebarSort::Alphabetical, false) => t!("sidebar.sort_alpha"),
        (SidebarSort::Activity, true) => t!("sidebar.sort_reply_newest"),
        (SidebarSort::ActivityAsc, true) => t!("sidebar.sort_reply_oldest"),
        (SidebarSort::Alphabetical, true) => t!("sidebar.sort_by_room"),
    };
    label.into_owned()
}

/// Move up/down, sort, unread first; the Threads mode, Refresh and Hide;
/// Hide for Unread, Refresh for Favorites with starred threads, Rename for
/// flags, Ungroup for groups; collapse and the settings.
fn header_menu(m: &HeaderMenu<'_>) -> Vec<MenuEntry<Message>> {
    let id = &m.section.id;
    let edit = |e: LayoutEdit| Message::Header(HeaderAct::Layout(e));
    let threads = m.section.is(SectionKind::Threads);
    let unread = m.section.is(SectionKind::Unread);
    let move_to = |anchor: Option<&SectionId>, after: bool| {
        let item = edit(LayoutEdit::MoveTo {
            id: id.clone(),
            anchor: anchor.unwrap_or(id).clone(),
            after,
        });
        (item, anchor.is_none() || m.filtering)
    };
    let (up, up_off) = move_to(m.prev, false);
    let (down, down_off) = move_to(m.next, true);
    let mut entries: Vec<MenuEntry<Message>> = vec![
        MenuItem::new(t!("sidebar.menu_move_up"), up)
            .icon(Icon::ArrowUp)
            .disabled(up_off)
            .into(),
        MenuItem::new(t!("sidebar.menu_move_down"), down)
            .icon(Icon::ArrowDown)
            .disabled(down_off)
            .into(),
        MenuEntry::Separator,
        MenuEntry::Header(t!("sidebar.menu_sort").into_owned()),
    ];
    let current = m.layout.sort_of(id);
    for sort in [
        SidebarSort::Activity,
        SidebarSort::ActivityAsc,
        SidebarSort::Alphabetical,
    ] {
        entries.push(
            MenuItem::new(
                sort_label(sort, threads),
                edit(LayoutEdit::SetSort {
                    id: id.clone(),
                    sort: Some(sort),
                }),
            )
            .checked(sort == current)
            .into(),
        );
    }
    let overridden = m
        .prefs
        .sidebar_section_prefs
        .get(&id.as_config_str())
        .is_some_and(|p| p.sort.is_some());
    if overridden {
        let default = sort_label(m.layout.default_sort, threads);
        entries.push(
            MenuItem::new(
                t!("sidebar.sort_default", sort = default),
                edit(LayoutEdit::SetSort {
                    id: id.clone(),
                    sort: None,
                }),
            )
            .checked(false)
            .into(),
        );
    }
    if !unread {
        let on = !m.layout.is_unread_first(id);
        // Back to `None` when that is the default (on for Threads only).
        entries.push(
            MenuItem::new(
                t!("sidebar.menu_unread_first"),
                edit(LayoutEdit::SetUnreadFirst {
                    id: id.clone(),
                    on: (on != threads).then_some(on),
                }),
            )
            .checked(!on)
            .into(),
        );
    }
    entries.push(MenuEntry::Separator);
    if threads {
        entries.push(MenuEntry::Header(t!("sidebar.menu_show").into_owned()));
        for (mode, label) in [
            (ThreadsMode::Unread, t!("sidebar.threads_unread")),
            (ThreadsMode::UnreadKept, t!("sidebar.threads_unread_kept")),
            (ThreadsMode::Following, t!("sidebar.threads_following")),
        ] {
            entries.push(
                MenuItem::new(label, edit(LayoutEdit::SetThreadsMode(mode)))
                    .checked(m.layout.threads == mode)
                    .into(),
            );
        }
        entries.push(MenuEntry::Header(
            t!("sidebar.menu_show_at_most").into_owned(),
        ));
        let limit = m.layout.threads_limit;
        for n in rustket_core::sidebar_layout::threads_limit_choices(limit) {
            entries.push(
                MenuItem::new(threads_limit_label(n), edit(LayoutEdit::SetThreadsLimit(n)))
                    .checked(n == limit)
                    .into(),
            );
        }
        entries.extend([
            MenuEntry::Separator,
            MenuItem::new(
                t!("sidebar.menu_refresh"),
                Message::Header(HeaderAct::Refresh),
            )
            .icon(Icon::RefreshCw)
            .into(),
            MenuItem::new(
                t!("sidebar.menu_hide_threads"),
                edit(LayoutEdit::SetThreadsMode(ThreadsMode::Off)),
            )
            .icon(Icon::EyeOff)
            .into(),
            MenuEntry::Separator,
        ]);
    } else if unread {
        entries.extend([
            MenuItem::new(
                t!("sidebar.menu_catch_up"),
                Message::Header(HeaderAct::CatchUp),
            )
            .icon(Icon::ListChecks)
            .into(),
            MenuItem::new(
                t!("sidebar.menu_hide_unread"),
                edit(LayoutEdit::SetUnreadOnTop(false)),
            )
            .icon(Icon::EyeOff)
            .into(),
            MenuEntry::Separator,
        ]);
    } else if m.starred_tracked && m.section.is(SectionKind::Favorites) {
        entries.extend([
            MenuItem::new(
                t!("sidebar.menu_refresh_starred"),
                Message::Header(HeaderAct::RefreshStarred),
            )
            .icon(Icon::RefreshCw)
            .into(),
            MenuEntry::Separator,
        ]);
    } else if let Some(c) = id.flag() {
        entries.extend([
            MenuItem::new(
                t!("sidebar.menu_rename_flag"),
                Message::Header(HeaderAct::RenameFlag(c)),
            )
            .icon(Icon::Pencil)
            .into(),
            MenuEntry::Separator,
        ]);
    } else if let Some(gid) = id.group_id() {
        entries.extend([
            MenuItem::new(
                t!("sidebar.menu_ungroup"),
                Message::Header(HeaderAct::Ungroup(gid.to_owned())),
            )
            .icon(Icon::Ungroup)
            .danger(true)
            .into(),
            MenuEntry::Separator,
        ]);
    }
    // Left-click collapses too; the long Threads menu leaves it out.
    if !threads {
        let (label, icon) = if m.collapsed {
            (t!("sidebar.menu_expand"), Icon::ChevronsUpDown)
        } else {
            (t!("sidebar.menu_collapse"), Icon::ChevronsDownUp)
        };
        entries.push(
            MenuItem::new(label, Message::Toggle(id.clone()))
                .icon(icon)
                .into(),
        );
    }
    entries.push(
        MenuItem::new(
            t!("sidebar.menu_settings"),
            Message::Header(HeaderAct::OpenSettings),
        )
        .icon(Icon::SlidersHorizontal)
        .into(),
    );
    entries
}

pub fn room_icon(kind: RoomKind) -> Icon {
    match kind {
        RoomKind::Channel => Icon::Hash,
        RoomKind::Private => Icon::Lock,
        RoomKind::Direct => Icon::AtSign,
        RoomKind::GroupDirect => Icon::Users,
        RoomKind::Discussion => Icon::MessagesSquare,
        RoomKind::Team { private: false } => Icon::Users,
        RoomKind::Team { private: true } => Icon::UserLock,
        RoomKind::Omnichannel => Icon::MessageCircle,
    }
}

/// Last-message preview line: "You: …", "bob: …", "📷 Image" …
pub fn preview_text(p: &Preview) -> String {
    let body = match p.kind {
        PreviewKind::Text => p.text.clone().unwrap_or_default(),
        PreviewKind::System => {
            let arg = p.text.clone().unwrap_or_default();
            let s = t!(p.i18n_key.as_str(), text = shown_name(&arg)).into_owned();
            if s.ends_with(p.i18n_key.as_str()) {
                t!("preview.system.generic").into_owned()
            } else {
                s
            }
        }
        _ => {
            let label = tr_dyn(&p.i18n_key, &t!("preview.attachment"));
            match p.text.as_deref() {
                Some(name) if !name.is_empty() => format!("{label}: {}", shown_name(name)),
                _ => label,
            }
        }
    };
    if p.own {
        t!("preview.you", text = body).into_owned()
    } else if let Some(author) = &p.author {
        t!("preview.author", author = author, text = body).into_owned()
    } else {
        body
    }
}

/// "bob is typing…", "bob and alice are typing…", "a, b, c and 2 others are typing…".
pub fn typing_text(l: &TypingLabel) -> String {
    let names = match (l.usernames.as_slice(), l.others()) {
        ([one], 0) => one.clone(),
        (list, 0) if list.len() > 1 => {
            let (last, rest) = list
                .split_last()
                .map_or((String::new(), &[][..]), |(l, r)| (l.clone(), r));
            t!("typing.and", first = rest.join(", "), last = last).into_owned()
        }
        (list, others) => {
            let key = format!(
                "typing.and_others_{}",
                crate::room::render::plural(others as u64)
            );
            t!(key, first = list.join(", "), count = others).into_owned()
        }
    };
    let key = l.activity.i18n_key();
    if l.count > 1 {
        crate::i18n::t!(format!("{key}_many"), names = names).into_owned()
    } else {
        crate::i18n::t!(key, names = names).into_owned()
    }
}

#[cfg(test)]
#[path = "sidebar_rc_tests.rs"]
mod rc_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use rustket_core::typing::Activity;

    mod rebuilds {
        #![allow(clippy::unwrap_used)]
        use super::super::*;
        use iced::advanced::widget::Tree;
        use rocketchat::RcDate;
        use rocketchat::models::{Room, RoomType, Subscription, User, UserRef};
        use rustket_core::Change;
        use rustket_core::config::IndicatorScheme;

        const ROOMS: usize = 300;

        fn sub(rid: &str, name: &str, t: RoomType) -> Subscription {
            Subscription {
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

        fn room(rid: &str, name: &str, t: RoomType, lm: i64) -> Room {
            Room {
                id: rid.into(),
                t,
                name: Some(name.into()),
                lm: RcDate::from_millis(lm),
                ..Default::default()
            }
        }

        struct Fx {
            ws: Workspace,
            images: Images,
            prefs: UiPrefs,
            collapsed: BTreeSet<String>,
            sid: ServerId,
            url: ServerUrl,
            sidebar: Sidebar,
        }

        impl Fx {
            fn new() -> Self {
                Self::with_rooms(ROOMS)
            }

            fn with_rooms(rooms: usize) -> Self {
                let mut ws = Workspace::new();
                ws.apply_me(User {
                    id: "me".into(),
                    username: Some("me".into()),
                    ..Default::default()
                });
                for i in 0..rooms {
                    let rid = format!("r{i:04}");
                    ws.apply_subscription(Change::Inserted, sub(&rid, &rid, RoomType::Channel));
                    // r0000 is the newest: at the top.
                    let lm = 1_700_000_000_000 - i as i64 * 1000;
                    ws.apply_room(Change::Inserted, room(&rid, &rid, RoomType::Channel, lm));
                }
                ws.apply_subscription(Change::Inserted, sub("dm", "bob", RoomType::Direct));
                let mut dm = room("dm", "", RoomType::Direct, 1_600_000_000_000);
                dm.usernames = Some(vec!["me".into(), "bob".into()]);
                dm.uids = Some(vec!["me".into(), "bobid".into()]);
                ws.apply_room(Change::Inserted, dm);
                Self {
                    ws,
                    images: Images::new(None),
                    prefs: UiPrefs {
                        indicator_scheme: IndicatorScheme::Rustket,
                        ..UiPrefs::default()
                    },
                    collapsed: BTreeSet::new(),
                    sid: ServerId("s".into()),
                    url: ServerUrl::parse("http://localhost:3000").unwrap(),
                    sidebar: Sidebar::default(),
                }
            }

            fn refresh(&mut self) -> u64 {
                self.sidebar
                    .refresh(&self.ws, &self.prefs, &self.images, &self.sid, &self.url, 0);
                self.sidebar.sections_rev
            }

            fn view(&self) -> Element<'_, Message> {
                let ctx = SidebarCtx {
                    server_id: &self.sid,
                    server: &self.url,
                    workspace: &self.ws,
                    images: &self.images,
                    prefs: &self.prefs,
                    collapsed: &self.collapsed,
                    active_room: None,
                    active_thread: None,
                    inbox_open: None,
                    later_open: false,
                    drafts_open: false,
                    search_open: false,
                    now: Instant::now(),
                };
                self.sidebar.view(&ctx, iced::widget::space().into())
            }

            /// (bodies, rows) built while diffing the current view into `tree`.
            fn diff(&mut self, tree: &mut Tree) -> (usize, usize) {
                self.refresh();
                BUILDS.with(|b| b.set((0, 0)));
                tree.diff(self.view().as_widget());
                BUILDS.with(std::cell::Cell::get)
            }
        }

        fn dm_status(sb: &Sidebar) -> Option<UserStatus> {
            sb.sections
                .iter()
                .flat_map(|s| &s.items)
                .find(|i| i.rid == "dm")
                .and_then(|i| i.dm_status)
        }

        /// Content height of the list (no omnichannel groups).
        fn total(sb: &Sidebar) -> f32 {
            let rows: usize = sb.sections.iter().map(|s| s.items.len()).sum();
            sb.sections.len() as f32 * HEADER_H + rows as f32 * row_height(Density::Extended)
        }

        /// Scrolls the list so that the row of `rid` is in the viewport.
        fn scroll_to(fx: &mut Fx, rid: &str) {
            let mut y = 0.0;
            for s in &fx.sidebar.sections {
                y += HEADER_H;
                if let Some(i) = s.items.iter().position(|i| i.rid == rid) {
                    y += i as f32 * row_height(Density::Extended);
                    break;
                }
                y += s.items.len() as f32 * row_height(Density::Extended);
            }
            let total = total(&fx.sidebar);
            fx.sidebar.viewport = Some(((y - 100.0).max(0.0), 600.0, total));
        }

        /// App review #54/#55/#56: rows used to be rebuilt (and reshaped)
        /// on every message, and all of them on a reorder.
        #[test]
        fn rows_are_rebuilt_only_when_they_change() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::new();
            fx.refresh();
            BUILDS.with(|b| b.set((0, 0)));
            let mut tree = Tree::new(fx.view().as_widget());
            let (bodies, rows) = BUILDS.with(std::cell::Cell::get);
            assert_eq!(bodies, 1);
            assert!((20..64).contains(&rows), "only the rows on screen: {rows}");

            // A message that does not touch the sidebar (scroll, keystroke).
            assert_eq!(fx.diff(&mut tree), (0, 0));

            // A new message in the lowest channel moves it to the top: only
            // that row changes.
            let last = format!("r{:04}", ROOMS - 1);
            fx.ws.apply_room(
                Change::Updated,
                room(&last, &last, RoomType::Channel, 1_800_000_000_000),
            );
            assert_eq!(fx.diff(&mut tree), (1, 1));
            let channels = fx
                .sidebar
                .sections
                .iter()
                .find(|s| s.is(SectionKind::Channels))
                .unwrap();
            assert_eq!(channels.items[0].rid, last);
            let keys = rustket_ui::widget::keyed_list_keys::<u64>(first_keyed(&tree).unwrap());
            assert!(keys.is_some_and(|k| k.contains(&hash_of(&last))));

            // A stranger's status: no recompute, no rebuild.
            let rev = fx.refresh();
            fx.ws
                .apply_user_status("zid", Some("zed"), UserStatus::Online, None);
            assert_eq!(fx.refresh(), rev, "room list not recomputed");
            assert_eq!(fx.diff(&mut tree), (0, 0));

            // The DM partner's status: the dot changes, one row rebuilt.
            scroll_to(&mut fx, "dm");
            fx.diff(&mut tree);
            fx.ws
                .apply_user_status("bobid", Some("bob"), UserStatus::Away, None);
            assert_ne!(fx.refresh(), rev);
            assert_eq!(dm_status(&fx.sidebar), Some(UserStatus::Away));
            assert_eq!(fx.diff(&mut tree), (1, 1));

            // Filtering re-runs the list with presence (names) as an input.
            fx.sidebar.filter = "bob".into();
            fx.diff(&mut tree);
            assert_eq!(fx.sidebar.room_count(), 1);
            fx.sidebar.filter.clear();
            fx.diff(&mut tree);
            assert_eq!(fx.sidebar.room_count(), ROOMS + 1);
        }

        /// Threads mode Off: thread index changes do not recompute the list;
        /// with the mode on, they do.
        #[test]
        fn thread_index_changes_recompute_only_with_threads_on() {
            use rocketchat::models::Message as RcMessage;
            use rustket_core::Dirty;
            use rustket_core::config::ThreadsMode;
            let mut fx = Fx::with_rooms(3);
            let rev = fx.refresh();
            let before = fx.ws.revision(Dirty::THREAD_INDEX);
            fx.ws.set_thread_config(ThreadsMode::Off, [("r0000", "t")]);
            fx.ws.set_thread_config(ThreadsMode::Off, [("r0001", "t")]);
            assert_ne!(fx.ws.revision(Dirty::THREAD_INDEX), before);
            assert_eq!(fx.refresh(), rev, "not recomputed while Off");

            fx.prefs.sidebar_threads = ThreadsMode::Unread;
            fx.ws.set_thread_config(ThreadsMode::Unread, []);
            let mut s = sub("r0000", "r0000", RoomType::Channel);
            s.tunread = Some(vec!["t".into()]);
            fx.ws.apply_subscription(Change::Updated, s);
            let rev = fx.refresh();
            assert_eq!(fx.refresh(), rev);
            let parent = RcMessage {
                id: "t".into(),
                rid: "r0000".into(),
                tcount: Some(1),
                tlm: RcDate::from_millis(1_700_000_000_000),
                ..Default::default()
            };
            fx.ws.apply_thread_parents(vec![parent]);
            assert_ne!(fx.refresh(), rev, "recomputed with the mode on");
            assert!(
                fx.sidebar
                    .sections
                    .iter()
                    .any(|s| s.is(SectionKind::Threads))
            );

            // Starred threads are listed in Favorites with the mode off.
            fx.prefs.sidebar_threads = ThreadsMode::Off;
            fx.ws.set_thread_config(ThreadsMode::Off, []);
            fx.ws.set_starred_threads(true);
            let rev = fx.refresh();
            fx.ws.set_thread_starred("r0000", "t", true);
            assert_ne!(fx.refresh(), rev, "recomputed for starred threads");
            let fav = fx
                .sidebar
                .sections
                .iter()
                .find(|s| s.is(SectionKind::Favorites))
                .unwrap();
            assert_eq!(fav.threads.len(), 1);
            assert!(fav.threads[0].starred);
        }

        /// A room opened from the Unread section stays there once read, until
        /// another room is opened; opening a read room does not pull it in.
        #[test]
        fn the_open_room_stays_unread_until_another_is_opened() {
            fn unread(fx: &Fx) -> Vec<String> {
                fx.sidebar
                    .sections
                    .iter()
                    .filter(|s| s.is(SectionKind::Unread))
                    .flat_map(|s| s.items.iter().map(|i| i.rid.clone()))
                    .collect()
            }
            fn open(fx: &mut Fx, rid: Option<&str>) {
                fx.sidebar.track_active(&fx.ws, rid, None, &fx.prefs);
                fx.refresh();
            }
            let mut fx = Fx::with_rooms(3);
            fx.prefs.unread_on_top = true;
            let mut s = sub("r0001", "r0001", RoomType::Channel);
            s.unread = 2;
            fx.ws.apply_subscription(Change::Updated, s.clone());
            fx.refresh();
            assert_eq!(unread(&fx), ["r0001"]);

            // Marked read in the same update that opened it.
            s.unread = 0;
            fx.ws.apply_subscription(Change::Updated, s);
            open(&mut fx, Some("r0001"));
            assert_eq!(unread(&fx), ["r0001"]);
            open(&mut fx, Some("r0001"));
            assert_eq!(unread(&fx), ["r0001"]);

            open(&mut fx, Some("r0000"));
            assert!(unread(&fx).is_empty());
            open(&mut fx, None);
            assert!(unread(&fx).is_empty());
        }

        /// Review: image results (failures, other servers) and typing in
        /// rooms off screen rebuilt every row's props; avatars of all rooms
        /// were requested in row order.
        #[test]
        fn only_visible_rows_are_built_and_ask_for_avatars() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::new();
            fx.refresh();
            let mut tree = Tree::new(fx.view().as_widget());
            let queued = fx.images.queued();
            assert!(
                queued > 0 && queued < 64,
                "avatars of the rows on screen only: {queued}"
            );
            assert_eq!(fx.diff(&mut tree), (0, 0));

            // A failed image and another server's image change nothing here.
            let wanted = fx.images.take_wanted(|_| true);
            fx.images
                .finish(&fx.sid, 0, wanted[0].url.clone(), Err("x".into()));
            assert_eq!(fx.diff(&mut tree), (0, 0));
            let other = ServerId("other".into());
            fx.images.get(&other, "http://other/avatar/x");
            fx.images.take_wanted(|_| true);
            fx.images.finish(
                &other,
                0,
                "http://other/avatar/x".into(),
                Ok(crate::images::Fetched::Initials),
            );
            assert_eq!(fx.diff(&mut tree), (0, 0));

            // Typing in a room far below: no row is rebuilt.
            let far = format!("r{:04}", ROOMS - 5);
            fx.ws
                .apply_user_activity(&far, "bob", &["user-typing".into()], None);
            assert_eq!(fx.diff(&mut tree).1, 0);

            // Scrolling there builds (and asks for) the rows on screen only;
            // the content height stays the same.
            scroll_to(&mut fx, &far);
            let (bodies, rows) = fx.diff(&mut tree);
            assert_eq!(bodies, 1);
            assert!((10..64).contains(&rows), "{rows}");
            let (start, end) = fx.sidebar.window(&SidebarCtx {
                server_id: &fx.sid,
                server: &fx.url,
                workspace: &fx.ws,
                images: &fx.images,
                prefs: &fx.prefs,
                collapsed: &fx.collapsed,
                active_room: None,
                active_thread: None,
                inbox_open: None,
                later_open: false,
                drafts_open: false,
                search_open: false,
                now: Instant::now(),
            });
            assert!(start > 200 && end <= ROOMS + 3, "{start}..{end}");
            // Small scrolls inside the built range do not rebuild.
            let (o, h, c) = fx.sidebar.viewport.unwrap();
            fx.sidebar.viewport = Some((o + 20.0, h, c));
            assert_eq!(fx.diff(&mut tree), (0, 0));
            // A stale offset past the end (the list got shorter) still shows
            // the last rows.
            fx.sidebar.viewport = Some((1e7, h, c));
            fx.diff(&mut tree);
            fx.sidebar.filter = "r0001".into();
            fx.diff(&mut tree);
            assert_eq!(fx.sidebar.room_count(), 1);
            let ctx = SidebarCtx {
                server_id: &fx.sid,
                server: &fx.url,
                workspace: &fx.ws,
                images: &fx.images,
                prefs: &fx.prefs,
                collapsed: &fx.collapsed,
                active_room: None,
                active_thread: None,
                inbox_open: None,
                later_open: false,
                drafts_open: false,
                search_open: false,
                now: Instant::now(),
            };
            assert_eq!(fx.sidebar.window(&ctx), (0, 2));
        }

        /// Builds and lays out the sidebar at 300x800; returns the rows built
        /// and the time it took.
        fn build_and_layout(fx: &Fx) -> (usize, std::time::Duration) {
            use iced_runtime::user_interface::{Cache, UserInterface};
            let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                iced::Pixels(rustket_ui::theme::TEXT_BODY),
            ));
            BUILDS.with(|b| b.set((0, 0)));
            let t = Instant::now();
            let ui = UserInterface::build(
                fx.view(),
                iced::Size::new(300.0, 800.0),
                Cache::default(),
                &mut renderer,
            );
            let took = t.elapsed();
            drop(ui);
            (BUILDS.with(std::cell::Cell::get).1, took)
        }

        /// Phase 13: the first build (and any full rebuild) of a 2000-room
        /// list builds and lays out only the rows near the viewport (without
        /// virtualisation it built all 2001).
        #[test]
        fn first_build_lays_out_only_the_rows_on_screen() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(2000);
            fx.refresh();
            let total = total(&fx.sidebar);
            fx.sidebar.viewport = Some((0.0, 800.0, total));
            let (rows_virtual, _) = build_and_layout(&fx);
            assert!(rows_virtual < 48, "{rows_virtual}");
            // Scrolled to the middle: still only the rows around it.
            fx.sidebar.viewport = Some((total / 2.0, 800.0, total));
            let (rows_mid, _) = build_and_layout(&fx);
            assert!(rows_mid < 64, "{rows_mid}");
        }

        /// The timings behind the row counts (wall clock, so not part of
        /// the normal run). "Before" is the list with a window covering the
        /// rows; building all 2001 takes a minute in a debug build, so it is
        /// measured on 192 rows and extrapolated (rows cost the same each): `cargo test -p rustket sidebar_build_timings --
        /// --ignored --nocapture`.
        #[test]
        #[ignore = "timing benchmark"]
        fn sidebar_build_timings() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(2000);
            fx.refresh();
            let total = total(&fx.sidebar);
            fx.sidebar.viewport = Some((0.0, 800.0, total));
            // Warm up fonts and caches so the timings compare the lists.
            build_and_layout(&fx);
            let (rows_virtual, virtual_time) = build_and_layout(&fx);
            let many = 192.0 * row_height(Density::Extended);
            fx.sidebar.viewport = Some((0.0, many, total));
            let (rows_many, many_time) = build_and_layout(&fx);
            let all_time = many_time.mul_f64(2001.0 / rows_many as f64);
            println!(
                "2000 rooms: virtual {rows_virtual} rows in {virtual_time:?}; \
                 {rows_many} rows in {many_time:?}, all 2001 ~{all_time:?}"
            );
            assert!(rows_many >= 192, "{rows_many}");
        }

        /// Alt+Up/Down to a room off screen scrolls its row into view;
        /// rows in view and rooms not in the list need no scroll.
        #[test]
        fn reveal_scrolls_the_opened_room_into_view() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::new();
            fx.refresh();
            let total = total(&fx.sidebar);
            let row_h = row_height(Density::Extended);
            fx.sidebar.viewport = Some((0.0, 600.0, total));
            let none = BTreeSet::new();
            let d = Density::Extended;
            assert_eq!(fx.sidebar.reveal_offset("r0002", d, &none), None);
            assert_eq!(fx.sidebar.reveal_offset("nope", d, &none), None);
            // Down to r0250: its row ends at the bottom of the viewport.
            let to = fx.sidebar.reveal_offset("r0250", d, &none).unwrap();
            let row_top = HEADER_H + 250.0 * row_h;
            assert!((to - (row_top + row_h - 600.0)).abs() < 0.5, "{to}");
            // Scrolled there, back up to r0000: its row at the top.
            fx.sidebar.viewport = Some((to, 600.0, total));
            assert_eq!(fx.sidebar.reveal_offset("r0250", d, &none), None);
            let up = fx.sidebar.reveal_offset("r0000", d, &none).unwrap();
            assert!((up - HEADER_H).abs() < 0.5, "{up}");
            // Omnichannel groups drawn above the list shift it down.
            fx.sidebar.viewport = Some((0.0, 600.0, total + 100.0));
            let to = fx.sidebar.reveal_offset("r0250", d, &none).unwrap();
            assert!((to - (100.0 + row_top + row_h - 600.0)).abs() < 0.5, "{to}");
            // A room in a collapsed section has no row.
            let channels: BTreeSet<String> = [SectionId::from(SectionKind::Channels)
                .collapse_key()
                .into_owned()]
            .into();
            assert_eq!(fx.sidebar.reveal_offset("r0250", d, &channels), None);
        }

        /// A group gets its name as the title and collapses by its own key;
        /// built-ins keep their old collapse keys.
        #[test]
        fn group_sections_collapse_by_group_key() {
            use rustket_core::sidebar_layout::{GroupType, LayoutEdit, apply};
            let mut fx = Fx::with_rooms(3);
            apply(
                &mut fx.prefs,
                LayoutEdit::AddGroup {
                    name: "People".into(),
                    types: vec![GroupType::DirectMessages],
                },
            );
            let gid = fx.prefs.sidebar_groups[0].id.clone();
            fx.refresh();
            let group = &fx.sidebar.sections[1];
            assert_eq!(group.id, SectionId::group(&gid));
            assert_eq!(section_title(group), "People");
            assert!(matches!(
                fx.sidebar.update(Message::Toggle(group.id.clone())),
                Out::ToggleSection(k) if k == format!("sidebar.group.{gid}")
            ));
            assert!(matches!(
                fx.sidebar.update(Message::Toggle(SectionKind::Channels.into())),
                Out::ToggleSection(k) if k == "sidebar.channels"
            ));
            fx.collapsed.insert(format!("sidebar.group.{gid}"));
            let listed: Vec<(String, bool)> = fx
                .sidebar
                .listed_with(&fx.collapsed)
                .map(|(s, c)| (s.id.as_config_str(), c))
                .collect();
            assert_eq!(
                listed,
                [
                    ("channels".to_owned(), false),
                    (format!("group:{gid}"), true)
                ]
            );
            let order = crate::omnichannel::sidebar::step_order(
                &fx.sid,
                &fx.ws,
                &fx.sidebar.sections,
                &fx.collapsed,
            );
            assert!(order.iter().all(|i| i.rid != "dm"));
        }

        /// With "unread first" (and no Unread section) the opened unread room
        /// keeps its place in the unread block until another room opens.
        #[test]
        fn the_open_room_stays_in_the_unread_block() {
            use rustket_core::sidebar_layout::{LayoutEdit, apply};
            fn channels(fx: &Fx) -> Vec<String> {
                fx.sidebar
                    .sections
                    .iter()
                    .filter(|s| s.is(SectionKind::Channels))
                    .flat_map(|s| s.items.iter().map(|i| i.rid.clone()))
                    .collect()
            }
            fn open(fx: &mut Fx, rid: Option<&str>) {
                fx.sidebar.track_active(&fx.ws, rid, None, &fx.prefs);
                fx.refresh();
            }
            let mut fx = Fx::with_rooms(3);
            apply(
                &mut fx.prefs,
                LayoutEdit::SetUnreadFirst {
                    id: SectionKind::Channels.into(),
                    on: Some(true),
                },
            );
            let mut s = sub("r0002", "r0002", RoomType::Channel);
            s.unread = 2;
            fx.ws.apply_subscription(Change::Updated, s.clone());
            fx.refresh();
            assert_eq!(channels(&fx), ["r0002", "r0000", "r0001"]);

            s.unread = 0;
            fx.ws.apply_subscription(Change::Updated, s);
            open(&mut fx, Some("r0002"));
            assert_eq!(channels(&fx), ["r0002", "r0000", "r0001"]);
            open(&mut fx, Some("r0001"));
            assert_eq!(channels(&fx), ["r0000", "r0001", "r0002"]);
        }

        /// A room with hidden unread status and a mention has a counter but
        /// is not unread: opening it never moves it to the Unread section;
        /// with "unread first" it keeps its place in the unread block.
        #[test]
        fn a_hidden_unread_room_is_not_moved_to_unread_when_opened() {
            use rustket_core::sidebar_layout::{LayoutEdit, apply};
            fn rids(fx: &Fx, kind: SectionKind) -> Vec<String> {
                fx.sidebar
                    .sections
                    .iter()
                    .filter(|s| s.is(kind))
                    .flat_map(|s| s.items.iter().map(|i| i.rid.clone()))
                    .collect()
            }
            fn open(fx: &mut Fx, rid: Option<&str>) {
                fx.sidebar.track_active(&fx.ws, rid, None, &fx.prefs);
                fx.refresh();
            }
            let mut fx = Fx::with_rooms(3);
            fx.prefs.unread_on_top = true;
            let mut s = sub("r0002", "r0002", RoomType::Channel);
            s.unread = 1;
            s.user_mentions = 1;
            s.hide_unread_status = Some(true);
            fx.ws.apply_subscription(Change::Updated, s.clone());
            fx.refresh();
            assert!(rids(&fx, SectionKind::Unread).is_empty());
            let badge = &fx.sidebar.sections[0].items[2].badge;
            assert_eq!(badge.count, 1, "a counter, but not unread");
            open(&mut fx, Some("r0002"));
            assert!(rids(&fx, SectionKind::Unread).is_empty());
            assert_eq!(
                rids(&fx, SectionKind::Channels),
                ["r0000", "r0001", "r0002"]
            );

            open(&mut fx, None);
            apply(
                &mut fx.prefs,
                LayoutEdit::SetUnreadFirst {
                    id: SectionKind::Channels.into(),
                    on: Some(true),
                },
            );
            fx.refresh();
            assert_eq!(
                rids(&fx, SectionKind::Channels),
                ["r0002", "r0000", "r0001"]
            );
            s.unread = 0;
            s.user_mentions = 0;
            fx.ws.apply_subscription(Change::Updated, s);
            open(&mut fx, Some("r0002"));
            assert!(rids(&fx, SectionKind::Unread).is_empty());
            assert_eq!(
                rids(&fx, SectionKind::Channels),
                ["r0002", "r0000", "r0001"]
            );
            open(&mut fx, Some("r0000"));
            assert_eq!(
                rids(&fx, SectionKind::Channels),
                ["r0000", "r0001", "r0002"]
            );
        }

        /// Threads mode Unread with `n` unread threads `t000…` in r0000
        /// (parents known except for the `missing` last ones).
        fn with_threads(fx: &mut Fx, n: usize, missing: usize) {
            use rustket_core::config::ThreadsMode;
            fx.prefs.sidebar_threads = ThreadsMode::Unread;
            fx.ws.set_thread_config(ThreadsMode::Unread, []);
            let tmids: Vec<String> = (0..n).map(|i| format!("t{i:03}")).collect();
            let mut s = sub("r0000", "r0000", RoomType::Channel);
            s.tunread = Some(tmids.clone());
            fx.ws.apply_subscription(Change::Updated, s);
            let parents = tmids
                .iter()
                .enumerate()
                .take(n - missing)
                .map(|(i, t)| parent(t, "r0000", i))
                .collect();
            fx.ws.apply_thread_parents(parents);
        }

        /// Parent `tmid` whose last reply is newer the smaller `i` is.
        fn parent(tmid: &str, rid: &str, i: usize) -> rocketchat::models::Message {
            rocketchat::models::Message {
                id: tmid.into(),
                rid: rid.into(),
                msg: format!("topic {tmid}"),
                tcount: Some(2),
                tlm: RcDate::from_millis(1_750_000_000_000 - i as i64 * 1000),
                u: UserRef {
                    id: "bobid".into(),
                    username: Some("bob".into()),
                    name: None,
                },
                ..Default::default()
            }
        }

        fn threads(sb: &Sidebar) -> Vec<String> {
            sb.sections
                .iter()
                .filter(|s| s.is(SectionKind::Threads))
                .flat_map(|s| s.threads.iter().map(|t| t.tmid.clone()))
                .collect()
        }

        fn ctx(fx: &Fx) -> SidebarCtx<'_> {
            SidebarCtx {
                server_id: &fx.sid,
                server: &fx.url,
                workspace: &fx.ws,
                images: &fx.images,
                prefs: &fx.prefs,
                collapsed: &fx.collapsed,
                active_room: None,
                active_thread: None,
                inbox_open: None,
                later_open: false,
                drafts_open: false,
                search_open: false,
                now: Instant::now(),
            }
        }

        /// Thread rows take part in the windowing: only those near the
        /// viewport are built; the slots count them.
        #[test]
        fn thread_rows_are_built_only_in_the_window() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(5);
            with_threads(&mut fx, 300, 0);
            fx.prefs.sidebar_threads_limit = 0;
            fx.refresh();
            assert_eq!(threads(&fx.sidebar).len(), 300);
            BUILDS.with(|b| b.set((0, 0)));
            let mut tree = Tree::new(fx.view().as_widget());
            let (_, rows) = BUILDS.with(std::cell::Cell::get);
            assert!((20..64).contains(&rows), "only the rows on screen: {rows}");
            // Threads (header + 300) and Channels (header + 5) and the DM.
            let (start, end) = fx.sidebar.window(&ctx(&fx));
            assert_eq!(start, 0);
            assert!(end < 64, "{end}");
            // Scrolled to the channels below the threads: those rows only.
            let row_h = row_height(Density::Extended);
            let total = total_len(&fx.sidebar);
            fx.sidebar.viewport = Some((total - 600.0, 600.0, total));
            let (start, end) = fx.sidebar.window(&ctx(&fx));
            assert!(
                start > 250 && end == 1 + 300 + 1 + 5 + 1 + 1,
                "{start}..{end}"
            );
            let (bodies, rows) = fx.diff(&mut tree);
            assert_eq!(bodies, 1);
            assert!(rows < 64 && (rows as f32) > 600.0 / row_h, "{rows}");
        }

        /// A parent that arrives for a placeholder row rebuilds that row only.
        #[test]
        fn a_new_parent_rebuilds_only_its_row() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 5, 1);
            fx.refresh();
            let rows = &fx.sidebar.sections[0].threads;
            assert_eq!(rows.len(), 5);
            assert!(!rows[4].is_loaded(), "placeholder last: no activity yet");
            let mut tree = Tree::new(fx.view().as_widget());
            assert_eq!(fx.diff(&mut tree), (0, 0));
            // Oldest of all: it stays the last row.
            fx.ws
                .apply_thread_parents(vec![parent("t004", "r0000", 10)]);
            assert_eq!(fx.diff(&mut tree), (1, 1));
            assert!(fx.sidebar.sections[0].threads[4].is_loaded());
        }

        /// The open thread stays listed once read (closing the panel keeps
        /// it) until another thread or room opens.
        #[test]
        fn the_open_thread_stays_listed_until_another_opens() {
            fn open(fx: &mut Fx, rid: Option<&str>, tmid: Option<&str>) {
                fx.sidebar.track_active(&fx.ws, rid, tmid, &fx.prefs);
                fx.refresh();
            }
            fn read_all(fx: &mut Fx) {
                let s = sub("r0000", "r0000", RoomType::Channel);
                fx.ws.apply_subscription(Change::Updated, s);
            }
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 2, 0);
            fx.refresh();
            assert_eq!(threads(&fx.sidebar), ["t000", "t001"]);

            // Marked read in the same update that opened it.
            read_all(&mut fx);
            open(&mut fx, Some("r0000"), Some("t001"));
            assert_eq!(threads(&fx.sidebar), ["t001"]);
            // The panel closed (or shows something else): still listed.
            open(&mut fx, Some("r0000"), None);
            assert_eq!(threads(&fx.sidebar), ["t001"]);
            open(&mut fx, Some("r0000"), Some("t001"));
            assert_eq!(threads(&fx.sidebar), ["t001"]);
            // Another thread that is not listed: the kept one goes.
            open(&mut fx, Some("r0000"), Some("t000"));
            assert!(threads(&fx.sidebar).is_empty());

            // Another room drops it too.
            with_threads(&mut fx, 2, 0);
            fx.refresh();
            read_all(&mut fx);
            open(&mut fx, Some("r0000"), Some("t000"));
            assert_eq!(threads(&fx.sidebar), ["t000"]);
            open(&mut fx, Some("r0001"), None);
            assert!(threads(&fx.sidebar).is_empty());
        }

        /// The limit cuts the thread rows (counted in the section); changing
        /// it recomputes the sections.
        #[test]
        fn thread_rows_follow_the_limit() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 8, 0);
            fx.prefs.sidebar_threads_limit = 5;
            fx.refresh();
            assert_eq!(
                threads(&fx.sidebar),
                ["t000", "t001", "t002", "t003", "t004"]
            );
            assert_eq!(fx.sidebar.sections[0].threads_hidden, 3);
            let _ = fx.view();
            fx.prefs.sidebar_threads_limit = 0;
            fx.refresh();
            assert_eq!(threads(&fx.sidebar).len(), 8);
            assert_eq!(fx.sidebar.sections[0].threads_hidden, 0);
            assert_eq!(threads_limit_label(0), "Unlimited");
            assert_eq!(threads_limit_label(50), "50");
        }

        /// Opening a read thread that is listed anyway (kept or followed)
        /// does not move it into the unread block.
        #[test]
        fn opening_a_read_listed_thread_keeps_the_order() {
            use rustket_core::config::ThreadsMode;
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 3, 0);
            fx.prefs.sidebar_threads = ThreadsMode::UnreadKept;
            fx.ws.set_thread_config(
                ThreadsMode::UnreadKept,
                [("r0000", "t001"), ("r0000", "t002")],
            );
            let mut s = sub("r0000", "r0000", RoomType::Channel);
            s.tunread = Some(vec!["t000".into()]);
            fx.ws.apply_subscription(Change::Updated, s);
            fx.refresh();
            assert_eq!(threads(&fx.sidebar), ["t000", "t001", "t002"]);
            fx.sidebar
                .track_active(&fx.ws, Some("r0000"), Some("t002"), &fx.prefs);
            fx.refresh();
            assert_eq!(threads(&fx.sidebar), ["t000", "t001", "t002"]);
            // With a limit, a new unread thread does not push the open one
            // out: it takes the last row.
            fx.prefs.sidebar_threads_limit = 3;
            let mut s = sub("r0000", "r0000", RoomType::Channel);
            s.tunread = Some(vec!["t000".into(), "t003".into()]);
            fx.ws.apply_subscription(Change::Updated, s);
            fx.ws.apply_thread_parents(vec![parent("t003", "r0000", 3)]);
            fx.sidebar
                .track_active(&fx.ws, Some("r0000"), Some("t002"), &fx.prefs);
            fx.refresh();
            assert_eq!(threads(&fx.sidebar), ["t000", "t003", "t002"]);
            // Its panel closed: cut like any other row.
            fx.sidebar
                .track_active(&fx.ws, Some("r0000"), None, &fx.prefs);
            fx.refresh();
            assert_eq!(threads(&fx.sidebar), ["t000", "t003", "t001"]);
        }

        /// Alt+Up/Down steps through rooms only, skipping the thread rows;
        /// revealing a room counts the thread rows above it.
        #[test]
        fn thread_rows_are_skipped_by_steps_and_counted_by_reveal() {
            let mut fx = Fx::with_rooms(300);
            with_threads(&mut fx, 20, 0);
            fx.refresh();
            assert!(fx.sidebar.sections[0].is(SectionKind::Threads));
            let order = crate::omnichannel::sidebar::step_order(
                &fx.sid,
                &fx.ws,
                &fx.sidebar.sections,
                &fx.collapsed,
            );
            assert_eq!(order.len(), 301);
            assert_eq!(order[0].rid, "r0000");

            let row_h = row_height(Density::Extended);
            let total = total_len(&fx.sidebar);
            fx.sidebar.viewport = Some((0.0, 600.0, total));
            let none = BTreeSet::new();
            let d = Density::Extended;
            // Threads header + 20 rows, Channels header, 250 rooms.
            let row_top = 2.0 * HEADER_H + (20.0 + 250.0) * row_h;
            let to = fx.sidebar.reveal_offset("r0250", d, &none).unwrap();
            assert!((to - (row_top + row_h - 600.0)).abs() < 0.5, "{to}");
            // Collapsed threads take no rows.
            let collapsed: BTreeSet<String> = [SectionId::from(SectionKind::Threads)
                .collapse_key()
                .into_owned()]
            .into();
            fx.sidebar.viewport = Some((0.0, 600.0, total - 20.0 * row_h));
            let to = fx.sidebar.reveal_offset("r0250", d, &collapsed).unwrap();
            let row_top = 2.0 * HEADER_H + 250.0 * row_h;
            assert!((to - (row_top + row_h - 600.0)).abs() < 0.5, "{to}");
        }

        /// A pending message in room `rid`, in the state `mark` gives it.
        fn pending(fx: &mut Fx, rid: &str, mark: impl Fn(&mut Workspace, &str)) {
            let m = fx.ws.new_local_message(rid, "text", None, false);
            let id = m.id.clone();
            fx.ws.add_pending(m);
            mark(&mut fx.ws, &id);
        }

        /// A room holding a message that was not sent has the quiet mark on
        /// its row and, collapsed, in its section's header; one that waits
        /// to be sent by itself has none. Nothing turns bold or unread.
        #[test]
        fn a_message_that_was_not_sent_marks_its_room() {
            for scheme in [IndicatorScheme::Rustket, IndicatorScheme::RocketChat] {
                unsent_marks(scheme);
            }
        }

        fn unsent_marks(scheme: IndicatorScheme) {
            let glyph = char::from(Icon::CircleAlert).to_string();
            let mut fx = Fx::with_rooms(3);
            fx.prefs.indicator_scheme = scheme;
            let marks = |fx: &mut Fx| {
                fx.refresh();
                let t = crate::tree_probe::texts(fx.view());
                t.iter().filter(|t| **t == glyph).count()
            };
            assert_eq!(marks(&mut fx), 0);
            pending(&mut fx, "r0001", |ws, id| {
                ws.mark_pending_waiting(
                    "r0001",
                    None,
                    id,
                    rustket_core::timeline::WaitFor::Connection,
                );
            });
            assert_eq!(marks(&mut fx), 0);
            pending(&mut fx, "r0001", |ws, id| {
                ws.mark_pending_failed("r0001", None, id, "refused");
            });
            assert_eq!(marks(&mut fx), 1);
            let item = fx.sidebar.sections[0]
                .items
                .iter()
                .find(|i| i.has_unsent)
                .unwrap()
                .clone();
            assert_eq!(item.rid, "r0001");
            let p = fx.sidebar.row_props(&item, &ctx(&fx));
            assert_eq!(p.unsent.as_deref(), Some("Message not sent"));
            assert!(!p.bold && p.badge.is_none());
            // Only a reply in a thread: the hover text says where.
            let m = fx.ws.new_local_message("r0002", "text", Some("t"), false);
            let id = m.id.clone();
            fx.ws.add_pending(m);
            fx.ws
                .mark_pending_failed("r0002", Some("t"), &id, "refused");
            assert_eq!(marks(&mut fx), 2);
            let items = &fx.sidebar.sections[0].items;
            let item = items.iter().find(|i| i.rid == "r0002").unwrap();
            let p = fx.sidebar.row_props(item, &ctx(&fx));
            assert_eq!(p.unsent.as_deref(), Some("Message not sent in a thread"));
            // The row is gone with its section, the header has the mark.
            let key = fx.sidebar.sections[0].id.collapse_key().into_owned();
            fx.collapsed.insert(key);
            assert_eq!(marks(&mut fx), 1);
            assert!(collapsed_unread_status(&fx.sidebar.sections[0]).is_none());
        }

        /// The same for the header of a collapsed omnichannel group.
        #[test]
        fn an_unsent_message_marks_a_collapsed_omnichannel_group() {
            use crate::omnichannel::sidebar::{Group, push_group, section_key};
            use rustket_core::omnichannel::room_list::OmnichannelSectionKind;
            let glyph = char::from(Icon::CircleAlert).to_string();
            for scheme in [IndicatorScheme::Rustket, IndicatorScheme::RocketChat] {
                let mut fx = Fx::with_rooms(1);
                fx.prefs.indicator_scheme = scheme;
                let kind = OmnichannelSectionKind::Open;
                fx.collapsed.insert(section_key(kind).to_owned());
                for unsent in [false, true] {
                    if unsent {
                        pending(&mut fx, "r0000", |ws, id| {
                            ws.mark_pending_failed("r0000", None, id, "refused");
                        });
                    }
                    fx.refresh();
                    let items = &fx.sidebar.sections[0].items;
                    let group = Group {
                        kind,
                        queue: Vec::new(),
                        rooms: items.iter().collect(),
                    };
                    let list =
                        push_group(iced::widget::Column::new(), group, &ctx(&fx), "", &|_| {
                            unreachable!("collapsed")
                        });
                    let t = crate::tree_probe::texts(list.into());
                    assert_eq!(t.contains(&glyph), unsent, "{scheme:?}: {t:?}");
                }
            }
        }

        /// The room list with marked rows, and with the section collapsed,
        /// into `$RUSTKET_SHOT_DIR` (`cargo test -p rustket --lib
        /// unsent_mark_pictures -- --ignored`).
        #[test]
        #[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
        fn unsent_mark_pictures() {
            use rustket_ui::theme::Mode;
            let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from)
            else {
                eprintln!("skipped: set RUSTKET_SHOT_DIR to write the pictures");
                return;
            };
            std::fs::create_dir_all(&dir).unwrap();
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(5);
            for rid in ["r0001", "r0002"] {
                let mut s = sub(rid, rid, RoomType::Channel);
                s.unread = u64::from(rid == "r0002") * 3;
                fx.ws.apply_subscription(Change::Updated, s);
                pending(&mut fx, rid, |ws, id| {
                    ws.mark_pending_failed(rid, None, id, "refused");
                });
            }
            fx.refresh();
            let shoot = |fx: &Fx, name: &str| {
                for (mode, m) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
                    let name = format!("sidebar-{name}-{m}.png");
                    crate::tree_probe::shoot_in(fx.view(), 280.0, 620.0, &dir, &name, mode, None);
                }
            };
            shoot(&fx, "rows");
            for s in &fx.sidebar.sections {
                fx.collapsed.insert(s.id.collapse_key().into_owned());
            }
            fx.refresh();
            shoot(&fx, "collapsed");
        }

        /// Thread rows and rooms light a collapsed header with their
        /// strongest kind: plain thread replies are grey, room unread beats
        /// them, mentions beat both.
        #[test]
        fn collapsed_header_takes_strongest_row() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 2, 1);
            assert!(
                fx.sidebar
                    .sections
                    .iter()
                    .all(|s| collapsed_unread_status(s).is_none())
            );
            let mut s = sub("r0000", "r0000", RoomType::Channel);
            s.tunread = Some(vec!["t000".into()]);
            fx.ws.apply_subscription(Change::Updated, s);
            fx.refresh();
            let threads = fx.sidebar.sections[0].clone();
            assert!(threads.is(SectionKind::Threads));
            let kinds = |sec: &Section| -> Vec<Option<BadgeKind>> {
                sec.items
                    .iter()
                    .map(room_badge_kind)
                    .chain(sec.threads.iter().map(thread_badge_kind))
                    .collect()
            };
            assert!(kinds(&threads).contains(&Some(BadgeKind::Thread)));
            // A channel with only an unread thread: the quiet thread colour,
            // its counter still counts the thread.
            let r0 = fx
                .sidebar
                .sections
                .iter()
                .flat_map(|s| &s.items)
                .find(|i| i.rid == "r0000")
                .unwrap()
                .clone();
            assert_eq!(room_badge_kind(&r0), Some(BadgeKind::Thread));
            let p = fx.sidebar.row_props(&r0, &ctx(&fx));
            assert_eq!(
                (p.badge_count(), p.badge_kind()),
                (1, Some(BadgeKind::Thread))
            );
            assert!(collapsed_unread_status(&threads).is_some());
            let mut s = sub("r0001", "r0001", RoomType::Channel);
            s.unread = 2;
            fx.ws.apply_subscription(Change::Updated, s);
            fx.refresh();
            let sec = fx
                .sidebar
                .sections
                .iter()
                .find(|s| s.items.iter().any(|i| i.rid == "r0001"))
                .unwrap();
            assert!(kinds(sec).contains(&Some(BadgeKind::Unread)));
            assert!(collapsed_unread_status(sec).is_some());
            assert_eq!(
                collapsed_unread(kinds(sec)).map(|(k, _)| k),
                Some(BadgeKind::Unread)
            );

            // Hidden unread status: no badge, also not in a collapsed header.
            let mut s = sub("r0002", "r0002", RoomType::Channel);
            s.tunread = Some(vec!["t9".into()]);
            s.user_mentions = 1;
            s.hide_unread_status = Some(true);
            s.hide_mention_status = Some(true);
            fx.ws.apply_subscription(Change::Updated, s);
            fx.refresh();
            let r2 = fx
                .sidebar
                .sections
                .iter()
                .flat_map(|s| &s.items)
                .find(|i| i.rid == "r0002")
                .unwrap()
                .clone();
            assert_eq!(room_badge_kind(&r2), None);
            assert_eq!(fx.sidebar.row_props(&r2, &ctx(&fx)).badge_kind(), None);
        }

        /// Row contents: unread dot without a count, the room in the
        /// subtitle (in the title when condensed), placeholders and the
        /// context menu by state; opening and menu items map to outputs.
        #[test]
        fn thread_row_props_menu_and_outputs() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 2, 1);
            let mut s = sub("r0000", "r0000", RoomType::Channel);
            s.tunread = Some(vec!["t000".into(), "t001".into()]);
            s.tunread_user = Some(vec!["t000".into()]);
            fx.ws.apply_subscription(Change::Updated, s);
            fx.refresh();
            let rows = fx.sidebar.sections[0].threads.clone();
            let c = ctx(&fx);
            let p = thread_row_props(&rows[0], &c);
            assert_eq!(p.title, "topic t000");
            assert_eq!(p.subtitle.as_deref(), Some("r0000 · Replies: 2"));
            assert_eq!(p.badge_kind(), Some(BadgeKind::Mention));
            assert_eq!(p.badge_count(), 0, "no count");
            assert!(p.is_bold());
            let p = thread_row_props(&rows[1], &c);
            assert_eq!(p.title, "Loading…");
            assert_eq!(p.subtitle.as_deref(), Some("r0000"));
            assert_eq!(p.badge_kind(), Some(BadgeKind::Thread));
            fx.ws.thread_gone("t001");
            fx.refresh();
            let gone = fx.sidebar.sections[0].threads[1].clone();
            assert_eq!(
                thread_row_props(&gone, &ctx(&fx)).title,
                "Message unavailable"
            );

            fx.prefs.density = Density::Condensed;
            let p = thread_row_props(&rows[0], &ctx(&fx));
            assert_eq!(p.title, "r0000 › topic t000");

            let labels = |t: &ThreadListItem, kept_enabled: bool| -> Vec<String> {
                thread_menu(t, kept_enabled, false, None)
                    .into_iter()
                    .filter_map(|e| match e {
                        MenuEntry::Item(i) => Some(i.label),
                        _ => None,
                    })
                    .collect()
            };
            // Unfollow only for a followed thread.
            assert_eq!(labels(&rows[0], false), ["Open room", "Mark as read"]);
            let mut followed = rows[0].clone();
            followed.following = true;
            assert_eq!(
                labels(&followed, false),
                ["Open room", "Mark as read", "Unfollow thread"]
            );
            assert_eq!(
                labels(&followed, true),
                [
                    "Open room",
                    "Mark as read",
                    "Keep in sidebar",
                    "Unfollow thread"
                ]
            );
            // `chat.readThread` fails without the parent: the room is read.
            assert_eq!(labels(&gone, true), ["Open room", "Mark room as read"]);
            // A parent dropped for its weight that the user follows: still
            // unfollowed from its row.
            let mut dropped = gone.clone();
            dropped.following = true;
            assert_eq!(
                labels(&dropped, true),
                ["Open room", "Mark room as read", "Unfollow thread"]
            );
            let mut kept = followed.clone();
            kept.kept = true;
            kept.unread = None;
            assert_eq!(
                labels(&kept, true),
                ["Open room", "Remove from sidebar", "Unfollow thread"]
            );
            // Starring comes before keeping; a placeholder row can only be
            // unstarred.
            let star_labels = |t: &ThreadListItem| -> Vec<String> {
                thread_menu(t, true, true, None)
                    .into_iter()
                    .filter_map(|e| match e {
                        MenuEntry::Item(i) => Some(i.label),
                        _ => None,
                    })
                    .collect()
            };
            assert_eq!(
                star_labels(&kept),
                [
                    "Open room",
                    "Add thread to Favorites",
                    "Remove from sidebar",
                    "Unfollow thread"
                ]
            );
            let mut starred = kept.clone();
            starred.starred = true;
            assert_eq!(
                star_labels(&starred)[1..2],
                ["Remove thread from Favorites"]
            );
            let mut gone_starred = gone.clone();
            assert!(!star_labels(&gone_starred).contains(&"Add thread to Favorites".to_owned()));
            gone_starred.starred = true;
            assert!(
                star_labels(&gone_starred).contains(&"Remove thread from Favorites".to_owned())
            );

            let (rid, tmid) = ("r0000".to_owned(), "t000".to_owned());
            let act = |act| Message::ThreadAct {
                rid: rid.clone(),
                tmid: tmid.clone(),
                act,
            };
            let sb = &mut fx.sidebar;
            assert!(matches!(
                sb.update(Message::OpenThread { rid: rid.clone(), tmid: tmid.clone() }),
                Out::OpenThread { rid, tmid, head: false } if rid == "r0000" && tmid == "t000"
            ));
            assert!(
                matches!(sb.update(act(ThreadAct::OpenRoom)), Out::OpenRoom(r) if r == "r0000")
            );
            assert!(matches!(
                sb.update(act(ThreadAct::MarkRead)),
                Out::ThreadCall {
                    call: ThreadCall::MarkRead,
                    ..
                }
            ));
            assert!(matches!(
                sb.update(act(ThreadAct::MarkRoomRead)),
                Out::ThreadCall {
                    rid,
                    call: ThreadCall::MarkRoomRead,
                    ..
                } if rid == "r0000"
            ));
            assert!(matches!(
                sb.update(act(ThreadAct::Unfollow)),
                Out::ThreadCall {
                    call: ThreadCall::Unfollow,
                    ..
                }
            ));
            assert!(matches!(
                sb.update(act(ThreadAct::Keep)),
                Out::KeepThread { keep: true, .. }
            ));
            assert!(matches!(
                sb.update(act(ThreadAct::Unkeep)),
                Out::KeepThread { keep: false, .. }
            ));
            assert!(matches!(
                sb.update(act(ThreadAct::Star)),
                Out::StarThread { rid, tmid, on: true } if rid == "r0000" && tmid == "t000"
            ));
            assert!(matches!(
                sb.update(act(ThreadAct::Unstar)),
                Out::StarThread { on: false, .. }
            ));
        }

        /// The row's menu depends on more than its props: a change of the
        /// kept flag, the read state or the "keep" availability rebuilds it.
        #[test]
        fn thread_row_key_covers_the_menu_state() {
            use rustket_core::config::ThreadsMode;
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 2, 0);
            fx.refresh();
            let mut tree = Tree::new(fx.view().as_widget());
            assert_eq!(fx.diff(&mut tree), (0, 0));
            // Keeping becomes available (mode change): both rows rebuilt.
            fx.prefs.sidebar_threads = ThreadsMode::UnreadKept;
            fx.ws.set_thread_config(ThreadsMode::UnreadKept, []);
            assert_eq!(fx.diff(&mut tree), (1, 2));
            // One thread kept: its row only.
            fx.ws
                .set_thread_config(ThreadsMode::UnreadKept, [("r0000", "t001")]);
            assert_eq!(fx.diff(&mut tree), (1, 1));
            // Starring becomes available: both rows rebuilt.
            fx.ws.set_starred_threads(true);
            assert_eq!(fx.diff(&mut tree), (1, 2));
        }

        /// Favorites with starred threads: a refresh in its header menu, an
        /// unread dot while collapsed.
        #[test]
        fn favorites_with_starred_threads() {
            use rustket_core::config::ThreadsMode;
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            fx.ws.set_thread_config(ThreadsMode::Off, []);
            fx.ws.set_starred_threads(true);
            fx.ws.set_thread_starred("r0000", "t", true);
            fx.refresh();
            let menus = header_menus(&fx);
            let refresh = |m: &Message| matches!(m, Message::Header(HeaderAct::RefreshStarred));
            assert_eq!(items(menu_of(&menus, "favorites"), refresh).len(), 1);
            assert!(items(menu_of(&menus, "channels"), refresh).is_empty());
            assert!(matches!(
                fx.sidebar
                    .update(Message::Header(HeaderAct::RefreshStarred)),
                Out::RefreshStarred
            ));
            let fav = fx
                .sidebar
                .sections
                .iter()
                .find(|s| s.is(SectionKind::Favorites))
                .unwrap()
                .clone();
            assert!(collapsed_unread_status(&fav).is_none());
            let mut s = sub("r0000", "r0000", RoomType::Channel);
            s.tunread = Some(vec!["t".into()]);
            fx.ws.apply_subscription(Change::Updated, s);
            fx.refresh();
            let fav = fx
                .sidebar
                .sections
                .iter()
                .find(|s| s.is(SectionKind::Favorites))
                .unwrap();
            assert!(fav.threads[0].unread.is_some());
            assert!(collapsed_unread_status(fav).is_some());
            // Its row opens the thread at its first message.
            let open = Message::OpenThread {
                rid: "r0000".into(),
                tmid: "t".into(),
            };
            assert!(matches!(
                fx.sidebar.update(open.clone()),
                Out::OpenThread { head: true, .. }
            ));
            // Starred threads not in Favorites: a Threads row again.
            fx.prefs.sidebar_starred_threads = false;
            fx.prefs.sidebar_threads = ThreadsMode::Unread;
            fx.ws.set_thread_config(ThreadsMode::Unread, []);
            fx.refresh();
            assert!(
                fx.sidebar
                    .sections
                    .iter()
                    .any(|s| s.threads.iter().any(|t| t.tmid == "t"))
            );
            assert!(matches!(
                fx.sidebar.update(open),
                Out::OpenThread { head: false, .. }
            ));
            fx.prefs.sidebar_starred_threads = true;
            fx.prefs.sidebar_threads = ThreadsMode::Off;
            fx.ws.set_thread_config(ThreadsMode::Off, []);
            // Without tracking there is no refresh.
            fx.ws.set_starred_threads(false);
            fx.refresh();
            let menus = header_menus(&fx);
            assert!(menus.iter().all(|(_, m)| items(m, refresh).is_empty()));
        }

        fn set_flags(ws: &mut Workspace, edits: &[FlagEdit]) {
            let mut overlay = ws.flag_overlay().clone();
            for e in edits {
                overlay.edit(ws.flag_blob(), e, 1_000, "dev").unwrap();
            }
            ws.set_flag_overlay(overlay);
        }

        fn item_labels(menu: &[MenuEntry<Message>]) -> Vec<String> {
            menu.iter()
                .filter_map(|e| match e {
                    MenuEntry::Item(i) => Some(i.label.clone()),
                    _ => None,
                })
                .collect()
        }

        /// Room rows: the flag mark (named by the user), a context menu with
        /// Favorites and the flag block, mapped to outputs; none for
        /// omnichannel rows.
        #[test]
        fn room_row_menu_flag_items() {
            use rustket_core::flags::FlagColor::{Blue, Red};
            use rustket_ui::widget::FlagMark;
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            set_flags(
                &mut fx.ws,
                &[
                    FlagEdit::Room {
                        rid: "r0001".into(),
                        color: Some(Red),
                    },
                    FlagEdit::Rename {
                        color: Red,
                        name: Some("Urgent".into()),
                    },
                ],
            );
            fx.refresh();
            let section = fx
                .sidebar
                .sections
                .iter()
                .find(|s| s.id == SectionId::Flag(Red))
                .unwrap()
                .clone();
            assert_eq!(section_title(&section), "Urgent");
            let item = section.items[0].clone();
            assert_eq!(item.rid, "r0001");
            let c = ctx(&fx);
            let p = fx.sidebar.row_props(&item, &c);
            assert_eq!(p.flag, Some(FlagMark::new(Red.index(), "Urgent")));
            let menu = RoomMenu::of(&item, &fx.ws);
            let entries = menu.entries(&item.rid, &fx.ws);
            assert_eq!(
                item_labels(&entries),
                [
                    "Add to favorites",
                    "Urgent",
                    "Orange",
                    "Yellow",
                    "Green",
                    "Blue",
                    "Purple",
                    "Remove flag"
                ]
            );
            let checked: Vec<_> = items(&entries, |_| true)
                .into_iter()
                .filter(|i| i.checked == Some(true))
                .map(|i| i.swatch)
                .collect();
            assert_eq!(checked, [Some(Red.index())]);
            // An unflagged room has nothing to remove; its row has no mark.
            let plain = fx
                .sidebar
                .sections
                .iter()
                .flat_map(|s| &s.items)
                .find(|i| i.rid == "r0000")
                .unwrap()
                .clone();
            assert!(fx.sidebar.row_props(&plain, &c).flag.is_none());
            let plain_menu = RoomMenu::of(&plain, &fx.ws).entries("r0000", &fx.ws);
            assert!(!item_labels(&plain_menu).contains(&"Remove flag".to_owned()));
            // The row key follows the flag.
            assert_ne!(
                row_key("r0001", &p),
                row_key("r0001", &fx.sidebar.row_props(&plain, &c))
            );
            // Outputs.
            assert!(matches!(
                fx.sidebar.update(Message::RoomAct {
                    rid: "r0001".into(),
                    act: RoomAct::Flag(Some(Blue)),
                }),
                Out::Flag(FlagEdit::Room { rid, color: Some(Blue) }) if rid == "r0001"
            ));
            assert!(matches!(
                fx.sidebar.update(Message::RoomAct {
                    rid: "r0001".into(),
                    act: RoomAct::Flag(None),
                }),
                Out::Flag(FlagEdit::Room { color: None, .. })
            ));
            assert!(matches!(
                fx.sidebar.update(Message::RoomAct {
                    rid: "r0000".into(),
                    act: RoomAct::Favorite(true),
                }),
                Out::Favorite { rid, on: true } if rid == "r0000"
            ));
            // A favorite offers removal.
            let mut fav = plain.clone();
            fav.favorite = true;
            let labels = item_labels(&RoomMenu::of(&fav, &fx.ws).entries("r0000", &fx.ws));
            assert_eq!(labels[0], "Remove from favorites");
            // Omnichannel rows keep their own actions.
            let mut omni = plain.clone();
            omni.kind = RoomKind::Omnichannel;
            assert!(
                RoomMenu::of(&omni, &fx.ws)
                    .entries("r0000", &fx.ws)
                    .is_empty()
            );
            // Renaming the color renames the mark.
            set_flags(
                &mut fx.ws,
                &[FlagEdit::Rename {
                    color: Red,
                    name: None,
                }],
            );
            fx.refresh();
            let item = fx
                .sidebar
                .sections
                .iter()
                .find(|s| s.id == SectionId::Flag(Red))
                .unwrap()
                .items[0]
                .clone();
            let p = fx.sidebar.row_props(&item, &ctx(&fx));
            assert_eq!(p.flag, Some(FlagMark::new(Red.index(), "Red")));
        }

        /// Thread rows: the flag block after the other items, mapped to a
        /// thread edit; the mark on the row.
        #[test]
        fn thread_row_flag_items() {
            use rustket_core::flags::FlagColor::Green;
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 1, 0);
            fx.refresh();
            let t = fx.sidebar.sections[0].threads[0].clone();
            let menu = thread_menu(&t, false, false, Some(fx.ws.flags()));
            assert_eq!(
                item_labels(&menu),
                [
                    "Open room",
                    "Mark as read",
                    "Red",
                    "Orange",
                    "Yellow",
                    "Green",
                    "Blue",
                    "Purple"
                ]
            );
            assert!(
                menu.iter()
                    .any(|e| matches!(e, MenuEntry::Header(h) if h == "Flag"))
            );
            let green = items(&menu, |m| {
                matches!(
                    m,
                    Message::ThreadAct {
                        act: ThreadAct::Flag(Some(Green)),
                        ..
                    }
                )
            });
            assert_eq!(green.len(), 1);
            assert!(matches!(
                fx.sidebar.update(green[0].on_select.clone()),
                Out::Flag(FlagEdit::Thread { rid, tmid, color: Some(Green) })
                    if rid == "r0000" && tmid == "t000"
            ));
            assert!(crate::workspace::flag_menu::can_flag_thread(
                &fx.ws, "r0000", "t000"
            ));
            set_flags(
                &mut fx.ws,
                &[FlagEdit::Thread {
                    rid: "r0000".into(),
                    tmid: "t000".into(),
                    color: Some(Green),
                }],
            );
            fx.refresh();
            let flagged = fx
                .sidebar
                .sections
                .iter()
                .find(|s| s.id == SectionId::Flag(Green))
                .unwrap()
                .threads[0]
                .clone();
            assert_eq!(flagged.flag, Some(Green));
            assert_eq!(
                thread_row_props(&flagged, &ctx(&fx)).flag.map(|f| f.index),
                Some(Green.index())
            );
            let menu = thread_menu(&flagged, false, false, Some(fx.ws.flags()));
            assert_eq!(
                item_labels(&menu).last().map(String::as_str),
                Some("Remove flag")
            );
        }

        /// A flag section's header offers "Rename flag…", which opens the
        /// settings at that flag; other sections do not.
        #[test]
        fn flag_header_menu_items() {
            use rustket_core::flags::FlagColor::Purple;
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            set_flags(
                &mut fx.ws,
                &[FlagEdit::Room {
                    rid: "r0002".into(),
                    color: Some(Purple),
                }],
            );
            fx.refresh();
            let menus = header_menus(&fx);
            let rename = |m: &Message| matches!(m, Message::Header(HeaderAct::RenameFlag(_)));
            let items_ = items(menu_of(&menus, "flag:purple"), rename);
            assert_eq!(items_.len(), 1);
            assert_eq!(items_[0].label, "Rename flag…");
            assert!(items(menu_of(&menus, "channels"), rename).is_empty());
            assert!(matches!(
                fx.sidebar.update(items_[0].on_select.clone()),
                Out::OpenSettings {
                    ungroup: None,
                    flag: Some(Purple)
                }
            ));
            // Flag sections sort and collapse like any other.
            let menu = menu_of(&menus, "flag:purple");
            assert!(
                !items(menu, |m| matches!(
                    layout_edit(m),
                    Some(LayoutEdit::SetSort { .. })
                ))
                .is_empty()
            );
            assert!(
                !items(menu, |m| matches!(
                    m,
                    Message::Toggle(SectionId::Flag(Purple))
                ))
                .is_empty()
            );
        }

        /// Content height of the list, thread rows included.
        fn total_len(sb: &Sidebar) -> f32 {
            let rows: usize = sb.sections.iter().map(Section::len).sum();
            sb.sections.len() as f32 * HEADER_H + rows as f32 * row_height(Density::Extended)
        }

        fn first_keyed(tree: &Tree) -> Option<&Tree> {
            if rustket_ui::widget::keyed_list_keys::<u64>(tree).is_some() {
                return Some(tree);
            }
            tree.children.iter().find_map(first_keyed)
        }

        /// The header menu of each listed section, keyed by its config id.
        fn header_menus(fx: &Fx) -> Vec<(String, Vec<MenuEntry<Message>>)> {
            let layout = rustket_core::sidebar_layout::Layout::from_prefs(&fx.prefs);
            let listed: Vec<(&Section, bool)> = fx.sidebar.listed_with(&fx.collapsed).collect();
            let ids: Vec<&SectionId> = listed.iter().map(|(s, _)| &s.id).collect();
            listed
                .iter()
                .enumerate()
                .map(|(i, (s, c))| {
                    let menu = fx
                        .sidebar
                        .header_menu_at(s, i, &ids, *c, &layout, &fx.prefs);
                    (s.id.as_config_str(), menu)
                })
                .collect()
        }

        fn menu_of<'m>(
            menus: &'m [(String, Vec<MenuEntry<Message>>)],
            id: &str,
        ) -> &'m [MenuEntry<Message>] {
            &menus.iter().find(|(i, _)| i == id).unwrap().1
        }

        /// The enabled items whose message matches `pred`, with their
        /// checked state.
        fn items(
            menu: &[MenuEntry<Message>],
            pred: impl Fn(&Message) -> bool,
        ) -> Vec<&rustket_ui::widget::MenuItem<Message>> {
            menu.iter()
                .filter_map(|e| match e {
                    MenuEntry::Item(i) if pred(&i.on_select) => Some(i),
                    _ => None,
                })
                .collect()
        }

        fn layout_edit(m: &Message) -> Option<&LayoutEdit> {
            match m {
                Message::Header(HeaderAct::Layout(e)) => Some(e),
                _ => None,
            }
        }

        /// Drops resolve their stable header keys against the current
        /// sections; vanished sections and own slots do nothing.
        #[test]
        fn reorder_maps_keys_to_section_ids() {
            let mut fx = Fx::with_rooms(3);
            fx.refresh();
            let channels = SectionId::from(SectionKind::Channels);
            let dms = SectionId::from(SectionKind::DirectMessages);
            let unread = SectionId::from(SectionKind::Unread);
            let mut drop = |dragged: &SectionId, before: Option<&SectionId>| match fx
                .sidebar
                .update(Message::Reorder {
                    dragged: section_key(dragged),
                    before: before.map(section_key),
                }) {
                Out::Layout(e) => Some(e),
                Out::None => None,
                other => panic!("{other:?}"),
            };
            assert_eq!(
                drop(&dms, Some(&channels)),
                Some(LayoutEdit::MoveTo {
                    id: dms.clone(),
                    anchor: channels.clone(),
                    after: false
                })
            );
            assert_eq!(
                drop(&channels, None),
                Some(LayoutEdit::MoveTo {
                    id: channels.clone(),
                    anchor: dms.clone(),
                    after: true
                })
            );
            assert_eq!(drop(&dms, None), None);
            assert_eq!(drop(&dms, Some(&dms)), None);
            // Not listed (no unread rooms): gone since the drag started.
            assert_eq!(drop(&unread, Some(&channels)), None);
            assert_eq!(drop(&channels, Some(&unread)), None);
            fx.sidebar.filter = "r0".into();
            assert!(matches!(
                fx.sidebar.update(Message::Reorder {
                    dragged: section_key(&dms),
                    before: Some(section_key(&channels)),
                }),
                Out::None
            ));
            assert!(matches!(
                fx.sidebar.update(Message::AutoScroll(-8.0)),
                Out::ScrollBy(dy) if dy == -8.0
            ));
        }

        /// The drag handles sit on the built headers: dragging the DM header
        /// above Channels publishes the matching drop.
        #[test]
        fn dragging_a_header_reorders_sections() {
            use iced::advanced::widget::{Id, Operation};
            use iced::{Point, Rectangle, Size, Vector, mouse};
            use iced_runtime::user_interface::{Cache, UserInterface};

            struct ListTop(Option<f32>);
            impl Operation for ListTop {
                fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                    operate(self);
                }
                fn scrollable(
                    &mut self,
                    id: Option<&Id>,
                    _bounds: Rectangle,
                    content: Rectangle,
                    _translation: Vector,
                    _state: &mut dyn iced::advanced::widget::operation::Scrollable,
                ) {
                    if id == Some(&Id::new(LIST_ID)) {
                        self.0 = Some(content.y);
                    }
                }
            }

            let mut fx = Fx::with_rooms(3);
            fx.refresh();
            let mut r = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                iced::Pixels(rustket_ui::theme::TEXT_BODY),
            ));
            let mut ui =
                UserInterface::build(fx.view(), Size::new(300.0, 800.0), Cache::default(), &mut r);
            let mut probe = ListTop(None);
            ui.operate(&r, &mut probe);
            let top = probe.0.unwrap();
            let row_h = row_height(fx.prefs.density);
            let dm_header = Point::new(150.0, top + HEADER_H + 3.0 * row_h + HEADER_H / 2.0);
            let above = Point::new(150.0, top + 4.0);
            let mut msgs = Vec::new();
            let ev = |e| iced::Event::Mouse(e);
            for (at, e) in [
                (
                    dm_header,
                    mouse::Event::CursorMoved {
                        position: dm_header,
                    },
                ),
                (dm_header, mouse::Event::ButtonPressed(mouse::Button::Left)),
                (above, mouse::Event::CursorMoved { position: above }),
                (above, mouse::Event::ButtonReleased(mouse::Button::Left)),
            ] {
                ui.update(
                    &[ev(e)],
                    mouse::Cursor::Available(at),
                    &mut r,
                    &mut iced::advanced::clipboard::Null,
                    &mut msgs,
                );
            }
            drop(ui);
            let reorders: Vec<_> = msgs
                .into_iter()
                .filter(|m| !matches!(m, Message::Scrolled(_) | Message::AutoScroll(_)))
                .collect();
            let [m @ Message::Reorder { .. }] = reorders.as_slice() else {
                panic!("{reorders:?}");
            };
            let out = fx.sidebar.update(m.clone());
            assert!(
                matches!(
                    &out,
                    Out::Layout(LayoutEdit::MoveTo { id, anchor, after: false })
                        if *id == SectionId::from(SectionKind::DirectMessages)
                            && *anchor == SectionId::from(SectionKind::Channels)
                ),
                "{out:?}"
            );
        }

        /// Move up/down anchor on the visible neighbours (empty sections in
        /// between are skipped), built with the menu; the ends are disabled.
        #[test]
        fn header_menu_moves_next_to_visible_neighbours() {
            let mut fx = Fx::with_rooms(3);
            fx.refresh();
            let menus = header_menus(&fx);
            assert_eq!(
                menus.iter().map(|(i, _)| i.as_str()).collect::<Vec<_>>(),
                ["channels", "direct_messages"]
            );
            let moves = |id: &str| -> Vec<(LayoutEdit, bool)> {
                items(menu_of(&menus, id), |m| {
                    matches!(layout_edit(m), Some(LayoutEdit::MoveTo { .. }))
                })
                .into_iter()
                .map(|i| (layout_edit(&i.on_select).unwrap().clone(), i.disabled))
                .collect()
            };
            let channels = SectionId::from(SectionKind::Channels);
            let dms = SectionId::from(SectionKind::DirectMessages);
            let [(_, up_off), (down, down_off)] = moves("channels").try_into().unwrap();
            assert!(up_off && !down_off);
            assert_eq!(
                down,
                LayoutEdit::MoveTo {
                    id: channels.clone(),
                    anchor: dms.clone(),
                    after: true
                }
            );
            let [(up, up_off), (_, down_off)] = moves("direct_messages").try_into().unwrap();
            assert!(!up_off && down_off);
            assert_eq!(
                up,
                LayoutEdit::MoveTo {
                    id: dms.clone(),
                    anchor: channels.clone(),
                    after: false
                }
            );
            // The click carries the edit; the app applies it.
            let out = fx
                .sidebar
                .update(Message::Header(HeaderAct::Layout(down.clone())));
            assert!(matches!(&out, Out::Layout(e) if *e == down));
            rustket_core::sidebar_layout::apply(&mut fx.prefs, down);
            fx.refresh();
            let order: Vec<String> = fx
                .sidebar
                .listed_with(&fx.collapsed)
                .map(|(s, _)| s.id.as_config_str())
                .collect();
            assert_eq!(order, ["direct_messages", "channels"]);
            // Search results cannot be moved.
            fx.sidebar.filter = "r".into();
            fx.refresh();
            let menus = header_menus(&fx);
            assert!(
                items(menu_of(&menus, "channels"), |m| matches!(
                    layout_edit(m),
                    Some(LayoutEdit::MoveTo { .. })
                ))
                .iter()
                .all(|i| i.disabled)
            );
        }

        /// Sort, "Use default", unread-first and Threads mode items map to
        /// the right edits; the current choices are checked.
        #[test]
        fn header_menu_sort_and_mode_items() {
            use rustket_core::config::{SidebarSort, ThreadsMode};
            use rustket_core::sidebar_layout::apply;
            let mut fx = Fx::with_rooms(3);
            fx.prefs.sidebar_threads = ThreadsMode::Unread;
            fx.ws.set_thread_config(ThreadsMode::Unread, []);
            fx.refresh();
            let menus = header_menus(&fx);
            // Shown with no rows while the mode is on.
            assert_eq!(menus[0].0, "threads");
            let threads = SectionId::from(SectionKind::Threads);
            let channels = SectionId::from(SectionKind::Channels);
            let sorts = |menu: &[MenuEntry<Message>]| -> Vec<(Option<SidebarSort>, bool)> {
                items(menu, |m| {
                    matches!(layout_edit(m), Some(LayoutEdit::SetSort { .. }))
                })
                .into_iter()
                .map(|i| match layout_edit(&i.on_select) {
                    Some(LayoutEdit::SetSort { sort, .. }) => (*sort, i.checked == Some(true)),
                    _ => unreachable!(),
                })
                .collect()
            };
            assert_eq!(
                sorts(menu_of(&menus, "channels")),
                [
                    (Some(SidebarSort::Activity), true),
                    (Some(SidebarSort::ActivityAsc), false),
                    (Some(SidebarSort::Alphabetical), false),
                ]
            );
            let unread_first = |menu: &[MenuEntry<Message>]| {
                items(menu, |m| {
                    matches!(layout_edit(m), Some(LayoutEdit::SetUnreadFirst { .. }))
                })
                .into_iter()
                .map(|i| (layout_edit(&i.on_select).unwrap().clone(), i.checked))
                .collect::<Vec<_>>()
            };
            assert_eq!(
                unread_first(menu_of(&menus, "threads")),
                [(
                    LayoutEdit::SetUnreadFirst {
                        id: threads.clone(),
                        on: Some(false)
                    },
                    Some(true)
                )]
            );
            assert_eq!(
                unread_first(menu_of(&menus, "channels")),
                [(
                    LayoutEdit::SetUnreadFirst {
                        id: channels.clone(),
                        on: Some(true)
                    },
                    Some(false)
                )]
            );
            let modes: Vec<(ThreadsMode, bool)> = items(menu_of(&menus, "threads"), |m| {
                matches!(layout_edit(m), Some(LayoutEdit::SetThreadsMode(_)))
            })
            .into_iter()
            .map(|i| match layout_edit(&i.on_select) {
                Some(LayoutEdit::SetThreadsMode(m)) => (*m, i.checked == Some(true)),
                _ => unreachable!(),
            })
            .collect();
            assert_eq!(
                modes,
                [
                    (ThreadsMode::Unread, true),
                    (ThreadsMode::UnreadKept, false),
                    (ThreadsMode::Following, false),
                    (ThreadsMode::Off, false),
                ]
            );
            // "Show at most": the offered limits, the current one checked.
            let limits = |menu: &[MenuEntry<Message>]| -> Vec<(u32, bool)> {
                items(menu, |m| {
                    matches!(layout_edit(m), Some(LayoutEdit::SetThreadsLimit(_)))
                })
                .into_iter()
                .map(|i| match layout_edit(&i.on_select) {
                    Some(LayoutEdit::SetThreadsLimit(n)) => (*n, i.checked == Some(true)),
                    _ => unreachable!(),
                })
                .collect()
            };
            assert_eq!(
                limits(menu_of(&menus, "threads")),
                [
                    (5, false),
                    (10, false),
                    (20, true),
                    (50, false),
                    (100, false),
                    (0, false),
                ]
            );
            assert!(limits(menu_of(&menus, "channels")).is_empty());
            let mut custom = fx.prefs.clone();
            custom.sidebar_threads_limit = 30;
            let layout = rustket_core::sidebar_layout::Layout::from_prefs(&custom);
            let listed: Vec<(&Section, bool)> = fx.sidebar.listed_with(&fx.collapsed).collect();
            let ids: Vec<&SectionId> = listed.iter().map(|(s, _)| &s.id).collect();
            let menu = fx
                .sidebar
                .header_menu_at(listed[0].0, 0, &ids, false, &layout, &custom);
            assert_eq!(
                limits(&menu)
                    .into_iter()
                    .filter(|(_, c)| *c)
                    .collect::<Vec<_>>(),
                [(30, true)]
            );
            assert!(matches!(
                fx.sidebar.update(Message::Header(HeaderAct::Refresh)),
                Out::RefreshThreads
            ));
            assert!(matches!(
                fx.sidebar.update(Message::Header(HeaderAct::OpenSettings)),
                Out::OpenSettings {
                    ungroup: None,
                    flag: None
                }
            ));

            // An override: checked, and "Use default" offered.
            let alpha = LayoutEdit::SetSort {
                id: channels.clone(),
                sort: Some(SidebarSort::Alphabetical),
            };
            assert!(apply(&mut fx.prefs, alpha).changed);
            fx.refresh();
            let menus = header_menus(&fx);
            assert_eq!(
                sorts(menu_of(&menus, "channels")),
                [
                    (Some(SidebarSort::Activity), false),
                    (Some(SidebarSort::ActivityAsc), false),
                    (Some(SidebarSort::Alphabetical), true),
                    (None, false),
                ]
            );
            assert_eq!(
                sorts(menu_of(&menus, "direct_messages")).len(),
                3,
                "no override"
            );
        }

        /// An override equal to the default does not change the resolved
        /// layout, yet the menus must offer "Default (…)": the body is
        /// rebuilt (its rows are not).
        #[test]
        fn a_sort_override_equal_to_the_default_rebuilds_the_body() {
            use rustket_core::config::SidebarSort;
            use rustket_core::sidebar_layout::apply;
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            fx.refresh();
            let mut tree = Tree::new(fx.view().as_widget());
            assert_eq!(fx.diff(&mut tree), (0, 0));
            let channels = SectionId::from(SectionKind::Channels);
            let same = LayoutEdit::SetSort {
                id: channels,
                sort: Some(SidebarSort::Activity),
            };
            assert!(apply(&mut fx.prefs, same).changed);
            assert_eq!(fx.diff(&mut tree), (1, 0));
            let menus = header_menus(&fx);
            let defaults = items(menu_of(&menus, "channels"), |m| {
                matches!(layout_edit(m), Some(LayoutEdit::SetSort { sort: None, .. }))
            });
            assert_eq!(defaults.len(), 1);
            assert_eq!(defaults[0].label, "Default (Newest first)");
        }

        /// While filtering the header menu offers Collapse/Expand for the
        /// search's own state (a section collapsed before shows expanded),
        /// but no moves.
        #[test]
        fn header_menu_while_filtering_collapses_for_the_search() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            let channels = SectionId::from(SectionKind::Channels);
            fx.collapsed.insert(channels.collapse_key().into_owned());
            fx.refresh();
            let toggle_label = |fx: &Fx| {
                let menus = header_menus(fx);
                let toggles = items(menu_of(&menus, "channels"), |m| {
                    matches!(m, Message::Toggle(_))
                });
                assert_eq!(toggles.len(), 1);
                toggles[0].label.clone()
            };
            assert_eq!(toggle_label(&fx), "Expand");
            fx.sidebar.update(Message::Filter("r0".into()));
            fx.refresh();
            assert_eq!(toggle_label(&fx), "Collapse");
            fx.sidebar.update(Message::Toggle(channels));
            assert_eq!(toggle_label(&fx), "Expand");
            let menus = header_menus(&fx);
            assert!(
                items(menu_of(&menus, "channels"), |m| {
                    matches!(layout_edit(m), Some(LayoutEdit::MoveTo { .. }))
                })
                .iter()
                .all(|i| i.disabled),
                "no moves while filtering"
            );
        }

        /// The arrows work while filtering: a section collapsed during the
        /// search stays collapsed for it (Alt+Up/Down and reveal skip it),
        /// the persisted state is untouched, and clearing the search brings
        /// it back.
        #[test]
        fn sections_collapse_during_a_search_without_saving() {
            let mut fx = Fx::with_rooms(3);
            let channels = SectionId::from(SectionKind::Channels);
            let dms = SectionId::from(SectionKind::DirectMessages);
            let dm_key = dms.collapse_key().into_owned();
            // Direct messages collapsed before the search.
            fx.collapsed.insert(dm_key.clone());
            let saved = fx.collapsed.clone();
            let listed = |fx: &Fx| -> Vec<(String, bool)> {
                fx.sidebar
                    .listed_with(&fx.collapsed)
                    .map(|(s, c)| (s.id.as_config_str(), c))
                    .collect()
            };
            let steps = |fx: &Fx| -> Vec<String> {
                crate::omnichannel::sidebar::step_order(
                    &fx.sid,
                    &fx.ws,
                    &fx.sidebar.sections,
                    fx.sidebar.collapsed(&fx.collapsed),
                )
                .iter()
                .map(|i| i.rid.clone())
                .collect()
            };
            fx.sidebar.update(Message::Filter("r000".into()));
            fx.refresh();
            assert_eq!(listed(&fx), [("channels".to_owned(), false)]);
            assert_eq!(steps(&fx), ["r0000", "r0001", "r0002"]);
            // "b" matches the DM (bob) too: it shows its matches although
            // collapsed before the search.
            fx.sidebar.update(Message::Filter("b".into()));
            fx.refresh();
            assert_eq!(listed(&fx), [("direct_messages".to_owned(), false)]);
            assert_eq!(steps(&fx), ["dm"]);
            fx.sidebar.update(Message::Filter("r000".into()));
            fx.refresh();
            // The arrow collapses it for this search only.
            assert!(matches!(
                fx.sidebar.update(Message::Toggle(channels.clone())),
                Out::None
            ));
            assert_eq!(fx.collapsed, saved);
            assert_eq!(listed(&fx), [("channels".to_owned(), true)]);
            assert!(steps(&fx).is_empty());
            fx.sidebar.viewport = Some((0.0, 600.0, 1000.0));
            assert_eq!(
                fx.sidebar
                    .reveal_offset("r0002", Density::Extended, &fx.collapsed),
                None
            );
            // The header still counts the matches, under both schemes.
            let sec = &fx.sidebar.sections[0];
            assert_eq!(
                fx.sidebar.header_count(sec, IndicatorScheme::Rustket),
                Some(3)
            );
            assert_eq!(
                fx.sidebar.header_count(sec, IndicatorScheme::RocketChat),
                Some(3)
            );
            // Refining the query keeps it collapsed.
            fx.sidebar.update(Message::Filter("r0001".into()));
            fx.refresh();
            assert_eq!(listed(&fx), [("channels".to_owned(), true)]);
            assert_eq!(
                fx.sidebar
                    .header_count(&fx.sidebar.sections[0], IndicatorScheme::RocketChat),
                Some(1)
            );
            // Expanded again by its arrow.
            fx.sidebar.update(Message::Toggle(channels.clone()));
            assert_eq!(listed(&fx), [("channels".to_owned(), false)]);
            fx.sidebar.update(Message::Toggle(channels.clone()));
            // Clearing the search: the saved state again (Channels open, DMs
            // collapsed), and a new search starts expanded.
            fx.sidebar.update(Message::ClearFilter);
            fx.refresh();
            assert_eq!(
                listed(&fx),
                [
                    ("channels".to_owned(), false),
                    ("direct_messages".to_owned(), true)
                ]
            );
            assert_eq!(steps(&fx), ["r0000", "r0001", "r0002"]);
            assert_eq!(
                fx.sidebar
                    .header_count(&fx.sidebar.sections[0], IndicatorScheme::RocketChat),
                None
            );
            fx.sidebar.update(Message::Filter("r000".into()));
            fx.refresh();
            assert_eq!(listed(&fx), [("channels".to_owned(), false)]);
            // Erasing the query by hand clears it as well.
            fx.sidebar.update(Message::Toggle(channels.clone()));
            fx.sidebar.update(Message::Filter("  ".into()));
            fx.sidebar.update(Message::Filter("r000".into()));
            fx.refresh();
            assert_eq!(listed(&fx), [("channels".to_owned(), false)]);
            // Without a search the arrow saves the state as before.
            fx.sidebar.update(Message::ClearFilter);
            assert!(matches!(
                fx.sidebar.update(Message::Toggle(channels)),
                Out::ToggleSection(k) if k == "sidebar.channels"
            ));
        }

        /// The omnichannel groups follow the same rule in the drawn view: a
        /// group collapsed before the search shows its matches, its arrow
        /// collapses it for the search only, and the header counts the
        /// matches under the Rocket.Chat scheme.
        #[test]
        fn omnichannel_groups_collapse_during_a_search() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            fx.sid = ServerId("omni-sidebar-search-test".into());
            fx.prefs.indicator_scheme = IndicatorScheme::RocketChat;
            let mut state = rustket_core::omnichannel::OmnichannelState::new();
            state.accessible = true;
            crate::omnichannel::shared::publish(&fx.sid, &state);
            fx.ws.apply_subscription(
                Change::Inserted,
                sub("lc", "visitor-zed", RoomType::Livechat),
            );
            let mut lc = room("lc", "visitor-zed", RoomType::Livechat, 1_700_000_500_000);
            lc.open = Some(true);
            fx.ws.apply_room(Change::Inserted, lc);
            let key = crate::omnichannel::sidebar::section_key(
                rustket_core::omnichannel::room_list::OmnichannelSectionKind::Open,
            );
            // Collapsed before the search.
            fx.collapsed.insert(key.to_owned());
            let saved = fx.collapsed.clone();
            fx.refresh();
            let texts = |fx: &Fx| crate::tree_probe::texts(fx.view());
            let shown = |fx: &Fx| texts(fx).iter().any(|t| t == "visitor-zed");
            // The text after the group's title: its count, if any.
            let after_title = |fx: &Fx| {
                let t = texts(fx);
                let i = t.iter().position(|t| t == "CHATS IN PROGRESS").unwrap();
                t.get(i + 1).cloned()
            };
            assert!(!shown(&fx));
            assert_ne!(after_title(&fx).as_deref(), Some("1"));
            fx.sidebar.update(Message::Filter("zed".into()));
            fx.refresh();
            assert!(shown(&fx), "{:?}", texts(&fx));
            assert_eq!(after_title(&fx).as_deref(), Some("1"));
            assert!(matches!(
                fx.sidebar
                    .update(Message::Omni(crate::omnichannel::sidebar::Msg::Toggle(
                        key.to_owned()
                    ))),
                Out::None
            ));
            assert_eq!(fx.collapsed, saved);
            assert!(!shown(&fx));
            assert_eq!(after_title(&fx).as_deref(), Some("1"));
            // Clearing the search: the saved state again.
            fx.sidebar.update(Message::ClearFilter);
            fx.refresh();
            assert!(!shown(&fx));
            assert_ne!(after_title(&fx).as_deref(), Some("1"));
            crate::omnichannel::shared::forget(&fx.sid);
        }

        /// The Threads loading progress shows only while the section is
        /// drawn expanded, also when collapsed just for a search.
        #[test]
        fn thread_progress_hides_when_collapsed_during_a_search() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 5, 0);
            fx.sidebar.set_thread_progress(Some((2, 9)));
            fx.sidebar.update(Message::Filter("TOPIC".into()));
            fx.refresh();
            let progress = |fx: &Fx| {
                crate::tree_probe::texts(fx.view())
                    .iter()
                    .any(|t| t == "2/9")
            };
            assert!(progress(&fx));
            fx.sidebar
                .update(Message::Toggle(SectionKind::Threads.into()));
            assert!(!progress(&fx));
            fx.prefs.indicator_scheme = IndicatorScheme::RocketChat;
            fx.refresh();
            assert!(!progress(&fx));
            fx.sidebar
                .update(Message::Toggle(SectionKind::Threads.into()));
            assert!(progress(&fx));
        }

        /// A collapsed section's rows are not built while filtering, and
        /// the body is rebuilt when the search's collapsed state changes.
        #[test]
        fn collapsing_during_a_search_rebuilds_the_body() {
            rust_i18n::set_locale("en");
            let mut fx = Fx::with_rooms(30);
            fx.sidebar.update(Message::Filter("r00".into()));
            fx.refresh();
            BUILDS.with(|b| b.set((0, 0)));
            let mut tree = Tree::new(fx.view().as_widget());
            let (_, rows) = BUILDS.with(std::cell::Cell::get);
            assert!(rows >= 10, "{rows}");
            fx.sidebar
                .update(Message::Toggle(SectionKind::Channels.into()));
            let (bodies, rows) = fx.diff(&mut tree);
            assert_eq!((bodies, rows), (1, 0));
        }

        /// While filtering a thread row matches by its own title, not by its
        /// room's name: the room is found, not dozens of its threads.
        #[test]
        fn search_finds_threads_by_their_title_only() {
            let mut fx = Fx::with_rooms(3);
            with_threads(&mut fx, 5, 0);
            fx.refresh();
            assert_eq!(threads(&fx.sidebar).len(), 5);
            fx.sidebar.update(Message::Filter("r0000".into()));
            fx.refresh();
            assert!(threads(&fx.sidebar).is_empty());
            assert!(
                fx.sidebar
                    .sections
                    .iter()
                    .any(|s| s.items.iter().any(|i| i.rid == "r0000"))
            );
            fx.sidebar.update(Message::Filter("TOPIC t003".into()));
            fx.refresh();
            assert_eq!(threads(&fx.sidebar), ["t003"]);
        }

        /// Unread offers Hide; a group offers Ungroup…, which opens the
        /// settings with the deletion to confirm.
        #[test]
        fn header_menu_hide_unread_and_ungroup() {
            use rustket_core::sidebar_layout::{GroupType, apply};
            let mut fx = Fx::with_rooms(3);
            fx.prefs.unread_on_top = true;
            apply(
                &mut fx.prefs,
                LayoutEdit::AddGroup {
                    name: "People".into(),
                    types: vec![GroupType::DirectMessages],
                },
            );
            let gid = fx.prefs.sidebar_groups[0].id.clone();
            let mut s = sub("r0001", "r0001", RoomType::Channel);
            s.unread = 2;
            s.alert = true;
            fx.ws.apply_subscription(Change::Updated, s);
            fx.refresh();
            let menus = header_menus(&fx);
            let unread = menu_of(&menus, "unread");
            assert!(
                items(unread, |m| matches!(
                    layout_edit(m),
                    Some(LayoutEdit::SetUnreadOnTop(false))
                ))
                .len()
                    == 1
            );
            assert!(
                items(unread, |m| matches!(
                    layout_edit(m),
                    Some(LayoutEdit::SetUnreadFirst { .. })
                ))
                .is_empty(),
                "always unread"
            );
            let catch_up = items(unread, |m| matches!(m, Message::Header(HeaderAct::CatchUp)));
            assert_eq!(catch_up.len(), 1);
            assert!(matches!(
                fx.sidebar.update(catch_up[0].on_select.clone()),
                Out::Inbox(crate::inbox::InboxKind::CatchUp)
            ));
            let group = menu_of(&menus, &format!("group:{gid}"));
            let ungroup = items(group, |m| {
                matches!(m, Message::Header(HeaderAct::Ungroup(_)))
            });
            assert!(ungroup.len() == 1 && ungroup[0].danger);
            assert!(matches!(
                fx.sidebar.update(ungroup[0].on_select.clone()),
                Out::OpenSettings {
                    ungroup: Some(id),
                    flag: None
                } if id == gid
            ));
            for (id, menu) in &menus {
                let n = items(menu, |m| {
                    matches!(m, Message::Header(HeaderAct::Ungroup(_)))
                })
                .len();
                assert_eq!(n, usize::from(id.starts_with("group:")), "{id}");
                let collapse = items(menu, |m| matches!(m, Message::Toggle(_))).len();
                assert_eq!(collapse, 1, "{id}");
            }
        }
    }

    #[test]
    fn typing_labels() {
        rust_i18n::set_locale("en");
        let l = |names: &[&str], count: usize| TypingLabel {
            usernames: names.iter().map(|s| (*s).to_owned()).collect(),
            count,
            activity: Activity::Typing,
        };
        assert_eq!(typing_text(&l(&["bob"], 1)), "bob is typing…");
        assert_eq!(
            typing_text(&l(&["bob", "eve"], 2)),
            "bob and eve are typing…"
        );
        assert_eq!(
            typing_text(&l(&["a", "b", "c"], 5)),
            "a, b, c and 2 others are typing…"
        );
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn previews() {
        rust_i18n::set_locale("en");
        let p = Preview {
            kind: PreviewKind::Text,
            i18n_key: "preview.text".into(),
            own: true,
            author: None,
            text: Some("hello".into()),
            system_type: None,
            ts: None,
        };
        assert_eq!(preview_text(&p), "You: hello");
        let p = Preview {
            kind: PreviewKind::Image,
            i18n_key: "preview.image".into(),
            own: false,
            author: Some("bob".into()),
            text: Some("cat.png".into()),
            system_type: None,
            ts: None,
        };
        assert_eq!(preview_text(&p), "bob: Image: cat.png");
        let p = Preview {
            kind: PreviewKind::System,
            i18n_key: "preview.system.unknown-type".into(),
            own: false,
            author: None,
            text: None,
            system_type: Some("unknown-type".into()),
            ts: None,
        };
        assert_eq!(preview_text(&p), "System message");
        // The room's last message, which the server keeps as removed.
        let m: rocketchat::models::Message = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "r", "msg": "", "t": "rm", "u": {"_id": "b", "username": "bob"}
        }))
        .unwrap();
        let ws = Workspace::new();
        let p = room_list::preview(&ws, &m, rocketchat::models::RoomType::Channel, false, false);
        assert_eq!(preview_text(&p), "bob: Message removed");
    }
}

#[cfg(test)]
mod pinned_tests {
    use super::*;
    use rustket_core::inbox::InboxCounts;

    /// The Activity row: direct mentions (red) beat group mentions
    /// (orange), unread threads only get a quiet dot.
    #[test]
    fn activity_badge_is_loud_only_for_mentions() {
        let c = |mentions, group_mentions, threads| InboxCounts {
            unread_rooms: 0,
            mentions,
            group_mentions,
            threads,
        };
        assert_eq!(activity_badge(&c(2, 3, 4)), Some((2, BadgeKind::Mention)));
        assert_eq!(
            activity_badge(&c(0, 3, 4)),
            Some((3, BadgeKind::GroupMention))
        );
        assert_eq!(activity_badge(&c(0, 0, 4)), Some((0, BadgeKind::Thread)));
        assert_eq!(activity_badge(&c(0, 0, 0)), None);
    }

    /// The pinned rows follow `sidebar_pinned_views`; the search field
    /// takes Enter, so it never reaches the catch-up view's keys.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn pinned_rows_follow_the_pref_and_search_keeps_enter() {
        let ws = Workspace::new();
        let images = Images::new(None);
        let collapsed = BTreeSet::new();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://localhost:3000").unwrap();
        let sb = Sidebar::default();
        let view = |prefs: &UiPrefs| -> Vec<String> {
            let ctx = SidebarCtx {
                server_id: &sid,
                server: &url,
                workspace: &ws,
                images: &images,
                prefs,
                collapsed: &collapsed,
                active_room: None,
                active_thread: None,
                inbox_open: None,
                later_open: false,
                drafts_open: false,
                search_open: false,
                now: Instant::now(),
            };
            crate::tree_probe::texts(sb.view(&ctx, iced::widget::space().into()))
        };
        let labels = [
            t!("inbox.all_unreads"),
            t!("inbox.activity"),
            t!("later.title"),
        ];
        let mut prefs = UiPrefs {
            sidebar_pinned_views: true,
            ..UiPrefs::default()
        };
        let shown = view(&prefs);
        assert!(labels.iter().all(|l| shown.iter().any(|t| t == l)));
        prefs.sidebar_pinned_views = false;
        let hidden = view(&prefs);
        assert!(!labels.iter().any(|l| hidden.iter().any(|t| t == l)));

        let ctx = SidebarCtx {
            server_id: &sid,
            server: &url,
            workspace: &ws,
            images: &images,
            prefs: &prefs,
            collapsed: &collapsed,
            active_room: None,
            active_thread: None,
            inbox_open: None,
            later_open: false,
            drafts_open: false,
            search_open: false,
            now: Instant::now(),
        };
        assert!(crate::tree_probe::key_captured(
            sb.view(&ctx, iced::widget::space().into()),
            SEARCH_INPUT_ID,
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Enter),
        ));
    }

    #[test]
    fn rows_open_their_views() {
        let mut s = Sidebar::default();
        assert!(matches!(
            s.update(Message::Inbox(crate::inbox::InboxKind::Activity)),
            Out::Inbox(crate::inbox::InboxKind::Activity)
        ));
        assert!(matches!(s.update(Message::Later), Out::Later));
    }

    /// The Later row counts overdue reminders in red; none, no badge.
    #[test]
    fn later_row_badge_counts_overdue_reminders() {
        assert_eq!(later_badge(0), None);
        assert_eq!(later_badge(3), Some((3, BadgeKind::Mention)));
    }
}

#[cfg(test)]
mod extracted_tests {
    use super::*;
    use rustket_core::room_list::Badge;
    use rustket_ui::widget::AvatarSource;

    const VARIANTS: [BadgeVariant; 5] = [
        BadgeVariant::Muted,
        BadgeVariant::Thread,
        BadgeVariant::Unread,
        BadgeVariant::GroupMention,
        BadgeVariant::Mention,
    ];

    fn badges() -> Vec<Badge> {
        let mut out = Vec::new();
        for count in [0, 3] {
            for dot in [false, true] {
                for variant in VARIANTS {
                    for highlighted in [false, true] {
                        out.push(Badge {
                            count,
                            variant,
                            dot,
                            highlighted,
                            mentions: 2,
                            group_mentions: 1,
                            threads: 1,
                        });
                    }
                }
            }
        }
        out
    }

    /// The props the sidebar row gets agree with `badge_kind`, the kind the
    /// collapsed headers and the help page read: the core kind, the core
    /// counter and the core bold name.
    #[test]
    fn row_badge_props_match_badge_kind() {
        for b in badges() {
            let mut p = RoomListItemProps::new(AvatarSource::initials("R", "r"), "r", ());
            set_row_badge(&mut p, &b);
            assert_eq!(p.badge_kind(), badge_kind(&b), "{b:?}");
            assert_eq!(p.badge_kind(), b.kind().map(widget_kind), "{b:?}");
            let shown = b.count > 0 || b.dot;
            assert_eq!(p.badge_count(), if shown { b.count as u32 } else { 0 });
            assert_eq!(p.is_bold(), b.highlighted, "{b:?}");
        }
    }

    #[test]
    fn thread_kinds_and_the_collapsed_dot() {
        for v in std::iter::once(None).chain(VARIANTS.map(Some)) {
            let t = ThreadListItem {
                unread: v,
                ..thread_item()
            };
            assert_eq!(thread_badge_kind(&t), thread_unread_kind(v));
            assert_eq!(thread_unread_kind(v), v.map(widget_kind));
        }
        assert_eq!(
            thread_unread_kind(Some(BadgeVariant::Thread)),
            Some(BadgeKind::Thread)
        );
        let all = VARIANTS.map(widget_kind);
        assert_eq!(
            all,
            [
                BadgeKind::Muted,
                BadgeKind::Thread,
                BadgeKind::Unread,
                BadgeKind::GroupMention,
                BadgeKind::Mention,
            ]
        );
        // The collapsed dot follows the core ranking; Muted is not counted.
        for n in 2..=all.len() {
            let got = collapsed_unread(all[..n].iter().copied().map(Some));
            assert_eq!(got, Some((all[n - 1], n - 1)));
        }
        assert_eq!(collapsed_unread([Some(BadgeKind::Muted)]), None);
        assert_eq!(collapsed_unread([]), None);
        for v in VARIANTS {
            assert_eq!(core_kind(widget_kind(v)), v);
        }
    }

    /// Item 14: the collapsed header counts counted rows only (muted rows
    /// out, thread rows in); its dot is the strongest counted kind.
    #[test]
    fn collapsed_header_counts_counted_rows() {
        assert_eq!(collapsed_unread([None, Some(BadgeKind::Muted)]), None);
        assert_eq!(
            collapsed_unread([
                Some(BadgeKind::Muted),
                Some(BadgeKind::Thread),
                None,
                Some(BadgeKind::Thread),
            ]),
            Some((BadgeKind::Thread, 2))
        );
        assert_eq!(
            collapsed_unread([Some(BadgeKind::GroupMention), Some(BadgeKind::Unread)]),
            Some((BadgeKind::GroupMention, 2))
        );
    }

    /// A thread whose parent says nothing has the panel's word, not a blank.
    #[test]
    fn a_thread_without_a_text_has_a_name() {
        let mut t = thread_item();
        assert_eq!(thread_title_text(&t), "t");
        t.title = rustket_core::room_list::ThreadTitle::Text(" ".into());
        assert_eq!(thread_title_text(&t), t!("room_panel.thread"));
    }

    fn thread_item() -> ThreadListItem {
        ThreadListItem {
            rid: "r".into(),
            tmid: "t".into(),
            room_name: "room".into(),
            room_kind: rustket_core::room_list::RoomKind::Channel,
            title: rustket_core::room_list::ThreadTitle::Text("t".into()),
            author: None,
            avatar: rustket_core::room_list::Avatar::Room {
                rid: "r".into(),
                etag: None,
            },
            tcount: 0,
            tlm: None,
            unread: None,
            kept: false,
            following: false,
            starred: false,
            flag: None,
        }
    }
}
