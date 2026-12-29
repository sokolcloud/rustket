//! Changed edits of messages that no composer shows: the room was left with
//! one open, or its saving has not been answered or failed. In memory only,
//! for the text may be one of an encrypted room; they go with the workspace
//! (sign-out, removal). A room's draft is apart from them.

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
    /// there.
    pub fn keep_edit(&mut self, e: KeptEdit) {
        self.kept_edits
            .retain(|k| !k.is(&e.rid, e.tmid.as_deref(), &e.mid));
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

    /// Request `number` was answered: a saved edit goes, one that was not
    /// saved stays kept. Whether it was there.
    pub fn kept_edit_answered(&mut self, number: u64, end: SaveEnd) -> bool {
        let i = self
            .kept_edits
            .iter()
            .position(|k| k.saving == Some(number));
        let Some(i) = i else {
            return false;
        };
        if end == SaveEnd::Saved {
            self.kept_edits.remove(i);
        } else {
            let k = &mut self.kept_edits[i];
            k.saving = None;
            k.maybe_saved |= end == SaveEnd::Unknown;
        }
        true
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
    use super::*;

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
            !ws.kept_edit_answered(1, SaveEnd::Saved),
            "an earlier request"
        );
        assert!(ws.kept_edit_answered(2, SaveEnd::Refused));
        assert_eq!(texts(&ws, "a", None), ["text"]);
        ws.keep_edit(saving(3));
        assert!(ws.kept_edit_answered(3, SaveEnd::Saved));
        assert!(texts(&ws, "a", None).is_empty());
    }

    #[test]
    fn nothing_of_a_kept_edit_is_printed() {
        let mut ws = Workspace::new();
        ws.keep_edit(edit("a", None, "m1", "private words"));
        assert!(!format!("{ws:?}").contains("private words"));
    }
}
