//! Sending: messages, edits, slash commands, retries and the outbox requests.

use crate::i18n::t;
use iced::Task;
use rocketchat::models::{OutgoingMessage, RoomType};
pub(super) use rustket_core::permissions::{can_join, needs_join_code};
use rustket_core::send_queue;
use rustket_core::timeline::{DeliveryState, WaitFor};
use rustket_core::{ServerId, Workspace};
use rustket_ui::widget::BannerKind;

use super::cache::{
    cached_commands, cached_members, commands_recently_failed, outbox_finish, outbox_forget,
    outbox_sending, outbox_start, outbox_task, poll_reactions_forget, poll_reactions_set,
    poll_reactions_take,
};
use super::text;
use super::{Composer, FetchFor, Message, PendingItem};
use crate::error::Res;
use crate::room::{Action, Effect, UpdateCtx, upload};

impl Composer {
    /// Enter: saves an edit, runs a slash command or sends the message.
    pub(super) fn send(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if self.is_saving() {
            return Action::none();
        }
        let raw = self.content.text();
        let typed = text::close_code_block(raw.trim());
        // Mention groups expand before anything else looks at the text
        // (length, `@all` confirmation, encryption); slash commands keep
        // their parameters as typed. The editor keeps `@group`, and
        // expanding an expanded text changes nothing, so a send run again
        // (after a confirmation) gives the same text.
        let command = self.editing.is_none()
            && self.quotes.is_empty()
            && text::parse_slash(&typed).is_some()
            && !crate::e2e::outgoing::slash_commands_blocked(ctx.workspace, &self.rid);
        let expanded = if command {
            None
        } else {
            expand_groups(ctx.workspace, ctx.server_id, &self.rid, &typed)
        };
        let added = expanded.as_ref().is_some_and(|e| !e.added.is_empty());
        let text = expanded.map_or_else(|| typed.clone(), |e| e.text);
        let max = ctx.workspace.settings().max_message_size();
        if let Some(ed) = self.editing.clone() {
            if text.is_empty() {
                // Like the web client: an emptied edit asks to delete the message.
                self.confirm_delete = Some(ed.mid);
                return Action::none();
            }
            // The message may have been changed elsewhere since: the answer
            // goes on here.
            if self.save_after_check() {
                return Action::none();
            }
            // Unchanged as typed: no edit, even where a group would expand
            // now (a message sent elsewhere, or before the group existed). An
            // edit whose answer was lost is taken back by a request.
            if typed == ed.original.trim() && !ed.maybe_saved {
                self.cancel_edit();
                return Action::task(self.focus());
            }
            // Checked again where the edit goes out (whatever opened it), on
            // the message as it was opened and as the room holds it now: an
            // edit of a shortened message would save its kept part over the
            // original. The edit stays open with the text.
            let now_held =
                super::find_message(ctx.workspace, &self.rid, self.tmid.as_deref(), &ed.mid);
            if crate::e2e::room::too_long_to_edit(&ed.message)
                || now_held.is_some_and(crate::e2e::room::too_long_to_edit)
            {
                return Action::effect(error_toast(
                    t!("room_composer.cannot_edit_too_long").into_owned(),
                ));
            }
            if text::too_long(&text, max) {
                return Action::effect(too_long(max));
            }
            if text::too_many_bytes(&text) {
                return Action::effect(too_many_bytes());
            }
            if !crate::e2e::outgoing::typed_may_leave(ctx.workspace) {
                return Action::effect(not_loaded());
            }
            let rid = self.rid.clone();
            // Encrypted messages are edited encrypted (never with plaintext).
            // The text is kept until the server has answered.
            let enc =
                match crate::e2e::outgoing::prepare_edit(ctx.workspace, &rid, &ed.message, &text) {
                    Some(Err(e)) => return Action::effect(error_toast(e)),
                    Some(Ok(enc)) => Some(enc),
                    None => None,
                };
            let number = self.saving(raw, text.clone(), ctx.workspace);
            let task = Task::batch([
                ctx.rest_task(
                    move |rest| crate::e2e::outgoing::update_message(rest, rid, ed.mid, text, enc),
                    move |r| Message::Updated(number, r.map(Box::new)),
                ),
                Self::watch_save(number),
                self.focus(),
            ]);
            // The server notifies nobody of an edit.
            let effects = added
                .then(|| {
                    Effect::Toast(
                        BannerKind::Info,
                        t!("mention_groups.edit_no_notify").into_owned(),
                        String::new(),
                    )
                })
                .into_iter()
                .collect();
            return Action { task, effects };
        }
        // Quotes need some text, as in the web client; forwarded messages
        // may go without a comment.
        if text.is_empty() && !self.quotes.iter().any(|q| q.forwarded) {
            return Action::none();
        }
        // An encrypted room without its key: nothing goes out (§7.6).
        if matches!(
            crate::e2e::outgoing::mode(ctx.workspace, &self.rid),
            crate::e2e::outgoing::Mode::Blocked
        ) {
            return Action::effect(error_toast(crate::e2e::outgoing::blocked_text(
                ctx.workspace,
                &self.rid,
            )));
        }
        // Slash commands do not run in rooms that must stay encrypted (§2.1).
        let is_command = self.quotes.is_empty()
            && text::parse_slash(&text).is_some()
            && !crate::e2e::outgoing::slash_commands_blocked(ctx.workspace, &self.rid);
        if is_command && !crate::e2e::outgoing::typed_may_leave(ctx.workspace) {
            self.schedule_at = None;
            return Action::effect(not_loaded());
        }
        if is_command && self.schedule_at.is_some() {
            // A command runs now or not at all; the text stays.
            self.schedule_at = None;
            return Action::effect(Effect::Toast(
                BannerKind::Warning,
                t!("scheduled.no_commands").into_owned(),
                String::new(),
            ));
        }
        if is_command
            && let Some((name, _)) = text::parse_slash(&text)
            && let Some(list) = cached_commands(ctx.server_id)
            && !list.iter().any(|c| c.command == name)
            && !ctx
                .workspace
                .settings()
                .bool_or("Message_AllowUnrecognizedSlashCommand", false)
        {
            // Like the web: an unknown command is not posted (it may carry
            // private parameters); the text stays for a fix.
            return Action::effect(Effect::Toast(
                BannerKind::Warning,
                t!("room_composer.no_such_command", command = name).into_owned(),
                String::new(),
            ));
        }
        if is_command && cached_commands(ctx.server_id).is_none() {
            // The text stays in the editor until the command list is known.
            if self.commands_loading {
                return Action::none();
            }
            if ctx.session.is_none() || commands_recently_failed(ctx.server_id) {
                return Action::effect(commands_unavailable());
            }
            self.commands_loading = true;
            return Action::task(load_commands(ctx, Some(text)));
        }
        if !is_command && let Some(ask) = self.ask_broad(&text, ctx) {
            return ask;
        }
        let permalinks: Vec<String> = self
            .quotes
            .iter()
            .map(|q| permalink(ctx.workspace, ctx.server, &q.rid, &q.mid))
            .collect();
        let full = match rustket_core::compose::outgoing(&text, &permalinks, max) {
            Ok(full) => full,
            Err(max) => return Action::effect(too_long(max)),
        };
        // Refused before anything is cleared: the text stays in the editor.
        // In an encrypted room the encrypted form must fit as well.
        if text::too_many_bytes(&full)
            || crate::e2e::outgoing::too_large(ctx.workspace, &self.rid, &full)
        {
            return Action::effect(too_many_bytes());
        }
        self.quotes.clear();
        // The sent text does not come back by undo.
        self.reset_text("", 0..0);
        self.popup = None;
        self.draft_stamp += 1;
        self.draft_since = None;
        ctx.workspace.take_draft(&self.rid, self.tmid.as_deref());
        let stop = self.typing.on_send();
        let typing = self.typing_task(stop, ctx);
        let capped = added && encrypted_mentions_capped(ctx.workspace, &self.rid, &full);
        let mut action = if let Some(at) = self.schedule_at.take() {
            self.schedule_text(full, at, ctx)
        } else if is_command {
            self.dispatch_text(full, raw, ctx)
        } else {
            Action::task(self.send_text(full, ctx))
        };
        if capped {
            action.effects.push(Effect::Toast(
                BannerKind::Warning,
                t!("mention_groups.e2e_cap", max = MAX_ENCRYPTED_MENTIONS).into_owned(),
                String::new(),
            ));
        }
        Action {
            task: Task::batch([action.task, typing]),
            effects: action.effects,
        }
    }

    /// Runs `/command` when the server knows it, otherwise sends the text.
    /// `raw`: the line as typed, given back when the command fails.
    fn dispatch_text(
        &mut self,
        text: String,
        raw: String,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        if let Some((name, params)) = text::parse_slash(&text)
            && cached_commands(ctx.server_id).is_some_and(|c| c.iter().any(|c| c.command == name))
        {
            return Action::effect(self.run_command(name, params, raw, ctx));
        }
        Action::task(self.send_text(text, ctx))
    }

    /// `commands.run`, run by the UIKit controller at app level (§7) so its
    /// result does not depend on this view staying open.
    fn run_command(
        &self,
        name: String,
        params: String,
        typed: String,
        ctx: &UpdateCtx<'_>,
    ) -> Effect {
        let app_id = cached_commands(ctx.server_id).and_then(|c| {
            c.iter()
                .find(|c| c.command == name)
                .and_then(|c| c.app_id.clone())
        });
        Effect::UiKit(Box::new(crate::uikit::commands::request(
            &self.rid,
            self.tmid.as_deref(),
            name,
            params,
            typed,
            app_id,
        )))
    }

    /// Sends a poll from the "Create poll" dialog. The question and options
    /// are typed text: mention groups expand and `@all` / `@here` ask
    /// first, as for a message. `reactions` are added once it is sent.
    pub(super) fn send_poll(
        &mut self,
        text: String,
        reactions: Vec<&'static str>,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        if matches!(
            crate::e2e::outgoing::mode(ctx.workspace, &self.rid),
            crate::e2e::outgoing::Mode::Blocked
        ) {
            return Action::effect(error_toast(crate::e2e::outgoing::blocked_text(
                ctx.workspace,
                &self.rid,
            )));
        }
        let text =
            expand_groups(ctx.workspace, ctx.server_id, &self.rid, &text).map_or(text, |e| e.text);
        let max = ctx.workspace.settings().max_message_size();
        if text::too_long(&text, max) {
            return Action::effect(too_long(max));
        }
        if text::too_many_bytes(&text)
            || crate::e2e::outgoing::too_large(ctx.workspace, &self.rid, &text)
        {
            return Action::effect(too_many_bytes());
        }
        if let Some(ask) = self.ask_broad(&text, ctx) {
            self.broad_poll = Some((text, reactions));
            return ask;
        }
        self.poll = None;
        let m = ctx
            .workspace
            .new_local_message(&self.rid, &text, self.tmid.as_deref(), self.tshow);
        if !reactions.is_empty() {
            poll_reactions_set(ctx.server_id, &m.id, reactions);
        }
        Action::task(Task::batch([send_new(ctx, m), self.focus()]))
    }

    /// Sends a new message ([`send_new`]).
    fn send_text(&mut self, text: String, ctx: &mut UpdateCtx<'_>) -> Task<Message> {
        let m = ctx
            .workspace
            .new_local_message(&self.rid, &text, self.tmid.as_deref(), self.tshow);
        send_new(ctx, m)
    }

    /// Keeps the message to send at `at` (UTC ms) instead of now
    /// (`rustket_core::scheduled`); it is not shown in the timeline until it
    /// goes out.
    fn schedule_text(&mut self, text: String, at: i64, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let m = ctx
            .workspace
            .new_local_message(&self.rid, &text, self.tmid.as_deref(), self.tshow);
        ctx.workspace.schedule_message(m, at);
        let time = crate::format::moment(at, chrono::Local::now(), ctx.prefs.clock_24h);
        Action {
            task: self.focus(),
            effects: vec![Effect::Toast(
                BannerKind::Success,
                t!("scheduled.toast", time = time).into_owned(),
                String::new(),
            )],
        }
    }

    /// Pending message `id` this composer owns: the thread composer only
    /// replies of its thread, the room composer any message of the room (a
    /// thread reply shown in the room while its thread is closed).
    fn owned_pending(&self, ws: &Workspace, id: &str) -> Option<PendingItem> {
        ws.pending_messages(&self.rid)
            .into_iter()
            .find(|i| i.message.id == id)
            .filter(|i| self.tmid.is_none() || i.message.tmid == self.tmid)
            .map(|i| (i.message.clone(), i.state.clone()))
    }

    /// "Retry" of a failed message, "Send now" of a waiting one: the queue of
    /// unsent messages (`crate::cache`) sends it right away, after looking up
    /// whether an unanswered send of it arrived.
    pub(super) fn retry(&mut self, id: &str, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let Some((m, DeliveryState::Failed { waiting, .. })) =
            self.owned_pending(ctx.workspace, id)
        else {
            return Action::none();
        };
        // An outbox row from before the byte limit stays failed (and whole).
        if text::too_many_bytes(&m.msg) {
            return Action::effect(too_many_bytes());
        }
        // Unencrypted into an encrypted room only when its row said so.
        ctx.workspace.note_send_now(
            id,
            matches!(waiting, Some(WaitFor::RoomKey | WaitFor::Consent)),
        );
        let waiting = waiting.unwrap_or(WaitFor::Connection);
        ctx.workspace
            .mark_pending_waiting(&self.rid, m.tmid.as_deref(), id, waiting);
        Action::none()
    }

    pub(super) fn pending_tmid(&self, ws: &Workspace, id: &str) -> Option<String> {
        ws.pending_messages(&self.rid)
            .into_iter()
            .find(|i| i.message.id == id)
            .and_then(|i| i.message.tmid.clone())
            .or_else(|| self.tmid.clone())
    }

    /// Drops a pending (failed) message (see [`Self::owned_pending`]).
    pub(super) fn discard(&mut self, id: &str, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if let Some((m, _)) = self.owned_pending(ctx.workspace, id) {
            ctx.workspace
                .discard_pending(&self.rid, m.tmid.as_deref(), id);
            poll_reactions_forget(ctx.server_id, id);
        }
        Action::none()
    }
}

/// Mentions an encrypted message lists in plaintext (the rest notify nobody).
const MAX_ENCRYPTED_MENTIONS: usize = rocketchat::e2e::MAX_MENTIONS;

/// Whether `text` sent to `rid` goes out encrypted with more user mentions
/// than its plaintext mention list holds.
fn encrypted_mentions_capped(ws: &Workspace, rid: &str, text: &str) -> bool {
    let crate::e2e::outgoing::Mode::Encrypt(_) = crate::e2e::outgoing::mode(ws, rid) else {
        return false;
    };
    let settings = crate::e2e::outgoing::settings(ws);
    settings.mentions
        && rocketchat::e2e::e2e_user_mention_count(
            text,
            &settings.username_pattern,
            &crate::e2e::outgoing::is_group(ws),
        ) > MAX_ENCRYPTED_MENTIONS
}

/// `text` with the account's mention groups expanded for room `rid`
/// ([`rustket_core::mention_groups::expand`]); `None` when it has none. A
/// token that names a known user of the room (a member, the DM partner) is
/// left alone.
pub(crate) fn expand_groups(
    ws: &Workspace,
    server: &ServerId,
    rid: &str,
    text: &str,
) -> Option<rustket_core::mention_groups::Expanded> {
    let groups = ws.mention_groups();
    if groups.is_empty() {
        return None;
    }
    let members = cached_members(server, rid);
    let is_user = |name: &str| {
        members
            .as_ref()
            .is_some_and(|list| list.iter().any(|m| m.username.as_deref() == Some(name)))
            || ws
                .room(rid)
                .is_some_and(|e| e.room_type() == RoomType::Direct && e.name() == name)
    };
    let opts = rustket_core::mention_groups::ExpandOptions {
        me: ws.username(),
        is_user: &is_user,
    };
    rustket_core::mention_groups::expand(text, groups, &opts)
}

/// Permalink of message `mid` of room `rid` (quote links).
fn permalink(ws: &Workspace, server: &rocketchat::ServerUrl, rid: &str, mid: &str) -> String {
    rustket_core::compose::message_link(ws, server, rid, mid)
}

pub(super) fn error_toast(body: String) -> Effect {
    Effect::Toast(
        BannerKind::Error,
        t!("room_composer.error").into_owned(),
        body,
    )
}

/// Something typed that cannot wait, before the server's rooms are there
/// (`outgoing::typed_may_leave`): its text stays where it is.
pub(super) fn not_loaded() -> Effect {
    Effect::Toast(
        BannerKind::Warning,
        t!("room_composer.not_loaded").into_owned(),
        String::new(),
    )
}

fn too_long(max: usize) -> Effect {
    Effect::Toast(
        BannerKind::Error,
        t!("room_composer.too_long_title").into_owned(),
        crate::teams::count_text(
            "room_composer.too_long",
            u64::try_from(max).unwrap_or(u64::MAX),
        ),
    )
}

/// Over the byte limit of [`text::too_many_bytes`].
pub(crate) fn too_many_bytes() -> Effect {
    Effect::Toast(
        BannerKind::Error,
        t!("room_composer.too_long_title").into_owned(),
        t!("room_composer.cannot_send_too_long").into_owned(),
    )
}

pub(super) fn commands_unavailable() -> Effect {
    Effect::Toast(
        BannerKind::Error,
        t!("room_composer.command_failed").into_owned(),
        t!("room_composer.commands_unavailable").into_owned(),
    )
}

pub(super) fn load_commands(ctx: &UpdateCtx<'_>, pending: Option<String>) -> Task<Message> {
    ctx.rest_task(
        |rest| async move { rest.commands_list().await },
        move |r| Message::CommandsLoaded(r, pending),
    )
}

pub(super) fn fetch(ctx: &UpdateCtx<'_>, mid: String, purpose: FetchFor) -> Task<Message> {
    ctx.rest_task(
        move |rest| async move { rest.get_message(&mid).await },
        move |r| Message::Fetched(purpose, r.map(Box::new)),
    )
}

/// Applies a `chat.sendMessage` result to the outbox message `id` (reply
/// in thread `tmid`). A failure in passing leaves it to the queue of unsent
/// messages (`crate::cache`), a refusal to the user.
pub(super) fn apply_send_result(
    ws: &mut Workspace,
    rid: &str,
    tmid: Option<&str>,
    id: &str,
    r: Res<Box<rocketchat::models::Message>>,
) {
    match r {
        Ok(m) => ws.apply_message(*m),
        Err(e) => {
            tracing::warn!(error = %e, "chat.sendMessage failed");
            // Also of one left to the user: "Retry" looks it up first then.
            if e.error().may_have_arrived() {
                ws.note_unanswered(id);
            }
            if e.error().is_passing() {
                let now = chrono::Utc::now().timestamp_millis();
                send_queue::failed_in_passing(ws, rid, tmid, id, e.error(), now);
            } else {
                ws.mark_pending_failed(rid, tmid, id, &e.send_text());
            }
        }
    }
}

/// Results for a composer that is gone (a thread view closed or replaced,
/// or the room closed, while a message or an upload was running): the message
/// settles in the workspace, the upload and the edit report their outcome.
pub fn orphan_result(m: Message, server: &ServerId, rid: &str, ws: &mut Workspace) -> Vec<Effect> {
    match m {
        Message::Sent(id, r) => {
            outbox_forget(server, &id);
            let tmid = ws
                .pending_messages(rid)
                .into_iter()
                .find(|i| i.message.id == id)
                .and_then(|i| i.message.tmid.clone());
            apply_send_result(ws, rid, tmid.as_deref(), &id, r);
            Vec::new()
        }
        Message::Upload(u) => upload::orphan_result(u, ws).into_iter().collect(),
        Message::Updated(number, r) => super::edits::settle(number, r, ws).into_iter().collect(),
        Message::KeptChecked(mid, _) => super::edits::not_asked(&mid, ws).into_iter().collect(),
        Message::PollReacted(Err(e)) => vec![Effect::Toast(
            BannerKind::Error,
            t!("poll.reactions_failed").into_owned(),
            e.user_text(),
        )],
        _ => Vec::new(),
    }
}

/// Adds a new message to the outbox and sends it. It waits in the queue of
/// unsent messages (`crate::cache`) while there is no session to send it with
/// or only the saved rooms are there (one may have been encrypted since), and
/// behind an earlier message of its room that is there or on its way, so that
/// one whose connection breaks does not arrive after it; behind one on its way
/// it goes out as soon as that one is sent ([`Workspace::note_behind`]).
fn send_new(ctx: &mut UpdateCtx<'_>, m: rocketchat::models::Message) -> Task<Message> {
    let sid = ctx.server_id;
    let last = send_queue::ahead_of(ctx.workspace, &m, |id| outbox_sending(sid, id));
    ctx.workspace.add_pending(m.clone());
    if last.is_some()
        || ctx.session.is_none()
        || !crate::e2e::outgoing::typed_may_leave(ctx.workspace)
    {
        let waiting = if let Some(last) = last {
            ctx.workspace.note_behind(&m.id, &last);
            WaitFor::InFlight
        } else {
            WaitFor::Connection
        };
        ctx.workspace
            .mark_pending_waiting(&m.rid, m.tmid.as_deref(), &m.id, waiting);
        return Task::none();
    }
    send_task(ctx, m)
}

/// Sends an outbox message. The result is recorded in `OUTBOX` when the
/// request finishes, even if the room was closed meanwhile; a poll's option
/// reactions are added after a successful send, also without the view. Once
/// the connection was made anew the queue of unsent messages gives up a send
/// that still has no answer, and takes the message over (`crate::cache`).
fn send_task(ctx: &UpdateCtx<'_>, m: rocketchat::models::Message) -> Task<Message> {
    let id = m.id.clone();
    let connection = ctx.workspace.connection_number();
    let number = outbox_start(ctx.server_id, &m.rid, &id, connection);
    let server = ctx.server_id.clone();
    let sid = ctx.server_id.clone();
    let mid = id.clone();
    let rest = ctx.session.map(|h| h.rest().clone());
    // Encrypted rooms: encrypted at send time with the current room key.
    let enc = crate::e2e::outgoing::prepare_send(ctx.workspace, &m);
    let out = OutgoingMessage {
        id: Some(m.id),
        rid: m.rid,
        msg: m.msg,
        tmid: m.tmid,
        tshow: m.tshow,
        ..Default::default()
    };
    let task = ctx.rest_task(
        move |rest| crate::e2e::outgoing::send_outgoing(rest, out, enc),
        move |r| {
            let r = r.map(Box::new);
            outbox_finish(&server, &id, number, Some(&r)).then(|| Message::Sent(id, r))
        },
    );
    let (task, handle) = task.abortable();
    outbox_task(ctx.server_id, &mid, number, handle);
    task.then(move |sent| {
        let Some(sent) = sent else {
            return Task::none();
        };
        let react = rest
            .clone()
            .and_then(|rest| reactions_after(&sid, &sent).map(|(id, l)| (rest, id, l)));
        match react {
            Some((rest, id, list)) => Task::batch([
                Task::done(sent),
                Task::perform(add_reactions(rest, id, list), |r| {
                    Message::PollReacted(r.map_err(crate::error::Failure::from))
                }),
            ]),
            None => Task::done(sent),
        }
    })
}

/// The option reactions to add after `sent`, a successful send of a poll
/// (taken: added once). A failed send keeps them for the retry.
pub(super) fn reactions_after(
    server: &ServerId,
    sent: &Message,
) -> Option<(String, Vec<&'static str>)> {
    match sent {
        Message::Sent(id, Ok(_)) => poll_reactions_take(server, id).map(|l| (id.clone(), l)),
        _ => None,
    }
}

/// Adds `reactions` to message `mid` one by one (a poll's options), waiting
/// out rate limits (`chat.react` allows 10 a minute by default).
pub(crate) async fn add_reactions(
    rest: rocketchat::RestClient,
    mid: String,
    reactions: Vec<&'static str>,
) -> rocketchat::Result<()> {
    for emoji in reactions {
        let mut waits = 0;
        loop {
            match rest.react(&mid, emoji, Some(true)).await {
                Ok(()) => break,
                Err(rocketchat::Error::RateLimited { retry_after, .. }) if waits < 3 => {
                    waits += 1;
                    let d = retry_after
                        .unwrap_or(std::time::Duration::from_secs(10))
                        .min(std::time::Duration::from_secs(60));
                    tokio::time::sleep(d).await;
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A channel whose name the gate dropped links by its rid (the core's
    /// one permalink builder, which "Copy link" uses too).
    #[test]
    fn quote_permalink_of_a_room_without_name_uses_the_rid() {
        let mut ws = Workspace::new();
        let room: rocketchat::models::Room = serde_json::from_value(serde_json::json!({
            "_id": "r1", "t": "c", "name": "n".repeat(17 * 1024)
        }))
        .unwrap();
        assert!(room.bounded.name_over);
        ws.apply_room(rustket_core::Change::Inserted, room);
        let server = rocketchat::ServerUrl::parse("http://x").unwrap();
        assert_eq!(
            permalink(&ws, &server, "r1", "m1"),
            "http://x/channel/r1?msg=m1"
        );
    }
}
