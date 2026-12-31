//! The timeline of an open room: a whole snapshot (header, message rows,
//! pagination, unread divider, typing line) built from the workspace by
//! [`snapshot`], and the values the `Room` object passes besides it.

use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

use rocketchat::ServerUrl;
use rocketchat::models::Message;
use rocketchat::models::RoomType;
use rustket_core::Workspace;
use rustket_core::cache::outbox::persistable;
use rustket_core::e2e::outgoing::Blocked;
use rustket_core::e2e::outgoing::{self, Mode, UploadMode, UploadRefusal, room_encrypted};
use rustket_core::e2e::shown::{self, Shown};
use rustket_core::emoji::ResolvedEmoji;
use rustket_core::indicators::{self, IndicatorScheme, ThreadMarks};
use rustket_core::moderation::{AuthorMark, author_mark};
use rustket_core::own_state::{self, OwnState};
use rustket_core::permissions::{self, PostBlock};
use rustket_core::room_list::{self as core_list, Avatar};
use rustket_core::system_text::{self, Arg};
use rustket_core::timeline::{DeliveryState, Timeline, TimelineItem, WaitFor, continues_author};
use rustket_core::typing::TypingLabel;
use rustket_core::workspace::RoomEntry;

use super::account::PresenceStatus;
use super::attachment::{self, Attachment, AttachmentContext};
use super::calls::{self, VideoCallCard, VideoCallOffer};
use super::discussions::DiscussionStub;
use super::encryption::{
    self, EncryptedMark, EncryptedReason, EncryptionBlock, RoomEncryption, UnencryptedReason,
};
use super::letter_avatar::LetterAvatar;
use super::rich::{MAX_TEXT_WEIGHT, MAX_URL_LEN, RichContext, RichText, rich_text_charged};
use super::room_list::{
    AVATAR_PX, BadgeVariant, Indicator, RoomKind, ThreadsUnsent, UnsentMark, avatar_url,
};
use super::text::{
    LocalizedText, MAX_ID_LEN, MAX_LABEL, MAX_LINE, TextValue, cut_at, label, line, shown_label,
};
use crate::account::calls::cards::CallCards;
use crate::error::{ErrorInfo, ErrorKind};

/// Everything an open room shows, published whole on every change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TimelineSnapshot {
    pub rid: String,
    /// Changes when the timeline is replaced (reloaded from scratch, or the
    /// room was closed and opened again): drop scroll anchors and per-row
    /// state then. The core's `(timeline id, resets)` pair folded into one
    /// number: `id << 32` plus `resets`.
    pub epoch: u64,
    /// The timeline's change counter within one epoch. The header, the typing
    /// line and names may change without it: compare rows by `revision`.
    pub version: u64,
    pub header: RoomHeader,
    /// Oldest first. `id` is stable for the life of a message, from pending
    /// to sent.
    pub rows: Vec<MessageRow>,
    /// Older messages exist on the server: offer `Room.load_older` at the top.
    pub has_more_before: bool,
    /// An older page is being loaded.
    pub loading_before: bool,
    /// The room's first page of history is in (this epoch). Until then the
    /// rows are what arrived meanwhile (a live message, the user's own
    /// send), not the room: show no unread bar while it is false and
    /// `loading_before` is true.
    pub first_page_loaded: bool,
    /// Loading the last older page failed; `Room.load_older` retries.
    pub history_error: Option<ErrorInfo>,
    /// Draw the "new messages" divider above the row with this id. It stays
    /// on the row where the user began to read while the room stays visible
    /// (after a mark it may name a row that is read now): the first unread
    /// row is `first_unread_id`.
    pub unread_divider_id: Option<String>,
    /// "alice is typing…" under the timeline; `None` when nobody is. At
    /// most three names, each on one line and at most 300 characters (a
    /// longer one ends with `…`), and a count of the others.
    pub typing: Option<LocalizedText>,
    /// What the room waits for before it is marked read by itself, as the
    /// guide's table (Rooms, Marking read) sees it now. A visible room shows
    /// an unread bar under `OlderMessages`, and under `FirstUnread` while the
    /// row of `first_unread_id` is neither on screen nor below the rows on
    /// screen (as the desktop's bar shows); none while the first page loads,
    /// `loading_before` and not `first_page_loaded` (the state is
    /// `OlderMessages` until that page is in, also when a live message or an
    /// own send already gave the room rows). `CatchingUp` (until the
    /// reconnect's resync is in) and `AskingServer` (a message's
    /// subscription change comes before the message) are short waits as a
    /// rule: a bar that is not on screen yet shows only after a moment, and a
    /// bar already on screen stays; see `Room.message_shown`.
    pub reading: RoomReading,
    /// The row the reading rule takes for the first unread message, when it
    /// is loaded and shown: the oldest shown message from someone else after
    /// the last seen time (or after what a mark sent from here covered, until
    /// the server's new last seen time arrives). `None` when the room is not
    /// unread (or unread by its threads only), has no last seen time, or no
    /// such row is loaded. Unlike `unread_divider_id`, it follows marks and
    /// new messages at once: a "jump to the first unread" scrolls here.
    pub first_unread_id: Option<String>,
    /// Set on a thread handle, `None` on a room handle.
    pub thread: Option<ThreadInfo>,
    /// Rows from the data saved on this device, or those shown before the
    /// timeline is loaded again (`epoch` changed), are shown because the
    /// first page has not arrived (`first_page_loaded` is false while this is
    /// true; rows sent meanwhile are not saved rows). That page replaces them
    /// all at once. The facade ignores
    /// `message_shown` for this timeline and marks nothing read from its rows
    /// meanwhile; when it turns false, `viewing` has grown.
    #[uniffi(default)]
    pub saved_rows: bool,
    /// The number of the viewing these rows belong to, for
    /// `Room.message_shown`: pass the one of the snapshot whose rows are laid
    /// out. When the snapshot that is laid out has another number than the
    /// one before, forget what was reported and report the rows on screen of
    /// this layout; nothing else asks for a report again. A host that begins
    /// viewings itself after a movement that passed rows keeps what it needs
    /// to judge that (the rows it reported since it last did): the facade may
    /// keep the range over a new number. It grows whenever
    /// what was reported before counts no more: a handle shown, a suspension,
    /// a reconnect, missed messages filled in, the first page or a new `epoch`,
    /// and whenever another message becomes the first unread;
    /// that alone publishes a snapshot. No two viewings of a handle share a
    /// number, and none has 0.
    #[uniffi(default)]
    pub viewing: u64,
    /// Every message the server has later than this time (`ts_ms`) is loaded,
    /// or not shown on purpose (hidden, or not readable); one at exactly this
    /// time may still be above. Of the older ones some may be loaded (an own
    /// message found by `Room.retry_send`, a thread's rows below a gap that is
    /// being filled). `None` when that time is not
    /// known, before the first page above all, and when everything is loaded
    /// (`has_more_before` is false). After a lost connection the messages
    /// missed meanwhile are absent until the resync brings them.
    #[uniffi(default = None)]
    pub loaded_from_ms: Option<i64>,
}

/// What a room waits for before it is marked read by itself (rule B of the
/// guide's table, `Rustket.mark_read_on_open` off); `NotWaiting` under rule
/// A, which never waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RoomReading {
    /// Nothing: the room is read, or is marked as soon as it is visible (and
    /// a mark can go out: a mark that failed offline is tried again at the
    /// next change). Also a room unread only by its threads, a room whose
    /// unread state the user dismissed with `mark_read`, a room that catches
    /// up and whose unread messages known here were all seen, and a room
    /// without a last seen time whose first page is loaded.
    NotWaiting,
    /// Row (c): the first unread message (`first_unread_id`) has not been on
    /// screen in this viewing: report rows with `message_shown`.
    FirstUnread,
    /// Row (b): unread messages may be older than the loaded page, or the
    /// first page is not loaded: page back with `load_older`.
    OlderMessages,
    /// Row (a): the room catches up after a reconnect or a resume (at every
    /// lost connection). Short as a rule (until the resync is in): a bar not
    /// on screen yet shows only after a moment, one on screen stays
    /// (`reading`).
    CatchingUp,
    /// Row (e): no loaded row explains the unread state, or all were seen and
    /// the server counted another message since; the room waits for the
    /// message or asks the server (`mark_read` always works). Also a
    /// room whose unread state changed after a mark sent from here, before
    /// that mark's last seen time arrived (a "mark unread" elsewhere): it
    /// asks nothing then and waits for the next change or `mark_read`.
    /// Short as a rule (the message follows its subscription change): a bar
    /// not on screen yet shows only after a moment, one on screen stays
    /// (`reading`).
    AskingServer,
}

/// The top bar of an open room.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RoomHeader {
    /// The display name, as the room list shows it: on one line, at most
    /// 300 characters (a longer one ends with `…`).
    pub name: String,
    pub kind: RoomKind,
    /// Same-origin; needs the account's credentials (`Account.fetch_asset`).
    /// Empty when the room id is longer than 255 bytes: show the
    /// placeholder.
    pub avatar_url: String,
    /// The room topic on one line, at most 1000 characters (a longer one
    /// ends with `…`); `None` when empty.
    pub topic: Option<String>,
    /// Whether the composer may send, and why not.
    pub send: SendAvailability,
    /// Whether the user may react to messages here (a member, not muted,
    /// and in a read-only room only where reacting is allowed): whether
    /// reaction chips can be tapped.
    pub can_react: bool,
    /// Presence of the other user of a one-to-one conversation.
    pub dm_status: Option<PresenceStatus>,
    /// Threads are on and the room is not an omnichannel room: replies can
    /// be opened (`Account.open_thread`); the place of a Threads button.
    pub threads: bool,
    /// The mark of the room's unread threads, `None` when no thread is
    /// unread or `threads` is false. Rustket: a dot (`dot` true, `count` 0)
    /// in the strongest variant (hidden and muted states applied).
    /// Rocket.Chat: `count` = unread threads, `Mention` when any thread
    /// mentions the user, else `GroupMention` when any mentions all, else
    /// `Thread`. `highlighted` false, `marked` true.
    pub threads_unread: Option<Indicator>,
    /// The ids of the room's unread threads in the server's order, at most
    /// 50 (a longer list is cut; `threads_unread` still counts them all),
    /// ids longer than 255 bytes left out; empty when `threads` is false.
    /// For "open the next unread thread"; on a thread handle,
    /// `unread_threads.contains(tmid)` tells that this thread is unread
    /// (among the first 50: one past them is not in the list).
    pub unread_threads: Vec<String>,
    /// Whether a file may be sent here (`Room.send_file`), and why not.
    pub upload: UploadAvailability,
    /// The server's largest file in bytes (`FileUpload_MaxFileSize`);
    /// `None` without a limit. A larger file is refused `FileTooLarge`.
    pub upload_max_bytes: Option<u64>,
    /// The user has not joined the room (`send` is `NotJoined`, a preview)
    /// and may join it with `Room.join`: a channel, or a discussion.
    /// `None` otherwise, and always on a thread handle (join on the room's
    /// handle).
    pub join: Option<JoinOffer>,
    /// Changes whenever `Room.details` would answer differently (a digest
    /// of its answer: the name, kind and avatar, the topic, announcement and
    /// description, the member count, the marks, the favourite, the actions
    /// offered). The header is published when it changes, so `on_timeline`
    /// is the callback that tells a details screen to read `Room.details`
    /// again. Compare it, never read anything into its value.
    pub details_digest: u64,
    /// The room's end-to-end encryption: its key mark, its key's state and
    /// what its body shows instead of messages.
    pub encryption: RoomEncryption,
    /// Whether a video call can be started here: the "Video call" button,
    /// `None` without one (also always on a thread handle: start on the
    /// room's handle). Offered also in a preview of a room the user has not
    /// joined, as the server allows it.
    #[uniffi(default)]
    pub video_call: Option<VideoCallOffer>,
}

/// How a previewed room may be joined (`RoomHeader.join`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct JoinOffer {
    /// The room asks for a join code (its password) and the user may not
    /// join without one: ask for it and pass it to `Room.join`.
    pub code_required: bool,
}

/// Whether the user can send a file into the room (`RoomHeader.upload`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UploadAvailability {
    Allowed,
    /// The server takes no files (`FileUpload_Enabled`).
    Off,
    /// The server takes no files in direct messages
    /// (`FileUpload_Enabled_Direct`), and this is one.
    OffInDirectMessages,
    /// The room takes no messages from the user: `send` says why. While the
    /// keys load (`EncryptionBlock::KeysLoading`) only a server that takes
    /// files: `Off` and `OffInDirectMessages` go first then, and `Encrypted`
    /// where the server keeps files unencrypted and allows nothing unencrypted.
    Blocked,
    /// An end-to-end encrypted room where files may not go unencrypted and
    /// this device cannot encrypt them now: the server keeps files
    /// unencrypted (`E2E_Enable_Encrypt_Files` off), or the room's key is
    /// not usable here while texts go out unencrypted. `send_file` answers
    /// `Refused { FilesMustBeEncrypted }` (`EncryptionRequired` while the keys
    /// load). Where a file goes out encrypted,
    /// the room is `Allowed` and `RoomEncryption.files_encrypted` says so.
    /// Sentence: "Files cannot be sent unencrypted in an encrypted room"
    /// (`e2e.files_unencrypted_refused`).
    Encrypted,
}

/// The most ids [`RoomHeader::unread_threads`] lists.
pub const MAX_UNREAD_THREADS: usize = 50;

/// Whether the user can send into the room; anything but `Allowed` disables
/// the composer and explains why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SendAvailability {
    Allowed,
    /// An end-to-end encrypted room that nothing can be encrypted for now
    /// (and that does not take unencrypted messages): `block` says what
    /// stands in the way. Plain text is never sent into one.
    EncryptionRequired {
        block: EncryptionBlock,
    },
    /// The room was encrypted, or cannot be written to encrypted here: the
    /// person has to agree before readable text goes into it
    /// (`Room.write_unencrypted` with this `why`). Show the question with its
    /// one button where the composer stands and keep the typed text in sight.
    /// `send`, `send_file`, `run_command` and the edits answer
    /// `EncryptionRequired` until then.
    AskUnencrypted {
        why: UnencryptedReason,
        /// The other way out for `NoKey`: the encryption passphrase opens the
        /// keys (`e2e.ask_key_password`), else another member has to give the
        /// room's key (`e2e.ask_key_member`).
        key_locked: bool,
    },
    /// The user is not a member (desktop key `composer.join_to_post`).
    NotJoined,
    /// The room is archived (`composer.archived`).
    Archived,
    /// The user is muted in the room (`composer.muted`).
    Muted,
    /// The room is read-only for this user (`composer.read_only`).
    ReadOnly,
    /// A direct message whose partner the user blocked (`composer.you_blocked`).
    YouBlocked,
    /// A direct message whose partner blocked the user (`composer.blocked`).
    BlockedByPartner,
}

impl From<PostBlock> for SendAvailability {
    fn from(b: PostBlock) -> Self {
        match b {
            PostBlock::NotSubscribed => Self::NotJoined,
            PostBlock::Archived => Self::Archived,
            PostBlock::Muted => Self::Muted,
            PostBlock::ReadOnly => Self::ReadOnly,
            PostBlock::Blocker => Self::YouBlocked,
            PostBlock::Blocked => Self::BlockedByPartner,
        }
    }
}

/// One message of the timeline.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct MessageRow {
    /// The message id; the row's stable key (SwiftUI `ForEach`, Compose
    /// `key`). At most 255 bytes: a message with a longer id is not shown.
    pub id: String,
    /// A hash of every other field: re-render the row when it changes. Only
    /// comparable within one run of the app.
    pub revision: u64,
    /// When the message was sent (Unix milliseconds); rows are ordered by it.
    pub ts_ms: i64,
    pub author: Author,
    pub body: MessageBody,
    /// Show an "edited" mark.
    pub edited: bool,
    /// The thread this message starts, in a room's rows: `None` when it has
    /// no replies (`tcount` 0 or absent), in a thread's rows, for a thread's
    /// parent (its `ThreadInfo` has the counts) and while threads are off.
    pub thread: Option<ThreadSummary>,
    /// The thread this message replies in; `None` for a top-level message
    /// and for a `tmid` longer than 255 bytes (such a reply shows as a
    /// top-level message and has no thread to open).
    pub tmid: Option<String>,
    /// In a room's rows, for a reply also sent to the room (`tshow`) whose
    /// `tmid` is at most 255 bytes: the parent's text on one line, at most
    /// 120 characters (a cut one ends with `…`), empty when the parent is
    /// not loaded, has no text, is encrypted or removed. Show "Replied in a
    /// thread: %{text}" (`room_timeline.in_thread_of`), or "Replied in a
    /// thread" (`room_timeline.in_thread`) when empty; a tap opens
    /// `Account.open_thread(rid, row.id)`. `None` elsewhere.
    pub in_thread: Option<String>,
    /// Pictures, files, quoted messages, cards and link previews, in the
    /// order the desktop shows them (nested ones flattened with their
    /// `depth`); none for a system, removed or undecrypted message. They
    /// weigh at most half of the row's bound without their texts: past it
    /// they are left out from the first that does not fit.
    pub attachments: Vec<Attachment>,
    /// The message's own attachments the row does not list: past the core's
    /// bounds (128 on a level, 512 in all) and past the row's own (32 rows,
    /// half of the row's weight); a quote's nested attachments and link
    /// previews the row leaves out are not counted. Say "N more attachments
    /// are not shown" after the others (0: none).
    pub more_attachments: u32,
    /// A part the client would show (files, link previews, interactive
    /// blocks) was too large and is missing: add a note.
    pub part_hidden: bool,
    /// Reactions, sorted by their key. At most 50 are listed: the signed-in
    /// user's own (up to 50), then the others in key order until there are
    /// 50.
    pub reactions: Vec<ReactionStub>,
    /// How many reactions of the message `reactions` does not list (past
    /// the 50, with a key longer than 255 bytes, or past the 256 keys the
    /// core keeps); 0 for nearly every message. Show it as "+N" after the
    /// chips.
    pub more_reactions: u32,
    pub delivery: Delivery,
    /// The message exists only on this device (an ephemeral message of the
    /// server, such as a refusal or a command's answer): it is not in the
    /// room's history, so offer no actions for it.
    pub ephemeral: bool,
    /// The message arrived end-to-end encrypted and its text and
    /// attachments were decrypted on this device; `None` for every other
    /// row (an encrypted one that is not decrypted is `Encrypted`).
    #[uniffi(default)]
    pub encrypted: Option<EncryptedMark>,
    /// The row is collapsed for its author, as the desktop collapses it:
    /// draw one line instead of the message ("Message ignored",
    /// `room_timeline.message_ignored`; "Message from a blocked user",
    /// `moderation.message_blocked`) and show the row's content when the
    /// user asks. The content is all there. `None` for every other row
    /// (never a system message, never the user's own message for a block).
    #[uniffi(default)]
    pub collapsed: Option<Collapsed>,
    /// The video call a system row announces: draw its card under the
    /// system line, which stays. The server is asked about the call once
    /// the row is reported on screen (`Room.message_shown`), again when it
    /// is reported later. `None` for every other row, whatever the message
    /// holds.
    #[uniffi(default)]
    pub call: Option<VideoCallCard>,
    /// The row continues the group of the row before it in
    /// `TimelineSnapshot.rows`, as the desktop groups messages, by the
    /// server's `Message_GroupingPeriod`: draw it without avatar and name.
    /// The host still starts a group under a day line and under the unread
    /// divider it draws (both hang on the device). `false` for the first
    /// row, so for a thread's first loaded reply, and for a thread's parent.
    /// The oldest row can turn `true` when an older page arrives, and a row
    /// either way when the one before it comes, goes or changes, or when the
    /// server's period changes: its `revision` changes with it.
    #[uniffi(default = false)]
    pub follows_previous: bool,
    /// Beside `Delivery::Failed` only: an attempt to send the message ended
    /// without the server's own word on it (the answer was lost, a time-out,
    /// a proxy's page), and nothing has settled it since. Others may read it
    /// already: say "This message may have been sent", never "not sent".
    /// `Room.retry_send` does not send it twice (the server keeps one message
    /// per id), and the server's copy turns the row `Sent` whenever it comes.
    /// `false`: as far as is known the message is not on the server, by its
    /// own answer or because the request never left the device; the server's
    /// copy may still turn the row `Sent`.
    #[uniffi(default = false)]
    pub maybe_sent: bool,
    /// The room is end-to-end encrypted and this message of a person did not
    /// come encrypted: draw a small open lock beside its time, grey as the
    /// time, and say "Not encrypted" (`e2e.msg_not_encrypted`). Never beside
    /// `encrypted`, on a system, removed, undecrypted or ephemeral row, or on
    /// an own message that is not `Sent`. Every such message says it, also one
    /// from before the room was encrypted.
    #[uniffi(default = false)]
    pub open_lock: bool,
    /// The discussion this message announces: say how many messages it has
    /// and when the last one came, and open it on a tap. `None` for every
    /// other row, and once the discussion was deleted.
    #[uniffi(default)]
    pub discussion: Option<DiscussionStub>,
    /// Beside `Delivery::Waiting` only: the message stays off the disk (that
    /// of an encrypted room), so it ends with the process, whatever the host
    /// keeps (`Rustket.set_keep_unsent`). Say so where you say that it goes
    /// out by itself. False promises nothing: the message is one that may
    /// stand on the disk, which can refuse it (a full disk).
    #[uniffi(default = false)]
    pub lost_with_app: bool,
    /// In a room's rows: the thread this message starts holds a reply of the
    /// user's that was not sent (`RoomRow.unsent` of this one thread) and has
    /// no row in the room; one also sent to the room says it itself there.
    /// Also beside `thread` `None`: the reply would be the thread's first. Say
    /// it on the thread's line, beside the count of replies ("0 replies" too:
    /// alone it would read as if this message was not sent); a tap opens the
    /// thread, where the reply stands with its retry. `None` in a thread's
    /// rows and while threads are off.
    #[uniffi(default)]
    pub thread_unsent: Option<UnsentMark>,
}

/// Why a row is collapsed for its author (`MessageRow.collapsed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Collapsed {
    /// The user ignores the author in this room (`MemberAction::Ignore`).
    IgnoredAuthor,
    /// The author is the partner of this direct room, whom the user blocked
    /// (`MemberAction::Block`).
    BlockedAuthor,
}

impl From<AuthorMark> for Collapsed {
    fn from(m: AuthorMark) -> Self {
        match m {
            AuthorMark::Ignored => Self::IgnoredAuthor,
            AuthorMark::Blocked => Self::BlockedAuthor,
        }
    }
}

/// Who sent a message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Author {
    /// Open the author's profile by this id. At most 255 bytes; empty for a
    /// sender the server sent with a longer id (shown by name, no profile to
    /// open).
    pub user_id: String,
    /// For display only: on one line, cleaned of bidi controls, at most 300
    /// characters (a longer one ends with `…`), so not an exact identifier.
    pub username: Option<String>,
    /// The name to show: an integration's alias, else the real name or the
    /// user name as configured; on one line, at most 300 characters (a
    /// longer one ends with `…`). May be empty (a sender known only by id).
    pub name: String,
    /// Same-origin; needs the account's credentials (`Account.fetch_asset`).
    /// `None`: draw initials of `name`.
    pub avatar_url: Option<String>,
    /// The signed-in user sent it.
    pub is_me: bool,
}

/// What a row shows as its content.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum MessageBody {
    /// Message text. `text_cut`: this is only the beginning of the
    /// message's text (the core keeps at most 1 MiB of it, a row at most
    /// 256 KiB of weight, less when a snapshot's rows are heavy): add a note
    /// under it; a copy of it holds only that beginning.
    Rich { text: RichText, text_cut: bool },
    /// A system message ("alice joined the room"): one line, drawn centred or
    /// dimmed, without the author header. Each text argument from the
    /// server (a name, a topic) is on one line and at most 1000 characters
    /// (a longer one ends with `…`).
    System { text: LocalizedText },
    /// End-to-end encrypted and not decrypted, or with nothing to decrypt:
    /// show a placeholder; `reason` says why.
    Encrypted { reason: EncryptedReason },
    /// The message was deleted: show a placeholder.
    Removed,
}

/// Whether a message reached the server. Only messages sent from this device
/// are ever `Sending`, `Waiting` or `Failed`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Delivery {
    Sent,
    /// On its way: draw it dimmed.
    Sending,
    /// Sending failed: offer `Room.retry_send` and `Room.discard`. The message
    /// may be on the server all the same: `MessageRow.maybe_sent`.
    Failed {
        error: ErrorInfo,
    },
    /// Not sent yet: it goes out by itself while the app runs in the
    /// foreground, once `reason` is over. Say that it waits, not an error, and
    /// offer `Room.retry_send` ("send now", but not beside
    /// `WaitReason::Encryption`, which refuses it) and `Room.discard`. One that
    /// may have arrived (`MessageRow.maybe_sent`) is looked for first.
    Waiting {
        reason: WaitReason,
    },
}

/// What a message that is sent by itself waits for (`Delivery::Waiting`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum WaitReason {
    /// The connection, and the rooms' state after it.
    Connection,
    /// An earlier message of its room that waits itself.
    Earlier,
    /// It could not be sent, and is tried again in a while.
    NextTry,
    /// Its encrypted room can be written to again (the keys are loading, the
    /// room's key is missing).
    Encryption,
    /// The room's key, on a server that allows unencrypted messages:
    /// `Room.retry_send` sends it unencrypted, so say so.
    RoomKey,
}

/// `Delivery` of a pending message that waits for `waiting`.
fn waiting_delivery(waiting: WaitFor) -> Delivery {
    let reason = match waiting {
        // As good as on its way.
        WaitFor::InFlight => return Delivery::Sending,
        WaitFor::Connection => WaitReason::Connection,
        WaitFor::Earlier => WaitReason::Earlier,
        WaitFor::NextTry => WaitReason::NextTry,
        WaitFor::RoomKey => WaitReason::RoomKey,
        // Left to the person (`TimelineItem::needs_user`): the question of
        // the room stands in its header.
        WaitFor::Room(Blocked::Ask(_)) | WaitFor::Encryption | WaitFor::Consent => {
            return Delivery::Failed {
                error: ErrorInfo::from(&crate::FfiError::EncryptionRequired),
            };
        }
        WaitFor::Room(Blocked::NoKey | Blocked::SettingsUnknown | Blocked::RoomUnknown) => {
            WaitReason::Encryption
        }
    };
    Delivery::Waiting { reason }
}

/// One reaction under a message.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ReactionStub {
    /// The server's own key of the reaction (`:+1:`, `:party_parrot:`),
    /// exactly as stored: what a reaction call passes back. Aliases are
    /// separate keys (`:+1:` and `:thumbsup:` can both be there). Not for
    /// display. At most 255 bytes (a longer key is counted in
    /// `MessageRow.more_reactions`).
    pub key: String,
    /// The Unicode emoji, or the `:shortcode:` of a custom emoji of the
    /// server or of an unknown one (cleaned of bidi controls).
    pub emoji: String,
    /// A custom emoji of the server: its picture (same-origin, loaded with
    /// `Account.fetch_asset`); show `emoji` until it is loaded.
    pub image_url: Option<String>,
    /// How many users reacted with it: the server's count, also when the
    /// core kept only part of the list (the newest users).
    pub count: u32,
    /// The signed-in user is known to be one of them: false when the user
    /// is not among those the core kept, also if the server has them.
    pub mine: bool,
}

/// The thread a message of a room's rows starts.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ThreadSummary {
    /// Replies (`tcount`), at least 1. The server lowers it silently when a
    /// reply is deleted, so it can lag.
    pub replies: u64,
    /// The newest reply's time (`tlm`, Unix milliseconds).
    pub last_reply_ms: Option<i64>,
    /// The first three followers (`replies`, server order) with an id of at
    /// most 255 bytes, for faces.
    pub participants: Vec<Participant>,
    /// Whether the signed-in user follows the thread.
    pub following: FollowState,
    /// The thread's unread mark, `None` when read.
    pub unread: Option<ThreadMark>,
}

/// Whether the signed-in user follows a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum FollowState {
    /// The thread's followers hold the user's id.
    Following,
    /// They do not, and the list is whole.
    NotFollowing,
    /// The list reached this client's cut and the user is not in what is
    /// left: show the bell in neither state and offer both Follow and
    /// Unfollow.
    Unknown,
}

impl FollowState {
    /// Whether user `me` (an id) follows the thread `m` starts, as the
    /// core's `own_state::follow` knows it from a list it may have cut.
    pub(crate) fn of(m: &Message, me: Option<&str>) -> Self {
        match own_state::follow(m, me) {
            OwnState::Yes => Self::Following,
            OwnState::No => Self::NotFollowing,
            OwnState::Unknown => Self::Unknown,
        }
    }
}

/// How to draw a thread's unread mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ThreadMark {
    /// The colour, by the configured indicator scheme: Rustket `Thread`;
    /// Rocket.Chat `Mention` (`tunreadUser`), else `GroupMention`
    /// (`tunreadGroup`), else `Thread`. Only while `tunread` lists the
    /// thread.
    pub variant: BadgeVariant,
    /// The Rocket.Chat scheme: a filled mark, labelled
    /// `room_timeline.rc_thread_dot_mention` for `Mention`, `_all` for
    /// `GroupMention`, `_unread` otherwise. The Rustket scheme: a dot
    /// without a label.
    pub filled: bool,
}

/// A follower of a thread, shown as a face.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct Participant {
    pub user_id: String,
    /// `/avatar/uid/<id>` of this server (load with `Account.fetch_asset`).
    pub avatar_url: String,
}

/// What only a thread handle's snapshot has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThreadInfo {
    pub tmid: String,
    /// The parent, shown above the oldest reply (also while older replies
    /// are not loaded: draw the paging row between them). No `thread`
    /// summary. `None` while it is being fetched or could not be, and also
    /// for a parent of a system type this room hides (then with neither
    /// `parent_error` nor `parent_loading`).
    pub parent: Option<MessageRow>,
    /// Why the parent could not be fetched. Retried at a reconnect, when the
    /// thread is shown again, and by `Room.load_older()`, never before the
    /// `retry_after_ms` of a `RateLimited` failure.
    pub parent_error: Option<ErrorInfo>,
    /// The screen's title: the parent's first line (at most 120
    /// characters) as `mobile.text`, else `preview.encrypted`,
    /// `sidebar.thread_removed`, or `room_panel.thread` ("Thread") when the
    /// parent is unknown, a system message or has no text.
    pub title: LocalizedText,
    /// "%{count} reply" (`room_panel.thread_replies`): the larger of the
    /// parent's `tcount` and the sent replies loaded (which counts loaded
    /// ephemeral or hidden rows too, so it can run high; `also_send_default`
    /// then errs towards `false`).
    pub replies: u64,
    /// The header's bell: `Some` once the parent is known and the bell is
    /// offered (threads on, not omnichannel, the parent not removed);
    /// `None`: show no bell.
    pub following: Option<FollowState>,
    /// The composer's "Also send to channel" checkbox
    /// (`room_panel.thread_also_send`). `None` until the thread's reply
    /// count is known: leave the box unchecked meanwhile.
    pub also_send_default: Option<bool>,
    /// The parent is asked for, also once more after a failure, or will be
    /// by itself once the connection being made is there: show a progress
    /// line in its place. False with a `parent` or a `parent_error`, for a
    /// parent this room hides, and while nothing asks for it (no connection
    /// is being made).
    #[uniffi(default)]
    pub parent_loading: bool,
}

/// What `Room.send` takes besides the text; later versions add fields with
/// defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct SendOptions {
    /// Ids of messages of this room to quote (a quote reply): sent messages
    /// shown in the timeline. Their permalinks go before the text.
    #[uniffi(default)]
    pub quoting: Vec<String>,
    /// On a thread handle: also show the reply in the room (`tshow`).
    /// Ignored on a room handle.
    #[uniffi(default)]
    pub also_to_room: bool,
    /// On a room handle: messages of other rooms (or of this one) to forward,
    /// each chosen with `Room.forward_message` since the sign-in. Their
    /// permalinks go before the quoted ones, and the text may be empty.
    #[uniffi(default)]
    pub forwarding: Vec<ForwardedMessage>,
    /// The message's id, made with `new_message_id`; `None`: the core makes
    /// one. The same id twice is one message: while this device holds a
    /// message of the user with it in this room, `send` makes nothing new and
    /// answers as for that one, whatever it became (also `Failed`).
    /// `Refused { MessageIdRefused }` for an id of another form, or of a
    /// message of somebody else or in another room.
    #[uniffi(default = None)]
    pub id: Option<String>,
    /// The person saw this text go out encrypted (the closed lock stood by the
    /// field as they tapped). When it would go out readable by the time the
    /// account takes it, nothing is made: `Refused { EncryptionChanged }`,
    /// also where the person agreed to readable text meanwhile.
    #[uniffi(default = false)]
    pub only_encrypted: bool,
}

/// A message to forward (`SendOptions.forwarding`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ForwardedMessage {
    /// The room it is in.
    pub rid: String,
    pub id: String,
}

/// Why an open room ended (`RoomObserver.on_closed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RoomClosedReason {
    /// The room was deleted, or the user left or was removed.
    Gone,
    /// The account signed out.
    SignedOut,
    /// A thread handle only: the thread's parent no longer exists
    /// (Rocket.Chat answered its fetch with "no such message", or it is of
    /// another room). A parent deleted with replies stays (`Removed`).
    ThreadGone,
}

/// A downloaded image or file of the server (`Account.fetch_asset`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct Asset {
    pub bytes: Vec<u8>,
    /// The server's `Content-Type` without its parameters, lower case, when
    /// it sent a valid one of at most 127 bytes.
    pub content_type: Option<String>,
    /// Set when `bytes` have the form of the server's own picture of a user
    /// or room without one, a small SVG with a letter, whatever the content
    /// type says. For a picture asked for as an avatar draw this, and hand the
    /// SVG to no decoder. The form does not say who made it: a member can
    /// upload such a file, and a message's picture is then shown as a file.
    #[uniffi(default)]
    pub letter: Option<LetterAvatar>,
}

/// Debug output shows the size, not the bytes, and that there is a letter,
/// not which.
impl fmt::Debug for Asset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Asset")
            .field("bytes", &self.bytes.len())
            .field("content_type", &self.content_type)
            .field("letter", &self.letter.is_some())
            .finish()
    }
}

/// What the account knows of a failed send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FailedSend {
    pub error: ErrorInfo,
    /// [`MessageRow::maybe_sent`].
    pub maybe_sent: bool,
}

/// What a timeline snapshot is built from besides the workspace.
pub(crate) struct TimelineInput<'a> {
    pub ws: &'a Workspace,
    pub url: &'a ServerUrl,
    pub rid: &'a str,
    /// Failed sends of this room by message id.
    pub failed: &'a HashMap<String, FailedSend>,
    /// The error of the last history page, if it failed. Shown only while
    /// the timeline records that page as failed (`Pagination::error`); without
    /// it, the timeline's text becomes an `Internal` error.
    pub history_error: Option<&'a ErrorInfo>,
    /// The "use real names" override of the room-list settings.
    pub real_names: Option<bool>,
    /// For the typing line (activities expire).
    pub now: Instant,
    /// The room's reading state (`rooms::reading_of`).
    pub reading: RoomReading,
    pub first_unread_id: Option<String>,
    /// The configured indicator scheme (`ui.indicator_scheme`).
    pub scheme: IndicatorScheme,
    /// [`TimelineSnapshot::viewing`].
    pub viewing: u64,
    /// The account's decryption of shown messages.
    pub shown: &'a Shown,
    /// What the account knows of the rows' calls.
    pub calls: &'a CallCards,
    /// Whether an unsent message stands on the disk, by its id.
    pub on_disk: &'a dyn Fn(&str) -> bool,
    /// The room's threads with an unsent reply that has no row in the room.
    pub threads_unsent: &'a ThreadsUnsent,
}

/// The `in_thread` excerpts of a room's `tshow` rows by parent id. Kept by
/// the open room between snapshots, so that an excerpt is made once per
/// parent version and real-names setting, not once per row per publish.
pub(crate) type Excerpts = HashMap<String, Excerpt>;

/// One parent's excerpt and what it was made from.
pub(crate) struct Excerpt {
    /// The parent's `_updatedAt` (ms); `None`: made for one snapshot only.
    stamp: Option<i64>,
    real_names: bool,
    text: String,
}

/// Characters of a parent's plain text an excerpt reads.
const EXCERPT_SOURCE_CHARS: usize = 2048;

/// Characters an excerpt shows.
const EXCERPT_CHARS: usize = 120;

/// The excerpts the `tshow` rows of `items` need, taken from `old` where
/// the parent's `_updatedAt` and `real_names` are unchanged and it is not
/// encrypted (it may have been decrypted since), made otherwise. Holds only
/// the parents these rows name.
fn excerpts(
    ws: &Workspace,
    shown: &Shown,
    rid: &str,
    real_names: bool,
    items: &[&TimelineItem],
    mut old: Excerpts,
) -> Excerpts {
    let mut out = Excerpts::new();
    for m in items.iter().map(|i| &i.message) {
        let Some(tmid) = m.tmid.as_deref().filter(|t| t.len() <= MAX_ID_LEN) else {
            continue;
        };
        if m.tshow != Some(true) || out.contains_key(tmid) {
            continue;
        }
        let parent = ws
            .timeline(rid)
            .and_then(|t| t.get(tmid))
            .map(|i| &i.message)
            .or_else(|| ws.thread(tmid).and_then(Timeline::parent))
            .filter(|p| p.rid == rid);
        let Some(parent) = parent else {
            continue;
        };
        // An ignored or blocked author's words stay hidden here as in their
        // own row. Without a stamp: made again once they are shown.
        if author_mark(ws, rid, parent).is_some() {
            let none = Excerpt {
                stamp: None,
                real_names,
                text: String::new(),
            };
            out.insert(tmid.to_owned(), none);
            continue;
        }
        let stamp = parent.updated_at.map(|d| d.timestamp_millis());
        let entry = match old.remove(tmid) {
            Some(e)
                if stamp.is_some()
                    && e.stamp == stamp
                    && e.real_names == real_names
                    && !parent.is_encrypted() =>
            {
                e
            }
            _ => Excerpt {
                stamp,
                real_names,
                text: excerpt(shown, parent, real_names),
            },
        };
        out.insert(tmid.to_owned(), entry);
    }
    out
}

/// A parent's text on one line for a `tshow` row: empty when it shows no
/// text (removed, a system message, undecrypted).
fn excerpt(shown: &Shown, parent: &Message, real_names: bool) -> String {
    if !shows_text(shown, parent) {
        return String::new();
    }
    line(
        &super::search::one_line_source(parent, EXCERPT_SOURCE_CHARS, real_names),
        EXCERPT_CHARS,
    )
}

/// The snapshot of room `input.rid`; `None` when the room has no open
/// timeline (`Workspace::open_room`). `kept` holds the room's excerpts
/// between snapshots ([`Excerpts`]).
pub(crate) fn snapshot(input: &TimelineInput<'_>, kept: &mut Excerpts) -> Option<TimelineSnapshot> {
    let ws = input.ws;
    let t = ws.timeline(input.rid)?;
    let real_names = ws.use_real_names(input.real_names);
    let shown = shown_filter(ws, input.rid);
    let items: Vec<&TimelineItem> = t.iter().filter(|i| shown(&i.message)).collect();
    let threads_on = ws.settings().threads_enabled();
    let no_unsent = ThreadsUnsent::new();
    *kept = if threads_on {
        excerpts(
            ws,
            input.shown,
            input.rid,
            real_names,
            &items,
            std::mem::take(kept),
        )
    } else {
        Excerpts::new()
    };
    let cx = RowContext {
        ws,
        url: input.url,
        failed: input.failed,
        real_names,
        marks: ws.subscription(input.rid).map(ThreadMarks::of),
        scheme: input.scheme,
        me: ws.user_id(),
        threads_on,
        room_view: true,
        threads_unsent: if threads_on {
            input.threads_unsent
        } else {
            &no_unsent
        },
        excerpts: kept,
        shown: input.shown,
        calls: input.calls,
        on_disk: input.on_disk,
        encrypted_room: room_encrypted(ws, input.rid),
    };
    let rows = message_rows(&items, &cx);
    let (id, resets) = t.epoch();
    let pagination = &t.pagination;
    let history_error = pagination.error.as_deref().map(|e| {
        input
            .history_error
            .cloned()
            .unwrap_or_else(|| generic_error(e))
    });
    Some(TimelineSnapshot {
        rid: input.rid.to_owned(),
        epoch: id.wrapping_shl(32).wrapping_add(resets),
        version: t.version(),
        header: header(ws, input.url, input.rid, real_names, input.scheme),
        unread_divider_id: unread_divider(t, ws.user_id().unwrap_or_default(), shown),
        rows,
        has_more_before: pagination.has_more_before,
        loading_before: pagination.loading_before,
        first_page_loaded: pagination.loaded,
        history_error,
        typing: ws
            .typing()
            .label(input.rid, None, input.now, ws.username())
            .map(|l| typing_text(&l)),
        reading: input.reading,
        first_unread_id: input.first_unread_id.clone(),
        thread: None,
        saved_rows: t.has_seeded(),
        viewing: input.viewing,
        loaded_from_ms: t.loaded_from(),
    })
}

/// What a thread snapshot is built from besides the workspace; the
/// [`ThreadInfo`] parts the actor keeps come made.
pub(crate) struct ThreadInput<'a> {
    pub ws: &'a Workspace,
    pub url: &'a ServerUrl,
    pub rid: &'a str,
    pub tmid: &'a str,
    /// Failed sends of the room (replies included).
    pub failed: &'a HashMap<String, FailedSend>,
    /// The error of the thread's last page (as `TimelineInput`).
    pub history_error: Option<&'a ErrorInfo>,
    pub parent_error: Option<ErrorInfo>,
    /// [`ThreadInfo::parent_loading`].
    pub parent_loading: bool,
    pub real_names: Option<bool>,
    pub now: Instant,
    pub scheme: IndicatorScheme,
    /// [`TimelineSnapshot::viewing`].
    pub viewing: u64,
    pub title: LocalizedText,
    pub also_send_default: Option<bool>,
    /// The account's decryption of shown messages.
    pub shown: &'a Shown,
    /// What the account knows of the rows' calls.
    pub calls: &'a CallCards,
    /// Whether an unsent message stands on the disk, by its id.
    pub on_disk: &'a dyn Fn(&str) -> bool,
}

/// The snapshot of open thread `input.tmid`; `None` when the workspace has
/// no timeline of it. Rows as a room's (newest first on the pool), the
/// parent on a pool of its own ([`MAX_ROW_WEIGHT`]): a heavy parent never
/// starves the replies.
pub(crate) fn thread_snapshot(input: &ThreadInput<'_>) -> Option<TimelineSnapshot> {
    let ws = input.ws;
    let t = ws.thread(input.tmid).filter(|t| t.rid() == input.rid)?;
    let real_names = ws.use_real_names(input.real_names);
    let shown = shown_filter(ws, input.rid);
    let none = Excerpts::new();
    let no_unsent = ThreadsUnsent::new();
    let cx = RowContext {
        ws,
        url: input.url,
        failed: input.failed,
        real_names,
        marks: None,
        scheme: input.scheme,
        me: ws.user_id(),
        threads_on: ws.settings().threads_enabled(),
        room_view: false,
        threads_unsent: &no_unsent,
        excerpts: &none,
        shown: input.shown,
        calls: input.calls,
        on_disk: input.on_disk,
        encrypted_room: room_encrypted(ws, input.rid),
    };
    let items: Vec<&TimelineItem> = t.iter().filter(|i| shown(&i.message)).collect();
    let rows = message_rows(&items, &cx);
    let parent = t.parent().filter(|p| shown(p)).map(|p| {
        row_of(
            p,
            None,
            &DeliveryState::Sent,
            &cx,
            &Cell::new(MAX_ROW_WEIGHT),
        )
    });
    let sent_replies = t.iter().filter(|i| !i.is_pending()).count() as u64;
    let replies = t
        .parent()
        .and_then(|p| p.tcount)
        .unwrap_or(0)
        .max(sent_replies);
    let (id, resets) = t.epoch();
    let pagination = &t.pagination;
    let history_error = pagination.error.as_deref().map(|e| {
        input
            .history_error
            .cloned()
            .unwrap_or_else(|| generic_error(e))
    });
    let mut header = header(ws, input.url, input.rid, real_names, input.scheme);
    // A thread handle joins nothing (`Room.join` refuses it).
    header.join = None;
    // Nor does it start a call.
    header.video_call = None;
    let following = t
        .parent()
        .filter(|p| header.threads && p.t.as_deref() != Some("rm"))
        .map(|p| FollowState::of(p, ws.user_id()));
    Some(TimelineSnapshot {
        rid: input.rid.to_owned(),
        epoch: id.wrapping_shl(32).wrapping_add(resets),
        version: t.version(),
        header,
        unread_divider_id: None,
        rows,
        has_more_before: pagination.has_more_before,
        loading_before: pagination.loading_before,
        first_page_loaded: pagination.loaded,
        history_error,
        typing: ws
            .typing()
            .label(input.rid, Some(input.tmid), input.now, ws.username())
            .map(|l| typing_text(&l)),
        reading: RoomReading::NotWaiting,
        first_unread_id: None,
        thread: Some(ThreadInfo {
            tmid: input.tmid.to_owned(),
            parent,
            parent_error: input.parent_error.clone(),
            title: input.title.clone(),
            replies,
            following,
            also_send_default: input.also_send_default,
            parent_loading: input.parent_loading,
        }),
        saved_rows: t.has_seeded(),
        viewing: input.viewing,
        loaded_from_ms: t.loaded_from(),
    })
}

/// Key of [`ThreadInfo::title`] while the parent is unknown, a system
/// message or has no text.
pub(crate) const KEY_THREAD: &str = "room_panel.thread";

/// [`ThreadInfo::title`] of a thread whose parent is `parent`: Rocket.Chat's
/// `makeThreadName` as the core makes it (`room_list::thread_title`).
/// An encrypted parent `shown` has not decrypted is `preview.encrypted`.
pub(crate) fn thread_title(parent: Option<&Message>, shown: &Shown) -> LocalizedText {
    let Some(p) = parent.filter(|p| p.t.as_deref() == Some("rm") || !p.is_system()) else {
        return LocalizedText::new(KEY_THREAD);
    };
    let title = match core_list::thread_title(p) {
        core_list::ThreadTitle::Text(_) if !encryption::readable(shown, p) => {
            core_list::ThreadTitle::Encrypted
        }
        title => title,
    };
    match title {
        core_list::ThreadTitle::Removed | core_list::ThreadTitle::Unavailable => {
            LocalizedText::new("sidebar.thread_removed")
        }
        core_list::ThreadTitle::Encrypted => LocalizedText::new("preview.encrypted"),
        core_list::ThreadTitle::Loading => LocalizedText::new(KEY_THREAD),
        core_list::ThreadTitle::Text(t) => {
            let value = line(&t, EXCERPT_CHARS);
            if value.is_empty() {
                LocalizedText::new(KEY_THREAD)
            } else {
                LocalizedText::new(super::room_list::KEY_VERBATIM)
                    .arg("text", TextValue::Text { value })
            }
        }
    }
}

/// The heaviest a row's content (its text and its attachments, as UniFFI
/// writes them) may be: a body of [`MAX_TEXT_WEIGHT`] and as much again for
/// its attachments.
pub(crate) const MAX_ROW_WEIGHT: usize = 2 * MAX_TEXT_WEIGHT;

/// What every row's content may weigh, whatever the other rows weigh: more
/// than an ordinary message with a long quote and a few pictures needs.
pub(crate) const ROW_ALLOWANCE: usize = 32 * 1024;

/// What the rows of one snapshot may weigh above their allowance together;
/// newer rows draw on it first. Every publish copies every row, so one
/// snapshot's rows weigh at most `rows * ROW_ALLOWANCE + PUBLISH_POOL`
/// besides their fixed fields, whatever the messages hold.
pub(crate) const PUBLISH_POOL: usize = 4 * 1024 * 1024;

/// Whether the timeline of `rid` shows a message: not a system message the
/// server's or the room's settings hide, nor a `command` message, nor one
/// whose id or sender's id is longer than [`MAX_ID_LEN`] (an id cannot be
/// cut, and a row carries it in every publish).
pub(crate) fn shown_filter<'a>(ws: &'a Workspace, rid: &str) -> impl Fn(&Message) -> bool + 'a {
    let hidden = ws.settings().hide_system_messages();
    let room_sys = ws
        .room(rid)
        .and_then(|e| e.room.as_ref())
        .and_then(|r| r.sys_mes.as_ref());
    move |m: &Message| {
        // `command` messages (omnichannel signalling) are never shown, in any
        // room; the desktop's rule lives outside the core
        // (`omnichannel::system::hidden`), so it is repeated here.
        m.id.len() <= MAX_ID_LEN
            && m.u.id.len() <= MAX_ID_LEN
            && m.t.as_deref() != Some("command")
            && !(m.is_system()
                && system_text::is_hidden(m.t.as_deref().unwrap_or_default(), &hidden, room_sys))
    }
}

/// The number of rows the snapshot of `rid` shows (0 without a timeline).
pub(crate) fn shown_count(ws: &Workspace, rid: &str) -> usize {
    let shown = shown_filter(ws, rid);
    ws.timeline(rid)
        .map_or(0, |t| t.iter().filter(|i| shown(&i.message)).count())
}

/// An error known only by the core's text (a page or send that failed
/// before this process, or without a structured error).
fn generic_error(reason: &str) -> ErrorInfo {
    ErrorInfo {
        kind: ErrorKind::Internal,
        reason: Some(reason.to_owned()),
    }
}

/// The row above which the unread divider goes: the oldest shown message
/// after the last-seen time that is neither the user's own nor pending.
fn unread_divider(t: &Timeline, me: &str, shown: impl Fn(&Message) -> bool) -> Option<String> {
    let since = t.unread_since()?.timestamp_millis();
    t.first_unread_after(since, me, shown)
        .map(|i| i.message.id.clone())
}

/// The order key of the core's timeline.
pub(crate) fn ts_ms(m: &Message) -> i64 {
    m.ts.or(m.updated_at).map_or(0, |d| d.timestamp_millis())
}

/// The threads part of room `rid`'s header: `threads`, `threads_unread`,
/// `unread_threads`. Linear in the subscription's thread lists.
fn thread_header(
    ws: &Workspace,
    rid: &str,
    scheme: IndicatorScheme,
) -> (bool, Option<Indicator>, Vec<String>) {
    let omnichannel = ws
        .room(rid)
        .is_some_and(|e| matches!(e.room_type(), RoomType::Livechat | RoomType::Voip));
    let threads = ws.settings().threads_enabled() && !omnichannel;
    let Some(sub) = ws.subscription(rid).filter(|_| threads) else {
        return (threads, None, Vec::new());
    };
    let mark = |count: u64, variant: core_list::BadgeVariant, dot: bool| Indicator {
        count,
        variant: Some(variant.into()),
        dot,
        highlighted: false,
        marked: true,
    };
    let unread = match scheme {
        IndicatorScheme::Rustket => core_list::threads_unread(sub).map(|v| mark(0, v, true)),
        IndicatorScheme::RocketChat => {
            indicators::rc_threads_button(sub).map(|(n, v)| mark(n, v, false))
        }
    };
    let listed = sub
        .tunread
        .iter()
        .flatten()
        .filter(|t| t.len() <= MAX_ID_LEN)
        .take(MAX_UNREAD_THREADS)
        .cloned()
        .collect();
    (threads, unread, listed)
}

/// Why the server takes no file in room `rid` from anybody.
fn uploads_off(ws: &Workspace, rid: &str) -> Option<UploadAvailability> {
    if !ws.settings().file_upload_enabled() {
        Some(UploadAvailability::Off)
    } else if rustket_core::files::direct_uploads_off(ws, rid) {
        Some(UploadAvailability::OffInDirectMessages)
    } else {
        None
    }
}

/// The header of room `rid`, named and drawn as its room-list row; on a
/// thread handle too.
pub(crate) fn header(
    ws: &Workspace,
    url: &ServerUrl,
    rid: &str,
    real_names: bool,
    scheme: IndicatorScheme,
) -> RoomHeader {
    let send = match permissions::post_block(ws, rid) {
        Some(block) => block.into(),
        None if matches!(encryption::send_mode(ws, rid), Mode::Blocked) => {
            match encryption::question(ws, rid) {
                Some(why) => SendAvailability::AskUnencrypted {
                    why,
                    key_locked: why == UnencryptedReason::NoKey
                        && encryption::block(ws, rid) == EncryptionBlock::Locked,
                },
                None => SendAvailability::EncryptionRequired {
                    block: encryption::block(ws, rid),
                },
            }
        }
        None => SendAvailability::Allowed,
    };
    let encryption = encryption::room(ws, rid);
    let video_call = calls::offer(ws, rid);
    let (threads, threads_unread, unread_threads) = thread_header(ws, rid, scheme);
    // While the keys load the host keeps its button, if there is one.
    let keys_load = send
        == SendAvailability::EncryptionRequired {
            block: EncryptionBlock::KeysLoading,
        };
    // No key makes a file go there: the same answer before and after the load.
    let files_refused = || {
        let s = outgoing::settings(ws);
        !s.encrypt_files && !s.allow_unencrypted
    };
    let upload = if send != SendAvailability::Allowed && !keys_load {
        UploadAvailability::Blocked
    } else if keys_load && files_refused() {
        UploadAvailability::Encrypted
    } else if let Some(off) = uploads_off(ws, rid).filter(|_| keys_load) {
        off
    } else if let UploadMode::Refused(r) = encryption::upload_mode(ws, rid) {
        match r {
            UploadRefusal::FilesMustBeEncrypted => UploadAvailability::Encrypted,
            UploadRefusal::Blocked(_) => UploadAvailability::Blocked,
        }
    } else {
        uploads_off(ws, rid).unwrap_or(UploadAvailability::Allowed)
    };
    let upload_max_bytes = ws.settings().file_upload_max_size();
    let join = (send == SendAvailability::NotJoined && permissions::can_join(ws, rid)).then(|| {
        JoinOffer {
            code_required: permissions::needs_join_code(ws, rid),
        }
    });
    let details_digest = {
        let mut h = DefaultHasher::new();
        super::details::details(ws, url, rid, real_names).hash(&mut h);
        h.finish()
    };
    let Some(entry) = ws.room(rid) else {
        // Not synced yet (a room opened from a link).
        return RoomHeader {
            name: label(rid, MAX_LABEL),
            kind: RoomKind::Channel,
            avatar_url: avatar_url(
                url,
                &Avatar::Room {
                    rid: rid.to_owned(),
                    etag: None,
                },
                rid,
            ),
            topic: None,
            send,
            can_react: permissions::can_react(ws, rid),
            dm_status: None,
            threads,
            threads_unread,
            unread_threads,
            upload,
            upload_max_bytes,
            join,
            details_digest,
            encryption,
            video_call,
        };
    };
    // Drawn as the room-list row is (`room_list::item`), without the row's
    // preview: that is a pass over the room's last message.
    let kind = core_list::room_kind(entry);
    let partner = (kind == core_list::RoomKind::Direct)
        .then(|| dm_partner(ws, entry))
        .flatten();
    let avatar = match partner {
        Some(u) if u.len() <= MAX_ID_LEN => Avatar::User {
            username: u.to_owned(),
        },
        // As the room list draws it: the room's picture without an etag.
        Some(_) => Avatar::Room {
            rid: rid.to_owned(),
            etag: None,
        },
        None => Avatar::Room {
            rid: rid.to_owned(),
            etag: entry
                .room
                .as_ref()
                .and_then(|r| r.avatar_etag.as_deref())
                .filter(|e| e.len() <= MAX_ID_LEN)
                .map(str::to_owned),
        },
    };
    RoomHeader {
        name: label(&core_list::display_name(ws, entry, real_names), MAX_LABEL),
        kind: kind.into(),
        avatar_url: avatar_url(url, &avatar, rid),
        topic: entry
            .room
            .as_ref()
            .and_then(|r| r.topic.as_deref())
            .map(|t| line(t, MAX_LINE))
            .filter(|t| !t.is_empty()),
        send,
        can_react: permissions::can_react(ws, rid),
        dm_status: partner.map(|u| ws.presence().status_by_username(u).into()),
        threads,
        threads_unread,
        unread_threads,
        upload,
        upload_max_bytes,
        join,
        details_digest,
        encryption,
        video_call,
    }
}

/// The DM partner the room list names and draws a direct room by: the
/// first other user name of the room, else of the subscription's name (the
/// core's `room_list::other_participants`, which it does not export).
pub(crate) fn dm_partner<'e>(ws: &Workspace, e: &'e RoomEntry) -> Option<&'e str> {
    let me = ws.username().unwrap_or_default();
    let listed = e
        .room
        .as_ref()
        .and_then(|r| r.usernames.as_ref())
        .and_then(|l| l.iter().find(|u| *u != me));
    if let Some(u) = listed {
        return Some(u);
    }
    e.name()
        .split(',')
        .map(str::trim)
        .find(|u| !u.is_empty() && *u != me)
}

/// What every row needs besides its item.
struct RowContext<'a> {
    ws: &'a Workspace,
    url: &'a ServerUrl,
    failed: &'a HashMap<String, FailedSend>,
    real_names: bool,
    /// The room subscription's unread threads, built once per snapshot.
    marks: Option<ThreadMarks<'a>>,
    scheme: IndicatorScheme,
    /// The signed-in user's id (`following`).
    me: Option<&'a str>,
    threads_on: bool,
    /// The rows of a room (not of a thread): `thread` and `in_thread` are
    /// filled only there.
    room_view: bool,
    /// The room's threads with an unsent reply; empty as `thread` is `None`.
    threads_unsent: &'a ThreadsUnsent,
    excerpts: &'a Excerpts,
    /// The account's decryption: whether a row is decrypted.
    shown: &'a Shown,
    calls: &'a CallCards,
    on_disk: &'a dyn Fn(&str) -> bool,
    /// The room is end-to-end encrypted now.
    encrypted_room: bool,
}

/// The thread summary of a room's row `m` (see [`MessageRow::thread`]).
fn thread_summary(m: &Message, cx: &RowContext<'_>) -> Option<ThreadSummary> {
    if !cx.room_view || !cx.threads_on {
        return None;
    }
    let replies = m.tcount.filter(|n| *n > 0)?;
    let participants = m
        .replies
        .iter()
        .flatten()
        .filter(|u| u.len() <= MAX_ID_LEN)
        .take(3)
        .map(|u| Participant {
            user_id: u.clone(),
            avatar_url: cx.url.avatar_user_id(u, Some(AVATAR_PX)),
        })
        .collect();
    Some(ThreadSummary {
        replies,
        last_reply_ms: m.tlm.map(|d| d.timestamp_millis()),
        participants,
        following: FollowState::of(m, cx.me),
        unread: cx
            .marks
            .as_ref()
            .and_then(|marks| marks.dot(&m.id, cx.scheme))
            .map(|v| ThreadMark {
                variant: v.into(),
                filled: cx.scheme == IndicatorScheme::RocketChat,
            }),
    })
}

/// The rows of `items`, the shown messages of a timeline, oldest first. The
/// newest, which a room shows first, draw on the snapshot's pool first.
fn message_rows(items: &[&TimelineItem], cx: &RowContext<'_>) -> Vec<MessageRow> {
    let pool = Cell::new(PUBLISH_POOL);
    let mut rows: Vec<MessageRow> = items
        .iter()
        .enumerate()
        .rev()
        .map(|(i, item)| {
            let prev = i.checked_sub(1).map(|p| &items[p].message);
            row_of(&item.message, prev, &item.state, cx, &pool)
        })
        .collect();
    rows.reverse();
    rows
}

/// The row of message `m` in delivery state `state`; `prev`: the message of
/// the row before it. Its content weighs at most [`MAX_ROW_WEIGHT`] and
/// [`ROW_ALLOWANCE`] plus what is left of `pool`, which takes what it
/// weighs above the allowance. The attachments without their texts come
/// first, within half of that limit; then the body, from what is left (at
/// least the other half); then the attachments' texts.
fn row_of(
    m: &Message,
    prev: Option<&Message>,
    state: &DeliveryState,
    cx: &RowContext<'_>,
    pool: &Cell<usize>,
) -> MessageRow {
    let limit = MAX_ROW_WEIGHT.min(ROW_ALLOWANCE.saturating_add(pool.get()));
    let mut actx = cx.attachment_context();
    // A system or removed message shows none; an undecrypted one may carry
    // plaintext next to its envelope that must not be shown.
    let shows = shows_text(cx.shown, m);
    actx.decrypted = shows && m.is_encrypted();
    let (shells, fixed, left_out) = if shows {
        attachment::shells(m, &actx, limit / 2)
    } else {
        (Vec::new(), 0, 0)
    };
    let budget = Cell::new(limit - fixed);
    let body = body(m, cx, &budget);
    let (reactions, more_reactions) = if matches!(body, MessageBody::System { .. }) {
        (Vec::new(), 0)
    } else {
        reactions(m, cx.ws, cx.url)
    };
    let tmid = m.tmid.as_deref().filter(|t| t.len() <= MAX_ID_LEN);
    let in_thread = tmid
        .filter(|_| cx.room_view && cx.threads_on && m.tshow == Some(true))
        .map(|t| {
            cx.excerpts
                .get(t)
                .map(|e| e.text.clone())
                .unwrap_or_default()
        });
    let failed = matches!(state, DeliveryState::Failed { .. })
        .then(|| cx.failed.get(&m.id))
        .flatten();
    let mut row = MessageRow {
        id: m.id.clone(),
        revision: 0,
        ts_ms: ts_ms(m),
        author: author(m, cx),
        edited: m.is_edited() && cx.ws.settings().show_edited_status(),
        thread: thread_summary(m, cx),
        thread_unsent: cx.threads_unsent.get(&m.id).copied(),
        tmid: tmid.map(str::to_owned),
        in_thread,
        attachments: attachment::fill(shells, &actx.rich, &budget),
        more_attachments: if shows {
            m.bounded
                .more_attachments
                .saturating_add(u32::try_from(left_out).unwrap_or(u32::MAX))
        } else {
            0
        },
        part_hidden: shows && m.bounded.part_hidden,
        reactions,
        more_reactions,
        ephemeral: cx.ws.is_ephemeral(&m.rid, &m.id),
        encrypted: encryption::mark(cx.shown, m),
        collapsed: author_mark(cx.ws, &m.rid, m).map(Collapsed::from),
        call: calls::card(m, cx.ws, cx.url, cx.calls),
        follows_previous: prev
            .is_some_and(|p| continues_author(p, m, cx.ws.settings().grouping_period_secs())),
        delivery: match state {
            DeliveryState::Sent => Delivery::Sent,
            DeliveryState::Sending => Delivery::Sending,
            DeliveryState::Failed {
                waiting: Some(waiting),
                ..
            } => waiting_delivery(*waiting),
            DeliveryState::Failed { error, .. } => Delivery::Failed {
                error: failed.map_or_else(|| generic_error(error), |f| f.error.clone()),
            },
        },
        maybe_sent: failed.is_some_and(|f| f.maybe_sent),
        open_lock: cx.encrypted_room
            && matches!(state, DeliveryState::Sent)
            && shown::came_unencrypted(m)
            && !cx.ws.is_ephemeral(&m.rid, &m.id),
        discussion: super::discussions::stub(m),
        lost_with_app: false,
        body,
    };
    row.lost_with_app = matches!(row.delivery, Delivery::Waiting { .. })
        && !persistable(cx.ws, m, (cx.on_disk)(&m.id));
    let used = limit - budget.get();
    pool.set(pool.get() - used.saturating_sub(ROW_ALLOWANCE));
    let mut h = DefaultHasher::new();
    row.hash(&mut h);
    row.revision = h.finish();
    row
}

impl RowContext<'_> {
    fn rich(&self) -> RichContext<'_> {
        RichContext {
            emoji: self.ws.emoji(),
            url: self.url,
            site: self.ws.settings().str("Site_Url"),
            real_names: self.real_names,
        }
    }

    fn attachment_context(&self) -> AttachmentContext<'_> {
        AttachmentContext {
            url: self.url,
            site: self.ws.settings().str("Site_Url"),
            rich: self.rich(),
            decrypted: false,
        }
    }
}

/// Whether `m`'s body is its text ([`MessageBody::Rich`]): not removed,
/// a system message, undecrypted (by `shown`, the account's verified test)
/// or an encrypted stub (`shown::is_stub`). Only such a message shows
/// attachments.
pub(crate) fn shows_text(shown: &Shown, m: &Message) -> bool {
    m.t.as_deref() != Some("rm") && !m.is_system() && encryption::readable(shown, m)
}

/// The body of `m`; its text takes its weight from `budget`.
fn body(m: &Message, cx: &RowContext<'_>, budget: &Cell<usize>) -> MessageBody {
    if m.t.as_deref() == Some("rm") {
        MessageBody::Removed
    } else if m.is_system() {
        MessageBody::System {
            text: system_text(m, cx.real_names),
        }
    } else if !shows_text(cx.shown, m) {
        MessageBody::Encrypted {
            reason: encryption::reason(cx.ws, cx.shown, m),
        }
    } else {
        let (text, charged, cut) =
            rich_text_charged(m, &cx.rich(), MAX_TEXT_WEIGHT.min(budget.get()));
        budget.set(budget.get().saturating_sub(charged));
        MessageBody::Rich {
            text,
            text_cut: cut || m.bounded.text_cut.is_some(),
        }
    }
}

/// The text of a system message: the core's key and arguments; each
/// argument of server text is a [`label`] of at most [`MAX_LINE`]
/// characters.
pub(crate) fn system_text(m: &Message, real_names: bool) -> LocalizedText {
    // The core copies what it describes: it gets only as much of each text
    // as `label` reads (and a little more, so that a cut still shows).
    let head = |s: &str| cut_at(s, 16 * MAX_LINE + 4).to_owned();
    let light = Message {
        // A long type is no type the core knows: the text of an unknown type
        // shows the head of it.
        t: m.t.as_deref().map(head),
        msg: head(&m.msg),
        role: m.role.as_deref().map(head),
        u: rocketchat::models::UserRef {
            id: String::new(),
            username: m.u.username.as_deref().map(head),
            name: m.u.name.as_deref().map(head),
        },
        ..Message::default()
    };
    let d = system_text::describe(&light, real_names);
    d.args
        .into_iter()
        .fold(LocalizedText::new(d.key), |t, (name, arg)| match arg {
            Arg::Text(s) => t.text(name, label(&s, MAX_LINE)),
            Arg::Key(k) => t.localized(name, LocalizedText::new(k)),
        })
}

fn author(m: &Message, cx: &RowContext<'_>) -> Author {
    author_of(m, cx.ws, cx.url, cx.real_names)
}

/// The author of `m` (also of a thread list's row): `real_names` as the
/// workspace resolves it (`Workspace::use_real_names`).
pub(crate) fn author_of(m: &Message, ws: &Workspace, url: &ServerUrl, real_names: bool) -> Author {
    let u = &m.u;
    let shown = |s: Option<&str>| s.map(|s| label(s, MAX_LABEL)).filter(|s| !s.is_empty());
    let name = shown(m.alias.as_deref())
        .or_else(|| real_names.then(|| shown(u.name.as_deref())).flatten())
        .or_else(|| u.username.as_deref().map(|n| label(n, MAX_LABEL)))
        .unwrap_or_default();
    let username = u.username.as_deref().filter(|n| !n.is_empty());
    // An integration's own avatar, when it is an image of this server.
    let own = m
        .avatar
        .as_deref()
        .filter(|a| !a.is_empty() && a.len() <= MAX_URL_LEN)
        .map(|a| url.absolute(a))
        .filter(|a| url.is_credentialed_asset(a));
    // A user name too long for an address is not used in one.
    let avatar = own.or_else(|| match username.filter(|n| n.len() <= MAX_ID_LEN) {
        Some(n) => Some(url.avatar_user(n, Some(AVATAR_PX))),
        None => (!u.id.is_empty()).then(|| url.avatar_user_id(&u.id, Some(AVATAR_PX))),
    });
    Author {
        user_id: u.id.clone(),
        username: username.map(|n| label(n, MAX_LABEL)),
        name,
        avatar_url: avatar,
        is_me: ws.user_id().is_some_and(|id| id == u.id),
    }
}

/// The most reactions one row lists (`MessageRow.reactions`).
pub(crate) const MAX_REACTIONS: usize = 50;

/// The reactions a row lists and how many more the message has: at most
/// [`MAX_REACTIONS`], the user's own first, then the others by key, listed
/// by key; a key longer than [`MAX_ID_LEN`] is never listed, and the keys
/// the core dropped (`more_reactions` of its marks) count as more. Only the
/// listed ones are resolved. A custom emoji of the server wins over a
/// Unicode emoji of the same name, as on the desktop. The count of a list
/// the core cut is its original one; `mine` is set only when the user is
/// known to be in it.
fn reactions(m: &Message, ws: &Workspace, url: &ServerUrl) -> (Vec<ReactionStub>, u32) {
    let me = ws.username();
    let given: Vec<(&String, &rocketchat::models::Reaction)> = m
        .reactions
        .iter()
        .flatten()
        .filter(|(_, r)| !r.usernames.is_empty())
        .collect();
    let mine = |code: &str| own_state::reaction(m, code, me) == OwnState::Yes;
    // In key order (the map's): the user's own, then the others.
    let mut kept: Vec<(&String, &rocketchat::models::Reaction, bool)> = Vec::new();
    let mut others = Vec::new();
    for (code, r) in &given {
        if code.len() > MAX_ID_LEN {
            continue;
        }
        if mine(code) {
            if kept.len() < MAX_REACTIONS {
                kept.push((code, r, true));
            }
        } else if others.len() < MAX_REACTIONS {
            others.push((*code, *r));
        }
    }
    let room = MAX_REACTIONS - kept.len();
    kept.extend(
        others
            .into_iter()
            .take(room)
            .map(|(code, r)| (code, r, false)),
    );
    kept.sort_unstable_by(|a, b| a.0.cmp(b.0));
    let more = u32::try_from(given.len() - kept.len())
        .unwrap_or(u32::MAX)
        .saturating_add(m.bounded.more_reactions);
    let listed = kept
        .into_iter()
        .map(|(code, _, mine)| {
            let resolved = ws.emoji().resolve(code);
            ReactionStub {
                key: code.clone(),
                emoji: match &resolved {
                    Some(ResolvedEmoji::Unicode(u)) => (*u).to_owned(),
                    _ => shown_label(code).into_owned(),
                },
                image_url: resolved.as_ref().and_then(|e| e.custom_url(url)),
                count: u32::try_from(own_state::reaction_count(m, code)).unwrap_or(u32::MAX),
                mine,
            }
        })
        .collect();
    (listed, more)
}

/// The desktop's typing line as keys: `typing.<activity>` for one user,
/// `typing.<activity>_many` for several (the `_many` keys are separate
/// strings, not a plural group), with `names` a name, `typing.and` or the
/// plural group `typing.and_others`.
pub(crate) fn typing_text(l: &TypingLabel) -> LocalizedText {
    let names: Vec<String> = l.usernames.iter().map(|n| label(n, MAX_LABEL)).collect();
    let names = match (names.as_slice(), l.others()) {
        ([one], 0) => TextValue::Text { value: one.clone() },
        ([rest @ .., last], 0) => TextValue::Localized {
            value: LocalizedText::new("typing.and")
                .text("first", rest.join(", "))
                .text("last", last.clone()),
        },
        (list, others) => TextValue::Localized {
            value: LocalizedText::new("typing.and_others")
                .text("first", list.join(", "))
                .count("count", i64::try_from(others).unwrap_or(i64::MAX)),
        },
    };
    let key = l.activity.i18n_key();
    let key = if l.count > 1 {
        format!("{key}_many")
    } else {
        key.to_owned()
    };
    LocalizedText::new(key).arg("names", names)
}

/// One text per system message type and per typing shape, for the test that
/// every emitted key exists in the desktop locales.
#[cfg(test)]
pub(crate) fn locale_samples() -> Vec<LocalizedText> {
    use rustket_core::typing::Activity;
    const TYPES: &[&str] = &[
        "uj",
        "ujt",
        "ut",
        "ul",
        "ult",
        "wm",
        "r",
        "au",
        "ui",
        "uir",
        "ru",
        "added-user-to-team",
        "removed-user-from-team",
        "user-converted-to-team",
        "user-converted-to-channel",
        "user-removed-room-from-team",
        "user-deleted-room-from-team",
        "user-added-room-to-team",
        "rm",
        "user-muted",
        "user-unmuted",
        "mute_unmute",
        "user-banned",
        "user-unbanned",
        "subscription-role-added",
        "subscription-role-removed",
        "new-owner",
        "owner-removed",
        "new-moderator",
        "moderator-removed",
        "new-leader",
        "leader-removed",
        "room-archived",
        "room-unarchived",
        "room-removed-read-only",
        "room-set-read-only",
        "room-allowed-reacting",
        "room-disallowed-reacting",
        "room_changed_privacy",
        "room_changed_topic",
        "room_changed_avatar",
        "room_changed_announcement",
        "room_changed_description",
        "room_e2e_enabled",
        "room_e2e_disabled",
        "message_pinned",
        "message_pinned_e2e",
        "discussion-created",
        "videoconf",
        "command",
        "abac-removed-user-from-room",
        "livechat-started",
        "livechat-close",
        "livechat_video_call",
        "livechat_navigation_history",
        "livechat_transfer_history",
        "livechat_transfer_history_fallback",
        "livechat_transcript_history",
        "omnichannel_placed_chat_on_hold",
        "omnichannel_on_hold_chat_resumed",
        "omnichannel_priority_change_history",
        "omnichannel_sla_change_history",
        "a-type-from-a-newer-server",
    ];
    let mut out = Vec::new();
    for t in TYPES {
        // `msg` variants: a value, none (topic cleared, close without a
        // comment), privacy kinds.
        for msg in ["bob", "", "public", "private"] {
            for role in [
                None,
                Some("owner"),
                Some("moderator"),
                Some("leader"),
                Some("x"),
            ] {
                let m = Message {
                    t: Some((*t).to_owned()),
                    msg: msg.to_owned(),
                    role: role.map(str::to_owned),
                    u: rocketchat::models::UserRef {
                        id: "u1".into(),
                        username: Some("alice".into()),
                        name: Some("Alice".into()),
                    },
                    ..Message::default()
                };
                out.push(system_text(&m, true));
            }
        }
    }
    for activity in [Activity::Typing, Activity::Recording, Activity::Uploading] {
        for (names, count) in [(1, 1), (2, 2), (3, 3), (3, 5)] {
            out.push(typing_text(&TypingLabel {
                usernames: (0..names).map(|i| format!("user{i}")).collect(),
                count,
                activity,
            }));
        }
    }
    // Thread titles: unknown, text, removed, encrypted, a system parent, an
    // empty one.
    let parent = |extra: serde_json::Value| -> Message {
        let mut v = serde_json::json!({"_id": "p", "rid": "r", "msg": "hello", "u": {"_id": "u1"}});
        for (k, x) in extra.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        serde_json::from_value(v).unwrap_or_default()
    };
    let shown = Shown::new();
    out.push(thread_title(None, &shown));
    for extra in [
        serde_json::json!({}),
        serde_json::json!({"t": "rm"}),
        serde_json::json!({"t": "e2e", "e2e": "pending", "msg": "x"}),
        serde_json::json!({"t": "uj"}),
        serde_json::json!({"msg": ""}),
    ] {
        out.push(thread_title(Some(&parent(extra)), &shown));
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::attachment::{AttachmentContent, FileMedia};
    use super::super::rich::weight;
    use super::*;
    use rocketchat::RcDate;
    use rocketchat::models::{Room, Setting, Subscription, User};
    use rustket_core::Change;
    use serde_json::{Value, json};

    /// 2026-11-07T16:00:00Z.
    const T0: i64 = 1_794_067_200_000;

    fn ts(offset_ms: i64) -> String {
        RcDate::from_millis(T0 + offset_ms).unwrap().to_iso()
    }

    fn server() -> ServerUrl {
        ServerUrl::parse("https://chat.example.com").unwrap()
    }

    fn room_json() -> Value {
        json!({"_id": "r", "t": "c", "name": "general",
               "topic": "Release \u{202E}notes\nand  plans", "sysMes": ["ul"]})
    }

    fn sub_json() -> Value {
        json!({"_id": "s", "rid": "r", "t": "c", "name": "general",
               "u": {"_id": "me", "username": "me"}, "ls": ts(1_500)})
    }

    fn setting(ws: &mut Workspace, id: &str, value: Value) {
        ws.apply_setting(
            Change::Updated,
            Setting {
                id: id.into(),
                value,
                ..Default::default()
            },
        );
    }

    /// Signed in as `me`; room `r` with `room` and `sub` when given.
    fn workspace(room: Option<Value>, sub: Option<Value>) -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value::<User>(
                json!({"_id": "me", "username": "me", "name": "Me Myself"}),
            )
            .unwrap(),
        );
        if let Some(r) = room {
            ws.apply_room(Change::Inserted, serde_json::from_value::<Room>(r).unwrap());
        }
        if let Some(s) = sub {
            ws.apply_subscription(
                Change::Inserted,
                serde_json::from_value::<Subscription>(s).unwrap(),
            );
        }
        ws
    }

    fn open() -> Workspace {
        let mut ws = workspace(Some(room_json()), Some(sub_json()));
        ws.open_room("r");
        ws
    }

    fn msg(id: &str, offset_ms: i64, user: &str, extra: Value) -> Message {
        serde_json::from_value(msg_json(id, offset_ms, user, extra)).unwrap()
    }

    /// [`msg`] built without the core's size gate (the inherent
    /// `Message::deserialize`): for the facade's own bounds, which the
    /// gate's smaller cuts would otherwise reach first.
    fn ungated(id: &str, offset_ms: i64, user: &str, extra: Value) -> Message {
        Message::deserialize(msg_json(id, offset_ms, user, extra)).unwrap()
    }

    fn msg_json(id: &str, offset_ms: i64, user: &str, extra: Value) -> Value {
        let mut v = json!({
            "_id": id, "rid": "r", "msg": format!("text of {id}"), "ts": ts(offset_ms),
            "_updatedAt": ts(offset_ms),
            "u": {"_id": format!("id-{user}"), "username": user,
                  "name": format!("{} Real", user.to_uppercase())}
        });
        if user == "me" {
            v["u"]["_id"] = json!("me");
        }
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        v
    }

    struct Snap<'a> {
        failed: HashMap<String, FailedSend>,
        history_error: Option<ErrorInfo>,
        real_names: Option<bool>,
        scheme: IndicatorScheme,
        excerpts: std::cell::RefCell<Excerpts>,
        ws: &'a Workspace,
        shown: Shown,
        calls: CallCards,
        threads_unsent: ThreadsUnsent,
    }

    impl<'a> Snap<'a> {
        fn new(ws: &'a Workspace) -> Self {
            Self {
                failed: HashMap::new(),
                history_error: None,
                real_names: None,
                scheme: IndicatorScheme::Rustket,
                excerpts: Default::default(),
                ws,
                shown: Shown::new(),
                calls: CallCards::default(),
                threads_unsent: ThreadsUnsent::new(),
            }
        }

        fn take(&self) -> Option<TimelineSnapshot> {
            let url = server();
            snapshot(
                &TimelineInput {
                    ws: self.ws,
                    url: &url,
                    rid: "r",
                    failed: &self.failed,
                    history_error: self.history_error.as_ref(),
                    real_names: self.real_names,
                    now: Instant::now(),
                    reading: RoomReading::NotWaiting,
                    first_unread_id: None,
                    viewing: 0,
                    scheme: self.scheme,
                    shown: &self.shown,
                    calls: &self.calls,
                    on_disk: &|_| false,
                    threads_unsent: &self.threads_unsent,
                },
                &mut self.excerpts.borrow_mut(),
            )
        }
    }

    fn snap(ws: &Workspace) -> TimelineSnapshot {
        Snap::new(ws).take().unwrap()
    }

    fn row<'a>(s: &'a TimelineSnapshot, id: &str) -> &'a MessageRow {
        s.rows.iter().find(|r| r.id == id).unwrap()
    }

    fn ids(s: &TimelineSnapshot) -> Vec<&str> {
        s.rows.iter().map(|r| r.id.as_str()).collect()
    }

    fn text(v: &str) -> TextValue {
        TextValue::Text { value: v.into() }
    }

    /// The reader ignores the parent's author: its own row is collapsed, and
    /// a reply that was also sent to the room does not quote it, whatever was
    /// kept before. Once the author is no longer ignored the words are back.
    #[test]
    fn an_excerpt_has_no_words_of_an_ignored_author() {
        let mut ws = workspace(Some(room_json()), Some(sub_json()));
        ws.open_room("r");
        ws.apply_message(msg("p", 0, "alice", json!({"msg": "hello", "tcount": 1})));
        ws.apply_message(msg("r1", 100, "bob", json!({"tmid": "p", "tshow": true})));
        let mut kept = Excerpts::new();
        for (ignored, excerpt) in [
            (json!([]), "hello"),
            (json!(["id-alice"]), ""),
            (json!([]), "hello"),
        ] {
            let collapsed = excerpt.is_empty();
            let mut sub = sub_json();
            sub["ignored"] = ignored;
            ws.apply_subscription(Change::Updated, serde_json::from_value(sub).unwrap());
            let sn = Snap {
                excerpts: std::mem::take(&mut kept).into(),
                ..Snap::new(&ws)
            };
            let s = sn.take().unwrap();
            assert_eq!(row(&s, "p").collapsed.is_some(), collapsed);
            assert_eq!(row(&s, "r1").in_thread.as_deref(), Some(excerpt));
            kept = sn.excerpts.into_inner();
        }
    }

    /// An excerpt names a mentioned user as the row does, and follows a
    /// change of the setting.
    #[test]
    fn excerpts_name_users_as_the_rows_do() {
        let mut ws = workspace(Some(room_json()), Some(sub_json()));
        ws.open_room("r");
        let parent = json!({"msg": "@nadia hello", "tcount": 1,
            "md": [{"type": "PARAGRAPH", "value": [
                {"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "nadia"}},
                {"type": "PLAIN_TEXT", "value": " hello"}]}],
            "mentions": [{"_id": "u-nadia", "username": "nadia", "name": "Nadia Ali"}]});
        ws.apply_message(msg("p", 0, "alice", parent));
        ws.apply_message(msg("r1", 100, "bob", json!({"tmid": "p", "tshow": true})));
        let mut kept = Excerpts::new();
        for (real_names, said) in [
            (true, "@Nadia Ali hello"),
            (false, "@nadia hello"),
            (true, "@Nadia Ali hello"),
        ] {
            let sn = Snap {
                excerpts: std::mem::take(&mut kept).into(),
                real_names: Some(real_names),
                ..Snap::new(&ws)
            };
            let s = sn.take().unwrap();
            assert_eq!(row(&s, "r1").in_thread.as_deref(), Some(said));
            kept = sn.excerpts.into_inner();
        }
    }

    /// A `tshow` row's excerpt of a parent that quotes a message starts
    /// without the quote's link, as a search hit does.
    #[test]
    fn excerpts_leave_quote_links_out() {
        let link = "https://chat.example.com/channel/x?msg=abc";
        let parent = msg(
            "p",
            0,
            "bob",
            json!({
                "msg": format!("[ ]({link}) hello"),
                "md": [{"type": "PARAGRAPH", "value": [
                    {"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": link},
                                               "label": [{"type": "PLAIN_TEXT", "value": " "}]}},
                    {"type": "PLAIN_TEXT", "value": " hello"}]}],
                "attachments": [{"message_link": link, "text": "quoted"}],
            }),
        );
        assert_eq!(excerpt(&Shown::new(), &parent, false), "hello");
    }
    #[test]
    fn rows_by_message_kind() {
        let mut ws = open();
        setting(&mut ws, "Hide_System_Messages", json!(["uj"]));
        let encrypted = json!({"t": "e2e", "msg": "", "content": {"algorithm": "rc.v2.aes-sha2", "ciphertext": "xyz"},
                               "attachments": [{"title": "plaintext next to the envelope"}]});
        for m in [
            msg("joined", 0, "alice", json!({"t": "uj", "msg": "alice"})),
            msg("left", 100, "alice", json!({"t": "ul", "msg": "alice"})),
            msg(
                "renamed",
                200,
                "alice",
                json!({"t": "r", "msg": "new\u{202E}name"}),
            ),
            msg("removed", 300, "alice", json!({"t": "rm", "msg": ""})),
            msg("secret", 400, "bob", encrypted),
            msg(
                "edited",
                500,
                "bob",
                json!({"editedAt": ts(600), "tcount": 3}),
            ),
            msg("plain", 700, "me", json!({"tcount": 0})),
            msg(
                "command",
                800,
                "alice",
                json!({"t": "command", "msg": "promptTranscript"}),
            ),
        ] {
            ws.apply_message(m);
        }
        let s = snap(&ws);
        // `uj` hidden by the server, `ul` by the room, `command` everywhere.
        assert_eq!(ids(&s), ["renamed", "removed", "secret", "edited", "plain"]);
        assert_eq!(
            row(&s, "renamed").body,
            MessageBody::System {
                text: LocalizedText::new("room_render.sys.r")
                    .arg("user", text("alice"))
                    .arg("name", text("newname"))
            }
        );
        assert_eq!(row(&s, "removed").body, MessageBody::Removed);
        let secret = row(&s, "secret");
        assert_eq!(
            secret.body,
            MessageBody::Encrypted {
                reason: EncryptedReason::Locked
            }
        );
        assert_eq!(secret.encrypted, None);
        assert!(secret.attachments.is_empty());
        let edited = row(&s, "edited");
        assert!(edited.edited);
        assert_eq!(edited.thread.as_ref().map(|t| t.replies), Some(3));
        assert!(!edited.author.is_me);
        assert_eq!(edited.author.name, "bob");
        assert_eq!(edited.author.username.as_deref(), Some("bob"));
        assert_eq!(
            edited.author.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/bob?size=128")
        );
        let MessageBody::Rich { text: rich, .. } = &edited.body else {
            panic!("{:?}", edited.body);
        };
        assert_eq!(rich.blocks[0].spans[0].text, "text of edited");
        let plain = row(&s, "plain");
        assert!(plain.author.is_me);
        assert!(!plain.edited);
        assert_eq!(plain.thread, None);
        assert_eq!(plain.ts_ms, T0 + 700);
        assert_eq!(plain.delivery, Delivery::Sent);

        // Real names: system arguments and authors.
        let mut real = Snap::new(&ws);
        real.real_names = Some(true);
        let s = real.take().unwrap();
        assert_eq!(row(&s, "edited").author.name, "BOB Real");
        assert_eq!(
            row(&s, "renamed").body,
            MessageBody::System {
                text: LocalizedText::new("room_render.sys.r")
                    .arg("user", text("ALICE Real"))
                    .arg("name", text("newname"))
            }
        );
        // The edited mark follows the server setting.
        setting(&mut ws, "Message_ShowEditedStatus", json!(false));
        assert!(!row(&snap(&ws), "edited").edited);
    }

    #[test]
    fn authors_aliases_and_avatars() {
        let mut ws = open();
        ws.apply_message(msg(
            "bot",
            0,
            "hook",
            json!({"alias": "Deploy \u{2066}Bot", "avatar": "/avatar/deploy-bot"}),
        ));
        ws.apply_message(msg(
            "outside",
            100,
            "hook",
            json!({"avatar": "https://evil.example/a.png"}),
        ));
        ws.apply_message(msg("noname", 200, "x", json!({"u": {"_id": "u9"}})));
        let s = snap(&ws);
        let bot = &row(&s, "bot").author;
        assert_eq!(bot.name, "Deploy Bot");
        assert_eq!(
            bot.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/deploy-bot")
        );
        // Not an image of this server: the user's avatar instead.
        assert_eq!(
            row(&s, "outside").author.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/hook?size=128")
        );
        let noname = &row(&s, "noname").author;
        assert_eq!(noname.username, None);
        assert_eq!(
            noname.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/uid/u9?size=128")
        );
    }

    #[test]
    fn attachments_and_reactions() {
        let mut ws = open();
        // A custom emoji named like a Unicode one (`:parrot:` is 🦜).
        ws.apply_custom_emoji(
            Change::Inserted,
            rocketchat::models::CustomEmoji {
                id: "e1".into(),
                name: "parrot".into(),
                aliases: Vec::new(),
                extension: "gif".into(),
                etag: None,
                updated_at: None,
            },
        );
        ws.apply_message(msg(
            "att",
            0,
            "bob",
            json!({
                "attachments": [
                    {"title": "pic\n.png", "image_url": "/file-upload/x/pic.png", "type": "file"},
                    {"title": "clip", "video_url": "/file-upload/x/c.mp4"},
                    {"title": "voice", "audio_url": "/file-upload/x/v.ogg"},
                    {"title": "report.pdf", "type": "file", "title_link": "/file-upload/x/r.pdf"},
                    {"text": "a quoted message", "message_link": "https://chat.example.com/x"},
                    {}
                ],
                "reactions": {
                    ":thumbsup:": {"usernames": ["bob", "me"]},
                    ":parrot:": {"usernames": ["bob"]},
                    ":no_such_emoji_zz:": {"usernames": ["me"]},
                    ":ev\u{202E}il:": {"usernames": ["bob"]},
                    ":gone:": {"usernames": []}
                }
            }),
        ));
        ws.apply_message(msg(
            "upload",
            100,
            "bob",
            json!({"files": [{"_id": "f1", "name": "a.zip", "type": "application/zip"},
                             {"_id": "f2", "name": "b.mp3", "type": "audio/mpeg"}]}),
        ));
        let s = snap(&ws);
        let file = |media, url: &str, name: &str| AttachmentContent::File {
            url: format!("https://chat.example.com/file-upload/x/{url}"),
            name: Some(name.into()),
            mime: None,
            size: None,
            media,
            caption: None,
        };
        let top = |content| Attachment {
            depth: 0,
            content,
            encrypted: false,
        };
        assert_eq!(
            row(&s, "att").attachments,
            vec![
                top(AttachmentContent::Image {
                    url: "https://chat.example.com/file-upload/x/pic.png".into(),
                    full_url: "https://chat.example.com/file-upload/x/pic.png".into(),
                    width: None,
                    height: None,
                    mime: None,
                    size: None,
                    // A control character in a file name becomes `_`.
                    name: Some("pic_.png".into()),
                    caption: None,
                }),
                top(file(FileMedia::Video, "c.mp4", "clip")),
                top(file(FileMedia::Audio, "v.ogg", "voice")),
                top(file(FileMedia::Other, "r.pdf", "report.pdf")),
                top(AttachmentContent::Quote {
                    author: String::new(),
                    avatar_url: None,
                    ts_ms: None,
                    text: Some(super::super::rich::plain("a quoted message")),
                    // A link of this server, but no message named.
                    message_id: None,
                    link_host: Some("chat.example.com".into()),
                }),
                top(AttachmentContent::Card {
                    title: None,
                    link: None,
                    author: None,
                    text: None,
                    link_host: None,
                }),
            ]
        );
        // As on the desktop, files show only through their attachments.
        assert_eq!(row(&s, "upload").attachments, Vec::new());
        let reaction = |key: &str, emoji: &str, image: Option<&str>, count, mine| ReactionStub {
            key: key.into(),
            emoji: emoji.into(),
            image_url: image.map(Into::into),
            count,
            mine,
        };
        assert_eq!(
            row(&s, "att").reactions,
            vec![
                reaction(":ev\u{202E}il:", ":evil:", None, 1, false),
                reaction(":no_such_emoji_zz:", ":no_such_emoji_zz:", None, 1, true),
                reaction(
                    ":parrot:",
                    ":parrot:",
                    Some("https://chat.example.com/emoji-custom/parrot.gif"),
                    1,
                    false
                ),
                reaction(
                    ":thumbsup:",
                    rustket_core::emoji::to_unicode("thumbsup").unwrap(),
                    None,
                    2,
                    true
                ),
            ]
        );
    }

    /// What the gate shortened is said on the row: a cut text, hidden
    /// attachments and parts, the original count of a cut reaction, and a
    /// stub (an encrypted message whose envelope was removed) as encrypted.
    #[test]
    fn degraded_message_rows() {
        let mut ws = open();
        let long = "x".repeat((1 << 20) + 10);
        ws.apply_message(msg("long", 0, "bob", json!({ "msg": long })));
        let atts: Vec<Value> = (0..200)
            .map(|i| json!({"title": format!("a{i}")}))
            .collect();
        let big_id = "f".repeat(300);
        ws.apply_message(msg(
            "many",
            100,
            "bob",
            json!({"attachments": atts, "file": {"_id": big_id, "name": "n"}}),
        ));
        let mut head: Vec<String> = (0..30_000).map(|i| format!("u{i:05}")).collect();
        let mut tail = head.clone();
        head.insert(0, "me".into());
        tail.push("me".into());
        ws.apply_message(msg(
            "react",
            200,
            "bob",
            json!({"reactions": {":a:": {"usernames": head}, ":b:": {"usernames": tail}}}),
        ));
        let mut stub = msg(
            "stub",
            300,
            "bob",
            json!({"t": "e2e", "msg": "", "content": {"algorithm": "rc.v2.aes-sha2", "kid": "k",
                    "iv": "aXY=", "ciphertext": "x".repeat((1 << 20) + 8192)}}),
        );
        assert!(stub.content.is_none() && stub.bounded.encrypted_too_large);
        // Even shown as processed by an app that decrypts in place.
        rustket_core::e2e::shown::set_marker(&mut stub, rustket_core::e2e::shown::DECRYPTED);
        ws.apply_message(stub);
        let s = snap(&ws);

        let MessageBody::Rich { text_cut, .. } = &row(&s, "long").body else {
            panic!("not rich");
        };
        assert!(*text_cut);
        assert!(!row(&s, "long").part_hidden);
        let many = row(&s, "many");
        // The core keeps 128 and counts the 72 it dropped; the row lists 32
        // and counts the 96 it leaves out.
        assert_eq!(many.attachments.len(), attachment::MAX_ATTACHMENTS);
        assert_eq!(
            many.more_attachments,
            200 - attachment::MAX_ATTACHMENTS as u32
        );
        assert!(many.part_hidden);
        let MessageBody::Rich { text_cut, .. } = &many.body else {
            panic!("not rich");
        };
        assert!(!*text_cut);
        let reactions = &row(&s, "react").reactions;
        assert_eq!(reactions[0].count, 30_001);
        assert!(!reactions[0].mine, "the own entry is in the dropped head");
        assert_eq!(reactions[1].count, 30_001);
        assert!(reactions[1].mine);
        assert_eq!(
            row(&s, "stub").body,
            MessageBody::Encrypted {
                reason: EncryptedReason::TooLarge
            }
        );
        assert!(row(&s, "stub").attachments.is_empty());
    }

    /// A stub (an encrypted message with neither envelope nor text) shows
    /// nothing next to its placeholder, also when it carries attachments
    /// and is marked as processed: they are not what was encrypted.
    #[test]
    fn a_stub_shows_no_attachments() {
        let mut ws = open();
        let mut stub = msg(
            "stub",
            0,
            "bob",
            json!({"t": "e2e", "msg": "", "tcount": 1, "tshow": true,
                   "attachments": [{"title": "plain.txt", "text": "not encrypted"}]}),
        );
        rustket_core::e2e::shown::set_marker(&mut stub, rustket_core::e2e::shown::DECRYPTED);
        assert!(
            rustket_core::e2e::shown::is_stub(&stub)
                && rustket_core::e2e::shown::is_decrypted(&stub)
        );
        ws.apply_message(stub);
        let s = snap(&ws);
        let r = row(&s, "stub");
        assert_eq!(
            r.body,
            MessageBody::Encrypted {
                reason: EncryptedReason::Unsupported
            }
        );
        assert!(r.attachments.is_empty(), "{:?}", r.attachments);
        assert_eq!((r.more_attachments, r.part_hidden), (0, false));
    }

    /// The message's own attachments that get no row (past the 32nd or past
    /// half the row's weight) are counted with the core's drops; a quote's
    /// nested ones are not.
    #[test]
    fn attachments_the_row_leaves_out_are_counted() {
        let cards = |n: usize| -> Vec<Value> {
            (0..n).map(|i| json!({"title": format!("a{i}")})).collect()
        };
        let counted = |m: Message| {
            let id = m.id.clone();
            let mut ws = open();
            ws.apply_message(m);
            let s = snap(&ws);
            let r = row(&s, &id);
            (r.attachments.len(), r.more_attachments)
        };
        let max = attachment::MAX_ATTACHMENTS;
        for (n, more) in [(40, 8), (140, 108), (3, 0)] {
            let m = msg("m", 0, "bob", json!({"attachments": cards(n)}));
            assert_eq!(counted(m), (n.min(max), more), "{n}");
        }
        // Past half the row's weight: cards of about 10 KiB each.
        let wide = "𝔵".repeat(300);
        let heavy: Vec<Value> = (0..32)
            .map(|i| {
                json!({"title": wide, "author_name": wide,
                       "title_link": format!("https://l.example/{i}/{}", "p".repeat(7_900))})
            })
            .collect();
        let (listed, more) = counted(ungated("w", 0, "bob", json!({"attachments": heavy})));
        assert!(0 < listed && listed < max, "{listed}");
        assert_eq!(listed + more as usize, max);
        // 31 cards and a quote with 3 nested cards: 32 rows and every own
        // attachment listed; the nested rows past the 32nd are not counted.
        let quote = |nested: usize| {
            json!({"message_link": "https://chat.example.com/channel/x?msg=q",
                   "attachments": cards(nested)})
        };
        let mut atts = cards(31);
        atts.push(quote(3));
        let m = msg("q", 0, "bob", json!({"attachments": atts.clone()}));
        assert_eq!(counted(m), (max, 0));
        atts.extend(cards(2));
        let m = msg("q", 0, "bob", json!({"attachments": atts}));
        assert_eq!(counted(m), (max, 2));
    }

    /// Link previews the row leaves out (past the 32nd row, or `urls`
    /// entries past the 32nd) are not counted: only the message's own
    /// attachments are.
    #[test]
    fn link_previews_the_row_leaves_out_are_not_counted() {
        let urls = |n: usize| -> Vec<Value> {
            (0..n)
                .map(|i| {
                    json!({"url": format!("https://l.example/{i}"),
                           "meta": {"ogTitle": format!("T{i}")}})
                })
                .collect()
        };
        let cards: Vec<Value> = (0..30).map(|i| json!({"title": format!("a{i}")})).collect();
        for (case, extra) in [
            json!({"attachments": cards, "urls": urls(10)}),
            json!({"urls": urls(40)}),
        ]
        .into_iter()
        .enumerate()
        {
            let mut ws = open();
            ws.apply_message(msg("m", 0, "bob", extra));
            let s = snap(&ws);
            let r = row(&s, "m");
            assert_eq!(
                (r.attachments.len(), r.more_attachments),
                (32, 0),
                "case {case}"
            );
        }
    }

    #[test]
    fn forwarded_message_row() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rocketchat/tests/fixtures/message_forwarded.json");
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        v["rid"] = json!("r");
        let id = v["_id"].as_str().unwrap().to_owned();
        let mut ws = open();
        // The server builds its links on this address.
        ws.apply_setting(
            rustket_core::Change::Updated,
            rocketchat::models::Setting {
                id: "Site_Url".into(),
                value: json!("http://localhost:3000"),
                ..Default::default()
            },
        );
        ws.apply_message(serde_json::from_value(v).unwrap());
        let s = snap(&ws);
        let r = row(&s, &id);
        // The permalinks are left out; the forwarded messages are quotes.
        assert_eq!(
            r.body,
            MessageBody::Rich {
                text: RichText { blocks: Vec::new() },
                text_cut: false,
            }
        );
        let texts: Vec<_> = r
            .attachments
            .iter()
            .map(|a| match &a.content {
                AttachmentContent::Quote { author, text, .. } => {
                    (a.depth, author.clone(), text.clone())
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            texts,
            vec![
                (
                    0,
                    "alice".into(),
                    Some(super::super::rich::plain("first forwarded"))
                ),
                (
                    0,
                    "alice".into(),
                    Some(super::super::rich::plain("second forwarded"))
                ),
            ]
        );
    }

    #[test]
    fn unread_divider_skips_own_and_pending_rows() {
        let mut ws = open();
        setting(&mut ws, "Hide_System_Messages", json!(["uj"]));
        // `ls` is T0+1.5 s; the first unread is a hidden join.
        ws.apply_message(msg("a", 0, "alice", json!({})));
        ws.apply_message(msg("j", 2_000, "carol", json!({"t": "uj", "msg": "carol"})));
        let pending = ws.new_local_message("r", "hi", None, false);
        ws.add_pending(pending.clone());
        let s = snap(&ws);
        assert!(s.rows.iter().any(|r| r.id == pending.id));
        assert_eq!(s.unread_divider_id, None, "own pending row");
        // The server's echo: still the user's own.
        let mut echo = pending.clone();
        echo.temp = None;
        echo.updated_at = echo.ts;
        ws.apply_message(echo);
        assert_eq!(snap(&ws).unread_divider_id, None, "own sent row");
        // Someone else's after it: the divider goes there. A `command`
        // message is never shown, so never gets it either.
        let later = ws.timeline("r").unwrap().iter().last().unwrap().message.ts;
        let later = later.unwrap().timestamp_millis() - T0;
        ws.apply_message(msg(
            "cmd",
            later + 500,
            "dave",
            json!({"t": "command", "msg": "promptTranscript"}),
        ));
        ws.apply_message(msg("c", later + 1_000, "carol", json!({})));
        assert_eq!(snap(&ws).unread_divider_id.as_deref(), Some("c"));
    }

    #[test]
    fn delivery_states() {
        let mut ws = open();
        let sending = ws.new_local_message("r", "hello", None, false);
        let failed = ws.new_local_message("r", "fails", None, false);
        let restored = ws.new_local_message("r", "from the outbox", None, false);
        for m in [&sending, &failed, &restored] {
            ws.add_pending(m.clone());
        }
        ws.mark_pending_failed("r", None, &failed.id, "network down");
        ws.mark_pending_failed("r", None, &restored.id, "earlier failure");
        let mut input = Snap::new(&ws);
        let error = ErrorInfo {
            kind: ErrorKind::Network,
            reason: Some("connection reset".into()),
        };
        let record = |maybe_sent| FailedSend {
            error: error.clone(),
            maybe_sent,
        };
        input.failed.insert(failed.id.clone(), record(false));
        // Of no failed row: nothing is said beside `Sending`.
        input.failed.insert(sending.id.clone(), record(true));
        let certain = row(&input.take().unwrap(), &failed.id).clone();
        input.failed.insert(failed.id.clone(), record(true));
        let s = input.take().unwrap();
        assert!(!certain.maybe_sent && row(&s, &failed.id).maybe_sent);
        assert_ne!(certain.revision, row(&s, &failed.id).revision);
        assert!(!row(&s, &sending.id).maybe_sent);
        assert!(!row(&s, &restored.id).maybe_sent);
        assert_eq!(row(&s, &sending.id).delivery, Delivery::Sending);
        assert_eq!(row(&s, &failed.id).delivery, Delivery::Failed { error });
        // One that is sent by itself says what it waits for; one behind a
        // message on its way is as good as on its way; what the person has to
        // decide is a failure.
        let required = Delivery::Failed {
            error: ErrorInfo::from(&crate::FfiError::EncryptionRequired),
        };
        let waiting = |reason| Delivery::Waiting { reason };
        let cases = [
            (WaitFor::InFlight, Delivery::Sending),
            (WaitFor::Connection, waiting(WaitReason::Connection)),
            (WaitFor::Earlier, waiting(WaitReason::Earlier)),
            (WaitFor::NextTry, waiting(WaitReason::NextTry)),
            (WaitFor::RoomKey, waiting(WaitReason::RoomKey)),
            (
                WaitFor::Room(Blocked::NoKey),
                waiting(WaitReason::Encryption),
            ),
            (WaitFor::Encryption, required.clone()),
            (WaitFor::Consent, required),
        ];
        for (why, shown) in cases {
            let mut ws = open();
            let m = ws.new_local_message("r", "waits", None, false);
            ws.add_pending(m.clone());
            ws.mark_pending_waiting("r", None, &m.id, why);
            let input = Snap::new(&ws);
            assert_eq!(row(&input.take().unwrap(), &m.id).delivery, shown);
        }
        assert_eq!(
            row(&s, &restored.id).delivery,
            Delivery::Failed {
                error: ErrorInfo {
                    kind: ErrorKind::Internal,
                    reason: Some("earlier failure".into())
                }
            }
        );
        assert!(row(&s, &sending.id).author.is_me);
    }

    #[test]
    fn revision_follows_content() {
        let mut ws = open();
        let pending = ws.new_local_message("r", "hello", None, false);
        ws.add_pending(pending.clone());
        ws.apply_message(msg("m", 0, "bob", json!({})));
        let rev = |ws: &Workspace, id: &str| row(&snap(ws), id).revision;
        let (p0, m0) = (rev(&ws, &pending.id), rev(&ws, "m"));
        assert_eq!(rev(&ws, &pending.id), p0, "equal content, equal revision");
        assert_eq!(rev(&ws, "m"), m0);
        ws.mark_pending_failed("r", None, &pending.id, "boom");
        let p1 = rev(&ws, &pending.id);
        assert_ne!(p1, p0, "failed");
        // The server's echo: sent.
        let mut echo = pending.clone();
        echo.temp = None;
        echo.updated_at = echo.ts;
        ws.apply_message(echo);
        assert_eq!(row(&snap(&ws), &pending.id).delivery, Delivery::Sent);
        assert_ne!(rev(&ws, &pending.id), p1, "sent");
        // A reaction.
        ws.apply_message(msg(
            "m",
            0,
            "bob",
            json!({"_updatedAt": ts(10), "reactions": {":smile:": {"usernames": ["me"]}}}),
        ));
        let m1 = rev(&ws, "m");
        assert_ne!(m1, m0, "reaction");
        // The author renamed: shown with real names.
        let with_names = |ws: &Workspace| {
            let mut s = Snap::new(ws);
            s.real_names = Some(true);
            row(&s.take().unwrap(), "m").revision
        };
        let named = with_names(&ws);
        ws.apply_message(msg(
            "m",
            0,
            "bob",
            json!({"_updatedAt": ts(20), "reactions": {":smile:": {"usernames": ["me"]}},
                   "u": {"_id": "id-bob", "username": "bob", "name": "Robert"}}),
        ));
        assert_ne!(with_names(&ws), named, "renamed author");
        // Unchanged while names are off (the shown name is still `bob`).
        assert_eq!(rev(&ws, "m"), m1);
    }

    #[test]
    fn snapshot_state() {
        // No open timeline.
        let ws = workspace(Some(room_json()), Some(sub_json()));
        assert!(Snap::new(&ws).take().is_none());

        let mut ws = open();
        setting(&mut ws, "Hide_System_Messages", json!(["uj"]));
        // Arrive out of order; shown oldest first.
        for m in [
            msg("c", 3_000, "alice", json!({})),
            msg("a", 0, "alice", json!({})),
            msg("j", 2_000, "carol", json!({"t": "uj", "msg": "carol"})),
            msg("mine", 1_800, "me", json!({})),
            msg("b", 1_000, "alice", json!({})),
        ] {
            ws.apply_message(m);
        }
        let s = snap(&ws);
        assert_eq!(s.rid, "r");
        assert_eq!(ids(&s), ["a", "b", "mine", "c"]);
        // `ls` is T0+1.5 s: the first unread is the hidden join, so the
        // divider goes above the next shown row (`mine` is the user's own).
        assert_eq!(s.unread_divider_id.as_deref(), Some("c"));
        assert!(s.has_more_before);
        assert!(!s.loading_before);
        assert_eq!(s.history_error, None);
        assert_eq!(s.typing, None);

        let (cursor, ticket) = ws.begin_load_older_ticket("r").unwrap();
        let loading = snap(&ws);
        assert!(loading.loading_before);
        assert_ne!(loading.version, s.version);
        assert_eq!(loading.epoch, s.epoch);
        assert!(ws.finish_load_older_ticket("r", ticket, cursor, Err("timed out".into())));
        let failed = snap(&ws);
        assert!(!failed.loading_before);
        assert_eq!(
            failed.history_error,
            Some(ErrorInfo {
                kind: ErrorKind::Internal,
                reason: Some("timed out".into())
            })
        );
        let mut input = Snap::new(&ws);
        input.history_error = Some(ErrorInfo {
            kind: ErrorKind::Timeout,
            reason: None,
        });
        assert_eq!(
            input.take().unwrap().history_error,
            input.history_error.clone()
        );

        // A reset starts another timeline: a new epoch, its rows not trusted
        // until the page.
        ws.reset_room_timelines("r");
        let reset = snap(&ws);
        assert_ne!(reset.epoch, s.epoch);
        assert_eq!(reset.rows.len(), s.rows.len());
        assert!(reset.saved_rows && !reset.first_page_loaded);
        assert_eq!(reset.unread_divider_id, s.unread_divider_id);
        // So does closing and opening the room again.
        ws.close_room("r");
        assert!(Snap::new(&ws).take().is_none());
        ws.open_room("r");
        assert_ne!(snap(&ws).epoch, reset.epoch);
    }

    #[test]
    fn epoch_folds_both_parts() {
        let mut ws = open();
        let e0 = snap(&ws).epoch;
        let (id, resets) = ws.timeline("r").unwrap().epoch();
        assert_eq!(e0, (id << 32) + resets);
        ws.reset_room_timelines("r");
        assert_eq!(snap(&ws).epoch, e0 + 1);
    }

    /// A topic of 64 KiB on many lines reaches the header as one cut line.
    #[test]
    fn facade_header_topic_cut() {
        let topic = "word\n".repeat(13_000);
        let mut room = room_json();
        room["topic"] = json!(topic);
        let mut ws = workspace(Some(room), Some(sub_json()));
        ws.open_room("r");
        let t = snap(&ws).header.topic.unwrap();
        assert_eq!(t.chars().count(), MAX_LINE);
        assert!(t.starts_with("word word ") && t.ends_with('…'));
        assert!(!t.contains('\n'));
    }

    #[test]
    fn header_and_send_availability() {
        let s = snap(&open());
        assert_eq!(
            s.header,
            RoomHeader {
                details_digest: s.header.details_digest,
                name: "general".into(),
                kind: RoomKind::Channel,
                avatar_url: "https://chat.example.com/avatar/room/r?size=128".into(),
                topic: Some("Release notes and plans".into()),
                send: SendAvailability::Allowed,
                can_react: true,
                dm_status: None,
                threads: true,
                threads_unread: None,
                unread_threads: Vec::new(),
                upload: UploadAvailability::Allowed,
                upload_max_bytes: Some(104_857_600),
                join: None,
                encryption: RoomEncryption::OFF,
                video_call: None,
            }
        );

        let head = |room: Value, sub: Option<Value>, settings: &[(&str, Value)]| {
            let mut ws = workspace(Some(room), sub);
            for (id, v) in settings {
                setting(&mut ws, id, v.clone());
            }
            ws.open_room("r");
            snap(&ws).header
        };
        let with = |room: Value, sub: Option<Value>, settings: &[(&str, Value)]| {
            head(room, sub, settings).send
        };
        let patch = |base: Value, extra: Value| {
            let mut v = base;
            for (k, val) in extra.as_object().unwrap() {
                v[k] = val.clone();
            }
            v
        };
        let room = |extra: Value| patch(room_json(), extra);
        let sub = |extra: Value| Some(patch(sub_json(), extra));
        assert_eq!(
            with(room(json!({})), None, &[]),
            SendAvailability::NotJoined
        );
        assert_eq!(
            with(room(json!({"archived": true})), sub(json!({})), &[]),
            SendAvailability::Archived
        );
        assert_eq!(
            with(room(json!({"muted": ["me"]})), sub(json!({})), &[]),
            SendAvailability::Muted
        );
        assert_eq!(
            with(room(json!({"ro": true})), sub(json!({})), &[]),
            SendAvailability::ReadOnly
        );
        assert_eq!(
            with(room(json!({})), sub(json!({"blocker": true})), &[]),
            SendAvailability::YouBlocked
        );
        assert_eq!(
            with(room(json!({})), sub(json!({"blocked": true})), &[]),
            SendAvailability::BlockedByPartner
        );
        // Room state first: an archived encrypted room is archived.
        let e2e_on = [
            ("E2E_Enable", json!(true)),
            ("E2E_Allow_Unencrypted_Messages", json!(false)),
        ];
        assert_eq!(
            with(
                room(json!({"archived": true, "encrypted": true})),
                sub(json!({})),
                &e2e_on
            ),
            SendAvailability::Archived
        );
        assert_eq!(
            with(room(json!({"encrypted": true})), sub(json!({})), &e2e_on),
            SendAvailability::EncryptionRequired {
                block: EncryptionBlock::KeysLoading
            }
        );
        // Where the server allows unencrypted messages, still not without
        // a manager that has settled (none here: suspended, or keys loading).
        assert_eq!(
            with(
                room(json!({"encrypted": true})),
                sub(json!({})),
                &[
                    ("E2E_Enable", json!(true)),
                    ("E2E_Allow_Unencrypted_Messages", json!(true)),
                ]
            ),
            SendAvailability::EncryptionRequired {
                block: EncryptionBlock::KeysLoading
            }
        );
        // While the keys load, a server that takes no files says so first, and
        // one whose files could not go with the keys either says that.
        for (files, encrypts_files, allows_plain, upload) in [
            (true, true, false, UploadAvailability::Blocked),
            (true, false, true, UploadAvailability::Blocked),
            (true, false, false, UploadAvailability::Encrypted),
            (false, true, false, UploadAvailability::Off),
        ] {
            let h = head(
                room(json!({"encrypted": true})),
                sub(json!({})),
                &[
                    ("E2E_Enable", json!(true)),
                    ("FileUpload_Enabled", json!(files)),
                    ("E2E_Enable_Encrypt_Files", json!(encrypts_files)),
                    ("E2E_Allow_Unencrypted_Messages", json!(allows_plain)),
                ],
            );
            assert_eq!(h.upload, upload);
        }
        // E2E off on the server: the person is asked.
        assert_eq!(
            with(
                room(json!({"encrypted": true})),
                sub(json!({})),
                &[("E2E_Enable", json!(false))]
            ),
            SendAvailability::AskUnencrypted {
                why: UnencryptedReason::ServerOff,
                key_locked: false
            }
        );

        // A direct message: the partner's name, avatar and presence.
        let mut ws = workspace(
            Some(json!({"_id": "r", "t": "d", "usernames": ["me", "bob"]})),
            Some(
                json!({"_id": "s", "rid": "r", "t": "d", "name": "bob", "fname": "Bob B",
                        "u": {"_id": "me", "username": "me"}}),
            ),
        );
        ws.open_room("r");
        let h = snap(&ws).header;
        assert_eq!(h.name, "bob");
        assert_eq!(h.kind, RoomKind::Direct);
        assert_eq!(h.avatar_url, "https://chat.example.com/avatar/bob?size=128");
        assert_eq!(h.dm_status, Some(PresenceStatus::Offline));
        assert_eq!(h.topic, None);
        let mut real = Snap::new(&ws);
        real.real_names = Some(true);
        assert_eq!(real.take().unwrap().header.name, "Bob B");

        // A room not synced yet (opened from a link): its id, as a channel.
        let mut ws = workspace(None, None);
        ws.open_room("r");
        let header = snap(&ws).header;
        assert_eq!(
            header,
            RoomHeader {
                details_digest: header.details_digest,
                name: "r".into(),
                kind: RoomKind::Channel,
                avatar_url: "https://chat.example.com/avatar/room/r?size=128".into(),
                topic: None,
                send: SendAvailability::NotJoined,
                can_react: false,
                dm_status: None,
                threads: true,
                threads_unread: None,
                unread_threads: Vec::new(),
                upload: UploadAvailability::Blocked,
                upload_max_bytes: Some(104_857_600),
                join: None,
                encryption: RoomEncryption::OFF,
                video_call: None,
            }
        );
    }

    #[test]
    fn typing_lines() {
        let mut ws = open();
        let now = Instant::now();
        let mut act = |user: &str, what: &str| {
            ws.apply_user_activity_at("r", user, &[what.to_owned()], None, now);
        };
        act("me", "user-typing");
        act("ali\u{202E}ce", "user-recording");
        let line = |ws: &Workspace| snap(ws).typing;
        assert_eq!(
            line(&ws),
            Some(LocalizedText::new("typing.recording").arg("names", text("alice")))
        );
        ws.apply_user_activity_at("r", "bob", &["user-uploading".into()], None, now);
        // Recording wins over uploading.
        assert_eq!(
            line(&ws),
            Some(
                LocalizedText::new("typing.recording_many").localized(
                    "names",
                    LocalizedText::new("typing.and")
                        .text("first", "alice")
                        .text("last", "bob")
                )
            )
        );
        for u in ["ali\u{202E}ce", "bob"] {
            ws.apply_user_activity_at("r", u, &[], None, now);
        }
        ws.apply_user_activity_at("r", "bob", &["user-uploading".into()], None, now);
        assert_eq!(
            line(&ws),
            Some(LocalizedText::new("typing.uploading").arg("names", text("bob")))
        );
        for u in ["carol", "dave"] {
            ws.apply_user_activity_at("r", u, &["user-typing".into()], None, now);
        }
        assert_eq!(
            line(&ws),
            Some(
                LocalizedText::new("typing.typing_many").localized(
                    "names",
                    LocalizedText::new("typing.and")
                        .text("first", "bob, carol")
                        .text("last", "dave")
                )
            )
        );
        for u in ["erin", "frank"] {
            ws.apply_user_activity_at("r", u, &["user-typing".into()], None, now);
        }
        assert_eq!(
            line(&ws),
            Some(
                LocalizedText::new("typing.typing_many").localized(
                    "names",
                    LocalizedText::new("typing.and_others")
                        .text("first", "bob, carol, dave")
                        .count("count", 2)
                )
            )
        );
    }

    /// Every system key `describe` can return is among the samples the
    /// locale test checks.
    #[test]
    fn locale_samples_cover_every_system_key() {
        let mut keys = std::collections::BTreeSet::new();
        fn walk(t: &LocalizedText, keys: &mut std::collections::BTreeSet<String>) {
            keys.insert(t.key.clone());
            for a in &t.args {
                if let TextValue::Localized { value } = &a.value {
                    walk(value, keys);
                }
            }
        }
        for t in locale_samples() {
            walk(&t, &mut keys);
        }
        for k in system_text::KEYS {
            assert!(keys.contains(*k), "{k} is never emitted by the samples");
        }
        assert!(keys.contains("typing.and_others"));
    }

    /// Every text argument, label and URL of a snapshot, recursively.
    fn labels(s: &TimelineSnapshot) -> Vec<String> {
        fn args(t: &LocalizedText, out: &mut Vec<String>) {
            for a in &t.args {
                match &a.value {
                    TextValue::Text { value } => out.push(value.clone()),
                    TextValue::Localized { value } => args(value, out),
                    TextValue::Count { .. } => {}
                }
            }
        }
        let mut out = vec![s.header.name.clone(), s.header.avatar_url.clone()];
        out.extend(s.header.topic.clone());
        if let Some(t) = &s.typing {
            args(t, &mut out);
        }
        for r in &s.rows {
            out.push(r.author.name.clone());
            out.extend(r.author.username.clone());
            out.extend(r.author.avatar_url.clone());
            for a in &r.attachments {
                match &a.content {
                    AttachmentContent::Image {
                        url,
                        full_url,
                        name,
                        ..
                    } => out.extend(
                        [url.clone(), full_url.clone()]
                            .into_iter()
                            .chain(name.clone()),
                    ),
                    AttachmentContent::File { url, name, .. } => {
                        out.extend(std::iter::once(url.clone()).chain(name.clone()));
                    }
                    AttachmentContent::Quote {
                        author, avatar_url, ..
                    } => out.extend(std::iter::once(author.clone()).chain(avatar_url.clone())),
                    AttachmentContent::Card {
                        title,
                        link,
                        author,
                        ..
                    } => out.extend(title.iter().chain(link).chain(author).cloned()),
                    AttachmentContent::LinkPreview {
                        url,
                        title,
                        description,
                        site,
                    } => out.extend(
                        std::iter::once(url.clone())
                            .chain(title.clone())
                            .chain(description.clone())
                            .chain(site.clone()),
                    ),
                    AttachmentContent::Removed => {}
                }
            }
            match &r.body {
                MessageBody::System { text } => args(text, &mut out),
                // Every span's text (mentions, link-host hints), link and
                // emoji image.
                MessageBody::Rich { text, .. } => {
                    for s in text.blocks.iter().flat_map(|b| &b.spans) {
                        out.push(s.text.clone());
                        out.extend(s.link.clone());
                        out.extend(s.emoji.as_ref().and_then(|e| e.image_url.clone()));
                    }
                }
                _ => {}
            }
        }
        out
    }

    #[test]
    fn labels_carry_no_bidi_controls_or_tokens() {
        const SECRET: &str = "s3cr3t-auth-token";
        let mut ws = workspace(
            Some(
                json!({"_id": "r", "t": "p", "name": "g\u{202E}rp", "fname": "Gr\u{2067}oup",
                        "topic": "\u{202D}topic"}),
            ),
            Some(
                json!({"_id": "s", "rid": "r", "t": "p", "name": "g\u{202E}rp",
                        "fname": "Gr\u{2067}oup", "u": {"_id": "me", "username": "me"}}),
            ),
        );
        setting(
            &mut ws,
            "UI_Allow_room_names_with_special_chars",
            json!(true),
        );
        ws.open_room("r");
        ws.apply_message(msg(
            "sys",
            0,
            "e\u{202E}ve",
            json!({"t": "room_changed_topic", "msg": "\u{2066}new topic"}),
        ));
        ws.apply_message(msg(
            "m",
            100,
            "e\u{202E}ve",
            json!({
                "md": [{"type": "PARAGRAPH", "value": [
                    {"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "bob"}},
                    {"type": "LINK", "value": {
                        "src": {"type": "PLAIN_TEXT", "value": "https://example.org/a"},
                        "label": [{"type": "PLAIN_TEXT", "value": "https://bank.example"}]
                    }}
                ]}],
                "mentions": [{"_id": "b", "username": "bob", "name": "B\u{202E}ob"}],
                // A credential the conversion must never carry into a label.
                "attachments": [{
                    "title": "f\u{202E}gnp.exe",
                    "image_url": format!("/file-upload/x/a.png?rc_uid=me&rc_token={SECRET}"),
                    "title_link": format!("/file-upload/x/a.png?rc_token={SECRET}")
                }]
            }),
        ));
        let planted = &ws.timeline("r").unwrap().get("m").unwrap().message;
        assert!(format!("{planted:?}").contains(SECRET));
        ws.apply_user_activity_at(
            "r",
            "m\u{2068}allory",
            &["user-typing".into()],
            None,
            Instant::now(),
        );
        for real_names in [false, true] {
            let mut input = Snap::new(&ws);
            input.real_names = Some(real_names);
            let s = input.take().unwrap();
            let all = labels(&s);
            assert!(all.len() > 8, "{all:?}");
            for l in &all {
                assert!(
                    !l.chars()
                        .any(|c| matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')),
                    "{l:?}"
                );
                for secret in [SECRET, "rc_token", "rc_uid", "X-Auth-Token", "token="] {
                    assert!(!l.contains(secret), "{l:?}");
                }
            }
        }
    }

    /// What a row's content weighs: its text and its attachments.
    fn content_weight(r: &MessageRow) -> usize {
        let body = match &r.body {
            MessageBody::Rich { text, .. } => weight(text),
            _ => 0,
        };
        body + r
            .attachments
            .iter()
            .map(super::super::attachment::attachment_weight)
            .sum::<usize>()
    }

    /// The heaviest message as far as the rendered size goes: a body and
    /// sixteen cards of the re-review's link probe (a target of just under
    /// 8 KiB in each of 2000 label spans: 16.2 MB each before the meter, 63
    /// times a text's bound; 275 MB for the message).
    fn heavy(id: &str, offset_ms: i64) -> Message {
        let label: Vec<Value> = (0..2000)
            .map(|_| json!({"type": "PLAIN_TEXT", "value": "x"}))
            .collect();
        let link = json!([{"type": "PARAGRAPH", "value": [{"type": "LINK", "value": {
            "src": {"type": "PLAIN_TEXT", "value": crate::dto::rich::tests::long_target()},
            "label": label}}]}]);
        let cards: Vec<Value> = (0..16).map(|_| json!({"title": "c", "md": link})).collect();
        msg(
            id,
            offset_ms,
            "mallory",
            json!({"msg": "", "md": link, "attachments": cards}),
        )
    }

    /// One row's content weighs at most `MAX_ROW_WEIGHT` with [`heavy`]
    /// messages; a snapshot of 24 of them and an ordinary long message at
    /// most `rows * ROW_ALLOWANCE + PUBLISH_POOL`, and the ordinary row is
    /// the same as without them.
    #[test]
    fn rows_and_publishes_are_bounded() {
        use crate::dto::lowered;
        // With the fixed thread fields at their bounds: three followers of
        // 255 bytes, a `tmid` of 255 bytes, and its parent's excerpt.
        let long_id = |c: char| c.to_string().repeat(MAX_ID_LEN);
        let worst = |i: i64| {
            let mut m = heavy(&format!("w{i:02}"), 10 + i);
            m.tcount = Some(7);
            m.tlm = m.ts;
            m.replies = Some(vec![long_id('a'), long_id('b'), long_id('c'), "me".into()]);
            m.tmid = Some(long_id('p'));
            m.tshow = Some(true);
            m
        };
        let text = crate::dto::rich::tests::ordinary_long_text();
        let tree = rustket_core::markdown::parse(&text);
        let mut ws = open();
        ws.apply_message(msg(
            "ordinary",
            0,
            "alice",
            json!({"msg": text, "md": tree}),
        ));
        let alone = row(&snap(&ws), "ordinary").clone();
        ws.apply_message(worst(0));
        let s = snap(&ws);
        let one = row(&s, "w00");
        let content = content_weight(one);
        assert!(content <= MAX_ROW_WEIGHT, "{content}");
        let summary = one.thread.as_ref().unwrap();
        assert_eq!(summary.participants.len(), 3);
        assert_eq!(summary.following, FollowState::Following);
        // The parent is not loaded: an empty excerpt (its bound, 485 bytes,
        // is in the 4,000 below; `excerpts_are_bounded_and_made_once`).
        assert_eq!(one.in_thread.as_deref(), Some(""));
        // The fixed part of a row grew by under 4,000 bytes plus three
        // server addresses (the followers' avatar URLs).
        let base = server().join("").len();
        let bytes = lowered(one.clone());
        assert!(bytes <= MAX_ROW_WEIGHT + 1024 + 4000 + 3 * base, "{bytes}");
        eprintln!("one worst row: content {content}, row {bytes} bytes");
        for i in 1..24 {
            ws.apply_message(worst(i));
        }
        let s = snap(&ws);
        let rows = s.rows.len();
        assert_eq!(rows, 25);
        let content: usize = s.rows.iter().map(content_weight).sum();
        assert!(content <= rows * ROW_ALLOWANCE + PUBLISH_POOL, "{content}");
        let bytes = lowered(s.clone());
        assert!(
            bytes <= rows * (ROW_ALLOWANCE + 1024 + 4000 + 3 * base) + PUBLISH_POOL + 4096,
            "{bytes}"
        );
        eprintln!("25 rows: content {content}, snapshot {bytes} bytes");
        // The newest rows drew on the pool, every row is cut cleanly, and
        // the ordinary one is whole.
        assert_eq!(content_weight(row(&s, "w23")), content_weight(one));
        // Each row within exactly its own limit: the allowance plus what the
        // newer rows left of the pool (a cut ends before a span whose link
        // does not fit, so the older rows share a few KiB). This guards the
        // pool's rule row by row; the order inside a row is guarded by the
        // C3 tests below.
        let mut pool = PUBLISH_POOL;
        for r in s.rows.iter().rev() {
            let limit = MAX_ROW_WEIGHT.min(ROW_ALLOWANCE + pool);
            let w = content_weight(r);
            assert!(w <= limit, "{}: {w} > {limit}", r.id);
            pool -= w.saturating_sub(ROW_ALLOWANCE);
        }
        assert!(above_allowance(&s) <= PUBLISH_POOL);
        assert_eq!(row(&s, "ordinary"), &alone);
        // Every heavy row's text is cut by the row, and says so.
        for r in &s.rows {
            let MessageBody::Rich { text_cut, .. } = &r.body else {
                panic!("{:?}", r.body);
            };
            assert_eq!(*text_cut, r.id != "ordinary", "{}", r.id);
        }
    }

    /// A text the core kept whole but the row cut (past its 256 KiB of
    /// weight) is marked cut, as one the core cut; a short one is not.
    #[test]
    fn a_text_the_row_cuts_is_marked_cut() {
        let m = msg("long", 0, "bob", json!({"msg": "x".repeat(300 << 10)}));
        assert_eq!(m.bounded.text_cut, None);
        let mut ws = open();
        ws.apply_message(m);
        ws.apply_message(msg("short", 1, "bob", json!({})));
        let s = snap(&ws);
        let MessageBody::Rich { text, text_cut } = &row(&s, "long").body else {
            panic!("not rich");
        };
        assert!(*text_cut);
        let last = text.blocks.last().and_then(|b| b.spans.last());
        assert_eq!(last.map(|s| s.text.as_str()), Some("…"));
        let MessageBody::Rich { text_cut, .. } = &row(&s, "short").body else {
            panic!("not rich");
        };
        assert!(!*text_cut);
    }

    /// A whole text that ends in its own `…` is not marked cut, with or
    /// without a tree: the cut is never read from the mark.
    #[test]
    fn a_text_ending_in_its_own_ellipsis_is_not_cut() {
        let mut ws = open();
        ws.apply_message(msg("dots", 0, "bob", json!({"msg": "to be continued…"})));
        ws.apply_message(msg("mark", 1, "bob", json!({"msg": "…"})));
        ws.apply_message(msg(
            "mark-md",
            2,
            "bob",
            json!({"msg": "…", "md": [{"type": "PARAGRAPH",
                   "value": [{"type": "PLAIN_TEXT", "value": "…"}]}]}),
        ));
        let s = snap(&ws);
        for id in ["dots", "mark", "mark-md"] {
            let MessageBody::Rich { text_cut, .. } = &row(&s, id).body else {
                panic!("not rich");
            };
            assert!(!*text_cut, "{id}");
        }
    }

    /// A text that is whole alone is cut, and marked cut, behind newer rows
    /// that spent the publish's pool.
    #[test]
    fn a_text_behind_heavy_rows_is_marked_cut() {
        let mut ws = open();
        ws.apply_message(msg("plain", 0, "bob", json!({"msg": "y".repeat(64 << 10)})));
        let cut = |s: &TimelineSnapshot| {
            let r = row(s, "plain");
            let MessageBody::Rich { text, text_cut } = &r.body else {
                panic!("not rich");
            };
            let last = text.blocks.last().and_then(|b| b.spans.last());
            (*text_cut, last.is_some_and(|s| s.text == "…"))
        };
        assert_eq!(cut(&snap(&ws)), (false, false));
        for i in 0..24 {
            ws.apply_message(heavy(&format!("h{i:02}"), 10 + i));
        }
        let s = snap(&ws);
        assert_eq!(cut(&s), (true, true));
        let w = content_weight(row(&s, "plain"));
        assert!(w <= ROW_ALLOWANCE + 4096, "{w}");
    }

    /// What the rows of `s` weigh above their allowance: what they took from
    /// the pool.
    fn above_allowance(s: &TimelineSnapshot) -> usize {
        s.rows
            .iter()
            .map(|r| content_weight(r).saturating_sub(ROW_ALLOWANCE))
            .sum()
    }

    /// `msg` with an uploaded picture of `bytes` bytes of address (twice:
    /// the thumbnail and the original) named `name`.
    fn picture(name: &str, path_len: usize) -> Value {
        let path = format!("/file-upload/{}", "p".repeat(path_len - 13));
        json!({"type": "file", "title": name, "image_url": path, "title_link": path,
               "image_type": "image/png"})
    }

    /// C3: a dense message (5000 units of emoji and spaces, 81 647 bytes of
    /// text) with one picture, behind 9 newer rows of the most a row may
    /// weigh, which spend the publish's pool: its body is cut to its
    /// allowance with the mark, and its picture is there (the attachments
    /// without their texts are charged before the body).
    #[test]
    fn a_dense_message_behind_heavy_rows_keeps_its_picture() {
        use crate::dto::lowered;
        let (text, tree) = crate::dto::rich::tests::dense();
        let mut ws = open();
        ws.apply_message(msg(
            "dense",
            0,
            "alice",
            json!({"msg": text, "md": tree, "attachments": [picture("cat.png", 40)]}),
        ));
        for i in 1..=9 {
            ws.apply_message(heavy(&format!("h{i}"), 10 + i));
        }
        let s = snap(&ws);
        let r = row(&s, "dense");
        let MessageBody::Rich { text: body, .. } = &r.body else {
            panic!("{:?}", r.body);
        };
        let last = body.blocks.last().and_then(|b| b.spans.last());
        assert_eq!(
            last.map(|s| s.text.as_str()),
            Some("…"),
            "cut with the mark"
        );
        assert!(matches!(
            &r.attachments[..],
            [Attachment {
                depth: 0,
                content: AttachmentContent::Image { name: Some(n), .. },
                ..
            }] if n == "cat.png"
        ));
        assert!(above_allowance(&s) <= PUBLISH_POOL);
        eprintln!(
            "dense behind 9 heavy rows: body {} bytes, row {} bytes",
            weight(body),
            lowered(r.clone())
        );
    }

    /// A 5 KB body and 32 pictures whose parts without a text weigh about
    /// 16 KiB each: as the only heavy row, and behind 9 heavy rows, the body
    /// is whole, the pictures kept are the first ones and take at most half
    /// of the row's limit, and the row is within its bound.
    #[test]
    fn attachments_take_at_most_half_a_row() {
        use crate::dto::lowered;
        let body = "word ".repeat(1000);
        let pictures: Vec<Value> = (0..32)
            .map(|i| picture(&format!("p{i:02}"), 8_100))
            .collect();
        let m = || {
            msg(
                "pics",
                0,
                "alice",
                json!({"msg": body, "attachments": pictures}),
            )
        };
        let one = |s: &TimelineSnapshot| {
            let r = row(s, "pics").clone();
            let MessageBody::Rich { text, .. } = &r.body else {
                panic!("{:?}", r.body);
            };
            assert_eq!(text, &crate::dto::rich::plain(&body), "the body is whole");
            let names: Vec<String> = r
                .attachments
                .iter()
                .map(|a| match &a.content {
                    AttachmentContent::Image { name, .. } => name.clone().unwrap(),
                    other => panic!("{other:?}"),
                })
                .collect();
            let prefix: Vec<String> = (0..names.len()).map(|i| format!("p{i:02}")).collect();
            assert_eq!(names, prefix, "the first ones");
            let each = super::super::attachment::attachment_weight(&r.attachments[0]);
            assert!((16_000..16_384).contains(&each), "{each}");
            (r, each)
        };
        let mut ws = open();
        ws.apply_message(m());
        let s = snap(&ws);
        let (alone, each) = one(&s);
        let fixed = alone.attachments.len() * each;
        assert_eq!(alone.attachments.len(), MAX_ROW_WEIGHT / 2 / each);
        assert!(fixed <= MAX_ROW_WEIGHT / 2);
        assert!(content_weight(&alone) <= MAX_ROW_WEIGHT);
        eprintln!(
            "alone: {} pictures of {each} bytes, row {} bytes",
            alone.attachments.len(),
            lowered(alone.clone())
        );
        for i in 1..=9 {
            ws.apply_message(heavy(&format!("h{i}"), 10 + i));
        }
        let s = snap(&ws);
        let (behind, _) = one(&s);
        assert!(behind.attachments.len() * each <= MAX_ROW_WEIGHT / 2);
        assert!(behind.attachments.len() < alone.attachments.len());
        assert!(above_allowance(&s) <= PUBLISH_POOL);
        eprintln!(
            "behind heavy rows: {} pictures, row {} bytes",
            behind.attachments.len(),
            lowered(behind.clone())
        );
    }

    const MIB: usize = 1 << 20;

    /// Saved rows (the offline cache's seed of a timeline before its first
    /// page) are built and bounded as the same messages from the server: an
    /// id over 255 bytes is not shown, a long text, a long name and a wide
    /// attachment are cut the same way, and only `saved_rows` differs.
    #[test]
    fn saved_rows_are_bounded_as_live_rows() {
        let wide = "𝔵".repeat(300);
        let messages = || {
            vec![
                msg(&"i".repeat(255), 0, "bob", json!({})),
                ungated(&"i".repeat(256), 100, "bob", json!({})),
                ungated(
                    "long",
                    200,
                    "bob",
                    json!({"msg": "x".repeat(MIB + 10),
                        "u": {"_id": "id-bob", "username": "bob", "name": "n".repeat(MIB)}}),
                ),
                msg(
                    "wide",
                    300,
                    "bob",
                    json!({"attachments": [{"title": wide.clone(),
                        "title_link": format!("https://l.example/{}", "p".repeat(7_900))}]}),
                ),
            ]
        };
        let mut live = open();
        for m in messages() {
            live.apply_message(m);
        }
        let mut saved = open();
        assert!(saved.seed_cached_messages("r", None, None, messages()));
        let (live, saved) = (snap(&live), snap(&saved));
        assert!(saved.saved_rows && !live.saved_rows);
        assert!(!saved.first_page_loaded);
        assert_eq!(saved.rows, live.rows);
        assert_eq!(saved.rows.len(), 3, "{:?}", ids(&saved));
        let bytes = crate::dto::lowered(saved.clone());
        assert!(bytes < 4 * MIB, "{bytes}");
    }

    /// A message whose id is longer than 255 bytes is not shown; one of
    /// 255 bytes is. Before: a 4 MiB id was 4 194 446 bytes of row in every
    /// publish. The core refuses such a message; one it holds anyway (made
    /// in code) is not shown either. A sender's id over 255 bytes: the core
    /// empties it and the row shows by name; with the id kept, the row is
    /// not shown.
    #[test]
    fn overlong_ids_are_not_shown() {
        use crate::dto::lowered;
        let mut ws = open();
        for (len, at) in [(256, 100), (4 * MIB, 200)] {
            let v = msg_json(&"i".repeat(len), at, "bob", json!({}));
            assert!(serde_json::from_value::<Message>(v).is_err(), "{len}");
        }
        ws.apply_message(msg(&"i".repeat(255), 0, "bob", json!({})));
        for (len, at) in [(256, 100), (4 * MIB, 200)] {
            ws.apply_message(ungated(&"i".repeat(len), at, "bob", json!({})));
        }
        // A sender whose id is longer than an id may be.
        let long_sender = json!({"u": {"_id": "u".repeat(256), "username": "bob"}});
        ws.apply_message(ungated("from-long", 300, "bob", long_sender.clone()));
        let s = snap(&ws);
        assert_eq!(ids(&s), ["i".repeat(255)]);
        ws.apply_message(msg("by-name", 400, "bob", long_sender));
        let s = snap(&ws);
        assert_eq!(ids(&s), ["i".repeat(255), "by-name".into()]);
        let author = &row(&s, "by-name").author;
        assert_eq!(author.user_id, "");
        assert_eq!(author.username.as_deref(), Some("bob"));
        assert!(!author.is_me);
        let bytes = lowered(s.clone());
        assert!(bytes < 2048, "{bytes}");
        eprintln!("snapshot with 4 MiB and 256-byte ids: {bytes} bytes");
    }

    /// Names, an alias and an avatar address of a megabyte each: the names
    /// are cut to 300 characters, the address is ignored. The user name is
    /// the facade's cut only without the gate (which drops one over 255
    /// bytes).
    #[test]
    fn author_fields_are_bounded() {
        use crate::dto::lowered;
        let mut ws = open();
        let big = "n".repeat(MIB);
        ws.apply_message(msg(
            "real",
            0,
            "bob",
            json!({"u": {"_id": "id-bob", "username": "bob", "name": big}}),
        ));
        ws.apply_message(msg("alias", 100, "bob", json!({"alias": big})));
        ws.apply_message(msg(
            "avatar",
            200,
            "bob",
            json!({"avatar": format!("/avatar/{big}")}),
        ));
        ws.apply_message(ungated(
            "username",
            300,
            "x",
            json!({"u": {"_id": "id-x", "username": big}}),
        ));
        // Through the core, a user name over 255 bytes is no user name.
        ws.apply_message(msg(
            "gated",
            400,
            "x",
            json!({"u": {"_id": "id-x", "username": big}}),
        ));
        let mut real = Snap::new(&ws);
        real.real_names = Some(true);
        let s = real.take().unwrap();
        let cut = format!("{}…", "n".repeat(MAX_LABEL - 1));
        assert_eq!(row(&s, "real").author.name, cut);
        assert_eq!(row(&s, "alias").author.name, cut);
        assert_eq!(
            row(&s, "avatar").author.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/bob?size=128"),
            "the user's own picture instead"
        );
        let long = &row(&s, "username").author;
        assert_eq!(long.username.as_deref(), Some(cut.as_str()));
        assert_eq!(
            long.avatar_url.as_deref(),
            Some("https://chat.example.com/avatar/uid/id-x?size=128"),
            "by id: the name is too long for an address"
        );
        let gated = &row(&s, "gated").author;
        assert_eq!(gated.username, None);
        assert_eq!(gated.avatar_url, long.avatar_url);
        for id in ["real", "alias", "avatar", "username", "gated"] {
            let bytes = lowered(row(&s, id).clone());
            assert!(bytes < 1024, "{id}: {bytes}");
            eprintln!("{id} of a megabyte: row {bytes} bytes");
        }
    }

    /// 6564 reactions, 20 of them the user's own (late in key order) and one
    /// of them with a key longer than 255 bytes: 50 are listed, the user's
    /// own among them, sorted by key, and the rest is counted (the long key
    /// too). Before: 324 856 bytes of row for every known emoji.
    #[test]
    fn reactions_are_bounded() {
        use crate::dto::lowered;
        let mut reactions = serde_json::Map::new();
        for i in 0..6563 {
            let who = if (6100..6500).contains(&i) && i % 20 == 0 {
                "me"
            } else {
                "bob"
            };
            reactions.insert(format!(":e{i:04}:"), json!({"usernames": [who]}));
        }
        reactions.insert(
            format!(":{}:", "k".repeat(300)),
            json!({"usernames": ["me"]}),
        );
        reactions.insert(":nobody:".into(), json!({"usernames": []}));
        let mut ws = open();
        // Without the gate, which keeps 256 keys: the facade's own bound.
        ws.apply_message(ungated("m", 0, "bob", json!({"reactions": reactions})));
        let s = snap(&ws);
        let r = row(&s, "m");
        assert_eq!(r.reactions.len(), MAX_REACTIONS);
        assert_eq!(r.more_reactions, 6514);
        let mine: Vec<&str> = r
            .reactions
            .iter()
            .filter(|x| x.mine)
            .map(|x| x.key.as_str())
            .collect();
        assert_eq!(mine.len(), 20, "{mine:?}");
        assert!(r.reactions.windows(2).all(|w| w[0].key < w[1].key));
        assert_eq!(r.reactions[0].key, ":e0000:");
        assert_eq!(r.reactions[29].key, ":e0029:");
        assert!(r.reactions.iter().all(|x| x.key.len() <= 255));
        let bytes = lowered(r.clone());
        assert!(bytes < 4096, "{bytes}");
        eprintln!("6564 reactions: row {bytes} bytes");
    }

    /// 300 reaction keys, one user each, through the gate: the core keeps
    /// 256 and counts 44 as more; the row lists 50 and counts the other
    /// 206 of the kept keys and the core's 44.
    #[test]
    fn reaction_keys_the_core_dropped_count_as_more() {
        let mut reactions = serde_json::Map::new();
        for i in 0..300 {
            reactions.insert(format!(":r{i:03}:"), json!({"usernames": ["bob"]}));
        }
        let m = msg("m", 0, "bob", json!({"reactions": reactions}));
        assert_eq!(m.bounded.more_reactions, 44);
        let mut ws = open();
        ws.apply_message(m);
        let s = snap(&ws);
        let r = row(&s, "m");
        assert_eq!(r.reactions.len(), MAX_REACTIONS);
        assert_eq!(r.more_reactions, 250);
    }

    /// A topic changed to 4 MiB of text: the system message's argument is
    /// one line of at most 1000 characters; so is the header's topic.
    #[test]
    fn topics_are_bounded() {
        use crate::dto::lowered;
        let topic = "t ".repeat(2 * MIB);
        let mut ws = workspace(
            Some(json!({"_id": "r", "t": "c", "name": "general", "topic": topic})),
            Some(sub_json()),
        );
        ws.open_room("r");
        ws.apply_message(msg(
            "sys",
            0,
            "bob",
            json!({"t": "room_changed_topic", "msg": topic}),
        ));
        let s = snap(&ws);
        let line: String = "t ".repeat(MAX_LINE).chars().take(MAX_LINE - 1).collect();
        let line = format!("{line}…");
        let MessageBody::System { text } = &row(&s, "sys").body else {
            panic!()
        };
        let value = text
            .args
            .iter()
            .find_map(|a| match &a.value {
                TextValue::Text { value } if a.name == "value" => Some(value.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(value.chars().count(), MAX_LINE);
        assert_eq!(value, line);
        assert_eq!(s.header.topic.as_deref(), Some(line.as_str()));
        let bytes = lowered(row(&s, "sys").clone());
        assert!(bytes < 2048, "{bytes}");
        let header = lowered(s.header.clone());
        assert!(header < 2048, "{header}");
        eprintln!("4 MiB topic: system row {bytes} bytes, header {header} bytes");
    }

    /// A system message of a megabyte type no one knows: the unknown-type
    /// text names the type's head (a line of [`MAX_LINE`] characters), cut
    /// before it is copied.
    #[test]
    fn an_overlong_system_type_shows_its_head() {
        let mut ws = open();
        let kind = "k".repeat(MIB);
        // Without the gate, which cuts the type first.
        ws.apply_message(ungated("sys", 0, "bob", json!({"t": kind})));
        let s = snap(&ws);
        let MessageBody::System { text } = &row(&s, "sys").body else {
            panic!()
        };
        assert_eq!(text.key, "room_render.sys.unknown");
        let shown = text
            .args
            .iter()
            .find_map(|a| match &a.value {
                TextValue::Text { value } if a.name == "kind" => Some(value.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(shown, label(&kind, MAX_LINE));
        assert_eq!(shown.chars().count(), MAX_LINE);
    }

    /// A direct message with a partner whose user name is a megabyte: the
    /// header's name is cut, its picture is the room's; a typing line with a
    /// megabyte name is cut too.
    #[test]
    fn header_and_typing_names_are_bounded() {
        use crate::dto::lowered;
        let big = "b".repeat(MIB);
        let mut ws = workspace(
            Some(json!({"_id": "r", "t": "d", "usernames": ["me", big]})),
            Some(
                json!({"_id": "s", "rid": "r", "t": "d", "name": big, "fname": big,
                        "u": {"_id": "me", "username": "me"}}),
            ),
        );
        ws.open_room("r");
        ws.apply_user_activity_at("r", &big, &["user-typing".into()], None, Instant::now());
        let s = snap(&ws);
        let cut = format!("{}…", "b".repeat(MAX_LABEL - 1));
        assert_eq!(s.header.name, cut);
        assert_eq!(
            s.header.avatar_url,
            "https://chat.example.com/avatar/room/r?size=128"
        );
        assert_eq!(
            s.typing,
            Some(LocalizedText::new("typing.typing").arg("names", text(&cut)))
        );
        let bytes = lowered(s.clone());
        assert!(bytes < 2048, "{bytes}");
        eprintln!("DM with a megabyte name, typing: snapshot {bytes} bytes");
    }

    /// `ts_far_ascii` of check 4: 32 cards, each a text of 250 001
    /// characters whose tree is one timestamp with the range `[250000,
    /// 250001]`. What a card's tree encodes to reach the range is charged
    /// to the row, so at most `MAX_ROW_WEIGHT / 250 001 + 1` cards read
    /// their range and show its text; the others show the date.
    #[test]
    fn far_timestamp_ranges_are_charged_to_the_row() {
        let tree = json!([{"type": "PARAGRAPH", "value": [{"type": "TIMESTAMP",
            "value": {"timestamp": "1794067677", "format": "t"},
            "fallback": [250_000, 250_001]}]}]);
        let mut text = "a".repeat(250_000);
        text.push('b');
        let cards: Vec<Value> = (0..32)
            .map(|_| json!({"title": "c", "text": text, "md": tree}))
            .collect();
        let mut ws = open();
        ws.apply_message(msg(
            "x",
            100,
            "mallory",
            json!({"msg": "", "attachments": cards}),
        ));
        let s = snap(&ws);
        let r = row(&s, "x");
        let shown: Vec<String> = r
            .attachments
            .iter()
            .filter_map(|a| match &a.content {
                AttachmentContent::Card { text: Some(t), .. } => {
                    Some(t.blocks[0].spans[0].text.clone())
                }
                _ => None,
            })
            .collect();
        let read = shown.iter().filter(|t| *t == "b").count();
        let dates = shown.iter().filter(|t| t.starts_with("2026-")).count();
        assert!(read >= 1, "{shown:?}");
        assert!(read <= MAX_ROW_WEIGHT / 250_001 + 1, "{read}");
        assert_eq!(read + dates, 32, "{shown:?}");
        assert!(content_weight(r) <= MAX_ROW_WEIGHT);
        eprintln!("32 far ranges: {read} read, {dates} dates");
    }

    /// The header is drawn as the room's room-list row (the core's
    /// `room_list::item`) without that row's preview: for each kind of
    /// room, with real names off and on, its name, kind, picture and
    /// presence are the item's. The cases include where the two rules could
    /// part: a DM whose room names another partner than its subscription, a
    /// DM with oneself, a partner who is away, and a partner name too long
    /// for an address in a room with a picture etag. The test sees only the
    /// output: it guards that the header's own rule matches the core's, not
    /// the work left out (a header built through `item` passes it too), so
    /// the last message is short: a heavy one would prove nothing here.
    #[test]
    fn header_is_the_room_list_item_without_its_preview() {
        use rocketchat::models::UserStatus;
        use rustket_core::room_list::RoomListOptions;
        let last = json!({"_id": "l", "rid": "r", "msg": "last", "ts": ts(0),
            "u": {"_id": "id-bob", "username": "bob"}});
        let sub = |t: &str, name: &str, fname: &str| {
            json!({"_id": "s", "rid": "r", "t": t, "name": name, "fname": fname,
                   "u": {"_id": "me", "username": "me"}})
        };
        let long = "l".repeat(300);
        let mut seen = Vec::new();
        let cases = [
            (
                json!({"_id": "r", "t": "c", "name": "general", "fname": "General"}),
                sub("c", "general", "General"),
            ),
            (
                json!({"_id": "r", "t": "p", "name": "secret", "avatarETag": "e1"}),
                sub("p", "secret", "Secret"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["me", "bob"]}),
                sub("d", "bob", "Bob B"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["me", "bob"]}),
                sub("d", "robert", "Robert R"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["me"]}),
                sub("d", "me", "Me M"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["me", long], "avatarETag": "e1"}),
                sub("d", &long, "Long L"),
            ),
            (
                json!({"_id": "r", "t": "d", "usernames": ["bob", "me", "carol"],
                       "uids": ["id-bob", "me", "id-carol"]}),
                sub("d", "bob, carol", "Bob B, Carol C"),
            ),
            (
                json!({"_id": "r", "t": "d"}),
                sub("d", "me, dave", "Dave D"),
            ),
            (
                json!({"_id": "r", "t": "p", "name": "x", "prid": "p0", "fname": "A talk"}),
                sub("p", "x", "A talk"),
            ),
            (
                json!({"_id": "r", "t": "c", "name": "crew", "teamMain": true, "teamId": "t1"}),
                sub("c", "crew", "Crew"),
            ),
        ];
        for (mut room, sub) in cases {
            room["lastMessage"] = last.clone();
            // Without the gate, which drops a user name over 255 bytes from
            // `usernames` and the DM's name: the long partner is the
            // facade's own rule to meet.
            let mut ws = workspace(None, None);
            ws.apply_room(Change::Inserted, Room::deserialize(room).unwrap());
            ws.apply_subscription(Change::Inserted, Subscription::deserialize(sub).unwrap());
            ws.apply_user_status("id-bob", Some("bob"), UserStatus::Away, None);
            ws.apply_user_status("id-dave", Some("dave"), UserStatus::Busy, None);
            ws.open_room("r");
            for real_names in [false, true] {
                let mut snap = Snap::new(&ws);
                snap.real_names = Some(real_names);
                let h = snap.take().unwrap().header;
                let opts = RoomListOptions {
                    use_real_names: real_names,
                    ..RoomListOptions::default()
                };
                let item = core_list::item(&ws, ws.room("r").unwrap(), &opts);
                assert!(item.preview.is_some());
                let want = (
                    label(&item.display_name, MAX_LABEL),
                    RoomKind::from(item.kind),
                    avatar_url(&server(), &item.avatar, "r"),
                    item.dm_status.map(PresenceStatus::from),
                );
                seen.push((h.avatar_url.clone(), h.dm_status));
                assert_eq!((h.name, h.kind, h.avatar_url, h.dm_status), want);
            }
        }
        // The cases reach what they are for.
        assert!(seen.contains(&(
            "https://chat.example.com/avatar/bob?size=128".into(),
            Some(PresenceStatus::Away)
        )));
        assert!(seen.iter().any(|(_, s)| *s == Some(PresenceStatus::Busy)));
        assert!(seen.contains(&(
            "https://chat.example.com/avatar/room/r?size=128".into(),
            Some(PresenceStatus::Offline)
        )));
    }

    /// `msg` with `n` attachments nested one in another.
    fn nested(n: usize) -> String {
        let mut inner = String::from(r#"{"text":"leaf"}"#);
        for _ in 1..n {
            inner = format!(r#"{{"text":"q","attachments":[{inner}]}}"#);
        }
        let ts = serde_json::to_string(&ts(100)).unwrap();
        format!(
            r#"{{"_id":"deep","rid":"r","msg":"x","ts":{ts},"_updatedAt":{ts},
                "u":{{"_id":"id-bob","username":"bob"}},"attachments":[{inner}]}}"#
        )
    }

    /// The deepest message `serde_json` accepts (63 nested attachments; 64
    /// pass its nesting limit) is parsed, as text and through a `Value` as
    /// the DDP client does, published and dropped on a thread of a third of
    /// the runtime's stack size: the runtime keeps at least three times what
    /// it needs. Of the shapes measured it needs the most (see
    /// [`crate::runtime::THREAD_STACK`]).
    #[test]
    fn the_deepest_message_fits_the_runtime_stack() {
        assert!(serde_json::from_str::<Message>(&nested(64)).is_err());
        let json = nested(63);
        std::thread::Builder::new()
            .stack_size(crate::runtime::THREAD_STACK / 3)
            .spawn(move || {
                let direct: Message = serde_json::from_str(&json).unwrap();
                let v: Value = serde_json::from_str(&json).unwrap();
                let m: Message = serde_json::from_value(v).unwrap();
                assert_eq!(m.id, direct.id);
                let mut ws = open();
                ws.apply_message(m);
                let s = snap(&ws);
                assert!(s.rows.iter().any(|r| r.id == "deep"));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    fn thread_marks_of(rows: &TimelineSnapshot) -> Vec<Option<ThreadMark>> {
        ["p1", "p2", "p3", "p4"]
            .iter()
            .map(|id| row(rows, id).thread.as_ref().and_then(|t| t.unread))
            .collect()
    }

    /// A room row's thread summary: counts, the first three followers whose
    /// ids fit (one pass, also over 30,000 followers), whether the user
    /// follows, and the unread mark under either scheme; none with threads
    /// off.
    #[test]
    fn thread_summaries_on_room_rows() {
        let mut sub = sub_json();
        sub["tunread"] = json!(["p1", "p2", "p3", "x".repeat(1 << 20)]);
        sub["tunreadUser"] = json!(["p1"]);
        sub["tunreadGroup"] = json!(["p2"]);
        let mut ws = workspace(Some(room_json()), Some(sub));
        ws.open_room("r");
        let mut followers: Vec<String> = (0..30_000).map(|i| format!("u{i}")).collect();
        followers.insert(1, "x".repeat(MAX_ID_LEN + 1));
        followers.push("me".into());
        for m in [
            // Without the gate, which keeps the tail of 20,000.
            ungated(
                "p1",
                0,
                "alice",
                json!({"tcount": 4, "tlm": ts(900), "replies": followers}),
            ),
            msg("p2", 10, "alice", json!({"tcount": 1, "replies": ["bob"]})),
            msg("p3", 20, "alice", json!({"tcount": 2})),
            msg("p4", 30, "alice", json!({"tcount": 1})),
        ] {
            ws.apply_message(m);
        }
        let mut sn = Snap::new(&ws);
        let s = sn.take().unwrap();
        let p1 = row(&s, "p1").thread.clone().unwrap();
        assert_eq!((p1.replies, p1.last_reply_ms), (4, Some(T0 + 900)));
        let ids: Vec<&str> = p1.participants.iter().map(|p| p.user_id.as_str()).collect();
        assert_eq!(ids, ["u0", "u1", "u2"]);
        assert_eq!(
            p1.participants[0].avatar_url,
            "https://chat.example.com/avatar/uid/u0?size=128"
        );
        assert_eq!(p1.following, FollowState::Following);
        let p2 = row(&s, "p2").thread.clone().unwrap();
        assert_eq!(p2.following, FollowState::NotFollowing);
        assert_eq!(p2.last_reply_ms, None);
        let mark = |variant, filled| Some(ThreadMark { variant, filled });
        let dot = mark(BadgeVariant::Thread, false);
        assert_eq!(thread_marks_of(&s), [dot, dot, dot, None]);
        assert_eq!(row(&s, "p1").tmid, None);
        assert_eq!(row(&s, "p1").in_thread, None);

        sn.scheme = IndicatorScheme::RocketChat;
        let s = sn.take().unwrap();
        assert_eq!(
            thread_marks_of(&s),
            [
                mark(BadgeVariant::Mention, true),
                mark(BadgeVariant::GroupMention, true),
                mark(BadgeVariant::Thread, true),
                None
            ]
        );
        drop(sn);

        setting(&mut ws, "Threads_enabled", json!(false));
        let s = snap(&ws);
        assert!(s.rows.iter().all(|r| r.thread.is_none()));
        assert!(!s.header.threads);
        assert_eq!(s.header.threads_unread, None);
        assert!(s.header.unread_threads.is_empty());
    }

    /// A followers list the core cut to its tail without the user: the
    /// user may follow it or not, so the row's summary and the thread's bell
    /// say `Unknown`; with the user in the kept tail, `Following`.
    #[test]
    fn follow_state_of_a_cut_list() {
        let followers = |me_first: bool| {
            let mut v: Vec<String> = (0..30_000).map(|i| format!("u{i}")).collect();
            if me_first {
                v.insert(0, "me".into());
            } else {
                v.push("me".into());
            }
            v
        };
        let mut ws = open();
        ws.apply_message(msg(
            "early",
            0,
            "alice",
            json!({"tcount": 1, "replies": followers(true)}),
        ));
        ws.apply_message(msg(
            "late",
            10,
            "alice",
            json!({"tcount": 1, "replies": followers(false)}),
        ));
        let s = snap(&ws);
        let following = |id: &str| row(&s, id).thread.clone().unwrap().following;
        assert_eq!(following("early"), FollowState::Unknown);
        assert_eq!(following("late"), FollowState::Following);

        ws.open_thread("r", "early");
        let failed = HashMap::new();
        let shown = Shown::new();
        let input = ThreadInput {
            ws: &ws,
            url: &server(),
            rid: "r",
            tmid: "early",
            failed: &failed,
            history_error: None,
            parent_error: None,
            parent_loading: false,
            real_names: None,
            now: Instant::now(),
            scheme: IndicatorScheme::Rustket,
            viewing: 0,
            title: thread_title(ws.thread("early").and_then(Timeline::parent), &shown),
            also_send_default: Some(false),
            shown: &shown,
            calls: &CallCards::default(),
            on_disk: &|_| false,
        };
        let s = thread_snapshot(&input).unwrap();
        assert_eq!(
            s.thread.as_ref().unwrap().following,
            Some(FollowState::Unknown)
        );
    }

    /// The header's threads: the button, its mark under either scheme and
    /// the unread ids in the server's order, cut at 50, a 1 MiB id left
    /// out; none in an omnichannel room or with threads off.
    #[test]
    fn header_threads_and_unread_threads() {
        let mut listed: Vec<String> = vec!["t1".into(), "x".repeat(1 << 20), "t2".into()];
        listed.extend((0..60).map(|i| format!("n{i}")));
        let mut sub = sub_json();
        sub["tunread"] = json!(listed);
        sub["tunreadUser"] = json!(["t2"]);
        let mut ws = workspace(Some(room_json()), Some(sub.clone()));
        ws.open_room("r");
        let mut sn = Snap::new(&ws);
        let h = sn.take().unwrap().header;
        assert!(h.threads);
        assert_eq!(
            h.threads_unread,
            Some(Indicator {
                count: 0,
                variant: Some(BadgeVariant::Mention),
                dot: true,
                highlighted: false,
                marked: true,
            })
        );
        let mut want: Vec<String> = vec!["t1".into(), "t2".into()];
        want.extend((0..48).map(|i| format!("n{i}")));
        assert_eq!(h.unread_threads, want);
        assert_eq!(MAX_UNREAD_THREADS, 50);
        sn.scheme = IndicatorScheme::RocketChat;
        let h = sn.take().unwrap().header;
        // The core drops the 1 MiB id from `tunread`: 62 left to count.
        assert_eq!(
            h.threads_unread,
            Some(Indicator {
                count: 62,
                variant: Some(BadgeVariant::Mention),
                dot: false,
                highlighted: false,
                marked: true,
            })
        );
        assert_eq!(h.unread_threads, want);
        drop(sn);

        let mut livechat = room_json();
        livechat["t"] = json!("l");
        sub["t"] = json!("l");
        let mut omni = workspace(Some(livechat), Some(sub));
        omni.open_room("r");
        let h = snap(&omni).header;
        assert!(!h.threads);
        assert_eq!(h.threads_unread, None);
        assert!(h.unread_threads.is_empty());

        setting(&mut ws, "Threads_enabled", json!(false));
        let h = snap(&ws).header;
        assert!(!h.threads && h.threads_unread.is_none() && h.unread_threads.is_empty());
    }

    /// `in_thread` of `tshow` rows: the parent's first 120 characters, empty
    /// for an unknown or encrypted parent, none for a `tmid` over 255 bytes
    /// (which is no `tmid` either); made once per parent version.
    #[test]
    fn excerpts_are_bounded_and_made_once() {
        let mut ws = open();
        let long = "word ".repeat(1 << 18);
        let encrypted = json!({"t": "e2e", "msg": "", "tcount": 1,
                               "content": {"algorithm": "rc.v2.aes-sha2", "ciphertext": "x"}});
        let reply = |id: &str, at: i64, tmid: &str| {
            msg(id, at, "bob", json!({"tmid": tmid, "tshow": true}))
        };
        // The core refuses a reply whose `tmid` is over 255 bytes; the
        // facade's own cut is tested on one made without the gate.
        let over = "t".repeat(MAX_ID_LEN + 1);
        let refused = msg_json("r3", 120, "bob", json!({"tmid": over, "tshow": true}));
        assert!(serde_json::from_value::<Message>(refused).is_err());
        for m in [
            msg("p", 0, "alice", json!({"msg": long, "tcount": 1})),
            msg("e", 10, "alice", encrypted),
            reply("r1", 100, "p"),
            reply("r2", 110, "unknown"),
            ungated("r3", 120, "bob", json!({"tmid": over, "tshow": true})),
            reply("r5", 130, "e"),
        ] {
            ws.apply_message(m);
        }
        let sn = Snap::new(&ws);
        let s = sn.take().unwrap();
        let r1 = row(&s, "r1");
        assert_eq!(r1.tmid.as_deref(), Some("p"));
        let excerpt = r1.in_thread.clone().unwrap();
        assert_eq!(excerpt.chars().count(), 120);
        assert!(excerpt.starts_with("word word") && excerpt.ends_with('…'));
        assert_eq!(row(&s, "r2").in_thread.as_deref(), Some(""));
        assert_eq!(row(&s, "r3").tmid, None);
        assert_eq!(row(&s, "r3").in_thread, None);
        assert_eq!(row(&s, "r5").in_thread.as_deref(), Some(""));
        // Kept: only the parents the rows name and that are loaded.
        let mut kept = sn.excerpts.into_inner();
        let mut keys: Vec<&String> = kept.keys().collect();
        keys.sort();
        assert_eq!(keys, ["e", "p"]);
        // A kept excerpt of the same parent version is taken as it is.
        kept.get_mut("p").unwrap().text = "kept".into();
        let sn = Snap {
            excerpts: kept.into(),
            ..Snap::new(&ws)
        };
        assert_eq!(
            row(&sn.take().unwrap(), "r1").in_thread.as_deref(),
            Some("kept")
        );
        let kept = sn.excerpts.into_inner();
        // An edit moves `_updatedAt`: made again.
        ws.apply_message(msg(
            "p",
            0,
            "alice",
            json!({"msg": "edited", "tcount": 1,
                                                     "_updatedAt": ts(5_000)}),
        ));
        let sn = Snap {
            excerpts: kept.into(),
            ..Snap::new(&ws)
        };
        assert_eq!(
            row(&sn.take().unwrap(), "r1").in_thread.as_deref(),
            Some("edited")
        );
        // Threads off: no thread to open, so no excerpt and none kept
        // (review F4m finding 2).
        setting(&mut ws, "Threads_enabled", json!(false));
        let sn = Snap::new(&ws);
        let s = sn.take().unwrap();
        assert!(s.rows.iter().all(|r| r.in_thread.is_none()));
        assert_eq!(row(&s, "r1").tmid.as_deref(), Some("p"));
        assert!(sn.excerpts.into_inner().is_empty());
    }

    #[test]
    fn asset_debug_hides_bytes() {
        let mut a = Asset {
            bytes: vec![1, 2, 3],
            content_type: Some("image/png".into()),
            letter: None,
        };
        assert_eq!(
            format!("{a:?}"),
            "Asset { bytes: 3, content_type: Some(\"image/png\"), letter: false }"
        );
        a.letter = Some(LetterAvatar {
            background: 0xFF6C_727A,
            foreground: 0xFFFF_FFFF,
            text: "Q".into(),
        });
        assert_eq!(
            format!("{a:?}"),
            "Asset { bytes: 3, content_type: Some(\"image/png\"), letter: true }"
        );
    }

    fn follows(s: &TimelineSnapshot) -> Vec<(&str, bool)> {
        s.rows
            .iter()
            .map(|r| (r.id.as_str(), r.follows_previous))
            .collect()
    }

    /// The groups go by the rows shown: a hidden system message between two
    /// messages does not part them, a shown one does; so do another author,
    /// an alias and a message that is not groupable.
    #[test]
    fn rows_follow_the_row_before_them() {
        let mut ws = open();
        for m in [
            msg("a1", 0, "bob", json!({})),
            msg("a2", 1_000, "bob", json!({})),
            // `ul` is hidden by the room, `uj` is not.
            msg("hidden", 2_000, "bob", json!({"t": "ul"})),
            msg("a3", 3_000, "bob", json!({})),
            msg("shown", 4_000, "bob", json!({"t": "uj"})),
            msg("a4", 5_000, "bob", json!({})),
            msg("bot1", 6_000, "bob", json!({"alias": "Build"})),
            msg("bot2", 7_000, "bob", json!({"alias": "Build"})),
            msg("bot3", 8_000, "bob", json!({"alias": "Deploy"})),
            msg("c1", 9_000, "carol", json!({})),
            msg("c2", 10_000, "carol", json!({"groupable": false})),
            msg("c3", 309_999, "carol", json!({})),
            msg("c4", 609_998, "carol", json!({})),
            msg("c5", 909_998, "carol", json!({})),
        ] {
            ws.apply_message(m);
        }
        let s = snap(&ws);
        assert_eq!(
            follows(&s),
            [
                ("a1", false),
                ("a2", true),
                ("a3", true),
                ("shown", false),
                ("a4", false),
                ("bot1", false),
                ("bot2", true),
                ("bot3", false),
                ("c1", false),
                ("c2", false),
                ("c3", false),
                ("c4", true),
                ("c5", false),
            ]
        );
        // The device's own lines are the host's: the row under the divider
        // still says what the two messages say.
        assert_eq!(s.unread_divider_id.as_deref(), Some("a3"));
    }

    /// Only the row whose neighbour changed gets a new `revision`.
    #[test]
    fn a_neighbour_changes_follows_previous_and_the_revision() {
        let mut ws = open();
        for (id, at) in [("b", 2_000), ("c", 3_000), ("d", 63_000)] {
            ws.apply_message(msg(id, at, "bob", json!({})));
        }
        let revisions = |s: &TimelineSnapshot| -> HashMap<String, u64> {
            s.rows.iter().map(|r| (r.id.clone(), r.revision)).collect()
        };
        let before = snap(&ws);
        assert_eq!(follows(&before), [("b", false), ("c", true), ("d", true)]);
        // An older message above the first row.
        ws.apply_message(msg("a", 1_000, "bob", json!({})));
        let older = snap(&ws);
        assert_eq!(
            follows(&older),
            [("a", false), ("b", true), ("c", true), ("d", true)]
        );
        let (old, new) = (revisions(&before), revisions(&older));
        assert_ne!(old["b"], new["b"]);
        assert_eq!((old["c"], old["d"]), (new["c"], new["d"]));
        // The server's period.
        setting(&mut ws, "Message_GroupingPeriod", json!(60));
        let short = snap(&ws);
        assert_eq!(
            follows(&short),
            [("a", false), ("b", true), ("c", true), ("d", false)]
        );
        let (old, new) = (new, revisions(&short));
        assert_ne!(old["d"], new["d"]);
        for id in ["a", "b", "c"] {
            assert_eq!(old[id], new[id], "{id}");
        }
    }

    /// In a thread: neither the parent nor the first reply continues
    /// anything, though one author wrote them all within the period.
    #[test]
    fn thread_rows_follow_the_reply_before_them() {
        let mut ws = open();
        ws.open_thread("r", "p");
        ws.apply_message(msg("p", 0, "bob", json!({"tcount": 3})));
        for (id, at, user) in [
            ("r1", 1_000, "bob"),
            ("r2", 2_000, "bob"),
            ("r3", 3_000, "carol"),
        ] {
            ws.apply_message(msg(id, at, user, json!({"tmid": "p"})));
        }
        // Hidden in this room.
        ws.apply_message(msg("r0", 1_500, "carol", json!({"tmid": "p", "t": "ul"})));
        let shown = Shown::new();
        let s = thread_snapshot(&ThreadInput {
            ws: &ws,
            url: &server(),
            rid: "r",
            tmid: "p",
            failed: &HashMap::new(),
            history_error: None,
            parent_error: None,
            parent_loading: false,
            real_names: None,
            now: Instant::now(),
            scheme: IndicatorScheme::Rustket,
            viewing: 0,
            title: thread_title(None, &shown),
            also_send_default: None,
            shown: &shown,
            calls: &CallCards::default(),
            on_disk: &|_| false,
        })
        .unwrap();
        assert_eq!(follows(&s), [("r1", false), ("r2", true), ("r3", false)]);
        let parent = s.thread.unwrap().parent.unwrap();
        assert!(!parent.follows_previous);
    }

    /// A thread snapshot: the parent on its own pool (a heavy parent never
    /// starves the replies), the title one bounded line, the counts and the
    /// bell from the parent, no unread divider.
    #[test]
    fn thread_snapshot_parent_title_and_pools() {
        let mut ws = open();
        let big = "word ".repeat(250_000);
        let mut parent = msg("p", 0, "bob", json!({"tcount": 2, "replies": ["me"]}));
        parent.msg = format!("{big}\nsecond line");
        ws.open_thread("r", "p");
        ws.apply_message(parent);
        for i in 0..2 {
            ws.apply_message(msg(
                &format!("r{i}"),
                1000 + i,
                "bob",
                json!({"tmid": "p", "msg": big.clone()}),
            ));
        }
        let failed = HashMap::new();
        let shown = Shown::new();
        let title = thread_title(ws.thread("p").and_then(Timeline::parent), &shown);
        let input = ThreadInput {
            ws: &ws,
            url: &server(),
            rid: "r",
            tmid: "p",
            failed: &failed,
            history_error: None,
            parent_error: None,
            parent_loading: false,
            real_names: None,
            now: Instant::now(),
            scheme: IndicatorScheme::Rustket,
            viewing: 0,
            title,
            also_send_default: Some(false),
            shown: &shown,
            calls: &CallCards::default(),
            on_disk: &|_| false,
        };
        let s = thread_snapshot(&input).unwrap();
        let info = s.thread.as_ref().unwrap();
        let p = info.parent.as_ref().unwrap();
        assert!(content_weight(p) <= MAX_ROW_WEIGHT);
        assert!(p.thread.is_none() && p.in_thread.is_none());
        for r in &s.rows {
            // Each reply still gets a full row.
            assert!(content_weight(r) > ROW_ALLOWANCE, "{}", content_weight(r));
        }
        assert_eq!(info.replies, 2);
        assert_eq!(info.following, Some(FollowState::Following));
        assert_eq!(s.unread_divider_id, None);
        assert_eq!(info.title.key, "mobile.text");
        let TextValue::Text { value } = &info.title.args[0].value else {
            panic!("a text title");
        };
        assert!(
            value.chars().count() <= EXCERPT_CHARS + 1,
            "{}",
            value.len()
        );
        // Another room's thread on that id is not this one.
        assert!(
            thread_snapshot(&ThreadInput {
                rid: "other",
                ..input
            })
            .is_none()
        );
    }
}
