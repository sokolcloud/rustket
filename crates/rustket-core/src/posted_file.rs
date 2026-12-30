//! Whether a file is in its room already. A file goes out in two steps: the
//! first stores it and gives its id, the second (`rooms.mediaConfirm`) posts its
//! message. When the second gets no answer, or one that says nothing
//! ([`Error::may_have_arrived`]), the message may be there: whoever sends the
//! file again looks for it first ([`PostedFile::look`]). The message carries the
//! file's id, an encrypted one outside its encrypted content too.
//!
//! The look asks for the room's changes since a time before the second step,
//! on the server's clock: the newest `_updatedAt` the room came with when the
//! upload began (a message's own time may come from another server).
//!
//! The server may still be at work on an earlier second step when a look finds
//! nothing. So the files of all earlier attempts are remembered, and a later
//! attempt posts its own only after one more look ([`Confirming::send_plain_file`]) and
//! not at all once the workspace holds the message ([`Confirming::ends`]).

use std::sync::{Arc, OnceLock};

use rocketchat::models::Message;
use rocketchat::rest::UploadRequest;
use rocketchat::{Error, RcDate, RestClient};

use crate::Workspace;
use crate::sync::{SAFETY_MARGIN, sync_room};

/// A file whose message may have been posted, by any of its attempts so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostedFile {
    rid: String,
    tmid: Option<String>,
    /// The user's id; `None`: not known, not checked.
    me: Option<String>,
    /// The file's id in each attempt that left it open.
    files: Vec<String>,
    since: RcDate,
    /// A look found nothing since the last attempt.
    looked: bool,
}

/// Goes with one attempt to send a file and knows whether its second step was
/// begun.
#[derive(Debug, Clone)]
pub struct Confirming {
    /// What earlier attempts left open; no files: nothing.
    posted: PostedFile,
    /// The second step: begun with this file, or (`None`) never to begin.
    step: Arc<OnceLock<Option<String>>>,
}

/// Why a file that is at the server is not confirmed.
enum Stop<E> {
    /// An earlier attempt's message is there.
    There(Box<Message>),
    Error(E),
}

impl<E: From<Error>> From<Error> for Stop<E> {
    fn from(e: Error) -> Self {
        Self::Error(e.into())
    }
}

impl Confirming {
    /// For an attempt that starts now in `rid` (its thread `tmid`), after
    /// `earlier` ones.
    pub fn new(ws: &Workspace, rid: &str, tmid: Option<&str>, earlier: Option<PostedFile>) -> Self {
        let posted = earlier.unwrap_or_else(|| PostedFile {
            rid: rid.to_owned(),
            tmid: tmid.map(str::to_owned),
            me: ws.me().map(|u| u.id.clone()),
            files: Vec::new(),
            since: ws
                .room_updated(rid)
                .unwrap_or(RcDate(chrono::DateTime::UNIX_EPOCH)),
            looked: false,
        });
        Self {
            posted,
            step: Arc::default(),
        }
    }

    /// The request that posts the message of `file` is about to leave. `false`:
    /// it must not, the upload has ended ([`Self::ends`]).
    #[must_use]
    pub fn begins(&self, file: &str) -> bool {
        self.step.set(Some(file.to_owned())).is_ok()
    }

    /// An earlier attempt's message came: whether this one ends for it. `false`
    /// once its second step was begun; else that step never begins.
    pub fn ends(&self) -> bool {
        self.step.get_or_init(|| None).is_none()
    }

    /// Asks the server once more for the message of the earlier attempts, if
    /// there were any.
    pub async fn look_again(&self, rest: &RestClient) -> rocketchat::Result<Option<Message>> {
        if self.posted.files.is_empty() {
            return Ok(None);
        }
        self.posted.look(rest).await
    }

    /// Sends a file as it is: `RestClient::upload_file_asking`, after a
    /// [`Self::look_again`] once the file is at the server. `may_confirm` is
    /// asked last. The message is this attempt's or an earlier one's.
    pub async fn send_plain_file<E: From<Error>>(
        &self,
        rest: &RestClient,
        req: UploadRequest,
        may_confirm: impl Future<Output = Result<(), E>>,
    ) -> Result<Message, E> {
        let confirm = |file: String| async move {
            if let Some(m) = self.look_again(rest).await? {
                return Err(Stop::There(Box::new(m)));
            }
            may_confirm.await.map_err(Stop::Error)?;
            if self.begins(&file) {
                Ok(())
            } else {
                Err(ended().into())
            }
        };
        match rest
            .upload_file_asking(&self.posted.rid, req, confirm)
            .await
        {
            Ok(m) => Ok(m),
            Err(Stop::There(m)) => Ok(*m),
            Err(Stop::Error(e)) => Err(e),
        }
    }

    /// What the attempts leave open once this one ended in `error` (`None`: in
    /// no error of the server or the connection, a panic say): its own second
    /// step without a clear answer, and whatever the earlier ones left.
    pub fn left_open(&self, error: Option<&Error>) -> Option<PostedFile> {
        let mut posted = self.posted.clone();
        if let Some(Some(file)) = self.step.get()
            && error.is_none_or(Error::may_have_arrived)
        {
            posted.files.push(file.clone());
        }
        posted.looked = false;
        (!posted.files.is_empty()).then_some(posted)
    }
}

/// The error of an upload that ended before its second step: nobody waits for
/// it any more.
fn ended() -> Error {
    Error::Io(std::io::ErrorKind::Interrupted.into())
}

impl PostedFile {
    /// Whether the message may be there as far as is known: it is looked for
    /// before the file goes out again.
    pub fn may_be_there(&self) -> bool {
        !self.looked
    }

    /// A look did not find the message.
    #[must_use]
    pub fn not_found(self) -> Self {
        Self {
            looked: true,
            ..self
        }
    }

    /// Whether `m` is the message of this file.
    pub fn is_of(&self, m: &Message) -> bool {
        m.rid == self.rid
            && self.me.as_ref().is_none_or(|me| m.u.id == *me)
            && (m.file.iter().chain(m.files.iter().flatten())).any(|f| self.files.contains(&f.id))
    }

    /// Whether the open timelines of `ws` hold the message.
    pub fn is_held(&self, ws: &Workspace) -> bool {
        let from = self.since.0.checked_sub_signed(SAFETY_MARGIN);
        let thread = self.tmid.as_deref().and_then(|t| ws.thread(t));
        [ws.timeline(&self.rid), thread]
            .into_iter()
            .flatten()
            .any(|t| {
                t.messages()
                    .rev()
                    .take_while(|m| m.ts.zip(from).is_none_or(|(ts, from)| ts.0 >= from))
                    .any(|m| self.is_of(m))
            })
    }

    /// Asks the server for the message. `None`: it is not there. An answer some
    /// of whose messages could not be read does not say so.
    pub async fn look(&self, rest: &RestClient) -> rocketchat::Result<Option<Message>> {
        let sync = sync_room(rest, &self.rid, self.since).await?;
        let unread = sync.refused + sync.dropped;
        match sync.updated.into_iter().find(|m| self.is_of(m)) {
            None if unread > 0 => Err(Error::Refused),
            found => Ok(found),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::Change;
    use crate::test_util::{fixture, me, msg, room, sub, ts};
    use rocketchat::models::{FileInfo, RoomType};

    fn file_message(uid: &str, ms: i64) -> Message {
        Message {
            files: Some(vec![FileInfo {
                id: "f".into(),
                ..Default::default()
            }]),
            ..msg("m", "r", ms, uid)
        }
    }

    fn workspace() -> Workspace {
        let mut ws = Workspace::new();
        ws.edit_me(me("me", "me"));
        let mut r = room("r", "r", RoomType::Channel);
        r.updated_at = Some(ts(1_000_000));
        ws.apply_room(Change::Inserted, r);
        ws
    }

    fn open(ws: &Workspace, tmid: Option<&str>) -> PostedFile {
        let c = Confirming::new(ws, "r", tmid, None);
        assert!(c.begins("f"));
        c.left_open(Some(&Error::Timeout("t"))).unwrap()
    }

    /// Only a second step that was begun, and has no clear answer, leaves
    /// something open; the time is the room's, not this device's.
    #[test]
    fn a_begun_second_step_without_an_answer_is_open() {
        let ws = workspace();
        let c = Confirming::new(&ws, "r", None, None);
        let api = |status| Error::Api {
            status,
            error: None,
            error_type: None,
            message: None,
            details: None,
        };
        assert_eq!(c.left_open(Some(&Error::Timeout("t"))), None);
        assert_eq!(c.left_open(None), None);
        assert!(c.begins("f"));
        assert_eq!(c.left_open(Some(&api(400))), None);
        for e in [Some(&api(502)), Some(&Error::Timeout("t")), None] {
            assert_eq!(c.left_open(e).unwrap().since, ts(1_000_000));
        }
        let unknown = Confirming::new(&ws, "other", None, None);
        assert_eq!(unknown.posted.since, ts(0));
    }

    /// The look asks by the time the server last changed the room, whatever the
    /// time of its last message is. Seen red with that one taken too.
    #[test]
    fn a_message_ahead_of_the_servers_clock_does_not_move_the_look() {
        let mut ws = workspace();
        let mut r = room("r", "r", RoomType::Channel);
        r.updated_at = Some(ts(1_000_000));
        r.lm = Some(ts(1_300_000));
        ws.apply_room(Change::Updated, r);
        let mut s = sub("r", "r", RoomType::Channel);
        s.ts = Some(ts(1_300_000));
        ws.apply_subscription(Change::Inserted, s.clone());
        assert_eq!(open(&ws, None).since, ts(1_000_000));
        s.updated_at = Some(ts(1_100_000));
        ws.apply_subscription(Change::Updated, s);
        assert_eq!(open(&ws, None).since, ts(1_100_000));
    }

    /// A later attempt remembers the files of the earlier ones, however it
    /// ends itself, and asks from the first one's time. Seen red with the last
    /// attempt's file alone.
    #[test]
    fn a_later_attempt_keeps_the_earlier_files() {
        let mut ws = workspace();
        let first = open(&ws, None);
        assert!(first.may_be_there());
        let first = first.not_found();
        assert!(!first.may_be_there());
        let mut r = room("r", "r", RoomType::Channel);
        r.updated_at = Some(ts(9_000_000));
        ws.apply_room(Change::Updated, r);
        let named = |id: &str| {
            let mut m = file_message("me", 5);
            m.files.as_mut().unwrap()[0].id = id.into();
            m
        };
        let c = Confirming::new(&ws, "r", None, Some(first));
        for (begins, both) in [(false, false), (true, true)] {
            assert!(!begins || c.begins("g"));
            let left = c.left_open(Some(&Error::Timeout("t"))).unwrap();
            assert!(left.may_be_there() && left.is_of(&named("f")));
            assert_eq!(left.is_of(&named("g")), both);
            assert_eq!(left.since, ts(1_000_000));
        }
    }

    /// The second step begins or the attempt ends for an earlier message, never
    /// both.
    #[test]
    fn an_attempt_that_ended_does_not_begin_its_second_step() {
        let ws = workspace();
        let [a, b] = [(); 2].map(|()| Confirming::new(&ws, "r", None, None));
        assert!(a.ends() && a.ends() && !a.clone().begins("f"));
        assert_eq!(a.left_open(None), None);
        assert!(b.begins("f") && !b.clone().ends());
        assert!(b.left_open(None).is_some());
    }

    /// The user's message with the file's id, as `file` or among `files`, plain
    /// or encrypted; nobody else's, and not that of another room or file.
    #[test]
    fn the_message_of_a_file_is_known_by_its_id_and_author() {
        let p = open(&workspace(), None);
        let mine = file_message("me", 5);
        assert!(p.is_of(&mine));
        assert!(!p.is_of(&file_message("eve", 5)));
        assert!(!p.is_of(&msg("m", "r", 5, "me")));
        assert!(!p.is_of(&Message {
            rid: "s".into(),
            ..mine
        }));
        for name in [
            "rooms_media_confirm.json",
            "e2e/chat_get_message_e2e_upload.json",
        ] {
            let m: Message = serde_json::from_value(fixture(name)["message"].clone()).unwrap();
            let p = PostedFile {
                rid: m.rid.clone(),
                tmid: None,
                me: Some(m.u.id.clone()),
                files: vec![m.file.as_ref().unwrap().id.clone()],
                since: ts(0),
                looked: false,
            };
            assert!(p.is_of(&m), "{name}");
        }
    }

    /// The message in the open room, or in the open thread it was sent to.
    #[test]
    fn an_open_timeline_holds_the_message() {
        for tmid in [None, Some("t")] {
            let mut ws = workspace();
            let p = open(&ws, tmid);
            let m = Message {
                tmid: tmid.map(str::to_owned),
                ..file_message("me", 990_000)
            };
            ws.apply_message(m.clone());
            assert!(!p.is_held(&ws), "nothing is open");
            match tmid {
                None => ws.open_room("r"),
                Some(t) => ws.open_thread("r", t),
            };
            ws.apply_message(msg("later", "r", 2_000_000, "eve"));
            assert!(!p.is_held(&ws));
            ws.apply_message(m);
            assert!(p.is_held(&ws), "{tmid:?}");
        }
    }
}
