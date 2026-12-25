//! The `video_conf` block of a `videoconf` message (docs/teams-videoconf.md
//! §7.7, `VideoConferenceBlock.tsx`). Anyone can forge the message and its
//! blocks, so only the call id is taken from it; everything shown comes from
//! `video-conference.info` (the workspace's [`VideoConfStore`]).
//!
//! [`VideoConfStore`]: rustket_core::videoconf::VideoConfStore

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::i18n::t;
use iced::widget::{column, container, row, space};
use iced::{Alignment, Element, Length};
use rocketchat::ServerUrl;
use rocketchat::models::{Message, VideoConference};
use rustket_core::Workspace;
use rustket_core::room_list::Avatar;
use rustket_core::videoconf::{
    CallAgain, CallCard, CallState, FACES, InfoState, call_again, call_id,
};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION, font_semibold};
use rustket_ui::widget::{
    AvatarShape, avatar, icon_button_with, primary_button, secondary_button, text,
};

use super::CallAction;
use crate::images::Images;
use crate::room::render::{RenderCtx, RenderMsg};

/// Part of a row's `lazy` key: changes when the call's info changes or a
/// face of it arrives.
pub fn key(ws: &Workspace, images: &Images, server: &ServerUrl, msg: &Message) -> u64 {
    let Some(id) = call_id(msg) else {
        return 0;
    };
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    ws.videoconf().version(id).hash(&mut h);
    if let Some(InfoState::Loaded(v)) = ws.videoconf().state(id) {
        for u in CallCard::of(v).faces {
            let face = Avatar::User {
                username: u.username,
            };
            images
                .state(&Images::avatar_url(server, &face))
                .hash(&mut h);
        }
    }
    h.finish()
}

/// Names listed in the call information before "+N joined".
pub const INFO_NAMES: usize = 20;

/// The call information's participants line: the first [`INFO_NAMES`]
/// joined members by name, then how many more joined; `None` without any.
pub fn participants_line(v: &VideoConference) -> Option<String> {
    let mut names = v
        .joined_users()
        .filter_map(|u| u.name.as_deref().or(u.username.as_deref()));
    let shown: Vec<&str> = names.by_ref().take(INFO_NAMES).collect();
    if shown.is_empty() {
        return None;
    }
    let mut line = shown.join(", ");
    let more = names.count();
    if more > 0 {
        line.push_str(", ");
        line.push_str(&t!("videoconf.joined_more", count = more));
    }
    Some(line)
}

fn joined_text(n: usize) -> String {
    let n = n as u64;
    let form = crate::room::render::plural(n);
    t!(format!("videoconf.joined_{form}"), count = n).into_owned()
}

fn faces(call: &CallCard, rc: &RenderCtx<'_>) -> Element<'static, RenderMsg> {
    let mut r = row![].spacing(SPACE_1 / 2.0).align_y(Alignment::Center);
    for u in &call.faces {
        let src = rc.images.avatar(
            rc.server_id,
            rc.server,
            &Avatar::User {
                username: u.username.clone(),
            },
            &u.name,
        );
        r = r.push(avatar(src, 20.0, AvatarShape::Rounded));
    }
    if call.joined > 0 {
        r = r.push(space().width(SPACE_1));
        let label = if call.joined > FACES {
            t!("videoconf.joined_more", count = call.joined - FACES).into_owned()
        } else {
            joined_text(call.joined)
        };
        r = r.push(text(label).size(TEXT_CAPTION).style(style::text_secondary));
    }
    r.into()
}

fn card(
    title: String,
    glyph: Icon,
    header_actions: Vec<Element<'static, RenderMsg>>,
    footer: Option<Element<'static, RenderMsg>>,
) -> Element<'static, RenderMsg> {
    let mut head = row![
        icon::sized(glyph, 16.0).style(style::text_secondary),
        text(title)
            .size(TEXT_BODY)
            .font(font_semibold())
            .width(Length::Fill),
    ]
    .spacing(SPACE_2)
    .align_y(Alignment::Center);
    for a in header_actions {
        head = head.push(a);
    }
    let mut col = column![head].spacing(SPACE_2);
    if let Some(f) = footer {
        col = col.push(f);
    }
    container(col)
        .padding(SPACE_3)
        .max_width(420.0)
        .width(Length::Fill)
        .style(style::container_card)
        .into()
}

/// The block of `msg`, or `None` when it has no `video_conf` block.
pub fn view(msg: &Message, rc: &RenderCtx<'_>) -> Option<Element<'static, RenderMsg>> {
    let call_id = call_id(msg)?.to_owned();
    let store = rc.workspace.videoconf();
    let state = store.state(&call_id).cloned();
    if !matches!(&state, Some(InfoState::Loaded(v)) if v.is_ended()) {
        // Unknown: fetched right after this frame.
        if store.want(&call_id) {
            crate::images::VIEW_MISSES.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    Some(match state {
        None | Some(InfoState::Loading) => card(
            t!("videoconf.loading").into_owned(),
            Icon::Video,
            Vec::new(),
            None,
        ),
        Some(InfoState::Failed) => card(
            t!("videoconf.unavailable").into_owned(),
            Icon::VideoOff,
            Vec::new(),
            None,
        ),
        Some(InfoState::Loaded(v)) => loaded(&v, &call_id, msg, rc),
    })
}

fn loaded(
    v: &VideoConference,
    call_id: &str,
    msg: &Message,
    rc: &RenderCtx<'_>,
) -> Element<'static, RenderMsg> {
    let interactive = rc.interactive;
    let act = |a: CallAction| interactive.then_some(RenderMsg::Call(a));
    let mut actions: Vec<Element<'static, RenderMsg>> = vec![icon_button_with(
        Icon::Info,
        act(CallAction::Info(call_id.to_owned())),
        t!("videoconf.info").into_owned(),
        false,
        24.0,
    )];
    if let Some(d) = v.discussion_rid.clone().filter(|d| !d.is_empty()) {
        actions.push(icon_button_with(
            Icon::MessagesSquare,
            interactive.then_some(RenderMsg::OpenRoom(d)),
            t!("videoconf.discussion").into_owned(),
            false,
            24.0,
        ));
    }
    let call = CallCard::of(v);
    match call.state {
        CallState::Calling => card(
            t!("videoconf.calling").into_owned(),
            Icon::Phone,
            actions,
            Some(
                text(t!("videoconf.waiting").into_owned())
                    .size(TEXT_CAPTION)
                    .style(style::text_secondary)
                    .into(),
            ),
        ),
        CallState::Ongoing => {
            let footer = row![
                primary_button(
                    t!("videoconf.join").into_owned(),
                    act(CallAction::Join(call_id.to_owned()))
                )
                .icon(Icon::Video),
                faces(&call, rc),
            ]
            .spacing(SPACE_3)
            .align_y(Alignment::Center);
            card(
                t!("videoconf.ongoing").into_owned(),
                Icon::Video,
                actions,
                Some(footer.into()),
            )
        }
        CallState::Ended {
            not_answered,
            direct,
        } => {
            let mut footer = row![].spacing(SPACE_3).align_y(Alignment::Center);
            if let Some(again) = call_again(rc.workspace, &msg.rid, &call) {
                let label = match again {
                    CallAgain::Again => t!("videoconf.call_again"),
                    CallAgain::Back => t!("videoconf.call_back"),
                };
                footer = footer.push(
                    secondary_button(
                        label.into_owned(),
                        act(CallAction::CallBack(msg.rid.clone())),
                    )
                    .icon(Icon::Phone),
                );
            }
            if not_answered {
                footer = footer.push(
                    text(t!("videoconf.not_answered").into_owned())
                        .size(TEXT_CAPTION)
                        .style(style::text_secondary),
                );
            } else if !direct {
                footer = footer.push(faces(&call, rc));
            }
            card(
                t!("videoconf.ended").into_owned(),
                Icon::PhoneOff,
                actions,
                Some(footer.into()),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// The call information lists 20 joined names, then counts the other
    /// joined members it does not show (members that did not join count
    /// for neither).
    #[test]
    fn info_participants_line_is_capped() {
        let user = |i: usize, joined: bool| rocketchat::models::VideoConfUser {
            id: format!("u{i}"),
            username: Some(format!("user{i}")),
            name: Some(format!("Name {i}")),
            joined: Some(joined),
            ..Default::default()
        };
        let mut v = VideoConference {
            users: (0..30).map(|i| user(i, true)).collect(),
            ..Default::default()
        };
        v.users.insert(5, user(99, false));
        let names: Vec<String> = (0..20).map(|i| format!("Name {i}")).collect();
        let more = t!("videoconf.joined_more", count = 10);
        assert_eq!(
            participants_line(&v).unwrap(),
            format!("{}, {more}", names.join(", "))
        );
        v.users.truncate(3);
        assert_eq!(participants_line(&v).unwrap(), "Name 0, Name 1, Name 2");
        v.users.clear();
        assert_eq!(participants_line(&v), None);
    }
}
