//! The room list: sections of rooms, each row with its indicator and preview,
//! computed by `rustket_core::room_list::compute` and converted here.

use std::collections::BTreeMap;

use rocketchat::ServerUrl;
use rustket_core::Workspace;
use rustket_core::config::{SidebarSort, UiPrefs};
use rustket_core::indicators::IndicatorScheme;
use rustket_core::room_list::{
    self as core, Avatar, Badge, BadgeVariant as CoreVariant, Preview, PreviewKind as CorePreview,
    RoomKind as CoreKind, RoomListItem, Section, SectionKind as CoreSection,
};
use rustket_core::timeline::{TimelineItem, WaitFor};

use super::account::PresenceStatus;
use super::text::{
    LocalizedText, MAX_ID_LEN, MAX_LABEL, TextLabel, TextValue, label, shown_label, shown_name,
    shown_text,
};

/// Avatar size asked of the server, in pixels: room-list avatars are drawn at
/// about 40 points on screens of up to three pixels per point.
pub(crate) const AVATAR_PX: u32 = 128;

/// Mobile-only key: the `text` argument as it is (a message preview without
/// "You:" or an author). Not in the desktop locales; the mobile generator adds it.
pub(crate) const KEY_VERBATIM: &str = "mobile.text";
/// Mobile-only key: an attachment kind with its name, `"%{label}: %{name}"`
/// (the desktop composes the same line without a key).
pub(crate) const KEY_NAMED: &str = "mobile.preview.named";

/// The room-list settings shared with the desktop (`UiPrefs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct RoomListPrefs {
    /// Sections per room type; otherwise one "Conversations" section.
    pub group_by_type: bool,
    /// An "Unread" section first.
    pub unread_on_top: bool,
    pub sort: RoomSort,
    /// Show real names instead of user names; `None` follows the server.
    pub real_names: Option<bool>,
}

impl From<&UiPrefs> for RoomListPrefs {
    fn from(ui: &UiPrefs) -> Self {
        Self {
            group_by_type: ui.group_by_type,
            unread_on_top: ui.unread_on_top,
            sort: ui.sidebar_sort.into(),
            real_names: ui.use_real_names,
        }
    }
}

impl RoomListPrefs {
    /// Writes these settings into the shared `UiPrefs` fields.
    pub(crate) fn apply(&self, ui: &mut UiPrefs) {
        ui.group_by_type = self.group_by_type;
        ui.unread_on_top = self.unread_on_top;
        ui.sidebar_sort = self.sort.into();
        ui.use_real_names = self.real_names;
    }
}

/// The order of rooms inside a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RoomSort {
    /// Newest activity first.
    Activity,
    /// Oldest activity first.
    ActivityAsc,
    Alphabetical,
}

impl From<SidebarSort> for RoomSort {
    fn from(s: SidebarSort) -> Self {
        match s {
            SidebarSort::Activity => Self::Activity,
            SidebarSort::ActivityAsc => Self::ActivityAsc,
            SidebarSort::Alphabetical => Self::Alphabetical,
        }
    }
}

impl From<RoomSort> for SidebarSort {
    fn from(s: RoomSort) -> Self {
        match s {
            RoomSort::Activity => Self::Activity,
            RoomSort::ActivityAsc => Self::ActivityAsc,
            RoomSort::Alphabetical => Self::Alphabetical,
        }
    }
}

/// The whole room list, published on every change while an observer is set.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomListSnapshot {
    /// Grows with every snapshot of this account.
    pub revision: u64,
    /// The filter it was computed with (`Account.set_room_filter`).
    pub filter: String,
    /// Computed after the account's first load of this sign-in was applied
    /// (a full load from the server: after a login, and after a restore
    /// from a saved account, whose start always loads in full). Until then
    /// an empty list means "not loaded yet", not "no rooms". Stays true
    /// through reconnects and suspensions of the same sign-in; false when
    /// signed out and for a new sign-in until its load. A list shown from
    /// saved data before the first sync (an offline cache, when there is
    /// one) is not loaded.
    pub loaded: bool,
    pub sections: Vec<RoomSection>,
    /// The unread messages of all rooms together, as the desktop's badge
    /// counts them: the sum of the rooms' numbers, whatever the filter shows.
    /// Not counted: a room without a number, threads, a room whose counter
    /// the user hid, archived and closed ones. Means nothing while `loaded`
    /// is false.
    #[uniffi(default = 0)]
    pub unread_total: u64,
    /// The rows hold what the server had when the list was made: the account
    /// is online, its first load was applied, and no catch-up after a lost
    /// connection or a suspension is due or running. False from the moment
    /// the connection is lost or the app is suspended until the catch-up was
    /// applied to the list. A change of it alone publishes the list.
    #[uniffi(default = false)]
    pub caught_up: bool,
}

impl RoomListSnapshot {
    pub(crate) fn empty() -> Self {
        Self {
            revision: 0,
            filter: String::new(),
            loaded: false,
            sections: Vec::new(),
            unread_total: 0,
            caught_up: false,
        }
    }
}

/// A section of the room list with its title.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomSection {
    /// Stable: `unread`, `favorites`, `channels`, …, `group:<id>`.
    pub id: String,
    /// `None` for a user-defined group.
    pub kind: Option<SectionKind>,
    pub title: TextLabel,
    pub rooms: Vec<RoomRow>,
    /// The mark the section's header shows while it is folded, computed by
    /// the core for the indicator scheme in force over its rooms; `None`
    /// when no room of it counts. Under the Rocket.Chat scheme
    /// (`indicators::rc_collapsed`, Rocket.Chat's `useRoomList`): rooms that
    /// hide their unread state are skipped, the others' numbers are summed
    /// and a room unread without a number adds one; the badge's colour is
    /// Rocket.Chat's for that sum. Under the Rustket scheme
    /// (`room_list::collapsed_unread`): a dot of the strongest counted
    /// room's kind (a muted room does not count), with the number of
    /// counted rooms in `rooms`.
    pub folded: Option<FoldedMark>,
}

/// What a folded section's header shows (`RoomSection.folded`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FoldedMark {
    /// The number on the badge (Rocket.Chat scheme); 0 with a dot.
    pub count: u64,
    /// The badge's or the dot's colour.
    pub variant: BadgeVariant,
    /// A dot without a number (the Rustket scheme).
    pub dot: bool,
    /// The rooms that count: under the Rustket scheme the desktop's
    /// "Unread: N" next to a dot; under the Rocket.Chat scheme a number of
    /// the facade's own (the desktop's tooltip there lists the counts).
    pub rooms: u64,
}

impl FoldedMark {
    fn of(items: &[RoomListItem], scheme: IndicatorScheme) -> Option<Self> {
        match scheme {
            IndicatorScheme::RocketChat => {
                let b = rustket_core::indicators::rc_collapsed(items.iter().map(|i| i.rc.info))?;
                let rooms = items
                    .iter()
                    .filter(|i| !i.rc.info.hide_unread)
                    .filter(|i| i.rc.info.total() > 0 || i.rc.info.alert)
                    .count();
                Some(Self {
                    count: b.count,
                    variant: b.variant.into(),
                    dot: false,
                    rooms: rooms as u64,
                })
            }
            IndicatorScheme::Rustket => {
                let (kind, rooms) = core::collapsed_unread(items.iter().map(|i| i.badge.kind()))?;
                Some(Self {
                    count: 0,
                    variant: kind.into(),
                    dot: true,
                    rooms: rooms as u64,
                })
            }
        }
    }
}

/// The built-in sections (the host may draw an icon per kind).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SectionKind {
    Unread,
    Favorites,
    Threads,
    Teams,
    Discussions,
    Channels,
    PrivateGroups,
    DirectMessages,
    Conversations,
    Omnichannel,
}

impl From<CoreSection> for SectionKind {
    fn from(k: CoreSection) -> Self {
        match k {
            CoreSection::Unread => Self::Unread,
            CoreSection::Favorites => Self::Favorites,
            CoreSection::Threads => Self::Threads,
            CoreSection::Teams => Self::Teams,
            CoreSection::Discussions => Self::Discussions,
            CoreSection::Channels => Self::Channels,
            CoreSection::PrivateGroups => Self::PrivateGroups,
            CoreSection::DirectMessages => Self::DirectMessages,
            CoreSection::Conversations => Self::Conversations,
            CoreSection::Omnichannel => Self::Omnichannel,
        }
    }
}

/// One room of the list. `rid` is the stable row id.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomRow {
    pub rid: String,
    pub kind: RoomKind,
    /// The display name (real or user name as configured): on one line, at
    /// most 300 characters (a longer one ends with `…`).
    pub name: String,
    /// The room's own name as the server has it (`name`): what a room link's
    /// path names (`channel/<name>`, `group/<name>`), for a direct message
    /// the other user's user name (`direct/<username>`). A group direct
    /// message carries the server's `name` (its members' user names joined),
    /// which no link path names: such a room is reached by `direct/<rid>`.
    /// Not for display. Empty when the server's name is longer than 255
    /// bytes: a name cannot be cut and still match a link, and no link path
    /// names such a room by name.
    pub room_name: String,
    /// The room's avatar: a same-origin URL that needs the account's
    /// credentials, so load it with `Account.fetch_asset`. Empty when the
    /// room id is longer than 255 bytes: show the placeholder.
    pub avatar_url: String,
    pub indicator: Indicator,
    pub favorite: bool,
    /// Notifications are off.
    pub muted: bool,
    pub read_only: bool,
    pub encrypted: bool,
    /// An invitation is pending.
    pub invited: bool,
    pub has_draft: bool,
    /// Presence of the other user of a one-to-one conversation.
    pub dm_status: Option<PresenceStatus>,
    pub last_activity_ms: Option<i64>,
    pub preview: Option<RoomPreview>,
    /// The server counts nothing unread in the room: no alert, no unread
    /// message, no mention, no unread thread. Also for a room that hides its
    /// unread state or is muted, whose `indicator` may show nothing while
    /// something is unread. No proof that a pushed message was seen (reading
    /// the last unread thread elsewhere clears the alert of an unseen plain
    /// message): never take a notification away because of it alone.
    #[uniffi(default = false)]
    pub read: bool,
    /// When the user last read the room, here or elsewhere (the
    /// subscription's `ls`), by the server's clock. Reading a thread does not
    /// move it; "mark unread" sets it back.
    #[uniffi(default)]
    pub last_seen_ms: Option<i64>,
    /// The time of the room's newest message outside threads (a reply also
    /// sent to the channel counts), by the server's clock.
    /// `last_activity_ms` may be later: it counts replies.
    #[uniffi(default)]
    pub last_message_ms: Option<i64>,
    /// That message is the user's own; false when it is not known. The
    /// user's reply sent to the channel too moves `last_message_ms` and not
    /// `last_seen_ms`.
    #[uniffi(default = false)]
    pub last_message_own: bool,
    /// The room, or a thread of it, holds a message that was not sent; `None`:
    /// none. Set in every phase, also over saved data. When several marks could
    /// stand in one place, `Failed` goes before `Waiting` and both before
    /// `has_draft`.
    #[uniffi(default)]
    pub unsent: Option<UnsentMark>,
}

/// What of a room was not sent (`RoomRow.unsent`), or of a thread
/// (`MessageRow.thread_unsent`, `ThreadListRow.unsent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, uniffi::Enum)]
pub enum UnsentMark {
    /// Only messages that are sent by themselves (`Delivery::Waiting`).
    Waiting,
    /// One that needs the person: it failed for good, or its room asks first.
    Failed,
}

/// The marks of the rooms that hold an unsent message. One on its way, or
/// behind such a one, marks nothing.
pub(crate) fn unsent_marks(ws: &Workspace) -> BTreeMap<String, UnsentMark> {
    let mut marks = BTreeMap::new();
    for i in ws.outbox_items() {
        if let Some(mark) = unsent_mark(i) {
            let of = marks.entry(i.message.rid.clone()).or_insert(mark);
            *of = mark.max(*of);
        }
    }
    marks
}

fn unsent_mark(i: &TimelineItem) -> Option<UnsentMark> {
    if i.needs_user() {
        Some(UnsentMark::Failed)
    } else {
        i.waiting()
            .is_some_and(|w| w != WaitFor::InFlight)
            .then_some(UnsentMark::Waiting)
    }
}

/// The marks of a room's threads that hold an unsent reply, by `tmid`.
pub(crate) type ThreadsUnsent = BTreeMap<String, UnsentMark>;

/// The [`ThreadsUnsent`] of one room.
#[derive(Default)]
pub(crate) struct RoomThreadsUnsent {
    /// Of every unsent reply (`ThreadListRow.unsent`).
    pub all: ThreadsUnsent,
    /// Without the replies also sent to the room, which have a row of their
    /// own there (`MessageRow.thread_unsent`).
    pub hidden: ThreadsUnsent,
}

/// [`unsent_marks`] of the threads, by room.
pub(crate) fn threads_unsent(ws: &Workspace) -> BTreeMap<String, RoomThreadsUnsent> {
    let mut rooms: BTreeMap<String, RoomThreadsUnsent> = BTreeMap::new();
    for i in ws.outbox_items() {
        if let (Some(tmid), Some(mark)) = (&i.message.tmid, unsent_mark(i)) {
            let room = rooms.entry(i.message.rid.clone()).or_default();
            let hidden = (i.message.tshow != Some(true)).then_some(&mut room.hidden);
            for threads in [Some(&mut room.all), hidden].into_iter().flatten() {
                let of = threads.entry(tmid.clone()).or_insert(mark);
                *of = mark.max(*of);
            }
        }
    }
    rooms
}

/// What kind of room a row is (the host draws its icon).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum RoomKind {
    Channel,
    Private,
    Direct,
    GroupDirect,
    Discussion,
    Team { private: bool },
    Omnichannel,
}

impl From<CoreKind> for RoomKind {
    fn from(k: CoreKind) -> Self {
        match k {
            CoreKind::Channel => Self::Channel,
            CoreKind::Private => Self::Private,
            CoreKind::Direct => Self::Direct,
            CoreKind::GroupDirect => Self::GroupDirect,
            CoreKind::Discussion => Self::Discussion,
            CoreKind::Team { private } => Self::Team { private },
            CoreKind::Omnichannel => Self::Omnichannel,
        }
    }
}

/// What a row shows of its unread state, for the configured indicator scheme
/// (the host draws this one shape for both).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Indicator {
    /// The number on the badge; 0: no badge.
    pub count: u64,
    /// The badge colour; `None` without a badge or dot.
    pub variant: Option<BadgeVariant>,
    /// A dot without a number (the Rustket scheme only).
    pub dot: bool,
    /// The name is drawn bold.
    pub highlighted: bool,
    /// The row counts as unread (unread-first ordering, totals).
    pub marked: bool,
}

/// What a badge means, weakest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum BadgeVariant {
    /// Notifications are off.
    Muted,
    /// Unread thread replies only.
    Thread,
    Unread,
    /// `@all` or `@here`.
    GroupMention,
    /// A direct mention (or an unread direct message).
    Mention,
}

impl From<CoreVariant> for BadgeVariant {
    fn from(v: CoreVariant) -> Self {
        match v {
            CoreVariant::Muted => Self::Muted,
            CoreVariant::Thread => Self::Thread,
            CoreVariant::Unread => Self::Unread,
            CoreVariant::GroupMention => Self::GroupMention,
            CoreVariant::Mention => Self::Mention,
        }
    }
}

impl Indicator {
    fn of(item: &RoomListItem, scheme: IndicatorScheme) -> Self {
        match scheme {
            IndicatorScheme::Rustket => {
                let b: &Badge = &item.badge;
                Self {
                    count: b.count,
                    variant: b.kind().map(Into::into),
                    dot: b.dot && b.count == 0,
                    highlighted: b.highlighted,
                    marked: item.marked(scheme),
                }
            }
            IndicatorScheme::RocketChat => Self {
                count: item.rc.count,
                variant: item.rc.kind().map(Into::into),
                dot: false,
                highlighted: item.rc.highlighted,
                marked: item.rc.marked,
            },
        }
    }
}

/// The last message of a room as one line.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomPreview {
    pub kind: PreviewKind,
    /// `preview.you` / `preview.author` around the body, or the body alone.
    /// The body is at most 120 characters (the core's preview), 400 in a
    /// thread list's row (`ThreadListRow.preview`, never with an author),
    /// the author at most 300, each on one line (a cut one ends with `…`).
    pub text: LocalizedText,
    pub ts_ms: Option<i64>,
}

/// What the last message of a room is (the host may draw an icon).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum PreviewKind {
    Text,
    System,
    Image,
    Video,
    Audio,
    File,
    /// Another attachment (a quote, an integration).
    Attachment,
    Encrypted,
}

impl From<CorePreview> for PreviewKind {
    fn from(k: CorePreview) -> Self {
        match k {
            CorePreview::Text => Self::Text,
            CorePreview::System => Self::System,
            CorePreview::Image => Self::Image,
            CorePreview::Video => Self::Video,
            CorePreview::Audio => Self::Audio,
            CorePreview::File => Self::File,
            CorePreview::Attachment => Self::Attachment,
            CorePreview::Encrypted => Self::Encrypted,
        }
    }
}

impl RoomPreview {
    /// The line the desktop's `preview_text` builds, as keys and arguments.
    pub(crate) fn of(p: &Preview) -> Self {
        let words = |s: &str| TextValue::Text {
            value: shown_text(s).into_owned(),
        };
        // A name inside a sentence.
        let text = |s: &str| TextValue::Text {
            value: shown_name(s).into_owned(),
        };
        let body = match p.kind {
            CorePreview::Text => words(p.text.as_deref().unwrap_or_default()),
            // Always with `text`, empty when the message has none (a cleared
            // topic): the locale strings of these keys expect it.
            CorePreview::System => TextValue::Localized {
                value: LocalizedText::new(&p.i18n_key)
                    .arg("text", text(p.text.as_deref().unwrap_or_default())),
            },
            _ => {
                let label = LocalizedText::new(&p.i18n_key);
                let value = match p.text.as_deref().filter(|n| !n.is_empty()) {
                    Some(name) => LocalizedText::new(KEY_NAMED)
                        .localized("label", label)
                        .arg("name", text(name)),
                    None => label,
                };
                TextValue::Localized { value }
            }
        };
        let line = if p.own {
            LocalizedText::new("preview.you").arg("text", body)
        } else if let Some(author) = &p.author {
            LocalizedText::new("preview.author")
                .arg(
                    "author",
                    TextValue::Text {
                        value: label(author, MAX_LABEL),
                    },
                )
                .arg("text", body)
        } else {
            match body {
                TextValue::Localized { value } => value,
                other => LocalizedText::new(KEY_VERBATIM).arg("text", other),
            }
        };
        Self {
            kind: p.kind.into(),
            text: line,
            ts_ms: p.ts.map(|t| t.timestamp_millis()),
        }
    }
}

/// The address of `avatar`, the picture of room `rid`'s row. A user name or
/// id longer than [`MAX_ID_LEN`] is not put into an address: the room's
/// picture is used instead; such an etag is left out. Empty when the room
/// id itself is longer.
pub(crate) fn avatar_url(server: &ServerUrl, avatar: &Avatar, rid: &str) -> String {
    match avatar {
        Avatar::User { username } if username.len() <= MAX_ID_LEN => {
            server.avatar_user(username, Some(AVATAR_PX))
        }
        Avatar::UserId { uid } if uid.len() <= MAX_ID_LEN => {
            server.avatar_user_id(uid, Some(AVATAR_PX))
        }
        Avatar::Room { rid, etag } if rid.len() <= MAX_ID_LEN => {
            let mut url = server.avatar_room(rid, Some(AVATAR_PX));
            if let Some(etag) = etag
                .as_deref()
                .filter(|e| !e.is_empty() && e.len() <= MAX_ID_LEN)
            {
                url.push_str("&etag=");
                url.push_str(&encode_query(etag));
            }
            url
        }
        _ if rid.len() <= MAX_ID_LEN => server.avatar_room(rid, Some(AVATAR_PX)),
        _ => String::new(),
    }
}

/// `id`, or nothing when it is longer than an id may be.
pub(crate) fn cut_id(id: &str) -> &str {
    if id.len() <= MAX_ID_LEN { id } else { "" }
}

/// Percent-encodes everything but the unreserved characters.
fn encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl RoomRow {
    fn of(
        item: &RoomListItem,
        ws: &Workspace,
        server: &ServerUrl,
        scheme: IndicatorScheme,
        unsent: Option<UnsentMark>,
    ) -> Self {
        let entry = ws.room(&item.rid);
        let ms = |t: rocketchat::RcDate| t.timestamp_millis();
        Self {
            rid: item.rid.clone(),
            kind: item.kind.into(),
            name: label(&item.display_name, MAX_LABEL),
            room_name: shown_label(cut_id(&item.name)).into_owned(),
            avatar_url: avatar_url(server, &item.avatar, &item.rid),
            indicator: Indicator::of(item, scheme),
            favorite: item.favorite,
            muted: item.muted,
            read_only: item.read_only,
            encrypted: item.encrypted,
            invited: item.invited,
            has_draft: item.has_draft,
            dm_status: item.dm_status.map(Into::into),
            last_activity_ms: item.last_activity.map(|t| t.timestamp_millis()),
            preview: item.preview.as_ref().map(RoomPreview::of),
            read: entry.is_some_and(core::room_is_read),
            last_seen_ms: entry
                .and_then(|e| e.sub.as_ref())
                .and_then(|s| s.ls)
                .map(ms),
            last_message_ms: entry.and_then(core::main_lm).map(ms),
            last_message_own: entry.is_some_and(|e| core::main_lm_is_own(ws, e)),
            unsent,
        }
    }
}

impl RoomSection {
    fn of(
        s: &Section,
        ws: &Workspace,
        server: &ServerUrl,
        scheme: IndicatorScheme,
        unsent: &BTreeMap<String, UnsentMark>,
    ) -> Self {
        let title = match (&s.title, s.id.i18n_key()) {
            (Some(t), _) => TextLabel::verbatim(t),
            (None, Some(key)) => TextLabel::key(key),
            (None, None) => TextLabel::verbatim(&s.id.as_config_str()),
        };
        Self {
            id: s.id.as_config_str(),
            kind: s.kind().map(Into::into),
            title,
            rooms: s
                .items
                .iter()
                .map(|i| RoomRow::of(i, ws, server, scheme, unsent.get(&i.rid).copied()))
                .collect(),
            folded: FoldedMark::of(&s.items, scheme),
        }
    }
}

/// Converts computed sections; sections without rooms (thread rows only) are
/// left out.
pub(crate) fn sections(
    computed: &[Section],
    ws: &Workspace,
    server: &ServerUrl,
    scheme: IndicatorScheme,
) -> Vec<RoomSection> {
    let unsent = unsent_marks(ws);
    computed
        .iter()
        .filter(|s| !s.items.is_empty())
        .map(|s| RoomSection::of(s, ws, server, scheme, &unsent))
        .collect()
}

/// A row that shows a status (`RoomRow.dm_status`): its place in what
/// [`sections`] made of the same computed sections, and whose status it is.
#[derive(Clone)]
pub(crate) struct Partner {
    pub(crate) section: usize,
    pub(crate) row: usize,
    pub(crate) username: String,
}

/// The rows of [`sections`] that show a status.
pub(crate) fn partners(computed: Vec<Section>) -> Vec<Partner> {
    let mut out = Vec::new();
    let shown = computed.into_iter().filter(|s| !s.items.is_empty());
    for (section, s) in shown.enumerate() {
        for (row, item) in s.items.into_iter().enumerate() {
            // The core's `dm_status` is the first participant's.
            if item.dm_status.is_some()
                && let Some(username) = item.participants.into_iter().next()
            {
                out.push(Partner {
                    section,
                    row,
                    username,
                });
            }
        }
    }
    out
}

/// The core's options for the mobile room list (design 3.7): no thread rows,
/// no starred threads, favorites shown.
pub(crate) fn options(
    ui: &UiPrefs,
    ws: &rustket_core::Workspace,
    kept_unread: Option<String>,
) -> core::RoomListOptions {
    let mut ui = ui.clone();
    ui.sidebar_threads = rustket_core::sidebar_layout::ThreadsMode::Off;
    core::RoomListOptions {
        layout: rustket_core::sidebar_layout::Layout::from_prefs(&ui),
        group_by_type: ui.group_by_type,
        unread_on_top: ui.unread_on_top,
        kept_unread: kept_unread.filter(|_| ui.unread_on_top),
        kept_unread_first: None,
        show_favorites: true,
        use_real_names: ws.use_real_names(ui.use_real_names),
        kept_thread: None,
        open_thread: None,
        starred_threads: false,
        scheme: ui.indicator_scheme,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::RcDate;
    use std::collections::{BTreeMap, BTreeSet};

    fn preview(kind: CorePreview, key: &str, own: bool, author: Option<&str>) -> Preview {
        Preview {
            kind,
            i18n_key: key.into(),
            own,
            author: author.map(Into::into),
            text: Some("hello \u{202E}world".into()),
            system_type: None,
            ts: RcDate::parse_iso("2026-11-07T16:07:57.425Z"),
        }
    }

    fn text(v: &str) -> TextValue {
        TextValue::Text { value: v.into() }
    }

    #[test]
    fn previews_follow_the_desktop_line() {
        let own = RoomPreview::of(&preview(CorePreview::Text, "preview.text", true, None));
        assert_eq!(
            own.text,
            LocalizedText::new("preview.you").arg("text", text("hello world"))
        );
        assert_eq!(own.ts_ms, Some(1_794_067_677_425));
        let author = RoomPreview::of(&preview(
            CorePreview::Text,
            "preview.text",
            false,
            Some("bob"),
        ));
        assert_eq!(
            author.text,
            LocalizedText::new("preview.author")
                .arg("author", text("bob"))
                .arg("text", text("hello world"))
        );
        let plain = RoomPreview::of(&preview(CorePreview::Text, "preview.text", false, None));
        assert_eq!(
            plain.text,
            LocalizedText::new(KEY_VERBATIM).arg("text", text("hello world"))
        );
        let system = RoomPreview::of(&preview(
            CorePreview::System,
            "preview.system.uj",
            false,
            None,
        ));
        assert_eq!(
            system.text,
            LocalizedText::new("preview.system.uj").arg("text", text("hello world"))
        );
        assert_eq!(system.kind, PreviewKind::System);
        let mut cleared = preview(
            CorePreview::System,
            "preview.system.room_changed_topic",
            false,
            None,
        );
        cleared.text = None;
        assert_eq!(
            RoomPreview::of(&cleared).text,
            LocalizedText::new("preview.system.room_changed_topic").arg("text", text(""))
        );
        let file = RoomPreview::of(&preview(CorePreview::File, "preview.file", true, None));
        assert_eq!(
            file.text,
            LocalizedText::new("preview.you").localized(
                "text",
                LocalizedText::new(KEY_NAMED)
                    .localized("label", LocalizedText::new("preview.file"))
                    .arg("name", text("hello world"))
            )
        );
        let mut bare = preview(CorePreview::Image, "preview.image", false, None);
        bare.text = None;
        assert_eq!(
            RoomPreview::of(&bare).text,
            LocalizedText::new("preview.image")
        );
    }

    /// Placeholders (`%{name}`) of every key in the desktop locale files, one
    /// set per language. The files are flat: a key at column 0 ending in `:`,
    /// then one `  <lang>: "…"` line per language.
    fn desktop_locales() -> BTreeMap<String, Vec<BTreeSet<String>>> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../rustket/locales");
        let mut keys: BTreeMap<String, Vec<BTreeSet<String>>> = BTreeMap::new();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("yml") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let mut key: Option<String> = None;
            for line in text.lines() {
                let line = line.trim_end_matches('\r');
                if !line.starts_with(' ') && line.ends_with(':') {
                    key = Some(line.trim_end_matches(':').trim_matches('"').to_owned());
                    keys.entry(key.clone().unwrap()).or_default();
                } else if let (Some(k), Some((_, value))) = (&key, line.split_once(": ")) {
                    let mut names = BTreeSet::new();
                    let mut rest = value;
                    while let Some(start) = rest.find("%{") {
                        let Some(len) = rest[start..].find('}') else {
                            break;
                        };
                        names.insert(rest[start + 2..start + len].to_owned());
                        rest = &rest[start + len..];
                    }
                    keys.get_mut(k).unwrap().push(names);
                }
            }
        }
        assert!(
            keys.contains_key("preview.you"),
            "no locales read from {dir:?}"
        );
        keys
    }

    /// Every key in `t`, nested ones included, with its argument names.
    fn keys_of(t: &LocalizedText, out: &mut Vec<(String, BTreeSet<String>)>) {
        out.push((
            t.key.clone(),
            t.args.iter().map(|a| a.name.clone()).collect(),
        ));
        for a in &t.args {
            if let TextValue::Localized { value } = &a.value {
                keys_of(value, out);
            }
        }
    }

    /// Every key the room list and the timeline can emit exists in the desktop
    /// locales (a plural group as its forms), and
    /// every placeholder its strings use comes as an argument (a missing one
    /// throws in Android's `getString`). Extra arguments are harmless (a system
    /// key always carries `text`). Mobile-only keys (`mobile.`) are added by the
    /// mobile generator and exempt. Every key, mobile-only ones included, is
    /// exported to the apps (`mobile/locales/allowlist.txt`, crates/rustket-l10n)
    /// with no placeholder the facade does not pass.
    #[test]
    fn emitted_keys_exist_in_desktop_locales() {
        let locales = desktop_locales();
        let mut emitted: Vec<(String, BTreeSet<String>)> = Vec::new();
        for kind in [
            CoreSection::Unread,
            CoreSection::Favorites,
            CoreSection::Threads,
            CoreSection::Teams,
            CoreSection::Discussions,
            CoreSection::Channels,
            CoreSection::PrivateGroups,
            CoreSection::DirectMessages,
            CoreSection::Conversations,
            CoreSection::Omnichannel,
        ] {
            emitted.push((kind.i18n_key().to_owned(), BTreeSet::new()));
        }
        // Every section the core orders (flags included), titled as the
        // facade titles it when the user has not named it.
        let server = ServerUrl::parse("https://chat.example.com").unwrap();
        for id in rustket_core::sidebar_layout::effective_order(&UiPrefs::default()) {
            let section = Section {
                id,
                title: None,
                items: Vec::new(),
                threads: Vec::new(),
                threads_hidden: 0,
            };
            if let TextLabel::Localized { text } = RoomSection::of(
                &section,
                &Workspace::new(),
                &server,
                IndicatorScheme::default(),
                &BTreeMap::new(),
            )
            .title
            {
                keys_of(&text, &mut emitted);
            }
        }
        let mut previews: Vec<(CorePreview, String)> = vec![
            (CorePreview::Text, "preview.text".into()),
            (CorePreview::Image, "preview.image".into()),
            (CorePreview::Video, "preview.video".into()),
            (CorePreview::Audio, "preview.audio".into()),
            (CorePreview::File, "preview.file".into()),
            (CorePreview::Attachment, "preview.attachment".into()),
            (CorePreview::Encrypted, "preview.encrypted".into()),
            (CorePreview::System, core::SYSTEM_PREVIEW_GENERIC.into()),
            // A removed message's.
            (CorePreview::System, "sidebar.thread_removed".into()),
        ];
        previews.extend(
            core::SYSTEM_PREVIEW_TYPES
                .iter()
                .map(|t| (CorePreview::System, format!("preview.system.{t}"))),
        );
        for (kind, key) in &previews {
            for (own, author) in [(true, None), (false, Some("bob")), (false, None)] {
                for with_text in [true, false] {
                    let mut p = preview(*kind, key, own, author);
                    if !with_text {
                        p.text = None;
                    }
                    keys_of(&RoomPreview::of(&p).text, &mut emitted);
                }
            }
        }
        // The timeline: system messages and typing lines.
        for t in super::super::timeline::locale_samples() {
            keys_of(&t, &mut emitted);
        }
        let exported = rustket_l10n::load(&rustket_l10n::repo_root()).unwrap();
        for (key, args) in emitted {
            let Some(entry) = exported.get(&key) else {
                panic!(
                    "{key} is not exported to the mobile apps: add it to {}",
                    rustket_l10n::ALLOWLIST
                );
            };
            for name in &entry.args {
                assert!(
                    args.contains(name),
                    "{key}: the apps' strings use %{{{name}}}, the facade passes {args:?}"
                );
            }
            if key.starts_with("mobile.") {
                continue;
            }
            // A plural group crosses as its base key with a `count`; the
            // locales hold its forms.
            let forms: Vec<&Vec<BTreeSet<String>>> = match locales.get(&key) {
                Some(langs) => vec![langs],
                None => ["zero", "one", "two", "few", "many", "other"]
                    .iter()
                    .filter_map(|c| locales.get(&format!("{key}_{c}")))
                    .collect(),
            };
            assert!(!forms.is_empty(), "{key} is not in crates/rustket/locales");
            if !locales.contains_key(&key) {
                assert!(
                    args.contains("count"),
                    "{key}: a plural group without count"
                );
            }
            for langs in forms {
                assert_eq!(langs.len(), 5, "{key}: en, ru, es, th, zh");
                for placeholders in langs {
                    assert!(
                        placeholders.is_subset(&args),
                        "{key} uses {placeholders:?}, the facade passes {args:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn prefs_round_trip_through_ui() {
        let mut ui = UiPrefs::default();
        let prefs = RoomListPrefs {
            group_by_type: false,
            unread_on_top: true,
            sort: RoomSort::Alphabetical,
            real_names: Some(true),
        };
        prefs.apply(&mut ui);
        assert_eq!(RoomListPrefs::from(&ui), prefs);
        assert_eq!(ui.sidebar_sort, SidebarSort::Alphabetical);
    }

    #[test]
    fn room_rows_are_bounded() {
        use crate::dto::lowered;
        use rocketchat::models::{Message, Room, Subscription, User};
        use rustket_core::Change;
        use serde_json::json;
        let big = "b".repeat(1 << 20);
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value::<User>(json!({"_id": "me", "username": "me"})).unwrap(),
        );
        let last = json!({"_id": "l", "rid": "c", "msg": "hello", "ts": {"$date": 1},
                          "u": {"_id": "u-big", "username": big, "name": big}});
        // Without the gate, which empties the DM's name, cuts `fname` and the
        // author's name to 300 characters and drops the long user names: the
        // megabyte values are the facade's own bounds to meet.
        for (room, sub, last) in [
            (
                json!({"_id": "d", "t": "d", "usernames": ["me", big]}),
                json!({"_id": "s1", "rid": "d", "t": "d", "name": big, "fname": big,
                       "u": {"_id": "me", "username": "me"}}),
                None,
            ),
            (
                json!({"_id": "c", "t": "c", "name": "general"}),
                json!({"_id": "s2", "rid": "c", "t": "c", "name": "general",
                       "u": {"_id": "me", "username": "me"}}),
                Some(last.clone()),
            ),
        ] {
            let mut room = Room::deserialize(room).unwrap();
            // The inherent `Room::deserialize` still gates `lastMessage`.
            room.last_message = last.map(|m| Box::new(Message::deserialize(m).unwrap()));
            ws.apply_room(Change::Inserted, room);
            ws.apply_subscription(Change::Inserted, Subscription::deserialize(sub).unwrap());
        }
        let server = ServerUrl::parse("https://chat.example.com").unwrap();
        let opts = core::RoomListOptions::default();
        let row = |rid: &str| {
            let item = core::item(&ws, ws.room(rid).unwrap(), &opts);
            RoomRow::of(&item, &ws, &server, IndicatorScheme::RocketChat, None)
        };
        let cut = format!("{}…", "b".repeat(MAX_LABEL - 1));
        let dm = row("d");
        assert_eq!(dm.name, cut);
        assert_eq!(dm.room_name, "", "too long to match a link");
        assert_eq!(
            dm.avatar_url,
            "https://chat.example.com/avatar/room/d?size=128"
        );
        let bytes = lowered(dm.clone());
        assert!(bytes < 1024, "{bytes}");
        let channel = row("c");
        let preview = channel.preview.clone().unwrap();
        assert_eq!(
            preview.text.args.first().map(|a| &a.value),
            Some(&TextValue::Text { value: cut.clone() }),
            "{preview:?}"
        );
        let channel_bytes = lowered(channel);
        assert!(channel_bytes < 1024, "{channel_bytes}");
        eprintln!(
            "DM with a megabyte name: row {bytes} bytes; preview by such an author: row {channel_bytes} bytes"
        );
    }

    /// The two times by the server's clock: `ls`, which replies do not move,
    /// and the newest message outside threads, which `lr` (a reply) is not;
    /// and whether that message is the user's own.
    #[test]
    fn a_row_says_when_it_was_read_and_its_newest_message() {
        use rocketchat::models::{Room, Subscription};
        use rustket_core::Change;
        use serde_json::json;
        let server = ServerUrl::parse("https://chat.example.com").unwrap();
        let scheme = IndicatorScheme::RocketChat;
        let at = |ms: i64| json!({ "$date": ms });
        let last = |by: &str| {
            json!({"_id": "m", "rid": "c", "msg": "x", "ts": at(60),
                   "u": {"_id": by, "username": by}})
        };
        for (sub, room, seen, newest, activity, own) in [
            (json!({}), json!({}), None, None, None, false),
            (
                json!({"ls": at(50), "lr": at(90)}),
                json!({"lm": at(40)}),
                Some(50),
                Some(40),
                Some(90),
                false,
            ),
            (
                json!({"ls": at(50)}),
                json!({"lastMessage": last("u")}),
                Some(50),
                Some(60),
                Some(60),
                false,
            ),
            (
                json!({"ls": at(50)}),
                json!({"lm": at(60), "lastMessage": last("me")}),
                Some(50),
                Some(60),
                Some(60),
                true,
            ),
            // A later message than the one the server holds as the last.
            (
                json!({"ls": at(50)}),
                json!({"lm": at(70), "lastMessage": last("me")}),
                Some(50),
                Some(70),
                Some(70),
                false,
            ),
        ] {
            let mut s = json!({"_id": "s", "rid": "c", "t": "c", "name": "dev", "open": true,
                               "u": {"_id": "me", "username": "me"}});
            s.as_object_mut()
                .unwrap()
                .extend(sub.as_object().unwrap().clone());
            let mut r = json!({"_id": "c", "t": "c", "name": "dev"});
            r.as_object_mut()
                .unwrap()
                .extend(room.as_object().unwrap().clone());
            let mut ws = Workspace::new();
            ws.apply_me(serde_json::from_value(json!({"_id": "me", "username": "me"})).unwrap());
            ws.apply_room(Change::Inserted, serde_json::from_value::<Room>(r).unwrap());
            ws.apply_subscription(
                Change::Inserted,
                serde_json::from_value::<Subscription>(s).unwrap(),
            );
            let opts = core::RoomListOptions::default();
            let rows = sections(&core::compute(&ws, &opts, ""), &ws, &server, scheme);
            let row = &rows[0].rooms[0];
            assert_eq!(
                (row.last_seen_ms, row.last_message_ms, row.last_activity_ms),
                (seen, newest, activity)
            );
            assert_eq!(row.last_message_own, own, "{newest:?}");
        }
    }

    /// `read` is what the server counts, not what the row shows: a room that
    /// hides its unread state shows nothing and is not read.
    #[test]
    fn a_row_is_read_when_nothing_is_unread() {
        use rocketchat::models::Subscription;
        use rustket_core::Change;
        use serde_json::json;
        let server = ServerUrl::parse("https://chat.example.com").unwrap();
        for scheme in [IndicatorScheme::RocketChat, IndicatorScheme::Rustket] {
            for hidden in [false, true] {
                for (unread, read) in [
                    (json!({}), true),
                    (json!({"alert": true}), false),
                    (json!({"unread": 2}), false),
                    (json!({"tunread": ["t1"]}), false),
                    // Left over once a thread read elsewhere cleared the alert.
                    (json!({"userMentions": 1}), false),
                    (json!({"groupMentions": 1}), false),
                    // Dropped over its bound: the list is empty.
                    (json!({"tunread": ["t".repeat(300)]}), false),
                    (
                        json!({"tunread": [], "tunreadUser": [], "tunreadGroup": []}),
                        true,
                    ),
                ] {
                    let mut sub = json!({"_id": "s", "rid": "c", "t": "c", "name": "dev",
                        "open": true, "hideUnreadStatus": hidden, "disableNotifications": hidden,
                        "u": {"_id": "me", "username": "me"}});
                    for (k, v) in unread.as_object().unwrap() {
                        sub[k] = v.clone();
                    }
                    let mut ws = Workspace::new();
                    ws.apply_subscription(
                        Change::Inserted,
                        serde_json::from_value::<Subscription>(sub).unwrap(),
                    );
                    let opts = core::RoomListOptions {
                        scheme,
                        ..Default::default()
                    };
                    let rows = sections(&core::compute(&ws, &opts, ""), &ws, &server, scheme);
                    let row = &rows[0].rooms[0];
                    assert_eq!(row.read, read, "{unread} hidden {hidden}");
                    if hidden && unread.get("alert").is_some() {
                        assert!(!row.indicator.marked, "a hidden alert shows nothing");
                    }
                }
            }
        }
    }

    #[test]
    fn room_avatar_carries_the_encoded_etag() {
        let server = ServerUrl::parse("https://chat.example.com").unwrap();
        let url = avatar_url(
            &server,
            &Avatar::Room {
                rid: "r1".into(),
                etag: Some("a b&c".into()),
            },
            "r1",
        );
        assert_eq!(
            url,
            "https://chat.example.com/avatar/room/r1?size=128&etag=a%20b%26c"
        );
        // A room id longer than an id may be gives no address.
        let rid = "r".repeat(MAX_ID_LEN + 1);
        let room = Avatar::Room {
            rid: rid.clone(),
            etag: None,
        };
        assert_eq!(avatar_url(&server, &room, &rid), "");
        let user = Avatar::User {
            username: "u".repeat(MAX_ID_LEN + 1),
        };
        assert_eq!(avatar_url(&server, &user, &rid), "");
        assert_eq!(
            avatar_url(&server, &user, "r1"),
            "https://chat.example.com/avatar/room/r1?size=128"
        );
    }
}
