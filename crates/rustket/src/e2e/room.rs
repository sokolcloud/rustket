//! Room-level E2E UI: the header key icon, the room menu entries with their
//! enable/disable/reset dialogs (§7.9), the room body states shown instead
//! of the timeline (§10) and the composer notices (§7.6).

use crate::i18n::t;
use iced::widget::{button, column, container, row, scrollable, tooltip};
use iced::{Alignment, Element, Length};
use rustket_core::Workspace;
use rustket_core::e2e::memory::Why;
use rustket_core::e2e::{AccountE2eState, E2eManagerError};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_SMALL, TEXT_SUBTITLE, font_semibold,
};
use rustket_ui::widget::{
    BannerKind, MenuEntry, MenuItem, danger_button, dialog, empty_state_with, focus_ring,
    ghost_button, primary_button, secondary_button, settle, text,
};

use super::RoomRequest;
use super::outgoing::{self, Mode, SearchBlock};
use crate::room::{Action, Effect, UpdateCtx, ViewCtx};

use rustket_core::e2e::room_menu::{self, ResetRefusal};

/// The room dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialog {
    Enable,
    Disable,
    Reset,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Open(Dialog),
    Confirm,
    Cancel,
    Done(Dialog, Result<(), String>),
    /// The account modal (room body buttons).
    OpenAccountModal,
}

/// E2E state of one open room (kept by the header).
#[derive(Debug, Default)]
pub struct RoomE2e {
    pub dialog: Option<Dialog>,
    busy: bool,
}

fn encrypted(ws: &Workspace, rid: &str) -> bool {
    ws.room(rid).is_some_and(|e| e.is_encrypted())
}

/// The key icon of the header (`E2E_Enable && room.encrypted`).
pub fn header_icon<'a, M: 'a>(ws: &Workspace, rid: &str) -> Option<Element<'a, M>> {
    if !outgoing::settings(ws).enabled || !encrypted(ws, rid) {
        return None;
    }
    Some(
        tooltip(
            icon::sized(Icon::KeyRound, 14.0).style(style::text_success),
            container(text(t!("e2e.encrypted_room")).size(TEXT_SMALL))
                .padding([SPACE_1, SPACE_2])
                .style(style::container_popover),
            tooltip::Position::Bottom,
        )
        .into(),
    )
}

/// The room menu shows the encryption toggle (web `useE2EERoomAction`).
pub fn can_toggle(ws: &Workspace, rid: &str) -> bool {
    room_menu::can_toggle(ws, rid)
}

/// A room key reset is offered (web `canResetRoomKey`; the permission is
/// required in DMs too, §11.18).
pub fn can_reset(ws: &Workspace, rid: &str) -> bool {
    room_menu::can_reset(ws, rid)
}

/// Room menu entries (a separator first when there are any).
pub fn menu_entries(ws: &Workspace, rid: &str) -> Vec<MenuEntry<Msg>> {
    let mut v = Vec::new();
    if can_toggle(ws, rid) {
        let on = encrypted(ws, rid);
        let item = if on {
            MenuItem::new(
                t!("e2e.disable_room").into_owned(),
                Msg::Open(Dialog::Disable),
            )
            .icon(Icon::LockOpen)
        } else {
            MenuItem::new(
                t!("e2e.enable_room").into_owned(),
                Msg::Open(Dialog::Enable),
            )
            .icon(Icon::KeyRound)
        };
        v.push(item.disabled(room_menu::federated(ws, rid)).into());
    }
    if can_reset(ws, rid) {
        v.push(
            MenuItem::new(
                t!("e2e.reset_room_key").into_owned(),
                Msg::Open(Dialog::Reset),
            )
            .icon(Icon::RefreshCw)
            .danger(true)
            .into(),
        );
    }
    if !v.is_empty() {
        v.insert(0, MenuEntry::Separator);
    }
    v
}

/// [`menu_entries`] with the messages wrapped by `f`.
pub fn menu_entries_with<M>(ws: &Workspace, rid: &str, f: fn(Msg) -> M) -> Vec<MenuEntry<M>> {
    menu_entries(ws, rid)
        .into_iter()
        .map(|e| match e {
            MenuEntry::Item(i) => MenuEntry::Item(MenuItem {
                icon: i.icon,
                label: i.label,
                hint: i.hint,
                detail: i.detail,
                danger: i.danger,
                disabled: i.disabled,
                checked: i.checked,
                swatch: i.swatch,
                dot: i.dot,
                badge: i.badge,
                on_select: f(i.on_select),
            }),
            MenuEntry::Header(h) => MenuEntry::Header(h),
            MenuEntry::Separator => MenuEntry::Separator,
        })
        .collect()
}

fn error_text(e: &E2eManagerError) -> String {
    match ResetRefusal::of(e) {
        Some(ResetRefusal::NoKey) => t!("e2e.reset_no_key").into_owned(),
        Some(ResetRefusal::NotReady) => t!("e2e.reset_not_ready").into_owned(),
        None => super::error_text(e),
    }
}

/// The server accepted dialog `d` for the room: what the person switched is
/// known before the room says so.
fn switched(ws: &mut Workspace, rid: &str, d: Dialog) {
    match d {
        Dialog::Enable => ws.switched_room_on(rid),
        Dialog::Disable => ws.switched_room_off(rid),
        Dialog::Reset => {}
    }
}

/// [`Msg::Done`] of a room whose view is gone.
pub fn orphan_result(m: &Msg, rid: &str, ws: &mut Workspace) {
    if let Msg::Done(d, Ok(())) = m {
        switched(ws, rid, *d);
    }
}

impl RoomE2e {
    pub fn update(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        match msg {
            Msg::Open(d) => {
                self.dialog = Some(d);
                self.busy = false;
                Action::none()
            }
            Msg::Cancel => {
                if !self.busy {
                    self.dialog = None;
                }
                Action::none()
            }
            Msg::Confirm => {
                let (Some(d), false) = (self.dialog, self.busy) else {
                    return Action::none();
                };
                let Some(mgr) = ctx.workspace.e2e().cloned() else {
                    self.dialog = None;
                    return Action::effect(toast(BannerKind::Error, t!("e2e.not_running")));
                };
                self.busy = true;
                let rid = ctx.rid.to_owned();
                let task = match d {
                    Dialog::Enable | Dialog::Disable => {
                        let on = d == Dialog::Enable;
                        iced::Task::perform(
                            async move { mgr.toggle_room(&rid, on).await },
                            move |r| Msg::Done(d, r.map_err(|e| error_text(&e))),
                        )
                    }
                    Dialog::Reset => iced::Task::perform(
                        async move { mgr.reset_room_key(&rid).await },
                        move |r| Msg::Done(d, r.map_err(|e| error_text(&e))),
                    ),
                };
                Action::task(task)
            }
            Msg::Done(d, r) => {
                self.busy = false;
                self.dialog = None;
                match r {
                    Ok(()) => {
                        super::shown::keys_changed();
                        switched(ctx.workspace, ctx.rid, d);
                        let key = match d {
                            Dialog::Enable => "e2e.enabled_for_room",
                            Dialog::Disable => "e2e.disabled_for_room",
                            Dialog::Reset => "e2e.room_key_reset",
                        };
                        Action::effect(toast(BannerKind::Success, t!(key)))
                    }
                    Err(e) => Action::effect(Effect::Toast(
                        BannerKind::Error,
                        t!("e2e.room_action_failed").into_owned(),
                        e,
                    )),
                }
            }
            Msg::OpenAccountModal => Action::effect(Effect::E2e(RoomRequest::OpenModal)),
        }
    }

    /// The open dialog (drawn over the room) and the message that closes it.
    pub fn overlay<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<(Element<'a, Msg>, Msg)> {
        let d = self.dialog?;
        let busy = self.busy;
        let (title, body, confirm): (String, Element<'a, Msg>, Element<'a, Msg>) = match d {
            Dialog::Enable => (
                t!("e2e.enable_room").into_owned(),
                text(t!("e2e.enable_room_body")).size(TEXT_BODY).into(),
                primary_button(
                    t!("e2e.enable_room_confirm"),
                    (!busy).then_some(Msg::Confirm),
                )
                .loading(busy)
                .into(),
            ),
            Dialog::Disable => {
                let mut c =
                    column![text(t!("e2e.disable_room_body")).size(TEXT_BODY)].spacing(SPACE_3);
                if can_reset(ctx.workspace, ctx.rid) {
                    c = c.push(
                        column![
                            text(t!("e2e.disable_room_reset_hint"))
                                .size(TEXT_SMALL)
                                .style(style::text_secondary),
                            row![
                                ghost_button(
                                    t!("e2e.reset_room_key"),
                                    (!busy).then_some(Msg::Open(Dialog::Reset)),
                                )
                                .icon(Icon::RefreshCw),
                            ],
                        ]
                        .spacing(SPACE_1),
                    );
                }
                (
                    t!("e2e.disable_room").into_owned(),
                    c.into(),
                    danger_button(
                        t!("e2e.disable_room_confirm"),
                        (!busy).then_some(Msg::Confirm),
                    )
                    .loading(busy)
                    .into(),
                )
            }
            Dialog::Reset => (
                t!("e2e.reset_room_key").into_owned(),
                text(t!("e2e.reset_room_key_body")).size(TEXT_BODY).into(),
                danger_button(
                    t!("e2e.reset_room_key_confirm"),
                    (!busy).then_some(Msg::Confirm),
                )
                .loading(busy)
                .into(),
            ),
        };
        let el = dialog(
            title,
            body,
            vec![
                secondary_button(t!("e2e.cancel"), (!busy).then_some(Msg::Cancel)).into(),
                confirm,
            ],
            (!busy).then_some(Msg::Cancel),
        );
        Some((el, Msg::Cancel))
    }
}

fn toast(kind: BannerKind, title: impl Into<String>) -> Effect {
    Effect::Toast(kind, title.into(), String::new())
}

/// What replaces the room body (§10): only for encrypted rooms on a server
/// with E2E on that does not allow unencrypted messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyState {
    SavePassword,
    EnterPassword,
    WaitingKeys,
}

/// The core's decision (`rustket_core::e2e::status::body_state`).
pub fn body_state(ws: &Workspace, rid: &str) -> Option<BodyState> {
    use rustket_core::e2e::status::{self, BodyState as Core};
    Some(match status::body_state(ws, rid)? {
        Core::SavePassword => BodyState::SavePassword,
        Core::EnterPassword => BodyState::EnterPassword,
        Core::WaitingKeys => BodyState::WaitingKeys,
    })
}

/// The room body replacement, if any.
pub fn body<'a>(ctx: &ViewCtx<'a>, room_name: String) -> Option<Element<'a, Msg>> {
    let state = body_state(ctx.workspace, ctx.rid)?;
    let (ic, title, subtitle, action) = match state {
        BodyState::SavePassword => (
            Icon::KeyRound,
            t!("e2e.body_encrypted_title", room = room_name).into_owned(),
            t!("e2e.body_save_password").into_owned(),
            Some(t!("e2e.banner_save_password_action").into_owned()),
        ),
        BodyState::EnterPassword => (
            Icon::KeyRound,
            t!("e2e.body_encrypted_title", room = room_name).into_owned(),
            t!("e2e.body_enter_password").into_owned(),
            Some(t!("e2e.banner_enter_password_action").into_owned()),
        ),
        BodyState::WaitingKeys => (
            Icon::Clock,
            t!("e2e.body_waiting_title").into_owned(),
            t!("e2e.body_waiting", room = room_name).into_owned(),
            None,
        ),
    };
    let mut c = column![
        icon::sized(ic, 48.0).style(style::text_hint),
        text(title).size(TEXT_SUBTITLE).font(font_semibold()),
        text(subtitle)
            .size(TEXT_BODY)
            .style(style::text_secondary)
            .align_x(iced::alignment::Horizontal::Center),
    ]
    .spacing(SPACE_2)
    .align_x(Alignment::Center)
    .max_width(420);
    if let Some(label) = action {
        c = c.push(primary_button(label, Some(Msg::OpenAccountModal)));
    }
    Some(container(c).center(Length::Fill).padding(SPACE_3).into())
}

/// The composer notice replacing the editor while sending is blocked
/// (encrypted room without its key, unencrypted messages not allowed). In a
/// room that was encrypted it is the question before readable text, with one
/// button (`agree`); the composer shows its text above it meanwhile. `seen`:
/// [`crate::room::ViewCtx::uncovered`].
pub fn composer_block<'a, M: Clone + 'a>(
    ws: &Workspace,
    rid: &str,
    seen: u64,
    agree: impl Fn(Why) -> M,
) -> Option<Element<'a, M>> {
    if !matches!(outgoing::mode(ws, rid), Mode::Blocked) {
        return None;
    }
    if let Some(why) = outgoing::open_question(ws, rid) {
        let help = outgoing::ask_help(ws, why);
        return Some(ask_in(
            why,
            help,
            agree(why),
            (rid, seen),
            &rust_i18n::locale(),
        ));
    }
    let key = match ws.e2e().map(|m| m.account_state()) {
        _ if !outgoing::settings_loaded(ws) => "e2e.composer_settings_unknown",
        _ if !outgoing::room_known(ws, rid) => "e2e.composer_room_unknown",
        Some(AccountE2eState::EnterPassword { .. }) => "e2e.composer_locked",
        Some(s) if s.is_ready() => "e2e.composer_waiting",
        _ => "e2e.composer_unavailable",
    };
    Some(notice(Icon::Lock, t!(key).into_owned()))
}

/// The question `why` of room `rid` with its button, in the language `locale`;
/// `help`: the key of the sentence that names another way.
/// It takes the toolbar's place, so the button waits before it can be pressed.
pub(crate) fn ask_in<'a, M: Clone + 'a>(
    why: Why,
    help: Option<&'static str>,
    agree: M,
    (rid, seen): (&str, u64),
    locale: &str,
) -> Element<'a, M> {
    let label = t!("e2e.ask_agree", locale = locale).into_owned();
    let agree = agree_button(label, agree, (rid, why, seen));
    column![
        notice(Icon::LockOpen, outgoing::ask_with_help(why, help, locale)),
        container(agree).padding([0.0, SPACE_3]),
    ]
    .spacing(SPACE_1)
    .into()
}

/// The button of a question before readable text goes out. It stands where
/// something else was, so it waits before it can be pressed (`key`:
/// [`settle`]).
fn agree_button<'a, M: Clone + 'a>(
    label: String,
    agree: M,
    key: impl std::hash::Hash,
) -> Element<'a, M> {
    // Wraps in a narrow composer, unlike `secondary_button`.
    let b = button(
        text(label)
            .size(TEXT_SMALL)
            .font(font_semibold())
            .wrapping(text::Wrapping::WordOrGlyph),
    )
    .padding([SPACE_1, SPACE_3])
    .style(style::button_secondary)
    .on_press(agree.clone());
    settle(focus_ring(b, Some(agree)), key)
}

/// A hint above the editor: messages go out unencrypted (§7.6).
pub fn composer_hint<'a, M: 'a>(ws: &Workspace, rid: &str) -> Option<Element<'a, M>> {
    matches!(outgoing::mode(ws, rid), Mode::Unencrypted)
        .then(|| notice(Icon::LockOpen, t!("e2e.composer_unencrypted").into_owned()))
}

/// Shown while the text starts with `/` in a room where slash commands do
/// not run (§2.1; the web lists them disabled as "Unavailable in encrypted
/// channels").
pub fn slash_hint<'a, M: 'a>(ws: &Workspace, rid: &str, slash: bool) -> Option<Element<'a, M>> {
    if !slash || !outgoing::slash_commands_blocked(ws, rid) {
        return None;
    }
    Some(notice(Icon::Lock, t!("e2e.slash_unavailable").into_owned()))
}

/// What a room's list would ask the server to search.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Searched {
    /// The texts of messages.
    Texts,
    /// The names of files.
    FileNames,
}

/// Whether the question that keeps a room from being searched stands nowhere
/// else: where the person may not write (a live chat on hold or closed too),
/// the composer does not ask it.
fn asked_here(ctx: &ViewCtx<'_>, why: SearchBlock) -> bool {
    use crate::omnichannel::room as live_chat;
    use rustket_core::omnichannel::room::ComposerState;
    let (ws, rid) = (ctx.workspace, ctx.rid);
    let no_composer = || {
        let omni = live_chat::omni_of(ctx.server_id);
        live_chat::state_of(ws, &omni, rid).is_some_and(|st| st != ComposerState::Normal)
    };
    why == SearchBlock::Asks
        && (rustket_core::permissions::post_block(ws, rid).is_some() || no_composer())
}

/// Why a room is not searched on the server, in place of the search field
/// (docs/e2e.md §7.6.1).
fn search_text(ctx: &ViewCtx<'_>, why: SearchBlock, what: Searched) -> String {
    match (why, what) {
        (SearchBlock::Encrypted, Searched::Texts) => t!("e2e.search_encrypted"),
        (SearchBlock::Encrypted, Searched::FileNames) => t!("e2e.search_encrypted_files"),
        (SearchBlock::Asks, _) if asked_here(ctx, why) => t!("e2e.search_asks_here"),
        (SearchBlock::Asks, _) => t!("e2e.search_asks"),
        (SearchBlock::Unknown, _) => t!("e2e.search_unknown"),
    }
    .into_owned()
}

/// The button that answers the question where nothing else does.
fn search_agree<'a, M: Clone + 'a>(
    ctx: &ViewCtx<'_>,
    why: SearchBlock,
    agree: M,
) -> Option<Element<'a, M>> {
    asked_here(ctx, why).then(|| {
        let label = t!("e2e.search_allow").into_owned();
        agree_button(label, agree, (ctx.rid, "search", ctx.uncovered))
    })
}

/// Why the messages of a room are not searched, in place of the results.
/// `agree`: the person agreed to readable text ([`Why::RoomOff`]).
pub fn search_off<'a, M: Clone + 'a>(
    ctx: &ViewCtx<'_>,
    why: SearchBlock,
    agree: M,
) -> Element<'a, M> {
    let title = match why {
        SearchBlock::Encrypted => t!("e2e.search_hint"),
        SearchBlock::Asks | SearchBlock::Unknown => t!("e2e.search_not_yet"),
    };
    empty_state_with(
        Icon::Lock,
        title,
        search_text(ctx, why, Searched::Texts),
        search_agree(ctx, why, agree),
    )
}

/// The same above a list that stays, in place of its search field.
pub fn search_note<'a, M: Clone + 'a>(
    ctx: &ViewCtx<'_>,
    why: SearchBlock,
    what: Searched,
    agree: M,
) -> Element<'a, M> {
    let note = notice(Icon::Lock, search_text(ctx, why, what));
    let agree = search_agree(ctx, why, agree).map(|b| container(b).padding([0.0, SPACE_3]));
    // In a low window the button is scrolled to.
    scrollable(column![note].push(agree).spacing(SPACE_1))
        .style(style::scrollable)
        .into()
}

fn notice<'a, M: 'a>(ic: Icon, label: String) -> Element<'a, M> {
    container(
        row![
            icon::sized(ic, 14.0).style(style::text_secondary),
            text(label)
                .size(TEXT_SMALL)
                .style(style::text_secondary)
                .width(Length::Fill)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center),
    )
    .padding([SPACE_2, SPACE_3])
    .width(Length::Fill)
    .into()
}

/// Whether `m` is an end-to-end encrypted message.
pub fn is_encrypted_message(m: &rocketchat::models::Message) -> bool {
    rustket_core::e2e::outgoing::is_encrypted_message(m)
}

/// Whether an edit of `m` would save over what the client never received
/// whole (design §3.5 "Actions"; the rule is the core's
/// `permissions::bound_edit_refusal`).
pub fn too_long_to_edit(m: &rocketchat::models::Message) -> bool {
    rustket_core::e2e::outgoing::too_long_to_edit(m)
}

/// Whether `m` can be edited: never when the gate shortened it
/// ([`too_long_to_edit`]); an encrypted message only when it is shown
/// decrypted and the room key is ready; a plaintext message in an encrypted
/// room only where unencrypted messages are allowed (it cannot be turned
/// into an encrypted one); the core's [`rustket_core::actions::check_edit`].
/// The error is the text for a toast.
pub fn check_edit(ws: &Workspace, m: &rocketchat::models::Message) -> Result<(), String> {
    use rustket_core::actions::EditBlock;
    rustket_core::actions::check_edit(ws, m, super::shown::is_decrypted(m)).map_err(|b| match b {
        EditBlock::Bound(r) => t!(r.i18n_key()).into_owned(),
        EditBlock::Unreadable => t!("e2e.edit_unreadable").into_owned(),
        EditBlock::Unavailable => t!("e2e.edit_unavailable").into_owned(),
        EditBlock::PlaintextRefused | EditBlock::Blocked => {
            outgoing::edit_block_text(ws, &m.rid, b)
        }
    })
}

/// Message actions not offered for encrypted messages (§10: copy link and,
/// like the web, forward, reply in direct message and selecting for
/// forward), and edits/quotes of messages
/// that are not shown decrypted (a stub whose `content` the gate removed
/// counts as not decrypted): the core's
/// [`rustket_core::actions::encryption_keeps`].
pub fn filter_actions(
    ws: &Workspace,
    m: &rocketchat::models::Message,
    acts: &mut Vec<crate::room::timeline::Act>,
) {
    let keeps = rustket_core::actions::encryption_keeps(ws, m, super::shown::is_decrypted(m));
    acts.retain(|a| keeps((*a).into()));
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::{Permission, Room, RoomType, Setting, Subscription};
    use rustket_core::e2e::room_menu::TOGGLE_PERMISSION;
    use rustket_core::workspace::Change;

    fn ws(t: RoomType, encrypted: bool, perms: bool) -> Workspace {
        let mut w = Workspace::new();
        w.apply_setting(
            Change::Updated,
            Setting {
                id: "E2E_Enable".into(),
                value: serde_json::json!(true),
                ..Default::default()
            },
        );
        w.apply_room(
            Change::Inserted,
            Room {
                id: "r".into(),
                t,
                encrypted: Some(encrypted),
                ..Default::default()
            },
        );
        w.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "r".into(),
                t,
                roles: Some(vec!["owner".into()]),
                ..Default::default()
            },
        );
        if perms {
            for p in ["edit-room", TOGGLE_PERMISSION] {
                w.apply_permission(
                    Change::Inserted,
                    Permission {
                        id: p.into(),
                        roles: vec!["owner".into()],
                        ..Default::default()
                    },
                );
            }
        }
        w
    }

    /// The server accepted the switch: from that moment nothing readable goes
    /// out unasked, also when the room itself says it later, or when the room
    /// was left before the answer came.
    #[test]
    fn an_accepted_switch_counts_before_the_room_says_so() {
        use rustket_core::e2e::outgoing::blocked;
        let done = |d, ok: bool| Msg::Done(d, if ok { Ok(()) } else { Err("no".into()) });
        let ask = rustket_core::e2e::outgoing::Blocked::Ask(Why::RoomOff);
        for open in [true, false] {
            let mut w = ws(RoomType::Private, false, true);
            let settle = |w: &mut Workspace, m: Msg| {
                if open {
                    let sid = rustket_core::ServerId("s".into());
                    let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
                    let images = crate::images::Images::new(None);
                    let prefs = rustket_core::config::UiPrefs::default();
                    let _ = RoomE2e::default().update(
                        m,
                        &mut UpdateCtx {
                            server_id: &sid,
                            server: &url,
                            rid: "r",
                            workspace: w,
                            session: None,
                            images: &images,
                            prefs: &prefs,
                        },
                    );
                } else {
                    let sid = rustket_core::ServerId("s".into());
                    let m = crate::room::Message::Header(crate::room::header::Message::E2e(m));
                    let _ = crate::room::orphan_result(m, &sid, "r", w);
                }
            };
            settle(&mut w, done(Dialog::Enable, false));
            settle(&mut w, done(Dialog::Reset, true));
            assert!(matches!(outgoing::mode(&w, "r"), Mode::Plain), "{open}");
            settle(&mut w, done(Dialog::Enable, true));
            assert!(matches!(outgoing::mode(&w, "r"), Mode::Blocked), "{open}");
            assert_eq!(blocked(&w, "r"), ask);
            settle(&mut w, done(Dialog::Disable, true));
            assert!(matches!(outgoing::mode(&w, "r"), Mode::Plain), "{open}");
        }
    }

    /// Like the web: encrypted messages cannot be forwarded (nor selected
    /// for it); plaintext ones in the same room can.
    #[test]
    fn encrypted_messages_are_not_forwarded() {
        use crate::room::timeline::Act;
        let w = ws(RoomType::Private, true, false);
        let e2e = rocketchat::models::Message {
            id: "m".into(),
            rid: "r".into(),
            t: Some("e2e".into()),
            ..Default::default()
        };
        let mut acts = vec![Act::CopyLink, Act::Forward, Act::Select, Act::React];
        filter_actions(&w, &e2e, &mut acts);
        assert_eq!(acts, [Act::React]);
        let plain = rocketchat::models::Message { t: None, ..e2e };
        let mut acts = vec![Act::Forward, Act::Select];
        filter_actions(&w, &plain, &mut acts);
        assert_eq!(acts, [Act::Forward, Act::Select]);
    }

    #[test]
    fn toggle_gating_follows_the_web() {
        // Encrypted private room, owner with the permissions.
        assert!(can_toggle(&ws(RoomType::Private, true, true), "r"));
        // Not encrypted and the account is not ready: hidden.
        assert!(!can_toggle(&ws(RoomType::Private, false, true), "r"));
        // Without permissions in a group: hidden; DMs need none.
        assert!(!can_toggle(&ws(RoomType::Private, true, false), "r"));
        assert!(can_toggle(&ws(RoomType::Direct, true, false), "r"));
        // Public channels cannot be encrypted.
        assert!(!can_toggle(&ws(RoomType::Channel, true, true), "r"));
        // No reset without a running manager.
        assert!(!can_reset(&ws(RoomType::Private, true, true), "r"));
        let entries = menu_entries(&ws(RoomType::Private, true, true), "r");
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn body_and_composer_states_without_manager() {
        let w = ws(RoomType::Private, true, true);
        assert_eq!(body_state(&w, "r"), None);
        assert!(composer_block(&w, "r", 0, |_| ()).is_some());
        assert!(composer_hint::<()>(&w, "r").is_none());
        assert!(header_icon::<()>(&w, "r").is_some());
        assert!(header_icon::<()>(&ws(RoomType::Private, false, true), "r").is_none());
    }
}
