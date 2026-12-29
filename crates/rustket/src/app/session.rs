//! Server lifecycle: login, logout, adding and removing servers, token
//! confirmations.

use std::time::Instant;

use crate::i18n::t;
use iced::Task;
use rocketchat::models::User;
use rocketchat::rest::{LoginRequest, LoginResult};
use rocketchat::{Credentials, ServerUrl, TlsContext};
use rustket_core::ServerId;
use rustket_core::accounts::{account_e2e_pending_key, account_secret_keys, has_saved_sign_in};
use rustket_core::config::{PinnedCertificate, ServerEntry, TokenKind};
use rustket_core::secrets::secret_key;
use rustket_core::workspace::ConnectionState;
use rustket_ui::widget::BannerKind;

use super::drafts::Lost;
use super::subscription::query_handler_task;
use super::{App, CONFIRM_ARM_DELAY, LOGOUT_TIMEOUT, Modal, Screen, owed};
use crate::deeplink::Decision;
use crate::message::Message;
use crate::screens::add_server;
use crate::screens::login::{self, Login};
use crate::workspace::{ServerState, rail};

/// A login the app obtained for a confirmation (a SAML link's).
pub(super) struct Unconfirmed {
    server_id: ServerId,
    url: ServerUrl,
    tls: TlsContext,
    credentials: Credentials,
}

impl App {
    pub(super) fn show_login(&mut self, sid: &ServerId, reason: Option<String>) -> Task<Message> {
        // A suspended server contacts nothing, its login neither.
        if self.is_suspended(sid) {
            if let Some(s) = self.servers.get_mut(sid) {
                s.restoring = false;
            }
            return Task::none();
        }
        let handler_registered = self.handler_registered;
        let http_confirmed = self.http_confirmed(sid);
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        s.restoring = false;
        s.keyring_wait = false;
        match Login::new(sid.clone(), s.url.clone(), s.tls.clone(), None, reason) {
            Ok((mut login, task)) => {
                login.handler_registered = handler_registered;
                login.set_rules(login::SignInRules::of(&self.policy));
                login.set_http_confirmed(http_confirmed);
                if s.login.replace(login).is_some() {
                    // What the screen before asked is not this one's.
                    s.new_sign_in();
                }
                let s2 = sid.clone();
                self.answers(sid, task.map(move |m| Message::Login(s2.clone(), m)))
            }
            Err(e) => {
                let body = crate::error::user_text(&e);
                self.toast(BannerKind::Error, t!("app.error"), body)
            }
        }
    }

    /// Signs out on the server what was obtained for a confirmation nobody will
    /// give any more: the browser login that accepted its link was cancelled,
    /// replaced, finished otherwise or expired. Runs after every update.
    ///
    /// The token a Token link carries is never signed out: the page that opens
    /// such a link may hand over the login token of its own web session, or
    /// sign in with the same token itself (Rocket.Chat's
    /// `useShareSessionWithOtherClients` and `useLoginViaQuery`), and the link
    /// does not say so.
    pub(super) fn sign_out_unconfirmed(&mut self) -> Task<Message> {
        if self.unconfirmed.is_empty() {
            return Task::none();
        }
        let now = Instant::now();
        let (waiting, unused): (Vec<_>, Vec<_>) = std::mem::take(&mut self.unconfirmed)
            .into_iter()
            .partition(|u| {
                self.servers
                    .get(&u.server_id)
                    .and_then(|s| s.login.as_ref())
                    .is_some_and(|l| l.token_claim_matches(&u.credentials, now))
            });
        self.unconfirmed = waiting;
        let signed_out = unused.into_iter().map(|u| {
            let tls = self.present_tls(&u);
            self.sign_out_unused(&u.server_id, u.url, tls, u.credentials)
        });
        let signed_out: Vec<_> = signed_out.collect();
        Task::batch(signed_out)
    }

    /// The TLS context the login's server has now: the policy may have
    /// withdrawn a certificate exception since the login.
    fn present_tls(&self, u: &Unconfirmed) -> TlsContext {
        let server = self.servers.get(&u.server_id);
        server.map_or_else(|| u.tls.clone(), |s| s.tls.clone())
    }

    /// Signs a login the app obtained and does not use out on the server,
    /// without a word to the user. A suspended server is left alone, as
    /// nothing connects to it.
    fn sign_out_unused(
        &mut self,
        sid: &ServerId,
        url: ServerUrl,
        tls: TlsContext,
        credentials: Credentials,
    ) -> Task<Message> {
        let used = self.servers.values().any(|s| {
            s.credentials
                .as_ref()
                .is_some_and(|c| c.auth_token == credentials.auth_token)
        });
        if used || self.is_suspended(sid) {
            return Task::none();
        }
        let record = self.owe(sid, &credentials);
        self.end_token(sid, record, false, owed::tell(url, tls, credentials))
    }

    /// [`Self::sign_out_unused`] for a login of server `sid` that finished too
    /// late to be of use.
    pub(super) fn sign_out_late(&mut self, sid: &ServerId, r: &LoginResult) -> Task<Message> {
        match self.place_of(sid).0 {
            Some((url, tls)) => self.sign_out_unused(sid, url, tls, r.credentials()),
            None => Task::none(),
        }
    }

    /// Removes token confirmations of `sid` (login cancelled, finished, …) and
    /// shows the next queued one.
    pub(super) fn drop_token_confirmations(&mut self, sid: &ServerId) {
        self.modals
            .retain(|m| !matches!(m, Modal::ConfirmToken { server_id, .. } if server_id == sid));
        self.confirm_queue.retain(|(s, _, _)| s != sid);
    }

    /// One confirmation at a time: shows the next queued one when the slot is
    /// free; a confirmation covered by another dialog is disarmed, and the one
    /// on top arms after a delay. Runs after every update.
    pub(super) fn show_next_confirmation(&mut self) -> Task<Message> {
        let shown = self
            .modals
            .iter()
            .any(|m| matches!(m, Modal::ConfirmToken { .. }));
        if !shown && let Some((server_id, credentials, user)) = self.confirm_queue.pop_front() {
            self.modals.push(Modal::ConfirmToken {
                server_id,
                credentials,
                user,
                armed: false,
                stamp: 0,
            });
        }
        let told = self.review_app_questions();
        self.disarm_covered_confirmations();
        let covers = self.covers();
        let left = self.covers_seen.iter().any(|c| !covers.contains(c));
        self.covers_seen = covers;
        self.uncovered += u64::from(left);
        Task::batch([
            told,
            self.rearm_top_confirmation(left),
            self.rearm_http_question(left),
        ])
    }

    /// The login screen on show asks again for what a lost connection kept
    /// from it, and takes the cursor when its form came ([`Login::shown`]).
    /// Runs after every update.
    pub(super) fn login_shown(&mut self) -> Task<Message> {
        if !matches!(self.screen, Screen::Server) || !self.accounts_live() || self.desktop.hidden {
            return Task::none();
        }
        let free = self.modals.is_empty() && self.calls.dialog.is_none();
        let Some(sid) = self.active.clone() else {
            return Task::none();
        };
        let Some(l) = self.servers.get_mut(&sid).and_then(|s| s.login.as_mut()) else {
            return Task::none();
        };
        let task = l.shown(free);
        let s2 = sid.clone();
        self.answers(&sid, task.map(move |m| Message::Login(s2.clone(), m)))
    }

    /// The question about plain http of a login screen counts like a
    /// confirmation: from when it is (again) on screen, or something that may
    /// have stood over it went (`left`), a yes is taken after
    /// [`CONFIRM_ARM_DELAY`].
    fn rearm_http_question(&mut self, left: bool) -> Task<Message> {
        let shown = self
            .active
            .clone()
            .filter(|_| {
                self.modals.is_empty()
                    && self.calls.dialog.is_none()
                    && self.passing_ids().is_empty()
                    && matches!(self.screen, Screen::Server)
                    && self.accounts_live()
            })
            .filter(|sid| {
                self.servers
                    .get(sid)
                    .is_some_and(|s| crate::e2e::view::modal(s).is_none())
            });
        for (sid, s) in &mut self.servers {
            if (left || shown.as_ref() != Some(sid))
                && let Some(l) = s.login.as_mut()
            {
                l.http_question_hidden();
            }
        }
        let stamp = self.next_stamp();
        let Some(sid) = shown else {
            return Task::none();
        };
        let login = self.servers.get_mut(&sid).and_then(|s| s.login.as_mut());
        if !login.is_some_and(|l| l.http_question_shown(stamp)) {
            return Task::none();
        }
        Task::perform(tokio::time::sleep(CONFIRM_ARM_DELAY), move |()| {
            Message::Login(sid.clone(), login::Message::HttpArm(stamp))
        })
    }

    /// When a confirmation is (or became) the top dialog it starts disarmed and
    /// arms after [`CONFIRM_ARM_DELAY`]. Under a call dialog, the terms or the
    /// blocking screen it neither arms nor stays armed; nor does the question of
    /// a sign-in under a toast or a call's card in the corner, which may stand
    /// over its yes. The update card stays until it is answered, so it holds
    /// nothing up. When any of them goes (`left`) the question arms anew, and
    /// so does a question in a room ([`App::uncovered`]).
    fn rearm_top_confirmation(&mut self, left: bool) -> Task<Message> {
        let stamp = self.next_stamp();
        let sign_in = matches!(self.modals.last(), Some(Modal::ConfirmToken { .. }));
        let covered = self.calls.dialog.is_some()
            || !self.accounts_live()
            || (sign_in && !self.passing_ids().is_empty());
        let Some((armed, s)) = self.modals.last_mut().and_then(Modal::arming) else {
            return Task::none();
        };
        if covered {
            (*armed, *s) = (false, 0);
            return Task::none();
        }
        if *s != 0 && !left {
            // Armed, or counting down.
            return Task::none();
        }
        *armed = false;
        *s = stamp;
        Task::perform(tokio::time::sleep(CONFIRM_ARM_DELAY), move |_| {
            Message::ArmConfirm(stamp)
        })
    }

    /// Disarms a confirmation that was covered by another dialog.
    fn disarm_covered_confirmations(&mut self) {
        let n = self.modals.len();
        for (i, m) in self.modals.iter_mut().enumerate() {
            if i + 1 < n
                && let Some((armed, stamp)) = m.arming()
            {
                *armed = false;
                *stamp = 0;
            }
        }
    }

    pub(super) fn activate(&mut self, sid: ServerId) -> Task<Message> {
        self.activate_for(sid, true)
    }

    /// Shows server `sid`; `open_last` is false when the caller opens a
    /// specific room right after, so its last room is not opened first.
    pub(crate) fn activate_for(&mut self, sid: ServerId, open_last: bool) -> Task<Message> {
        if !self.servers.contains_key(&sid) {
            return Task::none();
        }
        // The rooms of the server left behind stay open but hidden.
        let mut tasks = Vec::new();
        if let Some(prev) = self.active.clone().filter(|p| *p != sid)
            && let Some(s) = self.servers.get_mut(&prev)
        {
            for rv in s.rooms.values_mut() {
                tasks.push(rv.hide(s.session.as_ref()).discard());
            }
        }
        self.active = Some(sid.clone());
        self.screen = Screen::Server;
        // Its last room, not opened while the server was in the background.
        if open_last
            && let Some(s) = self.servers.get(&sid)
            && s.active_room.is_none()
            && s.pending_room.is_none()
            && let Some(rid) = self
                .config
                .server(&sid)
                .and_then(|e| e.last_room.clone())
                .filter(|r| s.workspace.room(r).is_some())
        {
            tasks.push(self.open_room(&sid, &rid));
        }
        if self.config.active_server.as_ref() != Some(&sid) {
            self.config.active_server = Some(sid);
            tasks.push(self.save_config());
        }
        Task::batch(tasks)
    }

    pub(super) fn on_add_server(&mut self, m: add_server::Message) -> Task<Message> {
        let existing = self.server_urls();
        let allow_pins = self.policy.allow_certificate_exceptions();
        // Asked before any request to the typed host, in the form the
        // server would be stored in (docs/policy.md section 9.1).
        let refusal = match &m {
            add_server::Message::Submit | add_server::Message::TrustCertificate => {
                let typed = match (&m, &self.screen) {
                    (add_server::Message::TrustCertificate, Screen::AddServer(a)) => {
                        a.cert_prompt.as_ref().map(|p| p.url.clone())
                    }
                    (_, Screen::AddServer(a)) => rocketchat::ServerUrl::parse(&a.url).ok(),
                    _ => None,
                };
                typed.and_then(|u| self.add_refusal(&u))
            }
            _ => None,
        };
        let Screen::AddServer(a) = &mut self.screen else {
            return Task::none();
        };
        if !allow_pins {
            // Section 9.2: no exception is accepted or used by the probe.
            a.pins.clear();
            if matches!(m, add_server::Message::TrustCertificate) {
                return Task::none();
            }
        }
        if let Some(reason) = refusal {
            a.refuse(reason);
            return Task::none();
        }
        let (task, out) = a.update(m, &existing);
        let task = task.map(Message::AddServer);
        match out {
            add_server::Out::None => task,
            add_server::Out::Proxy => Task::batch([task, self.open_proxy()]),
            add_server::Out::Cancel => {
                self.screen = self.workspace_screen();
                task
            }
            add_server::Out::Added { probe, pins } => {
                // The policy may have changed while the server was checked.
                if let Some(reason) = self.add_refusal(&probe.url) {
                    if let Screen::AddServer(a) = &mut self.screen {
                        a.refuse(reason);
                    }
                    return task;
                }
                let pins = if allow_pins { pins } else { Vec::new() };
                let mut entry = ServerEntry::new(probe.url.as_str(), probe.meta.site_name.clone());
                entry.pinned_certificates = pins
                    .iter()
                    .map(|(host, fp)| PinnedCertificate {
                        host: host.clone(),
                        sha256: rocketchat::tls::fingerprint_hex(fp),
                    })
                    .collect();
                let mut state = match ServerState::from_entry(&entry, &self.policy) {
                    Ok(s) => s,
                    Err(e) => {
                        let body = crate::error::user_text(&e);
                        return self.toast(BannerKind::Error, t!("app.error"), body);
                    }
                };
                state.restoring = false;
                let (mut login, login_task) = match Login::new(
                    entry.id.clone(),
                    state.url.clone(),
                    state.tls.clone(),
                    Some(probe.meta.clone()),
                    None,
                ) {
                    Ok(pair) => pair,
                    Err(e) => {
                        let body = crate::error::user_text(&e);
                        return self.toast(BannerKind::Error, t!("app.error"), body);
                    }
                };
                login.handler_registered = self.handler_registered;
                login.set_rules(login::SignInRules::of(&self.policy));
                login.set_http_confirmed(self.policy.is_managed_server(&state.url));
                state.login = Some(login);
                let sid = self.config.add_server(entry);
                self.config.active_server = Some(sid.clone());
                self.servers.insert(sid.clone(), state);
                self.active = Some(sid.clone());
                self.screen = Screen::Server;
                let sid2 = sid.clone();
                let login_task = login_task.map(move |m| Message::Login(sid2.clone(), m));
                let login_task = self.answers(&sid, login_task);
                Task::batch([
                    task,
                    login_task,
                    self.save_config(),
                    iced::widget::operation::focus("login-user"),
                ])
            }
        }
    }

    /// Whether signing in to `sid` over plain http needs no question: the
    /// user answered it for this address, or the administrator prescribes
    /// the server (docs/policy.md section 9.1).
    pub(super) fn http_confirmed(&self, sid: &ServerId) -> bool {
        let Some(url) = self.servers.get(sid).map(|s| &s.url) else {
            return false;
        };
        self.policy.is_managed_server(url)
            || self
                .config
                .server(sid)
                .is_some_and(|e| e.http_confirmed(url))
    }

    pub(super) fn on_login(&mut self, sid: ServerId, m: login::Message) -> Task<Message> {
        let Some(l) = self.servers.get_mut(&sid).and_then(|s| s.login.as_mut()) else {
            // Signed in otherwise while this login was on its way.
            return match &m {
                login::Message::LoginDone(Ok(r)) | login::Message::LinkLoginDone(Ok(r)) => {
                    self.sign_out_late(&sid, r)
                }
                _ => Task::none(),
            };
        };
        let asked = !l.http_confirmed();
        // A poll that this starts may have to sign its login out again.
        l.set_revocations(&self.revocations);
        let (task, out) = l.update(m);
        let confirmed = (asked && l.http_confirmed()).then(|| l.server.as_str().to_owned());
        let site = l.meta.as_ref().map(|meta| meta.site_name.clone());
        if l.pending.is_none() {
            self.drop_token_confirmations(&sid);
        }
        let kept = match (confirmed, self.config.server_mut(&sid)) {
            (Some(url), Some(entry)) => {
                entry.http_confirmed_url = Some(url);
                self.save_config()
            }
            _ => Task::none(),
        };
        // A managed server still named by its host takes the site name of
        // the server's public settings (docs/policy.md section 9.1).
        let named = match site {
            Some(site) => self.adopt_site_name(&sid, &site),
            None => Task::none(),
        };
        let sid2 = sid.clone();
        let task = self.answers(&sid, task.map(move |m| Message::Login(sid2.clone(), m)));
        let out_task = match out {
            login::Out::None => Task::none(),
            login::Out::LoggedIn(r, kind) => self.logged_in(&sid, *r, kind),
            login::Out::Unconfirmed(r) => self.on_link_login(sid, *r),
            login::Out::OpenUrl(url) => self.open_url(url),
            login::Out::DeepLink(link) => self.handle_link(&link),
            login::Out::RegisterHandler => self.open_register_handler(),
        };
        Task::batch([kept, task, out_task, named])
    }

    /// A successful login: persist the token and the server entry, start the session.
    pub(super) fn logged_in(
        &mut self,
        sid: &ServerId,
        r: LoginResult,
        kind: TokenKind,
    ) -> Task<Message> {
        self.drop_token_confirmations(sid);
        self.unconfirmed
            .retain(|u| u.credentials.auth_token != r.auth_token);
        let username = r.me.as_ref().and_then(|m| m.username.clone());
        let old_uid = self.config.server(sid).and_then(|e| e.user_id.clone());
        if let Some(entry) = self.config.server_mut(sid) {
            entry.user_id = Some(r.user_id.clone());
            entry.username = username;
            entry.token_kind = Some(kind);
        }
        self.config.signed_in(sid);
        // The secrets of this account are in use again; the token of the
        // account it replaces is not.
        self.config
            .clear_secret_deletions(&account_secret_keys(sid, &r.user_id));
        self.config
            .clear_secret_deletions(&[account_e2e_pending_key(sid, &r.user_id)]);
        self.owed.signed_in(sid, &r.user_id);
        if let Some(old) = old_uid.as_deref().filter(|u| *u != r.user_id) {
            for key in account_secret_keys(sid, old) {
                self.config.mark_secret_deletion(&key);
            }
        }
        let ended = self.leave_saved_token(sid);
        let mut purge = Task::batch([ended, self.purge_pending_secrets()]);
        // The pictures of whoever was signed in before are not this user's.
        // With nobody before there are none, and the purge takes the opened
        // media of every workspace.
        if old_uid.is_some_and(|old| old != r.user_id) {
            purge = Task::batch([purge, self.purge_images(sid)]);
        }
        let Some(s) = self.servers.get_mut(sid) else {
            return purge;
        };
        // A fresh login: no session of the old one is left to tell.
        s.reset();
        s.login = None;
        s.restoring = false;
        s.keyring_wait = false;
        s.credentials = Some(r.credentials());
        s.workspace.apply_connection(ConnectionState::Connecting);
        if let Some(me) = r.me.clone() {
            s.workspace.apply_me(me);
        }
        // A token write of an earlier login of this server still queued is
        // stale: the purge before it may already have cleared its key.
        self.supersede_token_writes(sid);
        let store = self.store_token(sid, secret_key(sid, &r.user_id), r.auth_token.clone());
        Task::batch([purge, store, self.save_config()])
    }

    fn purge_images(&mut self, sid: &ServerId) -> Task<Message> {
        let Some(url) = self.servers.get(sid).map(|s| s.url.clone()) else {
            return Task::none();
        };
        // Opened media is not kept per server: all of it goes.
        let media = crate::room::timeline::transfer::purge_media_task(
            self.images.disk_dir(),
            false,
            Message::Noop,
        );
        let images = match self.images.purge_server(sid, &url) {
            Some(dir) => Task::perform(
                async move {
                    let _ = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
                },
                |_| Message::Noop,
            ),
            None => Task::none(),
        };
        Task::batch([images, media])
    }

    /// Signs the account of `sid` out of the secret store. Its keys are first
    /// recorded in the config, so the sign-out holds when the store cannot
    /// delete them now: a recorded key is never restored as a login, and its
    /// delete is retried on every start and sign-out.
    fn delete_token(&mut self, sid: &ServerId) -> Task<Message> {
        // A token write of the login signed out of stores nothing.
        self.supersede_token_writes(sid);
        let Some(uid) = self.config.server(sid).and_then(|e| e.user_id.clone()) else {
            return Task::none();
        };
        for key in account_secret_keys(sid, &uid) {
            self.config.mark_secret_deletion(&key);
        }
        let now = chrono::Utc::now().timestamp();
        self.config.mark_signed_out(sid, &uid, now);
        let ended = self.leave_saved_token(sid);
        Task::batch([ended, self.save_config(), self.purge_pending_secrets()])
    }

    /// [`Self::purge_pending_secrets`] finished.
    pub(super) fn on_secrets_purged(
        &mut self,
        cleared: &[String],
        error: Option<String>,
    ) -> Task<Message> {
        let mut tasks = Vec::new();
        if self.config.clear_secret_deletions(cleared) {
            tasks.push(self.save_config_unasked());
        }
        // After the clear: a purge queued behind this one reads what is left.
        tasks.push(self.secret_write_done());
        if let Some(e) = error {
            let mut left = self.config.pending_secret_deletions.iter();
            if left.any(|key| key != crate::proxy::SECRET_KEY) {
                let title = t!("app.secrets_not_deleted");
                tasks.push(self.toast(BannerKind::Warning, title, e.clone()));
            }
            if self
                .config
                .is_secret_deletion_pending(crate::proxy::SECRET_KEY)
            {
                let title = t!("settings.proxy_password_not_deleted");
                tasks.push(self.toast(BannerKind::Warning, title, e));
            }
        }
        Task::batch(tasks)
    }

    /// The token write of [`Self::logged_in`] finished.
    pub(super) fn on_token_stored(
        &mut self,
        sid: &ServerId,
        r: Result<(), String>,
    ) -> Task<Message> {
        let next = self.secret_write_done();
        if let Err(e) = r {
            tracing::warn!(server = %sid, error = %e, "token not stored");
            let toast = self.toast(BannerKind::Warning, t!("app.token_not_saved"), e);
            return Task::batch([next, toast]);
        }
        next
    }

    /// The server rejected the token: drop it and show the login screen.
    pub(super) fn logged_out(&mut self, sid: &ServerId, reason: Option<String>) -> Task<Message> {
        self.large_rooms.forget(sid);
        let mut e2e = Task::none();
        let mut lost = Lost::default();
        if let Some(s) = self.servers.get_mut(sid) {
            // What was typed and not sent goes with the offline cache purged
            // below; the composers' texts are taken in to be counted.
            let _ = s.close_rooms();
            lost = Lost::of(&s.workspace, sid);
            // Any rejected token also drops the cached E2E key (an unsaved
            // generated passphrase is kept), as the web does on every logout:
            // an E2E key reset closes the connections before its
            // `force_logout` goes out, so it shows up as a failed resume.
            let uid = self.config.server(sid).and_then(|e| e.user_id.clone());
            e2e = crate::e2e::forget_keys(s, self.secrets.as_ref(), uid.as_deref());
            // The token was rejected: nothing can be sent with it any more.
            s.reset();
        }
        crate::cache::tell_when_opened(self, sid);
        let delete = self.delete_token(sid);
        let purge = self.purge_images(sid);
        let purge = Task::batch([purge, crate::cache::purge(self, sid)]);
        let reason = reason.map(|r| match r.as_str() {
            "force_logout" => t!("app.force_logout").into_owned(),
            _ => t!("app.session_expired").into_owned(),
        });
        let page = self.leave_pages_of(sid);
        // A server out of sight would otherwise go silent (the rail marks it too).
        let visible = self.active.as_ref() == Some(sid) && matches!(self.screen, Screen::Server);
        let notice = match self.servers.get(sid) {
            Some(s) if !visible => {
                let title = t!("app.signed_out_of", server = s.name.clone());
                let body = reason
                    .clone()
                    .unwrap_or_else(|| t!("app.session_expired").into_owned());
                self.toast(BannerKind::Warning, title, body)
            }
            _ => Task::none(),
        };
        let login = self.show_login(sid, reason);
        let form = self.servers.get_mut(sid).and_then(|s| s.login.as_mut());
        if let Some(l) = form.filter(|_| visible) {
            l.leave_cursor();
        }
        let told = self.tell_lost(sid, lost);
        Task::batch([e2e, delete, purge, page, notice, login, told])
    }

    /// The account, directory or admin page of a server that was just logged
    /// out gives way to its login screen; its dialogs close.
    pub(super) fn leave_pages_of(&mut self, sid: &ServerId) -> Task<Message> {
        self.modals.retain(
            |m| !matches!(m, Modal::CreateRoom(id, _) | Modal::QuickSwitcher(id, _) if id == sid),
        );
        let shown = match &self.screen {
            Screen::Account(id, _) | Screen::Directory(id, _) | Screen::Admin(id, _) => id == sid,
            _ => false,
        };
        if shown {
            return self.activate(sid.clone());
        }
        Task::none()
    }

    /// User logout. A login token is revoked on the server (through the
    /// session, or a plain REST call when the session is not up), later when
    /// it cannot be now (`app::owed`); a personal
    /// access token or a token of unknown kind is only forgotten locally,
    /// unless `everywhere` (the user chose "sign out everywhere").
    pub(super) fn logout(&mut self, sid: &ServerId, everywhere: bool) -> Task<Message> {
        let Some(s) = self.servers.get(sid) else {
            return Task::none();
        };
        let handle = s.session.clone();
        let credentials = s.credentials.clone();
        let (url, tls) = (s.url.clone(), s.tls.clone());
        let kind = self.config.server(sid).and_then(|e| e.token_kind);
        let revoke = everywhere || kind == Some(TokenKind::Login);
        let agent = crate::omnichannel::AgentSignOut::of(&s.workspace);
        // Before the reset below, with the certificates the account has now.
        let record = credentials
            .as_ref()
            .filter(|_| revoke)
            .and_then(|c| self.owe(sid, c));
        // Of a workspace the policy suspends, or whose token is just being read.
        let unread = self
            .config
            .server(sid)
            .and_then(|e| e.user_id.clone())
            .filter(|uid| {
                revoke
                    && credentials.is_none()
                    && !self.keyring.has_unread(sid)
                    && has_saved_sign_in(&self.config, sid, uid)
            });
        // Stop-typing calls of the open rooms; not chained before the
        // logout, which must not wait for a DDP call while the socket is down
        // (the server drops the activity with the connection anyway).
        let uid = self.config.server(sid).and_then(|e| e.user_id.clone());
        let typing = match self.servers.get_mut(sid) {
            Some(s) => {
                let t = s.close_rooms().discard();
                // The person was shown a password that is not saved yet, or
                // there was none, or it goes with the workspace. Without an id
                // the note would be every computer's.
                let goes = !s.e2e.keeps_pending() && self.config.installation.is_some();
                if let Some(uid) = uid.as_deref().filter(|_| goes) {
                    let key = account_e2e_pending_key(sid, uid);
                    self.config.mark_secret_deletion(&key);
                }
                let e2e = crate::e2e::forget_secrets(s, self.secrets.as_ref(), uid.as_deref());
                s.reset();
                Task::batch([t, e2e])
            }
            None => Task::none(),
        };
        let call = match (revoke, handle, credentials) {
            (true, Some(h), _) => {
                let quitting = self.revocations.quitting();
                let request = async move {
                    if agent.revoke(&h, quitting).await {
                        h.session().close().await;
                        return Ok(());
                    }
                    match tokio::time::timeout(LOGOUT_TIMEOUT, h.session().logout()).await {
                        Ok(r) => owed::ended(r),
                        Err(_) => Err("timeout".to_owned()),
                    }
                };
                self.end_token(sid, record, true, request)
            }
            (true, None, Some(creds)) => {
                self.end_token(sid, record, true, owed::tell(url, tls, creds))
            }
            (false, Some(h), _) => Task::perform(
                async move {
                    agent.keep_token(&h).await;
                    h.session().close().await;
                },
                |_| Message::Noop,
            ),
            _ => Task::none(),
        };
        // Before the token is deleted.
        let read = unread.map_or_else(Task::none, |uid| self.read_token_left(sid, uid));
        let delete = self.delete_token(sid);
        let purge = self.purge_images(sid);
        let purge = Task::batch([purge, crate::cache::purge(self, sid)]);
        let page = self.leave_pages_of(sid);
        Task::batch([
            typing,
            call,
            read,
            delete,
            purge,
            page,
            self.show_login(sid, None),
        ])
    }

    pub(crate) fn remove_server(&mut self, sid: &ServerId) -> Task<Message> {
        // Managed servers, and every server while adding and removing is
        // off, stay (docs/policy.md section 9.1).
        if !self.may_remove_server(sid) {
            return Task::none();
        }
        let t = self.logout(sid, false);
        self.remember_place(sid);
        self.servers.remove(sid);
        self.config.remove_server(sid);
        if let Some(k) = &mut self.kept_rooms {
            k.remove(sid);
        }
        self.drop_token_confirmations(sid);
        self.modals
            .retain(|m| !matches!(m, Modal::ConfirmRemove(s) if s == sid));
        self.active = self
            .config
            .active_server
            .clone()
            .filter(|id| self.servers.contains_key(id))
            .or_else(|| self.servers.keys().next().cloned());
        if self.servers.is_empty() {
            self.screen = self.fallback_screen();
        }
        // No later start can end the account's own token: only what is owed
        // (`app::owed`) is kept for one.
        let purge = self.purge_pending_secrets();
        Task::batch([t, self.save_config(), purge])
    }

    /// Shows server `sid` for a login that finishes from outside (browser
    /// redirect, token link). Unsaved admin settings are asked about first;
    /// if they are kept the login goes on behind the admin screen.
    pub(super) fn activate_for_login(&mut self, sid: &ServerId) -> Task<Message> {
        if self.may_leave(Message::Rail(rail::Message::Select(sid.clone()))) {
            self.activate(sid.clone())
        } else {
            Task::none()
        }
    }

    pub(super) fn complete_login(&mut self, sid: &ServerId, req: LoginRequest) -> Task<Message> {
        let a = self.activate_for_login(sid);
        let Some(l) = self.servers.get_mut(sid).and_then(|s| s.login.as_mut()) else {
            return a;
        };
        let s2 = sid.clone();
        let t = l
            .complete_with(req)
            .map(move |m| Message::Login(s2.clone(), m));
        Task::batch([a, self.answers(sid, t)])
    }

    /// A login with a link-supplied SAML token succeeded (directly, or after
    /// its 2FA round): the account is confirmed like the one of a Token link,
    /// while the pending login that accepted the link is still live.
    fn on_link_login(&mut self, sid: ServerId, res: LoginResult) -> Task<Message> {
        let now = Instant::now();
        let live = self
            .servers
            .get_mut(&sid)
            .and_then(|s| Some((s.url.clone(), s.tls.clone(), s.login.as_mut()?)))
            .filter(|(_, _, l)| {
                l.pending_login()
                    .is_some_and(|p| !p.is_expired(now) && p.saml_claim.is_some())
            });
        let Some((url, tls, l)) = live else {
            tracing::info!("SAML login finished without a matching pending login");
            return self.sign_out_late(&sid, &res);
        };
        let creds = res.credentials();
        l.claim_token(&creds);
        self.unconfirmed.push(Unconfirmed {
            server_id: sid.clone(),
            url,
            tls,
            credentials: creds.clone(),
        });
        match res.me {
            Some(me) => self.on_token_user(sid, creds, Ok(me)),
            None => self.apply_decision(
                Decision::ConfirmToken {
                    server_id: sid,
                    user_id: creds.user_id.clone(),
                    token: creds.auth_token.clone(),
                },
                "",
            ),
        }
    }

    /// Runs the login with a link-supplied SAML token again for its 2FA
    /// round; the result comes back through [`Self::on_link_login`].
    pub(super) fn complete_link_login(
        &mut self,
        sid: &ServerId,
        req: LoginRequest,
    ) -> Task<Message> {
        let a = self.activate_for_login(sid);
        let Some(l) = self.servers.get_mut(sid).and_then(|s| s.login.as_mut()) else {
            return a;
        };
        let s2 = sid.clone();
        let t = l
            .complete_unconfirmed(req)
            .map(move |m| Message::Login(s2.clone(), m));
        Task::batch([a, self.answers(sid, t)])
    }

    /// The login with a server-generated SAML token finished: confirm the
    /// account like a Token link. A 2FA challenge is answered in the regular
    /// dialog, but its result needs the same confirmation: the link is
    /// unauthenticated and the dialog names no account.
    pub(super) fn on_saml_link_login(
        &mut self,
        sid: ServerId,
        credential_token: String,
        r: crate::error::Res<LoginResult>,
    ) -> Task<Message> {
        let live = self
            .servers
            .get(&sid)
            .and_then(|s| s.login.as_ref())
            .is_some_and(|l| l.saml_claim_matches(&credential_token, Instant::now()));
        if !live {
            tracing::info!("SAML login finished without a matching pending login");
            return match &r {
                Ok(res) => self.sign_out_late(&sid, res),
                Err(_) => Task::none(),
            };
        }
        match r {
            Ok(res) => self.on_link_login(sid, res),
            Err(e) if matches!(e.error(), rocketchat::Error::TwoFactorRequired(_)) => {
                self.complete_link_login(&sid, LoginRequest::Saml { credential_token })
            }
            Err(e) => self.toast(
                BannerKind::Error,
                t!("deeplink.token_rejected"),
                e.user_text(),
            ),
        }
    }

    /// The `me` lookup of a Token link finished: ask for confirmation, but only
    /// while the browser login that accepted this exact link is still pending.
    pub(super) fn on_token_user(
        &mut self,
        sid: ServerId,
        creds: Credentials,
        r: crate::error::Res<User>,
    ) -> Task<Message> {
        let live = self
            .servers
            .get(&sid)
            .and_then(|s| s.login.as_ref())
            .is_some_and(|l| l.token_claim_matches(&creds, Instant::now()));
        if !live {
            tracing::info!("token lookup finished without a matching pending login");
            return Task::none();
        }
        let user = match r {
            Ok(u) if u.id == creds.user_id => u,
            Ok(_) => {
                return self.toast(
                    BannerKind::Error,
                    t!("deeplink.token_rejected"),
                    String::new(),
                );
            }
            Err(e) => {
                if e.error().is_transient()
                    && let Some(l) = self.servers.get_mut(&sid).and_then(|s| s.login.as_mut())
                {
                    // The same link may be delivered again.
                    l.release_token(&creds);
                }
                return self.toast(
                    BannerKind::Error,
                    t!("deeplink.token_rejected"),
                    e.user_text(),
                );
            }
        };
        self.drop_token_confirmations(&sid);
        self.confirm_queue.push_back((sid, creds, Box::new(user)));
        Task::none()
    }

    pub(super) fn open_register_handler(&mut self) -> Task<Message> {
        self.modals.push(Modal::RegisterHandler {
            current: None,
            loaded: false,
            busy: false,
            error: None,
            warnings: Vec::new(),
        });
        query_handler_task()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(in crate::app) mod tests {
    use std::sync::Arc;

    use rocketchat::models::LoginServiceConfig;
    use rustket_core::accounts::{SecretPurge, purge_secrets};
    use rustket_core::config::AppConfig;
    use rustket_core::secrets::{MemoryStore, SecretBackend, SecretStore, SwitchableStore};

    use super::*;
    use crate::app::{Flags, SecretsMode};
    use crate::error::Failure;
    use crate::login_mock::{LoginMock, run};
    use crate::message::{ModalMessage, SecretsReady};
    use crate::screens::login::LoginMeta;

    const SERVER: &str = "http://localhost:3000";

    /// One configured server, started with a store reported as `backend`.
    /// With `uid` the store holds that account's secrets; `signed_out`
    /// records them as pending deletions first.
    pub(in crate::app) fn started(
        dir: &std::path::Path,
        uid: Option<&str>,
        signed_out: bool,
        backend: SecretBackend,
    ) -> (App, ServerId, Arc<MemoryStore>) {
        started_with_terms(dir, uid, signed_out, backend, true)
    }

    /// [`started`] with the terms accepted earlier or still pending.
    pub(in crate::app) fn started_with_terms(
        dir: &std::path::Path,
        uid: Option<&str>,
        signed_out: bool,
        backend: SecretBackend,
        accepted: bool,
    ) -> (App, ServerId, Arc<MemoryStore>) {
        let mut cfg = AppConfig::default();
        if accepted {
            crate::legal::accept_terms(&mut cfg);
        }
        let mut entry = ServerEntry::new(SERVER, "Local");
        entry.user_id = uid.map(str::to_owned);
        let sid = cfg.add_server(entry);
        let store = Arc::new(MemoryStore::new());
        let mut tokens = Vec::new();
        if let Some(uid) = uid {
            for key in account_secret_keys(&sid, uid) {
                store.set(&key, "stale").unwrap();
                if signed_out {
                    cfg.mark_secret_deletion(&key);
                }
            }
            tokens.push((sid.clone(), Some("stale".to_owned())));
        }
        cfg.save(dir).unwrap();
        let (mut app, _task) = App::new(Flags {
            config_dir: Some(dir.to_owned()),
            cache_dir: Some(dir.join("cache")),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        let _ = app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(SwitchableStore::new(Box::new(store.clone()), backend, None)),
            tokens,
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        (app, sid, store)
    }

    pub(in crate::app) fn signed_in(app: &App, sid: &ServerId) -> Option<String> {
        app.servers[sid]
            .credentials
            .as_ref()
            .map(|c| c.user_id.clone())
    }

    pub(in crate::app) fn login_result(uid: &str, token: &str) -> LoginResult {
        LoginResult {
            user_id: uid.into(),
            auth_token: token.into(),
            me: Some(User {
                id: uid.into(),
                username: Some(uid.to_lowercase()),
                ..Default::default()
            }),
        }
    }

    // --- plain http --------------------------------------------------------------

    const HTTP: &str = "http://chat.example.org:3000";

    /// The app started from the config in `dir`, with `token` in the store
    /// for its accounts.
    pub(in crate::app) fn started_from(dir: &std::path::Path, token: Option<&str>) -> App {
        let (mut app, _task) = App::new(Flags {
            config_dir: Some(dir.to_owned()),
            cache_dir: Some(dir.join("cache")),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        let tokens = app
            .startup_token_reads()
            .into_iter()
            .map(|(sid, _)| (sid, token.map(str::to_owned)))
            .collect();
        let store = Arc::new(MemoryStore::new());
        let _ = app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(store),
                SecretBackend::Memory,
                None,
            )),
            tokens,
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        app.open_urls = false;
        app
    }

    pub(in crate::app) fn http_config(dir: &std::path::Path, uid: Option<&str>) -> ServerId {
        let mut cfg = AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        let mut entry = ServerEntry::new(HTTP, "Corp");
        entry.user_id = uid.map(str::to_owned);
        let sid = cfg.add_server(entry);
        cfg.save(dir).unwrap();
        sid
    }

    /// Asks for the browser sign-in of `sid`; whether the question came.
    fn asked(app: &mut App, sid: &ServerId) -> bool {
        let _ = app.update(Message::Login(sid.clone(), login::Message::BrowserLogin));
        let l = app.servers[sid].login.as_ref().unwrap();
        assert_ne!(l.overlay().is_some(), l.pending.is_some());
        l.pending.is_none()
    }

    fn answer(app: &mut App, sid: &ServerId, m: login::Message) {
        let _ = app.update(Message::Login(sid.clone(), m));
    }

    fn http_stamp(app: &App, sid: &ServerId) -> u64 {
        app.servers[sid]
            .login
            .as_ref()
            .and_then(|l| l.http_stamp())
            .expect("the question")
    }

    /// A second click where the first one opened the question answers nothing
    /// and saves nothing. The question is armed by the app after a while, and
    /// again from the start when something covered it.
    #[tokio::test]
    async fn a_yes_about_http_counts_after_a_while() {
        use login::Message as L;
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), None);
        let mut app = started_from(dir.path(), None);
        let ask = Message::Login(sid.clone(), L::BrowserLogin);
        let armed = run(app.update(ask));
        let refused = |app: &mut App| {
            answer(app, &sid, L::HttpGoOn);
            let l = app.servers[&sid].login.as_ref().unwrap();
            assert!(l.pending.is_none() && l.overlay().is_some());
            assert_eq!(app.config.server(&sid).unwrap().http_confirmed_url, None);
        };
        refused(&mut app);
        let mut arm = armed.await.unwrap();
        arm.retain(|m| matches!(m, Message::Login(_, L::HttpArm(_))));
        let [arm] = &arm[..] else {
            panic!("one message arms the question: {arm:?}");
        };
        // Covered and uncovered meanwhile.
        let offered = rocketchat::ServerUrl::parse("https://other.example").unwrap();
        app.modals.push(Modal::OfferAddServer { url: offered });
        let _ = app.update(Message::Noop);
        assert_eq!(http_stamp(&app, &sid), 0);
        let _ = app.update(Message::CloseModal);
        let _ = app.update(arm.clone());
        refused(&mut app);
        let stamp = http_stamp(&app, &sid);
        assert_ne!(stamp, 0);
        answer(&mut app, &sid, L::HttpArm(stamp));
        answer(&mut app, &sid, L::HttpGoOn);
        assert!(app.servers[&sid].login.as_ref().unwrap().pending.is_some());
        let kept = &app.config.server(&sid).unwrap().http_confirmed_url;
        assert_eq!(kept.as_deref(), Some(HTTP));
    }

    /// The question about plain http waits while a card stands in the corner,
    /// and its time begins anew when the card goes.
    #[tokio::test]
    async fn a_card_disarms_the_question_about_http() {
        use login::Message as L;
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), None);
        let mut app = started_from(dir.path(), None);
        app.toasts.clear();
        assert!(asked(&mut app, &sid));
        let first = http_stamp(&app, &sid);
        assert_ne!(first, 0);
        answer(&mut app, &sid, L::HttpArm(first));
        let _ = app.toast(BannerKind::Info, "one", "");
        let _ = app.update(Message::Noop);
        answer(&mut app, &sid, L::HttpArm(first));
        answer(&mut app, &sid, L::HttpGoOn);
        let waits = |app: &App| app.servers[&sid].login.as_ref().unwrap().pending.is_none();
        assert!(waits(&app));
        app.toasts.clear();
        let _ = app.update(Message::Noop);
        answer(&mut app, &sid, L::HttpGoOn);
        assert!(waits(&app));
        let second = http_stamp(&app, &sid);
        assert!(second > first);
        answer(&mut app, &sid, L::HttpArm(second));
        answer(&mut app, &sid, L::HttpGoOn);
        assert!(!waits(&app));
    }

    /// The update card stays until it is answered: a sign-in's question counts
    /// with it, and anew when it goes or turns into another card.
    #[cfg(feature = "self-update")]
    #[tokio::test]
    async fn the_update_card_holds_no_question_up() {
        use crate::updater::state::Phase;
        use login::Message as L;
        let release = Arc::new(crate::updater::Release {
            version: semver::Version::new(9, 9, 9),
            tag: "v9.9.9".into(),
            html_url: String::new(),
            notes: String::new(),
            prerelease: false,
            assets: Vec::new(),
            sums: None,
        });
        let phases = || {
            let release = release.clone();
            [
                Phase::Available {
                    release: release.clone(),
                    manual: true,
                },
                Phase::Downloading {
                    release,
                    received: 0,
                    total: 1,
                },
                Phase::Idle,
            ]
        };
        let new_app = |dir: &std::path::Path| {
            let sid = http_config(dir, None);
            let mut app = started_from(dir, None);
            app.toasts.clear();
            (app, sid)
        };

        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = new_app(dir.path());
        assert!(asked(&mut app, &sid));
        for phase in phases() {
            let before = http_stamp(&app, &sid);
            answer(&mut app, &sid, L::HttpArm(before));
            let anew = !matches!(phase, Phase::Available { .. });
            app.updater.phase = phase;
            let _ = app.update(Message::Noop);
            assert_eq!(http_stamp(&app, &sid) > before, anew);
            if anew {
                answer(&mut app, &sid, L::HttpGoOn);
                assert!(app.servers[&sid].login.as_ref().unwrap().pending.is_none());
            }
        }
        for phase in phases().into_iter().take(2) {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, sid) = new_app(dir.path());
            app.updater.phase = phase;
            assert!(asked(&mut app, &sid));
            let stamp = http_stamp(&app, &sid);
            answer(&mut app, &sid, L::HttpArm(stamp));
            answer(&mut app, &sid, L::HttpGoOn);
            assert!(app.servers[&sid].login.as_ref().unwrap().pending.is_some());
        }

        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = new_app(dir.path());
        app.updater.phase = phases()[0].clone();
        app.modals.push(Modal::ConfirmToken {
            server_id: sid,
            credentials: Credentials::new("EVE", "WEB"),
            user: Box::new(login_result("EVE", "WEB").me.unwrap()),
            armed: false,
            stamp: 0,
        });
        let state = |app: &App| match app.modals.last() {
            Some(Modal::ConfirmToken { armed, stamp, .. }) => (*armed, *stamp),
            _ => panic!("the question"),
        };
        let _ = app.update(Message::Noop);
        let (_, first) = state(&app);
        let _ = app.update(Message::ArmConfirm(first));
        assert!(state(&app).0);
        app.updater.phase = Phase::Idle;
        let _ = app.update(Message::Noop);
        let (armed, second) = state(&app);
        assert!(!armed && second > first);
    }

    /// The question of a room under a dialog of the app or of the room: the
    /// first click after the dialog went is no answer.
    #[tokio::test]
    async fn a_covered_question_takes_no_first_click() {
        use crate::room;
        use rocketchat::models::{Room, RoomType, Subscription};
        use rustket_core::Change;
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), Some("U1"));
        let mut app = started_from(dir.path(), Some("T1"));
        let ws = &mut app.servers.get_mut(&sid).unwrap().workspace;
        ws.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "r".into(),
                t: RoomType::Private,
                open: true,
                ..Default::default()
            },
        );
        for on in [true, false] {
            let r = Room {
                id: "r".into(),
                t: RoomType::Private,
                encrypted: Some(on),
                ..Default::default()
            };
            ws.apply_room(Change::Updated, r);
        }
        let epoch = app.servers[&sid].generation;
        let _ = app.open_room(&sid, "r");
        let _ = app.update(Message::Noop);
        let button = t!("e2e.ask_agree").into_owned();
        let dialog = |app: &mut App, m| {
            let m = room::Message::Header(room::header::Message::E2e(m));
            let _ = app.update(Message::Room(sid.clone(), epoch, "r".into(), m));
        };
        for of_the_room in [false, true] {
            if of_the_room {
                use crate::e2e::room::{Dialog, Msg};
                dialog(&mut app, Msg::Open(Dialog::Enable));
            } else {
                app.modals.push(Modal::Shortcuts);
                let _ = app.update(Message::Noop);
            }
            let look = || crate::tree_probe::seen_long(app.view());
            let under = [look(), look()];
            if of_the_room {
                dialog(&mut app, crate::e2e::room::Msg::Cancel);
            } else {
                let _ = app.update(Message::CloseModal);
            }
            let waits = [Duration::ZERO, rustket_ui::widget::SETTLE];
            let clicks: Vec<usize> = under
                .into_iter()
                .zip(waits)
                .map(|(seen, after)| seen.click(app.view(), &button, after).unwrap().len())
                .collect();
            assert_eq!(clicks[0] + 1, clicks[1], "{of_the_room}: {clicks:?}");
        }
    }

    /// Whatever stood over a room and went makes its question count anew, once
    /// each; what comes does not.
    #[tokio::test]
    async fn what_goes_from_over_a_room_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), Some("U1"));
        let mut app = started_from(dir.path(), Some("T1"));
        let _ = app.update(Message::Noop);
        type Do = fn(&mut App, &ServerId);
        let call: Do = |app, sid| {
            let dialog = crate::videoconf::Dialog::Info {
                call_id: "c".into(),
            };
            app.calls.dialog = Some((sid.clone(), dialog));
        };
        let covers: [(&str, Do, Do); 5] = [
            (
                "a dialog",
                |app, _| app.modals.push(Modal::Shortcuts),
                |app, _| app.modals.clear(),
            ),
            ("a call's dialog", call, |app, _| app.calls.dialog = None),
            (
                "the terms",
                |app, _| app.config.accepted_terms = 0,
                |app, _| crate::legal::accept_terms(&mut app.config),
            ),
            (
                "a card",
                |app, _| {
                    let _ = app.toast(BannerKind::Info, "one", "");
                },
                |app, _| app.toasts.clear(),
            ),
            (
                "the E2E dialog",
                |app, sid| {
                    let s = app.servers.get_mut(sid).unwrap();
                    s.e2e.modal = Some(crate::e2e::Modal::EnterPassword {
                        input: Default::default(),
                        busy: false,
                        error: None,
                    });
                },
                |app, sid| app.servers.get_mut(sid).unwrap().e2e.modal = None,
            ),
        ];
        for (what, comes, goes) in covers {
            let before = app.uncovered;
            comes(&mut app, &sid);
            let _ = app.update(Message::Noop);
            assert_eq!(app.uncovered, before, "{what} comes");
            goes(&mut app, &sid);
            for _ in 0..2 {
                let _ = app.update(Message::Noop);
                assert_eq!(app.uncovered, before + 1, "{what} goes");
            }
        }
    }

    /// Escape and the backdrop answer the question with no, at once.
    #[tokio::test]
    async fn escape_closes_the_question_about_http() {
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), None);
        let mut app = started_from(dir.path(), None);
        assert!(asked(&mut app, &sid));
        let Some(dismiss @ Message::Login(_, login::Message::HttpCancel)) = app.overlay().1 else {
            panic!("{:?}", app.overlay().1);
        };
        let _ = app.update(dismiss);
        assert!(app.overlay().0.is_none());
        let l = app.servers[&sid].login.as_ref().unwrap();
        assert!(l.pending.is_none() && !l.http_confirmed());
    }

    /// The account of a browser login that ends with the policy's server is
    /// not asked about any more.
    #[tokio::test]
    async fn a_withdrawn_http_server_drops_the_account_question() {
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), None);
        let mut app = started_from(dir.path(), None);
        let _ = app.set_policy(admin_policy("ManagedServers", HTTP));
        assert!(!asked(&mut app, &sid));
        let link = format!("rocketchat://auth?host={HTTP}&userId=EVE&token=WEB");
        let _ = app.update(Message::DeepLinks(vec![link]));
        let _ = app.update(Message::TokenUser(
            sid.clone(),
            Credentials::new("EVE", "WEB"),
            Ok(login_result("EVE", "WEB").me.unwrap()),
        ));
        assert!(confirmation_shown(&app));
        let _ = app.set_policy(Arc::default());
        let _ = app.update(Message::Noop);
        assert!(!confirmation_shown(&app));
    }

    /// The dialogs that name a server show a long address to its end.
    #[tokio::test]
    async fn a_long_address_in_a_dialog_is_not_cut() {
        let host = format!("chat.example.com.{}.example.net", "a".repeat(60));
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), None);
        let mut app = started_from(dir.path(), None);
        let whole = |app: &App| {
            for width in [240.0, 480.0, 1280.0] {
                let o = crate::tree_probe::overflow(app.overlay().0.unwrap(), width, 700.0);
                let cut: Vec<_> = o.overdrawn.iter().filter(|t| t.contains("chat.")).collect();
                assert!(cut.is_empty(), "at {width}: {cut:?}");
            }
        };
        let link = format!("rocketchat://room?host=http://{host}&rid=R1");
        let _ = app.update(Message::DeepLinks(vec![link]));
        assert!(matches!(
            app.modals.last(),
            Some(Modal::OfferAddServer { .. })
        ));
        whole(&app);
        app.modals.clear();
        let url = rocketchat::ServerUrl::parse(&format!("https://{host}")).unwrap();
        app.servers.get_mut(&sid).unwrap().url = url;
        app.modals.push(Modal::ConfirmToken {
            server_id: sid.clone(),
            credentials: Credentials::new("EVE", "WEB"),
            user: Box::new(login_result("EVE", "WEB").me.unwrap()),
            armed: false,
            stamp: 0,
        });
        whole(&app);
    }

    fn admin_policy(key: &str, value: &str) -> Arc<rustket_core::policy::Policy> {
        use rustket_core::policy::{RawValue, Snapshot, SourceId, Trust, resolve};
        let snap = Snapshot::new(SourceId::Test("admin".into()), Trust::Full)
            .with(key, RawValue::List(vec![RawValue::String(value.into())]));
        Arc::new(resolve(&[snap], &crate::policy::context()))
    }

    /// Only a yes is kept: with the server's entry, over a restart, and it
    /// goes with the entry.
    #[tokio::test]
    async fn the_answer_about_http_is_kept_with_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), None);
        let mut app = started_from(dir.path(), None);
        assert!(asked(&mut app, &sid));
        answer(&mut app, &sid, login::Message::HttpCancel);
        assert_eq!(app.config.server(&sid).unwrap().http_confirmed_url, None);
        assert!(asked(&mut app, &sid));
        let stamp = http_stamp(&app, &sid);
        answer(&mut app, &sid, login::Message::HttpArm(stamp));
        answer(&mut app, &sid, login::Message::HttpGoOn);
        assert!(app.servers[&sid].login.as_ref().unwrap().pending.is_some());
        app.flush_config();
        drop(app);

        let mut app = started_from(dir.path(), None);
        assert!(!asked(&mut app, &sid), "asked after a restart");
        // The same server at another address was not agreed to.
        let other = rocketchat::ServerUrl::parse("http://chat.example.org:3001").unwrap();
        app.servers.get_mut(&sid).unwrap().url = other;
        assert!(!app.http_confirmed(&sid));
        let _ = app.remove_server(&sid);
        app.flush_config();
        let text =
            std::fs::read_to_string(dir.path().join(rustket_core::config::CONFIG_FILE)).unwrap();
        assert!(!text.contains("chat.example.org"), "{text}");
    }

    /// A signed-in account starts as before; signing in again asks.
    #[tokio::test]
    async fn a_signed_in_account_on_http_starts_without_a_question() {
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), Some("U1"));
        let mut app = started_from(dir.path(), Some("T1"));
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("U1"));
        assert!(app.servers[&sid].login.is_none() && app.overlay().0.is_none());
        let _ = app.logged_out(&sid, None);
        assert!(asked(&mut app, &sid));
    }

    /// A server the administrator prescribes is warned of but asks nothing;
    /// one that is only allowed asks, as does one that was prescribed.
    #[tokio::test]
    async fn a_prescribed_http_server_asks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), None);
        let mut app = started_from(dir.path(), None);
        let _ = app.set_policy(admin_policy(
            "AllowedServers",
            "http://chat.example.org:3000",
        ));
        assert!(asked(&mut app, &sid));
        let _ = app.set_policy(admin_policy("ManagedServers", HTTP));
        assert!(app.overlay().0.is_none(), "the question goes");
        assert!(!asked(&mut app, &sid));
        assert_eq!(app.config.server(&sid).unwrap().http_confirmed_url, None);
        let l = app.servers[&sid].login.as_ref().unwrap();
        let warning = t!("login.http_warning").into_owned();
        assert!(crate::tree_probe::texts(l.view()).contains(&warning));
        let _ = app.set_policy(Arc::default());
        assert!(app.servers[&sid].login.as_ref().unwrap().pending.is_none());
        assert!(asked(&mut app, &sid));
    }

    /// A link signs nobody in while the question stands.
    #[tokio::test]
    async fn a_link_does_not_answer_the_question() {
        let dir = tempfile::tempdir().unwrap();
        let sid = http_config(dir.path(), None);
        let mut app = started_from(dir.path(), None);
        assert!(asked(&mut app, &sid));
        for query in [
            "credentialToken=T&credentialSecret=S",
            "type=saml&credentialToken=T",
            "userId=U&token=T",
        ] {
            let link = format!("rocketchat://auth?host={HTTP}&{query}");
            let _ = app.update(Message::DeepLinks(vec![link]));
            let l = app.servers[&sid].login.as_ref().unwrap();
            assert!(!l.busy && l.pending.is_none() && l.overlay().is_some());
            assert!(!l.http_confirmed() && app.modals.is_empty());
        }
    }

    // --- F13 ---------------------------------------------------------------------

    fn totp_required() -> Failure {
        let challenge = rocketchat::TwoFactorChallenge::from_details(Some(
            &serde_json::json!({"method": "totp"}),
        ));
        Failure::from(rocketchat::Error::TwoFactorRequired(challenge))
    }

    fn saml_link(token: &str) -> String {
        format!("rocketchat://auth?host={SERVER}&type=saml&credentialToken={token}")
    }

    /// A pending SAML login that received a link with the attacker's token,
    /// for which the server asked for 2FA; the code was submitted.
    fn saml_link_two_factor(dir: &std::path::Path) -> (App, ServerId) {
        let (mut app, sid, _) = started(dir, None, false, SecretBackend::Memory);
        let l = app
            .servers
            .get_mut(&sid)
            .and_then(|s| s.login.as_mut())
            .unwrap();
        l.meta = Some(LoginMeta {
            site_name: "x".into(),
            show_form: true,
            services: vec![LoginServiceConfig {
                service: Some("saml".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        let _ = app.update(Message::Login(sid.clone(), login::Message::Service(0)));
        let _ = app.update(Message::DeepLinks(vec![saml_link("ATTACKER")]));
        let _ = app.update(Message::SamlLinkLogin(
            sid.clone(),
            "ATTACKER".into(),
            Err(totp_required()),
        ));
        // The login runs again through the login screen, for its 2FA dialog.
        let _ = app.update(Message::Login(
            sid.clone(),
            login::Message::LinkLoginDone(Err(totp_required())),
        ));
        let l = app.servers[&sid].login.as_ref().unwrap();
        assert!(l.two_factor.as_ref().is_some_and(|tf| tf.unconfirmed));
        assert!(l.pending.is_some());
        let _ = app.update(Message::Login(
            sid.clone(),
            login::Message::Code("123456".into()),
        ));
        let _ = app.update(Message::Login(sid.clone(), login::Message::SubmitCode));
        (app, sid)
    }

    fn link_login_done(app: &mut App, sid: &ServerId) {
        let _ = app.update(Message::Login(
            sid.clone(),
            login::Message::LinkLoginDone(Ok(login_result("EVE", "T"))),
        ));
    }

    /// F13: the 2FA round of a link-supplied SAML token ends in the account
    /// confirmation, not in a session.
    #[tokio::test]
    async fn saml_link_login_needs_confirmation_after_two_factor() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = saml_link_two_factor(dir.path());
        link_login_done(&mut app, &sid);
        assert!(signed_in(&app, &sid).is_none(), "2FA alone never signs in");
        let Some(Modal::ConfirmToken {
            credentials, stamp, ..
        }) = app.modals.last()
        else {
            panic!("the account confirmation is shown");
        };
        assert_eq!(credentials.user_id, "EVE");
        let stamp = *stamp;
        // Not armed yet: clicking does nothing.
        let _ = app.update(Message::Modal(ModalMessage::ConfirmToken));
        assert!(signed_in(&app, &sid).is_none());
        let _ = app.update(Message::ArmConfirm(stamp));
        let _ = app.update(Message::Modal(ModalMessage::ConfirmToken));
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("EVE"));
    }

    /// F13: without the pending login that accepted the link (a second link
    /// cancelled it), the 2FA result is dropped.
    #[tokio::test]
    async fn saml_link_login_is_dropped_without_its_pending_login() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = saml_link_two_factor(dir.path());
        let _ = app.update(Message::DeepLinks(vec![saml_link("ATTACKER2")]));
        assert!(app.servers[&sid].login.as_ref().unwrap().pending.is_none());
        link_login_done(&mut app, &sid);
        assert!(signed_in(&app, &sid).is_none());
        assert!(
            !app.modals
                .iter()
                .any(|m| matches!(m, Modal::ConfirmToken { .. }))
        );
    }

    // --- logins nobody uses ------------------------------------------------------

    /// [`saml_link_two_factor`] whose account waits for its confirmation,
    /// on a server of its own.
    async fn unconfirmed_login(dir: &std::path::Path) -> (App, ServerId, LoginMock) {
        let server = LoginMock::start().await;
        let (mut app, sid) = saml_link_two_factor(dir);
        app.servers.get_mut(&sid).unwrap().url = server.url.clone();
        link_login_done(&mut app, &sid);
        assert!(confirmation_shown(&app));
        (app, sid, server)
    }

    fn confirmation_shown(app: &App) -> bool {
        app.modals
            .iter()
            .any(|m| matches!(m, Modal::ConfirmToken { .. }))
    }

    fn logout_of(uid: &str, token: &str) -> crate::login_mock::Seen {
        ("logout".into(), uid.into(), token.into())
    }

    /// A refused confirmation signs out the login the app had obtained.
    #[tokio::test]
    async fn a_refused_login_is_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, mut server) = unconfirmed_login(dir.path()).await;
        run(app.update(Message::CloseModal));
        assert_eq!(server.next().await, logout_of("EVE", "T"));
        run(app.update(Message::Noop));
        server.nothing_more().await;
    }

    /// An accepted one stays signed in.
    #[tokio::test]
    async fn a_confirmed_login_is_not_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, mut server) = unconfirmed_login(dir.path()).await;
        let Some(Modal::ConfirmToken { stamp, .. }) = app.modals.last() else {
            panic!("the account confirmation is shown");
        };
        let stamp = *stamp;
        run(app.update(Message::ArmConfirm(stamp)));
        run(app.update(Message::Modal(ModalMessage::ConfirmToken)));
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("EVE"));
        run(app.update(Message::Noop));
        server.nothing_more().await;
    }

    /// Signing in otherwise signs out the login that still waits, and the
    /// ones that arrive later, but never the one in use.
    #[tokio::test]
    async fn logins_beside_the_one_in_use_are_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, mut server) = unconfirmed_login(dir.path()).await;
        let done = |token: &str| {
            Message::Login(
                sid.clone(),
                login::Message::LoginDone(Ok(login_result("ME", token))),
            )
        };
        run(app.update(done("MINE")));
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("ME"));
        assert_eq!(server.next().await, logout_of("EVE", "T"));
        run(app.update(done("LATE")));
        assert_eq!(server.next().await, logout_of("ME", "LATE"));
        run(app.update(done("MINE")));
        server.nothing_more().await;
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("ME"));
    }

    /// A server the policy suspends while a confirmation waits is not
    /// contacted for it.
    #[tokio::test]
    async fn an_unconfirmed_login_of_a_suspended_server_sends_nothing() {
        use rustket_core::policy::{RawValue, Snapshot, SourceId, Trust, resolve};
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, mut server) = unconfirmed_login(dir.path()).await;
        let snap = Snapshot::new(SourceId::Test("admin".into()), Trust::Full).with(
            "AllowedServers",
            RawValue::List(vec![RawValue::String("other.example".into())]),
        );
        let policy = Arc::new(resolve(&[snap], &crate::policy::context()));
        run(app.set_policy(policy));
        assert!(app.is_suspended(&sid) && !confirmation_shown(&app));
        run(app.update(Message::Noop));
        assert!(app.unconfirmed.is_empty());
        server.nothing_more().await;
    }

    /// The sign-out goes over the server's TLS context of now, not over the one
    /// of the login; only a removed server has no other.
    #[tokio::test]
    async fn an_unconfirmed_login_uses_the_present_certificate_rule() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, _server) = unconfirmed_login(dir.path()).await;
        let now = rocketchat::TlsConfig::new().build().unwrap();
        app.servers.get_mut(&sid).unwrap().tls = now.clone();
        let same =
            |a: &TlsContext, b: &TlsContext| Arc::ptr_eq(&a.client_config(), &b.client_config());
        let u = &app.unconfirmed[0];
        assert!(!same(&u.tls, &now));
        assert!(same(&app.present_tls(u), &now));
        app.servers.remove(&sid);
        let u = &app.unconfirmed[0];
        assert!(same(&app.present_tls(u), &u.tls));
    }

    /// A due try of the sign-in page waits while the window is hidden, and the
    /// form of a page that came by a sign-out takes no cursor by itself.
    #[tokio::test]
    async fn the_sign_in_page_waits_for_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid) = saml_link_two_factor(dir.path());
        app.screen = Screen::Server;
        app.active = Some(sid.clone());
        let on_page = |app: &mut App, m| app.update(Message::Login(sid.clone(), m));
        let unreached = || {
            let e = rocketchat::Error::Timeout("the test");
            login::Message::MetaLoaded(Err(crate::error::Failure::from(e)))
        };
        let meta = LoginMeta {
            show_form: true,
            ..Default::default()
        };
        let answer = login::Message::MetaLoaded(Ok((Default::default(), meta)));

        let _ = app.show_login(&sid, None);
        let _ = on_page(&mut app, unreached());
        app.desktop.hidden = true;
        let _ = on_page(&mut app, login::Message::MetaPauseOver);
        assert_eq!(app.login_shown().units(), 0);
        // Still due: the update that shows the window asks.
        app.desktop.hidden = false;
        assert_eq!(app.login_shown().units(), 1);
        assert_eq!(app.login_shown().units(), 0);

        for signed_out in [false, true] {
            let _ = if signed_out {
                app.logged_out(&sid, Some("force_logout".into()))
            } else {
                app.show_login(&sid, None)
            };
            app.desktop.hidden = true;
            let _ = on_page(&mut app, answer.clone());
            app.desktop.hidden = false;
            let cursor = app.login_shown().units();
            assert_eq!(cursor, usize::from(!signed_out), "{signed_out}");
        }
    }

    #[tokio::test]
    async fn a_poll_of_a_server_that_gets_suspended_is_not_signed_out() {
        use rustket_core::policy::{RawValue, Snapshot, SourceId, Trust, resolve};
        let dir = tempfile::tempdir().unwrap();
        let mut server = LoginMock::start().await;
        let (mut app, sid) = saml_link_two_factor(dir.path());
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let meta = LoginMeta {
            site_name: "x".into(),
            show_form: true,
            services: vec![rocketchat::models::LoginServiceConfig {
                service: Some("saml".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let l = Login::new(sid.clone(), server.url.clone(), tls, Some(meta), None)
            .unwrap()
            .0;
        app.open_urls = false;
        let s = app.servers.get_mut(&sid).unwrap();
        s.url = server.url.clone();
        s.login = Some(l);
        let _poll = run(app.update(Message::Login(sid.clone(), login::Message::Service(0))));
        assert_eq!(server.next().await.0, "login");
        let snap = Snapshot::new(SourceId::Test("admin".into()), Trust::Full).with(
            "AllowedServers",
            RawValue::List(vec![RawValue::String("other.example".into())]),
        );
        let policy = Arc::new(resolve(&[snap], &crate::policy::context()));
        run(app.set_policy(policy));
        assert!(app.is_suspended(&sid));
        assert!(app.servers[&sid].login.is_none());
        server.answers.add_permits(1);
        server.nothing_more().await;
    }

    /// A link's login that finishes after the browser login was given up.
    #[tokio::test]
    async fn a_late_link_login_is_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = LoginMock::start().await;
        let (mut app, sid) = saml_link_two_factor(dir.path());
        app.servers.get_mut(&sid).unwrap().url = server.url.clone();
        let _ = app.update(Message::Login(sid.clone(), login::Message::CancelPending));
        run(app.update(Message::Login(
            sid.clone(),
            login::Message::LinkLoginDone(Ok(login_result("EVE", "T"))),
        )));
        assert_eq!(server.next().await, logout_of("EVE", "T"));
        run(app.update(Message::SamlLinkLogin(
            sid.clone(),
            "ATTACKER".into(),
            Ok(login_result("EVE", "T2")),
        )));
        assert_eq!(server.next().await, logout_of("EVE", "T2"));
        server.nothing_more().await;
        assert!(!confirmation_shown(&app));
    }

    /// The token a Token link carries may be the browser's own session: it is
    /// left alone when it is refused and when it comes too late.
    #[tokio::test]
    async fn the_token_of_a_link_is_never_signed_out() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = LoginMock::start().await;
        let (mut app, sid, _) = started(dir.path(), None, false, SecretBackend::Memory);
        app.servers.get_mut(&sid).unwrap().url = server.url.clone();
        let _ = app.update(Message::Login(sid.clone(), login::Message::BrowserLogin));
        let creds = Credentials::new("EVE", "WEB");
        app.servers
            .get_mut(&sid)
            .and_then(|s| s.login.as_mut())
            .unwrap()
            .claim_token(&creds);
        let user = || login_result("EVE", "WEB").me.unwrap();
        run(app.on_token_user(sid.clone(), creds.clone(), Ok(user())));
        run(app.update(Message::Noop));
        assert!(confirmation_shown(&app));
        run(app.update(Message::CloseModal));
        run(app.on_token_user(sid, creds, Ok(user())));
        assert!(!confirmation_shown(&app));
        server.nothing_more().await;
    }

    // --- F17 ---------------------------------------------------------------------

    /// F17: a token still in the store for an account that signed out (the
    /// store was unreachable then, or the delete failed) is not a login.
    #[tokio::test]
    async fn signed_out_account_is_not_restored_from_a_stale_token() {
        let dir = tempfile::tempdir().unwrap();
        let (app, sid, _) = started(dir.path(), Some("U1"), true, SecretBackend::Keyring);
        assert!(signed_in(&app, &sid).is_none());
        assert!(app.servers[&sid].login.is_some());
        // Without the record the same start restores the session.
        let dir = tempfile::tempdir().unwrap();
        let (app, sid, _) = started(dir.path(), Some("U1"), false, SecretBackend::Keyring);
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("U1"));
    }

    /// A saved account does not start, and links wait, until the terms are
    /// accepted; accepting starts them once, as a normal launch would.
    #[tokio::test]
    async fn saved_account_waits_for_the_terms() {
        use crate::screens::terms::Message as T;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, _) =
            started_with_terms(dir.path(), Some("U1"), false, SecretBackend::Keyring, false);
        assert!(!app.terms_accepted());
        assert!(signed_in(&app, &sid).is_none());
        assert!(app.servers[&sid].spec().is_none(), "no session");
        assert!(app.servers[&sid].login.is_none(), "no login screen");
        assert!(matches!(app.screen, Screen::Loading));
        let _ = app.update(Message::DeepLinks(vec![saml_link("T")]));
        assert_eq!(app.queued_links, [saml_link("T")]);

        let _ = app.update(Message::Terms(T::Accept));
        assert!(app.terms_accepted());
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("U1"));
        assert!(matches!(app.screen, Screen::Server));
        assert!(app.queued_links.is_empty(), "handled");
        // Once: neither a second start nor a second accept restarts it.
        app.servers.get_mut(&sid).unwrap().credentials = None;
        let _ = app.start_workspaces();
        let _ = app.update(Message::Terms(T::Accept));
        assert!(signed_in(&app, &sid).is_none());
        // Links now go straight through.
        let _ = app.update(Message::DeepLinks(vec![saml_link("T2")]));
        assert!(app.queued_links.is_empty());
    }

    /// A settings page opened over the terms (a toast's action) is still
    /// there after accepting them.
    #[tokio::test]
    async fn screen_opened_over_the_terms_stays() {
        use crate::screens::terms::Message as T;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, _) =
            started_with_terms(dir.path(), Some("U1"), false, SecretBackend::Keyring, false);
        let _ = app.update(Message::Go(crate::message::Go::Nav(
            crate::component::Nav::SecretStoreSettings,
        )));
        assert!(matches!(app.screen, Screen::Settings(_)));
        let _ = app.update(Message::Terms(T::Accept));
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("U1"));
        assert!(matches!(app.screen, Screen::Settings(_)));
    }

    /// A notification that shows with the terms accepted shows nothing while
    /// they are pending.
    #[tokio::test]
    async fn no_notification_while_the_terms_wait() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, _) = started(dir.path(), Some("U1"), false, SecretBackend::Keyring);
        app.servers.get_mut(&sid).unwrap().workspace.apply_me(
            serde_json::from_value(
                serde_json::json!({"_id": "U1", "username": "me", "status": "online"}),
            )
            .unwrap(),
        );
        let n: Box<rocketchat::session::DesktopNotification> = Box::new(
            serde_json::from_value(serde_json::json!({
                "title": "bob",
                "text": "hello there",
                "payload": {
                    "_id": "m1", "rid": "r1",
                    "sender": {"_id": "bobid", "username": "bob", "name": "Bob"},
                    "type": "d",
                    "message": {"msg": "hello there"}
                }
            }))
            .unwrap(),
        );
        assert!(app.show_notification(&sid, n.clone(), false).units() > 0);
        app.config.accepted_terms = 0;
        assert_eq!(app.show_notification(&sid, n, false).units(), 0);
    }

    /// The terms accepted before the secret store opened: the accounts
    /// start with it.
    #[tokio::test]
    async fn terms_accepted_before_the_secrets() {
        use crate::screens::terms::Message as T;
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        let mut entry = ServerEntry::new(SERVER, "Local");
        entry.user_id = Some("U1".into());
        let sid = cfg.add_server(entry);
        cfg.save(dir.path()).unwrap();
        let (mut app, _task) = App::new(Flags {
            config_dir: Some(dir.path().to_owned()),
            cache_dir: Some(dir.path().join("cache")),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        let _ = app.update(Message::Terms(T::Accept));
        assert!(signed_in(&app, &sid).is_none());
        let _ = app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(MemoryStore::new()),
                SecretBackend::Keyring,
                None,
            )),
            tokens: vec![(sid.clone(), Some("T1".into()))],
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        assert_eq!(signed_in(&app, &sid).as_deref(), Some("U1"));
    }

    /// A signed-out account whose secrets are purged while the terms wait
    /// is still not restored from the token read at startup.
    #[tokio::test]
    async fn signed_out_account_stays_out_across_the_terms() {
        use crate::screens::terms::Message as T;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, _) =
            started_with_terms(dir.path(), Some("U1"), true, SecretBackend::Keyring, false);
        let keys = account_secret_keys(&sid, "U1").to_vec();
        let _ = app.on_secrets_purged(&keys, None);
        assert!(app.config.pending_secret_deletions.is_empty());
        let _ = app.update(Message::Terms(T::Accept));
        assert!(signed_in(&app, &sid).is_none());
        assert!(app.servers[&sid].login.is_some());
    }

    /// F17: a sign-out stays recorded until the keyring deleted the secrets.
    #[tokio::test]
    async fn sign_out_is_recorded_until_the_keyring_deleted_the_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, store) = started(dir.path(), Some("U1"), false, SecretBackend::File);
        app.config.installation = Some("here".into());
        let mut keys = vec![account_e2e_pending_key(&sid, "U1")];
        keys.extend(account_secret_keys(&sid, "U1"));
        let _ = app.logout(&sid, false);
        assert_eq!(app.config.pending_secret_deletions, keys);
        // A failed delete keeps the record.
        let _ = app.on_secrets_purged(&[], Some("locked".into()));
        assert_eq!(app.config.pending_secret_deletions, keys);
        // A fallback store deletes its copy; the keyring may hold another.
        let p = purge_secrets(&*store, &keys, false);
        assert_eq!(p, SecretPurge::default());
        assert!(keys.iter().all(|k| store.get(k).unwrap().is_none()));
        let _ = app.on_secrets_purged(&p.cleared, p.error);
        assert_eq!(app.config.pending_secret_deletions, keys);
        let p = purge_secrets(&*store, &keys, true);
        assert_eq!(p.cleared, keys);
        let _ = app.on_secrets_purged(&p.cleared, p.error);
        assert!(app.config.pending_secret_deletions.is_empty());
    }

    /// F17: a new login takes its own secrets off the record and puts the
    /// token of the account it replaces on it.
    #[tokio::test]
    async fn login_updates_the_pending_deletions() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, _) = started(dir.path(), Some("U1"), false, SecretBackend::Memory);
        app.config.installation = Some("here".into());
        let _ = app.logout(&sid, false);
        let _ = app.logged_in(&sid, login_result("U2", "T2"), TokenKind::Login);
        let mut of_u1 = vec![account_e2e_pending_key(&sid, "U1")];
        of_u1.extend(account_secret_keys(&sid, "U1"));
        assert_eq!(app.config.pending_secret_deletions, of_u1);
        let _ = app.logged_in(&sid, login_result("U1", "T1"), TokenKind::Login);
        assert_eq!(
            app.config.pending_secret_deletions,
            account_secret_keys(&sid, "U2")
        );
    }

    // --- token writes and purges -------------------------------------------------

    /// A store whose `set` or `delete` waits while held, until the test
    /// releases it.
    #[derive(Default)]
    struct HeldStore {
        inner: MemoryStore,
        state: std::sync::Mutex<Held>,
        released: std::sync::Condvar,
    }

    #[derive(Default)]
    struct Held {
        set: bool,
        delete: bool,
        /// Calls waiting now.
        waiting: usize,
        /// Keys written, in order.
        written: Vec<String>,
        /// `set` fails.
        fail: bool,
        /// Keys asked to delete, in order.
        deleted: Vec<String>,
        /// `delete` fails.
        fail_delete: bool,
    }

    impl HeldStore {
        fn hold(&self, set: bool, delete: bool) {
            let mut h = self.state.lock().unwrap();
            h.set = set;
            h.delete = delete;
        }

        fn release(&self) {
            self.hold(false, false);
            self.released.notify_all();
        }

        fn waiting(&self) -> usize {
            self.state.lock().unwrap().waiting
        }

        fn written(&self, key: &str) -> usize {
            let h = self.state.lock().unwrap();
            h.written.iter().filter(|k| *k == key).count()
        }

        fn deleted(&self, key: &str) -> usize {
            let h = self.state.lock().unwrap();
            h.deleted.iter().filter(|k| *k == key).count()
        }

        fn pass(&self, held: impl Fn(&Held) -> bool) {
            let mut h = self.state.lock().unwrap();
            if held(&h) {
                h.waiting += 1;
                while held(&h) {
                    h = self.released.wait(h).unwrap();
                }
                h.waiting -= 1;
            }
        }
    }

    impl SecretStore for HeldStore {
        fn get(&self, key: &str) -> rustket_core::secrets::Result<Option<String>> {
            self.inner.get(key)
        }
        fn set(&self, key: &str, value: &str) -> rustket_core::secrets::Result<()> {
            self.pass(|h| h.set);
            let mut h = self.state.lock().unwrap();
            if h.fail {
                return Err(rustket_core::secrets::SecretError::Keyring("locked".into()));
            }
            h.written.push(key.to_owned());
            drop(h);
            self.inner.set(key, value)
        }
        fn delete(&self, key: &str) -> rustket_core::secrets::Result<()> {
            self.pass(|h| h.delete);
            let mut h = self.state.lock().unwrap();
            h.deleted.push(key.to_owned());
            if h.fail_delete {
                return Err(rustket_core::secrets::SecretError::Keyring("locked".into()));
            }
            drop(h);
            self.inner.delete(key)
        }
    }

    /// Releases the store when a test ends, also on a failed assertion
    /// (the runtime waits for the blocking threads at its end).
    struct Release(Arc<HeldStore>);

    impl Drop for Release {
        fn drop(&mut self) {
            self.0.release();
        }
    }

    /// One server signed in as `uid` on a keyring that holds its secrets.
    fn started_held(dir: &std::path::Path, uid: &str) -> (App, ServerId, Arc<HeldStore>) {
        let mut cfg = AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        let mut entry = ServerEntry::new(SERVER, "Local");
        entry.user_id = Some(uid.to_owned());
        let sid = cfg.add_server(entry);
        cfg.save(dir).unwrap();
        let store = Arc::new(HeldStore::default());
        for key in account_secret_keys(&sid, uid) {
            store.inner.set(&key, "stale").unwrap();
        }
        let (mut app, _task) = App::new(Flags {
            config_dir: Some(dir.to_owned()),
            cache_dir: Some(dir.join("cache")),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        let _ = app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(store.clone()),
                SecretBackend::Keyring,
                None,
            )),
            tokens: vec![(sid.clone(), Some("stale".to_owned()))],
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        assert!(app.secret_writes.idle());
        (app, sid, store)
    }

    /// Runs the tasks of token writes and purges and hands their results
    /// back to the app, as the iced runtime would.
    #[derive(Default)]
    struct Driver {
        pool: iced::futures::stream::SelectAll<
            iced::futures::stream::BoxStream<'static, iced_runtime::Action<Message>>,
        >,
    }

    impl Driver {
        fn add(&mut self, task: Task<Message>) {
            if let Some(s) = iced_runtime::task::into_stream(task) {
                self.pool.push(s);
            }
        }

        /// Runs the tasks until `done` holds (at most 10 s).
        async fn until(&mut self, app: &mut App, done: impl Fn(&App) -> bool) {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !done(app) {
                assert!(std::time::Instant::now() < deadline, "timed out");
                self.step(app).await;
            }
        }

        /// Runs the tasks for `d`: a window in which something must not
        /// happen.
        async fn run_for(&mut self, app: &mut App, d: std::time::Duration) {
            let end = std::time::Instant::now() + d;
            while std::time::Instant::now() < end {
                self.step(app).await;
            }
        }

        async fn step(&mut self, app: &mut App) {
            use iced::futures::StreamExt;
            let next = tokio::time::timeout(std::time::Duration::from_millis(10), self.pool.next());
            match next.await {
                Ok(Some(iced_runtime::Action::Output(Message::TokenStored(sid, r)))) => {
                    let t = app.on_token_stored(&sid, r);
                    self.add(t);
                }
                Ok(Some(iced_runtime::Action::Output(Message::SecretsPurged(
                    cleared,
                    error,
                    _,
                )))) => {
                    let t = app.on_secrets_purged(&cleared, error);
                    self.add(t);
                }
                Ok(None) => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                Ok(Some(_)) | Err(_) => {}
            }
        }
    }

    /// A purge that read its keys before a login (here: of the sign-out
    /// before it) does not delete the token that login writes.
    #[tokio::test]
    async fn a_purge_started_before_a_login_keeps_its_token() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, store) = started_held(dir.path(), "U1");
        let _release = Release(store.clone());
        let key = secret_key(&sid, "U1");
        let mut d = Driver::default();
        store.hold(false, true);
        let t = app.delete_token(&sid);
        d.add(t);
        d.until(&mut app, |_| store.waiting() == 1).await;
        let t = app.logged_in(&sid, login_result("U1", "FRESH"), TokenKind::Login);
        d.add(t);
        d.run_for(&mut app, std::time::Duration::from_millis(100))
            .await;
        assert_eq!(store.written(&key), 0, "the write waits for the purge");
        store.release();
        d.until(&mut app, |a| {
            a.secret_writes.idle() && store.written(&key) == 1
        })
        .await;
        assert_eq!(store.get(&key).unwrap().as_deref(), Some("FRESH"));
        assert!(app.config.pending_secret_deletions.is_empty());
    }

    /// Signed in, then signed out while the token write runs: the purge of
    /// the sign-out deletes the token once it is written.
    #[tokio::test]
    async fn a_sign_out_during_the_token_write_leaves_no_token() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, store) = started_held(dir.path(), "U1");
        let _release = Release(store.clone());
        let key = secret_key(&sid, "U2");
        let mut d = Driver::default();
        store.hold(true, false);
        let t = app.logged_in(&sid, login_result("U2", "T2"), TokenKind::Login);
        d.add(t);
        d.until(&mut app, |_| store.waiting() == 1).await;
        let t = app.delete_token(&sid);
        d.add(t);
        d.run_for(&mut app, std::time::Duration::from_millis(100))
            .await;
        store.release();
        d.until(&mut app, |a| {
            a.secret_writes.idle() && store.written(&key) == 1
        })
        .await;
        assert_eq!(store.get(&key).unwrap(), None, "no token stays");
        assert!(app.config.pending_secret_deletions.is_empty());
    }

    /// Signed in, then signed out before the token write ran (it waited
    /// behind a purge): the write stores nothing.
    #[tokio::test]
    async fn a_sign_out_before_the_token_write_skips_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, store) = started_held(dir.path(), "U1");
        let _release = Release(store.clone());
        let key = secret_key(&sid, "U2");
        let mut d = Driver::default();
        app.config.mark_secret_deletion("unrelated");
        store.hold(false, true);
        let t = app.purge_pending_secrets();
        d.add(t);
        d.until(&mut app, |_| store.waiting() == 1).await;
        let t = app.logged_in(&sid, login_result("U2", "T2"), TokenKind::Login);
        d.add(t);
        let t = app.delete_token(&sid);
        d.add(t);
        store.release();
        d.until(&mut app, |a| a.secret_writes.idle()).await;
        assert_eq!(store.written(&key), 0, "skipped");
        assert_eq!(store.get(&key).unwrap(), None);
        assert!(app.config.pending_secret_deletions.is_empty());
        // A later login of the same server stores its token again.
        let t = app.logged_in(&sid, login_result("U2", "T3"), TokenKind::Login);
        d.add(t);
        d.until(&mut app, |a| a.secret_writes.idle()).await;
        assert_eq!(store.get(&key).unwrap().as_deref(), Some("T3"));
    }

    /// A failed token write still shows its warning, and the purge asked
    /// for behind it runs then.
    #[tokio::test]
    async fn a_failed_token_write_lets_the_next_one_run() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, store) = started_held(dir.path(), "U1");
        let _release = Release(store.clone());
        let mut d = Driver::default();
        store.hold(true, false);
        let t = app.logged_in(&sid, login_result("U1", "T1"), TokenKind::Login);
        d.add(t);
        d.until(&mut app, |_| store.waiting() == 1).await;
        app.config.mark_secret_deletion("unrelated");
        let t = app.purge_pending_secrets();
        d.add(t);
        let toasts = app.toasts.len();
        store.state.lock().unwrap().fail = true;
        store.release();
        d.until(&mut app, |a| {
            a.secret_writes.idle() && a.config.pending_secret_deletions.is_empty()
        })
        .await;
        assert_eq!(app.toasts.len(), toasts + 1, "the warning");
    }

    /// A second login of another user on the same server while the first
    /// login's token write still waits (no sign-out between, e.g. a token
    /// link): the first token is not left in the store unmarked.
    #[tokio::test]
    async fn a_second_login_before_the_first_write_leaves_no_stale_token() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, store) = started_held(dir.path(), "U0");
        let _release = Release(store.clone());
        let mut d = Driver::default();
        app.config.mark_secret_deletion("unrelated");
        store.hold(false, true);
        let t = app.purge_pending_secrets();
        d.add(t);
        d.until(&mut app, |_| store.waiting() == 1).await;
        let t = app.logged_in(&sid, login_result("U1", "T1"), TokenKind::Login);
        d.add(t);
        let t = app.logged_in(&sid, login_result("U2", "T2"), TokenKind::Login);
        d.add(t);
        store.release();
        d.until(&mut app, |a| a.secret_writes.idle()).await;
        let (k1, k2) = (secret_key(&sid, "U1"), secret_key(&sid, "U2"));
        assert_eq!(store.get(&k2).unwrap().as_deref(), Some("T2"));
        let stale = store.get(&k1).unwrap();
        assert!(
            stale.is_none() || app.config.pending_secret_deletions.contains(&k1),
            "the replaced login's token {stale:?} stays unmarked: pending {:?}",
            app.config.pending_secret_deletions
        );
    }

    /// The task of a login whose server is gone still runs its purge: the
    /// queue does not stall behind it.
    #[tokio::test]
    async fn a_login_of_a_removed_server_does_not_stall_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, sid, store) = started_held(dir.path(), "U1");
        let _release = Release(store.clone());
        app.config.mark_secret_deletion("unrelated");
        let state = app.servers.remove(&sid).unwrap();
        let mut d = Driver::default();
        let t = app.logged_in(&sid, login_result("U1", "T1"), TokenKind::Login);
        d.add(t);
        app.servers.insert(sid.clone(), state);
        let t = app.logged_in(&sid, login_result("U1", "T2"), TokenKind::Login);
        d.add(t);
        d.until(&mut app, |a| a.secret_writes.idle()).await;
        assert_eq!(
            store.get(&secret_key(&sid, "U1")).unwrap().as_deref(),
            Some("T2")
        );
    }

    /// Sign-outs of another workspace never skip this one's token write;
    /// both workspaces end as asked.
    #[tokio::test]
    async fn a_sign_out_of_another_workspace_keeps_this_write() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        let mut a = ServerEntry::new(SERVER, "A");
        a.user_id = Some("UA".to_owned());
        let sa = cfg.add_server(a);
        let mut b = ServerEntry::new("http://localhost:3001", "B");
        b.user_id = Some("UB".to_owned());
        let sb = cfg.add_server(b);
        cfg.save(dir.path()).unwrap();
        let store = Arc::new(HeldStore::default());
        for key in account_secret_keys(&sa, "UA")
            .into_iter()
            .chain(account_secret_keys(&sb, "UB"))
        {
            store.inner.set(&key, "stale").unwrap();
        }
        let (mut app, _task) = App::new(Flags {
            config_dir: Some(dir.path().to_owned()),
            cache_dir: Some(dir.path().join("cache")),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        let _ = app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(store.clone()),
                SecretBackend::Keyring,
                None,
            )),
            tokens: vec![
                (sa.clone(), Some("stale".to_owned())),
                (sb.clone(), Some("stale".to_owned())),
            ],
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        let _release = Release(store.clone());
        let mut d = Driver::default();
        store.hold(false, true);
        let t = app.delete_token(&sb);
        d.add(t);
        d.until(&mut app, |_| store.waiting() == 1).await;
        let t = app.logged_in(&sa, login_result("UA2", "TA"), TokenKind::Login);
        d.add(t);
        let t = app.delete_token(&sb);
        d.add(t);
        store.release();
        d.until(&mut app, |a| a.secret_writes.idle()).await;
        assert_eq!(
            store.get(&secret_key(&sa, "UA2")).unwrap().as_deref(),
            Some("TA")
        );
        assert_eq!(store.get(&secret_key(&sa, "UA")).unwrap(), None);
        for key in account_secret_keys(&sb, "UB") {
            assert_eq!(store.get(&key).unwrap(), None, "{key}");
        }
        assert!(app.config.pending_secret_deletions.is_empty());
    }

    /// A purge queued behind a running one reads the keys left after it:
    /// what the first deleted is not deleted again.
    #[tokio::test]
    async fn a_queued_purge_skips_the_keys_just_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _sid, store) = started_held(dir.path(), "U1");
        let _release = Release(store.clone());
        let mut d = Driver::default();
        app.config.mark_secret_deletion("first");
        store.hold(false, true);
        let t = app.purge_pending_secrets();
        d.add(t);
        d.until(&mut app, |_| store.waiting() == 1).await;
        app.config.mark_secret_deletion("second");
        let t = app.purge_pending_secrets();
        d.add(t);
        store.release();
        d.until(&mut app, |a| {
            a.secret_writes.idle() && a.config.pending_secret_deletions.is_empty()
        })
        .await;
        assert_eq!(store.deleted("first"), 1);
        assert_eq!(store.deleted("second"), 1);
    }

    /// Purges asked for while one runs wait as one: with a store that cannot
    /// delete, the pending key is tried once more, not once per request.
    #[tokio::test]
    async fn purges_asked_for_while_one_runs_are_one() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _sid, store) = started_held(dir.path(), "U1");
        let _release = Release(store.clone());
        let mut d = Driver::default();
        app.config.mark_secret_deletion("key");
        store.state.lock().unwrap().fail_delete = true;
        store.hold(false, true);
        let t = app.purge_pending_secrets();
        d.add(t);
        d.until(&mut app, |_| store.waiting() == 1).await;
        for _ in 0..2 {
            let t = app.purge_pending_secrets();
            d.add(t);
        }
        store.release();
        d.until(&mut app, |a| a.secret_writes.idle()).await;
        assert_eq!(store.deleted("key"), 2);
        assert_eq!(app.config.pending_secret_deletions, ["key"]);
    }
}
