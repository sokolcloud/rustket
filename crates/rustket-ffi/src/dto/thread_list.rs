//! A room's thread list (`Room.thread_list`): its filter, its rows and the
//! snapshot a `ThreadListObserver` receives.
//!
//! A row is built once per stored version of its parent ([`list_row`]) and
//! kept without the message; a publish copies the rows and adds each one's
//! unread mark ([`unread`]) and unsent mark.

use rocketchat::ServerUrl;
use rocketchat::models::{Message, RoomType};
use rustket_core::Workspace;
use rustket_core::e2e::shown::Shown;
use rustket_core::indicators::{IndicatorScheme, ThreadMarks};
use rustket_core::room_list::{self as core_list, PreviewKind as CorePreview};

use super::room_list::{AVATAR_PX, RoomPreview, UnsentMark};
use super::text::{MAX_ID_LEN, line};
use super::timeline::{Author, FollowState, Participant, ThreadMark, author_of, ts_ms};
use crate::error::ErrorInfo;

/// The most threads one list holds; older ones are reached by a search.
pub(crate) const MAX_LIST_THREADS: usize = 500;

/// Characters of a row's preview text (the two lines the row shows).
const PREVIEW_CHARS: usize = 400;

/// Characters of the parent's flattened text the preview is made from.
const PREVIEW_SOURCE_CHARS: usize = 16 * PREVIEW_CHARS;

/// The followers a row carries for faces.
const ROW_FOLLOWERS: usize = 2;

/// Which threads of the room a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ThreadFilter {
    /// Every thread ("All", `room_panel.all`).
    All,
    /// Threads the user follows ("Following", `room_panel.following`).
    Following,
    /// Threads with unread replies for the user ("Unread",
    /// `room_panel.unread`).
    Unread,
}

impl ThreadFilter {
    /// `chat.getThreadsList`'s `type`: none for `All` (the server answers
    /// `type=all` with a 400).
    pub(crate) fn param(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Following => Some("following"),
            Self::Unread => Some("unread"),
        }
    }
}

/// A room's thread list, published whole on every change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThreadListSnapshot {
    pub rid: String,
    pub filter: ThreadFilter,
    /// Grows with every change.
    pub version: u64,
    /// The threads, newest reply first as the server lists them; at most
    /// 500. A thread that starts after the list was made is not added (a
    /// new list shows it); a listed one stays in its place.
    pub rows: Vec<ThreadListRow>,
    /// The server's `total` for this query at the last page.
    pub total: u64,
    /// `load_more` would load another page: false at the end and at 500
    /// rows (search to reach older threads).
    pub has_more: bool,
    /// A page is loading.
    pub loading: bool,
    /// The last page failed (`load_more` retries it); `None` once a page
    /// loaded.
    pub error: Option<ErrorInfo>,
}

/// One thread of a list: its parent as two lines, the counts, the followers'
/// faces, the bell and the unread mark. Open it with
/// `Account.open_thread(rid, id)`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThreadListRow {
    /// The parent's id.
    pub id: String,
    pub author: Author,
    /// The parent's time (Unix milliseconds).
    pub ts_ms: i64,
    /// The parent as the desktop's thread list shows it: its kind and text
    /// without `preview.you` / `preview.author` (the row shows `author`), the
    /// text on one line and at most 400 characters (a cut one ends with `…`).
    pub preview: RoomPreview,
    /// Replies (`tcount`): "Replies: %{count}" (`room_panel.replies`).
    pub replies: u64,
    /// The newest reply's time (`tlm`): "last %{time}"
    /// (`room_panel.last_reply`).
    pub last_reply_ms: Option<i64>,
    /// The first two followers with an id of at most 255 bytes; with
    /// `follower_count` the host draws "+N" and "%{count} follower"
    /// (`room_panel.followers`).
    pub followers: Vec<Participant>,
    /// How many follow the thread: the length of the parent's `replies`, or
    /// the server's count when the core kept only part of the list.
    pub follower_count: u64,
    /// The bell: `Unknown` shows neither state (offer both Follow and
    /// Unfollow).
    pub following: FollowState,
    /// As `ThreadSummary.unread`.
    pub unread: Option<ThreadMark>,
    /// The thread holds a reply of the user's that was not sent, also one that
    /// was to be shown in the room (unlike `MessageRow.thread_unsent`).
    #[uniffi(default)]
    pub unsent: Option<UnsentMark>,
}

/// The row of parent `m`, without its unread and unsent marks (added at each
/// publish).
/// `real_names` as the workspace resolves it: it names the author and the
/// users mentioned in the preview (which names nobody else: no
/// `preview.author`, a system text is the message's own); an encrypted parent `shown` has not decrypted is the
/// encrypted placeholder. Linear in `m`: its preview reads at most
/// [`PREVIEW_SOURCE_CHARS`] of its text, its followers one pass over
/// `replies`.
pub(crate) fn list_row(
    ws: &Workspace,
    url: &ServerUrl,
    m: &Message,
    real_names: bool,
    shown: &Shown,
) -> ThreadListRow {
    let mut p = core_list::preview(ws, m, RoomType::Direct, false, real_names);
    super::encryption::guard_preview(shown, m, &mut p);
    p.own = false;
    p.author = None;
    if p.kind == CorePreview::Text {
        p.text = Some(line(
            &super::search::one_line_source(m, PREVIEW_SOURCE_CHARS, real_names),
            PREVIEW_CHARS,
        ));
    }
    let followers = m
        .replies
        .iter()
        .flatten()
        .filter(|u| u.len() <= MAX_ID_LEN)
        .take(ROW_FOLLOWERS)
        .map(|u| participant(url, u))
        .collect();
    let count = match m.bounded.replies_total {
        Some(total) => u64::from(total),
        None => m.replies.as_ref().map_or(0, |r| r.len() as u64),
    };
    ThreadListRow {
        id: m.id.clone(),
        author: author_of(m, ws, url, real_names),
        ts_ms: ts_ms(m),
        preview: RoomPreview::of(&p),
        replies: m.tcount.unwrap_or(0),
        last_reply_ms: m.tlm.map(|d| d.timestamp_millis()),
        followers,
        follower_count: count,
        following: FollowState::of(m, ws.user_id()),
        unread: None,
        unsent: None,
    }
}

fn participant(url: &ServerUrl, id: &str) -> Participant {
    Participant {
        user_id: id.to_owned(),
        avatar_url: url.avatar_user_id(id, Some(AVATAR_PX)),
    }
}

/// A follow (`follow`) or unfollow of the user `me` (an id of at most 255
/// bytes) that the server took, on a row whose parent the facade does not
/// hold: what the server's change does to it as far as the row tells.
/// Idempotent. `cut`: the parent's followers were cut by the core, so a user
/// not among those kept may still follow (the bell stays `Unknown` after an
/// unfollow, as the server's next copy of the parent shows it).
pub(crate) fn followed(
    row: &mut ThreadListRow,
    url: &ServerUrl,
    me: &str,
    follow: bool,
    cut: bool,
) {
    if follow {
        if row.following == FollowState::NotFollowing {
            row.follower_count += 1;
        }
        // The server appends a new follower: one of the first two only
        // when there were fewer.
        if row.following != FollowState::Following
            && row.followers.len() < ROW_FOLLOWERS
            && !row.followers.iter().any(|p| p.user_id == me)
        {
            row.followers.push(participant(url, me));
        }
        row.following = FollowState::Following;
    } else {
        if row.following == FollowState::Following {
            row.follower_count = row.follower_count.saturating_sub(1);
        }
        row.followers.retain(|p| p.user_id != me);
        row.following = if cut {
            FollowState::Unknown
        } else {
            FollowState::NotFollowing
        };
    }
}

/// The unread mark of thread `id` (as `ThreadSummary.unread`).
pub(crate) fn unread(
    marks: Option<&ThreadMarks<'_>>,
    id: &str,
    scheme: IndicatorScheme,
) -> Option<ThreadMark> {
    marks?.dot(id, scheme).map(|v| ThreadMark {
        variant: v.into(),
        filled: scheme == IndicatorScheme::RocketChat,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::dto::text::{LocalizedText, TextValue};
    use serde_json::{Value, json};

    fn url() -> ServerUrl {
        ServerUrl::parse("https://chat.example.com").unwrap()
    }

    fn parent(extra: Value) -> Message {
        let mut v = json!({
            "_id": "p1", "rid": "r1", "msg": "hello",
            "ts": "2026-01-01T00:00:00.000Z",
            "_updatedAt": "2026-01-01T00:00:01.000Z",
            "u": {"_id": "bob", "username": "bob", "name": "Bob"},
            "tcount": 2, "tlm": "2026-01-01T00:00:05.000Z",
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap()
    }

    fn text_of(p: &RoomPreview) -> String {
        match &p.text.args[0].value {
            TextValue::Text { value } => value.clone(),
            _ => panic!("not a plain text"),
        }
    }

    /// The row's preview carries no "you:" or "author:" and keeps 400
    /// characters on one line; two followers, the count of all; ids over
    /// 255 bytes are no faces.
    #[test]
    fn rows_are_bounded() {
        let ws = Workspace::new();
        let long = format!("{}\n{}", "a".repeat(300), "b".repeat(300));
        let followers: Vec<String> = (0..5).map(|i| format!("u{i}")).collect();
        let mut m = parent(json!({"msg": long, "replies": followers}));
        // Past the core's gate, which would refuse it.
        m.replies.as_mut().unwrap().insert(0, "f".repeat(256));
        let row = list_row(&ws, &url(), &m, false, &Shown::new());
        assert_eq!(row.preview.text.key, LocalizedText::new("mobile.text").key);
        let text = text_of(&row.preview);
        assert_eq!(text.chars().count(), 400);
        assert!(text.ends_with('…'));
        assert!(!text.contains('\n'));
        let faces: Vec<&str> = row.followers.iter().map(|p| p.user_id.as_str()).collect();
        assert_eq!(faces, ["u0", "u1"]);
        assert!(row.followers[0].avatar_url.contains("/avatar/uid/u0"));
        assert_eq!(row.follower_count, 6);
        assert_eq!(row.replies, 2);
        assert_eq!(row.last_reply_ms, Some(m.tlm.unwrap().timestamp_millis()));
        assert_eq!(row.author.name, "bob");
        assert_eq!(row.following, FollowState::NotFollowing);
        let mut cut = parent(json!({"replies": ["u0"]}));
        cut.bounded.replies_total = Some(30_000);
        let row = list_row(&ws, &url(), &cut, true, &Shown::new());
        assert_eq!(row.follower_count, 30_000);
        assert_eq!(row.author.name, "Bob");
    }

    /// A parent that quotes a message starts its text without the quote's
    /// link, as a search hit does (`search::one_line_source`).
    #[test]
    fn quote_links_are_left_out_of_the_preview() {
        let ws = Workspace::new();
        let link = "https://chat.example.com/channel/x?msg=abc";
        let m = parent(json!({
            "msg": format!("[ ]({link}) hello"),
            "md": [{"type": "PARAGRAPH", "value": [
                {"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": link},
                                           "label": [{"type": "PLAIN_TEXT", "value": " "}]}},
                {"type": "PLAIN_TEXT", "value": " hello"}]}],
            "attachments": [{"message_link": link, "text": "quoted"}],
        }));
        let row = list_row(&ws, &url(), &m, false, &Shown::new());
        assert_eq!(text_of(&row.preview), "hello");
    }

    /// A first message that the server keeps as removed: the words of the
    /// thread's title.
    #[test]
    fn a_removed_parent_is_named_as_in_its_title() {
        let ws = Workspace::new();
        let m = parent(json!({"t": "rm", "msg": ""}));
        let row = list_row(&ws, &url(), &m, false, &Shown::new());
        assert_eq!(row.preview.text.key, "sidebar.thread_removed");
        assert_eq!(
            row.preview.text.key,
            super::super::timeline::thread_title(Some(&m), &Shown::new()).key
        );
    }

    /// A follow patched into a row without its parent: idempotent, a new
    /// face only while there were fewer than two, `Unknown` kept after an
    /// unfollow of a cut list.
    #[test]
    fn followed_rows() {
        let ws = Workspace::new();
        let mut row = list_row(
            &ws,
            &url(),
            &parent(json!({"replies": ["bob"]})),
            false,
            &Shown::new(),
        );
        followed(&mut row, &url(), "me", true, false);
        followed(&mut row, &url(), "me", true, false);
        assert_eq!(row.following, FollowState::Following);
        assert_eq!(row.follower_count, 2);
        assert_eq!(row.followers.len(), 2);
        followed(&mut row, &url(), "me", false, false);
        followed(&mut row, &url(), "me", false, false);
        assert_eq!(row.following, FollowState::NotFollowing);
        assert_eq!(row.follower_count, 1);
        assert_eq!(row.followers.len(), 1);
        let mut cut = parent(json!({"replies": ["bob"]}));
        cut.bounded.replies_total = Some(30_000);
        let mut row = list_row(&ws, &url(), &cut, false, &Shown::new());
        assert_eq!(row.following, FollowState::Unknown);
        followed(&mut row, &url(), "me", true, true);
        assert_eq!(
            (row.following, row.follower_count),
            (FollowState::Following, 30_000)
        );
        followed(&mut row, &url(), "me", false, true);
        assert_eq!(
            (row.following, row.follower_count),
            (FollowState::Unknown, 29_999)
        );
    }

    /// `All` sends no `type`.
    #[test]
    fn filter_params() {
        assert_eq!(ThreadFilter::All.param(), None);
        assert_eq!(ThreadFilter::Following.param(), Some("following"));
        assert_eq!(ThreadFilter::Unread.param(), Some("unread"));
    }
}
