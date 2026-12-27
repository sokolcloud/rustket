//! An answer belongs to the sign-in it was asked in: marked when it is
//! asked for ([`App::answers`]), dropped by [`App::admit`] when that sign-in
//! has ended. What a dropped answer brought that must not stay valid, a
//! login or a new token, is revoked.

use iced::Task;
use rocketchat::{Credentials, ServerUrl, TlsContext};
use rustket_core::ServerId;
use rustket_ui::widget::BannerKind;

use super::App;
use crate::i18n::t;
use crate::message::{Message, Tie};
use crate::screens::account::{self, two_factor::Done};
use crate::screens::{login, settings};

/// Where a removed server was: a token it still sends is revoked there.
pub(super) struct Former {
    pub(super) id: ServerId,
    pub(super) url: ServerUrl,
    tls: TlsContext,
    pub(super) pins: Vec<(String, rocketchat::tls::Fingerprint)>,
    name: String,
}

impl App {
    /// Marks what `task` brings as asked in the present session of `sid`.
    pub(crate) fn answers(&self, sid: &ServerId, task: Task<Message>) -> Task<Message> {
        let (sid, epoch) = (sid.clone(), self.epoch_of(sid));
        task.map(move |m| Message::Answer(sid.clone(), epoch, Box::new(m)))
    }

    /// The session generation of `sid`.
    pub(super) fn epoch_of(&self, sid: &ServerId) -> u64 {
        self.servers.get(sid).map_or(0, |s| s.generation)
    }

    /// Whether `epoch` is of the account signed in to `sid` now.
    pub(super) fn is_current(&self, sid: &ServerId, epoch: u64) -> bool {
        self.servers.get(sid).is_some_and(|s| s.is_current(epoch))
    }

    /// The message to handle, or what is left to do about one that belongs
    /// to an ended sign-in.
    pub(super) fn admit(&mut self, message: Message) -> Result<Message, Task<Message>> {
        match message {
            Message::Answer(sid, epoch, m) => {
                let current = self
                    .servers
                    .get(&sid)
                    .is_some_and(|s| s.is_of_sign_in(epoch));
                if current {
                    return Ok(*m);
                }
                tracing::debug!(server = %sid, "dropping an answer of an old session");
                Err(self.drop_answer(&sid, *m))
            }
            m if m.tie() == Tie::Answer => {
                tracing::error!("dropping an answer that names no session");
                Err(Task::none())
            }
            m => Ok(m),
        }
    }

    fn drop_answer(&mut self, sid: &ServerId, m: Message) -> Task<Message> {
        match m {
            Message::Login(
                _,
                login::Message::LoginDone(Ok(r)) | login::Message::LinkLoginDone(Ok(r)),
            ) => self.sign_out_late(sid, &r),
            Message::Account(_, m) => self.account_answer_unseen(sid, m),
            // The editor of the settings outlives the session: it stops
            // waiting.
            Message::MentionGroupChecked(_, check, _) => {
                let report = settings::MentionCheckReport {
                    issue: Some(settings::MentionIssue::Offline),
                    ..Default::default()
                };
                self.on_settings(settings::Message::Mentions(
                    settings::MentionsMessage::Checked(check.seq, report),
                ))
            }
            _ => Task::none(),
        }
    }

    /// An answer for an account page that is gone: a token made meanwhile is
    /// shown to nobody, so it does not stay valid.
    pub(super) fn account_answer_unseen(
        &mut self,
        sid: &ServerId,
        m: account::Message,
    ) -> Task<Message> {
        match m {
            account::Message::Guarded(_, Ok(Done::Token { name, made })) => {
                self.revoke_unseen(sid, name, made)
            }
            _ => Task::none(),
        }
    }

    /// Revokes personal access token `name` with the token itself, once: the
    /// login that made it may be signed out by now, and removing a token by
    /// its name asks for a second factor. The user is told only when the
    /// token stays.
    fn revoke_unseen(&mut self, sid: &ServerId, name: String, made: Credentials) -> Task<Message> {
        let (place, server) = self.place_of(sid);
        let Some((url, tls)) = place.filter(|_| !self.is_suspended(sid)) else {
            return Task::done(Message::TokenRevoked(name, server, false));
        };
        let revoke = self.revocations.track(login::revoke(url, tls, made));
        Task::perform(revoke, move |r| {
            Message::TokenRevoked(name.clone(), server.clone(), r.is_ok())
        })
    }

    /// Where `sid` is reached, also after it was removed, and its name.
    pub(super) fn place_of(&self, sid: &ServerId) -> (Option<(ServerUrl, TlsContext)>, String) {
        if let Some(s) = self.servers.get(sid) {
            return (Some((s.url.clone(), s.tls.clone())), s.name.clone());
        }
        match self.former.iter().find(|f| f.id == *sid) {
            Some(f) => (Some((f.url.clone(), f.tls.clone())), f.name.clone()),
            None => (None, String::new()),
        }
    }

    /// Keeps where `sid` was, before it goes.
    pub(super) fn remember_place(&mut self, sid: &ServerId) {
        if let Some(s) = self.servers.get(sid) {
            self.former.push(Former {
                id: sid.clone(),
                url: s.url.clone(),
                tls: s.tls.clone(),
                pins: s.pins.clone(),
                name: s.name.clone(),
            });
        }
    }

    pub(super) fn on_token_revoked(
        &mut self,
        name: &str,
        server: &str,
        revoked: bool,
    ) -> Task<Message> {
        if revoked {
            return Task::none();
        }
        self.toast(
            BannerKind::Warning,
            t!("app.token_left_title"),
            t!("app.token_left_body", name = name, server = server),
        )
    }
}

#[cfg(test)]
#[path = "answers_tests.rs"]
pub(super) mod tests;
