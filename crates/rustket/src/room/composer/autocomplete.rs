//! Autocomplete popup above the composer: `@` users (and the account's
//! mention groups), `#` rooms, `:` emoji and `/` commands. Matching is local (room members, rooms of the workspace,
//! emoji tables, cached commands); server results are merged in as they
//! arrive and stale ones are dropped by sequence number.

use crate::i18n::t;
use iced::widget::{button, column, container, row, scrollable};
use iced::{Alignment, Element, Length};
use rocketchat::models::RoomType;
pub use rustket_core::compose::suggest::{
    GROUP_PREVIEW, Item, MAX_ITEMS, group_footer, match_commands, match_emoji, match_rooms,
    match_users, remote_rooms, remote_users, wants_remote,
};
use rustket_core::compose::suggest::{is_command_text_key, merge_items};
use rustket_core::emoji::ResolvedEmoji;
use rustket_core::room_list::Avatar;
use rustket_ui::theme::{SPACE_1, SPACE_2, TEXT_CAPTION, TEXT_SMALL};
use rustket_ui::widget::{AvatarShape, avatar, ellipsis, emoji_text, give_way, text};
use rustket_ui::{Icon, icon, style};

use super::text::{Trigger, TriggerKind};
use crate::room::ViewCtx;

/// The open popup.
#[derive(Debug, Clone)]
pub struct Popup {
    pub trigger: Trigger,
    pub items: Vec<Item>,
    pub selected: usize,
    /// Sequence of the server query this popup waits for.
    pub seq: u64,
    /// Items from the server for `trigger.query`, merged after local ones.
    pub remote: Vec<Item>,
}

impl Popup {
    pub fn new(trigger: Trigger, seq: u64) -> Self {
        Self {
            trigger,
            items: Vec::new(),
            selected: 0,
            seq,
            remote: Vec::new(),
        }
    }

    pub fn move_selection(&mut self, delta: i32) {
        let n = self.items.len();
        if n == 0 {
            return;
        }
        let cur = self.selected as i64 + i64::from(delta);
        self.selected = cur.rem_euclid(n as i64) as usize;
    }

    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    /// Replaces the items with `local` followed by the remote ones not
    /// already listed, keeping the selection on the same entry if possible.
    pub fn set_items(&mut self, local: Vec<Item>) {
        let keep = self.current().map(Item::identity);
        let items = merge_items(local, &self.remote);
        self.selected = keep
            .and_then(|k| items.iter().position(|i| i.identity() == k))
            .unwrap_or(0);
        self.items = items;
    }
}

/// Command descriptions/params are mostly i18n keys of the server
/// (`Slash_Gimme_Description`, `your_message_optional`): known keys are
/// translated (`room_composer.cmd.<key>`), unknown keys are hidden, prose
/// is shown as is.
fn command_text(s: &str) -> Option<String> {
    let key = format!("room_composer.cmd.{s}");
    let translated = crate::i18n::tr_dyn(&key, "");
    if !translated.is_empty() {
        return Some(translated);
    }
    (!is_command_text_key(s)).then(|| s.to_owned())
}

pub fn view<'a, M: Clone + 'a>(
    popup: &'a Popup,
    ctx: &ViewCtx<'a>,
    on_select: impl Fn(usize) -> M,
) -> Element<'a, M> {
    let title = match popup.trigger.kind {
        TriggerKind::User => t!("room_composer.ac.people"),
        TriggerKind::Room => t!("room_composer.ac.rooms"),
        TriggerKind::Emoji => t!("room_composer.ac.emoji"),
        TriggerKind::Command => t!("room_composer.ac.commands"),
        TriggerKind::Canned => t!("omnichannel.canned"),
    };
    let mut list = column![
        container(text(title).size(TEXT_CAPTION).style(style::text_secondary))
            .padding([SPACE_1, SPACE_2])
    ]
    .spacing(0);
    if popup.items.is_empty() {
        list = list.push(
            container(
                text(t!("room_composer.ac.no_results"))
                    .size(TEXT_SMALL)
                    .style(style::text_hint),
            )
            .padding([SPACE_1, SPACE_2]),
        );
    }
    for (i, item) in popup.items.iter().enumerate() {
        let content = item_view(item, ctx);
        list = list.push(
            button(content)
                .width(Length::Fill)
                .padding([SPACE_1, SPACE_2])
                .style(style::button_list_item(i == popup.selected))
                .on_press(on_select(i)),
        );
    }
    container(
        scrollable(list.padding(SPACE_1))
            .height(Length::Shrink)
            .style(style::scrollable),
    )
    .width(Length::Fixed(420.0))
    .max_height(360.0)
    .style(style::container_popover)
    .into()
}

fn item_view<'a, M: 'a>(item: &'a Item, ctx: &ViewCtx<'a>) -> Element<'a, M> {
    match item {
        Item::User {
            username,
            name,
            status,
        } => {
            let label = name.as_deref().unwrap_or(username);
            let src = ctx.images.avatar(
                ctx.server_id,
                ctx.server,
                &Avatar::User {
                    username: username.clone(),
                },
                label,
            );
            row![
                avatar(src, 24.0, AvatarShape::Rounded)
                    .presence(Some(crate::workspace::sidebar::presence(*status))),
                // The display name gives way; the login, which is inserted,
                // keeps its width and is cut only when it alone is too wide.
                give_way(
                    ellipsis(label).size(TEXT_SMALL).width(Length::Shrink),
                    ellipsis(format!("@{username}"))
                        .size(TEXT_CAPTION)
                        .width(Length::Shrink)
                        .style(|t: &iced::Theme| Some(rustket_ui::tokens(t).text_secondary)),
                )
                .spacing(SPACE_2),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .into()
        }
        Item::Special(s) => {
            let hint = if *s == "all" {
                t!("room_composer.ac.all_hint")
            } else {
                t!("room_composer.ac.here_hint")
            };
            row![
                container(icon(Icon::Users).size(16.0)).center_x(24.0),
                text(format!("@{s}")).size(TEXT_SMALL),
                text(hint).size(TEXT_CAPTION).style(style::text_secondary),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .into()
        }
        Item::Room { name, t } => row![
            container(
                icon(if *t == RoomType::Private {
                    Icon::Lock
                } else {
                    Icon::Hash
                })
                .size(16.0)
            )
            .center_x(24.0),
            text(name.as_str()).size(TEXT_SMALL),
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center)
        .into(),
        Item::Emoji {
            key,
            matched: _,
            emoji,
        } => row![
            container(emoji_glyph(emoji, ctx, 20.0)).center_x(24.0),
            text(key.as_str()).size(TEXT_SMALL),
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center)
        .into(),
        Item::Command {
            command,
            params,
            description,
        } => {
            let mut head = row![text(format!("/{command}")).size(TEXT_SMALL)]
                .spacing(SPACE_2)
                .align_y(Alignment::Center);
            if let Some(p) = params.as_deref().and_then(command_text) {
                head = head.push(text(p).size(TEXT_CAPTION).style(style::text_hint));
            }
            let mut col = column![head].spacing(0);
            if let Some(d) = description.as_deref().and_then(command_text) {
                col = col.push(text(d).size(TEXT_CAPTION).style(style::text_secondary));
            }
            col.into()
        }
        Item::Canned { shortcut, text } => crate::omnichannel::canned::item_view(shortcut, text),
        Item::Group { name, members } => {
            let n = members.len() as u64;
            let mut names: Vec<&str> = members
                .iter()
                .take(GROUP_PREVIEW)
                .map(String::as_str)
                .collect();
            if members.len() > GROUP_PREVIEW {
                names.push("…");
            }
            let caption = t!(
                format!(
                    "mention_groups.ac_members_{}",
                    crate::room::render::plural(n)
                ),
                count = n,
                names = names.join(", ")
            );
            row![
                container(icon(Icon::Users).size(16.0)).center_x(24.0),
                text(format!("@{name}")).size(TEXT_SMALL),
                text(caption)
                    .size(TEXT_CAPTION)
                    .style(style::text_secondary),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .into()
        }
        Item::ManageGroups { create } => {
            let label = if *create {
                t!("mention_groups.ac_create")
            } else {
                t!("mention_groups.ac_manage")
            };
            row![
                container(icon(Icon::Settings).size(16.0)).center_x(24.0),
                text(label).size(TEXT_SMALL).style(style::text_secondary),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .into()
        }
    }
}

/// A Unicode emoji glyph or a custom emoji image (placeholder until loaded).
pub fn emoji_glyph<'a, M: 'a>(
    emoji: &ResolvedEmoji,
    ctx: &ViewCtx<'a>,
    size: f32,
) -> Element<'a, M> {
    emoji_glyph_with(emoji, ctx.server_id, ctx.server, ctx.images, size)
}

pub fn emoji_glyph_with<'a, M: 'a>(
    emoji: &ResolvedEmoji,
    server_id: &rustket_core::ServerId,
    server: &rocketchat::ServerUrl,
    images: &crate::images::Images,
    size: f32,
) -> Element<'a, M> {
    match emoji {
        ResolvedEmoji::Unicode(u) => emoji_text(*u, size).into(),
        custom => {
            let handle = custom
                .custom_url(server)
                .and_then(|url| images.get(server_id, &url))
                .map(|l| l.handle.clone());
            match handle {
                Some(h) => iced::widget::image(h)
                    .width(Length::Fixed(size))
                    .height(Length::Fixed(size))
                    .into(),
                None => container(text(""))
                    .width(Length::Fixed(size))
                    .height(Length::Fixed(size))
                    .into(),
            }
        }
    }
}

#[cfg(test)]
pub(crate) use tests::overflow_shot;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use rocketchat::models::{SlashCommand, UserStatus};
    use rustket_core::Workspace;

    #[test]
    fn remote_items_merge_without_duplicates() {
        let trigger = super::super::text::trigger_at("@a", 2).unwrap();
        let mut p = Popup::new(trigger, 1);
        p.set_items(vec![Item::Special("all")]);
        p.move_selection(1);
        assert_eq!(p.selected, 0, "single item wraps to itself");
        p.remote = vec![
            Item::User {
                username: "ann".into(),
                name: None,
                status: UserStatus::Online,
            },
            Item::Special("all"),
        ];
        p.set_items(vec![Item::Special("all")]);
        assert_eq!(p.items.len(), 2);
        p.move_selection(1);
        assert_eq!(p.current().unwrap().replacement(), "@ann");
        // Selection follows the entry when the list changes.
        p.set_items(vec![]);
        assert_eq!(p.current().unwrap().replacement(), "@ann");
        p.move_selection(-1);
        assert_eq!(p.current().unwrap().replacement(), "@all");
    }

    #[test]
    fn the_groups_entry_stays_last() {
        let trigger = super::super::text::trigger_at("@a", 2).unwrap();
        let mut p = Popup::new(trigger, 1);
        p.remote = (0..20)
            .map(|i| Item::User {
                username: format!("u{i}"),
                name: None,
                status: UserStatus::Online,
            })
            .collect();
        p.set_items(vec![
            Item::Group {
                name: "a1".into(),
                members: vec!["x".into()],
            },
            Item::ManageGroups { create: false },
        ]);
        assert_eq!(p.items.len(), MAX_ITEMS);
        assert!(matches!(p.items.last(), Some(Item::ManageGroups { .. })));
        assert_eq!(p.items[0].replacement(), "@a1");
    }

    #[test]
    fn commands_by_prefix() {
        let cmds = vec![
            SlashCommand {
                command: "leave".into(),
                ..Default::default()
            },
            SlashCommand {
                command: "lennyface".into(),
                description: Some("Slash_LennyFace_Description".into()),
                ..Default::default()
            },
            SlashCommand {
                command: "invite".into(),
                ..Default::default()
            },
        ];
        let ws = Workspace::new();
        let items = match_commands(&ws, "r", &cmds, "le");
        let names: Vec<String> = items.iter().map(Item::replacement).collect();
        assert_eq!(names, ["/leave", "/lennyface"]);
        rust_i18n::set_locale("en");
        assert_eq!(
            command_text("Slash_Shrug_Description").as_deref(),
            Some("Displays ¯\\_(ツ)_/¯ after your message")
        );
        assert_eq!(
            command_text("your_message_optional").as_deref(),
            Some("your message (optional)")
        );
        assert_eq!(command_text("Some_Unknown_Key"), None);
        assert_eq!(command_text("#channel"), Some("#channel".into()));
        assert_eq!(command_text("Invite a user"), Some("Invite a user".into()));
    }

    struct ViewFx {
        sid: rustket_core::ServerId,
        url: rocketchat::ServerUrl,
        ws: Workspace,
        images: crate::images::Images,
        prefs: rustket_core::config::UiPrefs,
    }

    impl ViewFx {
        fn new() -> Self {
            Self {
                sid: rustket_core::ServerId("s".into()),
                url: rocketchat::ServerUrl::parse("http://localhost:3000").unwrap(),
                ws: Workspace::new(),
                images: crate::images::Images::new(None),
                prefs: rustket_core::config::UiPrefs::default(),
            }
        }

        fn ctx(&self) -> ViewCtx<'_> {
            ViewCtx {
                server_id: &self.sid,
                server: &self.url,
                rid: "R1",
                workspace: &self.ws,
                images: &self.images,
                prefs: &self.prefs,
                connected: true,
                panel: None,
                uncovered: 0,
                now: std::time::Instant::now(),
            }
        }
    }

    fn user(username: &str, name: &str) -> Item {
        Item::User {
            username: username.to_owned(),
            name: Some(name.to_owned()),
            status: UserStatus::Online,
        }
    }

    // A long `@username` or display name ran out of the 420 px popup.
    #[test]
    fn user_item_stays_in_the_popup() {
        let fx = ViewFx::new();
        let ctx = fx.ctx();
        let login = |o: &crate::tree_probe::Overflow| {
            crate::tree_probe::bounds_at(&o.node, &[1, 1]).map(|b| b.width)
        };
        for (name, c) in crate::tree_probe::long_contents() {
            for width in [396.0, 386.0] {
                let ordinary = user("m.shalenko", "Mikhail Shalenko");
                let long_name = user("m.shalenko", &c);
                let long_login = user(&c, "Mikhail Shalenko");
                for item in [&long_name, &long_login] {
                    let o = crate::tree_probe::overflow(item_view::<()>(item, &ctx), width, 200.0);
                    assert!(
                        o.overdrawn.is_empty(),
                        "{name} at {width}: {:?}",
                        o.overdrawn
                    );
                    assert_eq!(o.ink_beyond, 0, "{name} at {width}");
                }
                let kept =
                    crate::tree_probe::overflow(item_view::<()>(&ordinary, &ctx), width, 200.0);
                let o =
                    crate::tree_probe::overflow(item_view::<()>(&long_name, &ctx), width, 200.0);
                let (a, b) = (login(&kept), login(&o));
                assert!(
                    a.is_some() && b.is_some_and(|b| (b - a.unwrap_or(0.0)).abs() < 0.5),
                    "{name} at {width}: the login lost its width: {b:?}, not {a:?}"
                );
            }
        }
    }

    /// `s14-ordinary.png` and `s14-long.png` for the overflow pictures.
    pub(crate) fn overflow_shot(dir: &std::path::Path) {
        let fx = ViewFx::new();
        let ctx = fx.ctx();
        let latin = crate::tree_probe::long_contents()[0].1.clone();
        for (file, item) in [
            ("s14-ordinary.png", user("m.shalenko", "Mikhail Shalenko")),
            ("s14-long.png", user(&latin, &latin)),
        ] {
            crate::tree_probe::shoot(item_view::<()>(&item, &ctx), 396.0, 34.0, dir, file);
        }
    }
}
