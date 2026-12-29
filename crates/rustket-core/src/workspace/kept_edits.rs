//! Changed edits of messages that no composer shows: the room was left with
//! one open, or its saving has not been answered or failed. In memory only,
//! for the text may be one of an encrypted room; they go with the workspace
//! (sign-out, removal), and with their room, which the app tells
//! ([`Workspace::take_gone_edits`]). A room's draft is apart from them.

use std::collections::HashSet;

use rocketchat::models::Message;

use super::Workspace;

/// The kept edits of one account at most; the oldest goes.
pub const MAX_KEPT_EDITS: usize = 50;

/// The new text of message `mid`, typed in room `rid` (thread `tmid`).
#[derive(Clone)]
pub struct KeptEdit {
    pub rid: String,
    pub tmid: Option<String>,
    pub mid: String,
    /// As typed.
    pub text: String,
    /// As sent, once a request carried it.
    pub sent: Option<String>,
    /// The message's text the edit began with.
    pub original: String,
    /// The message as shown when the edit began.
    pub message: Box<Message>,
    /// The request that saves it now.
    pub saving: Option<u64>,
    /// A request whose answer was lost may have changed the message: it may
    /// not say `original` any more.
    pub maybe_saved: bool,
    /// The person asked for its saving, which waited for the server's copy of
    /// the message; no request went out.
    pub asked: bool,
    /// The person was told why it is not opened again.
    pub told: bool,
}

/// Without the texts.
impl std::fmt::Debug for KeptEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptEdit")
            .field("mid", &self.mid)
            .field("saving", &self.saving)
            .finish_non_exhaustive()
    }
}

/// An edit that went with its room, for the person to copy.
#[derive(Clone, PartialEq, Eq)]
pub struct GoneEdit {
    /// The name the room had (its id when none was known).
    pub room: String,
    /// As typed.
    pub text: String,
}

/// Without the text.
impl std::fmt::Debug for GoneEdit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GoneEdit").finish_non_exhaustive()
    }
}

/// What the answer to a request did ([`Workspace::kept_edit_answered`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answered {
    /// No kept edit waits for it.
    Unknown,
    Saved,
    /// Not saved: it stays kept.
    Kept,
    /// Not saved, and its room is gone: it is kept no more.
    RoomGone(GoneEdit),
}

/// How a request that saves an edit ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveEnd {
    Saved,
    /// The message is as it was.
    Refused,
    /// The answer was lost: the message may have been changed.
    Unknown,
}

impl KeptEdit {
    fn is(&self, rid: &str, tmid: Option<&str>, mid: &str) -> bool {
        self.of(rid, tmid) && self.mid == mid
    }

    fn of(&self, rid: &str, tmid: Option<&str>) -> bool {
        self.rid == rid && self.tmid.as_deref() == tmid
    }
}

impl Workspace {
    /// Keeps `e` as the newest, in the place of an earlier one of its message
    /// there. One of a room that went meanwhile goes too, unless it is being
    /// saved.
    pub fn keep_edit(&mut self, e: KeptEdit) {
        self.kept_edits
            .retain(|k| !k.is(&e.rid, e.tmid.as_deref(), &e.mid));
        if e.saving.is_none()
            && let Some(room) = self.ended_room(&e.rid)
        {
            let room = room.to_owned();
            self.gone_edits.push(GoneEdit { room, text: e.text });
            return;
        }
        self.kept_edits.push(e);
        if self.kept_edits.len() > MAX_KEPT_EDITS {
            let oldest = self.kept_edits.iter().position(|k| k.saving.is_none());
            self.kept_edits.remove(oldest.unwrap_or(0));
        }
    }

    /// The kept edits of a room (`tmid: None`) or thread, the newest first.
    pub fn kept_edits_of<'a>(
        &'a self,
        rid: &'a str,
        tmid: Option<&'a str>,
    ) -> impl Iterator<Item = &'a KeptEdit> {
        self.kept_edits
            .iter()
            .rev()
            .filter(move |k| k.of(rid, tmid))
    }

    pub fn take_kept_edit(&mut self, rid: &str, tmid: Option<&str>, mid: &str) -> Option<KeptEdit> {
        let i = self.kept_edits.iter().position(|k| k.is(rid, tmid, mid))?;
        Some(self.kept_edits.remove(i))
    }

    /// The person was told why this edit is not opened again.
    pub fn kept_edit_told(&mut self, rid: &str, tmid: Option<&str>, mid: &str) {
        let mut all = self.kept_edits.iter_mut();
        if let Some(k) = all.find(|k| k.is(rid, tmid, mid)) {
            k.told = true;
        }
    }

    /// The name of room `rid`, if it went and did not come back.
    fn ended_room(&self, rid: &str) -> Option<&str> {
        let name = self.ended_rooms.get(rid)?;
        (!self.rooms.contains_key(rid)).then_some(name.as_str())
    }

    /// Room `rid`, shown as `name`, went: so do its kept edits. One that is
    /// being saved waits for its answer. A sync names a deleted room twice
    /// (subscription and room), the second time with its id for want of a
    /// name: the name known before stays.
    pub(super) fn end_kept_edits(&mut self, rid: &str, name: &str) {
        if name != rid || !self.ended_rooms.contains_key(rid) {
            self.ended_rooms.insert(rid.to_owned(), name.to_owned());
        }
        let name = &self.ended_rooms[rid];
        let went = |k: &mut KeptEdit| k.rid == rid && k.saving.is_none();
        let gone = self.kept_edits.extract_if(.., went);
        self.gone_edits.extend(gone.map(|k| GoneEdit {
            room: name.clone(),
            text: k.text,
        }));
    }

    /// The server's rooms are in: the edits kept from an earlier workspace
    /// whose room is not among them go.
    pub(super) fn end_edits_of_unknown_rooms(&mut self) {
        let edits = self.kept_edits.iter().filter(|k| k.saving.is_none());
        let unknown: HashSet<String> = edits
            .map(|k| &k.rid)
            .filter(|rid| !self.rooms.contains_key(*rid))
            .cloned()
            .collect();
        for rid in unknown {
            self.end_kept_edits(&rid, &rid);
        }
    }

    /// The edits that went with their rooms since the last call, for the app
    /// to tell.
    pub fn take_gone_edits(&mut self) -> Vec<GoneEdit> {
        std::mem::take(&mut self.gone_edits)
    }

    /// Request `number` was answered: a saved edit goes, one that was not
    /// saved stays kept while its room is there.
    pub fn kept_edit_answered(&mut self, number: u64, end: SaveEnd) -> Answered {
        let i = self
            .kept_edits
            .iter()
            .position(|k| k.saving == Some(number));
        let Some(i) = i else {
            return Answered::Unknown;
        };
        if end == SaveEnd::Saved {
            self.kept_edits.remove(i);
            return Answered::Saved;
        }
        if let Some(room) = self.ended_room(&self.kept_edits[i].rid) {
            let room = room.to_owned();
            let text = self.kept_edits.remove(i).text;
            return Answered::RoomGone(GoneEdit { room, text });
        }
        let k = &mut self.kept_edits[i];
        k.saving = None;
        k.maybe_saved |= end == SaveEnd::Unknown;
        Answered::Kept
    }

    /// The server's copy of message `mid` is there and no composer waits for it
    /// any more: whether an edit of it was still to be saved then.
    pub fn kept_edit_not_asked(&mut self, mid: &str) -> bool {
        let mut all = self.kept_edits.iter_mut();
        let k = all.find(|k| k.mid == mid && k.asked);
        k.is_some_and(|k| std::mem::take(&mut k.asked))
    }

    pub fn kept_edits(&self) -> usize {
        self.kept_edits.len()
    }

    /// Every kept edit, for a workspace that takes this one's place while the
    /// same account stays signed in: no answer is waited for any more.
    pub fn take_kept_edits(&mut self) -> Vec<KeptEdit> {
        let mut all = std::mem::take(&mut self.kept_edits);
        for k in &mut all {
            k.maybe_saved |= k.saving.take().is_some();
        }
        all
    }

    /// Message `mid` of `rid` was deleted. An edit being saved waits for its
    /// answer, and one the person was told of stays to be copied.
    pub(super) fn forget_kept_edits(&mut self, rid: &str, mid: &str) {
        self.kept_edits
            .retain(|k| k.rid != rid || k.mid != mid || k.saving.is_some() || k.told);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::Change;
    use super::*;
    use rocketchat::models::Subscription;

    fn edit(rid: &str, tmid: Option<&str>, mid: &str, text: &str) -> KeptEdit {
        KeptEdit {
            rid: rid.into(),
            tmid: tmid.map(Into::into),
            mid: mid.into(),
            text: text.into(),
            sent: None,
            original: "first".into(),
            message: Box::default(),
            saving: None,
            maybe_saved: false,
            asked: false,
            told: false,
        }
    }

    fn texts(ws: &Workspace, rid: &str, tmid: Option<&str>) -> Vec<String> {
        ws.kept_edits_of(rid, tmid)
            .map(|k| k.text.clone())
            .collect()
    }

    #[test]
    fn edits_are_kept_by_place_and_message() {
        let mut ws = Workspace::new();
        ws.keep_edit(edit("a", None, "m1", "one"));
        ws.keep_edit(edit("a", None, "m2", "two"));
        ws.keep_edit(edit("a", Some("t"), "m1", "in the thread"));
        ws.keep_edit(edit("b", None, "m3", "elsewhere"));
        ws.keep_edit(edit("a", None, "m1", "one again"));
        assert_eq!(texts(&ws, "a", None), ["one again", "two"]);
        assert_eq!(texts(&ws, "a", Some("t")), ["in the thread"]);
        ws.apply_message_deleted("a", "m1");
        assert_eq!(texts(&ws, "a", None), ["two"]);
        assert!(texts(&ws, "a", Some("t")).is_empty());
        assert!(ws.take_kept_edit("b", None, "m2").is_none());
        assert_eq!(ws.take_kept_edit("a", None, "m2").unwrap().text, "two");
        assert_eq!(texts(&ws, "b", None), ["elsewhere"]);
    }

    #[test]
    fn a_deletion_takes_no_text_the_person_was_told_of() {
        let mut ws = Workspace::new();
        ws.keep_edit(edit("a", None, "m1", "silent"));
        ws.keep_edit(edit("a", Some("t"), "m1", "told"));
        ws.kept_edit_told("a", Some("t"), "m1");
        ws.apply_message_deleted("a", "m1");
        assert!(texts(&ws, "a", None).is_empty());
        assert_eq!(texts(&ws, "a", Some("t")), ["told"]);
        assert!(ws.take_kept_edit("a", Some("t"), "m1").is_some());
    }

    #[test]
    fn the_oldest_kept_edit_goes() {
        let mut ws = Workspace::new();
        for i in 0..=MAX_KEPT_EDITS {
            ws.keep_edit(edit("a", None, &format!("m{i}"), &format!("{i}")));
        }
        let left = texts(&ws, "a", None);
        assert_eq!(left.len(), MAX_KEPT_EDITS);
        assert_eq!(left.last().unwrap(), "1");
    }

    #[test]
    fn an_answer_settles_only_its_own_request() {
        let mut ws = Workspace::new();
        let saving = |n| KeptEdit {
            saving: Some(n),
            ..edit("a", None, "m1", "text")
        };
        ws.keep_edit(saving(1));
        ws.keep_edit(saving(2));
        assert!(
            ws.kept_edit_answered(1, SaveEnd::Saved) == Answered::Unknown,
            "an earlier request"
        );
        assert_eq!(ws.kept_edit_answered(2, SaveEnd::Refused), Answered::Kept);
        assert_eq!(texts(&ws, "a", None), ["text"]);
        ws.keep_edit(saving(3));
        assert_eq!(ws.kept_edit_answered(3, SaveEnd::Saved), Answered::Saved);
        assert!(texts(&ws, "a", None).is_empty());
    }

    #[test]
    fn nothing_of_a_kept_edit_is_printed() {
        let mut ws = Workspace::new();
        ws.keep_edit(edit("a", None, "m1", "private words"));
        assert!(!format!("{ws:?}").contains("private words"));
        ws.end_kept_edits("a", "general");
        assert!(!format!("{ws:?}").contains("private words"));
        assert_eq!(ws.take_gone_edits().len(), 1);
    }

    fn joined(ws: &mut Workspace, rid: &str, name: &str) -> Subscription {
        let sub = Subscription {
            id: format!("s-{rid}"),
            rid: rid.into(),
            name: name.into(),
            ..Default::default()
        };
        ws.apply_subscription(Change::Inserted, sub.clone());
        sub
    }

    fn gone(ws: &mut Workspace) -> Vec<(String, String)> {
        let all = ws.take_gone_edits().into_iter();
        all.map(|g| (g.room, g.text)).collect()
    }

    fn said(room: &str, text: &str) -> (String, String) {
        (room.into(), text.into())
    }

    /// Those kept, in the room or a thread, and one handed over after the end;
    /// each once, with the name the room had.
    #[test]
    fn edits_go_with_their_room() {
        let mut ws = Workspace::new();
        let sub = joined(&mut ws, "a", "general");
        joined(&mut ws, "b", "other");
        ws.keep_edit(edit("a", None, "m1", "one"));
        ws.keep_edit(edit("a", Some("t"), "m2", "two"));
        ws.keep_edit(edit("b", None, "m3", "stays"));
        ws.apply_subscription(Change::Removed, sub.clone());
        ws.keep_edit(edit("a", None, "m4", "was open"));
        let (one, two) = (said("general", "one"), said("general", "two"));
        assert_eq!(gone(&mut ws), [one, two, said("general", "was open")]);
        assert!(gone(&mut ws).is_empty());
        assert_eq!((ws.kept_edits(), texts(&ws, "b", None).len()), (1, 1));

        ws.apply_subscription(Change::Inserted, sub);
        ws.keep_edit(edit("a", None, "m1", "again"));
        assert!(gone(&mut ws).is_empty());
        assert_eq!(texts(&ws, "a", None), ["again"]);
    }

    /// A sync lists a deleted room as a subscription and as a room: an edit
    /// handed over or refused after both names the room as it was shown.
    #[test]
    fn a_room_removed_twice_keeps_its_name() {
        use rocketchat::models::{Removed, UpdatedSince};
        let mut ws = Workspace::new();
        joined(&mut ws, "a", "general");
        ws.keep_edit(edit("a", None, "m1", "one"));
        ws.keep_edit(KeptEdit {
            saving: Some(7),
            ..edit("a", None, "m2", "two")
        });
        let removed = |id: &str, rid: Option<&str>| Removed {
            id: id.into(),
            rid: rid.map(Into::into),
            ..Default::default()
        };
        ws.apply_delta(crate::sync::DeltaData {
            started_at: Some(std::time::Instant::now()),
            subscriptions: UpdatedSince {
                remove: vec![removed("s-a", Some("a"))],
                ..Default::default()
            },
            rooms: UpdatedSince {
                remove: vec![removed("a", None)],
                ..Default::default()
            },
            ..Default::default()
        });
        ws.keep_edit(edit("a", None, "m3", "was open"));
        let told = [said("general", "one"), said("general", "was open")];
        assert_eq!(gone(&mut ws), told);
        let Answered::RoomGone(refused) = ws.kept_edit_answered(7, SaveEnd::Refused) else {
            panic!("kept");
        };
        assert_eq!(refused.room, "general");
    }

    /// Being saved it may arrive; not saved it is kept only in a room that is
    /// there.
    #[test]
    fn an_edit_answered_after_its_room_went() {
        for (end, back) in [
            (SaveEnd::Saved, false),
            (SaveEnd::Refused, false),
            (SaveEnd::Unknown, false),
            (SaveEnd::Refused, true),
        ] {
            let mut ws = Workspace::new();
            let sub = joined(&mut ws, "a", "general");
            ws.keep_edit(KeptEdit {
                saving: Some(7),
                ..edit("a", None, "m1", "text")
            });
            ws.apply_subscription(Change::Removed, sub.clone());
            assert!(gone(&mut ws).is_empty(), "it may arrive");
            if back {
                ws.apply_subscription(Change::Inserted, sub);
            }
            let expected = match end {
                SaveEnd::Saved => Answered::Saved,
                _ if back => Answered::Kept,
                _ => Answered::RoomGone(GoneEdit {
                    room: "general".into(),
                    text: "text".into(),
                }),
            };
            assert_eq!(ws.kept_edit_answered(7, end), expected);
            assert_eq!(ws.kept_edits(), usize::from(back));
            assert!(gone(&mut ws).is_empty());
        }
    }

    /// Kept from an earlier workspace: judged once the server's rooms are in.
    #[test]
    fn edits_of_a_room_that_went_meanwhile() {
        let mut ws = Workspace::new();
        ws.keep_edit(edit("a", None, "m1", "one"));
        ws.keep_edit(edit("b", None, "m2", "two"));
        assert!(gone(&mut ws).is_empty());
        ws.apply_initial(crate::sync::InitialData {
            subscriptions: vec![Subscription {
                id: "s-b".into(),
                rid: "b".into(),
                ..Default::default()
            }],
            ..Default::default()
        });
        assert_eq!(gone(&mut ws), [said("a", "one")]);
        assert_eq!(texts(&ws, "b", None), ["two"]);
    }
}
