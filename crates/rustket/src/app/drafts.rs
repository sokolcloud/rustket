//! App wiring of "Drafts & scheduled" (`crate::drafts`): opening the view in
//! place of the room area, applying its requests to the workspace and the
//! outbox, and the dialog of scheduled messages not sent on time.

use crate::i18n::t;
use iced::{Element, Task};
use rustket_core::ServerId;
use rustket_core::workspace::GoneEdit;
use rustket_ui::widget::BannerKind;

use super::{App, Modal, Screen};
use crate::drafts::missed::{Item, Missed, MissedMsg};
use crate::drafts::{DraftsView, Msg, Out, Refusal};
use crate::later::when::{Kind, Picked, WhenPicker};
use crate::message::{EditTexts, Go, Message};
use crate::workspace::{MainView, ServerState};

/// Rooms that end at once with a notice for each; the corner shows four.
const MAX_GONE_NOTICES: usize = 3;
/// The rooms one notice names.
const MAX_GONE_NAMES: usize = 6;

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// What was typed and not sent, by number.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Lost {
    pub messages: usize,
    pub scheduled: usize,
    pub drafts: usize,
    pub edits: usize,
    /// Failed and running uploads.
    pub files: usize,
}

impl Lost {
    /// What server `sid` holds now, its rooms closed.
    pub fn of(ws: &rustket_core::Workspace, sid: &ServerId) -> Self {
        Self {
            messages: ws.outbox_items().count(),
            scheduled: ws.scheduled().len(),
            // Those the list shows.
            drafts: crate::drafts::drafts(ws).len(),
            edits: ws.kept_edits(),
            files: crate::room::upload::running_names(sid.as_str()).len(),
        }
    }

    /// "messages (2), drafts (1)"; `None` when there is nothing.
    fn list(self) -> Option<String> {
        let parts: Vec<String> = [
            (self.messages, "scheduled.lost_messages"),
            (self.scheduled, "scheduled.lost_scheduled"),
            (self.drafts, "scheduled.lost_drafts"),
            (self.edits, "scheduled.lost_edits"),
            (self.files, "scheduled.lost_files"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, key)| t!(key, count = n).into_owned())
        .collect();
        (!parts.is_empty()).then(|| parts.join(&t!("scheduled.lost_separator")))
    }
}

impl App {
    /// Tells what a sign-out by the server deleted of what was not sent yet.
    /// A toast goes by unseen while the app runs unattended: the login screen
    /// says it too, until the user signs in again.
    pub(crate) fn tell_lost(&mut self, sid: &ServerId, lost: Lost) -> Task<Message> {
        let (Some(list), Some(s)) = (lost.list(), self.servers.get_mut(sid)) else {
            return Task::none();
        };
        let body = t!("scheduled.lost_body", server = s.name.clone(), list = list).into_owned();
        if let Some(l) = s.login.as_mut() {
            l.reason = Some(match l.reason.take() {
                Some(r) => format!("{r} {body}"),
                None => body.clone(),
            });
        }
        self.toast(BannerKind::Warning, t!("scheduled.lost_title"), body)
    }

    /// Tells once what went with a room that ended (left, removed, deleted):
    /// its unsent messages and the edits that were kept or open there, in one
    /// notice for each room, or one for all when there are too many for the
    /// corner. Called once the views of such rooms are closed.
    pub(super) fn tell_gone_with_rooms(&mut self) -> Task<Message> {
        let mut gone: Vec<(String, usize, Vec<String>)> = Vec::new();
        for s in self.servers.values_mut() {
            let first = gone.len();
            let unsent = s.workspace.take_dropped_unsent();
            gone.extend(unsent.into_iter().map(|(room, n)| (room, n, Vec::new())));
            for GoneEdit { room, text } in s.workspace.take_gone_edits() {
                match gone[first..].iter_mut().find(|g| g.0 == room) {
                    Some(g) => g.2.push(text),
                    None => gone.push((room, 0, vec![text])),
                }
            }
        }
        if gone.len() > MAX_GONE_NOTICES {
            let mut rooms: Vec<&str> = gone.iter().map(|g| g.0.as_str()).collect();
            if rooms.len() > MAX_GONE_NAMES {
                rooms.truncate(MAX_GONE_NAMES);
                rooms.push("…");
            }
            let rooms = rooms.join(", ");
            let unsent = gone.iter().map(|g| g.1).sum();
            let edits = gone.into_iter().flat_map(|g| g.2).collect();
            gone = vec![(rooms, unsent, edits)];
        }
        let mut tasks = Vec::new();
        for (room, unsent, edits) in gone {
            let count = edits.len();
            let (title, body) = if unsent == 0 {
                (
                    t!("scheduled.edits_dropped_title"),
                    t!("scheduled.edits_dropped_body", room = room, count = count).into_owned(),
                )
            } else {
                let mut body =
                    t!("scheduled.unsent_dropped_body", room = room, count = unsent).into_owned();
                if count > 0 {
                    body.push(' ');
                    body.push_str(&t!("scheduled.edits_dropped_also", count = count));
                }
                (t!("scheduled.unsent_dropped_title"), body)
            };
            tasks.push(if edits.is_empty() {
                self.toast(BannerKind::Warning, title, body)
            } else {
                self.toast_with_copy(BannerKind::Warning, title, body, edits.join("\n\n"))
            });
        }
        Task::batch(tasks)
    }

    /// The save of `edit` failed (`why`) after its room ended.
    pub(super) fn tell_failed_edit(&mut self, why: &str, edit: GoneEdit) -> Task<Message> {
        let gone = t!("room_composer.edit_room_gone", room = edit.room);
        let title = t!("room_composer.edit_failed");
        self.toast_with_copy(BannerKind::Error, title, format!("{why} {gone}"), edit.text)
    }

    fn toast_with_copy(
        &mut self,
        kind: BannerKind,
        title: impl Into<String>,
        body: String,
        edited: String,
    ) -> Task<Message> {
        let copy = Message::CopyEdits(EditTexts(edited));
        let label = t!("scheduled.edits_dropped_copy");
        self.toast_with_action(kind, title, body, label, copy)
    }

    /// Opens the Drafts & scheduled view of server `sid`. `toggle`: an open
    /// one closes instead.
    pub(super) fn open_drafts(&mut self, sid: &ServerId, toggle: bool) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        if s.login.is_some() || !s.is_logged_in() || s.drafts_dialog_open() {
            return Task::none();
        }
        if s.drafts_view().is_some() {
            if toggle {
                s.close_main_view();
            }
            return Task::none();
        }
        // The open room's composer text counts as its draft right away.
        if let Some(rv) = s.active_room.as_ref().and_then(|r| s.rooms.get(r)) {
            rv.store_drafts(&mut s.workspace);
        }
        s.omni.close_contact_center();
        s.status_menu.open = false;
        s.show_main_view(MainView::Drafts(DraftsView::new()));
        Task::none()
    }

    /// Ctrl/Cmd+Shift+D: the active server's Drafts & scheduled view, toggled.
    pub(super) fn drafts_shortcut(&mut self) -> Task<Message> {
        if !matches!(self.screen, Screen::Server) || self.overlay().0.is_some() {
            return Task::none();
        }
        let Some(sid) = self.active.clone() else {
            return Task::none();
        };
        self.open_drafts(&sid, true)
    }

    pub(super) fn on_drafts(&mut self, sid: ServerId, epoch: u64, m: Msg) -> Task<Message> {
        let morning = self.config.ui.morning_hour();
        let confirm_broad = self.config.ui.confirm_broad_mentions;
        let Some(s) = self.servers.get_mut(&sid).filter(|s| s.is_current(epoch)) else {
            return Task::none();
        };
        let Some(view) = s.main_view.as_mut().and_then(MainView::drafts_mut) else {
            return Task::none();
        };
        let ctx = crate::drafts::UpdateCtx {
            workspace: &s.workspace,
            server: &sid,
            now: chrono::Local::now(),
            morning,
            confirm_broad,
        };
        let outs = view.update(m, &ctx);
        let mut tasks = Vec::new();
        for out in outs {
            tasks.push(self.drafts_out(&sid, out));
        }
        Task::batch(tasks)
    }

    fn drafts_out(&mut self, sid: &ServerId, out: Out) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        match out {
            Out::Close => {
                s.close_main_view();
                Task::none()
            }
            Out::SendNow(id) => {
                let back = send_now(s, &id);
                self.not_sent_toast(back)
            }
            Out::Reschedule(id, at) => {
                s.workspace.reschedule(&id, at);
                Task::none()
            }
            Out::SetText(id, text) => {
                s.workspace.set_scheduled_text(&id, &text);
                Task::none()
            }
            Out::Refused(Refusal::TooLong(max)) => self.toast(
                BannerKind::Error,
                t!("room_composer.too_long_title"),
                crate::teams::count_text(
                    "room_composer.too_long",
                    u64::try_from(max).unwrap_or(u64::MAX),
                ),
            ),
            Out::Refused(Refusal::TooManyBytes) => self.toast(
                BannerKind::Error,
                t!("room_composer.too_long_title"),
                t!("room_composer.cannot_send_too_long"),
            ),
            Out::Refused(Refusal::Command) => self.toast(
                BannerKind::Warning,
                t!("scheduled.no_commands"),
                String::new(),
            ),
            Out::Delete(id) => {
                delete_scheduled(s, &id);
                Task::none()
            }
            Out::Open { rid, tmid } => self.go(Go::Room {
                sid: sid.clone(),
                rid,
                tmid,
            }),
        }
    }

    /// The open Drafts & scheduled view, shown instead of the room area.
    pub(super) fn drafts_screen<'a>(&'a self, s: &'a ServerState) -> Option<Element<'a, Message>> {
        let view = s.drafts_view()?;
        let ctx = crate::drafts::view::Ctx {
            workspace: &s.workspace,
            prefs: &self.config.ui,
            local_now: chrono::Local::now(),
            kept: s.cache.kept_drafts(&s.workspace),
        };
        let (sid, epoch) = (s.id.clone(), s.generation);
        Some(
            view.view(&ctx)
                .map(move |m| Message::Drafts(sid.clone(), epoch, m)),
        )
    }

    /// Scheduled messages turned out missed: the dialog lists them (once
    /// per batch; closing it leaves them in the view).
    pub(crate) fn missed_scheduled(&mut self) {
        if self.modals.iter().any(|m| matches!(m, Modal::Missed(_))) {
            return;
        }
        self.modals.push(Modal::Missed(Missed::default()));
    }

    /// Every missed scheduled message, for the dialog.
    pub(super) fn missed_items(&self) -> Vec<Item> {
        let now = chrono::Local::now();
        let multi = self.servers.values().filter(|s| s.is_logged_in()).count() > 1;
        let mut items = Vec::new();
        for s in self.servers.values().filter(|s| s.is_logged_in()) {
            for e in s.workspace.scheduled().missed() {
                let m = &e.message;
                let mut place = crate::drafts::view::place(
                    &s.workspace,
                    &self.config.ui,
                    &m.rid,
                    m.tmid.as_deref(),
                );
                if multi {
                    place = format!("{place} · {}", s.name);
                }
                items.push(Item {
                    sid: s.id.clone(),
                    id: m.id.clone(),
                    place,
                    when: crate::drafts::view::missed_when(
                        crate::format::moment(e.send_at, now, self.config.ui.clock_24h),
                        e.error.as_deref(),
                    ),
                    preview: crate::drafts::preview(&m.msg, 160),
                    held: e.held,
                });
            }
        }
        items
    }

    pub(super) fn on_missed(&mut self, m: MissedMsg) -> Task<Message> {
        let morning = self.config.ui.morning_hour();
        let Some(Modal::Missed(state)) = self.modals.last_mut() else {
            return Task::none();
        };
        // An entry open in a dialog of Drafts & scheduled (being edited,
        // rescheduled or deleted there) is left to that dialog.
        let free =
            |s: &ServerState, id: &str| s.workspace.scheduled().get(id).is_some_and(|e| !e.held);
        let mut back = None;
        match m {
            MissedMsg::SendNow(sid, id) => {
                if let Some(s) = self.servers.get_mut(&sid).filter(|s| free(s, &id)) {
                    back = send_now(s, &id);
                }
            }
            MissedMsg::Delete(sid, id) => {
                if let Some(s) = self.servers.get_mut(&sid).filter(|s| free(s, &id)) {
                    delete_scheduled(s, &id);
                }
            }
            MissedMsg::Reschedule(sid, id) => {
                let at = self
                    .servers
                    .get(&sid)
                    .and_then(|s| s.workspace.scheduled().get(&id))
                    .map(|e| e.send_at);
                state.reschedule = Some((sid, id, WhenPicker::new(Kind::Schedule, at)));
                return Task::none();
            }
            MissedMsg::Picker(pm) => {
                let Some((_, _, picker)) = state.reschedule.as_mut() else {
                    return Task::none();
                };
                let Some(Picked::At(at)) = picker.update(pm, chrono::Local::now(), morning) else {
                    return Task::none();
                };
                if let Some((sid, id, _)) = state.reschedule.take()
                    && let Some(s) = self.servers.get_mut(&sid)
                {
                    s.workspace.reschedule(&id, at);
                }
            }
            MissedMsg::CancelReschedule => {
                state.reschedule = None;
                return Task::none();
            }
            MissedMsg::DeleteAll => {
                state.confirm_delete_all = true;
                return Task::none();
            }
            MissedMsg::CancelDeleteAll => {
                state.confirm_delete_all = false;
                return Task::none();
            }
            MissedMsg::SendAll | MissedMsg::ConfirmDeleteAll => {
                state.confirm_delete_all = false;
                let send = matches!(m, MissedMsg::SendAll);
                for s in self.servers.values_mut() {
                    let ids: Vec<String> = s
                        .workspace
                        .scheduled()
                        .missed()
                        .iter()
                        .filter(|e| !e.held)
                        .map(|e| e.id().to_owned())
                        .collect();
                    for id in ids {
                        if send {
                            back = send_now(s, &id).or(back);
                        } else {
                            delete_scheduled(s, &id);
                        }
                    }
                }
            }
        }
        if self.missed_items().is_empty() {
            self.modals.retain(|m| !matches!(m, Modal::Missed(_)));
        }
        self.not_sent_toast(back)
    }

    /// Says that a scheduled message of room `back` cannot be sent now.
    fn not_sent_toast(&mut self, back: Option<String>) -> Task<Message> {
        let Some(room) = back else {
            return Task::none();
        };
        let error = t!("cache.waiting_encryption");
        self.toast(
            BannerKind::Error,
            t!("scheduled.failed_title"),
            t!("scheduled.failed_body", room = room, error = error),
        )
    }
}

/// Deletes scheduled message `id`.
fn delete_scheduled(s: &mut ServerState, id: &str) {
    s.workspace.remove_scheduled(id);
    crate::room::composer::poll_reactions_forget(&s.id, id);
}

/// Sends scheduled message `id` now: it becomes a queued outbox entry (sent
/// once the server answers). Returns the room's name when it cannot go and
/// stays with the scheduled ones ([`crate::cache::send_scheduled`]).
fn send_now(s: &mut ServerState, id: &str) -> Option<String> {
    let m = s.workspace.take_scheduled_now(id, now_ms())?.message;
    let rid = m.rid.clone();
    if crate::cache::send_scheduled(s, m) {
        return None;
    }
    let name = s
        .workspace
        .room(&rid)
        .map(|r| r.fname().unwrap_or(r.name()).to_owned());
    Some(name.unwrap_or_default())
}
