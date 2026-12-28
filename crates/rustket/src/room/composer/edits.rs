//! Edits: opened, saved, and kept with their text while the server has not
//! taken it (`rustket_core::workspace::KeptEdit`).

use std::sync::atomic::{AtomicU64, Ordering};

use crate::i18n::t;
use iced::widget::{column, container, scrollable};
use iced::{Element, Length, Task};
use rocketchat::models::Message as RcMessage;
use rustket_core::Workspace;
use rustket_core::actions::{EditBlock, edit_source, plain_edit_block};
use rustket_core::permissions::{self, ActionBlock};
use rustket_core::workspace::{KeptEdit, SaveEnd};
use rustket_ui::theme::SPACE_1;
use rustket_ui::widget::BannerKind;

use super::send::error_toast;
use super::{Composer, Editing, Message, find_message, from_saved, text};
use crate::e2e::outgoing::Mode;
use crate::error::Res;
use crate::room::{Action, Effect, UpdateCtx};

/// Numbers of the requests that save an edit, unique in the process.
static NEXT_SAVE: AtomicU64 = AtomicU64::new(1);

/// A kept edit as it was opened again ([`Composer::reopen_kept`]).
pub(super) struct Reopened {
    mid: String,
    text: String,
    sent: Option<String>,
    /// The server was asked for its copy; else the failure comes at once.
    asked: bool,
    /// Enter was pressed meanwhile: it is saved after the answer.
    save: bool,
}

/// Height of the lines of kept edits; more of them scroll.
const MAX_LINES_HEIGHT: f32 = 120.0;

/// `text`, which was not carried out, in front of what was typed since.
pub(crate) fn in_front(text: &str, now: &str) -> String {
    if now.trim().is_empty() || now.trim() == text.trim() {
        text.to_owned()
    } else {
        format!("{text}\n{now}")
    }
}

/// The request that saves an edit was answered while no composer waits for
/// it: a text that was not saved is kept, and the person is told.
pub(super) fn settle(number: u64, r: Res<Box<RcMessage>>, ws: &mut Workspace) -> Option<Effect> {
    match r {
        Ok(m) => {
            ws.kept_edit_answered(number, SaveEnd::Saved);
            ws.apply_message(*m);
            None
        }
        Err(e) => {
            let end = if e.error().may_have_arrived() {
                SaveEnd::Unknown
            } else {
                SaveEnd::Refused
            };
            let kept = ws.kept_edit_answered(number, end);
            let kept = kept.then_some("room_composer.edit_kept");
            Some(not_saved(&e.user_text(), kept))
        }
    }
}

/// The check of message `mid` ended while no composer waits for it: an edit
/// that was to be saved then waits for its room.
pub(super) fn not_asked(mid: &str, ws: &mut Workspace) -> Option<Effect> {
    ws.kept_edit_not_asked(mid)
        .then(|| not_saved("", Some("room_composer.edit_kept")))
}

/// `kept`: the sentence that says what became of the text, if it does not only
/// stand in the editor again.
fn not_saved(why: &str, kept: Option<&str>) -> Effect {
    let kept = kept.map(|key| t!(key).into_owned()).unwrap_or_default();
    let body = format!("{why} {kept}").trim().to_owned();
    Effect::Toast(
        BannerKind::Error,
        t!("room_composer.edit_failed").into_owned(),
        body,
    )
}

/// The message as it is on the server is not known: an edit that waited for it
/// (`save`) stays open, which is told, and the next Enter saves it.
fn not_compared(save: bool, why: &str) -> Action<Message> {
    if !save {
        return Action::none();
    }
    Action::effect(not_saved(why, Some("room_composer.edit_unchecked")))
}

fn info(title: String) -> Effect {
    Effect::Toast(BannerKind::Info, title, String::new())
}

impl Composer {
    /// The open edit is on its way to the server, or will be once the server's
    /// copy of its message is there: its text stands still.
    pub(super) fn is_saving(&self) -> bool {
        self.editing.as_ref().is_some_and(|e| e.saving.is_some()) || self.waits_for_check()
    }

    fn waits_for_check(&self) -> bool {
        self.reopened.as_ref().is_some_and(|k| k.save)
    }

    /// Whether the open edit is saved only after the server's copy of its
    /// message is there ([`Self::kept_checked`]).
    pub(super) fn save_after_check(&mut self) -> bool {
        let waits = self.reopened.as_mut().filter(|k| k.asked);
        waits.map(|k| k.save = true).is_some()
    }

    /// The open edit goes out as `sent` (typed: `raw`): kept until its answer,
    /// whatever becomes of this composer. The number of its request.
    pub(super) fn saving(&mut self, raw: String, sent: String, ws: &mut Workspace) -> u64 {
        let number = NEXT_SAVE.fetch_add(1, Ordering::Relaxed);
        self.popup = None;
        self.reopened = None;
        if let Some(e) = &mut self.editing {
            e.saving = Some(number);
            ws.keep_edit(KeptEdit {
                rid: self.rid.clone(),
                tmid: self.tmid.clone(),
                mid: e.mid.clone(),
                text: raw,
                sent: Some(sent),
                original: e.original.clone(),
                message: e.message.clone(),
                saving: Some(number),
                maybe_saved: e.maybe_saved,
                asked: false,
                told: false,
            });
        }
        number
    }

    pub(super) fn edit_answered(
        &mut self,
        number: u64,
        r: Res<Box<RcMessage>>,
        ws: &mut Workspace,
    ) -> Action<Message> {
        if self.editing.as_ref().and_then(|e| e.saving) != Some(number) {
            return Action::effects(settle(number, r, ws).into_iter().collect());
        }
        let why = r.as_ref().err().map(|e| e.user_text());
        settle(number, r, ws);
        self.settle_edit(ws);
        match why {
            // It stands here again to be sent.
            Some(why) => Action::effect(not_saved(&why, None)),
            None => Action::none(),
        }
    }

    /// Ends the wait of the open edit once its request was answered, here or in
    /// an earlier view: a saved one closes, one that was not saved is open to
    /// be changed and sent again.
    pub(crate) fn settle_edit(&mut self, ws: &mut Workspace) {
        let tmid = self.tmid.as_deref();
        let Some(e) = self.editing.as_mut().filter(|e| e.saving.is_some()) else {
            return;
        };
        let kept = ws.kept_edits_of(&self.rid, tmid).find(|k| k.mid == e.mid);
        match kept.map(|k| (k.saving, k.maybe_saved)) {
            Some((Some(_), _)) => {}
            Some((None, maybe_saved)) => {
                e.saving = None;
                e.maybe_saved = maybe_saved;
                ws.take_kept_edit(&self.rid, tmid, &e.mid);
            }
            None => self.cancel_edit(),
        }
    }

    /// The view goes away, or another edit takes the place of this one: a
    /// changed text is kept.
    pub(crate) fn keep_edit(&self, ws: &mut Workspace) {
        let Some(e) = self.editing.as_ref().filter(|e| e.saving.is_none()) else {
            return;
        };
        let text = self.content.text();
        let unchanged = text.trim() == e.original.trim() && !e.maybe_saved;
        if text.trim().is_empty() || unchanged {
            return;
        }
        ws.keep_edit(KeptEdit {
            rid: self.rid.clone(),
            tmid: self.tmid.clone(),
            mid: e.mid.clone(),
            text,
            sent: None,
            original: e.original.clone(),
            message: e.message.clone(),
            saving: None,
            maybe_saved: e.maybe_saved,
            asked: self.waits_for_check(),
            told: false,
        });
    }

    /// Opens the edit of `m`. Every edit starts here or in
    /// [`Self::reopen_kept`]; `check_edit` refuses a message the gate shortened
    /// (`room_composer.cannot_edit_too_long`). A kept text of it comes back.
    pub(super) fn start_edit(&mut self, m: &RcMessage, ws: &mut Workspace) -> Action<Message> {
        if self.editing.as_ref().is_some_and(|e| e.mid == m.id) {
            return Action::task(self.focus());
        }
        if !permissions::can_edit_message(ws, m, chrono::Utc::now()) {
            return Action::effect(error_toast(t!("room_composer.cannot_edit").into_owned()));
        }
        if let Err(e) = crate::e2e::room::check_edit(ws, m) {
            return Action::effect(error_toast(e));
        }
        self.keep_edit(ws);
        let kept = ws
            .kept_edits_of(&self.rid, self.tmid.as_deref())
            .find(|k| k.mid == m.id)
            .cloned();
        let effects = self.open_edit(m, kept, ws).into_iter().collect();
        Action {
            task: self.focus(),
            effects,
        }
    }

    /// `m` in the editor, with the text of its kept edit; whatever stood there
    /// waits behind it.
    fn open_edit(
        &mut self,
        m: &RcMessage,
        kept: Option<KeptEdit>,
        ws: &mut Workspace,
    ) -> Option<Effect> {
        let stash = match self.editing.take() {
            Some(e) => e.stash,
            None => self.content.text(),
        };
        // What the server replaces: a file's description when it has one.
        let source = edit_source(m).to_owned();
        let mut editing = Editing {
            mid: m.id.clone(),
            original: source.clone(),
            stash,
            message: Box::new(m.clone()),
            saving: None,
            maybe_saved: kept.as_ref().is_some_and(|k| k.maybe_saved),
        };
        let mut effect = None;
        let text = match kept {
            None => source,
            Some(k) if k.saving.is_some() => {
                editing.original = k.original;
                editing.message = k.message;
                editing.saving = k.saving;
                k.text
            }
            Some(k) => {
                ws.take_kept_edit(&self.rid, self.tmid.as_deref(), &m.id);
                if source != k.original && k.sent.as_ref() != Some(&source) {
                    effect = Some(info(t!("room_composer.edit_changed").into_owned()));
                }
                k.text
            }
        };
        self.editing = Some(editing);
        // The text that waits behind the edit is not stored by the pause.
        self.on_close(ws);
        self.popup = None;
        self.picker = None;
        self.reopened = None;
        let end = text.len();
        self.reset_text(&text, end..end);
        effect
    }

    /// Opens the newest kept edit of the room (or thread) again that may
    /// still be made, and asks the server for its message as it is now.
    pub(super) fn reopen_kept(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        if self.editing.is_some() {
            return Action::none();
        }
        let all: Vec<KeptEdit> = ctx
            .workspace
            .kept_edits_of(&self.rid, self.tmid.as_deref())
            .cloned()
            .collect();
        let mut effects = Vec::new();
        for k in all {
            if k.saving.is_some() {
                let m = k.message.clone();
                effects.extend(self.open_edit(&m, Some(k), ctx.workspace));
                return Action::effects(effects);
            }
            let tmid = self.tmid.as_deref();
            let held = find_message(ctx.workspace, &self.rid, tmid, &k.mid)
                .filter(|_| !from_saved(ctx.workspace, &self.rid, tmid));
            let m = held.unwrap_or(&k.message).clone();
            if let Some(refused) = self.kept_refused(&m, &k, ctx.workspace) {
                effects.extend(refused.effects);
                continue;
            }
            let reopened = Reopened {
                mid: k.mid.clone(),
                text: k.text.clone(),
                sent: k.sent.clone(),
                asked: ctx.rest().is_some(),
                save: false,
            };
            effects.extend(self.open_edit(&m, Some(k), ctx.workspace));
            self.reopened = Some(reopened);
            let (mid, asked) = (m.id.clone(), m.id);
            let task = ctx.rest_task(
                move |rest| async move { rest.get_message(&asked).await },
                move |r| Message::KeptChecked(mid, r.map(Box::new)),
            );
            return Action { task, effects };
        }
        Action::effects(effects)
    }

    /// The checks of a new edit on kept edit `k`. A text whose message can no
    /// longer be edited at all goes into the field, if there is one and a new
    /// message with it goes out no more readable than the edit would have;
    /// otherwise it stays kept, and the person is told once.
    fn kept_refused(
        &mut self,
        m: &RcMessage,
        k: &KeptEdit,
        ws: &mut Workspace,
    ) -> Option<Action<Message>> {
        let (why, over) = match permissions::edit_block(ws, m, chrono::Utc::now()) {
            Some(b) => (
                t!("room_composer.cannot_edit").into_owned(),
                matches!(
                    b,
                    ActionBlock::System | ActionBlock::NotPermitted | ActionBlock::TooLate
                ),
            ),
            None => (
                crate::e2e::room::check_edit(ws, m).err()?,
                // The room encrypts since: a readable message stays as it is.
                !m.is_encrypted()
                    && plain_edit_block(ws, &self.rid) == Some(EditBlock::PlaintextRefused),
            ),
        };
        // No field is drawn where nothing may be posted.
        let fits = permissions::can_post(ws, &self.rid)
            && match crate::e2e::outgoing::mode(ws, &self.rid) {
                Mode::Encrypt(_) => true,
                Mode::Plain => !k.message.is_encrypted() && !m.is_encrypted(),
                Mode::Unencrypted | Mode::Blocked => false,
            };
        let tmid = self.tmid.clone();
        if over && fits {
            ws.take_kept_edit(&self.rid, tmid.as_deref(), &k.mid);
            self.give_back(&k.text, ws);
            let title = t!("room_composer.edit_to_field").into_owned();
            return Some(Action::effect(info(title)));
        }
        if k.told {
            return Some(Action::none());
        }
        ws.kept_edit_told(&self.rid, tmid.as_deref(), &k.mid);
        let here = Some("room_composer.edit_kept_here");
        Some(Action::effect(not_saved(&why, here)))
    }

    /// The kept edits that could not be opened again here, to be copied.
    pub(super) fn kept_lines<'a>(&self, ws: &Workspace) -> Option<Element<'a, Message>> {
        let refused = ws.kept_edits_of(&self.rid, self.tmid.as_deref());
        let lines: Vec<_> = refused
            .filter(|k| k.told && k.saving.is_none())
            .map(|k| kept_line(k, &rust_i18n::locale()))
            .collect();
        let shown = !lines.is_empty();
        shown.then(|| {
            let lines = column(lines).spacing(SPACE_1).width(Length::Fill);
            container(scrollable(lines).height(Length::Shrink))
                .max_height(MAX_LINES_HEIGHT)
                .into()
        })
    }

    pub(super) fn copy_kept(&self, mid: &str, ws: &Workspace) -> Action<Message> {
        let mut kept = ws.kept_edits_of(&self.rid, self.tmid.as_deref());
        Action::task(match kept.find(|k| k.mid == mid) {
            Some(k) => iced::clipboard::write(k.text.clone()),
            None => Task::none(),
        })
    }

    /// The server's copy of message `mid`, whose kept edit was opened again:
    /// deleted, changed or saved meanwhile. What was typed since stays.
    pub(super) fn kept_checked(
        &mut self,
        mid: &str,
        r: Res<Box<RcMessage>>,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        let Some(k) = self.reopened.take_if(|k| k.mid == mid) else {
            return Action::effects(not_asked(mid, ctx.workspace).into_iter().collect());
        };
        let save = k.save;
        let action = self.compare_kept(mid, k, r, ctx);
        let open = self.editing.as_ref().is_some_and(|e| e.mid == mid);
        // What it says is read first.
        if save && open && action.effects.is_empty() {
            return self.send(ctx);
        }
        action
    }

    fn compare_kept(
        &mut self,
        mid: &str,
        k: Reopened,
        r: Res<Box<RcMessage>>,
        ctx: &mut UpdateCtx<'_>,
    ) -> Action<Message> {
        let untouched = self.content.text().trim() == k.text.trim();
        let Some(e) = self
            .editing
            .as_mut()
            .filter(|e| e.mid == mid && e.saving.is_none())
        else {
            return Action::none();
        };
        let there = match r {
            Ok(m) => Some(m).filter(|m| {
                m.id == mid && m.rid == self.rid && m.hidden != Some(true) && !m.is_system()
            }),
            Err(f) if is_gone(f.error()) => None,
            Err(f) => return not_compared(k.save, &f.user_text()),
        };
        let Some(mut m) = there else {
            if !untouched {
                return Action::none();
            }
            self.cancel_edit();
            return Action::effect(info(t!("room_composer.edit_deleted").into_owned()));
        };
        crate::e2e::shown::process_list(ctx.workspace, ctx.server, std::slice::from_mut(&mut *m));
        if crate::e2e::shown::undecrypted(&m) || crate::e2e::room::too_long_to_edit(&m) {
            return not_compared(k.save, "");
        }
        let source = edit_source(&m).to_owned();
        if source == e.original {
            return Action::none();
        }
        let saved = k.sent.as_ref() == Some(&source) || source.trim() == k.text.trim();
        e.original = source;
        e.message = m;
        if !saved {
            return Action::effect(info(t!("room_composer.edit_changed").into_owned()));
        }
        // The answer to its request was lost.
        if untouched {
            self.cancel_edit();
        }
        Action::none()
    }

    /// The edit is over in this composer. One being saved goes on without it.
    pub(super) fn cancel_edit(&mut self) {
        self.reopened = None;
        if let Some(e) = self.editing.take() {
            let end = e.stash.len();
            self.reset_text(&e.stash, end..end);
        }
    }

    /// `given` was not carried out: it stands again in front of what was typed
    /// since, behind an open edit.
    pub(crate) fn give_back(&mut self, given: &str, ws: &mut Workspace) {
        if let Some(e) = &mut self.editing {
            e.stash = in_front(given, &e.stash);
        } else {
            let (now, sel, _) = self.snapshot();
            let text = in_front(given, &now);
            // The cursor stays where it was in what was typed since.
            let selection = match text.strip_suffix(now.as_str()) {
                Some(before) if !before.is_empty() && !now.is_empty() => {
                    before.len() + sel.start..before.len() + sel.end
                }
                _ => text.len()..text.len(),
            };
            self.apply_edit(text::Edited { text, selection });
        }
        self.on_close(ws);
    }

    #[cfg(test)]
    pub(crate) fn edit_is_saving(&self) -> bool {
        self.is_saving()
    }
}

/// The line of kept edit `k`: the beginning of its text, and what can be done
/// with it.
pub(super) fn kept_line<'a>(k: &KeptEdit, locale: &str) -> Element<'a, Message> {
    let first = k.text.trim().lines().next().unwrap_or_default();
    let first: String = first.chars().take(200).collect();
    crate::room::upload::left_line(
        t!("room_composer.edit_unsaved", locale = locale).into_owned(),
        rustket_ui::widget::prose_line(first)
            .size(rustket_ui::theme::TEXT_CAPTION)
            .into(),
        vec![
            (
                t!("room_timeline.act_copy_text", locale = locale).into_owned(),
                Message::CopyKept(k.mid.clone()),
            ),
            (
                t!("room_timeline.discard", locale = locale).into_owned(),
                Message::DiscardKept(k.mid.clone()),
            ),
        ],
    )
}

/// The server has no such message (`chat.getMessage` fails without a code), and
/// not: the message may not be seen.
fn is_gone(e: &rocketchat::Error) -> bool {
    matches!(
        e,
        rocketchat::Error::Api { status: 400, error, error_type, .. }
            if error.as_deref() != Some("error-not-allowed")
                && error_type.as_deref() != Some("error-not-allowed")
    )
}
