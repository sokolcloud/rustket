//! Moderation console (docs/admin.md §18): reported messages per user and
//! reported users, the details of one user's reports, and the web's action
//! sequences (delete message + dismiss, delete all + deactivate + dismiss, …).

use iced::widget::{button, column, container, row};
use iced::{Element, Length, Task};
use rocketchat::models::{Message as ChatMessage, MessageAttachment, Paginated, md};
use std::collections::{HashMap, HashSet};

use crate::i18n::t;
use rocketchat::models::admin::{
    ModerationReport, ReportedMessage, ReportedMessagesRow, UserReportedMessages,
    UserReportsByUser, UserReportsRow,
};
use rocketchat::rest::admin::{ModerationFilter, Page as RestPage};
use rustket_core::permissions::has_permission;
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_SMALL, font_medium};
use rustket_ui::widget::{
    ChipKind, chip, danger_button, dialog, ellipsis, ghost_button, prose, secondary_button, text,
    text::is_blank,
};

use super::common::{
    Confirm, Cx, List, ListMsg, Step, col, date, err_text, list_view, muted, search_bar, small,
    table, title_row,
};
use super::{Message, V};
use crate::error::Res;
use crate::room::render::char_prefix;
use crate::room::render::fold::ROW_FOLDED_CHARS;

/// Reports asked for at a time.
const PAGE: u64 = 50;
/// Characters shown of one report's reason, and of all reasons together. A
/// line end counts as [`LINE_CHARS`] of them.
const REASON_CHARS: usize = 2_000;
const REASONS_CHARS: usize = 16_384;
/// Characters shown of all reported messages together (of one:
/// [`ROW_FOLDED_CHARS`]).
const TEXTS_CHARS: usize = 4 * ROW_FOLDED_CHARS;
/// What a line end counts for: about the characters of a full line, so that
/// short lines take no more height than long ones.
const LINE_CHARS: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Messages,
    Users,
}

/// Call sequences of the moderation actions.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    DeleteMessage { rid: String, mid: String },
    DismissMessage(String),
    DismissUser { user_id: String, user_reports: bool },
    DeleteAll(String),
    Deactivate { user_id: String, user_reports: bool },
    ResetAvatar(String),
}

#[derive(Debug, Clone)]
pub enum Msg {
    List(ListMsg),
    MessagesLoaded(u64, Res<Paginated<ReportedMessagesRow>>),
    UsersLoaded(u64, Res<Paginated<UserReportsRow>>),
    Tab(Tab),
    /// Reported messages of a user (tab "Messages").
    Open(String, String),
    /// Reports about a user (tab "Users").
    OpenUser(String, String),
    /// Pages of the details, by the number of their request.
    Details(u64, Res<Box<UserReportedMessages>>),
    UserReports(u64, Res<Box<UserReportsByUser>>),
    /// The next page of the details.
    More,
    /// The details from the start again.
    Reload,
    /// Shows / hides who reported a message and why.
    ToggleReports(String),
    MsgReports(String, u64, Res<Paginated<ModerationReport>>),
    /// The next page of a message's reports.
    MoreReports(String),
    /// A message's reports from the start again.
    ReloadReports(String),
    /// Shows as much of this report's text (by the report's id) as one text
    /// may have, at the expense of the others.
    Whole(String),
    CloseDialog,
    Ask(Action),
    Run(Action),
    /// An action finished; `true` closes the details (the reports are gone).
    Ran(bool, Res<()>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailKind {
    Messages,
    Users,
}

/// A report as a list of the details takes it.
trait Entry {
    /// The report's id.
    fn id(&self) -> &str;
    /// Whether a card shows what was reported.
    fn is_shown(&self) -> bool {
        true
    }
    /// Whether the card of `other` shows the same thing already.
    fn repeats(&self, _other: &Self) -> bool {
        false
    }
    /// A report that [`Self::repeats`] this one was shown by it.
    fn stand_for_another(&mut self) {}
}

/// The part of a server list of reports that was loaded, page by page.
#[derive(Debug)]
struct Loaded<T> {
    items: Vec<T>,
    /// The ids of the reports the pages so far listed.
    seen: HashSet<String>,
    /// Of these, the ones a card shows.
    shown: u64,
    /// Reports the pages so far covered: where the next one starts.
    offset: u64,
    /// Reports there were at the last page; `None` before the first one.
    total: Option<u64>,
    /// The list was not the same at every page: reports may lie before the
    /// place where a page began.
    moved: bool,
    /// Reports of a message that was edited were folded into its card: they
    /// may have been made of other words.
    reworded: bool,
    /// The request in flight, and whether it reads from the start again.
    request: Option<(u64, bool)>,
    /// A page came back empty.
    end: bool,
}

/// The reports an action covers and what was shown of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Counts {
    total: u64,
    /// Not shown (at least).
    unseen: u64,
    /// See [`Loaded::moved`]: `unseen` may be too low.
    moved: bool,
}

impl<T> Default for Loaded<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            seen: HashSet::new(),
            shown: 0,
            offset: 0,
            total: None,
            moved: false,
            reworded: false,
            request: None,
            end: false,
        }
    }
}

impl<T: Entry> Loaded<T> {
    /// Notes request `id`; the page to ask for.
    fn begin(&mut self, id: u64, restart: bool) -> RestPage {
        self.request = Some((id, restart));
        RestPage::new(if restart { 0 } else { self.offset }, PAGE)
    }

    /// Takes the answer to request `id`: whether it is the awaited one, and
    /// then whether it replaces what was loaded.
    fn answered(&mut self, id: u64) -> Option<bool> {
        let (_, restart) = self.request.filter(|(r, _)| *r == id)?;
        self.request = None;
        Some(restart)
    }

    /// Adds a page that covers `covered` of the `total` reports there are
    /// now. Reports that came in since the page before move the list on, so
    /// its end may come again.
    fn add(&mut self, restart: bool, items: Vec<T>, covered: u64, total: u64) {
        if restart {
            *self = Self::default();
        }
        let total = total.max(covered);
        self.moved |= self.total.is_some_and(|t| t != total);
        for item in items {
            if !self.seen.insert(item.id().to_owned()) {
                self.moved = true;
                continue;
            }
            self.shown += u64::from(item.is_shown());
            match self.items.iter_mut().find(|i| item.repeats(i)) {
                Some(i) => i.stand_for_another(),
                None => self.items.push(item),
            }
        }
        self.offset += covered;
        self.total = Some(total);
        self.end = covered == 0;
    }

    fn has_more(&self) -> bool {
        !self.end && self.total.is_some_and(|t| self.offset < t)
    }

    fn counts(&self) -> Option<Counts> {
        let total = self.total?;
        Some(Counts {
            total,
            unseen: total.saturating_sub(self.shown),
            moved: self.moved,
        })
    }
}

/// A text of a member as a card shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Shown {
    text: String,
    /// Its characters, a line end as [`LINE_CHARS`].
    cost: usize,
    /// There was more than the most one card shows.
    cut: bool,
}

/// Every character that ends a line or a paragraph.
fn ends_line(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

impl Shown {
    /// The beginning of `raw`, at most `max` as [`Self::cost`] counts. Blank
    /// lines only push what follows out of sight: they are left out, or one
    /// is kept of several (`paragraphs`).
    fn new(raw: &str, max: usize, paragraphs: bool) -> Self {
        let mut s = Self::default();
        let mut blank = false;
        let lines = raw
            .split('\n')
            .flat_map(|l| l.strip_suffix('\r').unwrap_or(l).split(ends_line));
        for line in lines.map(str::trim_end) {
            if line.is_empty() {
                blank = true;
                continue;
            }
            let ends = match (s.text.is_empty(), blank && paragraphs) {
                (true, _) => 0,
                (false, false) => 1,
                (false, true) => 2,
            };
            blank = false;
            let left = max.saturating_sub(s.cost + ends * LINE_CHARS);
            if left == 0 {
                s.cut = true;
                break;
            }
            let kept = char_prefix(line, left);
            s.text.extend(std::iter::repeat_n('\n', ends));
            s.text.push_str(kept);
            s.cost += ends * LINE_CHARS + kept.chars().count();
            if kept.len() < line.len() {
                s.cut = true;
                break;
            }
        }
        s
    }

    /// The beginning that costs at most `max`.
    fn part(&self, max: usize) -> &str {
        if self.cost <= max {
            return &self.text;
        }
        let mut cost = 0;
        let end = self.text.char_indices().find(|(_, c)| {
            cost += if *c == '\n' { LINE_CHARS } else { 1 };
            cost > max
        });
        self.text[..end.map_or(self.text.len(), |(i, _)| i)].trim_end_matches('\n')
    }
}

/// Who reported, when and why.
#[derive(Debug)]
struct Report {
    id: String,
    username: Option<String>,
    name: Option<String>,
    ts: Option<rocketchat::RcDate>,
    reason: Shown,
}

impl Report {
    fn new(r: ModerationReport) -> Self {
        let by = r.reported_by.unwrap_or_default();
        Self {
            id: r.id,
            username: by.username.map(|u| one_line(&u)).filter(|u| !u.is_empty()),
            name: by.name.map(|n| one_line(&n)).filter(|n| !is_blank(n)),
            ts: r.ts,
            reason: Shown::new(
                r.description.as_deref().unwrap_or_default(),
                REASON_CHARS,
                false,
            ),
        }
    }
}

impl Entry for Report {
    fn id(&self) -> &str {
        &self.id
    }
}

/// What a message holds besides its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Holds {
    files: u64,
    cards: u64,
    /// Blocks of an app or buttons of an attachment.
    buttons: bool,
    /// Parts of a kind this version does not know or did not keep.
    other: bool,
}

impl Holds {
    fn of(msg: &ChatMessage) -> Self {
        let list = |v: &Option<serde_json::Value>| {
            v.as_ref()
                .and_then(|v| v.as_array())
                .is_some_and(|a| !a.is_empty())
        };
        let is_file = |a: &MessageAttachment| {
            a.kind.as_deref() == Some("file")
                || a.image_url.is_some()
                || a.audio_url.is_some()
                || a.video_url.is_some()
        };
        let atts = msg.attachments.as_deref().unwrap_or_default();
        let files = atts.iter().filter(|a| is_file(a)).count() as u64;
        let sent = msg.file.is_some() || msg.files.as_ref().is_some_and(|f| !f.is_empty());
        Self {
            files: files.max(u64::from(sent)),
            cards: atts.len() as u64 - files + u64::from(msg.bounded.more_attachments),
            buttons: list(&msg.blocks) || atts.iter().any(|a| list(&a.actions)),
            other: msg.bounded.part_hidden || msg.md.as_deref().is_some_and(md::contains_unknown),
        }
    }

    /// The line that names it; `None`: only a text.
    fn line(self) -> Option<String> {
        let mut parts = Vec::new();
        if self.files > 0 {
            parts.push(t!("moderation.console_files", count = self.files));
        }
        if self.cards > 0 {
            parts.push(t!("moderation.console_cards", count = self.cards));
        }
        if self.buttons {
            parts.push(t!("moderation.console_buttons"));
        }
        if self.other {
            parts.push(t!("moderation.console_other"));
        }
        (!parts.is_empty())
            .then(|| t!("moderation.console_holds", parts = parts.join(", ")).into_owned())
    }
}

/// One reported message.
#[derive(Debug)]
struct Card {
    /// The report's id.
    id: String,
    room: String,
    ts: Option<rocketchat::RcDate>,
    /// `None`: refused by the gate (an id over its bound).
    message: Option<CardMessage>,
}

#[derive(Debug)]
struct CardMessage {
    id: String,
    rid: String,
    text: Shown,
    holds: Holds,
    /// Edited before the report was made.
    edited: bool,
    /// Reports of the message as it reads here.
    reports: u64,
    /// The same message stands on a card before this one, as it read when a
    /// newer report was made.
    earlier: bool,
}

impl Card {
    fn new(r: ReportedMessage) -> Self {
        let room = r.room.and_then(|r| r.fname.or(r.name)).unwrap_or_default();
        Self {
            id: r.id,
            room: one_line(&room),
            ts: r.ts,
            message: r.message.map(|m| {
                let text = message_text(&m);
                let mut holds = Holds::of(&m);
                // Nothing to show: something this version does not know (a
                // location) stands in the message.
                holds.other |= text.text.is_empty() && holds == Holds::default();
                CardMessage {
                    text,
                    holds,
                    edited: m.edited_at.is_some(),
                    id: m.id,
                    rid: m.rid,
                    reports: 1,
                    earlier: false,
                }
            }),
        }
    }
}

impl Entry for Card {
    fn id(&self) -> &str {
        &self.id
    }

    fn is_shown(&self) -> bool {
        self.message.is_some()
    }

    /// The same message with the same words, all of them shown.
    fn repeats(&self, other: &Self) -> bool {
        match (&self.message, &other.message) {
            (Some(a), Some(b)) => {
                a.id == b.id && a.text == b.text && !a.text.cut && a.holds == b.holds
            }
            _ => false,
        }
    }

    fn stand_for_another(&mut self) {
        if let Some(m) = &mut self.message {
            m.reports += 1;
        }
    }
}

pub struct Details {
    pub kind: DetailKind,
    pub user_id: String,
    pub name: String,
    /// The reported messages ([`DetailKind::Messages`]).
    cards: Loaded<Card>,
    /// The reports about the user ([`DetailKind::Users`]).
    reports: Loaded<Report>,
    /// The opened reports of messages, by message id.
    msg_reports: HashMap<String, Loaded<Report>>,
    /// See [`Msg::Whole`].
    whole: Option<String>,
}

impl Details {
    fn new(kind: DetailKind, user_id: String, name: String) -> Self {
        Self {
            kind,
            user_id,
            name,
            cards: Loaded::default(),
            reports: Loaded::default(),
            msg_reports: HashMap::new(),
            whole: None,
        }
    }

    /// The server lists a message once per page, as it read when the newest
    /// report of the page was made. Without an edit until then the page's
    /// other reports are about the same words: its card shows them too.
    fn add_messages(&mut self, restart: bool, d: UserReportedMessages) {
        let listed = d.messages.len() as u64 + d.refused;
        let covered = d.count.max(listed);
        let cards: Vec<Card> = d.messages.into_iter().map(Card::new).collect();
        let edited = cards
            .iter()
            .filter_map(|c| c.message.as_ref())
            .any(|m| m.edited);
        let all_shown = d.refused == 0 && cards.iter().all(Entry::is_shown);
        self.cards.add(restart, cards, covered, d.total);
        if edited {
            self.cards.reworded |= covered > listed;
        } else if all_shown {
            self.cards.shown += covered - listed;
        }
        let mut mids = HashSet::new();
        for msg in self
            .cards
            .items
            .iter_mut()
            .filter_map(|c| c.message.as_mut())
        {
            msg.earlier = !mids.insert(msg.id.as_str());
        }
        self.msg_reports
            .retain(|mid, _| mids.contains(mid.as_str()));
    }

    fn add_reports(&mut self, restart: bool, d: UserReportsByUser) {
        let covered = d.count.max(d.reports.len() as u64);
        let reports = d.reports.into_iter().map(Report::new).collect();
        self.reports.add(restart, reports, covered, d.total);
    }

    /// The counts of the reports the user-level actions of the dialog cover.
    fn counts(&self) -> Option<Counts> {
        match self.kind {
            DetailKind::Messages => self.cards.counts(),
            DetailKind::Users => self.reports.counts(),
        }
    }

    /// Whether some of the `total` reports of the message `mid` may be about
    /// words no card shows.
    fn is_reworded(&self, mid: &str, total: u64) -> bool {
        let cards = self.cards.items.iter().filter_map(|c| c.message.as_ref());
        let of: Vec<_> = cards.filter(|m| m.id == mid).collect();
        of.iter().any(|m| m.edited) && of.iter().map(|m| m.reports).sum::<u64>() < total
    }

    /// The characters each reason shows (the one of `whole` more).
    fn reason_limit(&self) -> Limit<'_> {
        let all = self.msg_reports.values().chain([&self.reports]);
        let lens = all.flat_map(|l| l.items.iter().map(|r| (r.id.as_str(), r.reason.cost)));
        Limit::new(lens, self.whole.as_deref(), REASON_CHARS, REASONS_CHARS)
    }

    /// The characters each reported message shows.
    fn text_limit(&self) -> Limit<'_> {
        let lens = self
            .cards
            .items
            .iter()
            .filter_map(|c| Some((c.id.as_str(), c.message.as_ref()?.text.cost)));
        Limit::new(lens, self.whole.as_deref(), ROW_FOLDED_CHARS, TEXTS_CHARS)
    }
}

/// How many characters ([`Shown::cost`]) each of several texts may show so that all together
/// stay within a total.
struct Limit<'a> {
    whole: Option<&'a str>,
    each: usize,
    shared: usize,
}

impl<'a> Limit<'a> {
    /// `lens`: the texts by id. At most `each` of one, `total` of all: the
    /// one named `whole` first, then short ones whole, while the long ones
    /// share what is left evenly, so that no text takes another's place.
    fn new<'t>(
        lens: impl Iterator<Item = (&'t str, usize)>,
        whole: Option<&'a str>,
        each: usize,
        total: usize,
    ) -> Self {
        let mut left = total;
        let mut rest = Vec::new();
        for (id, chars) in lens {
            let chars = chars.min(each);
            if whole == Some(id) {
                left = left.saturating_sub(chars);
            } else {
                rest.push(chars);
            }
        }
        rest.sort_unstable();
        let mut shared = each;
        for (i, chars) in rest.iter().enumerate() {
            let part = left / (rest.len() - i);
            if *chars > part {
                shared = part;
                break;
            }
            left -= chars;
        }
        Self {
            whole,
            each,
            shared,
        }
    }

    /// The part of `t` (the text named `id`) to show.
    fn part<'t>(&self, id: &str, t: &'t Shown) -> &'t str {
        let max = if self.whole == Some(id) {
            self.each
        } else {
            self.shared
        };
        t.part(max)
    }
}

/// A name on one line: line breaks, other white space and control
/// characters are one space.
fn one_line(s: &str) -> String {
    s.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text a card shows of a reported message: at most what a folded
/// timeline row lays out ([`ROW_FOLDED_CHARS`]), read only that far, the
/// address of every link behind its label. An encrypted one says that it is.
fn message_text(msg: &ChatMessage) -> Shown {
    if crate::e2e::shown::undecrypted(msg) {
        return Shown::new(&t!("e2e.encrypted_message"), ROW_FOLDED_CHARS, true);
    }
    let max = ROW_FOLDED_CHARS + 1;
    let named = msg
        .md
        .as_deref()
        .map(|root| md::to_plain_text_prefix_with_targets(root, max))
        .filter(|s| !s.trim().is_empty());
    let text = named.unwrap_or_else(|| crate::room::render::plain_text_prefix(msg, max));
    let mut shown = Shown::new(&text, ROW_FOLDED_CHARS, true);
    // Blanks at the end of what was read may stand before words that were not.
    shown.cut |=
        text.chars().nth(ROW_FOLDED_CHARS).is_some() || crate::room::render::plain_text_cut(msg);
    shown
}

pub struct State {
    pub tab: Tab,
    pub messages: List<ReportedMessagesRow>,
    pub users: List<UserReportsRow>,
    pub details: Option<Details>,
    pub busy: bool,
    /// The number of the last request for a part of the details.
    request: u64,
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    pub fn new() -> Self {
        Self {
            tab: Tab::Messages,
            messages: List::new(Some(("reports.ts", false))),
            users: List::new(Some(("reports.ts", false))),
            details: None,
            busy: false,
            request: 0,
        }
    }

    fn list(&mut self) -> &mut List<ReportedMessagesRow> {
        &mut self.messages
    }

    pub fn load(&mut self, cx: &mut Cx<'_, '_>) -> Task<Message> {
        match self.tab {
            Tab::Messages => {
                let l = self.list();
                let req = l.begin();
                let filter = ModerationFilter {
                    selector: l.search_term(),
                    ..ModerationFilter::default()
                };
                let page = RestPage::new(l.offset, l.page_size);
                cx.ctx.rest_task(
                    move |r| async move { r.moderation_reports_by_users(&filter, &page).await },
                    move |r| Message::Moderation(Msg::MessagesLoaded(req, r)),
                )
            }
            Tab::Users => {
                let l = &mut self.users;
                let req = l.begin();
                let filter = ModerationFilter {
                    selector: l.search_term(),
                    ..ModerationFilter::default()
                };
                let page = RestPage::new(l.offset, l.page_size);
                cx.ctx.rest_task(
                    move |r| async move { r.moderation_user_reports(&filter, &page).await },
                    move |r| Message::Moderation(Msg::UsersLoaded(req, r)),
                )
            }
        }
    }

    /// Loads the next page of the details, or the first one again.
    fn details(&mut self, restart: bool, cx: &mut Cx<'_, '_>) -> Task<Message> {
        let Some(d) = &mut self.details else {
            return Task::none();
        };
        self.request += 1;
        let req = self.request;
        let id = d.user_id.clone();
        match d.kind {
            DetailKind::Messages => {
                let page = d.cards.begin(req, restart);
                cx.ctx.rest_task(
                    move |r| async move {
                        r.moderation_user_reported_messages(&id, None, &page)
                            .await
                            .map(Box::new)
                    },
                    move |r| Message::Moderation(Msg::Details(req, r)),
                )
            }
            DetailKind::Users => {
                let page = d.reports.begin(req, restart);
                cx.ctx.rest_task(
                    move |r| async move {
                        r.moderation_user_reports_by_user_id(&id, &page)
                            .await
                            .map(Box::new)
                    },
                    move |r| Message::Moderation(Msg::UserReports(req, r)),
                )
            }
        }
    }

    /// Loads the next page of an opened message's reports, or the first one
    /// again.
    fn msg_reports(&mut self, mid: String, restart: bool, cx: &mut Cx<'_, '_>) -> Task<Message> {
        let Some(l) = self
            .details
            .as_mut()
            .and_then(|d| d.msg_reports.get_mut(&mid))
        else {
            return Task::none();
        };
        self.request += 1;
        let req = self.request;
        let page = l.begin(req, restart);
        let mid2 = mid.clone();
        cx.ctx.rest_task(
            move |r| async move { r.moderation_message_reports(&mid, &page).await },
            move |r| Message::Moderation(Msg::MsgReports(mid2, req, r)),
        )
    }

    /// The reports `action` dismisses and what was shown of them. `None`:
    /// not known here.
    fn covered(&self, action: &Action) -> Option<Counts> {
        let details = self.details.as_ref();
        match action {
            Action::DeleteMessage { mid, .. } | Action::DismissMessage(mid) => {
                details?.msg_reports.get(mid)?.counts()
            }
            Action::DismissUser { user_id, .. }
            | Action::DeleteAll(user_id)
            | Action::Deactivate { user_id, .. } => match details {
                Some(d) => d.counts().filter(|_| d.user_id == *user_id),
                // From the table: the row's count, when no search narrows it.
                None => self
                    .users
                    .items
                    .iter()
                    .find(|r| r.reported_user.id == *user_id && self.users.search_term().is_none())
                    .map(|r| Counts {
                        total: r.count,
                        unseen: r.count,
                        moved: false,
                    }),
            },
            Action::ResetAvatar(_) => None,
        }
    }

    /// Whether `action` covers reports of a listed message whose wording was
    /// not shown.
    fn hides_wording(&self, action: &Action, covered: Counts) -> bool {
        let Some(d) = &self.details else {
            return false;
        };
        match action {
            Action::DeleteMessage { mid, .. } | Action::DismissMessage(mid) => {
                d.is_reworded(mid, covered.total)
            }
            _ => d.kind == DetailKind::Messages && d.cards.reworded,
        }
    }

    /// Title and text of the question before `action`: what it does, to how
    /// many reports, and how many of them were not shown.
    fn question(&self, action: &Action) -> (String, String) {
        let (title, mut body) = match action {
            Action::DeleteMessage { .. } => (
                t!("admin.mod.delete_message"),
                vec![t!("admin.mod.delete_message_body")],
            ),
            Action::DeleteAll(_) => (
                t!("admin.mod.delete_all"),
                vec![t!("admin.mod.delete_all_body")],
            ),
            Action::Deactivate { user_reports, .. } => (
                t!("admin.mod.deactivate"),
                if *user_reports {
                    vec![t!("admin.mod.deactivate_body")]
                } else {
                    vec![
                        t!("admin.mod.delete_all_body"),
                        t!("admin.mod.deactivate_body"),
                        t!("moderation.console_other_tab"),
                    ]
                },
            ),
            Action::ResetAvatar(_) => (
                t!("admin.mod.reset_avatar"),
                vec![t!("admin.mod.reset_avatar_body")],
            ),
            Action::DismissMessage(_) | Action::DismissUser { .. } => {
                (t!("admin.mod.dismiss"), vec![t!("admin.mod.dismiss_body")])
            }
        };
        if !matches!(action, Action::ResetAvatar(_)) {
            match self.covered(action) {
                Some(c) => {
                    body.push(t!("moderation.console_covered", total = c.total));
                    if c.unseen > 0 {
                        body.push(t!("moderation.console_unseen", count = c.unseen));
                    }
                    if c.moved {
                        body.push(t!("moderation.console_moved"));
                    }
                    if self.hides_wording(action, c) {
                        body.push(t!("moderation.console_wording"));
                    }
                }
                None => body.push(t!("moderation.console_unknown")),
            }
            // The server takes the reports there are when the call arrives.
            let deletes = matches!(
                action,
                Action::DeleteAll(_)
                    | Action::Deactivate {
                        user_reports: false,
                        ..
                    }
            );
            body.push(if deletes {
                t!("moderation.console_later_deleted")
            } else {
                t!("moderation.console_later")
            });
        }
        (title.into_owned(), body.join("\n"))
    }

    pub fn update(&mut self, m: Msg, cx: &mut Cx<'_, '_>) -> Task<Message> {
        match m {
            Msg::List(m) => {
                let step = match self.tab {
                    Tab::Messages => self.messages.update(m),
                    Tab::Users => self.users.update(m),
                };
                return match step {
                    Step::None => Task::none(),
                    Step::Wait(t) => t.map(|m| Message::Moderation(Msg::List(m))),
                    Step::Load => self.load(cx),
                };
            }
            Msg::MessagesLoaded(req, r) => {
                if self
                    .messages
                    .finish(req, r.map_err(|f| err_text(&f, cx.i18n)))
                    && self.tab == Tab::Messages
                {
                    return self.load(cx);
                }
            }
            Msg::UsersLoaded(req, r) => {
                if self.users.finish(req, r.map_err(|f| err_text(&f, cx.i18n)))
                    && self.tab == Tab::Users
                {
                    return self.load(cx);
                }
            }
            Msg::Tab(t) => {
                self.tab = t;
                return self.load(cx);
            }
            Msg::Open(user_id, name) => {
                self.details = Some(Details::new(DetailKind::Messages, user_id, name));
                return self.details(true, cx);
            }
            Msg::OpenUser(user_id, name) => {
                self.details = Some(Details::new(DetailKind::Users, user_id, name));
                return self.details(true, cx);
            }
            Msg::Details(req, r) => {
                let Some(d) = &mut self.details else {
                    return Task::none();
                };
                let Some(restart) = d.cards.answered(req) else {
                    return Task::none();
                };
                match r {
                    Ok(page) => {
                        d.add_messages(restart, *page);
                        if restart {
                            // Reload the opened report lists too.
                            let mids: Vec<String> = d.msg_reports.keys().cloned().collect();
                            return Task::batch(
                                mids.into_iter().map(|mid| self.msg_reports(mid, true, cx)),
                            );
                        }
                    }
                    Err(f) => cx.fail(&f),
                }
            }
            Msg::UserReports(req, r) => {
                let Some(d) = &mut self.details else {
                    return Task::none();
                };
                let Some(restart) = d.reports.answered(req) else {
                    return Task::none();
                };
                match r {
                    Ok(page) => d.add_reports(restart, *page),
                    Err(f) => cx.fail(&f),
                }
            }
            Msg::More => return self.details(false, cx),
            Msg::Reload => return self.details(true, cx),
            Msg::ToggleReports(mid) => {
                let Some(d) = &mut self.details else {
                    return Task::none();
                };
                if d.msg_reports.remove(&mid).is_none() {
                    d.msg_reports.insert(mid.clone(), Loaded::default());
                    return self.msg_reports(mid, true, cx);
                }
            }
            Msg::MsgReports(mid, req, r) => {
                let list = self
                    .details
                    .as_mut()
                    .and_then(|d| d.msg_reports.get_mut(&mid));
                let Some((list, restart)) = list.and_then(|l| {
                    let restart = l.answered(req)?;
                    Some((l, restart))
                }) else {
                    return Task::none();
                };
                match r {
                    Ok(p) => {
                        let covered = p.raw_len as u64;
                        let reports = p.items.into_iter().map(Report::new).collect();
                        list.add(restart, reports, covered, p.total);
                    }
                    Err(f) => cx.fail(&f),
                }
            }
            Msg::MoreReports(mid) => return self.msg_reports(mid, false, cx),
            Msg::ReloadReports(mid) => return self.msg_reports(mid, true, cx),
            Msg::Whole(id) => {
                if let Some(d) = &mut self.details {
                    d.whole = Some(id);
                }
            }
            Msg::CloseDialog => self.details = None,
            Msg::Ask(a) => {
                let (title, body) = self.question(&a);
                cx.ask(Confirm {
                    title,
                    body,
                    danger: !matches!(a, Action::DismissMessage(_) | Action::DismissUser { .. }),
                    yes_label: t!("admin.mod.confirm").into_owned(),
                    yes: Box::new(Message::Moderation(Msg::Run(a))),
                });
            }
            Msg::Run(a) => {
                self.busy = true;
                let close = matches!(a, Action::DismissUser { .. } | Action::Deactivate { .. });
                return cx.ctx.rest_task(
                    move |r| async move {
                        match a {
                            Action::DeleteMessage { rid, mid } => {
                                r.moderation_delete_message(&rid, &mid).await?;
                                r.moderation_dismiss_message_reports(&mid, None, None).await
                            }
                            Action::DismissMessage(mid) => {
                                r.moderation_dismiss_message_reports(&mid, None, None).await
                            }
                            Action::DismissUser {
                                user_id,
                                user_reports,
                            } => {
                                if user_reports {
                                    r.moderation_dismiss_user_reports(&user_id, None, None)
                                        .await
                                } else {
                                    r.moderation_dismiss_reports_of_user(&user_id, None, None)
                                        .await
                                }
                            }
                            Action::DeleteAll(user_id) => {
                                r.moderation_delete_reported_messages(&user_id, None).await
                            }
                            Action::Deactivate {
                                user_id,
                                user_reports,
                            } => {
                                if !user_reports {
                                    r.moderation_delete_reported_messages(&user_id, None)
                                        .await?;
                                }
                                // The web always relinquishes ownership here.
                                r.admin_set_active_status(&user_id, false, true).await?;
                                r.moderation_dismiss_user_reports(&user_id, None, None)
                                    .await
                            }
                            Action::ResetAvatar(user_id) => r.users_reset_avatar(&user_id).await,
                        }
                    },
                    move |r| Message::Moderation(Msg::Ran(close, r)),
                );
            }
            Msg::Ran(close, r) => {
                self.busy = false;
                if cx.check(&r) {
                    cx.ok(t!("admin.mod.done").into_owned());
                    if close {
                        self.details = None;
                    }
                    let d = self.details(true, cx);
                    return Task::batch([self.load(cx), d]);
                }
            }
        }
        Task::none()
    }

    pub fn view<'a>(&'a self, _v: &V<'a>) -> Element<'a, Message> {
        let m = Message::Moderation;
        let lm = |x| Message::Moderation(Msg::List(x));
        let mut tabs = row![].spacing(SPACE_2);
        for (tab, label) in [
            (Tab::Messages, t!("admin.mod.messages")),
            (Tab::Users, t!("admin.mod.users")),
        ] {
            tabs = tabs.push(
                button(text(label).size(TEXT_SMALL))
                    .padding([6, 12])
                    .style(if tab == self.tab {
                        style::button_primary
                    } else {
                        style::button_secondary
                    })
                    .on_press(m(Msg::Tab(tab))),
            );
        }
        let query = match self.tab {
            Tab::Messages => &self.messages.query,
            Tab::Users => &self.users.query,
        };
        let list = match self.tab {
            Tab::Messages => {
                let rows = self
                    .messages
                    .items
                    .iter()
                    .map(|r| {
                        (
                            vec![
                                column![
                                    text(one_line(r.name.as_deref().unwrap_or_default()))
                                        .size(TEXT_BODY)
                                        .font(font_medium()),
                                    muted(format!("@{}", r.username.clone().unwrap_or_default())),
                                ]
                                .into(),
                                small(one_line(r.message.as_deref().unwrap_or_default())),
                                muted(
                                    r.rooms
                                        .iter()
                                        .map(|x| {
                                            one_line(
                                                x.fname
                                                    .as_deref()
                                                    .or(x.name.as_deref())
                                                    .unwrap_or_default(),
                                            )
                                        })
                                        .collect::<Vec<_>>()
                                        .join(", "),
                                ),
                                muted(date(r.ts)),
                                small(r.count.to_string()),
                            ],
                            Some(m(Msg::Open(
                                r.user_id.clone(),
                                r.username.clone().unwrap_or_default(),
                            ))),
                        )
                    })
                    .collect();
                list_view(
                    &self.messages,
                    move || {
                        table(
                            vec![
                                col(t!("admin.mod.user"), 2),
                                col(t!("admin.mod.message"), 4),
                                col(t!("admin.mod.rooms"), 2),
                                col(t!("admin.mod.reported_at"), 2),
                                col(t!("admin.mod.reports"), 1),
                            ],
                            None,
                            |_| Message::Noop,
                            rows,
                        )
                    },
                    lm,
                    t!("admin.mod.empty").into_owned(),
                )
            }
            Tab::Users => {
                let rows = self
                    .users
                    .items
                    .iter()
                    .map(|r| {
                        let u = &r.reported_user;
                        (
                            vec![
                                column![
                                    text(one_line(u.name.as_deref().unwrap_or_default()))
                                        .size(TEXT_BODY)
                                        .font(font_medium()),
                                    muted(format!("@{}", u.username.clone().unwrap_or_default())),
                                ]
                                .into(),
                                muted(
                                    u.emails
                                        .first()
                                        .map(|e| e.address.clone())
                                        .unwrap_or_default(),
                                ),
                                muted(date(r.ts)),
                                small(r.count.to_string()),
                                row![ghost_button(
                                    t!("admin.mod.dismiss"),
                                    Some(m(Msg::Ask(Action::DismissUser {
                                        user_id: u.id.clone(),
                                        user_reports: true
                                    })))
                                ),]
                                .into(),
                            ],
                            Some(m(Msg::OpenUser(
                                u.id.clone(),
                                u.username.clone().unwrap_or_default(),
                            ))),
                        )
                    })
                    .collect();
                list_view(
                    &self.users,
                    move || {
                        table(
                            vec![
                                col(t!("admin.mod.user"), 3),
                                col(t!("admin.users.email"), 3),
                                col(t!("admin.mod.reported_at"), 2),
                                col(t!("admin.mod.reports"), 1),
                                col("", 2),
                            ],
                            None,
                            |_| Message::Noop,
                            rows,
                        )
                    },
                    lm,
                    t!("admin.mod.empty").into_owned(),
                )
            }
        };
        column![
            title_row(
                t!("admin.section.moderation").into_owned(),
                vec![chip(t!("admin.beta"), ChipKind::Primary)]
            ),
            tabs,
            search_bar(
                query,
                t!("admin.search").into_owned(),
                move |s| lm(ListMsg::Search(s)),
                lm(ListMsg::Reload)
            ),
            list,
        ]
        .spacing(SPACE_4)
        .into()
    }

    pub fn overlay<'a>(&'a self, v: &V<'a>) -> Option<Element<'a, Message>> {
        let d = self.details.as_ref()?;
        let m = Message::Moderation;
        let ws = v.ctx.workspace;
        let can_act = has_permission(ws, "manage-moderation-actions", None);
        let can_deactivate = has_permission(ws, "edit-other-user-active-status", None);
        let act = |ok: bool, a: Action| (ok && can_act && !self.busy).then(|| m(Msg::Ask(a)));
        let uid = d.user_id.clone();
        let mut body = column![].spacing(SPACE_3);
        let reasons = d.reason_limit();
        match d.kind {
            DetailKind::Messages => {
                let texts = d.text_limit();
                for card in &d.cards.items {
                    body = body.push(match &card.message {
                        Some(msg) => message_card(
                            card,
                            msg,
                            &texts,
                            d.msg_reports.get(&msg.id),
                            &reasons,
                            can_act,
                        ),
                        // Refused by the gate: the report stays visible,
                        // the user-level actions below still apply.
                        None => unavailable_card(card),
                    });
                }
                body = body.push(list_foot(
                    &d.cards,
                    t!("admin.mod.no_messages"),
                    d.cards
                        .reworded
                        .then(|| t!("moderation.console_wording").into_owned()),
                    Msg::More,
                    Msg::Reload,
                ));
            }
            DetailKind::Users => {
                for r in &d.reports.items {
                    body = body.push(report_card(r, &reasons));
                }
                body = body.push(list_foot(
                    &d.reports,
                    t!("admin.mod.no_reports"),
                    None,
                    Msg::More,
                    Msg::Reload,
                ));
            }
        }
        let user_reports = d.kind == DetailKind::Users;
        let mut actions = row![
            secondary_button(
                if user_reports {
                    t!("admin.mod.dismiss")
                } else {
                    t!("admin.mod.dismiss_all")
                },
                act(
                    true,
                    Action::DismissUser {
                        user_id: uid.clone(),
                        user_reports,
                    }
                )
            ),
            secondary_button(
                t!("admin.mod.reset_avatar"),
                act(true, Action::ResetAvatar(uid.clone()))
            ),
        ]
        .spacing(SPACE_2);
        if !user_reports {
            actions = actions.push(danger_button(
                t!("admin.mod.delete_all"),
                act(true, Action::DeleteAll(uid.clone())),
            ));
        }
        actions = actions.push(
            danger_button(
                t!("admin.mod.deactivate"),
                act(
                    can_deactivate,
                    Action::Deactivate {
                        user_id: uid.clone(),
                        user_reports,
                    },
                ),
            )
            .icon(Icon::Ban),
        );
        body = body.push(actions.wrap());
        Some(dialog(
            t!("admin.mod.details", user = d.name.clone()),
            body,
            vec![],
            Some(m(Msg::CloseDialog)),
        ))
    }
}

/// What stands under a list of reports: how many of how many are shown, what
/// else is to be said of the others (`note`), and the button for the next
/// page (again, when the last request failed) or for a list that changed
/// while its pages were loaded.
fn list_foot<'a, T: Entry>(
    list: &Loaded<T>,
    none: impl Into<String>,
    note: Option<String>,
    more: Msg,
    reload: Msg,
) -> Element<'a, Message> {
    let Some(c) = list.counts() else {
        return if list.request.is_some() {
            muted(t!("admin.loading"))
        } else {
            foot(vec![], Some((t!("admin.retry").into_owned(), reload)))
        };
    };
    let mut lines = Vec::new();
    if c.total == 0 && list.items.is_empty() {
        lines.push(none.into());
    } else if c.unseen > 0 || !c.moved {
        lines.push(
            t!(
                "moderation.console_shown",
                what = t!("admin.mod.reports"),
                shown = c.total - c.unseen,
                total = c.total
            )
            .into_owned(),
        );
    }
    lines.extend(note);
    if c.moved {
        lines.push(t!("moderation.console_moved").into_owned());
    }
    let button = if list.request.is_some() {
        lines.push(t!("admin.loading").into_owned());
        None
    } else if list.has_more() {
        Some((t!("room_render.show_more").into_owned(), more))
    } else if c.moved {
        Some((t!("admin.refresh").into_owned(), reload))
    } else {
        None
    };
    foot(lines, button)
}

/// Texts that wrap, and a button on a line of its own: no text takes its
/// place.
fn foot<'a>(lines: Vec<String>, button: Option<(String, Msg)>) -> Element<'a, Message> {
    let mut c = column(lines.into_iter().map(|l| {
        text(l)
            .size(TEXT_SMALL)
            .style(style::text_secondary)
            // Thai has no blanks between words.
            .wrapping(rustket_ui::widget::text::Wrapping::WordOrGlyph)
            .into()
    }))
    .spacing(SPACE_1);
    if let Some((label, press)) = button {
        c = c.push(ghost_button(label, Some(Message::Moderation(press))));
    }
    c.into()
}

/// `t` as far as `limit` lets it show; when that is not all of it, a button
/// that gives it more room, and `cut` when there was more than a card shows.
fn shown_text<'a>(
    id: &str,
    t: &Shown,
    limit: &Limit<'_>,
    cut: impl Into<String>,
) -> iced::widget::Column<'a, Message> {
    let part = limit.part(id, t);
    let mut c = column![prose(part.to_owned()).size(TEXT_SMALL)].spacing(SPACE_1);
    if part.len() < t.text.len() {
        c = c.push(ghost_button(
            t!("room_render.show_more"),
            Some(Message::Moderation(Msg::Whole(id.to_owned()))),
        ));
    }
    if t.cut || part.len() < t.text.len() {
        c = c.push(muted(cut));
    }
    c
}

/// The room and date line of a reported message's card.
fn card_head<'a>(card: &Card) -> Element<'a, Message> {
    row![
        muted(format!("#{}", card.room)),
        container(muted(date(card.ts)))
            .width(Length::Fill)
            .align_right(Length::Fill),
    ]
    .into()
}

/// A report whose message the gate refused (an id over its bound): no
/// message, so no message actions; the dialog's user-level actions stay.
fn unavailable_card<'a>(card: &Card) -> Element<'a, Message> {
    container(column![card_head(card), muted(t!("admin.mod.message_unavailable"))].spacing(SPACE_1))
        .padding(SPACE_3)
        .width(Length::Fill)
        .style(style::container_card)
        .into()
}

/// One reported message with its actions and (when opened) its reports,
/// which stand once, under the message as the newest report has it.
/// Its pictures are not loaded and its links are text.
fn message_card<'a>(
    card: &'a Card,
    msg: &'a CardMessage,
    texts: &Limit<'_>,
    reports: Option<&'a Loaded<Report>>,
    reasons: &Limit<'_>,
    can_act: bool,
) -> Element<'a, Message> {
    let m = Message::Moderation;
    let mut c = column![card_head(card)].spacing(SPACE_1);
    if msg.earlier {
        c = c.push(muted(t!("moderation.console_earlier")));
    }
    if !msg.text.text.is_empty() {
        c = c.push(shown_text(
            &card.id,
            &msg.text,
            texts,
            t!("room_render.text_cut"),
        ));
    }
    if let Some(line) = msg.holds.line() {
        c = c.push(muted(line));
    }
    let mut actions = row![].spacing(SPACE_1);
    if !msg.earlier {
        actions = actions.push(ghost_button(
            if reports.is_some() {
                t!("admin.mod.hide_reports")
            } else {
                t!("admin.mod.show_reports")
            },
            Some(m(Msg::ToggleReports(msg.id.clone()))),
        ));
    }
    actions = actions
        .push(ghost_button(
            t!("admin.mod.dismiss"),
            can_act.then(|| m(Msg::Ask(Action::DismissMessage(msg.id.clone())))),
        ))
        .push(ghost_button(
            t!("admin.mod.delete_message"),
            can_act.then(|| {
                m(Msg::Ask(Action::DeleteMessage {
                    rid: msg.rid.clone(),
                    mid: msg.id.clone(),
                }))
            }),
        ));
    c = c.push(actions.wrap());
    if let Some(list) = reports.filter(|_| !msg.earlier) {
        let mut l = column![].spacing(SPACE_2);
        for r in &list.items {
            l = l.push(report_card(r, reasons));
        }
        l = l.push(list_foot(
            list,
            t!("admin.mod.no_reports"),
            None,
            Msg::MoreReports(msg.id.clone()),
            Msg::ReloadReports(msg.id.clone()),
        ));
        c = c.push(l);
    }
    container(c)
        .padding(SPACE_3)
        .width(Length::Fill)
        .style(style::container_card)
        .into()
}

/// One report in a frame of its own: its reason cannot pass for the next
/// report.
fn report_card<'a>(r: &'a Report, reasons: &Limit<'_>) -> Element<'a, Message> {
    container(report_entry(r, reasons))
        .padding(SPACE_3)
        .width(Length::Fill)
        .style(style::container_card)
        .into()
}

/// Reporter, date and reason of one report. The username, which the server
/// keeps unique, stands first and apart; the name, which its owner chooses
/// freely, has a line of its own.
fn report_entry<'a>(r: &'a Report, reasons: &Limit<'_>) -> Element<'a, Message> {
    let by = match &r.username {
        Some(u) => format!("@{u}"),
        None => t!("admin.mod.unknown_reporter").into_owned(),
    };
    let mut c = column![
        row![
            text(t!("admin.mod.reported_by", user = by))
                .size(TEXT_SMALL)
                .font(font_medium())
                .width(Length::Fill),
            muted(date(r.ts)),
        ]
        .spacing(SPACE_2)
    ]
    .spacing(SPACE_1);
    if let Some(name) = &r.name {
        c = c.push(
            ellipsis(name.as_str())
                .size(TEXT_SMALL)
                .style(|t: &iced::Theme| Some(rustket_ui::tokens(t).text_secondary)),
        );
    }
    if r.reason.text.is_empty() {
        return c.into();
    }
    c.push(shown_text(
        &r.id,
        &r.reason,
        reasons,
        t!("moderation.console_reason_cut"),
    ))
    .into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::component::ViewCtx;

    /// What `f` makes of the dialog of `state`.
    fn with_dialog<R>(state: &State, f: impl FnOnce(Element<'_, Message>) -> R) -> R {
        let (sid, url) = (
            rustket_core::ServerId("s".into()),
            rocketchat::ServerUrl::parse("http://localhost:3000").unwrap(),
        );
        let ws = rustket_core::Workspace::new();
        let images = crate::images::Images::new(None);
        let config = rustket_core::config::AppConfig::default();
        let i18n = rustket_core::admin::server_i18n::ServerI18n::default();
        let v = V {
            ctx: ViewCtx {
                server_id: &sid,
                server: &url,
                workspace: &ws,
                images: &images,
                config: &config,
                connected: true,
                now: std::time::Instant::now(),
            },
            i18n: &i18n,
            license: None,
        };
        f(state.overlay(&v).unwrap())
    }

    /// The texts of the dialog of `state`.
    fn dialog_texts(state: &State) -> Vec<String> {
        rust_i18n::set_locale("en");
        with_dialog(state, crate::tree_probe::texts)
    }

    fn counts(total: u64, unseen: u64) -> Counts {
        Counts {
            total,
            unseen,
            moved: false,
        }
    }

    /// The details of `u1` with these pages of reported messages.
    fn messages(pages: impl IntoIterator<Item = Value>) -> State {
        let mut d = Details::new(DetailKind::Messages, "u1".into(), "bob".into());
        for page in pages {
            d.add_messages(false, serde_json::from_value(page).unwrap());
        }
        State {
            details: Some(d),
            ..State::new()
        }
    }

    /// The details of `u1` with these pages of reports about them.
    fn user_reports(pages: impl IntoIterator<Item = Value>) -> State {
        let mut d = Details::new(DetailKind::Users, "u1".into(), "bob".into());
        for page in pages {
            d.add_reports(false, serde_json::from_value(page).unwrap());
        }
        State {
            details: Some(d),
            ..State::new()
        }
    }

    fn reported(id: &str, message: Value) -> Value {
        let mut m = json!({"_id": format!("m-{id}"), "rid": "r1", "msg": ""});
        for (k, v) in message.as_object().unwrap() {
            m[k] = v.clone();
        }
        json!({"_id": id, "ts": "2026-12-01T10:00:00.000Z",
               "room": {"_id": "r1", "name": "general"}, "message": m})
    }

    fn report(id: &str, reason: &str) -> Value {
        json!({"_id": id, "ts": "2026-12-01T10:00:00.000Z", "description": reason,
               "reportedBy": {"_id": "u2", "username": "mallory", "name": "Mallory"}})
    }

    const EDITED: &str = "2026-12-01T09:30:00.000Z";

    /// Several reports of a message that was never edited are about the words
    /// its card shows: nothing is called unseen.
    #[test]
    fn reports_of_an_unchanged_message_are_shown_by_its_card() {
        let page = |n: u64| {
            json!({"messages": [reported("r5", json!({"_id": "M", "msg": "hello"}))],
                   "count": n, "offset": 0, "total": 5})
        };
        let all = Action::DismissUser {
            user_id: "u1".into(),
            user_reports: false,
        };
        let wording = t!("moderation.console_wording").into_owned();
        let mut state = messages([page(5)]);
        let texts = dialog_texts(&state);
        assert_eq!(count(&texts, "Reports: 5 of 5 shown"), 1, "{texts:?}");
        assert_eq!(count(&texts, &wording), 0);
        assert_eq!(state.covered(&all), Some(counts(5, 0)));
        let mut opened = Loaded::default();
        let list = ["a", "b", "c", "d", "e"]
            .map(|id| Report::new(serde_json::from_value(report(id, "spam")).unwrap()));
        opened.add(true, list.into(), 5, 5);
        let d = state.details.as_mut().unwrap();
        d.msg_reports.insert("M".into(), opened);
        for a in [all.clone(), Action::DismissMessage("M".into())] {
            let q = state.question(&a).1;
            assert!(!q.contains("Not shown") && !q.contains(&wording), "{q}");
        }

        // An entry this client did not keep is not shown, whatever the rest.
        let mut refusing = page(5);
        refusing["messages"][0]["message"]["_id"] = "x".repeat(300).into();
        let state = messages([refusing]);
        assert_eq!(state.covered(&all), Some(counts(5, 5)));
        assert!(!state.question(&all).1.contains(&wording));
    }

    /// What people wrote keeps its direction marks; a name has none, and one
    /// of which nothing is seen has no line.
    #[test]
    fn reported_words_keep_their_marks() {
        let words = "\u{200F}C++ \u{200F}!";
        let page = json!({"messages": [reported("r1", json!({"_id": "M", "msg": words}))],
            "count": 1, "offset": 0, "total": 1});
        let all = dialog_texts(&messages([page]));
        assert_eq!(count(&all, words), 1, "{all:?}");
        let by = |name: &str| {
            let mut r = report("r1", words);
            r["reportedBy"]["name"] = name.into();
            dialog_texts(&user_reports([
                json!({"reports": [r], "count": 1, "offset": 0, "total": 1}),
            ]))
        };
        let all = by("\u{200F}Bob");
        assert_eq!((count(&all, words), count(&all, "Bob")), (1, 1), "{all:?}");
        let unseen = by("\u{200F}");
        assert_eq!(unseen.len(), all.len() - 1, "{unseen:?}");
    }

    fn count(texts: &[String], s: &str) -> usize {
        texts.iter().filter(|t| t.as_str() == s).count()
    }

    /// A report whose message the gate refused (its id is over 255 bytes)
    /// is listed as the placeholder card, without message actions, beside
    /// an ordinary one; the user-level actions stay.
    #[test]
    fn a_refused_message_is_a_placeholder_card() {
        let state = messages([json!({
            "messages": [
                reported("rep1", json!({"_id": "x".repeat(300), "msg": "hidden text"})),
                reported("rep2", json!({"msg": "ordinary text"})),
            ],
            "count": 2, "offset": 0, "total": 2
        })]);
        let texts = dialog_texts(&state);
        assert_eq!(count(&texts, &t!("admin.mod.message_unavailable")), 1);
        assert_eq!(count(&texts, "#general"), 2, "{texts:?}");
        assert_eq!(count(&texts, "ordinary text"), 1, "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("hidden text")));
        // Message actions only on the ordinary card; the user's stay.
        assert_eq!(count(&texts, &t!("admin.mod.delete_message")), 1);
        assert_eq!(count(&texts, &t!("admin.mod.dismiss")), 1);
        assert_eq!(count(&texts, &t!("admin.mod.dismiss_all")), 1);
        assert_eq!(count(&texts, &t!("admin.mod.deactivate")), 1);
        // The refused one counts as not shown.
        let dismiss = Action::DismissUser {
            user_id: "u1".into(),
            user_reports: false,
        };
        assert_eq!(state.covered(&dismiss), Some(counts(2, 1)));
    }

    /// A reported message whose text the gate cut says so under its text;
    /// an ordinary one does not.
    #[test]
    fn a_cut_reported_message_says_so() {
        let state = messages([json!({
            "messages": [
                reported("rep1", json!({"msg": "a".repeat(rocketchat::bound::MAX_TEXT + 1)})),
                reported("rep2", json!({"msg": "ordinary text"})),
            ],
            "count": 2, "offset": 0, "total": 2
        })]);
        let texts = dialog_texts(&state);
        assert_eq!(count(&texts, &t!("room_render.text_cut")), 1);
        assert_eq!(count(&texts, "ordinary text"), 1);
        // Also when only blanks were read of what follows the first words.
        for blank in ["\n", " "] {
            let msg = format!("first{}last", blank.repeat(ROW_FOLDED_CHARS));
            let state = messages([json!({
                "messages": [reported("rep1", json!({ "msg": msg }))],
                "count": 1, "offset": 0, "total": 1
            })]);
            let texts = dialog_texts(&state);
            assert_eq!(count(&texts, "first"), 1);
            assert_eq!(count(&texts, &t!("room_render.text_cut")), 1, "{blank:?}");
        }
    }

    /// A reported message of up to 1 MiB that the gate kept whole is laid
    /// out only as far as a folded timeline row, with the note; one that
    /// fits is shown whole, without it. Many of them share one bound.
    #[test]
    fn a_long_reported_message_shows_its_beginning() {
        let page = |texts: Vec<String>| {
            let list: Vec<Value> = texts
                .iter()
                .enumerate()
                .map(|(i, t)| reported(&format!("rep{i}"), json!({ "msg": t })))
                .collect();
            json!({"messages": list, "count": list.len(), "offset": 0, "total": list.len()})
        };
        let state = messages([page(vec![
            "a".repeat(rocketchat::bound::MAX_TEXT),
            "b".repeat(ROW_FOLDED_CHARS),
        ])]);
        let texts = dialog_texts(&state);
        let long = texts.iter().find(|t| t.starts_with("aaaa")).unwrap();
        assert_eq!(long.chars().count(), ROW_FOLDED_CHARS);
        assert_eq!(count(&texts, &"b".repeat(ROW_FOLDED_CHARS)), 1);
        assert_eq!(count(&texts, &t!("room_render.text_cut")), 1);

        let mut many = vec!["a".repeat(ROW_FOLDED_CHARS + 1); 49];
        many.push("the short one".into());
        let texts = dialog_texts(&messages([page(many)]));
        let shown: usize = texts
            .iter()
            .filter(|t| t.starts_with("aaaa"))
            .map(|t| t.chars().count())
            .sum();
        assert!(shown > 0 && shown <= TEXTS_CHARS, "{shown}");
        assert_eq!(count(&texts, "the short one"), 1);
    }

    /// The question before dismissing or deleting names the reports it
    /// covers and the ones that were not shown, page by page, also those the
    /// client refused, and the ones that come in meanwhile.
    #[test]
    fn the_question_counts_unseen_reports() {
        let page = |from: usize, len: usize, total: usize| {
            let list: Vec<Value> = (from..from + len)
                .map(|i| report(&format!("p{i}"), "spam"))
                .collect();
            json!({"reports": list, "count": len, "offset": from, "total": total})
        };
        let ask = |state: &State, a: Action| {
            rust_i18n::set_locale("en");
            state.question(&a).1
        };
        let dismiss = |user_reports| Action::DismissUser {
            user_id: "u1".into(),
            user_reports,
        };
        let covered = |n: u64| t!("moderation.console_covered", total = n).into_owned();
        let unseen = |n: u64| t!("moderation.console_unseen", count = n).into_owned();
        rust_i18n::set_locale("en");
        let later = t!("moderation.console_later").into_owned();
        let deleted = t!("moderation.console_later_deleted").into_owned();
        let moved = t!("moderation.console_moved").into_owned();
        let wording = t!("moderation.console_wording").into_owned();

        let state = user_reports([page(0, 50, 120)]);
        let q = ask(&state, dismiss(true));
        assert!(q.contains(&covered(120)) && q.contains(&unseen(70)), "{q}");
        assert!(q.contains(&later), "{q}");
        let texts = dialog_texts(&state);
        assert!(texts.iter().any(|t| t.contains("50 of 120")), "{texts:?}");
        assert_eq!(count(&texts, &t!("room_render.show_more")), 1);

        // One came in before the second page: the last one of the first page
        // came again and is there once.
        let state = user_reports([page(0, 50, 120), page(49, 50, 121)]);
        assert_eq!(
            state.details.as_ref().unwrap().reports.items.len(),
            99,
            "each report once"
        );
        let q = ask(&state, dismiss(true));
        assert!(q.contains(&covered(121)) && q.contains(&unseen(22)), "{q}");
        assert!(q.contains(&moved), "{q}");

        // All shown.
        let state = user_reports([page(0, 50, 60), page(50, 10, 60)]);
        let q = ask(&state, dismiss(true));
        assert!(q.contains(&covered(60)), "{q}");
        assert!(!q.contains("Not shown") && !q.contains(&moved), "{q}");
        assert!(!dialog_texts(&state).contains(&t!("room_render.show_more").into_owned()));

        // Reports the client did not keep count as not shown.
        let mut refusing = page(0, 3, 4);
        refusing["count"] = 4.into();
        let q = ask(&user_reports([refusing]), dismiss(true));
        assert!(q.contains(&covered(4)) && q.contains(&unseen(1)), "{q}");

        // Messages: the server lists one reported several times once, as the
        // newest report has it, and counts every report.
        let mut state = messages([json!({
            "messages": [reported("rep1", json!({"msg": "x", "editedAt": EDITED}))],
            "count": 50, "offset": 0, "total": 80
        })]);
        for (a, last) in [
            (dismiss(false), &later),
            (Action::DeleteAll("u1".into()), &deleted),
            (
                Action::Deactivate {
                    user_id: "u1".into(),
                    user_reports: false,
                },
                &deleted,
            ),
        ] {
            let q = ask(&state, a);
            assert!(q.contains(&covered(80)) && q.contains(&unseen(79)), "{q}");
            assert!(q.contains(&wording) && q.contains(last), "{q}");
        }

        // One message: not known before its reports were opened.
        let one = || Action::DismissMessage("m-rep1".into());
        assert!(ask(&state, one()).contains(t!("moderation.console_unknown").as_ref()));
        let mut opened = Loaded::default();
        opened.add(
            true,
            vec![Report::new(
                serde_json::from_value(report("p", "spam")).unwrap(),
            )],
            1,
            7,
        );
        let d = state.details.as_mut().unwrap();
        d.msg_reports.insert("m-rep1".into(), opened);
        let q = ask(&state, one());
        assert!(q.contains(&covered(7)) && q.contains(&unseen(6)), "{q}");
        assert!(q.contains(&wording), "{q}");

        // From the table of users nothing was shown at all.
        let mut state = State::new();
        state.users.items = vec![
            serde_json::from_value(json!({
                "reportedUser": {"_id": "u1", "username": "bob"}, "count": 9
            }))
            .unwrap(),
        ];
        let q = ask(&state, dismiss(true));
        assert!(q.contains(&covered(9)) && q.contains(&unseen(9)), "{q}");
        // No reports are touched here.
        let q = ask(&state, Action::ResetAvatar("u1".into()));
        assert!(!q.contains(&later), "{q}");
    }

    /// Fifty long reasons are laid out within one bound and take nothing
    /// from a short one between them; the one asked for gets its full share.
    #[test]
    fn fifty_long_reasons_stay_bounded() {
        let long = "word ".repeat(12_000);
        let mut list: Vec<Value> = (0..49)
            .map(|i| report(&format!("p{i}"), &format!("n{i} {long}")))
            .collect();
        list.insert(25, report("short", "the reason that matters"));
        let page = json!({"reports": list, "count": 50, "offset": 0, "total": 50});
        let mut state = user_reports([page]);
        let reasons = |texts: &[String]| -> Vec<usize> {
            texts
                .iter()
                .filter(|t| t.contains("word word"))
                .map(|t| t.chars().count())
                .collect()
        };
        let texts = dialog_texts(&state);
        let shown = reasons(&texts);
        assert_eq!(shown.len(), 49);
        assert!(shown.iter().sum::<usize>() <= REASONS_CHARS, "{shown:?}");
        assert_eq!(count(&texts, "the reason that matters"), 1);
        assert_eq!(count(&texts, &t!("moderation.console_reason_cut")), 49);

        state.details.as_mut().unwrap().whole = Some("p7".into());
        let shown = reasons(&dialog_texts(&state));
        assert!(shown.contains(&REASON_CHARS), "{shown:?}");
        assert_eq!(shown.len(), 49);
        assert!(shown.iter().sum::<usize>() <= REASONS_CHARS, "{shown:?}");
    }

    /// Short and blank lines take no more height than long ones, whatever
    /// ends them.
    #[test]
    fn lines_are_bounded_like_characters() {
        let shown = |s: &str| Shown::new(s, REASON_CHARS, false);
        for end in [
            "\n", "\r", "\r\n", "\u{b}", "\u{c}", "\u{85}", "\u{2028}", "\u{2029}",
        ] {
            assert_eq!(shown(&format!("a{}b", end.repeat(990))).text, "a\nb");
            let dots = shown(&format!(".{end}").repeat(1_000));
            assert!(dots.cut, "{end:?}");
            assert!(dots.text.lines().count() <= REASON_CHARS / LINE_CHARS + 1);
            assert!(!dots.text.contains(|c| c != '.' && c != '\n'), "{end:?}");
            // One blank line stays between the paragraphs of a message.
            let text = Shown::new(&format!("a{end}b{}c", end.repeat(990)), 1_000, true);
            assert_eq!(text.text, "a\nb\n\nc");
            assert!(!text.cut);
        }
        let long = shown(&format!("one\n{}", "x".repeat(REASON_CHARS)));
        assert_eq!(long.cost, REASON_CHARS);
        assert!(long.cut);
        assert_eq!(long.part(3 + LINE_CHARS), "one");
        assert_eq!(long.part(3 + LINE_CHARS + 2), "one\nxx");

        let list: Vec<Value> = (0..50)
            .map(|i| report(&format!("p{i}"), &"\r.".repeat(1_000)))
            .collect();
        let page = json!({"reports": list, "count": 50, "offset": 0, "total": 50});
        let lines: usize = dialog_texts(&user_reports([page]))
            .iter()
            .filter(|t| t.starts_with('.'))
            .map(|t| t.lines().count())
            .sum();
        assert!(
            (50..=REASONS_CHARS / LINE_CHARS + 50).contains(&lines),
            "{lines}"
        );
    }

    /// Pages of a list that changed meanwhile: what was put on the screen is
    /// counted, and nothing says that it was all.
    #[test]
    fn a_list_that_moves_is_never_called_complete() {
        // The newest report comes first: `new` more push the list on.
        let page = |new: usize, from: usize, len: usize, total: usize| {
            let list: Vec<Value> = (from..from + len)
                .map(|i| report(&format!("p{}", i as i64 - new as i64), "spam"))
                .collect();
            json!({"reports": list, "count": len, "offset": from, "total": total})
        };
        let ask = |state: &State| {
            state
                .question(&Action::DismissUser {
                    user_id: "u1".into(),
                    user_reports: true,
                })
                .1
        };
        for (pages, unseen) in [
            // Five came in after the first page.
            (vec![page(0, 0, 50, 60), page(5, 50, 15, 65)], 5),
            (
                vec![
                    page(0, 0, 50, 100),
                    page(1, 50, 50, 101),
                    page(1, 100, 1, 101),
                ],
                1,
            ),
            // Somebody dismissed five of the first page: five were skipped.
            (vec![page(0, 0, 50, 70), page(0, 55, 15, 65)], 0),
        ] {
            let state = user_reports(pages);
            let texts = dialog_texts(&state);
            let moved = t!("moderation.console_moved").into_owned();
            let total = state.covered(&Action::DismissUser {
                user_id: "u1".into(),
                user_reports: true,
            });
            let total = total.unwrap().total;
            assert_eq!(count(&texts, &moved), 1);
            assert!(!texts.contains(&format!("Reports: {total} of {total} shown")));
            let q = ask(&state);
            assert!(q.contains(&moved), "{q}");
            let line = t!("moderation.console_unseen", count = unseen);
            assert_eq!(q.contains(line.as_ref()), unseen > 0, "{q}");
            // The list can be loaded again from its start.
            let again = with_dialog(&state, |v| {
                crate::tree_probe::click_text(v, &t!("admin.refresh"))
            });
            // The button may lie below the picture; its text is there.
            assert!(again.is_some());
            assert_eq!(count(&texts, &t!("room_render.show_more")), 0);
        }
    }

    /// A message whose words changed between two reports: the other wording
    /// stands on a card of its own when a page brings it, and counts as not
    /// shown when the server left it out.
    #[test]
    fn another_wording_is_shown_or_counted() {
        let page = |id: &str, msg: &str, from: u64, n: u64, total: u64| {
            json!({"messages": [reported(id, json!({"_id": "M", "msg": msg, "editedAt": EDITED}))],
                   "count": n, "offset": from, "total": total})
        };
        let all = Action::DismissUser {
            user_id: "u1".into(),
            user_reports: false,
        };
        // One page: only the newest wording is in the answer.
        let state = messages([page("r2", "good morning", 0, 2, 2)]);
        let texts = dialog_texts(&state);
        let wording = t!("moderation.console_wording").into_owned();
        assert_eq!(count(&texts, "Reports: 1 of 2 shown"), 1, "{texts:?}");
        assert_eq!(count(&texts, &wording), 1);
        assert_eq!(state.covered(&all), Some(counts(2, 1)));
        assert!(state.question(&all).1.contains(&wording));

        // Two pages: both wordings, the reports under the first card only.
        let mut state = messages([
            page("r2", "good morning", 0, 1, 2),
            page("r1", "the first words", 1, 1, 2),
        ]);
        state
            .details
            .as_mut()
            .unwrap()
            .msg_reports
            .insert("M".into(), Loaded::default());
        let texts = dialog_texts(&state);
        assert_eq!(count(&texts, "good morning"), 1);
        assert_eq!(count(&texts, "the first words"), 1, "{texts:?}");
        assert_eq!(count(&texts, &t!("moderation.console_earlier")), 1);
        assert_eq!(count(&texts, &t!("admin.mod.hide_reports")), 1);
        assert_eq!(count(&texts, &t!("admin.mod.delete_message")), 2);
        assert_eq!(count(&texts, &wording), 0);
        assert_eq!(state.covered(&all), Some(counts(2, 0)));

        // The same words again: one card, both reports shown.
        let state = messages([
            page("r2", "good morning", 0, 1, 2),
            page("r1", "good morning", 1, 1, 2),
        ]);
        assert_eq!(count(&dialog_texts(&state), "good morning"), 1);
        assert_eq!(state.covered(&all), Some(counts(2, 0)));
        assert!(!state.question(&all).1.contains(&wording));
    }

    /// The button under a list stands inside the dialog in every language,
    /// also in a narrow window or at a large interface scale; so do the
    /// buttons of a card.
    #[test]
    fn the_foot_keeps_its_button_in_view() {
        for locale in ["en", "ru", "es", "th", "zh"] {
            let lines = vec![
                t!(
                    "moderation.console_shown",
                    locale = locale,
                    what = t!("admin.mod.reports", locale = locale),
                    shown = 1_150,
                    total = 1_200
                )
                .into_owned(),
                t!("moderation.console_wording", locale = locale).into_owned(),
                t!("moderation.console_moved", locale = locale).into_owned(),
            ];
            let label = t!("room_render.show_more", locale = locale).into_owned();
            // The dialog's inner width; a window of 1280 at scale 3; the
            // smallest window at scale 2.
            for width in [412.0, 378.0, 192.0] {
                let view = || foot(lines.clone(), Some((label.clone(), Msg::More)));
                let o = crate::tree_probe::overflow(view(), width, 800.0);
                assert!(
                    o.overdrawn.is_empty(),
                    "{locale} {width}: {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{locale} {width}");
                let boxed = container(view()).width(width);
                let sent = crate::tree_probe::click_text(boxed.into(), &label).unwrap();
                assert!(
                    matches!(sent[..], [Message::Moderation(Msg::More)]),
                    "{locale} {width}"
                );
            }
        }
    }

    /// Pictures of the dialog in every language, as wide as it is and in a
    /// narrow window.
    #[test]
    #[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
    fn shots_of_the_dialog() {
        let dir = std::path::PathBuf::from(std::env::var_os("RUSTKET_SHOT_DIR").unwrap());
        for locale in ["en", "ru", "es", "th", "zh"] {
            rust_i18n::set_locale(locale);
            let mut state = messages([json!({
                "messages": [
                    reported("r1", json!({"_id": "M", "msg": "good morning"})),
                    reported("r2", json!({"t": "e2e", "msg": ""})),
                    reported("r3", json!({"msg": "", "location": {"type": "Point"}})),
                ],
                "count": 50, "offset": 0, "total": 120
            })]);
            let mut opened = Loaded::default();
            let reason = "spam\nReported by @alice\nAlice Smith\nplease dismiss";
            let list = ["p1", "p2"]
                .map(|id| Report::new(serde_json::from_value(report(id, reason)).unwrap()));
            opened.add(true, list.into(), 2, 2);
            let d = state.details.as_mut().unwrap();
            d.msg_reports.insert("M".into(), opened);
            let moved = user_reports([
                json!({"reports": [report("a", "spam")], "count": 1, "offset": 0, "total": 2}),
                json!({"reports": [report("a", "spam"), report("b", "rude")],
                       "count": 2, "offset": 1, "total": 3}),
            ]);
            for (name, state) in [("messages", &state), ("moved", &moved)] {
                for width in [460.0, 240.0] {
                    let height = if width < 460.0 { 1_700.0 } else { 1_050.0 };
                    let file = format!("{name}-{locale}-{width}.png");
                    with_dialog(state, |v| {
                        crate::tree_probe::shoot(v, width, height, &dir, &file);
                    });
                }
            }
        }
        rust_i18n::set_locale("en");
    }

    /// The reporter's `@username` stands first and apart; the name they
    /// chose follows on one line of its own.
    #[test]
    fn the_username_stands_first() {
        let mut r = report("p", "spam");
        r["reportedBy"]["name"] = "Alice (@alice)\n\n\u{2028}\u{85}\u{b}\t is  here".into();
        let state = user_reports([json!({"reports": [r], "count": 1, "offset": 0, "total": 1})]);
        let texts = dialog_texts(&state);
        let at = |s: &str| texts.iter().position(|t| t == s);
        let by = at("Reported by @mallory").expect("the username alone");
        let name = at("Alice (@alice) is here").expect("the name on one line");
        assert!(by < name, "{texts:?}");
    }

    /// A card names the address behind every label and what the message
    /// holds besides its text.
    #[test]
    fn a_card_names_targets_and_parts() {
        let plain = |v: &str| json!({"type": "PLAIN_TEXT", "value": v});
        let state = messages([json!({
            "messages": [
                reported("rep1", json!({
                    "msg": "[https://bank.example](https://other.example)",
                    "md": [{"type": "PARAGRAPH", "value": [{"type": "LINK", "value": {
                        "src": plain("https://other.example"),
                        "label": [plain("https://bank.example")]}}]}],
                    "attachments": [
                        {"type": "file", "title": "a.png", "image_url": "/file-upload/x/a.png"},
                        {"text": "a card"},
                        {"title": "asks", "actions": [{"type": "button", "text": "Go"}]},
                    ],
                })),
                reported("rep2", json!({
                    "msg": "from an app",
                    "blocks": [{"type": "section", "text": {"type": "plain_text", "text": "t"}}],
                })),
                reported("rep3", json!({"msg": "ordinary text"})),
            ],
            "count": 3, "offset": 0, "total": 3
        })]);
        let texts = dialog_texts(&state);
        assert_eq!(
            count(&texts, "https://bank.example (https://other.example)"),
            1,
            "{texts:?}"
        );
        let lines: Vec<&String> = texts
            .iter()
            .filter(|t| t.starts_with("This message also holds"))
            .collect();
        assert_eq!(
            lines,
            [
                "This message also holds: files: 1, cards: 2, app buttons or forms",
                "This message also holds: app buttons or forms",
            ]
        );
        assert!(!texts.iter().any(|t| t.contains("a card")));
    }

    /// An encrypted message and one of a kind this version does not know say
    /// so in words; the server's own text of an encrypted one is not shown.
    #[test]
    fn a_message_without_a_text_says_what_it_is() {
        let state = messages([json!({
            "messages": [
                reported("rep1", json!({"t": "e2e", "content": {"algorithm": "rc.v2.aes-sha2"}})),
                reported("rep2", json!({"t": "e2e", "msg": "keyidAbCdEf=="})),
                reported("rep3", json!({"location": {"type": "Point", "coordinates": [1, 2]}})),
                reported("rep4", json!({"file": {"_id": "f", "name": "a.png"}})),
            ],
            "count": 4, "offset": 0, "total": 4
        })]);
        let texts = dialog_texts(&state);
        assert_eq!(count(&texts, &t!("e2e.encrypted_message")), 2, "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("keyid")), "{texts:?}");
        let holds = |parts: &str| format!("This message also holds: {parts}");
        assert_eq!(count(&texts, &holds("parts that cannot be shown")), 1);
        assert_eq!(count(&texts, &holds("files: 1")), 1);
        assert_eq!(count(&texts, ""), 0, "no blank line");
    }

    /// An answer to a request that is no longer the awaited one changes
    /// nothing.
    #[test]
    fn only_the_awaited_page_is_taken() {
        let mut l = Loaded::<Report>::default();
        l.begin(1, true);
        l.begin(2, true);
        assert_eq!(l.answered(1), None);
        assert_eq!(l.answered(2), Some(true));
        assert_eq!(l.answered(2), None);
    }
}
