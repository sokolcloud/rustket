//! Users (docs/admin.md §4): the paged list with tabs, search and sort, the
//! details dialog with its actions, the create/edit form, and the last-owner
//! confirmation (`confirmRelinquish`).

use crate::i18n::t;
use iced::widget::{Column, button, checkbox, column, container, row};
use iced::{Alignment, Element, Task};
use rocketchat::models::Paginated;
use rocketchat::models::admin::{AdminUser, LastOwnerDetails, NewUser, UserUpdate, UsersFilter};
use rocketchat::rest::UserLookup;
use rustket_core::permissions::{ProfileEditLocks, has_permission, profile_locks_of};
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_SMALL, font_medium};
use rustket_ui::widget::{
    ChipKind, chip, danger_button, dialog, ghost_button, primary_button, secondary_button,
    shown_label, text,
};

use super::common::{
    Confirm, Cx, List, ListMsg, Step, card, col, date, err_text, field, form_dialog, input, kv,
    list_view, muted, search_bar, small, sortable, switch, table, title_row,
};
use super::guard::{Done, Op};
use super::{Message, V};
use crate::error::Res;
use crate::room::panel::common::{presence_of, status_label};
use rocketchat::models::UserStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    All,
    Pending,
    Active,
    Deactivated,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::All, Tab::Pending, Tab::Active, Tab::Deactivated];

    fn filter(self) -> UsersFilter {
        match self {
            Tab::All => UsersFilter::all(),
            Tab::Pending => UsersFilter::pending(),
            Tab::Active => UsersFilter::active(),
            Tab::Deactivated => UsersFilter::deactivated(),
        }
    }

    fn label(self) -> String {
        match self {
            Tab::All => t!("admin.users.all"),
            Tab::Pending => t!("admin.users.pending"),
            Tab::Active => t!("admin.users.active"),
            Tab::Deactivated => t!("admin.users.deactivated"),
        }
        .into_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum F {
    Name,
    Username,
    Email,
    StatusText,
    Bio,
    Nickname,
    Password,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    Verified,
    RandomPassword,
    RequirePasswordChange,
    JoinDefault,
    Welcome,
}

/// The person a question is about, as the admin saw them when asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    pub id: String,
    pub username: String,
    name: String,
}

/// Characters of a name a question shows.
const WHO_CHARS: usize = 80;

impl Who {
    pub fn of(u: &AdminUser) -> Self {
        Self {
            id: u.id.clone(),
            username: u.username.clone().unwrap_or_default(),
            name: u.name.clone().unwrap_or_default(),
        }
    }

    /// The username first: it is unique, the name is whatever its owner typed.
    fn label(&self) -> String {
        let cut = |s: &str| -> String {
            let s = shown_label(s);
            let mut it = s.chars();
            let head: String = it.by_ref().take(WHO_CHARS).collect();
            if it.next().is_some() {
                head + "…"
            } else {
                head
            }
        };
        match (self.username.trim(), self.name.trim()) {
            ("", "") => self.id.clone(),
            ("", name) => cut(name),
            (user, "") => format!("@{}", cut(user)),
            (user, name) => format!("@{} ({})", cut(user), cut(name)),
        }
    }

    /// `body` of a question about this person.
    fn asked(&self, body: &str) -> String {
        format!("{}\n\n{body}", self.label())
    }
}

#[derive(Debug, Clone)]
pub enum Msg {
    List(ListMsg),
    Loaded(u64, Res<Paginated<AdminUser>>),
    Tab(Tab),
    Pending(Res<Paginated<AdminUser>>),
    Smtp(Res<bool>),
    Open(String),
    /// users.info of `id`; `open` when the list row asked for it.
    Info(String, bool, Res<AdminUser>),
    CloseDialog,
    New,
    Edit,
    Field(F, String),
    Flag(Flag, bool),
    Role(String, bool),
    Save,
    Created(Res<AdminUser>),
    SetActive(Who, bool, bool),
    ActiveSet(Who, bool, Res<()>),
    Delete(Who),
    DeleteNow(Who, bool),
    Deleted(Who, Res<()>),
    /// Asks before [`Msg::ToggleAdmin`].
    AskAdmin(Who, bool),
    ToggleAdmin(Who, bool),
    AdminToggled(Res<()>),
    ResetTotp(Who),
    ResetE2e(Who),
    DoReset(Op),
    Welcome(String),
    WelcomeSent(Res<()>),
}

/// The create/edit form.
#[derive(Debug, Clone, Default)]
pub struct Form {
    pub user: Option<AdminUser>,
    pub name: String,
    pub username: String,
    pub email: String,
    pub verified: bool,
    pub status_text: String,
    pub bio: String,
    pub nickname: String,
    pub password: String,
    pub random_password: bool,
    pub require_password_change: bool,
    pub join_default: bool,
    pub welcome: bool,
    pub roles: Vec<String>,
    /// Texts the gate cut: shown, never sent back (`profile_locks_of`).
    pub locks: ProfileEditLocks,
    /// The gate cut the roles list: the server replaces a user's roles with
    /// what is sent, so the roles are shown, never toggled or sent.
    pub roles_locked: bool,
    pub busy: bool,
    pub error: Option<String>,
}

impl Form {
    pub fn new() -> Self {
        Self {
            roles: vec!["user".into()],
            join_default: true,
            verified: false,
            ..Self::default()
        }
    }

    pub fn edit(u: &AdminUser) -> Self {
        Self {
            name: u.name.clone().unwrap_or_default(),
            username: u.username.clone().unwrap_or_default(),
            email: u
                .primary_email()
                .map(|e| e.address.clone())
                .unwrap_or_default(),
            verified: u.primary_email().is_some_and(|e| e.verified),
            status_text: u.status_text.clone().unwrap_or_default(),
            bio: u.bio.clone().unwrap_or_default(),
            nickname: u.nickname.clone().unwrap_or_default(),
            require_password_change: u.require_password_change.unwrap_or(false),
            roles: u.roles.clone(),
            locks: profile_locks_of(&u.bounded.user),
            roles_locked: u.bounded.roles_cut,
            user: Some(u.clone()),
            ..Self::default()
        }
    }

    fn is_locked(&self, f: F) -> bool {
        let l = &self.locks;
        match f {
            F::Name => l.name,
            F::Username => l.username,
            F::StatusText => l.status_text,
            F::Bio => l.bio,
            F::Nickname => l.nickname,
            F::Email | F::Password => false,
        }
    }

    /// The gate dropped an e-mail entry of the user being edited: the shown
    /// address (if any) may not be the first one, which `verified` acts on.
    pub fn email_dropped(&self) -> bool {
        self.user.as_ref().is_some_and(|u| u.bounded.email_dropped)
    }

    /// The address the form started with (the user's shown one).
    fn email_kept(&self) -> bool {
        self.user.as_ref().is_some_and(|u| {
            let old = u.primary_email().map_or("", |e| e.address.as_str());
            self.email.trim() == old.trim()
        })
    }

    /// `verified` alone is never sent while an entry was dropped (`update`),
    /// so its switch works only once a new address is typed.
    fn verified_editable(&self) -> bool {
        !(self.email_dropped() && self.email_kept())
    }

    /// A fresh `users.info` for the user being edited: fields the admin has
    /// not touched take the new values, touched ones stay as typed, and the
    /// new snapshot becomes the baseline (stale fields never turn into
    /// changes, e.g. revoking a role granted meanwhile). A locked text keeps
    /// its value and its lock (its value is not the server's, so it must not
    /// become editable); a text the new record locks takes the new value.
    pub fn rebase(&mut self, u: AdminUser) {
        let Some(old) = self.user.as_ref().map(Self::edit) else {
            return;
        };
        let new = Self::edit(&u);
        let was = self.locks;
        macro_rules! take {
            ($($f:ident),*) => {
                $(if self.$f == old.$f {
                    self.$f = new.$f.clone();
                })*
            };
        }
        take!(email, verified, require_password_change);
        macro_rules! take_text {
            ($($f:ident),*) => {
                $(if !was.$f && (new.locks.$f || self.$f == old.$f) {
                    self.$f = new.$f.clone();
                }
                self.locks.$f = was.$f || new.locks.$f;)*
            };
        }
        take_text!(name, username, status_text, bio, nickname);
        self.locks.custom_fields = was.custom_fields || new.locks.custom_fields;
        let sorted = |r: &[String]| {
            let mut r = r.to_vec();
            r.sort();
            r
        };
        // As a locked text: cut roles stay shown and locked.
        if !self.roles_locked && (new.roles_locked || sorted(&self.roles) == sorted(&old.roles)) {
            self.roles = new.roles;
        }
        self.roles_locked |= new.roles_locked;
        self.user = Some(u);
    }

    pub fn validate(&self) -> Option<String> {
        // A locked field is never sent, so it needs no value here.
        let missing = |f: F, v: &str| !self.is_locked(f) && v.trim().is_empty();
        if missing(F::Name, &self.name) || missing(F::Username, &self.username) {
            return Some(t!("admin.users.required").into_owned());
        }
        // An edited user's address is checked only when changed (the gate
        // may have dropped one it could not show).
        if !self.email_kept() && !self.email.contains('@') {
            return Some(t!("admin.users.bad_email").into_owned());
        }
        if self.user.is_none() && !self.random_password && self.password.is_empty() {
            return Some(t!("admin.users.password_required").into_owned());
        }
        None
    }

    pub fn new_user(&self) -> NewUser {
        NewUser {
            email: self.email.trim().to_owned(),
            name: self.name.trim().to_owned(),
            username: self.username.trim().to_owned(),
            // Required by the schema even with a random password.
            password: if self.random_password {
                String::new()
            } else {
                self.password.clone()
            },
            verified: Some(self.verified),
            status_text: non_empty(&self.status_text),
            bio: non_empty(&self.bio),
            nickname: non_empty(&self.nickname),
            roles: Some(self.roles.clone()),
            join_default_channels: Some(self.join_default),
            require_password_change: Some(self.require_password_change),
            set_random_password: Some(self.random_password),
            send_welcome_email: Some(self.welcome),
            ..NewUser::default()
        }
    }

    /// Only the changed fields (an editor without `assign-admin-role` can then
    /// edit an admin's other fields). A locked text is never sent.
    pub fn update(&self) -> UserUpdate {
        let Some(u) = &self.user else {
            return UserUpdate::default();
        };
        let changed = |f: F, new: &str, old: Option<&str>| {
            (!self.is_locked(f) && new.trim() != old.unwrap_or("").trim())
                .then(|| new.trim().to_owned())
        };
        let old_email = u.primary_email();
        let mut up = UserUpdate {
            name: changed(F::Name, &self.name, u.name.as_deref()),
            username: changed(F::Username, &self.username, u.username.as_deref()),
            email: changed(F::Email, &self.email, old_email.map(|e| e.address.as_str())),
            status_text: changed(F::StatusText, &self.status_text, u.status_text.as_deref()),
            bio: changed(F::Bio, &self.bio, u.bio.as_deref()),
            nickname: changed(F::Nickname, &self.nickname, u.nickname.as_deref()),
            ..UserUpdate::default()
        };
        // A changed address is stored unverified unless `verified` is sent.
        // The server sets `verified` on the first address: with an entry
        // dropped that may be one the form does not show, so then only with
        // a typed address.
        let verified_changed = self.verified != old_email.is_some_and(|e| e.verified);
        if up.email.is_some() || (verified_changed && !self.email_dropped()) {
            up.verified = Some(self.verified);
        }
        if self.random_password {
            up.set_random_password = Some(true);
        } else if !self.password.is_empty() {
            up.password = Some(self.password.clone());
        }
        if self.require_password_change != u.require_password_change.unwrap_or(false) {
            up.require_password_change = Some(self.require_password_change);
        }
        let mut a = self.roles.clone();
        let mut b = u.roles.clone();
        a.sort();
        b.sort();
        if !self.roles_locked && a != b {
            up.roles = Some(self.roles.clone());
        }
        up
    }
}

/// Presence bullet plus translated status.
fn status_cell<'a>(s: Option<UserStatus>) -> Element<'a, Message> {
    let s = s.unwrap_or(UserStatus::Offline);
    row![
        rustket_ui::widget::presence_dot(presence_of(s), 8.0),
        muted(status_label(s))
    ]
    .spacing(SPACE_1)
    .align_y(iced::Alignment::Center)
    .into()
}

/// Room names the details card lists at most.
const ROOMS_SHOWN: usize = 12;

/// The user's rooms the details card does not name: all the server listed
/// (`total` when the gate cut the list, else the `kept` ones) less the
/// `shown` names, when there are any.
fn rooms_not_shown(total: Option<u64>, kept: usize, shown: usize) -> Option<u64> {
    let all = total.unwrap_or(u64::try_from(kept).unwrap_or(u64::MAX));
    all.checked_sub(u64::try_from(shown).unwrap_or(u64::MAX))
        .filter(|n| *n > 0)
}

fn non_empty(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

pub enum Dialog {
    Details(Box<AdminUser>),
    Form(Box<Form>),
}

pub struct State {
    pub tab: Tab,
    pub list: List<AdminUser>,
    pub pending_count: Option<u64>,
    pub smtp: bool,
    pub dialog: Option<Dialog>,
    /// User whose details were requested last.
    pub opening: Option<String>,
    pub busy: bool,
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    pub fn new() -> Self {
        Self {
            tab: Tab::All,
            list: List::new(Some(("name", true))),
            pending_count: None,
            smtp: true,
            dialog: None,
            opening: None,
            busy: false,
        }
    }

    pub fn load(&mut self, cx: &mut Cx<'_, '_>) -> Task<Message> {
        let pending = cx.ctx.rest_task(
            |r| async move {
                r.admin_users_list(
                    &UsersFilter::pending(),
                    &rocketchat::rest::admin::Page::new(0, 1),
                )
                .await
            },
            |r| Message::Users(Msg::Pending(r)),
        );
        let smtp = cx.ctx.rest_task(
            |r| async move { r.smtp_check().await },
            |r| Message::Users(Msg::Smtp(r)),
        );
        Task::batch([self.fetch(cx), pending, smtp])
    }

    fn fetch(&mut self, cx: &mut Cx<'_, '_>) -> Task<Message> {
        let req = self.list.begin();
        let mut filter = self.tab.filter();
        filter.search_term = self.list.search_term();
        let page = self.list.rest_page();
        cx.ctx.rest_task(
            move |r| async move { r.admin_users_list(&filter, &page).await },
            move |r| Message::Users(Msg::Loaded(req, r)),
        )
    }

    fn info(&self, cx: &mut Cx<'_, '_>, id: String, open: bool) -> Task<Message> {
        let id2 = id.clone();
        cx.ctx.rest_task(
            move |r| async move { r.admin_user_info(UserLookup::Id(&id)).await },
            move |r| Message::Users(Msg::Info(id2, open, r)),
        )
    }

    fn form(&mut self) -> Option<&mut Form> {
        match &mut self.dialog {
            Some(Dialog::Form(f)) => Some(f),
            _ => None,
        }
    }

    pub fn update(&mut self, m: Msg, cx: &mut Cx<'_, '_>) -> Task<Message> {
        match m {
            Msg::List(m) => match self.list.update(m) {
                Step::None => Task::none(),
                Step::Wait(t) => t.map(|m| Message::Users(Msg::List(m))),
                Step::Load => self.fetch(cx),
            },
            Msg::Loaded(req, r) => {
                if self.list.finish(req, r.map_err(|f| err_text(&f, cx.i18n))) {
                    return self.fetch(cx);
                }
                Task::none()
            }
            Msg::Tab(tab) => {
                self.tab = tab;
                // Pending users are sorted by `active`, the others by name (web).
                self.list.sort = Some(if tab == Tab::Pending {
                    ("active", true)
                } else {
                    ("name", true)
                });
                self.list.offset = 0;
                self.fetch(cx)
            }
            Msg::Pending(r) => {
                self.pending_count = r.ok().map(|p| p.total);
                Task::none()
            }
            Msg::Smtp(r) => {
                self.smtp = r.unwrap_or(true);
                Task::none()
            }
            Msg::Open(id) => {
                self.opening = Some(id.clone());
                self.info(cx, id, true)
            }
            Msg::Info(id, open, r) => {
                // Late answers must not land in another user's dialog or turn
                // a create form into an edit form.
                let current = self.open_id();
                let is_form = matches!(self.dialog, Some(Dialog::Form(_)));
                // Only the last clicked row opens, and only while it waits.
                let open = open && self.opening.as_deref() == Some(id.as_str());
                if open {
                    self.opening = None;
                }
                match r {
                    Ok(u) if current.as_deref() == Some(id.as_str()) => match &mut self.dialog {
                        Some(Dialog::Form(f)) => f.rebase(u),
                        _ => self.dialog = Some(Dialog::Details(Box::new(u))),
                    },
                    Ok(u) if open && !is_form => {
                        self.dialog = Some(Dialog::Details(Box::new(u)));
                    }
                    Ok(_) => {}
                    Err(f) if open || current.as_deref() == Some(id.as_str()) => cx.fail(&f),
                    Err(_) => {}
                }
                Task::none()
            }
            Msg::CloseDialog => {
                self.opening = None;
                self.dialog = None;
                Task::none()
            }
            Msg::New => {
                self.opening = None;
                self.dialog = Some(Dialog::Form(Box::new(Form::new())));
                Task::none()
            }
            Msg::Edit => {
                if let Some(Dialog::Details(u)) = &self.dialog {
                    self.dialog = Some(Dialog::Form(Box::new(Form::edit(u))));
                }
                Task::none()
            }
            Msg::Field(field, v) => {
                if let Some(f) = self.form().filter(|f| !f.is_locked(field)) {
                    f.error = None;
                    match field {
                        F::Name => f.name = v,
                        F::Username => f.username = v,
                        F::Email => f.email = v,
                        F::StatusText => f.status_text = v,
                        F::Bio => f.bio = v,
                        F::Nickname => f.nickname = v,
                        F::Password => f.password = v,
                    }
                }
                Task::none()
            }
            Msg::Flag(flag, v) => {
                if let Some(f) = self.form() {
                    match flag {
                        Flag::Verified if !f.verified_editable() => {}
                        Flag::Verified => f.verified = v,
                        Flag::RandomPassword => f.random_password = v,
                        Flag::RequirePasswordChange => f.require_password_change = v,
                        Flag::JoinDefault => f.join_default = v,
                        Flag::Welcome => f.welcome = v,
                    }
                }
                Task::none()
            }
            Msg::Role(role, on) => {
                if let Some(f) = self.form().filter(|f| !f.roles_locked) {
                    f.roles.retain(|r| *r != role);
                    if on {
                        f.roles.push(role);
                    }
                }
                Task::none()
            }
            Msg::Save => {
                let Some(f) = self.form() else {
                    return Task::none();
                };
                if let Some(e) = f.validate() {
                    f.error = Some(e);
                    return Task::none();
                }
                f.busy = true;
                match &f.user {
                    None => {
                        let nu = f.new_user();
                        cx.ctx.rest_task(
                            move |r| async move { r.admin_user_create(&nu).await },
                            |r| Message::Users(Msg::Created(r)),
                        )
                    }
                    Some(u) => {
                        let data = f.update();
                        if data.is_empty() {
                            self.dialog = None;
                            return Task::none();
                        }
                        cx.guarded(Op::UpdateUser {
                            id: u.id.clone(),
                            data: Box::new(data),
                            relinquish: false,
                        })
                    }
                }
            }
            Msg::Created(r) => {
                // A created user whose record the gate refused: the server
                // created it, so it reads as done (`error::acted`).
                // The form of this answer: another dialog may be open by now.
                let mut form = self.form().filter(|f| f.user.is_none() && f.busy);
                let asked = form.is_some();
                let r = match r {
                    Ok(u) => Ok(u.username),
                    Err(f) if matches!(f.error(), rocketchat::Error::Refused) => {
                        tracing::debug!("user created; its answer's record was refused");
                        Ok(form.as_ref().map(|f| f.username.trim().to_owned()))
                    }
                    Err(e) => Err(e),
                };
                match r {
                    Ok(username) => {
                        cx.ok(
                            t!("admin.users.created", name = username.unwrap_or_default())
                                .into_owned(),
                        );
                        if asked {
                            self.dialog = None;
                        }
                        return self.fetch(cx);
                    }
                    Err(e) => match form.as_mut() {
                        Some(f) => {
                            f.busy = false;
                            f.error = Some(err_text(&e, cx.i18n));
                        }
                        None => cx.fail(&e),
                    },
                }
                Task::none()
            }
            Msg::SetActive(who, active, relinquish) => {
                self.busy = true;
                let id = who.id.clone();
                cx.ctx.rest_task(
                    move |r| async move {
                        r.admin_set_active_status(&id, active, relinquish)
                            .await
                            .map(|_| ())
                    },
                    move |r| Message::Users(Msg::ActiveSet(who, active, r)),
                )
            }
            Msg::ActiveSet(who, active, r) => {
                self.busy = false;
                match r {
                    Ok(()) => {
                        cx.ok(if active {
                            t!("admin.users.activated").into_owned()
                        } else {
                            t!("admin.users.deactivated_done").into_owned()
                        });
                        let refresh = self.reopen(cx);
                        return Task::batch([self.fetch(cx), refresh]);
                    }
                    Err(f) => {
                        if let Some(d) = LastOwnerDetails::from_error(f.error()) {
                            cx.ask(last_owner(
                                d,
                                &who.clone(),
                                Message::Users(Msg::SetActive(who, active, true)),
                            ));
                        } else {
                            cx.fail(&f);
                        }
                    }
                }
                Task::none()
            }
            Msg::Delete(who) => {
                let erasure = cx
                    .ctx
                    .workspace
                    .settings()
                    .str("Message_ErasureType")
                    .unwrap_or("Delete")
                    .to_owned();
                let body = cx
                    .i18n
                    .t(&format!("Delete_User_Warning_{erasure}"))
                    .map(super::common::strip_tags)
                    .unwrap_or_else(|| t!("admin.users.delete_body").into_owned());
                cx.ask(Confirm::danger(
                    t!("admin.users.delete_title").into_owned(),
                    who.asked(&body),
                    Message::Users(Msg::DeleteNow(who, false)),
                ));
                Task::none()
            }
            Msg::DeleteNow(who, relinquish) => {
                self.busy = true;
                let id = who.id.clone();
                cx.ctx.rest_task(
                    move |r| async move { r.admin_user_delete(&id, relinquish).await.map(|_| ()) },
                    move |r| Message::Users(Msg::Deleted(who, r)),
                )
            }
            Msg::Deleted(who, r) => {
                self.busy = false;
                match r {
                    Ok(()) => {
                        cx.ok(t!("admin.users.deleted").into_owned());
                        if self.open_id().as_deref() == Some(who.id.as_str()) {
                            self.dialog = None;
                        }
                        return self.fetch(cx);
                    }
                    Err(f) => match LastOwnerDetails::from_error(f.error()) {
                        Some(d) => cx.ask(last_owner(
                            d,
                            &who.clone(),
                            Message::Users(Msg::DeleteNow(who, true)),
                        )),
                        None => cx.fail(&f),
                    },
                }
                Task::none()
            }
            Msg::AskAdmin(who, make) => {
                let (title, body) = if make {
                    (
                        t!("admin.users.make_admin"),
                        t!("admin.users.make_admin_body"),
                    )
                } else {
                    (
                        t!("admin.users.remove_admin"),
                        t!("admin.users.remove_admin_body"),
                    )
                };
                cx.ask(Confirm::ask(
                    title.clone().into_owned(),
                    who.asked(&body),
                    title.into_owned(),
                    Message::Users(Msg::ToggleAdmin(who, make)),
                ));
                Task::none()
            }
            Msg::ToggleAdmin(who, make) => cx.ctx.rest_task(
                move |r| async move {
                    let username = who.username;
                    if make {
                        r.roles_add_user("admin", &username, None).await.map(|_| ())
                    } else {
                        r.roles_remove_user("admin", &username, None)
                            .await
                            .map(|_| ())
                    }
                },
                |r| Message::Users(Msg::AdminToggled(r)),
            ),
            Msg::AdminToggled(r) => {
                if cx.check(&r) {
                    cx.ok(t!("admin.users.roles_updated").into_owned());
                    let refresh = self.reopen(cx);
                    return Task::batch([self.fetch(cx), refresh]);
                }
                Task::none()
            }
            Msg::ResetTotp(who) => {
                cx.ask(Confirm::ask(
                    t!("admin.users.reset_totp").into_owned(),
                    who.asked(&t!("admin.users.reset_totp_body")),
                    t!("admin.users.reset").into_owned(),
                    Message::Users(Msg::DoReset(Op::ResetTotp(who.id))),
                ));
                Task::none()
            }
            Msg::ResetE2e(who) => {
                cx.ask(Confirm::ask(
                    t!("admin.users.reset_e2e").into_owned(),
                    who.asked(&t!("admin.users.reset_e2e_body")),
                    t!("admin.users.reset").into_owned(),
                    Message::Users(Msg::DoReset(Op::ResetE2e(who.id))),
                ));
                Task::none()
            }
            Msg::DoReset(op) => cx.guarded(op),
            Msg::Welcome(email) => cx.ctx.rest_task(
                move |r| async move { r.admin_send_welcome_email(&email).await },
                |r| Message::Users(Msg::WelcomeSent(r)),
            ),
            Msg::WelcomeSent(r) => {
                if cx.check(&r) {
                    cx.ok(t!("admin.users.welcome_sent").into_owned());
                }
                Task::none()
            }
        }
    }

    fn open_id(&self) -> Option<String> {
        match &self.dialog {
            Some(Dialog::Details(u)) => Some(u.id.clone()),
            Some(Dialog::Form(f)) => f.user.as_ref().map(|u| u.id.clone()),
            None => None,
        }
    }

    fn reopen(&self, cx: &mut Cx<'_, '_>) -> Task<Message> {
        match self.open_id() {
            Some(id) => self.info(cx, id, false),
            None => Task::none(),
        }
    }

    pub fn on_guarded(&mut self, op: &Op, r: &Res<Done>, cx: &mut Cx<'_, '_>) -> Task<Message> {
        // The dialog of the user that was saved: another one may be open by now.
        let theirs = matches!(op, Op::UpdateUser { id, .. } if self.open_id().as_ref() == Some(id));
        match (op, r) {
            (Op::UpdateUser { .. }, Ok(Done::User(u))) => {
                cx.ok(t!("admin.users.saved").into_owned());
                if theirs {
                    self.dialog = Some(Dialog::Details(u.clone()));
                }
                self.fetch(cx)
            }
            // Saved, but the answer's record was refused (guard.rs): nothing
            // to show, so the dialog closes and the list reloads.
            (Op::UpdateUser { .. }, Ok(_)) => {
                cx.ok(t!("admin.users.saved").into_owned());
                if theirs {
                    self.dialog = None;
                }
                self.fetch(cx)
            }
            (Op::UpdateUser { .. }, Err(e)) => {
                let text = err_text(e, cx.i18n);
                match self.form().filter(|_| theirs) {
                    Some(f) => {
                        f.busy = false;
                        f.error = Some(text);
                    }
                    None => cx.fail(e),
                }
                Task::none()
            }
            (Op::ResetTotp(_), Ok(_)) => {
                cx.ok(t!("admin.users.totp_reset").into_owned());
                Task::none()
            }
            (Op::ResetE2e(_), Ok(_)) => {
                cx.ok(t!("admin.users.e2e_reset").into_owned());
                Task::none()
            }
            (_, r) => {
                cx.check(r);
                Task::none()
            }
        }
    }

    pub fn on_guard_cancelled(&mut self, op: &Op) {
        let open = self.open_id();
        if let (Op::UpdateUser { id, .. }, Some(f)) = (op, self.form())
            && open.as_ref() == Some(id)
        {
            f.busy = false;
        }
    }

    pub fn view<'a>(&'a self, v: &V<'a>) -> Element<'a, Message> {
        let ws = v.ctx.workspace;
        let can_create = rustket_core::admin::can_create_users(ws, v.license);
        let lm = |m| Message::Users(Msg::List(m));
        let mut tabs = row![].spacing(SPACE_2);
        for tab in Tab::ALL {
            let mut label = tab.label();
            if tab == Tab::Pending
                && let Some(n) = self.pending_count.filter(|n| *n > 0)
            {
                label = format!("{label} ({n})");
            }
            tabs = tabs.push(
                button(text(label).size(TEXT_SMALL))
                    .padding([6, 12])
                    .style(if tab == self.tab {
                        style::button_primary
                    } else {
                        style::button_secondary
                    })
                    .on_press(Message::Users(Msg::Tab(tab))),
            );
        }
        let rows = self
            .list
            .items
            .iter()
            .map(|u| {
                let mut roles = row![].spacing(SPACE_1);
                for r in u.roles.iter().take(3) {
                    roles = roles.push(chip(r.clone(), ChipKind::Neutral));
                }
                let status: Element<'a, Message> = if u.is_active() {
                    status_cell(u.status)
                } else if u.reason.is_some() || self.tab == Tab::Pending {
                    row![
                        chip(t!("admin.users.pending_chip"), ChipKind::Warning),
                        ghost_button(
                            t!("admin.users.activate"),
                            Some(Message::Users(Msg::SetActive(Who::of(u), true, false)))
                        ),
                    ]
                    .spacing(SPACE_1)
                    .align_y(Alignment::Center)
                    .into()
                } else {
                    chip(t!("admin.users.deactivated_chip"), ChipKind::Danger)
                };
                (
                    vec![
                        column![
                            text(u.name.clone().unwrap_or_default())
                                .size(TEXT_BODY)
                                .font(font_medium()),
                            muted(format!("@{}", u.username.clone().unwrap_or_default())),
                        ]
                        .into(),
                        small(
                            u.primary_email()
                                .map(|e| e.address.clone())
                                .unwrap_or_default(),
                        ),
                        roles.into(),
                        status,
                    ],
                    Some(Message::Users(Msg::Open(u.id.clone()))),
                )
            })
            .collect();
        let list = list_view(
            &self.list,
            move || {
                table(
                    vec![
                        sortable(t!("admin.users.name"), 3, "name"),
                        sortable(t!("admin.users.email"), 3, "emails.address"),
                        col(t!("admin.users.roles"), 3),
                        sortable(t!("admin.users.status"), 2, "status"),
                    ],
                    self.list.sort,
                    |f| Message::Users(Msg::List(ListMsg::Sort(f))),
                    rows,
                )
            },
            lm,
            t!("admin.users.empty").into_owned(),
        );
        column![
            title_row(
                t!("admin.section.users").into_owned(),
                vec![
                    primary_button(
                        t!("admin.users.new"),
                        can_create.then_some(Message::Users(Msg::New))
                    )
                    .icon(Icon::UserPlus)
                    .into()
                ]
            ),
            tabs,
            search_bar(
                &self.list.query,
                t!("admin.users.search").into_owned(),
                move |s| lm(ListMsg::Search(s)),
                lm(ListMsg::Reload)
            ),
            list,
        ]
        .spacing(SPACE_4)
        .into()
    }

    pub fn overlay<'a>(&'a self, v: &V<'a>) -> Option<Element<'a, Message>> {
        match self.dialog.as_ref()? {
            Dialog::Details(u) => Some(self.details(u, v)),
            Dialog::Form(f) => Some(form_view(f, v, self.smtp)),
        }
    }

    fn details<'a>(&'a self, u: &'a AdminUser, v: &V<'a>) -> Element<'a, Message> {
        let ws = v.ctx.workspace;
        let can = |p: &str| has_permission(ws, p, None);
        let me = ws.me().map(|m| m.id.clone()).unwrap_or_default();
        let id = u.id.clone();
        let who = Who::of(u);
        let username = u.username.clone().unwrap_or_default();
        let is_admin = u.roles.iter().any(|r| r == "admin");
        let mut info = column![
            kv(
                t!("admin.users.username").into_owned(),
                format!("@{username}")
            ),
            kv(
                t!("admin.users.email").into_owned(),
                u.emails
                    .iter()
                    .map(|e| {
                        if e.verified {
                            format!("{} ✓", e.address)
                        } else {
                            e.address.clone()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            kv(t!("admin.users.roles").into_owned(), u.roles.join(", ")),
            kv(
                t!("admin.users.status").into_owned(),
                if u.is_active() {
                    u.status.map(status_label).unwrap_or_default()
                } else {
                    t!("admin.users.deactivated_chip").into_owned()
                }
            ),
            kv(
                t!("admin.users.last_login").into_owned(),
                date(u.last_login)
            ),
            kv(
                t!("admin.users.created_at").into_owned(),
                date(u.created_at)
            ),
        ]
        .spacing(SPACE_2);
        for (k, val) in [
            (t!("admin.users.nickname"), &u.nickname),
            (t!("admin.users.bio"), &u.bio),
            (t!("admin.users.status_text"), &u.status_text),
        ] {
            if let Some(val) = val.as_ref().filter(|s| !s.is_empty()) {
                info = info.push(kv(k.into_owned(), val.clone()));
            }
        }
        // Subscriptions carry only `name` (a random id for discussions):
        // prefer the room title known locally.
        let names: Vec<String> = u
            .rooms
            .iter()
            .filter_map(|r| {
                ws.room(&r.rid)
                    .and_then(|e| e.fname())
                    .map(str::to_owned)
                    .or_else(|| r.name.clone())
            })
            .take(ROOMS_SHOWN)
            .collect();
        if !names.is_empty() {
            info = info.push(kv(t!("admin.users.rooms").into_owned(), names.join(", ")));
        }
        let total = u.bounded.rooms_total.map(u64::from);
        if let Some(n) = rooms_not_shown(total, u.rooms.len(), names.len()) {
            info = info.push(muted(t!("admin.users.rooms_more", count = n)));
        }
        let m = |x| Some(Message::Users(x));
        let mut actions: Vec<Element<'a, Message>> = Vec::new();
        if can("edit-other-user-info") && u.federated != Some(true) {
            actions.push(
                secondary_button(t!("admin.edit"), m(Msg::Edit))
                    .icon(Icon::Pencil)
                    .into(),
            );
        }
        if can("edit-other-user-active-status") && id != me {
            actions.push(
                secondary_button(
                    if u.is_active() {
                        t!("admin.users.deactivate")
                    } else {
                        t!("admin.users.activate")
                    },
                    (!self.busy).then(|| {
                        Message::Users(Msg::SetActive(who.clone(), !u.is_active(), false))
                    }),
                )
                .into(),
            );
        }
        if can("assign-admin-role") && can("access-permissions") && id != me {
            actions.push(
                secondary_button(
                    if is_admin {
                        t!("admin.users.remove_admin")
                    } else {
                        t!("admin.users.make_admin")
                    },
                    m(Msg::AskAdmin(who.clone(), !is_admin)),
                )
                .into(),
            );
        }
        let mut more: Vec<Element<'a, Message>> = Vec::new();
        if can("edit-other-user-totp")
            && ws
                .settings()
                .bool_or("Accounts_TwoFactorAuthentication_Enabled", true)
        {
            more.push(
                ghost_button(t!("admin.users.reset_totp"), m(Msg::ResetTotp(who.clone()))).into(),
            );
        }
        if can("edit-other-user-e2ee") {
            more.push(
                ghost_button(t!("admin.users.reset_e2e"), m(Msg::ResetE2e(who.clone()))).into(),
            );
        }
        if can("send-mail")
            && let Some(e) = u.primary_email()
        {
            more.push(
                ghost_button(
                    t!("admin.users.send_welcome"),
                    m(Msg::Welcome(e.address.clone())),
                )
                .into(),
            );
        }
        if can("delete-user") && id != me {
            more.push(
                danger_button(
                    t!("admin.delete"),
                    (!self.busy).then(|| Message::Users(Msg::Delete(who.clone()))),
                )
                .icon(Icon::Trash2)
                .into(),
            );
        }
        let body = column![
            card(u.name.clone().unwrap_or_default(), info),
            row(actions).spacing(SPACE_2).wrap(),
            row(more).spacing(SPACE_2).wrap(),
        ]
        .spacing(SPACE_3);
        dialog(
            t!("admin.users.details"),
            body,
            vec![],
            Some(Message::Users(Msg::CloseDialog)),
        )
    }
}

fn last_owner(d: LastOwnerDetails, who: &Who, retry: Message) -> Confirm {
    let mut body = who.asked(&t!("admin.users.last_owner_body"));
    if !d.should_change_owner.is_empty() {
        body.push_str("\n\n");
        body.push_str(&t!(
            "admin.users.new_owner",
            rooms = d.should_change_owner.join(", ")
        ));
    }
    if !d.should_be_removed.is_empty() {
        body.push_str("\n\n");
        body.push_str(&t!(
            "admin.users.rooms_removed",
            rooms = d.should_be_removed.join(", ")
        ));
    }
    Confirm {
        title: t!("admin.users.last_owner_title").into_owned(),
        body,
        danger: true,
        yes_label: t!("admin.users.continue").into_owned(),
        yes: Box::new(retry),
    }
}

fn form_view<'a>(f: &'a Form, v: &V<'a>, smtp: bool) -> Element<'a, Message> {
    let fm = |field: F| move |s| Message::Users(Msg::Field(field, s));
    // A text the gate cut is shown, not edited.
    let text_field = |label: String, value: &'a str, which: F| {
        let locked = f.is_locked(which);
        field(
            label,
            locked.then(|| t!("room_panel.text_too_long").into_owned()),
            input(value, (!locked).then_some(fm(which))),
        )
    };
    let flag = |fl: Flag| Some(move |b| Message::Users(Msg::Flag(fl, b)));
    let creating = f.user.is_none();
    let mut col: Column<'a, Message> = column![
        text_field(t!("admin.users.name").into_owned(), &f.name, F::Name),
        text_field(
            t!("admin.users.username").into_owned(),
            &f.username,
            F::Username
        ),
        field(
            t!("admin.users.email").into_owned(),
            (!creating && f.email_dropped()).then(|| t!("admin.users.email_too_long").into_owned()),
            input(&f.email, Some(fm(F::Email)))
        ),
        switch(
            t!("admin.users.verified").into_owned(),
            f.verified,
            f.verified_editable()
                .then_some(move |b| Message::Users(Msg::Flag(Flag::Verified, b)))
        ),
        text_field(
            t!("admin.users.status_text").into_owned(),
            &f.status_text,
            F::StatusText
        ),
        text_field(t!("admin.users.bio").into_owned(), &f.bio, F::Bio),
        text_field(
            t!("admin.users.nickname").into_owned(),
            &f.nickname,
            F::Nickname
        ),
        switch(
            t!("admin.users.random_password").into_owned(),
            f.random_password,
            flag(Flag::RandomPassword)
        ),
    ]
    .spacing(SPACE_3);
    if !f.random_password {
        col = col.push(field(
            t!("admin.password").into_owned(),
            (!creating).then(|| t!("admin.users.password_keep").into_owned()),
            input(&f.password, Some(fm(F::Password))).secure(true),
        ));
    }
    col = col.push(switch(
        t!("admin.users.require_change").into_owned(),
        f.require_password_change,
        flag(Flag::RequirePasswordChange),
    ));
    let mut roles: Vec<&rocketchat::models::Role> = v
        .ctx
        .workspace
        .roles()
        .values()
        .filter(|r| r.scope.as_deref().unwrap_or("Users") == "Users")
        .collect();
    roles.sort_by(|a, b| a.name.cmp(&b.name));
    let mut role_col = row![].spacing(SPACE_3);
    for r in roles {
        let on = f.roles.contains(&r.id);
        let id = r.id.clone();
        let mut b = checkbox(on)
            .label(shown_label(&r.name).into_owned())
            .size(16)
            .text_size(TEXT_SMALL)
            .style(style::checkbox);
        if !f.roles_locked {
            b = b.on_toggle(move |b| Message::Users(Msg::Role(id.clone(), b)));
        }
        role_col = role_col.push(b);
    }
    col = col.push(field(
        t!("admin.users.roles").into_owned(),
        f.roles_locked
            .then(|| t!("admin.users.roles_too_many").into_owned()),
        role_col.wrap(),
    ));
    if creating {
        col = col.push(switch(
            t!("admin.users.join_default").into_owned(),
            f.join_default,
            flag(Flag::JoinDefault),
        ));
        col = col.push(switch(
            t!("admin.users.welcome").into_owned(),
            f.welcome && smtp,
            smtp.then_some(move |b| Message::Users(Msg::Flag(Flag::Welcome, b))),
        ));
        if !smtp {
            col = col.push(muted(t!("admin.users.no_smtp")));
        }
    }
    form_dialog(
        if creating {
            t!("admin.users.new").into_owned()
        } else {
            t!("admin.users.edit_title").into_owned()
        },
        container(col).padding([0.0, SPACE_1]).into(),
        f.error.as_deref(),
        f.busy,
        Some(Message::Users(Msg::Save)),
        Message::Users(Msg::CloseDialog),
        vec![],
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::Email;

    fn user() -> AdminUser {
        AdminUser {
            id: "u1".into(),
            username: Some("bob".into()),
            name: Some("Bob".into()),
            emails: vec![Email {
                address: "bob@x.io".into(),
                verified: true,
            }],
            roles: vec!["user".into(), "admin".into()],
            ..AdminUser::default()
        }
    }

    #[test]
    fn update_sends_only_changed_fields() {
        let mut f = Form::edit(&user());
        assert!(f.update().is_empty());
        f.name = "Bobby".into();
        f.roles = vec!["admin".into(), "user".into()];
        let up = f.update();
        assert_eq!(up.name.as_deref(), Some("Bobby"));
        // Same roles in another order: not sent (would need assign-admin-role).
        assert!(up.roles.is_none());
        assert!(up.email.is_none() && up.password.is_none());
        f.password = "pw".into();
        assert_eq!(f.update().password.as_deref(), Some("pw"));
        f.random_password = true;
        let up = f.update();
        assert_eq!(up.set_random_password, Some(true));
        assert!(up.password.is_none());
    }

    fn cut_bio() -> AdminUser {
        let mut u = user();
        u.bio = Some("the beginning of a long bio".into());
        u.bounded.user.bio_cut = true;
        u
    }

    #[test]
    fn admin_user_form_does_not_send_locked_bio() {
        let mut f = Form::edit(&cut_bio());
        assert!(f.is_locked(F::Bio) && !f.is_locked(F::Nickname));
        f.nickname = "bobby".into();
        f.bio = "changed".into();
        let up = f.update();
        assert_eq!(up.nickname.as_deref(), Some("bobby"));
        assert!(up.bio.is_none());
        // The input refuses typing into it.
        let mut st = State::new();
        st.dialog = Some(Dialog::Form(Box::new(Form::edit(&cut_bio()))));
        super::super::common::with_test_cx(|cx| {
            let _ = st.update(Msg::Field(F::Bio, "typed".into()), cx);
        });
        assert_eq!(
            st.form().unwrap().bio,
            "the beginning of a long bio",
            "read-only"
        );
    }

    #[test]
    fn admin_user_locked_username_needs_no_value() {
        let mut u = user();
        u.username = None;
        u.bounded.user.username_over = true;
        let mut f = Form::edit(&u);
        assert!(f.validate().is_none(), "{:?}", f.validate());
        f.name = "Bobby".into();
        let up = f.update();
        assert!(up.username.is_none());
        assert_eq!(up.name.as_deref(), Some("Bobby"));
    }

    #[test]
    fn admin_user_rebase_keeps_locked_field() {
        let mut f = Form::edit(&cut_bio());
        let mut fresh = cut_bio();
        fresh.bio = Some("another beginning".into());
        fresh.nickname = Some("nick".into());
        f.rebase(fresh.clone());
        assert_eq!(f.bio, "the beginning of a long bio");
        assert!(f.locks.bio);
        assert_eq!(f.nickname, "nick", "an unlocked untouched field follows");
        // A record that is no longer cut does not unlock the shown text.
        let mut whole = fresh;
        whole.bounded.user.bio_cut = false;
        whole.bio = Some("short".into());
        f.rebase(whole);
        assert_eq!(f.bio, "the beginning of a long bio");
        assert!(f.locks.bio && f.update().bio.is_none());
        // A text the fresh record cuts locks, and shows the fresh value.
        let mut f = Form::edit(&user());
        f.bio = "typed".into();
        f.rebase(cut_bio());
        assert!(f.locks.bio);
        assert_eq!(f.bio, "the beginning of a long bio");
        assert!(f.update().bio.is_none());
    }

    fn someone(id: &str, username: &str) -> AdminUser {
        AdminUser {
            id: id.into(),
            username: Some(username.into()),
            name: Some(username.to_uppercase()),
            ..AdminUser::default()
        }
    }

    fn saved(id: &str) -> Op {
        Op::UpdateUser {
            id: id.into(),
            data: Box::default(),
            relinquish: false,
        }
    }

    /// The details open for the row clicked last, and an answer about one
    /// person leaves the dialog of another alone.
    #[test]
    fn a_late_answer_opens_no_other_dialog() {
        let (ann, bob) = (someone("a", "ann"), someone("b", "bob"));
        super::super::common::with_test_cx(|cx| {
            let info = |u: &AdminUser| Msg::Info(u.id.clone(), true, Ok(u.clone()));
            let mut st = State::new();
            // Two rows clicked, answered in either order.
            let _ = st.update(Msg::Open("a".into()), cx);
            let _ = st.update(Msg::Open("b".into()), cx);
            let _ = st.update(info(&ann), cx);
            assert_eq!(st.open_id(), None);
            let _ = st.update(info(&bob), cx);
            assert_eq!(st.open_id().as_deref(), Some("b"));
            let _ = st.update(info(&ann), cx);
            assert_eq!(st.open_id().as_deref(), Some("b"));
            // What was saved, deleted or created is not what is open.
            let _ = st.on_guarded(&saved("a"), &Ok(Done::User(Box::new(ann.clone()))), cx);
            let _ = st.on_guarded(&saved("a"), &Ok(Done::Ok), cx);
            let _ = st.update(Msg::Deleted(Who::of(&ann), Ok(())), cx);
            let _ = st.update(Msg::Created(Ok(ann.clone())), cx);
            assert_eq!(st.open_id().as_deref(), Some("b"));
            let _ = st.update(Msg::Deleted(Who::of(&bob), Ok(())), cx);
            assert!(st.dialog.is_none());
            // Closed, or a new user begun, while the answer was on its way.
            for away in [Msg::CloseDialog, Msg::New] {
                let _ = st.update(Msg::Open("a".into()), cx);
                let _ = st.update(away, cx);
                let _ = st.update(info(&ann), cx);
                assert_eq!(st.open_id(), None);
                st.dialog = None;
            }
        });
    }

    /// The end of one person's save, or of a creation, leaves the form open
    /// for another alone, busy or not.
    #[test]
    fn a_late_answer_changes_no_other_form() {
        let bob = someone("b", "bob");
        let failed = || crate::error::Failure::from(rocketchat::Error::Protocol("x".into()));
        super::super::common::with_test_cx(|cx| {
            let mut st = State::new();
            let _ = st.update(Msg::Open("b".into()), cx);
            let _ = st.update(Msg::Info("b".into(), true, Ok(bob)), cx);
            let _ = st.update(Msg::Edit, cx);
            let look = |st: &mut State| {
                let f = st.form().unwrap();
                (f.busy, f.error.is_some())
            };
            st.form().unwrap().busy = true;
            let _ = st.on_guarded(&saved("a"), &Err(failed()), cx);
            assert_eq!(look(&mut st), (true, false), "another's save failed");
            st.on_guard_cancelled(&saved("a"));
            assert_eq!(look(&mut st), (true, false), "another's save was cancelled");
            let _ = st.update(Msg::Created(Err(failed())), cx);
            assert_eq!(look(&mut st), (true, false), "a creation failed");
            st.on_guard_cancelled(&saved("b"));
            assert_eq!(look(&mut st), (false, false), "its own was cancelled");
            let _ = st.on_guarded(&saved("b"), &Err(failed()), cx);
            assert_eq!(look(&mut st), (false, true), "its own failed");
            // A form for a new user that was not sent yet.
            let _ = st.update(Msg::New, cx);
            let _ = st.update(Msg::Created(Err(failed())), cx);
            assert_eq!(look(&mut st), (false, false), "an earlier creation failed");
            let _ = st.update(Msg::Created(Ok(someone("c", "carl"))), cx);
            assert!(st.dialog.is_some(), "an earlier creation ended");
        });
    }

    /// What cannot be taken back asks first, by the person's username and
    /// name, and does it to that person.
    #[test]
    fn every_hard_question_names_the_person() {
        let who = Who::of(&someone("b", "bob"));
        let last =
            || {
                Err(crate::error::Failure::from(rocketchat::Error::from_response(
            400,
            None,
            br#"{"success":false,"error":"user-last-owner","errorType":"user-last-owner",
                "details":{"shouldChangeOwner":["r"],"shouldBeRemoved":[]}}"#,
        )))
            };
        let hard = [
            Msg::AskAdmin(who.clone(), true),
            Msg::AskAdmin(who.clone(), false),
            Msg::Delete(who.clone()),
            Msg::ResetTotp(who.clone()),
            Msg::ResetE2e(who.clone()),
            Msg::Deleted(who.clone(), last()),
            Msg::ActiveSet(who.clone(), false, last()),
        ];
        for m in hard {
            let what = format!("{m:?}");
            let asked = super::super::common::with_test_cx(|cx| {
                let _ = State::new().update(m, cx);
                cx.confirm.take()
            });
            let asked = asked.unwrap_or_else(|| panic!("no question: {what}"));
            assert!(
                asked.body.starts_with("@bob (BOB)\n"),
                "{what}: {}",
                asked.body
            );
            let yes = match *asked.yes {
                Message::Users(
                    Msg::ToggleAdmin(w, _) | Msg::DeleteNow(w, _) | Msg::SetActive(w, ..),
                ) => w.id,
                Message::Users(Msg::DoReset(Op::ResetTotp(id) | Op::ResetE2e(id))) => id,
                m => panic!("{m:?}"),
            };
            assert_eq!(yes, "b", "{what}");
        }
    }

    #[test]
    fn a_long_or_missing_name_still_tells_who() {
        let mut u = someone("b", "bob");
        u.name = Some("n".repeat(500));
        let label = Who::of(&u).label();
        assert!(label.starts_with("@bob (nnn") && label.chars().count() < 100);
        u.username = None;
        u.name = None;
        assert_eq!(Who::of(&u).label(), "b");
    }

    #[test]
    fn created_user_refused_reads_as_done() {
        let mut st = State::new();
        let mut form = Form::new();
        form.username = "carl".into();
        form.busy = true;
        st.dialog = Some(Dialog::Form(Box::new(form)));
        assert!(!st.list.loading);
        let effects = super::super::common::with_test_cx(|cx| {
            let _ = st.update(
                Msg::Created(Err(crate::error::Failure::from(rocketchat::Error::Refused))),
                cx,
            );
            std::mem::take(&mut cx.effects)
        });
        assert!(st.dialog.is_none(), "the dialog closed");
        assert!(st.list.loading, "the list reloads");
        assert_eq!(effects.len(), 1);
        // Another error keeps the form open with its text.
        let mut form = Form::new();
        form.busy = true;
        st.dialog = Some(Dialog::Form(Box::new(form)));
        super::super::common::with_test_cx(|cx| {
            let _ = st.update(
                Msg::Created(Err(crate::error::Failure::from(
                    rocketchat::Error::Protocol("x".into()),
                ))),
                cx,
            );
        });
        let f = st.form().unwrap();
        assert!(!f.busy && f.error.is_some());
    }

    #[test]
    fn updated_user_refused_reads_as_done() {
        let mut st = State::new();
        st.dialog = Some(Dialog::Form(Box::new(Form::edit(&user()))));
        let op = Op::UpdateUser {
            id: "u1".into(),
            data: Box::default(),
            relinquish: false,
        };
        assert!(!st.list.loading);
        super::super::common::with_test_cx(|cx| {
            let _ = st.on_guarded(&op, &Ok(Done::Ok), cx);
        });
        assert!(st.dialog.is_none());
        assert!(st.list.loading, "the list reloads");
    }

    /// The line counts against the names the card shows (at most 12).
    #[test]
    fn rooms_not_shown_counts_past_the_shown_names() {
        assert_eq!(rooms_not_shown(None, 50, 12), Some(38));
        assert_eq!(rooms_not_shown(Some(12_000), 1_000, 12), Some(11_988));
        assert_eq!(rooms_not_shown(None, 5, 5), None);
        assert_eq!(rooms_not_shown(None, 0, 0), None);
        assert_eq!(rooms_not_shown(Some(12_000), 0, 0), Some(12_000));
    }

    /// `users.info` through the gate, the details dialog, Edit, then `msgs`.
    fn edit(record: serde_json::Value, msgs: Vec<Msg>) -> (AdminUser, Form) {
        let u: AdminUser = serde_json::from_value(record).unwrap();
        let mut st = State::new();
        super::super::common::with_test_cx(|cx| {
            let _ = st.update(Msg::Open(u.id.clone()), cx);
            let _ = st.update(Msg::Info(u.id.clone(), true, Ok(u.clone())), cx);
            let _ = st.update(Msg::Edit, cx);
            for m in msgs {
                let _ = st.update(m, cx);
            }
        });
        let Some(Dialog::Form(f)) = st.dialog else {
            panic!("form expected");
        };
        (u, *f)
    }

    fn with_roles(roles: &[String]) -> serde_json::Value {
        serde_json::json!({
            "_id": "u1", "username": "bob", "name": "Bob",
            "emails": [{"address": "bob@x.io", "verified": true}],
            "roles": roles,
        })
    }

    /// `users.update` replaces the user's roles with the list sent: a tick
    /// sends every role the server listed, and a list the gate cut is never
    /// sent (nor toggled).
    #[test]
    fn ticking_a_role_keeps_the_roles_the_server_listed() {
        let mut roles: Vec<String> = (0..70).map(|i| format!("customrole{i:02}")).collect();
        roles[67] = "admin".into();
        let (u, f) = edit(with_roles(&roles), vec![Msg::Role("bot".into(), true)]);
        assert_eq!(u.roles, roles);
        assert!(!f.roles_locked);
        let sent = f.update().roles.expect("a changed role list is sent");
        assert_eq!(sent.len(), 71);
        assert!(roles.iter().all(|r| sent.contains(r)));
        assert!(sent.contains(&"bot".to_owned()));

        let roles: Vec<String> = (0..1_200).map(|i| format!("role{i}")).collect();
        let (u, f) = edit(
            with_roles(&roles),
            vec![
                Msg::Role("bot".into(), true),
                Msg::Role("role0".into(), false),
                Msg::Field(F::Name, "Bobby".into()),
            ],
        );
        assert!(u.bounded.roles_cut);
        assert!(f.roles_locked);
        assert_eq!(f.roles, u.roles, "the toggles are ignored");
        let up = f.update();
        assert!(up.roles.is_none());
        assert_eq!(up.name.as_deref(), Some("Bobby"));
        // Not even a list changed some other way is sent.
        let mut f = f;
        f.roles.push("bot".into());
        assert!(f.update().roles.is_none());
    }

    /// A fresh record keeps the roles lock, as it keeps a text lock.
    #[test]
    fn rebase_keeps_the_roles_lock() {
        let mut cut = user();
        cut.bounded.roles_cut = true;
        let mut f = Form::edit(&cut);
        let mut whole = user();
        whole.roles = vec!["user".into()];
        f.rebase(whole);
        assert!(f.roles_locked);
        assert_eq!(f.roles, ["user", "admin"]);
        assert!(f.update().roles.is_none());
        // A list the fresh record cuts locks, and shows the fresh roles.
        let mut f = Form::edit(&user());
        f.roles.push("bot".into());
        let mut fresh = user();
        fresh.roles = vec!["guest".into()];
        fresh.bounded.roles_cut = true;
        f.rebase(fresh);
        assert!(f.roles_locked);
        assert_eq!(f.roles, ["guest"]);
        assert!(f.update().roles.is_none());
    }

    fn long_address() -> String {
        format!("{}@example.com", "b".repeat(300))
    }

    /// The user's only address is over its bound (a member can set one): a
    /// name change validates and sends no address.
    #[test]
    fn long_only_email_does_not_block_other_fields() {
        let record = serde_json::json!({
            "_id": "u1", "username": "bob", "name": "Bob",
            "emails": [{"address": long_address(), "verified": false}],
            "roles": ["user"],
        });
        let (u, f) = edit(record, vec![Msg::Field(F::Name, "Bobby".into())]);
        assert!(u.emails.is_empty() && u.bounded.email_dropped);
        assert_eq!(f.email, "");
        assert!(f.validate().is_none(), "{:?}", f.validate());
        let up = f.update();
        assert!(up.email.is_none() && up.verified.is_none());
        assert_eq!(up.name.as_deref(), Some("Bobby"));
        // A typed address is checked and sent, `verified` with it.
        let (_, f) = edit(
            serde_json::json!({
                "_id": "u1", "username": "bob", "name": "Bob",
                "emails": [{"address": long_address(), "verified": false}],
            }),
            vec![
                Msg::Field(F::Email, "nope".into()),
                Msg::Flag(Flag::Verified, true),
            ],
        );
        assert!(f.validate().is_some());
        let mut f = f;
        f.email = "bob@x.io".into();
        assert!(f.validate().is_none());
        let up = f.update();
        assert_eq!(up.email.as_deref(), Some("bob@x.io"));
        assert_eq!(up.verified, Some(true));
    }

    /// The first of two addresses was dropped: `verified` alone would reach
    /// the hidden first address on the server, so it goes only with a typed
    /// address.
    #[test]
    fn verified_never_targets_a_hidden_address() {
        let record = serde_json::json!({
            "_id": "u1", "username": "bob", "name": "Bob",
            "emails": [
                {"address": long_address(), "verified": false},
                {"address": "bob@x.io", "verified": true},
            ],
            "roles": ["user"],
        });
        let (u, f) = edit(record.clone(), vec![Msg::Flag(Flag::Verified, false)]);
        assert!(u.bounded.email_dropped);
        assert_eq!(f.email, "bob@x.io");
        // The switch does nothing until a new address is typed.
        assert!(!f.verified_editable() && f.verified);
        let up = f.update();
        assert!(up.email.is_none() && up.verified.is_none(), "{up:?}");
        // Set past the switch, it is still not sent.
        let mut direct = f.clone();
        direct.verified = false;
        assert!(direct.update().verified.is_none());
        let (_, f) = edit(
            record,
            vec![
                Msg::Field(F::Email, "bob2@x.io".into()),
                Msg::Flag(Flag::Verified, false),
            ],
        );
        assert!(f.verified_editable() && !f.verified);
        let up = f.update();
        assert_eq!(up.email.as_deref(), Some("bob2@x.io"));
        assert_eq!(up.verified, Some(false));
        // Without a dropped entry `verified` alone is sent as before.
        let mut f = Form::edit(&user());
        assert!(f.verified_editable());
        f.verified = false;
        assert_eq!(f.update().verified, Some(false));
        assert!(Form::new().verified_editable());
    }

    /// A user with no address at all: a name change saves.
    #[test]
    fn user_without_email_saves_other_fields() {
        let (u, f) = edit(
            serde_json::json!({"_id": "u1", "username": "bob", "name": "Bob"}),
            vec![Msg::Field(F::Name, "Bobby".into())],
        );
        assert!(rocketchat::bound::Marks::is_empty(&u.bounded));
        assert!(f.validate().is_none(), "{:?}", f.validate());
        let up = f.update();
        assert_eq!(up.name.as_deref(), Some("Bobby"));
        assert!(up.email.is_none() && up.verified.is_none());
    }

    /// Each of the five texts, cut and marked: locked, typing ignored, and
    /// `update()` leaves it out while the other texts are sent.
    #[test]
    fn every_cut_text_is_locked() {
        type Mark = fn(&mut rocketchat::bound::UserMarks);
        let cases: [(F, Mark); 5] = [
            (F::Name, |m| m.name_cut = true),
            (F::Username, |m| m.username_over = true),
            (F::StatusText, |m| m.status_text_cut = true),
            (F::Bio, |m| m.bio_cut = true),
            (F::Nickname, |m| m.nickname_cut = true),
        ];
        let all = [F::Name, F::Username, F::StatusText, F::Bio, F::Nickname];
        let sent = |up: &UserUpdate, f: F| match f {
            F::Name => up.name.clone(),
            F::Username => up.username.clone(),
            F::StatusText => up.status_text.clone(),
            F::Bio => up.bio.clone(),
            F::Nickname => up.nickname.clone(),
            F::Email | F::Password => None,
        };
        let value = |f: &Form, which: F| match which {
            F::Name => f.name.clone(),
            F::Username => f.username.clone(),
            F::StatusText => f.status_text.clone(),
            F::Bio => f.bio.clone(),
            F::Nickname => f.nickname.clone(),
            F::Email | F::Password => String::new(),
        };
        for (field, mark) in cases {
            let mut u = user();
            u.status_text = Some("away for a while".into());
            u.bio = Some("a bio".into());
            u.nickname = Some("bobby".into());
            mark(&mut u.bounded.user);
            let mut st = State::new();
            st.dialog = Some(Dialog::Form(Box::new(Form::edit(&u))));
            super::super::common::with_test_cx(|cx| {
                for f in all {
                    let _ = st.update(Msg::Field(f, "typed".into()), cx);
                }
            });
            let shown = Form::edit(&u);
            let f: &Form = st.form().unwrap();
            let up = f.update();
            for other in all {
                let locked = other == field;
                assert_eq!(f.is_locked(other), locked, "{field:?}: {other:?}");
                let typed = if locked {
                    value(&shown, other)
                } else {
                    "typed".to_owned()
                };
                assert_eq!(value(f, other), typed, "{field:?}: {other:?} typed");
                assert_eq!(
                    sent(&up, other).is_none(),
                    locked,
                    "{field:?}: {other:?} sent"
                );
            }
        }
    }

    #[test]
    fn email_change_keeps_verified_flag() {
        let mut f = Form::edit(&user());
        f.email = "bob2@x.io".into();
        let up = f.update();
        assert_eq!(up.email.as_deref(), Some("bob2@x.io"));
        assert_eq!(up.verified, Some(true));
        f.verified = false;
        assert_eq!(f.update().verified, Some(false));
    }

    #[test]
    fn create_validation() {
        let mut f = Form::new();
        assert!(f.validate().is_some());
        f.name = "A".into();
        f.username = "a".into();
        f.email = "a@b.c".into();
        assert!(f.validate().is_some(), "password required");
        f.random_password = true;
        assert!(f.validate().is_none());
        // A new user's address is always checked.
        for bad in ["nope", ""] {
            let mut g = f.clone();
            g.email = bad.into();
            assert!(g.validate().is_some(), "{bad:?}");
        }
        let nu = f.new_user();
        assert_eq!(nu.password, "");
        assert_eq!(nu.set_random_password, Some(true));
        assert_eq!(nu.roles.as_deref(), Some(&["user".to_owned()][..]));
    }
}
