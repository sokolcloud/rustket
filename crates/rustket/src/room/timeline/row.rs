//! One timeline row: author, body, reactions, thread/discussion summaries,
//! hover toolbar and context menu. Everything is owned (`'static`) so rows
//! can live inside `lazy`.

use crate::i18n::t;
use chrono::{DateTime, Local, TimeZone, Utc};
use iced::widget::{button, checkbox, column, container, mouse_area, row, space};
use iced::{Alignment, Element};
use rocketchat::models::Message as RcMessage;
use rocketchat::{RcDate, ServerUrl};
use rustket_core::config::IndicatorScheme;
use rustket_core::config::UiPrefs;
use rustket_core::e2e::outgoing::Blocked;
use rustket_core::own_state::{self, OwnState};
use rustket_core::room_list::Avatar;
use rustket_core::timeline::{DeliveryState, TimelineItem, WaitFor};
use rustket_core::{ServerId, Workspace};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, TEXT_CAPTION, TEXT_SMALL, font_semibold};
use rustket_ui::widget::{
    AvatarShape, AvatarSource, BadgeKind, ChipKind, MESSAGE_AVATAR, MenuEntry, MessageRowProps,
    Placement, ReadMark, TooltipPosition, avatar, chip, context_menu, discussion_summary, ellipsis,
    icon_button_with, message_row, message_toolbar, popover_menu, reaction_pill, shown_name,
    shown_text, system_message_row, text, text::is_blank, thread_summary_kind, tooltip,
};

use super::actions::{self, Act};
use super::interact::{self, Msg as Message, Source};
use super::list::Collapse;
use crate::images::Images;
use crate::room::render::{self, RenderCtx, RenderState, emoji_element, emoji_piece, system};

type El = Element<'static, Message>;

/// Borrowed view data a row needs.
#[derive(Clone, Copy)]
pub(crate) struct Env<'a> {
    pub server_id: &'a ServerId,
    pub server: &'a ServerUrl,
    pub ws: &'a Workspace,
    pub images: &'a Images,
    pub render: &'a RenderState,
    pub prefs: &'a UiPrefs,
    pub rid: &'a str,
    pub source: &'a Source,
    /// Hidden-word matches of the list's rows.
    pub collapse: &'a super::list::CollapseCache,
}

impl<'a> Env<'a> {
    pub fn rc(&self) -> RenderCtx<'a> {
        RenderCtx {
            server_id: self.server_id,
            server: self.server,
            workspace: self.ws,
            images: self.images,
            state: self.render,
            clock_24h: self.prefs.clock_24h,
            use_real_names: self.ws.use_real_names(self.prefs.use_real_names),
            interactive: true,
        }
    }
}

/// Per-row view state.
#[derive(Debug, Clone, Copy, Hash, Default)]
pub(crate) struct RowFlags {
    pub sequential: bool,
    pub menu_open: bool,
    pub thread_unread: bool,
    /// The colour of the thread summary's unread dot (`Some` iff
    /// `thread_unread`; [`crate::room::timeline::parent_thread_kind`]).
    pub thread_kind: Option<BadgeKind>,
    /// A reply of the message's thread was not sent.
    pub thread_unsent: bool,
    /// Jumped-to message (permalink, search result).
    pub selected: bool,
    /// The list is selecting messages: checkboxes instead of the toolbar
    /// and context menu.
    pub picking: bool,
    /// This message is selected.
    pub picked: bool,
    /// Read mark (`rustket_core::receipts::mark`; `None` where the list
    /// shows none).
    pub receipt: Option<ReadMark>,
}

pub(crate) fn time_label(ts: Option<RcDate>, clock_24h: bool) -> String {
    let Some(local) = ts.and_then(|d| Local.timestamp_millis_opt(d.timestamp_millis()).single())
    else {
        return String::new();
    };
    local
        .format(if clock_24h { "%H:%M" } else { "%-I:%M %p" })
        .to_string()
}

/// "Today", "Yesterday" or the long date of `ts`.
pub(crate) fn day_label(ts: RcDate, now: DateTime<Local>) -> String {
    let Some(local) = Local.timestamp_millis_opt(ts.timestamp_millis()).single() else {
        return String::new();
    };
    // `date_naive()` panics when the local time leaves chrono's range.
    let Some(day) = rocketchat::date::local_date(&local) else {
        return String::new();
    };
    let days = now.date_naive().signed_duration_since(day).num_days();
    match days {
        0 => t!("room_timeline.today").into_owned(),
        1 => t!("room_timeline.yesterday").into_owned(),
        _ => {
            let v = rocketchat::models::md::TimestampValue {
                timestamp: (ts.timestamp_millis() / 1000).to_string(),
                format: Some("D".into()),
            };
            render::format_timestamp(&v, true)
        }
    }
}

pub(crate) use render::plural;

/// Display name of a message author (alias, real name or username).
pub(crate) fn author_name(m: &RcMessage, real_names: bool) -> String {
    let name = m
        .alias
        .as_deref()
        .filter(|a| !is_blank(a))
        .or_else(|| {
            real_names
                .then_some(m.u.name.as_deref())
                .flatten()
                .filter(|n| !is_blank(n))
        })
        .or(m.u.username.as_deref())
        .unwrap_or_default();
    shown_name(name).into_owned()
}

/// Which of the images row `m` shows are loaded (or answered with
/// initials): rows rebuild when one of their own images arrives, not on
/// every image load.
pub(crate) fn images_key(env: &Env<'_>, m: &RcMessage) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    let mut probe = |url: &str| {
        (env.images.contains(url) || env.images.shows_initials(url)).hash(&mut h);
    };
    if let Some(e) = m.emoji.as_deref().filter(|e| !e.is_empty()) {
        probe_custom_emoji(
            env.ws,
            env.server,
            &format!(":{}:", e.trim_matches(':')),
            &mut probe,
        );
    } else if let Some(url) = m.avatar.as_deref().filter(|u| !u.is_empty()) {
        probe(&env.server.absolute(url));
    } else if let Some(u) = m.u.username.as_deref() {
        probe(&Images::avatar_url(
            env.server,
            &Avatar::User {
                username: u.to_owned(),
            },
        ));
    }
    for key in m.reactions.iter().flat_map(|r| r.keys()) {
        probe_custom_emoji(env.ws, env.server, key, &mut probe);
    }
    if m.tcount.unwrap_or(0) > 0 {
        for u in m
            .replies
            .iter()
            .flatten()
            .take(3)
            .filter_map(|uid| username_of(env, uid))
        {
            probe(&Images::avatar_url(
                env.server,
                &Avatar::User { username: u },
            ));
        }
    }
    body_images_key(env.images, env.ws, env.server, m).hash(&mut h);
    h.finish()
}

/// Which of the images the body of `m` shows (custom emoji of the text,
/// attachment images, link preview images) are loaded or answered with
/// initials: part of every key of a rendered body.
pub(crate) fn body_images_key(
    images: &Images,
    ws: &Workspace,
    server: &ServerUrl,
    m: &RcMessage,
) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    let mut probe = |url: &str| {
        (images.contains(url) || images.shows_initials(url)).hash(&mut h);
    };
    probe_custom_emoji(ws, server, &m.msg, &mut probe);
    fn walk(
        list: &[rocketchat::models::MessageAttachment],
        server: &ServerUrl,
        probe: &mut dyn FnMut(&str),
        depth: usize,
    ) {
        if depth > 3 {
            return;
        }
        for a in list {
            for url in [&a.image_url, &a.author_icon, &a.thumb_url]
                .into_iter()
                .flatten()
                .filter(|u| !u.is_empty())
            {
                probe(&server.absolute(url));
            }
            if let Some(n) = &a.attachments {
                walk(n, server, probe, depth + 1);
            }
        }
    }
    if let Some(list) = &m.attachments {
        walk(list, server, &mut probe, 0);
    }
    for img in render::preview_images(m.urls.as_deref().unwrap_or_default()) {
        probe(&img);
    }
    h.finish()
}

/// Probes the custom emoji `:code:` of `text` (texts over 8 KiB are skipped).
fn probe_custom_emoji(ws: &Workspace, server: &ServerUrl, text: &str, probe: &mut dyn FnMut(&str)) {
    if text.len() > 8192 || !text.contains(':') {
        return;
    }
    for code in text.split(':').filter(|c| {
        !c.is_empty()
            && c.len() <= 64
            && c.chars()
                .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '+'))
    }) {
        if let Some(url) = ws.emoji().resolve(code).and_then(|e| e.custom_url(server)) {
            probe(&url);
        }
    }
}

fn author_avatar(env: &Env<'_>, m: &RcMessage, name: &str) -> El {
    let rc = env.rc();
    let username = m.u.username.clone().unwrap_or_default();
    let face: El = if let Some(e) = m.emoji.as_deref().filter(|e| !e.is_empty()) {
        container(emoji_element(emoji_piece(e, &rc), 28.0))
            .center(MESSAGE_AVATAR)
            .into()
    } else if let Some(url) = m.avatar.as_deref().filter(|u| !u.is_empty()) {
        let abs = env.server.absolute(url);
        let src = AvatarSource::initials(name, username.clone()).with_image(
            env.images
                .get(env.server_id, &abs)
                .map(|l| l.handle.clone()),
        );
        avatar(src, MESSAGE_AVATAR, AvatarShape::Rounded).into()
    } else {
        let src = env.images.avatar(
            env.server_id,
            env.server,
            &Avatar::User {
                username: username.clone(),
            },
            name,
        );
        avatar(src, MESSAGE_AVATAR, AvatarShape::Rounded).into()
    };
    if username.is_empty() {
        return face;
    }
    button(face)
        .padding(0)
        .style(style::button_bare)
        .on_press(Message::OpenUser(username))
        .into()
}

fn mentions_me(env: &Env<'_>, m: &RcMessage) -> bool {
    highlights_for(env.ws, m, env.prefs.indicator_scheme)
}

/// [`highlights_in`] under `scheme`: Rocket.Chat gives no row its own
/// background for a mention, `@all` or a highlight word.
pub(crate) fn highlights_for(
    ws: &rustket_core::workspace::Workspace,
    m: &RcMessage,
    scheme: IndicatorScheme,
) -> bool {
    scheme == IndicatorScheme::Rustket && highlights_in(ws, m)
}

/// [`highlights_row`] for the signed-in user of `ws`, with the room's R4
/// and the account's highlight words: every view that shows messages
/// (timeline, thread panel, All unreads) uses it.
pub(crate) fn highlights_in(ws: &rustket_core::workspace::Workspace, m: &RcMessage) -> bool {
    let mute_group = ws
        .subscription(&m.rid)
        .is_some_and(|s| s.mute_group_mentions == Some(true));
    let words = render::highlight_words(ws);
    let me_name = ws.username().filter(|n| !n.is_empty());
    highlights_row(ws.user_id(), me_name, mute_group, &words, m)
}

/// The row of `m` gets the mention highlight for user `me_id` (`me_name`):
/// someone else's message mentioning the user, containing one of the
/// user's highlight `words` (matched like the server does), or `@all` /
/// `@here` unless the room mutes group mentions (`mute_group`). When the
/// gate cut the mention list (`mentions_cut`), what the core accepts for a
/// cut list counts too (`@name`, `@all`, `@here` in the text); an uncut
/// list is read alone.
pub(crate) fn highlights_row(
    me_id: Option<&str>,
    me_name: Option<&str>,
    mute_group: bool,
    words: &[String],
    m: &RcMessage,
) -> bool {
    if me_id.is_some_and(|id| id == m.u.id) || m.is_system() {
        return false;
    }
    let listed = m.mentions.as_ref().is_some_and(|list| {
        list.iter().any(|x| {
            (!mute_group && (x.id == "all" || x.id == "here")) || me_id.is_some_and(|id| id == x.id)
        })
    });
    let cut = m.bounded.mentions_cut
        && (me_name.is_some_and(|name| {
            rustket_core::inbox::mentions_me(m, name, me_id.unwrap_or_default())
        }) || (!mute_group && rustket_core::inbox::is_group_mention(m)));
    listed || cut || rustket_core::highlight::contains(&m.msg, words)
}

fn reactions(env: &Env<'_>, m: &RcMessage, can_react: bool) -> Option<El> {
    let list = m.reactions.as_ref()?;
    let rc = env.rc();
    let me = env.ws.username();
    let mut pills: Vec<El> = Vec::new();
    for (key, r) in list {
        if r.usernames.is_empty() {
            continue;
        }
        let piece = emoji_piece(key, &rc);
        // An unknown own state (a cut list without the user) is drawn as not
        // reacted; a click still sends an explicit add or remove.
        let mine = own_state::reaction(m, key, me) == OwnState::Yes;
        let count = own_state::reaction_count(m, key);
        let who = reactors_tip(r, count, rc.use_real_names);
        let pill = reaction_pill(
            emoji_element::<Message>(piece, 16.0),
            render_count(count),
            mine,
            can_react.then(|| Message::React(m.id.clone(), key.clone())),
        );
        pills.push(tooltip(
            pill,
            t!(
                "room_timeline.reacted_with",
                users = who,
                emoji = key.as_str()
            )
            .into_owned(),
            TooltipPosition::Top,
        ));
    }
    if pills.is_empty() {
        return None;
    }
    // Reaction keys the gate dropped past its cap.
    if m.bounded.more_reactions > 0 {
        pills.push(chip(
            t!(
                "room_render.reactions_more",
                count = m.bounded.more_reactions
            )
            .into_owned(),
            ChipKind::Neutral,
        ));
    }
    pills.push(icon_button_with(
        Icon::Users,
        Some(Message::Act(m.id.clone(), Act::Reactions)),
        t!("room_timeline.all_reactions").into_owned(),
        false,
        26.0,
    ));
    if can_react {
        pills.push(icon_button_with(
            Icon::SmilePlus,
            Some(Message::Act(m.id.clone(), Act::React)),
            t!("room_timeline.act_react").into_owned(),
            false,
            26.0,
        ));
    }
    Some(
        row(pills)
            .spacing(SPACE_1)
            .wrap()
            .vertical_spacing(SPACE_1)
            .into(),
    )
}

/// Most users a reaction's tooltip names.
const TIP_USERS: usize = 20;

/// The users a reaction's tooltip names: the first [`TIP_USERS`] (real
/// names when they are known for all), then "+K" for the rest.
/// `total`: how many users gave the reaction (`own_state::reaction_count`),
/// so "+K" also counts those a cut list no longer holds.
pub(crate) fn reactors_tip(r: &rocketchat::models::Reaction, total: usize, real: bool) -> String {
    let names = match (&r.names, real) {
        (Some(names), true) if names.len() == r.usernames.len() => names,
        _ => &r.usernames,
    };
    let named = names.len().min(TIP_USERS);
    let mut who = names
        .iter()
        .take(named)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let rest = total.max(names.len()) - named;
    if rest > 0 {
        who.push(' ');
        who.push_str(&t!("room_render.reactions_more", count = rest));
    }
    who
}

fn render_count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

fn username_of(env: &Env<'_>, uid: &str) -> Option<String> {
    if env.ws.user_id() == Some(uid) {
        return env.ws.username().map(str::to_owned);
    }
    let thread = match env.source {
        Source::Thread(tmid) => env.ws.thread(tmid),
        Source::Room => None,
    };
    thread
        .into_iter()
        .chain(env.ws.timeline(env.rid))
        .flat_map(|t| t.messages().rev())
        .find(|m| m.u.id == uid)
        .and_then(|m| m.u.username.clone())
}

fn thread_part(env: &Env<'_>, m: &RcMessage, unread: Option<BadgeKind>) -> Option<El> {
    let count = m.tcount.filter(|c| *c > 0)?;
    let label = t!(
        format!("room_timeline.replies_{}", plural(count)),
        count = count
    )
    .into_owned();
    let last = m
        .tlm
        .map(|d| {
            t!(
                "room_timeline.last_reply",
                time = crate::format::short_time(d, Local::now(), env.prefs.clock_24h)
            )
            .into_owned()
        })
        .unwrap_or_default();
    let participants: Vec<El> = m
        .replies
        .iter()
        .flatten()
        .take(3)
        .filter_map(|uid| username_of(env, uid))
        .map(|u| {
            let src = env.images.avatar(
                env.server_id,
                env.server,
                &Avatar::User {
                    username: u.clone(),
                },
                &u,
            );
            avatar(src, 18.0, AvatarShape::Rounded).into()
        })
        .collect();
    let filled = unread.is_some() && env.prefs.indicator_scheme == IndicatorScheme::RocketChat;
    Some(thread_summary_kind(
        label,
        last,
        participants,
        unread,
        filled,
        unread
            .and_then(|k| crate::room::timeline::rc_thread_dot_tip(k, env.prefs.indicator_scheme)),
        Message::OpenThread(m.id.clone()),
    ))
}

/// Longest thread-parent excerpt shown above a reply that was also sent to the room.
const THREAD_EXCERPT_CHARS: usize = 120;
/// Characters of the parent's text an excerpt is made of: a parent's text is
/// read only this far, which every ordinary parent fits in whole.
const THREAD_EXCERPT_SOURCE_CHARS: usize = 8192;

/// One-line excerpt of the thread parent of `m` when `m` is a thread reply shown
/// in the room (`tshow`). `Some("")`: the parent is not loaded, has no text or
/// is collapsed itself (its author ignored or blocked, a hidden word).
pub(crate) fn thread_parent_excerpt(env: &Env<'_>, m: &RcMessage) -> Option<String> {
    if *env.source != Source::Room {
        return None;
    }
    let tmid = m.tmid.as_deref()?;
    let parent = env
        .ws
        .timeline(env.rid)
        .and_then(|t| t.get(tmid))
        .map(|i| &i.message)
        .or_else(|| env.ws.thread(tmid).and_then(|t| t.parent()));
    let Some(p) = parent else {
        return Some(String::new());
    };
    if p.is_encrypted()
        || super::list::collapse_reason(env.ws, env.rid, p, &env.prefs.hidden_words, env.collapse)
            .is_some()
    {
        return Some(String::new());
    }
    let mut s = crate::format::md_one_line(
        &render::excerpt(p, THREAD_EXCERPT_SOURCE_CHARS),
        env.prefs.clock_24h,
    );
    if let Some((cut, _)) = s.char_indices().nth(THREAD_EXCERPT_CHARS) {
        s.truncate(cut);
        s.push('…');
    }
    Some(shown_text(&s).into_owned())
}

/// "Replied in thread: <parent>" above a thread reply shown in the room; opens
/// the thread.
fn thread_context(tmid: &str, excerpt: String) -> El {
    let label = if excerpt.is_empty() {
        t!("room_timeline.in_thread").into_owned()
    } else {
        t!("room_timeline.in_thread_of", text = excerpt).into_owned()
    };
    button(
        row![
            icon::sized(Icon::MessageCircle, 14.0).style(style::text_hint),
            rustket_ui::widget::prose_line(label)
                .width(iced::Length::Shrink)
                .size(TEXT_CAPTION)
                .style(|theme: &iced::Theme| style::text_hint(theme).color),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center),
    )
    .padding(0)
    .style(style::button_bare)
    .on_press(Message::OpenThread(tmid.to_owned()))
    .into()
}

fn discussion_part(env: &Env<'_>, m: &RcMessage) -> Option<El> {
    let drid = m.drid.clone()?;
    let count = m.dcount.unwrap_or(0);
    let label = if count == 0 {
        t!("room_timeline.discussion_empty").into_owned()
    } else {
        t!(
            format!("room_timeline.messages_{}", plural(count)),
            count = count
        )
        .into_owned()
    };
    let last = m
        .dlm
        .map(|d| crate::format::short_time(d, Local::now(), env.prefs.clock_24h))
        .unwrap_or_default();
    Some(discussion_summary(label, last, Message::OpenRoom(drid)))
}

fn toolbar(acts: &[Act], mid: &str, menu_open: bool, apps: &[MenuEntry<Message>]) -> El {
    let mut buttons: Vec<El> = acts
        .iter()
        .filter(|a| a.in_toolbar())
        .map(|a| {
            icon_button_with(
                a.icon(),
                Some(Message::Act(mid.to_owned(), *a)),
                a.label(),
                false,
                28.0,
            )
        })
        .collect();
    let rest: Vec<Act> = acts.iter().copied().filter(|a| !a.in_toolbar()).collect();
    if !rest.is_empty() || !apps.is_empty() {
        let mut entries = actions::menu_entries(&rest, |a| Message::Act(mid.to_owned(), a));
        crate::uikit::buttons::append(&mut entries, apps);
        buttons.push(popover_menu(
            icon_button_with(
                Icon::Ellipsis,
                Some(Message::Menu(if menu_open {
                    None
                } else {
                    Some(mid.to_owned())
                })),
                t!("room_timeline.more").into_owned(),
                menu_open,
                28.0,
            ),
            &entries,
            menu_open,
            Message::Menu(None),
            Placement::BelowEnd,
        ));
    }
    message_toolbar(buttons)
}

/// A system message row (`t` set).
fn system_row(env: &Env<'_>, m: &RcMessage) -> El {
    let rc = env.rc();
    let kind = m.t.as_deref().unwrap_or_default();
    let mut col =
        column![text(system::system_text(m, rc.use_real_names)).size(TEXT_SMALL)].spacing(SPACE_1);
    if kind == "message_pinned" || kind == "message_pinned_e2e" {
        col = col.push(render::message_body_with(m, &rc).map(Message::render));
    }
    if let Some(d) = discussion_part(env, m) {
        col = col.push(d);
    }
    if let Some(d) = crate::teams::discussions::deleted_label(m) {
        col = col.push(text(d).size(TEXT_CAPTION).style(style::text_hint));
    }
    if let Some(b) = render::video_conf(m, &rc) {
        col = col.push(b.map(Message::render));
    }
    system_message_row(
        system::system_icon(kind),
        col,
        time_label(m.ts, env.prefs.clock_24h),
    )
}

/// The body of a collapsed message: "This message was ignored" (web
/// `IgnoredContent`), "from a blocked user" or "hidden word"; a click shows
/// it.
fn collapsed_body(mid: &str, why: Collapse) -> El {
    let reveal = Message::render(render::RenderMsg::ToggleCollapsed(
        mid.to_owned(),
        super::list::IGNORED_REVEAL,
    ));
    let label = match why {
        Collapse::Ignored => t!("room_timeline.message_ignored"),
        Collapse::Blocked => t!("moderation.message_blocked"),
        Collapse::Filtered => t!("moderation.message_filtered"),
    };
    button(
        row![
            icon::sized(Icon::ChevronLeft, 14.0).style(style::text_hint),
            text(label.into_owned())
                .size(TEXT_CAPTION)
                .style(style::text_hint),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center),
    )
    .padding(0)
    .style(style::button_bare)
    .on_press(reveal)
    .into()
}

/// Width of the checkbox column in selection mode.
const PICK_WIDTH: f32 = 28.0;

/// `el` in selection mode: a checkbox at its left (a click anywhere on the
/// row toggles it too), or a spacer for rows that cannot be selected.
fn pick_row(el: El, mid: &str, pickable: bool, picked: bool) -> El {
    if !pickable {
        return row![space().width(PICK_WIDTH), el].into();
    }
    let id = mid.to_owned();
    let check = container(
        checkbox(picked)
            .on_toggle(move |_| Message::Pick(id.clone()))
            .size(16)
            .style(style::checkbox),
    )
    .width(PICK_WIDTH)
    .padding(iced::Padding::ZERO.top(12).left(SPACE_1));
    mouse_area(row![check, el].align_y(Alignment::Start))
        .on_press(Message::Pick(mid.to_owned()))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

/// Builds the row of `item`. `collapse`: the row is collapsed and not
/// revealed; the header and toolbar stay, the content is hidden.
pub(crate) fn build(
    env: &Env<'_>,
    item: &TimelineItem,
    flags: RowFlags,
    collapse: Option<Collapse>,
    now: DateTime<Utc>,
) -> El {
    let ignored = collapse.is_some();
    let m = &item.message;
    if m.is_system() {
        let el = system_row(env, m);
        return if flags.picking {
            pick_row(el, &m.id, false, false)
        } else {
            el
        };
    }
    let rc = env.rc();
    let name = author_name(m, rc.use_real_names);
    // Encrypted messages: the renderer shows their placeholder until decrypted.
    let can_vote = matches!(item.state, DeliveryState::Sent)
        && rustket_core::permissions::can_react(env.ws, env.rid);
    let body: El = if let Some(why) = collapse {
        collapsed_body(&m.id, why)
    } else if let Some(card) = super::poll_card::card(env, m, can_vote) {
        // The card replaces the text only: previews and the E2E plaintext
        // note stay under it.
        let mut col = column![card].spacing(SPACE_1);
        for e in render::body_trailer(m, &rc) {
            col = col.push(e.map(Message::render));
        }
        col.into()
    } else {
        render::message_body_with(m, &rc).map(Message::render)
    };
    let body: El = match (m.tmid.as_deref(), thread_parent_excerpt(env, m)) {
        (Some(tmid), Some(excerpt)) => column![thread_context(tmid, excerpt), body]
            .spacing(2)
            .into(),
        _ => body,
    };
    let mut p = MessageRowProps::new(
        author_avatar(env, m, &name),
        name,
        time_label(m.ts, env.prefs.clock_24h),
        body,
    );
    if m.bot.is_some() {
        p.author_badges.push(chip(
            t!("room_timeline.bot").into_owned(),
            ChipKind::Primary,
        ));
    }
    if let Some(u) =
        m.u.username.as_deref().filter(|u| {
            m.alias.as_deref().is_some_and(|a| !is_blank(a) && a != *u) && !u.is_empty()
        })
    {
        p.author_badges.push(
            ellipsis(format!("@{u}"))
                .size(TEXT_CAPTION)
                .width(iced::Length::Shrink)
                .style(|t: &iced::Theme| Some(rustket_ui::tokens(t).text_hint))
                .into(),
        );
    }
    p.is_sequential = flags.sequential;
    p.open_lock = item.state == DeliveryState::Sent
        && !env.ws.is_ephemeral(env.rid, &m.id)
        && crate::e2e::view::open_lock(env.ws, env.rid, m);
    p.open_lock_label = t!("e2e.msg_not_encrypted").into_owned();
    p.edited = m.is_edited() && env.ws.settings().show_edited_status();
    p.pinned = m.pinned == Some(true);
    p.starred = env.ws.user_id().is_some_and(|id| m.is_starred_by(id));
    p.read_mark = flags
        .receipt
        .filter(|_| !ignored && item.state == DeliveryState::Sent);
    p.is_mention_highlight = mentions_me(env, m);
    p.is_selected = flags.selected;
    p.is_jump_target = flags.selected;
    p.edited_label = match (&m.edited_by, m.edited_at) {
        (Some(by), Some(at)) => t!(
            "room_timeline.edited_by",
            user = by.username.as_deref().unwrap_or_default(),
            time = crate::format::short_time(at, Local::now(), env.prefs.clock_24h)
        )
        .into_owned(),
        _ => t!("room_timeline.edited").into_owned(),
    };
    p.pinned_label = t!("room_timeline.pinned").into_owned();
    p.starred_label = t!("room_timeline.starred").into_owned();
    p.read_mark_label = match p.read_mark {
        Some(ReadMark::NotEveryone) => t!("room_timeline.receipt_not_everyone"),
        _ => t!("room_timeline.receipt_everyone"),
    }
    .into_owned();
    match &item.state {
        DeliveryState::Sent => {
            let acts = interact::available(env.ws, env.source, m, now);
            let apps = crate::uikit::buttons::message_entries(
                env.ws,
                m,
                match env.source {
                    Source::Room => "message",
                    Source::Thread(_) => "threads",
                },
                |x| Message::UiKit(Box::new(x)),
                Message::Menu(None),
            );
            if !ignored {
                let can_react = acts.contains(&Act::React);
                p.reactions = reactions(env, m, can_react);
                // The thread view shows the replies below the parent instead.
                if *env.source == Source::Room {
                    p.thread_summary = thread_part(env, m, flags.thread_kind);
                    if flags.thread_unsent {
                        p.attachments.push(thread_unsent(&m.id));
                    }
                }
                if let Some(d) = discussion_part(env, m) {
                    p.attachments.push(d);
                }
            }
            if flags.picking {
                let pickable = acts.contains(&Act::Forward);
                return pick_row(message_row(p), &m.id, pickable, flags.picked);
            }
            if !acts.is_empty() || !apps.is_empty() {
                p.actions_toolbar = Some(toolbar(&acts, &m.id, flags.menu_open, &apps));
                p.actions_menu_open = flags.menu_open;
            }
            let row = message_row(p);
            if acts.is_empty() && apps.is_empty() {
                return row;
            }
            let mut entries = actions::menu_entries(&acts, |a| Message::Act(m.id.clone(), a));
            crate::uikit::buttons::append(&mut entries, &apps);
            context_menu(row, entries)
        }
        // One that waits for another being sent is as good as being sent.
        DeliveryState::Sending
        | DeliveryState::Failed {
            waiting: Some(WaitFor::InFlight),
            ..
        } => {
            p.is_pending = true;
            let el = message_row(p);
            if flags.picking {
                pick_row(el, &m.id, false, false)
            } else {
                el
            }
        }
        DeliveryState::Failed { error, waiting } => {
            let texts = DeliveryTexts::of(error, *waiting, &rust_i18n::locale());
            p.attachments.push(delivery_lines(texts, &m.id));
            let el = message_row(p);
            if flags.picking {
                pick_row(el, &m.id, false, false)
            } else {
                el
            }
        }
    }
}

/// What the row of a message that was not sent says.
struct DeliveryTexts {
    waits: bool,
    label: String,
    /// Below the line.
    reason: String,
    /// "Retry" or "Send now"; none while its room cannot be sent to.
    again: Option<String>,
    discard: String,
}

impl DeliveryTexts {
    fn of(error: &str, waiting: Option<WaitFor>, locale: &str) -> Self {
        let blocked = matches!(waiting, Some(WaitFor::Room(_) | WaitFor::Encryption));
        let label = match waiting {
            None => t!("room_timeline.not_sent", locale = locale),
            Some(WaitFor::Connection | WaitFor::InFlight) => t!("cache.waiting", locale = locale),
            Some(WaitFor::Earlier) => t!("cache.waiting_earlier", locale = locale),
            Some(WaitFor::NextTry) => t!("cache.waiting_retry", locale = locale),
            Some(WaitFor::RoomKey) => t!("cache.waiting_key_plain", locale = locale),
            Some(WaitFor::Encryption) => t!("cache.waiting_encryption", locale = locale),
            Some(WaitFor::Consent) => t!("cache.waiting_consent", locale = locale),
            Some(WaitFor::Room(Blocked::NoKey)) => t!("cache.waiting_key", locale = locale),
            Some(WaitFor::Room(Blocked::SettingsUnknown)) => {
                t!("e2e.composer_settings_unknown", locale = locale)
            }
            Some(WaitFor::Room(Blocked::RoomUnknown)) => {
                t!("e2e.composer_room_unknown", locale = locale)
            }
            Some(WaitFor::Room(Blocked::Ask(_))) => t!("cache.waiting_ask", locale = locale),
        };
        let again = if waiting.is_some() {
            t!("scheduled.send_now", locale = locale)
        } else {
            t!("room_timeline.retry", locale = locale)
        };
        Self {
            waits: waiting.is_some(),
            label: label.into_owned(),
            reason: if waiting.is_some() {
                String::new()
            } else {
                error.to_owned()
            },
            again: (!blocked).then(|| again.into_owned()),
            discard: t!("room_timeline.discard", locale = locale).into_owned(),
        }
    }
}

/// A waiting message quietly says what it waits for; one left for the user
/// says so in red, its reason below.
fn delivery_lines(t: DeliveryTexts, id: &str) -> El {
    let link = |label: String, msg: Message| {
        button(text(label).size(TEXT_CAPTION).font(font_semibold()))
            .padding([0, 4])
            .style(style::button_link)
            .on_press(msg)
    };
    let label = text(t.label)
        .size(TEXT_CAPTION)
        .wrapping(text::Wrapping::WordOrGlyph);
    let (mark, label) = if t.waits {
        (
            icon::sized(Icon::Clock, 14.0).style(style::text_hint),
            label.style(style::text_secondary),
        )
    } else {
        (
            icon::sized(Icon::CircleAlert, 14.0).style(style::text_danger),
            label.style(style::text_danger),
        )
    };
    let mut line = row![
        row![mark, label]
            .spacing(SPACE_1)
            .align_y(Alignment::Center)
    ]
    .spacing(SPACE_1)
    .align_y(Alignment::Center);
    if let Some(again) = t.again {
        line = line.push(link(again, Message::Retry(id.to_owned())));
    }
    line = line.push(link(t.discard, Message::Discard(id.to_owned())));
    let mut lines = column![line.wrap()];
    if !t.reason.is_empty() {
        lines = lines.push(
            text(t.reason)
                .size(TEXT_CAPTION)
                .wrapping(text::Wrapping::WordOrGlyph)
                .style(style::text_secondary),
        );
    }
    lines.into()
}

/// Under a thread's parent: a reply in the thread was not sent. Opens it.
fn thread_unsent(id: &str) -> El {
    button(
        row![
            icon::sized(Icon::CircleAlert, 12.0).style(style::text_hint),
            text(t!("room_timeline.not_sent_in_thread").into_owned())
                .size(TEXT_CAPTION)
                .wrapping(text::Wrapping::WordOrGlyph)
                .style(style::text_secondary),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center),
    )
    .padding(0)
    .style(style::button_link)
    .on_press(Message::OpenThread(id.to_owned()))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rocketchat::models::UserRef;
    use rustket_core::e2e::memory::Why;

    #[test]
    fn plurals() {
        use crate::room::render::plural_for;
        assert_eq!(plural_for("ru", 1), "one");
        assert_eq!(plural_for("ru", 21), "one");
        assert_eq!(plural_for("ru", 11), "many");
        assert_eq!(plural_for("ru", 3), "few");
        assert_eq!(plural_for("ru", 13), "many");
        assert_eq!(plural_for("ru", 25), "many");
        assert_eq!(plural_for("ru", 0), "many");
        // English: "21 replies".
        assert_eq!(plural_for("en", 1), "one");
        assert_eq!(plural_for("en", 21), "many");
        assert_eq!(plural_for("en", 3), "many");
    }

    #[test]
    fn group_mentions_highlight_unless_muted() {
        let msg = |mentions: &[&str]| RcMessage {
            u: UserRef {
                id: "bob".into(),
                ..Default::default()
            },
            mentions: Some(
                mentions
                    .iter()
                    .map(|id| rocketchat::models::Mention {
                        id: (*id).into(),
                        ..Default::default()
                    })
                    .collect(),
            ),
            ..Default::default()
        };
        for id in ["all", "here"] {
            assert!(highlights_row(
                Some("me"),
                Some("me"),
                false,
                &[],
                &msg(&[id])
            ));
            assert!(
                !highlights_row(Some("me"), Some("me"), true, &[], &msg(&[id])),
                "R4"
            );
        }
        assert!(highlights_row(
            Some("me"),
            Some("me"),
            true,
            &[],
            &msg(&["here", "me"])
        ));
    }

    #[test]
    fn highlight_words_highlight_the_row() {
        let words = vec!["deploy".to_owned()];
        let msg = |uid: &str, text: &str| RcMessage {
            u: UserRef {
                id: uid.into(),
                ..Default::default()
            },
            msg: text.into(),
            ..Default::default()
        };
        assert!(highlights_row(
            Some("me"),
            Some("me"),
            false,
            &words,
            &msg("bob", "Deploy at 5")
        ));
        // R4 mutes @all / @here only.
        assert!(highlights_row(
            Some("me"),
            Some("me"),
            true,
            &words,
            &msg("bob", "deploy!")
        ));
        assert!(!highlights_row(
            Some("me"),
            Some("me"),
            false,
            &words,
            &msg("bob", "deployment")
        ));
        assert!(!highlights_row(
            Some("me"),
            Some("me"),
            false,
            &[],
            &msg("bob", "deploy")
        ));
        // Never the user's own message.
        assert!(!highlights_row(
            Some("me"),
            Some("me"),
            false,
            &words,
            &msg("me", "deploy")
        ));
    }

    /// A mention list the gate cut (`mentions_cut`) highlights also by the
    /// text, as the core counts it: `@me`, `@all`, `@here` (the group ones
    /// not when the room mutes group mentions), also through `highlights_in`
    /// with the signed-in username; an uncut list is read alone.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_cut_mention_list_highlights_by_the_text() {
        let msg = |text: &str, cut: bool| {
            let mut m = RcMessage {
                msg: text.into(),
                u: UserRef {
                    id: "bob".into(),
                    ..Default::default()
                },
                mentions: Some(vec![rocketchat::models::Mention {
                    id: "carol".into(),
                    ..Default::default()
                }]),
                ..Default::default()
            };
            m.bounded.mentions_cut = cut;
            m
        };
        let row = |mute: bool, m: &RcMessage| highlights_row(Some("me"), Some("me"), mute, &[], m);
        for text in ["hi @me", "hi @all", "hi @here"] {
            assert!(row(false, &msg(text, true)), "{text}");
            assert!(!row(false, &msg(text, false)), "uncut: {text}");
        }
        assert!(
            row(true, &msg("hi @me", true)),
            "R4 mutes group mentions only"
        );
        assert!(!row(true, &msg("hi @all", true)), "R4");
        assert!(!row(true, &msg("hi @here", true)), "R4");
        assert!(!row(false, &msg("hi @meow", true)));
        assert!(
            !highlights_row(Some("me"), None, false, &[], &msg("hi @me", true)),
            "no username, no text match"
        );
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value(serde_json::json!({"_id": "me", "username": "me"})).unwrap(),
        );
        assert!(highlights_in(&ws, &msg("hi @me", true)));
        assert!(!highlights_in(&ws, &msg("hi @me", false)));
        assert!(highlights_for(
            &ws,
            &msg("hi @me", true),
            IndicatorScheme::Rustket
        ));
        assert!(!highlights_for(
            &ws,
            &msg("hi @me", true),
            IndicatorScheme::RocketChat
        ));
    }

    /// Dates the parser now rejects, built directly. With a non-UTC local
    /// timezone their local date is out of chrono's range.
    #[test]
    fn day_label_survives_dates_at_chrono_limits() {
        let limits = [8_210_266_876_799_000_i64, -8_334_601_228_800_000]
            .into_iter()
            .filter_map(DateTime::from_timestamp_millis);
        assert_eq!(limits.clone().count(), 2);
        for d in limits.map(RcDate) {
            let _ = day_label(d, Local::now());
            let _ = time_label(Some(d), true);
        }
    }

    #[test]
    fn author_names() {
        let mut m = RcMessage {
            u: UserRef {
                id: "u".into(),
                username: Some("bob".into()),
                name: Some("Bob Builder".into()),
            },
            ..Default::default()
        };
        assert_eq!(author_name(&m, false), "bob");
        assert_eq!(author_name(&m, true), "Bob Builder");
        m.alias = Some("Deploy Bot".into());
        assert_eq!(author_name(&m, true), "Deploy Bot");
        m.alias = None;
        m.u.name = Some("\u{202E}evil".into());
        assert_eq!(author_name(&m, true), "evil");
    }

    /// H6: under Rocket.Chat no row gets the mention background (mentions,
    /// `@all`, highlight words); Rustket is unchanged.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn rocketchat_rows_have_no_mention_background() {
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value(serde_json::json!({
                "_id": "me", "username": "me",
                "settings": {"preferences": {"highlights": ["deploy"]}}
            }))
            .unwrap(),
        );
        let msg = |mentions: &[&str], text: &str| RcMessage {
            msg: text.into(),
            u: UserRef {
                id: "bob".into(),
                ..Default::default()
            },
            mentions: Some(
                mentions
                    .iter()
                    .map(|id| rocketchat::models::Mention {
                        id: (*id).into(),
                        ..Default::default()
                    })
                    .collect(),
            ),
            ..Default::default()
        };
        for m in [msg(&["me"], "hi"), msg(&["all"], "hi"), msg(&[], "deploy")] {
            assert!(highlights_in(&ws, &m));
            assert!(highlights_for(&ws, &m, IndicatorScheme::Rustket));
            assert!(!highlights_for(&ws, &m, IndicatorScheme::RocketChat));
        }
    }

    /// A reaction's tooltip names at most 20 users, then "+K"; fewer are
    /// all named, real names only when known for every user.
    #[test]
    fn reaction_tip_names_at_most_20() {
        let r = |n: usize, names: bool| rocketchat::models::Reaction {
            usernames: (0..n).map(|i| format!("u{i}")).collect(),
            names: names.then(|| (0..n).map(|i| format!("N{i}")).collect()),
        };
        assert_eq!(reactors_tip(&r(3, false), 3, true), "u0, u1, u2");
        assert_eq!(reactors_tip(&r(3, true), 3, true), "N0, N1, N2");
        assert_eq!(reactors_tip(&r(3, true), 3, false), "u0, u1, u2");
        let more = crate::i18n::t!("room_render.reactions_more", count = 4980).into_owned();
        let tip = reactors_tip(&r(5000, false), 5000, false);
        assert_eq!(tip.matches(", ").count(), 19, "{tip}");
        assert!(
            tip.starts_with("u0, u1,") && tip.ends_with(&format!("u19 {more}")),
            "{tip}"
        );
        assert_eq!(
            reactors_tip(&r(20, false), 20, false).matches(", ").count(),
            19
        );
    }

    // The `@login` badge of an aliased message was a plain text: a long
    // login ran over the time and out of the row.
    #[test]
    fn long_login_of_an_alias_stays_in_its_row() {
        let ws = {
            let mut ws = Workspace::new();
            ws.apply_me(rocketchat::models::User {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            });
            ws
        };
        let (server_id, server) = (
            ServerId("s".into()),
            ServerUrl::parse("http://localhost:3000").expect("url"),
        );
        let images = Images::new(None);
        let render = RenderState::default();
        let prefs = UiPrefs::default();
        let source = Source::Room;
        let collapse = super::super::list::CollapseCache::default();
        let env = Env {
            server_id: &server_id,
            server: &server,
            ws: &ws,
            images: &images,
            render: &render,
            prefs: &prefs,
            rid: "r1",
            source: &source,
            collapse: &collapse,
        };
        for (name, c) in crate::tree_probe::long_contents() {
            if c.trim().is_empty() {
                continue;
            }
            let item = TimelineItem {
                message: RcMessage {
                    id: "m1".into(),
                    rid: "r1".into(),
                    msg: "ok".into(),
                    ts: Some(RcDate(Utc::now())),
                    alias: Some("Build bot".into()),
                    u: UserRef {
                        id: "u".into(),
                        username: Some(c.clone()),
                        name: None,
                    },
                    ..Default::default()
                },
                state: DeliveryState::Sent,
            };
            for width in [300.0, 440.0] {
                let row = build(&env, &item, RowFlags::default(), None, Utc::now());
                let o = crate::tree_probe::overflow(row, width, 400.0);
                assert!(
                    o.overdrawn.is_empty(),
                    "{name} at {width}: {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{name} at {width}");
            }
        }
    }

    /// What an [`Env`] borrows, owned by the test.
    struct Parts {
        ws: Workspace,
        server_id: ServerId,
        server: ServerUrl,
        images: Images,
        render: RenderState,
        prefs: UiPrefs,
        source: Source,
        collapse: super::super::list::CollapseCache,
    }

    impl Parts {
        fn new() -> Self {
            let mut ws = Workspace::new();
            ws.apply_me(rocketchat::models::User {
                id: "me".into(),
                username: Some("me".into()),
                name: Some("Alice Example".into()),
                ..Default::default()
            });
            Self {
                ws,
                server_id: ServerId("s".into()),
                server: ServerUrl::parse("http://localhost:3000").expect("url"),
                images: Images::new(None),
                render: RenderState::default(),
                prefs: UiPrefs::default(),
                source: Source::Room,
                collapse: super::super::list::CollapseCache::default(),
            }
        }

        fn env(&self) -> Env<'_> {
            Env {
                server_id: &self.server_id,
                server: &self.server,
                ws: &self.ws,
                images: &self.images,
                render: &self.render,
                prefs: &self.prefs,
                rid: "r1",
                source: &self.source,
                collapse: &self.collapse,
            }
        }
    }

    /// The line above a reply also sent to the room names a parent that
    /// quotes a message by its text, without the quote's link.
    #[test]
    fn thread_excerpts_leave_quote_links_out() {
        let mut parts = Parts::new();
        parts.ws.open_thread("r1", "p");
        parts.ws.apply_message(RcMessage {
            id: "p".into(),
            rid: "r1".into(),
            msg: "[ ](https://chat.example.com/channel/x?msg=abc) *agreed*".into(),
            ts: Some(RcDate(Utc::now())),
            ..Default::default()
        });
        let reply = RcMessage {
            id: "m".into(),
            rid: "r1".into(),
            tmid: Some("p".into()),
            tshow: Some(true),
            ..Default::default()
        };
        assert_eq!(
            thread_parent_excerpt(&parts.env(), &reply).as_deref(),
            Some("agreed")
        );
    }

    /// The line above a reply also sent to the room has no words of a parent
    /// that is collapsed itself: a hidden word, an ignored author.
    #[test]
    fn thread_excerpts_leave_collapsed_parents_out() {
        let mut parts = Parts::new();
        parts.ws.open_thread("r1", "p");
        parts.ws.apply_message(RcMessage {
            id: "p".into(),
            rid: "r1".into(),
            msg: "a spoiler".into(),
            ts: Some(RcDate(Utc::now())),
            u: UserRef {
                id: "bob".into(),
                ..Default::default()
            },
            ..Default::default()
        });
        let reply = RcMessage {
            id: "m".into(),
            rid: "r1".into(),
            tmid: Some("p".into()),
            tshow: Some(true),
            ..Default::default()
        };
        let excerpt = |parts: &Parts| thread_parent_excerpt(&parts.env(), &reply);
        assert_eq!(excerpt(&parts).as_deref(), Some("a spoiler"));
        let mut words = rustket_core::word_filter::HiddenWords::default();
        assert!(words.add("spoiler").is_ok());
        parts.prefs.hidden_words = words;
        assert_eq!(excerpt(&parts).as_deref(), Some(""));
        parts.prefs.hidden_words = Default::default();
        let sub = |ignored: Vec<String>| rocketchat::models::Subscription {
            id: "s1".into(),
            rid: "r1".into(),
            ignored: Some(ignored),
            ..Default::default()
        };
        let changed = rustket_core::Change::Updated;
        parts
            .ws
            .apply_subscription(changed, sub(vec!["bob".into()]));
        assert_eq!(excerpt(&parts).as_deref(), Some(""));
        parts.ws.apply_subscription(changed, sub(vec![]));
        assert_eq!(excerpt(&parts).as_deref(), Some("a spoiler"));
    }

    fn own(id: &str, msg: &str, state: DeliveryState) -> TimelineItem {
        TimelineItem {
            message: RcMessage {
                id: id.into(),
                rid: "r1".into(),
                msg: msg.into(),
                ts: Some(RcDate(Utc::now())),
                u: UserRef {
                    id: "me".into(),
                    username: Some("me".into()),
                    name: Some("Alice Example".into()),
                },
                ..Default::default()
            },
            state,
        }
    }

    fn glyphs(el: El) -> (bool, bool) {
        let texts = crate::tree_probe::texts(el);
        let has = |i: Icon| texts.contains(&char::from(i).to_string());
        (has(Icon::Check), has(Icon::CheckCheck))
    }

    fn with_mark(mark: Option<ReadMark>, sequential: bool) -> RowFlags {
        RowFlags {
            receipt: mark,
            sequential,
            ..RowFlags::default()
        }
    }

    /// A cut reaction shows its true count (`reaction_totals`), reaction keys
    /// the gate dropped a final "+N" chip; neither without its mark.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn reactions_show_totals_and_dropped_keys() {
        let parts = Parts::new();
        let env = parts.env();
        let mut item = own("m1", "ok", DeliveryState::Sent);
        item.message.reactions = Some(
            [(
                ":tada:".to_owned(),
                rocketchat::models::Reaction {
                    usernames: vec!["bob".into(), "carol".into()],
                    names: None,
                },
            )]
            .into(),
        );
        let texts = |item: &TimelineItem| {
            rust_i18n::set_locale("en");
            crate::tree_probe::texts(build(&env, item, RowFlags::default(), None, Utc::now()))
        };
        let plain = texts(&item);
        assert!(plain.contains(&"2".to_owned()), "{plain:?}");
        assert!(
            !plain.iter().any(|t| t == "30000" || t == "+5"),
            "{plain:?}"
        );
        item.message
            .bounded
            .reaction_totals
            .insert(":tada:".into(), 30_000);
        item.message.bounded.more_reactions = 5;
        let cut = texts(&item);
        assert!(cut.contains(&"30000".to_owned()), "{cut:?}");
        assert!(cut.contains(&"+5".to_owned()), "{cut:?}");
        // The tooltip's "+K" counts the users the cut list no longer holds.
        let r = &item.message.reactions.as_ref().unwrap()[":tada:"];
        assert_eq!(reactors_tip(r, 30_000, false), "bob, carol +29998");
    }

    #[test]
    fn row_shows_receipt_mark() {
        let parts = Parts::new();
        let env = parts.env();
        let item = own("m1", "ok", DeliveryState::Sent);
        for sequential in [false, true] {
            let row = |mark| build(&env, &item, with_mark(mark, sequential), None, Utc::now());
            assert_eq!(glyphs(row(None)), (false, false), "{sequential}");
            assert_eq!(
                glyphs(row(Some(ReadMark::NotEveryone))),
                (true, false),
                "{sequential}"
            );
            assert_eq!(
                glyphs(row(Some(ReadMark::Everyone))),
                (false, true),
                "{sequential}"
            );
        }
    }

    #[test]
    fn row_hides_mark_when_collapsed_or_pending() {
        let parts = Parts::new();
        let env = parts.env();
        let flags = with_mark(Some(ReadMark::Everyone), false);
        let sent = own("m1", "ok", DeliveryState::Sent);
        assert_eq!(
            glyphs(build(&env, &sent, flags, None, Utc::now())),
            (false, true)
        );
        for why in [Collapse::Ignored, Collapse::Blocked, Collapse::Filtered] {
            let row = build(&env, &sent, flags, Some(why), Utc::now());
            assert_eq!(glyphs(row), (false, false), "{why:?}");
        }
        for state in [
            DeliveryState::Sending,
            DeliveryState::Failed {
                error: "x".into(),
                waiting: None,
            },
        ] {
            let mut item = own("m2", "ok", state);
            item.message.temp = Some(true);
            let row = build(&env, &item, flags, None, Utc::now());
            assert_eq!(glyphs(row), (false, false), "{:?}", item.state);
        }
    }

    /// Names and words of members in every kind of row are drawn without the
    /// characters that turn a line's direction or end a paragraph.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn nothing_drawn_holds_direction_controls() {
        use crate::tree_probe::{assert_shown, drawn, hover_texts};
        rust_i18n::set_locale("en");
        let mut parts = Parts::new();
        parts.prefs.use_real_names = Some(true);
        let env = parts.env();
        let from = |v: serde_json::Value| TimelineItem {
            message: serde_json::from_value(v).unwrap(),
            state: DeliveryState::Sent,
        };
        let row = |item: &TimelineItem| build(&env, item, RowFlags::default(), None, Utc::now());
        let author = serde_json::json!({
            "_id": "u2", "username": "u\u{202E}2", "name": "Na\u{2066}me\u{2029}d"
        });
        let mut base = serde_json::json!({
            "_id": "m1", "rid": "r1", "ts": "2026-12-01T10:00:00.000Z", "u": author,
        });
        let mut with = |more: serde_json::Value| {
            let all = base.as_object_mut().unwrap();
            for k in ["t", "msg", "attachments", "blocks", "reactions"] {
                all.remove(k);
            }
            all.extend(more.as_object().unwrap().clone());
            from(base.clone())
        };

        let poll = with(serde_json::json!({
            "msg": "\u{1F4CA} Ques\u{202E}tion\n1\u{FE0F}\u{20E3} fi\u{2067}rst\n\
                    2\u{FE0F}\u{20E3} sec\u{2029}ond",
            "reactions": {":one:": {"usernames": ["vo\u{202E}ter"]}},
        }));
        assert_shown(
            "poll",
            &drawn(row(&poll)),
            &["Question", "first", "sec\nond"],
        );
        let mut tips: Vec<String> = Vec::new();
        for y in (0..200).step_by(6) {
            let at = iced::Point::new(200.0, y as f32);
            tips.extend(hover_texts(row(&poll), 600.0, 400.0, at));
        }
        assert_shown("tooltip", &tips, &["voter"]);

        let renamed = with(serde_json::json!({"t": "r", "msg": "ro\u{202E}om"}));
        assert_shown("system row", &drawn(row(&renamed)), &["room"]);
        let added = with(serde_json::json!({"t": "au", "msg": "so\u{2066}me\u{2029}one"}));
        assert_shown("system row", &drawn(row(&added)), &["some"]);

        let card = with(serde_json::json!({
            "msg": "bo\u{202E}dy",
            "attachments": [{
                "author_name": "wri\u{202E}ter", "title": "hea\u{2067}ding",
                "title_link": "https://a.b/c", "text": "wor\u{202A}ds",
                "pretext": "bef\u{202B}ore",
                "fields": [{"title": "fie\u{202D}ld", "value": "val\u{2069}ue"}],
            }],
        }));
        assert_shown(
            "card",
            &drawn(row(&card)),
            &[
                "Name", "body", "writer", "heading", "words", "before", "field", "value",
            ],
        );
        let file = with(serde_json::json!({
            "msg": "",
            "attachments": [{
                "type": "file", "title": "bill\u{202E}fdp.exe",
                "title_link": "/file-upload/f1/x", "title_link_download": true,
            }],
        }));
        assert_shown("file", &drawn(row(&file)), &["billfdp.exe"]);

        let plain = |t: &str| serde_json::json!({"type": "plain_text", "text": t});
        let app = with(serde_json::json!({
            "msg": "",
            "blocks": [
                {"type": "callout", "title": plain("no\u{202E}te"),
                 "text": plain("ca\u{2066}ll\u{2029}out")},
                {"type": "section", "text": plain("sec\u{202E}tion")},
                {"type": "context", "elements": [plain("con\u{202E}text")]},
                {"type": "actions", "elements": [
                    {"type": "button", "appId": "a", "actionId": "b", "text": plain("bu\u{202E}tton")},
                    {"type": "static_select", "appId": "a", "actionId": "s",
                     "placeholder": plain("cho\u{202E}ose"), "options": []},
                    {"type": "checkbox", "appId": "a", "actionId": "c", "options": [
                        {"text": plain("ti\u{202E}ck"), "value": "1"}]},
                ]},
            ],
        }));
        assert_shown(
            "callout",
            &drawn(row(&app)),
            &[
                "note",
                "call\nout",
                "section",
                "context",
                "button",
                "choose",
            ],
        );

        let mut reacted = with(serde_json::json!({"msg": "x"}));
        reacted.message.reactions = Some(
            [(
                ":no\u{202E}ne:".to_owned(),
                rocketchat::models::Reaction {
                    usernames: vec!["bob".into()],
                    names: None,
                },
            )]
            .into(),
        );
        assert_shown("reaction", &drawn(row(&reacted)), &["none"]);
    }

    /// The marks that set the direction of a line stay in what people write
    /// and are gone from names, file names and the text of a link.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn no_mark_turns_a_name_or_a_link() {
        use crate::tree_probe::{drawn, hover_texts};
        rust_i18n::set_locale("en");
        let mut parts = Parts::new();
        parts.prefs.use_real_names = Some(true);
        let env = parts.env();
        let item = |name: &str, more: serde_json::Value| {
            let mut m = serde_json::json!({
                "_id": "m1", "rid": "r1", "ts": "2026-12-01T10:00:00.000Z", "msg": "",
                "u": {"_id": "u2", "username": "mallory", "name": name},
            });
            m.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            TimelineItem {
                message: serde_json::from_value(m).unwrap(),
                state: DeliveryState::Sent,
            }
        };
        let row = |i: &TimelineItem| build(&env, i, RowFlags::default(), None, Utc::now());
        let one = |what: &str, i: &TimelineItem, shown: &str| {
            let all = drawn(row(i));
            assert!(
                all.iter().any(|d| d == shown),
                "{what}: {shown:?} in {all:?}"
            );
        };
        for mark in ["\u{200F}", "\u{200E}", "\u{61C}"] {
            let marked = |s: &str| format!("{mark}{s}{mark}");
            let mallory = marked("Mallory");

            // Links: written as one, with a label, in code, in a card.
            let url = format!("https://evil.example/{mark}https://bank.example/login");
            let node = |label: serde_json::Value| {
                serde_json::json!({"md": [{"type": "PARAGRAPH", "value": [{
                    "type": "LINK", "value": {
                        "src": {"type": "PLAIN_TEXT", "value": "https://evil.example/"},
                        "label": [label],
                    },
                }]}], "msg": "x"})
            };
            let plain = serde_json::json!({"type": "PLAIN_TEXT", "value": marked(&url)});
            let code = serde_json::json!({"type": "INLINE_CODE", "value": plain});
            let bold = serde_json::json!({"type": "BOLD", "value": [plain]});
            for label in [plain, code, bold] {
                let all = drawn(row(&item("Eve", node(label)))).concat();
                assert!(
                    all.contains("https://evil.example/https://bank.example/login"),
                    "{all:?}"
                );
                assert!(!all.contains(mark), "{all:?}");
            }
            let card = serde_json::json!({"attachments": [{
                "title": marked(&url), "title_link": "https://evil.example/",
                "author_name": mallory, "text": format!("a{mark}!"),
            }]});
            let card = item("Eve", card);
            one(
                "title",
                &card,
                "https://evil.example/https://bank.example/login",
            );
            one("its host", &card, "(evil.example/)");
            one("author", &card, "Mallory");
            one("the card's words", &card, &format!("a{mark}!"));
            let page = serde_json::json!({"msg": "x", "urls": [{
                "url": "https://a.example/",
                "meta": {"ogTitle": marked("Page"), "ogDescription": format!("{mark}C++ {mark}!")},
            }]});
            let page = item("Eve", page);
            one("a page's title", &page, "Page");
            one("its description", &page, &format!("{mark}C++ {mark}!"));

            // Names.
            let hello = item(&mallory, serde_json::json!({"msg": format!("hi{mark}.")}));
            one("author", &hello, "Mallory");
            one("words", &hello, &format!("hi{mark}."));
            let topic = serde_json::json!({
                "t": "room_changed_topic", "msg": format!("{mark}Alice\n Smith{mark}"),
            });
            let topic = drawn(row(&item(&mallory, topic))).concat();
            assert!(
                topic.contains("Alice Smith") && !topic.contains(mark),
                "{topic:?}"
            );
            let renamed = serde_json::json!({"t": "r", "msg": marked("general")});
            let renamed = drawn(row(&item(&mallory, renamed))).concat();
            assert!(
                renamed.contains("general") && !renamed.contains(mark),
                "{renamed:?}"
            );
            let mention = serde_json::json!({
                "msg": "@bob", "mentions": [{"_id": "u3", "username": "bob", "name": marked("Bob\nB")}],
                "md": [{"type": "PARAGRAPH", "value": [
                    {"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "bob"}}]}],
            });
            let mention = drawn(row(&item("Eve", mention))).concat();
            assert!(
                mention.contains("Bob B") && !mention.contains(mark),
                "{mention:?}"
            );
            let poll = item(
                "Eve",
                serde_json::json!({
                    "msg": format!("\u{1F4CA} One{mark}?\n1\u{FE0F}\u{20E3} a{mark}!\n2\u{FE0F}\u{20E3} b"),
                    "reactions": {":one:": {"usernames": [marked("ann")]}},
                }),
            );
            one("question", &poll, &format!("One{mark}?"));
            one("option", &poll, &format!("a{mark}!"));
            let mut tips: Vec<String> = Vec::new();
            for y in (0..200).step_by(6) {
                let at = iced::Point::new(200.0, y as f32);
                tips.extend(hover_texts(row(&poll), 600.0, 400.0, at));
            }
            let tips = tips.concat();
            assert!(tips.contains("ann") && !tips.contains(mark), "{tips:?}");

            // Files: the end of the name is the kind of file.
            let file = |title: &str| {
                item(
                    "Eve",
                    serde_json::json!({"attachments": [{
                        "type": "file", "title": title,
                        "title_link": "/file-upload/f1/x", "title_link_download": true,
                    }]}),
                )
            };
            one(
                "file",
                &file(&format!("{mark}report.pdf{mark}.exe")),
                "report.pdf.exe",
            );
        }
        let nameless = serde_json::json!({"attachments": [{
            "type": "file", "title": "\u{202E}",
            "title_link": "/file-upload/f1/x", "title_link_download": true,
        }]});
        one("file", &item("Eve", nameless), "File");
        // An honest name is shown as it is.
        for name in [
            ".gitignore",
            "a/b",
            "می\u{200C}خواهم.pdf",
            "\u{1F469}\u{200D}\u{1F4BB} cv.pdf",
            "report v1:2.txt",
        ] {
            let file = serde_json::json!({
                "type": "file", "title": name,
                "title_link": "/file-upload/f1/x", "title_link_download": true,
            });
            let mut picture = file.clone();
            picture["image_url"] = "/file-upload/f1/x".into();
            for a in [file, picture] {
                one(
                    "file",
                    &item("Eve", serde_json::json!({"attachments": [a]})),
                    name,
                );
            }
        }
        // A letter that is seen stays.
        one(
            "author",
            &item("ש Dana", serde_json::json!({"msg": "x"})),
            "ש Dana",
        );
    }

    /// A message whose sender's name shows nothing is signed with the
    /// username.
    #[test]
    #[allow(clippy::unwrap_used)]
    fn a_message_always_has_an_author() {
        let mut parts = Parts::new();
        parts.prefs.use_real_names = Some(true);
        let env = parts.env();
        for blank in [
            "\u{202E}",
            "\u{200B}",
            "\u{3164}",
            "\u{2800} \u{FFA0}",
            "\u{200F}",
        ] {
            for (t, msg) in [(None, "hi"), (Some("room_changed_topic"), "new")] {
                let mut item = own("m1", msg, DeliveryState::Sent);
                item.message.t = t.map(str::to_owned);
                item.message.u.username = Some("mallory".into());
                item.message.u.name = Some(blank.into());
                let all = crate::tree_probe::drawn(build(
                    &env,
                    &item,
                    RowFlags::default(),
                    None,
                    Utc::now(),
                ))
                .concat();
                assert!(all.contains("mallory"), "{blank:?}: {all:?}");
                // An alias of which nothing is seen is none.
                item.message.alias = Some(blank.into());
                let all = crate::tree_probe::drawn(build(
                    &env,
                    &item,
                    RowFlags::default(),
                    None,
                    Utc::now(),
                ))
                .concat();
                assert!(all.contains("mallory"), "{blank:?}: {all:?}");
            }
        }
    }

    /// Texts of people who write from right to left, joined emoji, line
    /// breaks and Thai are drawn as they were written.
    #[test]
    fn honest_texts_are_drawn_as_written() {
        let parts = Parts::new();
        let env = parts.env();
        for t in [
            "שלום 123 world 45",
            "مرحبا 2026 Rust",
            "עברית\u{200F}! \u{200E}(abc)\u{61C} 1",
            "\u{1F469}\u{200D}\u{1F4BB} \u{2764}\u{FE0F} ok",
            "one\ntwo\n\nthree",
            "สวัสดีครับ ผมชื่อ",
        ] {
            let item = own("m1", t, DeliveryState::Sent);
            let el = build(&env, &item, RowFlags::default(), None, Utc::now());
            let all = crate::tree_probe::drawn(el);
            assert!(all.iter().any(|d| d.contains(t)), "{t:?}: {all:?}");
        }
    }

    /// The mark's tooltip names its own state, in headed rows.
    #[test]
    fn read_mark_tooltip_names_its_state() {
        let parts = Parts::new();
        let env = parts.env();
        let item = own("m1", "ok", DeliveryState::Sent);
        let not_everyone = t!("room_timeline.receipt_not_everyone").into_owned();
        let everyone = t!("room_timeline.receipt_everyone").into_owned();
        assert_ne!(not_everyone, everyone);
        let width = 600.0;
        // The mark ends the header line: 20 px of row padding to its right,
        // 8 px above the line.
        let at = iced::Point::new(
            width - rustket_ui::theme::SPACE_5 - 7.0,
            rustket_ui::theme::SPACE_2 + 9.0,
        );
        for (mark, own_tip, other) in [
            (ReadMark::NotEveryone, &not_everyone, &everyone),
            (ReadMark::Everyone, &everyone, &not_everyone),
        ] {
            let row = build(&env, &item, with_mark(Some(mark), false), None, Utc::now());
            let tips = crate::tree_probe::hover_texts(row, width, 400.0, at);
            assert!(tips.contains(own_tip), "{mark:?}: {tips:?}");
            assert!(!tips.contains(other), "{mark:?}: {tips:?}");
        }
    }

    fn failed(id: &str, msg: &str, error: &str) -> TimelineItem {
        let error = error.to_owned();
        let waiting = None;
        own(id, msg, DeliveryState::Failed { error, waiting })
    }

    fn waits(id: &str, msg: &str, waiting: WaitFor) -> TimelineItem {
        let state = DeliveryState::Failed {
            error: String::new(),
            waiting: Some(waiting),
        };
        own(id, msg, state)
    }

    /// What the server answers to a send into an archived room.
    fn refused_text() -> String {
        crate::error::send_text(&rocketchat::Error::from_response(
            400,
            None,
            br#"{"success":false,"error":"room_is_archived"}"#,
        ))
    }

    /// A message left for the user says that it was not sent and why, with
    /// the alert; one that is sent by itself says what it waits for, with a
    /// clock, and offers "Send now" unless its room cannot be sent to.
    #[test]
    fn a_failed_row_says_why_and_a_waiting_one_that_it_waits() {
        let parts = Parts::new();
        let env = parts.env();
        let texts = |item: &TimelineItem| {
            crate::tree_probe::texts(build(&env, item, RowFlags::default(), None, Utc::now()))
        };
        let has = |t: &[String], s: &str| t.iter().any(|x| x == s);
        let alert = char::from(Icon::CircleAlert).to_string();
        let clock = char::from(Icon::Clock).to_string();
        let t = texts(&failed("m1", "ok", &refused_text()));
        for s in [
            "Message not sent",
            "This room is archived.",
            "Retry",
            "Discard",
            &alert,
        ] {
            assert!(has(&t, s), "{s}: {t:?}");
        }
        assert!(!has(&t, &clock) && !has(&t, "Send now"), "{t:?}");
        for (waiting, says, now) in [
            (
                WaitFor::Connection,
                "Waiting for the connection; sent automatically",
                true,
            ),
            (
                WaitFor::Earlier,
                "Sent automatically after the message before it",
                true,
            ),
            (
                WaitFor::NextTry,
                "Could not be sent yet; tried again automatically",
                true,
            ),
            (
                WaitFor::RoomKey,
                "Waiting for the room's encryption key; “Send now” sends it unencrypted",
                true,
            ),
            (
                WaitFor::Room(Blocked::NoKey),
                "Waiting for the room's encryption key; sent automatically",
                false,
            ),
            (
                WaitFor::Room(Blocked::Ask(Why::ServerOff)),
                "Sent once you agree below to write unencrypted; lost when you quit the app",
                false,
            ),
            (
                WaitFor::Encryption,
                "Only sent encrypted, and encryption is off here now; lost when you quit the app",
                false,
            ),
            (
                WaitFor::Consent,
                "Encryption is off here now; “Send now” sends it unencrypted; lost when you quit the app",
                true,
            ),
        ] {
            let t = texts(&waits("m1", "ok", waiting));
            assert!(has(&t, says) && has(&t, "Discard"), "{waiting:?}: {t:?}");
            assert_eq!(has(&t, "Send now"), now, "{waiting:?}: {t:?}");
            assert!(has(&t, &clock) && !has(&t, &alert), "{t:?}");
            assert!(!has(&t, "Message not sent") && !has(&t, "Retry"), "{t:?}");
        }
        // Behind one that is being sent: as if it were being sent itself.
        let t = texts(&waits("m1", "ok", WaitFor::InFlight));
        let sending = texts(&own("m1", "ok", DeliveryState::Sending));
        assert_eq!(t, sending);
    }

    /// In a room that is encrypted now each message that did not come
    /// encrypted carries the open lock with its words, whoever wrote it and
    /// whatever its marker field says, without a taller row; an encrypted, a
    /// system, a removed and an own message still waiting carry none, nor does
    /// anything in a room that is not encrypted. A switch builds the rows anew.
    #[test]
    fn plain_messages_carry_the_open_lock() {
        let mut parts = Parts::new();
        let room = |on: bool| {
            serde_json::from_value::<rocketchat::models::Room>(serde_json::json!({
                "_id": "r1", "t": "p", "encrypted": on,
                "_updatedAt": {"$date": if on { 2_000 } else { 1_000 }},
            }))
            .expect("a room")
        };
        let lock = char::from(Icon::LockOpen).to_string();
        let count = |parts: &Parts, item: &TimelineItem, sequential: bool| {
            let flags = RowFlags {
                sequential,
                ..RowFlags::default()
            };
            let el = build(&parts.env(), item, flags, None, Utc::now());
            crate::tree_probe::texts(el)
                .iter()
                .filter(|t| **t == lock)
                .count()
        };
        let mine = own("m1", "ok", DeliveryState::Sent);
        let mut other = mine.clone();
        other.message.u.id = "bob".into();
        let mut marked = other.clone();
        marked.message.e2e = Some("rustket:ok".into());
        let mut processed = other.clone();
        rustket_core::e2e::shown::set_marker(&mut processed.message, "rustket:ok");
        let mut sealed = other.clone();
        sealed.message.t = Some("e2e".into());
        let mut gone = other.clone();
        gone.message.t = Some("rm".into());
        let mut joined = other.clone();
        joined.message.t = Some("uj".into());

        let before = crate::room::timeline::list::room_state_key(&parts.ws, "r1");
        parts
            .ws
            .apply_room(rustket_core::Change::Updated, room(false));
        assert_eq!(count(&parts, &other, false), 0, "a room without encryption");
        parts
            .ws
            .apply_room(rustket_core::Change::Updated, room(true));
        assert_ne!(
            before,
            crate::room::timeline::list::room_state_key(&parts.ws, "r1")
        );
        for sequential in [false, true] {
            for (what, item, n) in [
                ("own", &mine, 1),
                ("another's", &other, 1),
                ("a marker of the server", &marked, 1),
                ("a marker of this process", &processed, 1),
                ("encrypted", &sealed, 0),
                ("removed", &gone, 0),
                ("system", &joined, 0),
                ("sending", &own("m1", "ok", DeliveryState::Sending), 0),
                ("failed", &failed("m1", "ok", "no"), 0),
            ] {
                assert_eq!(count(&parts, item, sequential), n, "{what} {sequential}");
            }
        }
        assert_eq!(t!("e2e.msg_not_encrypted", locale = "en"), "Not encrypted");
    }

    /// Neither line runs out of a narrow row, in any language.
    #[test]
    fn delivery_lines_fit_a_narrow_row() {
        let states = [
            None,
            Some(WaitFor::Connection),
            Some(WaitFor::Earlier),
            Some(WaitFor::NextTry),
            Some(WaitFor::RoomKey),
            Some(WaitFor::Encryption),
            Some(WaitFor::Consent),
            Some(WaitFor::Room(Blocked::NoKey)),
            Some(WaitFor::Room(Blocked::RoomUnknown)),
            Some(WaitFor::Room(Blocked::SettingsUnknown)),
            Some(WaitFor::Room(Blocked::Ask(Why::RoomOff))),
        ];
        for locale in ["en", "ru", "es", "th", "zh"] {
            let reason = t!("e2e.composer_room_unknown", locale = locale);
            for waiting in states {
                // The lines' own width: a row's text column.
                for width in [130.0, 150.0, 180.0, 220.0, 300.0, 440.0] {
                    let texts = DeliveryTexts::of(&reason, waiting, locale);
                    let o = crate::tree_probe::overflow(delivery_lines(texts, "m1"), width, 400.0);
                    let at = format!("{locale} {waiting:?} at {width}");
                    assert!(o.overdrawn.is_empty(), "{at}: {:?}", o.overdrawn);
                    assert_eq!(o.ink_beyond, 0, "{at}");
                }
            }
        }
    }

    /// A reply that was not sent is found from its thread's parent, also from
    /// one without replies yet.
    #[test]
    fn a_reply_that_was_not_sent_marks_its_parent() {
        let parts = Parts::new();
        let env = parts.env();
        let says = "Message not sent in a thread";
        for replies in [None, Some(2)] {
            let mut item = own("m1", "ok", DeliveryState::Sent);
            item.message.tcount = replies;
            for unsent in [false, true] {
                let flags = RowFlags {
                    thread_unsent: unsent,
                    ..RowFlags::default()
                };
                let row = || build(&env, &item, flags, None, Utc::now());
                let t = crate::tree_probe::texts(row());
                assert_eq!(t.iter().any(|t| t == says), unsent, "{t:?}");
                if unsent {
                    let pressed = crate::tree_probe::click_text(row(), says).expect("a button");
                    assert!(
                        matches!(&pressed[..], [Message::OpenThread(id)] if id == "m1"),
                        "{pressed:?}"
                    );
                }
            }
        }
    }

    /// The row in every delivery state, wide and narrow, light and dark, into
    /// `$RUSTKET_SHOT_DIR`. Switches the process-wide render mode: run it
    /// alone (`cargo test -p rustket --lib delivery_pictures -- --ignored`).
    #[test]
    #[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
    fn delivery_pictures() {
        use rustket_ui::theme::Mode;
        let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from) else {
            eprintln!("skipped: set RUSTKET_SHOT_DIR to write the pictures");
            return;
        };
        std::fs::create_dir_all(&dir).expect("shot dir");
        rust_i18n::set_locale("en");
        let parts = Parts::new();
        let env = parts.env();
        let items = [
            own("m1", "This one is sent.", DeliveryState::Sent),
            own("m2", "This one is being sent.", DeliveryState::Sending),
            waits("m3", "This one waits.", WaitFor::Connection),
            waits("m4", "This one waits for a key.", WaitFor::RoomKey),
            failed("m5", "This one was refused.", &refused_text()),
        ];
        for mode in [Mode::Light, Mode::Dark] {
            render::set_mode(mode);
            for width in [600.0, 300.0] {
                let mut col = iced::widget::Column::new().width(iced::Length::Fill);
                for item in &items {
                    let flags = RowFlags {
                        thread_unsent: item.message.id == "m1",
                        ..RowFlags::default()
                    };
                    col = col.push(build(&env, item, flags, None, Utc::now()));
                }
                let dark = mode == Mode::Dark;
                let name = format!(
                    "delivery-{}-{width}.png",
                    if dark { "dark" } else { "light" }
                );
                let view: El = col.into();
                crate::tree_probe::shoot_in(view, width, 500.0, &dir, &name, mode, None);
            }
        }
        render::set_mode(Mode::Light);
    }

    /// One headed and three sequential own rows with read marks, unhovered
    /// and hovered (the headed row, a sequential row), in both looks, light
    /// and dark, into `$RUSTKET_SHOT_DIR`. Switches the process-wide render
    /// mode: run it alone (`cargo test -p rustket --lib receipt_mark_pictures
    /// -- --ignored`).
    #[test]
    #[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
    fn receipt_mark_pictures() {
        use rustket_ui::theme::{IndicatorLook, Mode, with_indicator_look};
        struct LightAfter;
        impl Drop for LightAfter {
            fn drop(&mut self) {
                render::set_mode(Mode::Light);
            }
        }
        let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from) else {
            eprintln!("skipped: set RUSTKET_SHOT_DIR to write the pictures");
            return;
        };
        std::fs::create_dir_all(&dir).expect("shot dir");
        let _light = LightAfter;
        rust_i18n::set_locale("en");
        let parts = Parts::new();
        let env = parts.env();
        let items = [
            own("m1", "Here is the build for today.", DeliveryState::Sent),
            own("m2", "It passed every test.", DeliveryState::Sent),
            own(
                "m3",
                "A longer line that wraps: the release notes list the fixes of this week, \
                 the read marks and the new colours of the Rocket.Chat look.",
                DeliveryState::Sent,
            ),
            own("m4", "Please have a look.", DeliveryState::Sent),
        ];
        let marks = [
            ReadMark::Everyone,
            ReadMark::Everyone,
            ReadMark::Everyone,
            ReadMark::NotEveryone,
        ];
        let view = || -> El {
            let mut col = iced::widget::Column::new().width(iced::Length::Fill);
            for (i, (item, mark)) in items.iter().zip(marks).enumerate() {
                col = col.push(build(
                    &env,
                    item,
                    with_mark(Some(mark), i > 0),
                    None,
                    Utc::now(),
                ));
            }
            col.into()
        };
        let (width, height) = (600.0, 200.0);
        let rows = crate::tree_probe::overflow(view(), width, height).node;
        let centre = |i: usize| rows.children()[i].bounds().center();
        for mode in [Mode::Light, Mode::Dark] {
            render::set_mode(mode);
            for look in [IndicatorLook::Rustket, IndicatorLook::RocketChat] {
                with_indicator_look(look, || {
                    for (hover, cursor) in [
                        ("plain", None),
                        ("hover-headed", Some(centre(0))),
                        ("hover-sequential", Some(centre(2))),
                    ] {
                        let name = format!(
                            "receipts-{}-{}-{hover}.png",
                            if mode == Mode::Dark { "dark" } else { "light" },
                            if look == IndicatorLook::RocketChat {
                                "rocketchat"
                            } else {
                                "rustket"
                            },
                        );
                        crate::tree_probe::shoot_in(
                            view(),
                            width,
                            height,
                            &dir,
                            &name,
                            mode,
                            cursor,
                        );
                    }
                });
            }
        }
    }
}
