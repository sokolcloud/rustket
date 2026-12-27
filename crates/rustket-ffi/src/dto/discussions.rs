//! A room's discussions (`Room.discussions`, `discussion_draft`,
//! `create_discussion`) and the rooms of a team (`Room.team_channels`).
//!
//! Every string a member can make long is bounded here: names with
//! [`label`], ids against [`MAX_ID_LEN`] (a row whose id is longer is left
//! out, never cut). A page holds at most [`DETAILS_PAGE`] rows, whatever the
//! server sent.

use rocketchat::ServerUrl;
use rocketchat::models::{Message, Room, RoomType};
use rustket_core::Workspace;
use rustket_core::room_list::{self as core_list, Avatar};

use super::details::DETAILS_PAGE;
use super::room_list::avatar_url;
use super::search::one_line_source;
use super::text::{MAX_ID_LEN, MAX_LABEL, label, line};

/// Characters of a message read for the name of a discussion started from it.
const NAME_SOURCE_CHARS: usize = 2048;

/// Characters of a message a discussion's name is filled in with (the
/// desktop's and the web client's).
const NAME_CHARS: usize = 140;

/// A room another one belongs to.
#[derive(Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ParentRoom {
    /// At most 255 bytes; open it with `Account.open_target(Room { rid })`.
    pub rid: String,
    /// The name to show, on one line, at most 300 characters; `None` while
    /// the account does not know the room (the user is not in it).
    pub name: Option<String>,
}

/// The discussion a message announces (`MessageRow.discussion`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct DiscussionStub {
    /// The discussion's room, at most 255 bytes; open it with
    /// `Account.open_target(Room { rid })`.
    pub rid: String,
    /// How many messages the server counts in it.
    pub messages: u64,
    /// When something was last written there (Unix milliseconds), when the
    /// server said.
    pub last_ms: Option<i64>,
}

/// What `Room.discussions` and `Room.team_channels` ask for. No `Debug`: the
/// text is the user's.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomsQuery {
    /// Rooms whose name contains it (the server's filter, case-insensitive);
    /// empty for all. At most 256 characters.
    pub text: String,
    /// 0 for the first page, then the answer's `next_offset`.
    pub offset: u32,
}

/// One page of `Room.discussions`.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct DiscussionsPage {
    /// At most 25, the newest discussion first.
    pub rows: Vec<DiscussionRow>,
    /// How many match, as the server counts them.
    pub total: u64,
    /// The `offset` of the next page, `None` at the end. Count from it,
    /// never from the number of rows, and drop a row whose `rid` is shown
    /// already: a discussion started meanwhile moves the others on.
    pub next_offset: Option<u32>,
}

/// A discussion of a room.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct DiscussionRow {
    /// At most 255 bytes.
    pub rid: String,
    /// On one line, at most 300 characters; may be empty.
    pub name: String,
    pub messages: u64,
    /// When something was last written there, else when it was started (Unix
    /// milliseconds).
    pub last_ms: Option<i64>,
    /// The user is in it.
    pub joined: bool,
}

/// One page of `Room.team_channels`.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct TeamChannelsPage {
    /// At most 25, in the server's order.
    pub rows: Vec<TeamChannelRow>,
    pub total: u64,
    /// As `DiscussionsPage.next_offset`.
    pub next_offset: Option<u32>,
}

/// A room of a team.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct TeamChannelRow {
    /// At most 255 bytes.
    pub rid: String,
    /// On one line, at most 300 characters.
    pub name: String,
    /// A private group, else a public channel.
    pub private: bool,
    /// The user is in it.
    pub joined: bool,
    /// How many members the server counts, when it said.
    pub member_count: Option<u64>,
    /// Same-origin; load it with `Account.fetch_asset`.
    pub avatar_url: String,
}

/// What the form of a new discussion starts with (`Room.discussion_draft`).
/// No `Debug`: the name is a member's text.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct DiscussionDraft {
    /// The room the discussion belongs to: this one, or for a message of a
    /// discussion that one's own parent.
    pub parent: ParentRoom,
    /// The name to fill in: the start of the message on one line, at most
    /// 140 characters. Empty without a message, for one without text and for
    /// an encrypted one, whose words must not become a name.
    pub name: String,
    /// The parent is end-to-end encrypted, so the discussion will be. Its
    /// name stays readable on the server.
    pub encrypted: bool,
    /// Offer a first message. It goes to the server readable: false where
    /// the parent is encrypted, was, or is not known not to be. Write it in
    /// the discussion then.
    pub first_message: bool,
}

/// A new discussion (`Room.create_discussion`). No `Debug`: the texts are the
/// user's.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct NewDiscussion {
    /// The message it starts from, or `None`.
    pub message_id: Option<String>,
    /// The ends' white space is ignored. At most 256 characters, not blank.
    pub name: String,
    /// User names to add, as `NewRoom.members`.
    pub members: Vec<String>,
    /// The first message; `None` or blank for none. Refused where
    /// `DiscussionDraft.first_message` is false.
    pub first_message: Option<String>,
    /// The caller asks once more for what an earlier call of its own may have
    /// started (that one ended with `RateLimited`, `Network`, `Timeout`, `Server` or
    /// `Internal`): the discussion is looked for also when the room list has
    /// it by now. False for a new one.
    pub again: bool,
}

/// A discussion that was started (`Room.create_discussion`), and what of the
/// call is not in it. No `Debug`: the texts are the user's.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct StartedDiscussion {
    /// The discussion's room.
    pub rid: String,
    /// The call's first message where an earlier call had made the
    /// discussion, or the server refused the message, and the discussion
    /// does not have it; nothing sends it by itself.
    pub unsent: Option<String>,
    /// The user names of the call that the earlier call did not have; nobody
    /// adds them by itself.
    pub not_added: Vec<String>,
}

/// Whether the room has a list of discussions (the desktop's header button).
pub(crate) fn listed(ws: &Workspace, rid: &str) -> bool {
    ws.settings().discussions_enabled()
        && ws.room(rid).is_some_and(|e| {
            !e.is_discussion() && !matches!(e.room_type(), RoomType::Livechat | RoomType::Voip)
        })
}

/// Whether the user may start a discussion in `rid` itself (the desktop's
/// header menu): its list is shown, the user is in it, and the core's rule.
pub(crate) fn may_start(ws: &Workspace, rid: &str) -> bool {
    listed(ws, rid)
        && ws.subscription(rid).is_some()
        && rustket_core::permissions::can_create_discussion(ws, Some(rid))
}

/// The team whose main room `rid` is.
pub(crate) fn team_of<'a>(ws: &'a Workspace, rid: &str) -> Option<&'a str> {
    if !ws.room(rid)?.is_team() {
        return None;
    }
    rustket_core::teams::team_id_of(ws, rid).filter(|t| !t.is_empty() && t.len() <= MAX_ID_LEN)
}

/// The parent `rid` of a room.
pub(crate) fn parent_room(ws: &Workspace, rid: &str, real_names: bool) -> ParentRoom {
    ParentRoom {
        rid: rid.to_owned(),
        name: ws
            .room(rid)
            .map(|e| label(&core_list::display_name(ws, e, real_names), MAX_LABEL))
            .filter(|n| !n.is_empty()),
    }
}

/// The room a discussion `rid` belongs to, `None` for any other room.
pub(crate) fn parent_of(ws: &Workspace, rid: &str, real_names: bool) -> Option<ParentRoom> {
    if !ws.room(rid)?.is_discussion() {
        return None;
    }
    let parent = rustket_core::permissions::discussion_parent(ws, rid);
    (parent != rid && parent.len() <= MAX_ID_LEN).then(|| parent_room(ws, &parent, real_names))
}

/// The discussion `m` announces.
pub(crate) fn stub(m: &Message) -> Option<DiscussionStub> {
    let rid = m.drid.as_deref()?;
    (!rid.is_empty() && rid.len() <= MAX_ID_LEN && m.t.as_deref() != Some("rm")).then(|| {
        DiscussionStub {
            rid: rid.to_owned(),
            messages: m.dcount.unwrap_or(0),
            last_ms: m.dlm.map(|d| d.timestamp_millis()),
        }
    })
}

/// The rows of a page of `chat.getDiscussions`.
pub(crate) fn discussion_rows(ws: &Workspace, list: &[Message]) -> Vec<DiscussionRow> {
    list.iter()
        .filter_map(|m| Some((m, stub(m)?)))
        .take(DETAILS_PAGE as usize)
        .map(|(m, d)| DiscussionRow {
            name: label(&m.msg, MAX_LABEL),
            messages: d.messages,
            last_ms: d.last_ms.or(m.ts.map(|t| t.timestamp_millis())),
            joined: ws.subscription(&d.rid).is_some(),
            rid: d.rid,
        })
        .collect()
}

/// The rows of a page of `teams.listRooms`.
pub(crate) fn channel_rows(ws: &Workspace, url: &ServerUrl, list: &[Room]) -> Vec<TeamChannelRow> {
    list.iter()
        .filter(|r| !r.id.is_empty() && r.id.len() <= MAX_ID_LEN)
        .take(DETAILS_PAGE as usize)
        .map(|r| TeamChannelRow {
            rid: r.id.clone(),
            name: label(r.display_name(), MAX_LABEL),
            private: r.t == RoomType::Private,
            joined: ws.subscription(&r.id).is_some(),
            member_count: r.users_count,
            avatar_url: avatar_url(
                url,
                &Avatar::Room {
                    rid: r.id.clone(),
                    etag: r.avatar_etag.clone(),
                },
                &r.id,
            ),
        })
        .collect()
}

/// The name a discussion started from `m` is filled in with. A name is
/// readable on the server: an encrypted message gives none, decrypted here
/// or not.
pub(crate) fn name_from(m: &Message, real_names: bool) -> String {
    if m.is_encrypted() {
        return String::new();
    }
    let mut text = line(
        &one_line_source(m, NAME_SOURCE_CHARS, real_names),
        NAME_SOURCE_CHARS,
    );
    if text.is_empty()
        && let Some(a) = m.attachments.as_ref().and_then(|a| a.first())
        && let Some(t) = [&a.description, &a.text, &a.title]
            .into_iter()
            .flatten()
            .next()
    {
        text = line(t, NAME_SOURCE_CHARS);
    }
    let text: String = text.chars().take(NAME_CHARS).collect();
    text.trim().to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn msg(extra: Value) -> Message {
        let mut v = json!({"_id": "m", "rid": "r", "msg": "", "u": {"_id": "u"}});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_name_is_the_start_of_the_text_on_one_line() {
        let name = |v| name_from(&msg(v), false);
        assert_eq!(name(json!({"msg": " Hello\nthere "})), "Hello there");
        assert_eq!(name(json!({"msg": "a".repeat(500)})), "a".repeat(140));
        let file = json!([{"title": "plan.pdf", "description": "The plan"}]);
        assert_eq!(name(json!({"attachments": file})), "The plan");
        assert_eq!(name(json!({})), "");
    }

    #[test]
    fn an_encrypted_message_gives_no_name() {
        let content =
            json!({"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "i", "ciphertext": "c"});
        for m in [
            json!({"t": "e2e", "msg": "secret words"}),
            json!({"msg": "secret words", "content": content}),
        ] {
            assert_eq!(name_from(&msg(m), false), "");
        }
    }

    #[test]
    fn rows_are_bounded() {
        let ws = Workspace::new();
        let one = |i: usize| {
            msg(
                json!({"drid": format!("d{i}"), "msg": "n".repeat(5000), "t": "discussion-created",
                       "dcount": 3}),
            )
        };
        let mut list: Vec<Message> = (0..40).map(one).collect();
        list[0].drid = Some("d".repeat(300));
        list[1].drid = None;
        let rows = discussion_rows(&ws, &list);
        assert_eq!(rows.len(), 25);
        assert_eq!(rows[0].rid, "d2");
        assert_eq!(rows[0].name.chars().count(), MAX_LABEL);
        assert_eq!((rows[0].messages, rows[0].joined), (3, false));

        let url = ServerUrl::parse("https://chat.example.com").unwrap();
        let mut rooms: Vec<Room> = (0..40)
            .map(|i| {
                serde_json::from_value(
                    json!({"_id": format!("c{i}"), "t": "p", "name": "n".repeat(5000)}),
                )
                .unwrap()
            })
            .collect();
        rooms[0].id = "c".repeat(300);
        let rows = channel_rows(&ws, &url, &rooms);
        assert_eq!((rows.len(), rows[0].rid.as_str()), (25, "c1"));
        assert_eq!(rows[0].name.chars().count(), MAX_LABEL);
        assert!(rows[0].private && !rows[0].joined);
    }
}
