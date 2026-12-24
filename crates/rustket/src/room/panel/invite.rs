//! Add users to the room (`users.autocomplete` → `channels.invite` /
//! `groups.invite`) and the room's invite link (`findOrCreateInvite`).

use crate::i18n::t;
use iced::widget::{button, column, container, pick_list, row, scrollable, text_input};
use iced::{Alignment, Element, Length, Task};
use rocketchat::models::UserSummary;
use rustket_core::permissions;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, font_medium, font_semibold,
};
use rustket_ui::widget::{
    arrow_keys, ellipsis, icon_button, primary_button, secondary_button, shown_label, text,
};

use super::api::{self, Invite as InviteLink};
use super::common;
use super::{Kind, debounce};
use crate::error::Res;
use crate::room::{Action, Effect, UpdateCtx, ViewCtx};

#[derive(Debug, Clone)]
pub enum Msg {
    Query(String),
    Search(u64),
    Results(u64, Res<Vec<UserSummary>>),
    Pick(UserSummary),
    /// Up/Down in the search field.
    Move(i32),
    /// Enter: pick the highlighted result, or add the chosen users when
    /// nothing is typed.
    Submit,
    Unpick(String),
    Add,
    Added(Res<()>),
    Days(u64),
    MaxUses(u64),
    CreateLink,
    Link(Res<InviteLink>),
    Copy,
}

pub struct Invite {
    query: String,
    query_seq: u64,
    results: Vec<UserSummary>,
    /// `query_seq` the results belong to (older: outdated).
    results_seq: u64,
    /// Highlighted entry of [`Invite::visible`].
    sel: usize,
    searching: bool,
    selected: Vec<UserSummary>,
    adding: bool,
    link: Option<InviteLink>,
    link_busy: bool,
    link_error: Option<String>,
    /// Link settings (`0`: never expires / no use limit).
    days: u64,
    max_uses: u64,
}

impl Default for Invite {
    fn default() -> Self {
        Self {
            query: String::new(),
            query_seq: 0,
            results: Vec::new(),
            results_seq: 0,
            sel: 0,
            searching: false,
            selected: Vec::new(),
            adding: false,
            link: None,
            link_busy: false,
            link_error: None,
            days: api::INVITE_DAYS,
            max_uses: api::INVITE_MAX_USES,
        }
    }
}

/// A pick list entry: value plus its label.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Choice {
    value: u64,
    label: String,
}

impl std::fmt::Display for Choice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&shown_label(&self.label))
    }
}

fn days_choice(d: u64) -> Choice {
    Choice {
        value: d,
        label: if d == 0 {
            t!("room_panel.link_never").into_owned()
        } else {
            t!("room_panel.link_days", count = d).into_owned()
        },
    }
}

fn uses_choice(n: u64) -> Choice {
    Choice {
        value: n,
        label: if n == 0 {
            t!("room_panel.link_no_limit").into_owned()
        } else {
            n.to_string()
        },
    }
}

/// The web's caption under the link (expiry and uses left).
pub fn link_caption(l: &InviteLink, expires: impl Fn(rocketchat::RcDate) -> String) -> String {
    match (l.expires, l.uses_left()) {
        (Some(e), Some(n)) => {
            t!(
                format!(
                    "room_panel.link_expires_or_uses_{}",
                    crate::room::render::plural(n)
                ),
                time = expires(e),
                count = n
            )
        }
        (Some(e), None) => t!("room_panel.link_expires", time = expires(e)),
        (None, Some(n)) => t!(
            format!(
                "room_panel.link_uses_left_{}",
                crate::room::render::plural(n)
            ),
            count = n
        ),
        (None, None) => t!("room_panel.link_never_expires"),
    }
    .into_owned()
}

impl Invite {
    pub fn activate(&mut self, _ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        Action::none()
    }

    /// Selection after picking `u` (no duplicates).
    fn pick(&mut self, u: UserSummary) {
        if !self.selected.iter().any(|s| s.id == u.id) {
            self.selected.push(u);
        }
    }

    /// Results that can still be picked (not me, not already chosen).
    fn visible<'s>(&'s self, me: &'s str) -> impl Iterator<Item = &'s UserSummary> + 's {
        self.results
            .iter()
            .filter(move |u| u.id != me && !self.selected.iter().any(|s| s.id == u.id))
    }

    fn move_selection(&mut self, d: i32, me: &str) {
        let n = self.visible(me).count();
        if n > 0 {
            self.sel = (self.sel as i64 + i64::from(d)).clamp(0, n as i64 - 1) as usize;
        }
    }

    /// What Enter does: `Some(Pick)`, `Some(Add)` or nothing (e.g. results
    /// still for an older query).
    fn submit(&self, me: &str) -> Option<Msg> {
        if self.query.trim().is_empty() {
            return (!self.selected.is_empty()).then_some(Msg::Add);
        }
        if self.results_seq != self.query_seq {
            return None;
        }
        let mut visible = self.visible(me);
        let first = visible.next()?;
        let picked = if self.sel == 0 {
            first
        } else {
            visible.nth(self.sel - 1).unwrap_or(first)
        };
        Some(Msg::Pick(picked.clone()))
    }

    pub fn update(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        match msg {
            Msg::Query(q) => {
                self.query = q;
                self.query_seq += 1;
                if self.query.trim().is_empty() {
                    self.results.clear();
                    self.searching = false;
                    return Action::none();
                }
                Action::task(debounce(Msg::Search(self.query_seq)))
            }
            Msg::Search(seq) if seq == self.query_seq => {
                self.searching = true;
                let q = self.query.trim().to_owned();
                Action::task(ctx.rest_task(
                    move |rest| async move { rest.users_autocomplete(&q).await },
                    move |r| Msg::Results(seq, r),
                ))
            }
            Msg::Search(_) => Action::none(),
            Msg::Results(seq, r) => {
                if seq == self.query_seq {
                    self.searching = false;
                    self.results_seq = seq;
                    self.sel = 0;
                    match r {
                        Ok(list) => self.results = list,
                        Err(e) => {
                            self.results.clear();
                            tracing::debug!(error = %e, "users.autocomplete failed");
                        }
                    }
                }
                Action::none()
            }
            Msg::Pick(u) => {
                self.pick(u);
                self.query.clear();
                self.query_seq += 1;
                self.results.clear();
                self.sel = 0;
                Action::none()
            }
            Msg::Move(d) => {
                let me = ctx.workspace.user_id().unwrap_or_default().to_owned();
                self.move_selection(d, &me);
                Action::none()
            }
            Msg::Submit => {
                let me = ctx.workspace.user_id().unwrap_or_default().to_owned();
                match self.submit(&me) {
                    Some(m) => self.update(m, ctx),
                    None => Action::none(),
                }
            }
            Msg::Unpick(id) => {
                self.selected.retain(|u| u.id != id);
                Action::none()
            }
            Msg::Add => {
                if self.adding || self.selected.is_empty() {
                    return Action::none();
                }
                let Some(t) = ctx.workspace.room(ctx.rid).map(|e| e.room_type()) else {
                    return Action::none();
                };
                self.adding = true;
                let names: Vec<String> = self
                    .selected
                    .iter()
                    .filter_map(|u| u.username.clone())
                    .collect();
                let rid = ctx.rid.to_owned();
                Action::task(ctx.rest_task(
                    move |rest| api::invite_users(rest, t, rid, names),
                    Msg::Added,
                ))
            }
            Msg::Added(r) => {
                self.adding = false;
                match r {
                    Ok(()) => {
                        self.selected.clear();
                        Action::effect(common::ok_toast(t!("room_panel.users_added").into_owned()))
                            .with(Effect::OpenPanel(Kind::Members))
                    }
                    Err(e) => Action::effect(common::error_toast(&t!("room_panel.add_users"), &e)),
                }
            }
            Msg::CreateLink => {
                if self.link_busy {
                    return Action::none();
                }
                self.link_busy = true;
                self.link_error = None;
                let rid = ctx.rid.to_owned();
                Action::task(ctx.rest_task(
                    {
                        let (days, uses) = (self.days, self.max_uses);
                        move |rest| api::find_or_create_invite(rest, rid, days, uses)
                    },
                    Msg::Link,
                ))
            }
            Msg::Days(d) => {
                if d != self.days && !self.link_busy {
                    self.days = d;
                    self.link = None;
                }
                Action::none()
            }
            Msg::MaxUses(n) => {
                if n != self.max_uses && !self.link_busy {
                    self.max_uses = n;
                    self.link = None;
                }
                Action::none()
            }
            Msg::Link(r) => {
                self.link_busy = false;
                match r {
                    Ok(l) => self.link = Some(l),
                    Err(e) => self.link_error = Some(common::failure_text(&e)),
                }
                Action::none()
            }
            Msg::Copy => match &self.link {
                Some(l) => Action::task(iced::clipboard::write::<Msg>(l.url.clone()))
                    .with(common::ok_toast(t!("room_panel.link_copied").into_owned())),
                None => Action::task(Task::none()),
            },
        }
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let ws = ctx.workspace;
        let use_real = common::use_real_names(ctx);
        let mut col = column![].spacing(SPACE_3).padding(SPACE_4);
        if permissions::can_add_users(ws, ctx.rid) {
            col = col.push(
                text(t!("room_panel.choose_users").into_owned())
                    .size(TEXT_CAPTION)
                    .font(font_semibold())
                    .style(style::text_hint),
            );
            col = col.push(arrow_keys(
                common::search_field_submit(
                    &self.query,
                    t!("room_panel.search_users").into_owned(),
                    Msg::Query,
                    Some(Msg::Submit),
                ),
                Msg::Move,
            ));
            if !self.selected.is_empty() {
                let mut chips = row![].spacing(SPACE_1);
                for u in &self.selected {
                    let username = u.username.clone().unwrap_or_default();
                    chips = chips.push(
                        button(
                            row![
                                common::user_avatar(ctx, &username, &username, 18.0),
                                text(username.clone()).size(TEXT_CAPTION),
                                icon::sized(Icon::X, 12.0),
                            ]
                            .spacing(SPACE_1)
                            .align_y(Alignment::Center),
                        )
                        .padding([2, 6])
                        .style(style::button_secondary)
                        .on_press(Msg::Unpick(u.id.clone())),
                    );
                }
                col = col.push(chips.wrap());
            }
            if self.searching {
                col = col.push(common::loading());
            }
            let mut results = column![].spacing(0);
            let me = ws.user_id().unwrap_or_default();
            for (i, u) in self.visible(me).enumerate() {
                let username = u.username.clone().unwrap_or_default();
                let name = common::user_display(ws, use_real, &username, u.name.as_deref());
                results = results.push(
                    button(
                        row![
                            common::user_avatar(ctx, &username, &name, 28.0),
                            column![
                                ellipsis(name).size(TEXT_BODY).font(font_medium()),
                                ellipsis(format!("@{username}")).size(TEXT_CAPTION).style(
                                    |t: &iced::Theme| Some(rustket_ui::tokens(t).text_secondary)
                                ),
                            ]
                            .width(Length::Fill),
                        ]
                        .spacing(SPACE_3)
                        .align_y(Alignment::Center),
                    )
                    .width(Length::Fill)
                    .padding([SPACE_1, SPACE_2])
                    .style(style::button_list_item(i == self.sel))
                    .on_press(Msg::Pick(u.clone())),
                );
            }
            col = col.push(results);
            col = col.push(
                primary_button(
                    t!("room_panel.add_users").into_owned(),
                    (!self.selected.is_empty()).then_some(Msg::Add),
                )
                .icon(Icon::UserPlus)
                .loading(self.adding)
                .width(Length::Fill),
            );
        }
        if permissions::can_create_invite_links(ws, ctx.rid) {
            col = col.push(iced::widget::space().height(SPACE_2));
            col = col.push(
                text(t!("room_panel.invite_link").into_owned())
                    .size(TEXT_CAPTION)
                    .font(font_semibold())
                    .style(style::text_hint),
            );
            let picker =
                |label: String, options: Vec<Choice>, selected: Choice, on: fn(u64) -> Msg| {
                    common::field(
                        label,
                        pick_list(options, Some(selected), move |c: Choice| on(c.value))
                            .text_size(TEXT_BODY)
                            .width(Length::Fill)
                            .style(style::pick_list)
                            .menu_style(style::menu),
                    )
                };
            col = col.push(
                row![
                    picker(
                        t!("room_panel.link_expiration").into_owned(),
                        api::INVITE_DAYS_OPTIONS.map(days_choice).to_vec(),
                        days_choice(self.days),
                        Msg::Days,
                    ),
                    picker(
                        t!("room_panel.link_max_uses").into_owned(),
                        api::INVITE_MAX_USES_OPTIONS.map(uses_choice).to_vec(),
                        uses_choice(self.max_uses),
                        Msg::MaxUses,
                    ),
                ]
                .spacing(SPACE_3),
            );
            match &self.link {
                Some(l) => {
                    col = col.push(
                        row![
                            text_input("", &shown_label(&l.url))
                                .size(TEXT_BODY)
                                .padding([7, 10])
                                .style(style::text_input),
                            icon_button(Icon::Copy, Some(Msg::Copy), t!("room_panel.copy")),
                        ]
                        .spacing(SPACE_2)
                        .align_y(Alignment::Center),
                    );
                    col = col.push(
                        text(link_caption(l, |e| common::date_time_label(e, ctx)))
                            .size(TEXT_CAPTION)
                            .style(style::text_hint),
                    );
                }
                None => {
                    col = col.push(
                        secondary_button(
                            t!("room_panel.create_link").into_owned(),
                            Some(Msg::CreateLink),
                        )
                        .icon(Icon::Link)
                        .loading(self.link_busy)
                        .width(Length::Fill),
                    );
                }
            }
            if let Some(e) = &self.link_error {
                col = col.push(text(e.clone()).size(TEXT_CAPTION).style(style::text_danger));
            }
        }
        if !permissions::can_add_users(ws, ctx.rid)
            && !permissions::can_create_invite_links(ws, ctx.rid)
        {
            return common::empty(Icon::Lock, t!("room_panel.err_not_allowed").into_owned());
        }
        scrollable(container(col).width(Length::Fill))
            .height(Length::Fill)
            .style(style::scrollable)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_defaults_and_caption() {
        let i = Invite::default();
        assert_eq!((i.days, i.max_uses), (1, 0));
        let l = InviteLink {
            max_uses: 10,
            uses: 3,
            ..Default::default()
        };
        assert_eq!(l.uses_left(), Some(7));
        assert!(link_caption(&l, |_| String::new()).contains('7'));
        let never = InviteLink::default();
        assert_eq!(
            link_caption(&never, |_| String::new()),
            t!("room_panel.link_never_expires")
        );
    }

    #[test]
    fn pick_dedups() {
        let mut i = Invite::default();
        let u = UserSummary {
            id: "u".into(),
            username: Some("bob".into()),
            ..Default::default()
        };
        i.pick(u.clone());
        i.pick(u);
        assert_eq!(i.selected.len(), 1);
    }

    /// Up/Down highlight a result, Enter picks it; outdated results (typed
    /// on before they arrived) are not picked; Enter with nothing typed adds.
    #[test]
    fn keyboard_picking() {
        let user = |id: &str| UserSummary {
            id: id.into(),
            username: Some(id.into()),
            ..Default::default()
        };
        let mut i = Invite {
            query: "b".into(),
            query_seq: 1,
            results: vec![user("me"), user("bob"), user("bea"), user("bill")],
            results_seq: 1,
            ..Default::default()
        };
        assert!(matches!(i.submit("me"), Some(Msg::Pick(u)) if u.id == "bob"));
        i.move_selection(1, "me");
        i.move_selection(5, "me");
        assert_eq!(i.sel, 2);
        i.move_selection(-1, "me");
        assert!(matches!(i.submit("me"), Some(Msg::Pick(u)) if u.id == "bea"));
        i.query = "bil".into();
        i.query_seq = 2;
        assert!(i.submit("me").is_none(), "results are for \"b\"");
        i.query.clear();
        assert!(i.submit("me").is_none(), "nobody chosen yet");
        i.pick(user("bill"));
        assert!(matches!(i.submit("me"), Some(Msg::Add)));
    }
}
