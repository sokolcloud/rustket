//! Sending into encrypted rooms (§7.6, §7.8): when to encrypt, when to block,
//! and the encrypted forms of messages and edits. Refusals are kinds; the
//! apps word them.

use std::collections::BTreeMap;
use std::time::Duration;

use rocketchat::models::{Message, Room};
use rocketchat::moment::Moment;
use tokio::time::Instant;

use crate::Workspace;
use crate::actions::{EditBlock, check_edit, plain_edit_block};
use crate::e2e::memory::Why;
use crate::e2e::{
    AccountE2eState, DecryptResult, E2eManager, E2eManagerError, E2eSettings, OutgoingEncrypted,
    RoomE2eState, UploadSealer,
};
use crate::timeline::WaitFor;

/// How a message to a room goes out.
#[derive(Debug, Clone)]
pub enum Mode {
    /// Not an encrypted room (or E2E is off on the server): plaintext.
    Plain,
    /// Encrypt with the room key.
    Encrypt(E2eManager),
    /// The room key is missing and unencrypted messages are not allowed.
    Blocked,
    /// The room key is missing but the server allows unencrypted messages:
    /// plaintext, with the composer hint shown.
    Unencrypted,
}

impl Mode {
    pub fn manager(&self) -> Option<&E2eManager> {
        match self {
            Mode::Encrypt(m) => Some(m),
            _ => None,
        }
    }
}

/// Whether `rid` is encrypted; `None` while only its subscription is known
/// (the room object was dropped as unparsable, or a subscription insert
/// arrived before the room). A subscription holding a room key means an
/// encrypted room.
fn encrypted_state(ws: &Workspace, rid: &str) -> Option<bool> {
    let Some(e) = ws.room(rid) else {
        return Some(false);
    };
    match &e.room {
        Some(_) => Some(e.is_encrypted()),
        None if e.sub.as_ref().is_some_and(|s| s.e2e_key.is_some()) => Some(true),
        None => None,
    }
}

pub fn room_encrypted(ws: &Workspace, rid: &str) -> bool {
    encrypted_state(ws, rid) == Some(true)
}

/// Whether the room object of `rid` is loaded (see [`encrypted_state`]).
pub fn room_known(ws: &Workspace, rid: &str) -> bool {
    encrypted_state(ws, rid).is_some()
}

/// E2E settings as published by the server.
pub fn settings(ws: &Workspace) -> E2eSettings {
    E2eSettings::from_settings(ws.settings())
}

/// Whether the server's E2E settings are known (`settings.public` may have
/// failed during the load; until they are, encrypted rooms fail closed).
pub fn settings_loaded(ws: &Workspace) -> bool {
    E2eSettings::loaded(ws.settings())
}

/// The send mode of `rid`, read again at each send. The person is asked before
/// readable text goes into a room that was encrypted once (docs/e2e.md
/// §7.6.1).
pub fn mode(ws: &Workspace, rid: &str) -> Mode {
    decide(ws, rid).unwrap_or(Mode::Blocked)
}

/// [`mode`], or why nothing goes out.
fn decide(ws: &Workspace, rid: &str) -> Result<Mode, Blocked> {
    // Also a room of which it cannot be said that it never was encrypted
    // (`Memory::asks`).
    let memory = ws.encryption_memory();
    // What the person agreed to is written as the room is now.
    let agreed = |why, mode| {
        if memory.answered(rid, why) {
            Ok(mode)
        } else {
            Err(Blocked::Ask(why))
        }
    };
    let loaded = settings_loaded(ws);
    let s = settings(ws);
    match encrypted_state(ws, rid) {
        Some(false) if !memory.asks(rid) => return Ok(Mode::Plain),
        Some(false) if ws.room(rid).is_none() => return Err(Blocked::RoomUnknown),
        Some(false) => return agreed(Why::RoomOff, Mode::Plain),
        _ if !loaded => return Err(Blocked::SettingsUnknown),
        // Never encrypted as far as is known, and nothing is on this server.
        None if !s.enabled && !memory.asks(rid) => return Ok(Mode::Plain),
        None => return Err(Blocked::RoomUnknown),
        Some(true) if !s.enabled => return agreed(Why::ServerOff, Mode::Plain),
        Some(true) => {}
    }
    if let Some(m) = ws.e2e().filter(|m| m.can_encrypt(rid)) {
        return Ok(Mode::Encrypt(m.clone()));
    }
    if s.allow_unencrypted && ws.key_missing(rid) {
        agreed(Why::NoKey, Mode::Unencrypted)
    } else {
        Err(Blocked::NoKey)
    }
}

/// Whether text goes readable into a room that was encrypted, because the
/// person agreed to it.
pub fn readable_by_answer(ws: &Workspace, rid: &str) -> bool {
    ws.encryption_memory().holds(rid) && matches!(mode(ws, rid), Mode::Plain | Mode::Unencrypted)
}

/// How pending message `m` goes out: as its room asks, except that a sealed
/// one ([`Workspace::is_sealed`]) goes out encrypted or not at all, and one
/// that asks first ([`Workspace::asks_before_plain`]) is [`Mode::Unencrypted`]
/// also once its room is plain.
pub fn message_mode(ws: &Workspace, m: &Message) -> Mode {
    match mode(ws, &m.rid) {
        Mode::Plain | Mode::Unencrypted if ws.is_sealed(&m.id) => Mode::Blocked,
        Mode::Plain if ws.asks_before_plain(&m.id) => Mode::Unencrypted,
        mode => mode,
    }
}

/// Whether only what holds for message `m` itself ([`message_mode`]) keeps it
/// back: others of its room go out as they are, and do not wait for it.
pub fn held_by_seal(ws: &Workspace, m: &Message) -> bool {
    match mode(ws, &m.rid) {
        Mode::Plain => ws.is_sealed(&m.id) || ws.asks_before_plain(&m.id),
        Mode::Unencrypted => ws.is_sealed(&m.id),
        _ => false,
    }
}

/// What message `m` with [`message_mode`] [`Mode::Blocked`] waits for.
pub fn held_for(ws: &Workspace, m: &Message) -> WaitFor {
    if matches!(mode(ws, &m.rid), Mode::Plain) {
        WaitFor::Encryption
    } else {
        WaitFor::Room(blocked(ws, &m.rid))
    }
}

/// Slash commands go to the server readable: they run where the person's text
/// may go out readable, a yes included, and never where it goes out encrypted.
pub fn slash_commands_blocked(ws: &Workspace, rid: &str) -> bool {
    !matches!(mode(ws, rid), Mode::Plain | Mode::Unencrypted)
}

/// Whether a text that has no encrypted form may go into `rid` beside the
/// messages: an app button's text, a discussion's first message. Only into a
/// room that is known and [`Mode::Plain`].
pub fn takes_readable_text(ws: &Workspace, rid: &str) -> bool {
    ws.room(rid).is_some_and(|e| e.room.is_some()) && matches!(mode(ws, rid), Mode::Plain)
}

/// Whether something typed that cannot wait may leave now: the saving of an
/// edit, a slash command, a discussion's first message, the text beside an
/// app's button. Asked beside [`mode`] and what is built on it, for no room in
/// particular: while the workspace shows only what was saved, a room may have
/// been encrypted since, and these have no queue that waits for the server's
/// rooms as a message has ([`crate::send_queue`]) and no question of their own
/// to the server as a file has ([`plain_next`]).
pub fn typed_may_leave(ws: &Workspace) -> bool {
    crate::cache::account::live(ws)
}

/// Why sending to a room is refused ([`Mode::Blocked`]), checked in this
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Blocked {
    /// The server's E2E settings are not loaded.
    SettingsUnknown,
    /// Whether the room is encrypted is not known.
    RoomUnknown,
    /// The room key is not usable and unencrypted messages are not allowed,
    /// or the key may still come by itself.
    NoKey,
    /// The room was encrypted: the person has to agree first
    /// ([`Workspace::agree_to_readable`]).
    Ask(Why),
}

/// The reason of a [`Mode::Blocked`] room `rid`.
pub fn blocked(ws: &Workspace, rid: &str) -> Blocked {
    decide(ws, rid).err().unwrap_or(Blocked::NoKey)
}

/// The question of `rid` that is open before readable text goes into it.
pub fn open_question(ws: &Workspace, rid: &str) -> Option<Why> {
    match blocked(ws, rid) {
        Blocked::Ask(why) if matches!(mode(ws, rid), Mode::Blocked) => Some(why),
        _ => None,
    }
}

/// Why the server is not asked to search the messages of a room
/// ([`search_block`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SearchBlock {
    /// The room is encrypted: the server cannot read its messages.
    Encrypted,
    /// The room was encrypted, or it cannot be said that it was not, and the
    /// person has not agreed to readable text in it ([`Why::RoomOff`]).
    Asks,
    /// Whether the room is encrypted is not known (yet).
    Unknown,
}

/// Why words typed to search the messages of `rid` must not go to the server,
/// if they must not: where a new message would not go out readable ([`mode`]).
/// An encrypted room is never searched there, whatever the person agreed to:
/// what its messages say is not on the server. Read again at each request.
pub fn search_block(ws: &Workspace, rid: &str) -> Option<SearchBlock> {
    if room_encrypted(ws, rid) {
        return Some(SearchBlock::Encrypted);
    }
    match decide(ws, rid) {
        Ok(_) => None,
        Err(Blocked::Ask(_)) => Some(SearchBlock::Asks),
        Err(_) => Some(SearchBlock::Unknown),
    }
}

/// [`search_block`] for a search inside one room. While the workspace shows
/// only what was saved, the room may be encrypted by now; a message waits then
/// until the server has confirmed the room, and words to search for are not
/// sent.
pub fn room_search_block(ws: &Workspace, rid: &str) -> Option<SearchBlock> {
    search_block(ws, rid).or_else(|| ws.from_cache().then_some(SearchBlock::Unknown))
}

/// Why an outgoing message must not go out (never downgraded to plaintext).
#[derive(Debug)]
pub enum SendRefusal {
    /// The room is [`Mode::Blocked`].
    Blocked(Blocked),
    /// The message only goes out encrypted and encryption is off
    /// ([`WaitFor::Encryption`]).
    EncryptionOff,
    /// Encryption failed (no text of the message in it).
    Encrypt(E2eManagerError),
}

/// Why an edit must not go out: the core's [`EditBlock`] with the reason of a
/// blocked room resolved, or the failure of the encryption.
#[derive(Debug)]
pub enum EditRefusal {
    /// The gate shortened the message (`permissions::bound_edit_refusal`).
    Bound(crate::permissions::BoundEditRefusal),
    /// The room is [`Mode::Blocked`].
    Blocked(Blocked),
    /// A plaintext message in a room that must stay encrypted.
    PlaintextRefused,
    /// An encrypted message that is not shown decrypted, or whose stored
    /// payload cannot be decrypted now.
    Unreadable,
    /// An encrypted message that cannot be written encrypted now (no usable
    /// key, or a copy from another room).
    Unavailable,
    /// Encryption failed.
    Encrypt(E2eManagerError),
}

/// The [`EditRefusal`] of the core's `block` for a message of `rid`.
pub fn edit_refusal(ws: &Workspace, rid: &str, block: EditBlock) -> EditRefusal {
    match block {
        EditBlock::Bound(r) => EditRefusal::Bound(r),
        EditBlock::Blocked => EditRefusal::Blocked(blocked(ws, rid)),
        EditBlock::PlaintextRefused => EditRefusal::PlaintextRefused,
        EditBlock::Unreadable => EditRefusal::Unreadable,
        EditBlock::Unavailable => EditRefusal::Unavailable,
    }
}

/// What the upload path does in a room (§2.1 `E2E_Enable_Encrypt_Files`).
///
/// One answer from one look at the keys' manager, which changes beside the
/// workspace: whoever decides about a file asks once and goes by this value.
#[derive(Debug, Clone)]
pub enum UploadMode {
    /// As it is: the room does not encrypt, or encryption is off on the
    /// server and the person has agreed to that.
    Plain,
    /// As it is although the room is encrypted: the server does not encrypt
    /// files, or this device cannot. It needs a warning and a button of its
    /// own, and goes out only by them.
    Readable,
    Encrypt(E2eManager),
    /// Refused, with the reason.
    Refused(UploadRefusal),
}

/// Why a file must not go into a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadRefusal {
    /// The room is [`Mode::Blocked`].
    Blocked(Blocked),
    /// Files may not go unencrypted into this room and this device does not
    /// encrypt them: the server's `E2E_Enable_Encrypt_Files` is off, or the
    /// room key is not usable, and unencrypted messages are not allowed.
    FilesMustBeEncrypted,
}

/// The upload mode of `rid` (the web's rules).
pub fn upload_mode(ws: &Workspace, rid: &str) -> UploadMode {
    upload_mode_with(ws, rid, mode(ws, rid))
}

/// [`upload_mode`] for a send mode of `rid` the caller decided
/// (`mode` itself, or a stricter one).
pub fn upload_mode_with(ws: &Workspace, rid: &str, mode: Mode) -> UploadMode {
    let s = settings(ws);
    match mode {
        // Files are refused even with E2E off when the room is encrypted
        // and files must not be sent unencrypted (web behaviour).
        Mode::Plain | Mode::Unencrypted
            if room_encrypted(ws, rid) && !s.encrypt_files && !s.allow_unencrypted =>
        {
            UploadMode::Refused(UploadRefusal::FilesMustBeEncrypted)
        }
        Mode::Plain => UploadMode::Plain,
        Mode::Unencrypted => UploadMode::Readable,
        Mode::Encrypt(m) if s.encrypt_files => UploadMode::Encrypt(m),
        Mode::Encrypt(_) if s.allow_unencrypted => UploadMode::Readable,
        Mode::Encrypt(_) => UploadMode::Refused(UploadRefusal::FilesMustBeEncrypted),
        Mode::Blocked => UploadMode::Refused(UploadRefusal::Blocked(blocked(ws, rid))),
    }
}

/// Whether a file sent to `rid` now goes out readable although the room is
/// encrypted ([`UploadMode::Readable`]), for what is shown.
pub fn file_goes_readable(ws: &Workspace, rid: &str) -> bool {
    matches!(upload_mode(ws, rid), UploadMode::Readable)
}

/// How long the server's word on a room lets another file leave
/// ([`PlainStep::Leaves`]), from the start of the request that got it.
const SAID_FOR: Duration = Duration::from_secs(10);
/// The age at which the server's word serves no question, not even the one it
/// was read for: no request takes that long while the device is awake.
const ANSWER_FOR: Duration = Duration::from_secs(60);

/// How long after its request a word on a room lets a reply from a
/// notification leave: the process may be frozen between the two.
const REPLY_FOR: Duration = Duration::from_secs(6);

/// The wait before a room is read again when the server limits the reads and
/// names no time.
const LIMITED_WAIT: Duration = Duration::from_secs(10);
/// The least first wait; it doubles with each, up to [`LIMITED_WAIT`]. The
/// server's time is by its own clock and may seem over at once here.
const LIMITED_WAIT_MIN: Duration = Duration::from_millis(100);
/// The longest wait.
const LIMITED_WAIT_MAX: Duration = Duration::from_secs(60);
/// All waits of one question.
const LIMITED_WAITS: Duration = Duration::from_secs(120);
/// How often a waiting question is asked again: the workspace may be live
/// again or refuse the file by now.
const ASKED_EVERY: Duration = Duration::from_secs(2);

/// What the server said of a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomSaid {
    encrypted: bool,
    /// When the request started.
    asked: Moment,
}

impl RoomSaid {
    /// The answer of `read` (`rooms.info`), which starts now.
    pub async fn read(
        read: impl Future<Output = rocketchat::Result<Room>>,
    ) -> rocketchat::Result<Self> {
        let asked = Moment::now();
        let encrypted = read.await?.encrypted == Some(true);
        Ok(Self { encrypted, asked })
    }

    /// `room` as `rooms.info` answered a request that started at `asked`.
    pub fn of(room: &Room, asked: Moment) -> Self {
        Self {
            encrypted: room.encrypted == Some(true),
            asked,
        }
    }

    /// Whether readable text may still leave on this word, asked right before
    /// its request: "not encrypted", for [`REPLY_FOR`] by both clocks.
    pub fn lets_text_leave(self) -> bool {
        !self.encrypted && self.asked.within(REPLY_FOR, Moment::now())
    }
}

/// What the server last said of each room, by the start of the requests.
#[derive(Debug, Clone, Default)]
pub(crate) struct RoomsSaid {
    rooms: BTreeMap<String, RoomSaid>,
    /// The start of the session: what was asked before it lets no file leave.
    since: Option<Instant>,
}

impl RoomsSaid {
    pub(crate) fn new_session(&mut self) {
        self.since = Some(Instant::now());
    }

    /// Keeps `said` unless the word kept was asked for later; whether the
    /// room is encrypted by either. Requests that overlap may reach the server
    /// in any order, so a later "no" takes nothing back.
    fn keep(&mut self, rid: &str, said: RoomSaid) -> bool {
        let last = self.rooms.entry(rid.to_owned()).or_insert(said);
        if said.asked.awake >= last.asked.awake {
            *last = said;
        }
        last.encrypted || said.encrypted
    }

    /// The word of this session, for [`SAID_FOR`].
    fn encrypted(&self, rid: &str) -> Option<bool> {
        let said = self.rooms.get(rid)?;
        let ours = self.since.is_none_or(|t| said.asked.awake >= t);
        (ours && said.asked.within(SAID_FOR, Moment::now())).then_some(said.encrypted)
    }
}

/// Asks ([`plain_next`]) until a file that goes as it is may take its step, or
/// is refused: `ask` gives what to read the room with ([`PlainNext::ReadRoom`]),
/// `None` for yes, and `read` reads it (`rooms.info`). While the server limits
/// the reads this waits as long as that says and reads again, within
/// [`LIMITED_WAITS`]; it asks every [`ASKED_EVERY`] meanwhile and before each
/// read. An answer older than [`ANSWER_FOR`] (the device slept while the
/// request ran) is read again, within the same limit. Any other failure of a
/// read is one at once.
pub async fn ask_plain<C, E, A, R>(
    ask: impl Fn(Option<RoomSaid>) -> A,
    read: impl Fn(C) -> R,
) -> Result<(), E>
where
    E: From<rocketchat::Error>,
    A: Future<Output = Result<Option<C>, E>>,
    R: Future<Output = rocketchat::Result<Room>>,
{
    let (mut least, mut left) = (LIMITED_WAIT_MIN, LIMITED_WAITS);
    let (mut said, mut wait) = (None, Duration::ZERO);
    loop {
        let Some(by) = ask(said.take()).await? else {
            return Ok(());
        };
        if wait.is_zero() {
            match RoomSaid::read(read(by)).await {
                Ok(word) if word.asked.within(ANSWER_FOR, Moment::now()) => {
                    said = Some(word);
                    continue;
                }
                Ok(_) if left.is_zero() => {
                    return Err(rocketchat::Error::Timeout("rooms.info").into());
                }
                Ok(_) => {
                    wait = least.min(left);
                    left -= wait;
                    least = (least * 2).min(LIMITED_WAIT);
                }
                Err(rocketchat::Error::RateLimited { retry_after, .. }) if !left.is_zero() => {
                    wait = retry_after
                        .unwrap_or(LIMITED_WAIT)
                        .max(least)
                        .min(LIMITED_WAIT_MAX)
                        .min(left);
                    tracing::debug!(?wait, "reading a room is rate limited");
                    left -= wait;
                    least = (least * 2).min(LIMITED_WAIT);
                }
                Err(e) => return Err(e.into()),
            }
        }
        let nap = wait.min(ASKED_EVERY);
        tokio::time::sleep(nap).await;
        wait -= nap;
    }
}

/// The two moments a file that goes as it is is asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainStep {
    /// Before its first byte leaves.
    Leaves,
    /// Once it is at the server, before it is posted with its texts.
    Confirm,
}

/// What a file that goes as it is does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainNext {
    Go,
    /// The room may have changed unseen: it is read from the server first, and
    /// the question asked again with what that says ([`ask_plain`]).
    ReadRoom,
}

/// Whether a file that goes as it is may take `step` in `rid`; `None`: refused.
/// `mode` and `readable` as for [`confirms_plain`]. `live`: the workspace
/// follows its rooms ([`Workspace::rooms_are_live`]); without it, or where it
/// does not know the room, a yes needs the server's word, `said`, read for this
/// question.
///
/// That word is kept: for [`SAID_FOR`] it lets the next files of the room
/// leave, or refuses them. So a room encrypted within that time may still get
/// the bytes of a readable file, never its confirm, which reads the room anew
/// each time. The word asked for later is kept, also where the older arrives
/// last; the question the older was read for goes by the stricter of the two.
pub fn plain_next(
    ws: &mut Workspace,
    rid: &str,
    mode: &UploadMode,
    readable: bool,
    step: PlainStep,
    said: Option<RoomSaid>,
    live: bool,
) -> Option<PlainNext> {
    let live = live && ws.room(rid).is_some();
    let mut server = said.map(|s| ws.rooms_said.keep(rid, s));
    if server.is_none() && !live && step == PlainStep::Leaves {
        server = ws.rooms_said.encrypted(rid);
    }
    confirms_plain(ws, rid, mode, readable, server).then_some(if live || server.is_some() {
        PlainNext::Go
    } else {
        PlainNext::ReadRoom
    })
}

/// Whether a reply typed into a notification may never go into `rid`, as the
/// workspace knows the room: it goes out readable or not at all, and only into
/// a room that is not encrypted now, whatever the person agreed to, and that
/// is [`Mode::Plain`]. A room whose object is not here refuses nothing yet
/// ([`reply_next`]).
pub fn reply_refused(ws: &Workspace, rid: &str) -> bool {
    let known = ws.room(rid).is_some() && room_known(ws, rid);
    known && (room_encrypted(ws, rid) || !matches!(mode(ws, rid), Mode::Plain))
}

/// [`plain_next`] for a reply typed into a notification: nobody sees the room,
/// so the workspace's word alone is enough only while it is `live`, and a room
/// it does not know is never written to. `said`: read for this very reply.
pub fn reply_next(
    ws: &mut Workspace,
    rid: &str,
    said: Option<RoomSaid>,
    live: bool,
) -> Option<PlainNext> {
    let encrypted = said.map(|s| ws.rooms_said.keep(rid, s));
    if encrypted == Some(true) || reply_refused(ws, rid) {
        return None;
    }
    let known = ws.room(rid).is_some() && room_known(ws, rid);
    match encrypted {
        Some(_) => known.then_some(PlainNext::Go),
        None if live && known => Some(PlainNext::Go),
        None => Some(PlainNext::ReadRoom),
    }
}

/// Whether a file that goes as it is may be sent to the server and, once it is
/// there, confirmed with its texts ([`plain_next`] asks before each): `mode`,
/// the upload mode of `rid` read again, is [`UploadMode::Plain`], or
/// [`UploadMode::Readable`] and the person agreed (`readable`) that this file
/// goes out readable although the room is encrypted. The yes holds while
/// nothing but a running manager is missing (a suspension stopped it), where
/// files were not encrypted or the person answered for a missing key.
///
/// `server`: whether the room is encrypted by the server's own word, asked for
/// where the workspace may be behind. The stricter wins: it refuses a room the
/// workspace does not know to be encrypted, and allows none.
fn confirms_plain(
    ws: &Workspace,
    rid: &str,
    mode: &UploadMode,
    readable: bool,
    server: Option<bool>,
) -> bool {
    if server == Some(true) && !room_encrypted(ws, rid) {
        return false;
    }
    match mode {
        UploadMode::Plain => true,
        UploadMode::Readable => readable,
        UploadMode::Refused(UploadRefusal::Blocked(Blocked::NoKey)) => {
            let s = settings(ws);
            readable
                && s.allow_unencrypted
                && (!s.encrypt_files || ws.encryption_memory().answered(rid, Why::NoKey))
                && ws.e2e().is_none_or(|m| still_loading(m, rid))
        }
        _ => false,
    }
}

/// Whether an upload to `rid` that [`upload_mode`] refuses as
/// [`Blocked::NoKey`] may start with `key`, which it took when it was
/// accepted: files go encrypted by the settings, and nothing but a running
/// manager is missing ([`only_the_manager_is_missing`]).
pub fn kept_key_serves(ws: &Workspace, rid: &str, key: &UploadSealer) -> bool {
    settings(ws).encrypt_files && only_the_manager_is_missing(ws, rid, key)
}

/// The key under which an upload whose file is at the server confirms it,
/// as the web client does: the room's current one. `held`, the key it began
/// with, stands in for it only where `suspended` (the app was suspended
/// since the upload was accepted, which stopped the manager) and nothing but
/// a running manager is missing. `None`: the upload fails, also under a
/// current key the workspace knows to be old.
pub fn confirm_key(
    ws: &Workspace,
    rid: &str,
    held: UploadSealer,
    suspended: bool,
) -> Option<UploadSealer> {
    if !settings(ws).enabled || !room_encrypted(ws, rid) {
        return None;
    }
    match ws.e2e().and_then(|m| m.upload_sealer(rid).ok()) {
        Some(key) => (!newer_key_known(ws, rid, &key)).then_some(key),
        None => (suspended && only_the_manager_is_missing(ws, rid, &held)).then_some(held),
    }
}

/// Encryption is on, the room is encrypted and has no newer key than `key`
/// by its `e2eKeyId`, and the manager is not there (stopped by a suspension)
/// or still loads the account's or this room's keys. A manager that found
/// the keys locked, read-only or unusable, or the room without a key, has
/// decided: no.
fn only_the_manager_is_missing(ws: &Workspace, rid: &str, key: &UploadSealer) -> bool {
    blocked(ws, rid) == Blocked::NoKey
        && settings(ws).enabled
        && room_encrypted(ws, rid)
        && !newer_key_known(ws, rid, key)
        && ws.e2e().is_none_or(|m| still_loading(m, rid))
}

/// Whether the room names another key than `key` (it was reset), or one
/// whose id is too long to read. A manager may give `key` still: it learns
/// of the reset a moment after the workspace; and the workspace a moment after
/// a manager that made the new key itself (`E2eManager::replaced_by`).
pub fn newer_key_known(ws: &Workspace, rid: &str, key: &UploadSealer) -> bool {
    ws.room(rid).and_then(|e| e.room.as_ref()).is_some_and(|r| {
        r.bounded.e2e_key_id_over
            || r.e2e_key_id.as_deref().is_some_and(|kid| {
                !kid.is_empty()
                    && !key.is(kid)
                    && !ws.e2e().is_some_and(|m| m.replaced_by(rid, kid, key))
            })
    })
}

fn still_loading(m: &E2eManager, rid: &str) -> bool {
    match m.account_state() {
        AccountE2eState::Disabled | AccountE2eState::LoadingKeys => true,
        AccountE2eState::Ready | AccountE2eState::SavePassword => matches!(
            m.room_state(rid),
            RoomE2eState::NotStarted | RoomE2eState::Establishing
        ),
        _ => false,
    }
}

/// Whether `m` is an end-to-end encrypted message (`t: e2e`, or an envelope).
pub fn is_encrypted_message(m: &Message) -> bool {
    m.t.as_deref() == Some("e2e") || m.content.is_some()
}

/// Whether an edit of `m` would save over what the client never received
/// whole (the rule is `permissions::bound_edit_refusal`).
pub fn too_long_to_edit(m: &Message) -> bool {
    crate::permissions::bound_edit_refusal(m).is_some()
}

/// Whether `name` is one of the account's mention groups (their expansions
/// list users, not the group, in an encrypted message's plaintext mentions).
pub fn is_group(ws: &Workspace) -> impl Fn(&str) -> bool + '_ {
    |name| ws.mention_groups().get(name).is_some()
}

/// Encrypts the text of a new message for `rid` (the thread fields stay
/// plaintext beside it).
pub fn encrypt_text(
    mgr: &E2eManager,
    rid: &str,
    text: &str,
    is_group: &dyn Fn(&str) -> bool,
) -> Result<OutgoingEncrypted, E2eManagerError> {
    mgr.encrypt_edit(rid, text, None, is_group)
}

/// The encrypted form of pending message `m`: `None` to send it as is,
/// `Some(Err)` when it must not go out.
pub fn prepare_send(ws: &Workspace, m: &Message) -> Option<Result<OutgoingEncrypted, SendRefusal>> {
    match message_mode(ws, m) {
        Mode::Plain | Mode::Unencrypted => None,
        Mode::Blocked => Some(Err(match held_for(ws, m) {
            WaitFor::Room(b) => SendRefusal::Blocked(b),
            _ => SendRefusal::EncryptionOff,
        })),
        Mode::Encrypt(mgr) => {
            Some(encrypt_text(&mgr, &m.rid, &m.msg, &is_group(ws)).map_err(SendRefusal::Encrypt))
        }
    }
}

/// Whether `text` sent to `rid` now would be encrypted into an envelope too
/// large to keep ([`E2eManagerError::TooLarge`]). Asked before the text
/// leaves the composer, so a refused text stays with the writer.
pub fn too_large(ws: &Workspace, rid: &str, text: &str) -> bool {
    match mode(ws, rid) {
        Mode::Encrypt(mgr) => matches!(
            mgr.encrypt_outgoing(rid, text),
            Err(E2eManagerError::TooLarge)
        ),
        _ => false,
    }
}

/// The encrypted form of an edit of `original` (the message as shown when
/// the edit started, `decrypted` when it is shown decrypted, which the
/// caller knows) in `rid`: `None` for a plain edit, `Some(Err)` when the edit
/// must not be sent (an encrypted message is never edited with plaintext).
pub fn prepare_edit(
    ws: &Workspace,
    rid: &str,
    original: &Message,
    text: &str,
    decrypted: bool,
) -> Option<Result<OutgoingEncrypted, EditRefusal>> {
    if !is_encrypted_message(original) {
        // A plaintext message cannot become encrypted (the server refuses
        // `content` unless the message is `t: 'e2e'`); a plaintext edit goes
        // out only where unencrypted messages may.
        return plain_edit_block(ws, rid).map(|b| Err(edit_refusal(ws, rid, b)));
    }
    if let Err(b) = check_edit(ws, original, decrypted) {
        return Some(Err(edit_refusal(ws, &original.rid, b)));
    }
    // A copy from another room never decides how this room is written to.
    if original.rid != rid {
        return Some(Err(EditRefusal::Unavailable));
    }
    Some(match mode(ws, rid) {
        Mode::Encrypt(mgr) => encrypt_edit(&mgr, original, text, &is_group(ws)),
        // Not reached: `check_edit` refused every other mode of this room
        // above. Kept so that a change there fails closed, never plain.
        _ => Err(EditRefusal::Unavailable),
    })
}

/// An edit of `original` (an encrypted message as shown): re-encrypts
/// `{msg, attachments, files, file}` of the original decrypted payload with
/// the current key (never quote attachments added locally, never `text`).
/// Refused when the stored payload cannot be decrypted: its file keys are
/// never dropped.
pub fn encrypt_edit(
    mgr: &E2eManager,
    original: &Message,
    text: &str,
    is_group: &dyn Fn(&str) -> bool,
) -> Result<OutgoingEncrypted, EditRefusal> {
    let raw = super::shown::raw_view(original);
    let payload = match mgr.decrypt_message(&raw) {
        DecryptResult::Decrypted(d) => Some(d.message.clone()),
        _ => None,
    };
    if payload.is_none() && original.content.is_some() {
        return Err(EditRefusal::Unreadable);
    }
    mgr.encrypt_edit(&original.rid, text, payload.as_ref(), is_group)
        .map_err(EditRefusal::Encrypt)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::models::{Room, RoomType, Setting, Subscription};

    use super::*;
    use crate::workspace::Change;

    /// Mode, the server's word and whether the workspace is live, of a reply
    /// from a notification: readable text only into a room that both say is
    /// not encrypted, whatever was agreed.
    #[test]
    fn a_reply_from_a_notification_goes_only_into_a_plain_room() {
        use PlainNext::{Go, ReadRoom};
        let word = |encrypted| RoomSaid {
            encrypted,
            asked: Moment::now(),
        };
        let mut agreed = ws(Some((false, false)), RoomIs::Encrypted);
        assert!(agreed.agree_to_readable("r", Why::ServerOff));
        assert!(matches!(mode(&agreed, "r"), Mode::Plain));
        let on = Some((true, true));
        // (workspace, live, not live, server: plain, server: encrypted)
        let rows = [
            (ws(on, RoomIs::Plain), Some(Go), Some(ReadRoom), Some(Go)),
            (ws(None, RoomIs::Plain), Some(Go), Some(ReadRoom), Some(Go)),
            (ws(on, RoomIs::Encrypted), None, None, None),
            (ws(on, RoomIs::SubWithKey), None, None, None),
            (
                ws(on, RoomIs::SubOnly),
                Some(ReadRoom),
                Some(ReadRoom),
                None,
            ),
            // Without encryption on the server such a room counts as plain
            // elsewhere; here it is not known.
            (
                ws(Some((false, false)), RoomIs::SubOnly),
                Some(ReadRoom),
                Some(ReadRoom),
                None,
            ),
            (ws(on, RoomIs::Absent), Some(ReadRoom), Some(ReadRoom), None),
            (agreed, None, None, None),
        ];
        for (n, (w, live, saved, plain)) in rows.into_iter().enumerate() {
            let next = |said, live| reply_next(&mut w.clone(), "r", said, live);
            assert_eq!(next(None, true), live, "row {n}, live");
            assert_eq!(next(None, false), saved, "row {n}, saved");
            for live in [true, false] {
                assert_eq!(next(Some(word(false)), live), plain, "row {n}, plain");
                assert_eq!(next(Some(word(true)), live), None, "row {n}, encrypted");
            }
        }
    }

    /// A word on a room lets a text leave for a few seconds by both clocks.
    #[test]
    fn a_word_on_a_room_ages() {
        let room = |encrypted| Room {
            encrypted: Some(encrypted),
            ..Default::default()
        };
        let now = Moment::now();
        assert!(RoomSaid::of(&room(false), now).lets_text_leave());
        assert!(!RoomSaid::of(&room(true), now).lets_text_leave());
        // The device slept: only the wall clock went on.
        let frozen = Moment {
            wall: now.wall - REPLY_FOR,
            ..now
        };
        assert!(!RoomSaid::of(&room(false), frozen).lets_text_leave());
        let long_ago = Moment {
            awake: now.awake - REPLY_FOR,
            ..now
        };
        assert!(!RoomSaid::of(&room(false), long_ago).lets_text_leave());
    }

    #[derive(Clone, Copy, Debug)]
    enum RoomIs {
        Plain,
        Encrypted,
        /// Only a subscription, without a room key.
        SubOnly,
        /// Only a subscription holding a room key.
        SubWithKey,
        /// Not in the workspace at all.
        Absent,
    }

    /// The E2E settings as loaded: `None` when `settings.public` failed.
    fn ws(settings: Option<(bool, bool)>, room: RoomIs) -> Workspace {
        let mut w = Workspace::new();
        if let Some((enabled, allow)) = settings {
            for (id, v) in [
                ("E2E_Enable", enabled),
                ("E2E_Allow_Unencrypted_Messages", allow),
            ] {
                w.apply_setting(
                    Change::Updated,
                    Setting {
                        id: id.into(),
                        value: serde_json::json!(v),
                        ..Default::default()
                    },
                );
            }
        }
        let (room_object, e2e_key) = match room {
            RoomIs::Plain => (Some(false), None),
            RoomIs::Encrypted => (Some(true), None),
            RoomIs::SubOnly => (None, None),
            RoomIs::SubWithKey => (None, Some("key".to_owned())),
            RoomIs::Absent => return w,
        };
        if let Some(encrypted) = room_object {
            w.apply_room(
                Change::Inserted,
                Room {
                    id: "r".into(),
                    t: RoomType::Private,
                    encrypted: Some(encrypted),
                    ..Default::default()
                },
            );
        }
        w.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "r".into(),
                t: RoomType::Private,
                e2e_key,
                ..Default::default()
            },
        );
        w
    }

    fn new(text: &str) -> Message {
        Message {
            id: "n".into(),
            rid: "r".into(),
            msg: text.into(),
            ..Default::default()
        }
    }

    /// What this device knows of the room's key.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Key {
        /// No manager runs.
        NoManager,
        Loading,
        /// The account's keys are locked.
        Locked,
        /// The account's keys are there, the room's is another member's to give.
        Waiting,
        Ready,
    }

    fn set_key(w: &mut Workspace, mgr: &E2eManager, key: Key) {
        w.set_e2e((key != Key::NoManager).then(|| mgr.clone()));
        mgr.set_account_state(match key {
            Key::NoManager | Key::Loading => AccountE2eState::LoadingKeys,
            Key::Locked => AccountE2eState::EnterPassword { failed: false },
            Key::Waiting | Key::Ready => AccountE2eState::Ready,
        });
        let mut rooms = crate::e2e::write(&mgr.inner.summaries);
        let room = rooms.get_mut("r").unwrap();
        // What `can_encrypt` reads.
        room.encrypted = key == Key::Ready;
        room.state = if room.encrypted {
            RoomE2eState::Ready
        } else {
            RoomE2eState::WaitingKeys
        };
    }

    #[derive(Debug, PartialEq)]
    enum Goes {
        Plain,
        Encrypted,
        /// Readable, with the hint.
        Hinted,
        No(Blocked),
    }

    fn goes(w: &Workspace) -> Goes {
        match mode(w, "r") {
            Mode::Plain => Goes::Plain,
            Mode::Encrypt(_) => Goes::Encrypted,
            Mode::Unencrypted => Goes::Hinted,
            Mode::Blocked => Goes::No(blocked(w, "r")),
        }
    }

    /// Every combination of the server's settings, the room as it is said to
    /// be now, whether it was seen encrypted, what was agreed to, and the key:
    /// what a text does, and with it a command, the edit of a plaintext
    /// message, a file, and a text that has no encrypted form.
    #[tokio::test]
    async fn mode_decision_table() {
        use Blocked::{Ask, NoKey, RoomUnknown, SettingsUnknown};
        use Goes::*;
        let mgr = ready_manager().await;
        let keys = [
            Key::NoManager,
            Key::Loading,
            Key::Locked,
            Key::Waiting,
            Key::Ready,
        ];
        let settings = [
            None,
            Some((false, false)),
            Some((false, true)),
            Some((true, false)),
            Some((true, true)),
        ];
        let rooms = [
            RoomIs::Plain,
            RoomIs::Encrypted,
            RoomIs::SubOnly,
            RoomIs::SubWithKey,
            RoomIs::Absent,
        ];
        let agreed = [
            None,
            Some(Why::RoomOff),
            Some(Why::ServerOff),
            Some(Why::NoKey),
        ];
        let mut asked = 0;
        for set in settings {
            for room in rooms {
                for seen in [false, true] {
                    for yes in agreed {
                        for key in keys {
                            let mut w = ws(set, room);
                            set_key(&mut w, &mgr, key);
                            if seen {
                                w.encryption_memory_mut().note("r");
                            }
                            if let Some(why) = yes {
                                w.encryption_memory_mut().answer("r", why);
                            }
                            // An answer and a held key both mean it was seen.
                            let seen = seen || yes.is_some();
                            let ask = |why| yes != Some(why);
                            let encrypted = matches!(room, RoomIs::Encrypted | RoomIs::SubWithKey);
                            let on = matches!(set, Some((true, _)));
                            let want = match room {
                                RoomIs::Plain if !seen => Plain,
                                RoomIs::Absent if !seen => Plain,
                                RoomIs::Absent => No(RoomUnknown),
                                RoomIs::Plain if ask(Why::RoomOff) => No(Ask(Why::RoomOff)),
                                RoomIs::Plain => Plain,
                                _ if set.is_none() => No(SettingsUnknown),
                                RoomIs::SubOnly if !seen && !on => Plain,
                                RoomIs::SubOnly => No(RoomUnknown),
                                _ if !on && ask(Why::ServerOff) => No(Ask(Why::ServerOff)),
                                _ if !on => Plain,
                                _ if key == Key::Ready => Encrypted,
                                _ if set == Some((true, true))
                                    && matches!(key, Key::Locked | Key::Waiting) =>
                                {
                                    if ask(Why::NoKey) {
                                        No(Ask(Why::NoKey))
                                    } else {
                                        Hinted
                                    }
                                }
                                _ => No(NoKey),
                            };
                            let case = format!("{set:?} {room:?} {seen} {yes:?} {key:?}");
                            assert_eq!(goes(&w), want, "{case}");
                            asked += usize::from(matches!(want, No(Ask(_))));
                            // Only where a text goes out readable.
                            let runs = matches!(want, Plain | Hinted);
                            assert_eq!(slash_commands_blocked(&w, "r"), !runs, "{case}");
                            assert_eq!(
                                takes_readable_text(&w, "r"),
                                want == Plain && matches!(room, RoomIs::Plain | RoomIs::Encrypted),
                                "{case}"
                            );
                            let edit = plain_edit_block(&w, "r");
                            assert_eq!(edit.is_none(), matches!(want, Plain | Hinted), "{case}");
                            assert_eq!(
                                edit == Some(EditBlock::PlaintextRefused),
                                want == Encrypted,
                                "{case}"
                            );
                            match (upload_mode(&w, "r"), &want) {
                                (UploadMode::Plain, Plain) => {
                                    assert!(!file_goes_readable(&w, "r"), "{case}");
                                }
                                (UploadMode::Readable, Hinted) => {
                                    assert!(encrypted && file_goes_readable(&w, "r"), "{case}");
                                }
                                (UploadMode::Encrypt(_), Encrypted) => {}
                                (UploadMode::Refused(UploadRefusal::Blocked(b)), No(why)) => {
                                    assert_eq!(b, *why, "{case}");
                                }
                                (got, _) => panic!("{case}: {got:?}"),
                            }
                        }
                    }
                }
            }
        }
        assert!(asked > 100, "the table asks somewhere: {asked}");
    }

    fn set(w: &mut Workspace, id: &str, v: bool) {
        w.apply_setting(
            Change::Updated,
            Setting {
                id: id.into(),
                value: serde_json::json!(v),
                ..Default::default()
            },
        );
    }

    fn room_is(w: &mut Workspace, encrypted: bool) {
        w.apply_room(
            Change::Updated,
            Room {
                id: "r".into(),
                t: RoomType::Private,
                encrypted: Some(encrypted),
                ..Default::default()
            },
        );
    }

    fn sub_of(rid: &str) -> Subscription {
        Subscription {
            rid: rid.into(),
            t: RoomType::Private,
            ..Default::default()
        }
    }

    /// What the server leaves behind when a room's encryption goes off says
    /// that it was on, however the room reaches the client.
    #[test]
    fn a_sign_of_encryption_is_enough_to_ask() {
        use rocketchat::models::OldRoomKey;
        let off = || Room {
            id: "r".into(),
            encrypted: Some(false),
            ..Default::default()
        };
        let key = || Some(vec![OldRoomKey::default()]);
        // A key of the person's own, not a sign that a member can leave.
        let own = ["a key", "old keys"];
        let encrypted = Message {
            t: Some("e2e".into()),
            ..new("sealed")
        };
        let mut too_large = new("");
        too_large.bounded.encrypted_too_large = true;
        let signs: Vec<(&str, bool, Room, Subscription)> = vec![
            ("nothing", false, off(), sub_of("r")),
            (
                "no old keys, a readable message",
                false,
                Room {
                    last_message: Some(Box::new(new("hi"))),
                    ..off()
                },
                Subscription {
                    old_room_keys: Some(Vec::new()),
                    ..sub_of("r")
                },
            ),
            (
                "the room's key id",
                true,
                Room {
                    e2e_key_id: Some("k".into()),
                    ..off()
                },
                sub_of("r"),
            ),
            (
                "the last message",
                true,
                Room {
                    last_message: Some(Box::new(encrypted)),
                    ..off()
                },
                sub_of("r"),
            ),
            (
                "a last message too large to be read",
                true,
                Room {
                    last_message: Some(Box::new(too_large)),
                    ..off()
                },
                sub_of("r"),
            ),
            (
                "a key",
                true,
                off(),
                Subscription {
                    e2e_key: Some("k".into()),
                    ..sub_of("r")
                },
            ),
            (
                "an offered key",
                true,
                off(),
                Subscription {
                    e2e_suggested_key: Some("k".into()),
                    ..sub_of("r")
                },
            ),
            (
                "old keys",
                true,
                off(),
                Subscription {
                    old_room_keys: key(),
                    ..sub_of("r")
                },
            ),
            (
                "offered old keys",
                true,
                off(),
                Subscription {
                    suggested_old_room_keys: key(),
                    ..sub_of("r")
                },
            ),
        ];
        let kinds = [
            (RoomType::Private, true),
            (RoomType::Direct, true),
            (RoomType::Channel, false),
            (RoomType::Livechat, false),
        ];
        let ways = ["realtime", "the subscription later", "load", "the cache"];
        for (what, found, room, sub) in signs {
            for (way, (kind, encrypts)) in
                ways.iter().flat_map(|w| kinds.iter().map(move |k| (w, k)))
            {
                let certain = own.contains(&what);
                let sign = found && (*encrypts || certain);
                let what = format!("{what}, {way}, {kind:?}");
                let mut w = ws(Some((true, false)), RoomIs::Absent);
                let (mut r, mut s) = (room.clone(), sub.clone());
                (r.t, s.t) = (*kind, *kind);
                let way = *way;
                match way {
                    "realtime" => {
                        w.apply_subscription(Change::Inserted, s);
                        w.apply_room(Change::Inserted, r);
                    }
                    "the subscription later" => {
                        w.apply_room(Change::Inserted, r);
                        w.apply_subscription(Change::Inserted, s);
                    }
                    "load" => w.apply_initial(crate::sync::InitialData {
                        rooms: vec![r],
                        subscriptions: vec![s],
                        settings: Some(vec![Setting {
                            id: "E2E_Enable".into(),
                            value: true.into(),
                            ..Default::default()
                        }]),
                        ..Default::default()
                    }),
                    _ => {
                        w.apply_cached(crate::cache::CachedState {
                            rooms: vec![r],
                            subscriptions: vec![s],
                            ..Default::default()
                        });
                        set(&mut w, "E2E_Enable", true);
                    }
                }
                let want = if sign {
                    Goes::No(Blocked::Ask(Why::RoomOff))
                } else {
                    Goes::Plain
                };
                assert_eq!(goes(&w), want, "{what}");
                let memory = w.encryption_memory();
                assert_eq!(memory.rooms().contains("r"), certain, "{what}");
                let on_disk = |w: &Workspace| crate::cache::drafts::room_plaintext_on_disk(w, "r");
                assert_eq!(on_disk(&w), Some(!sign), "{what}");
                if sign {
                    assert!(w.agree_to_readable("r", Why::RoomOff));
                    assert_eq!(goes(&w), Goes::Plain, "{what}: once");
                    assert_eq!(on_disk(&w), Some(!certain), "{what}: after the yes");
                }
            }
        }
    }

    /// The server searches no room that is encrypted, whatever the settings
    /// and the answers, nor one with the open question whether it was, nor one
    /// of which it is not known.
    #[test]
    fn an_encrypted_room_is_not_searched() {
        for settings in [
            None,
            Some((true, false)),
            Some((true, true)),
            Some((false, false)),
        ] {
            // Nothing is encrypted on a server that says so.
            let unknown = (settings.is_none_or(|s| s.0)).then_some(SearchBlock::Unknown);
            for (room, want) in [
                (RoomIs::Plain, None),
                (RoomIs::Encrypted, Some(SearchBlock::Encrypted)),
                (RoomIs::SubOnly, unknown),
                (RoomIs::SubWithKey, Some(SearchBlock::Encrypted)),
                (RoomIs::Absent, None),
            ] {
                let w = ws(settings, room);
                assert_eq!(search_block(&w, "r"), want, "{settings:?} {room:?}");
            }
        }
        // Encryption is off on the server, and the person writes readable.
        let mut w = ws(Some((false, false)), RoomIs::Encrypted);
        assert!(w.agree_to_readable("r", Why::ServerOff));
        assert_eq!(goes(&w), Goes::Plain);
        assert_eq!(search_block(&w, "r"), Some(SearchBlock::Encrypted));
        // Switched off: asked first, searched after the yes.
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
        assert_eq!(search_block(&w, "r"), Some(SearchBlock::Asks));
        assert!(w.agree_to_readable("r", Why::RoomOff));
        assert_eq!(search_block(&w, "r"), None);
        room_is(&mut w, true);
        assert_eq!(search_block(&w, "r"), Some(SearchBlock::Encrypted));
        // It is known at last.
        let mut w = ws(Some((true, false)), RoomIs::SubOnly);
        assert_eq!(room_search_block(&w, "r"), Some(SearchBlock::Unknown));
        room_is(&mut w, false);
        assert_eq!(room_search_block(&w, "r"), None);
    }

    /// What was saved does not say that a room is readable now.
    #[test]
    fn a_saved_room_is_searched_once_the_server_confirmed_it() {
        let mut w = Workspace::new();
        let room = Room {
            id: "r".into(),
            ..Default::default()
        };
        assert!(w.apply_cached(crate::cache::CachedState {
            rooms: vec![room.clone()],
            subscriptions: vec![sub_of("r")],
            ..Default::default()
        }));
        assert_eq!(search_block(&w, "r"), None);
        assert_eq!(room_search_block(&w, "r"), Some(SearchBlock::Unknown));
        w.apply_initial(crate::sync::InitialData {
            rooms: vec![room],
            subscriptions: vec![sub_of("r")],
            ..Default::default()
        });
        assert_eq!(room_search_block(&w, "r"), None);
    }

    /// Without a key for good is also where the keys failed to load, or the
    /// room's handshake did.
    #[tokio::test]
    async fn failed_keys_are_asked_about() {
        let mgr = ready_manager().await;
        let failed = |account: bool| {
            let mut w = ws(Some((true, true)), RoomIs::Encrypted);
            set_key(&mut w, &mgr, Key::Loading);
            assert_eq!(goes(&w), Goes::No(Blocked::NoKey));
            if account {
                mgr.set_account_state(AccountE2eState::Error("offline".into()));
            } else {
                mgr.set_account_state(AccountE2eState::Ready);
                let mut rooms = crate::e2e::write(&mgr.inner.summaries);
                rooms.get_mut("r").unwrap().state = RoomE2eState::Error("bad".into());
            }
            w
        };
        for account in [true, false] {
            let w = failed(account);
            assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::NoKey)), "{account}");
        }
    }

    /// Rooms the person is not in fill no memory; one is remembered from the
    /// moment they are.
    #[test]
    fn only_rooms_of_the_person_are_remembered() {
        let mut w = ws(Some((true, false)), RoomIs::Absent);
        let room = |id: &str| Room {
            id: id.into(),
            t: RoomType::Private,
            encrypted: Some(true),
            ..Default::default()
        };
        for i in 0..100 {
            w.apply_room(Change::Inserted, room(&format!("x{i}")));
        }
        w.apply_room(Change::Inserted, room("r"));
        assert!(w.encryption_memory().rooms().is_empty());
        w.apply_subscription(Change::Inserted, sub_of("r"));
        assert_eq!(w.encryption_memory().rooms().len(), 1);
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
    }

    /// While it cannot be said which rooms were encrypted, one that is not
    /// asks; an encrypted one goes on encrypting.
    #[test]
    fn an_unread_memory_asks_until_it_is_read() {
        let mut w = ws(Some((true, false)), RoomIs::Plain);
        assert_eq!(goes(&w), Goes::Plain);
        w.restore_encryption_memory("me", None);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
        w.restore_encryption_memory("me", Some(Default::default()));
        assert_eq!(goes(&w), Goes::Plain, "it holds no such room");
        w.restore_encryption_memory("me", None);
        assert!(w.agree_to_readable("r", Why::RoomOff));
        assert_eq!(goes(&w), Goes::Plain);
        w.restore_encryption_memory("me", Some(Default::default()));
        assert_eq!(goes(&w), Goes::Plain, "answered meanwhile");
        room_is(&mut w, true);
        assert_eq!(goes(&w), Goes::No(Blocked::NoKey));
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
    }

    /// The server accepted the encryption: nothing readable goes out unasked
    /// before the room itself says so, also after an earlier yes.
    #[test]
    fn an_accepted_encryption_counts_at_once() {
        let mut w = ws(Some((true, false)), RoomIs::Plain);
        w.switched_room_on("r");
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
        assert!(w.agree_to_readable("r", Why::RoomOff));
        w.switched_room_on("r");
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
        room_is(&mut w, true);
        assert_eq!(goes(&w), Goes::No(Blocked::NoKey));
    }

    /// Where nothing was ever encrypted nobody is asked and nothing is kept.
    #[test]
    fn a_server_without_encryption_never_asks() {
        for settings in [None, Some((false, false)), Some((true, true))] {
            let mut w = ws(settings, RoomIs::Plain);
            for on in [true, false, true, false] {
                set(&mut w, "E2E_Enable", on);
                assert_eq!(goes(&w), Goes::Plain);
            }
            assert!(w.encryption_memory().rooms().is_empty());
            assert!(w.encryption_memory().changes().is_empty());
        }
    }

    /// Each switch-off is asked about once; an answer covers its own room and
    /// its own reason, and is gone once the encryption was back.
    #[tokio::test]
    async fn each_switch_off_asks_once() {
        let ask = |why| Goes::No(Blocked::Ask(why));
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        // Not the open question: nothing is agreed to.
        for why in Why::ALL {
            assert!(!w.agree_to_readable("r", why));
        }
        for _ in 0..2 {
            room_is(&mut w, false);
            assert_eq!(goes(&w), ask(Why::RoomOff));
            assert!(!w.agree_to_readable("r", Why::ServerOff));
            assert!(!w.agree_to_readable("other", Why::RoomOff));
            assert!(w.agree_to_readable("r", Why::RoomOff));
            assert_eq!(goes(&w), Goes::Plain);
            // Said again, moved by the server's settings: still answered.
            room_is(&mut w, false);
            set(&mut w, "E2E_Enable", false);
            set(&mut w, "E2E_Enable", true);
            assert_eq!(goes(&w), Goes::Plain);
            room_is(&mut w, true);
            assert_eq!(goes(&w), Goes::No(Blocked::NoKey));
        }
        for _ in 0..2 {
            set(&mut w, "E2E_Enable", false);
            assert_eq!(goes(&w), ask(Why::ServerOff));
            assert!(w.agree_to_readable("r", Why::ServerOff));
            assert_eq!(goes(&w), Goes::Plain);
            // The room itself is another switch-off.
            room_is(&mut w, false);
            assert_eq!(goes(&w), ask(Why::RoomOff));
            room_is(&mut w, true);
            assert_eq!(goes(&w), Goes::Plain);
            set(&mut w, "E2E_Enable", true);
        }
        // The key: asked again once it was here and is gone.
        let mgr = ready_manager().await;
        set(&mut w, "E2E_Allow_Unencrypted_Messages", true);
        for _ in 0..2 {
            set_key(&mut w, &mgr, Key::Loading);
            assert_eq!(goes(&w), Goes::No(Blocked::NoKey), "it may come yet");
            set_key(&mut w, &mgr, Key::Waiting);
            assert_eq!(goes(&w), ask(Why::NoKey));
            assert!(w.agree_to_readable("r", Why::NoKey));
            w.note_room_keys();
            assert_eq!(goes(&w), Goes::Hinted);
            set_key(&mut w, &mgr, Key::Ready);
            w.note_room_keys();
            assert_eq!(goes(&w), Goes::Encrypted);
        }
        // The person's own switch-off is not asked about.
        w.switched_room_off("r");
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::Plain);
    }

    /// Leaving, being removed and coming back erase nothing.
    #[test]
    fn a_room_added_again_still_asks() {
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        let sub = Subscription {
            rid: "r".into(),
            t: RoomType::Private,
            ..Default::default()
        };
        w.apply_subscription(Change::Removed, sub.clone());
        assert!(w.room("r").is_none());
        assert_eq!(goes(&w), Goes::No(Blocked::RoomUnknown));
        // Its subscription alone, on a server that says encryption is off.
        w.apply_subscription(Change::Inserted, sub);
        set(&mut w, "E2E_Enable", false);
        assert_eq!(goes(&w), Goes::No(Blocked::RoomUnknown));
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
        // A subscription that held a key is enough to remember.
        let mut w = ws(Some((true, false)), RoomIs::SubWithKey);
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
    }

    /// What was saved is there after a restart, before the server says
    /// anything; a saved state of the rooms takes no answer back.
    #[test]
    fn an_open_question_survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::e2e::memory::Store::new(dir.path());
        let sid = crate::ServerId("s".into());
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        room_is(&mut w, false);
        store
            .save(&sid, "me", &w.take_encryption_changes())
            .unwrap();
        let cached = crate::cache::CachedState {
            rooms: vec![Room {
                id: "r".into(),
                encrypted: Some(true),
                ..Default::default()
            }],
            subscriptions: vec![sub_of("r")],
            ..Default::default()
        };
        let start = |off: bool| {
            let mut w = Workspace::new();
            w.restore_encryption_memory("me", store.load(&sid, "me").ok());
            if off {
                room_is(&mut w, false);
            }
            w
        };
        assert_eq!(goes(&start(false)), Goes::No(Blocked::RoomUnknown));
        let mut w = start(true);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
        assert!(w.agree_to_readable("r", Why::RoomOff));
        store
            .save(&sid, "me", &w.take_encryption_changes())
            .unwrap();
        assert_eq!(goes(&start(true)), Goes::Plain);
        let mut w = Workspace::new();
        w.restore_encryption_memory("me", store.load(&sid, "me").ok());
        w.apply_cached(cached.clone());
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::Plain);
        // The rooms of the version before: from its saved state.
        let mut w = Workspace::new();
        w.apply_cached(cached.clone());
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
    }

    /// The server said the room is encrypted before the saved answers were
    /// read: they are older.
    #[test]
    fn what_the_server_said_counts_over_a_saved_answer() {
        let mut before = Workspace::new();
        for why in Why::ALL {
            before.encryption_memory_mut().answer("r", why);
        }
        let saved = crate::e2e::memory::Saved {
            answers: before.encryption_memory().answers().clone(),
            ..Default::default()
        };
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        w.restore_encryption_memory("me", Some(saved));
        assert!(w.encryption_memory().answered("r", Why::NoKey));
        room_is(&mut w, false);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::RoomOff)));
        room_is(&mut w, true);
        set(&mut w, "E2E_Enable", false);
        assert_eq!(goes(&w), Goes::No(Blocked::Ask(Why::ServerOff)));
    }

    /// The refusals without a manager, in the desktop's order of checks.
    #[test]
    fn refusals_without_keys_are_kinds() {
        use RoomIs::*;
        let blocked_of = |settings, room| blocked(&ws(settings, room), "r");
        assert_eq!(blocked_of(None, Encrypted), Blocked::SettingsUnknown);
        assert_eq!(blocked_of(None, SubOnly), Blocked::SettingsUnknown);
        assert_eq!(
            blocked_of(Some((true, false)), SubOnly),
            Blocked::RoomUnknown
        );
        assert_eq!(blocked_of(Some((true, false)), Encrypted), Blocked::NoKey);
        let send = |settings, room| prepare_send(&ws(settings, room), &new("secret"));
        assert!(send(None, Plain).is_none());
        for (settings, room, want) in [
            // Allowed unencrypted, and the key may still come.
            (Some((true, true)), Encrypted, Blocked::NoKey),
            (
                Some((false, false)),
                Encrypted,
                Blocked::Ask(Why::ServerOff),
            ),
            (None, Encrypted, Blocked::SettingsUnknown),
            (Some((true, false)), SubOnly, Blocked::RoomUnknown),
            (Some((true, false)), Encrypted, Blocked::NoKey),
        ] {
            assert!(
                matches!(send(settings, room), Some(Err(SendRefusal::Blocked(b))) if b == want),
                "{settings:?} {room:?}"
            );
        }
        let e2e = Message {
            id: "m".into(),
            rid: "r".into(),
            t: Some("e2e".into()),
            content: Some(serde_json::json!({"algorithm": "rc.v2.aes-sha2"})),
            ..Default::default()
        };
        let plain = Message {
            id: "p".into(),
            rid: "r".into(),
            msg: "hello".into(),
            ..Default::default()
        };
        let edit = |w: &Workspace, m: &Message, decrypted| prepare_edit(w, "r", m, "x", decrypted);
        let w = ws(None, Encrypted);
        assert!(matches!(
            edit(&w, &plain, false),
            Some(Err(EditRefusal::Blocked(Blocked::SettingsUnknown)))
        ));
        let w = ws(Some((true, false)), Encrypted);
        assert!(matches!(
            edit(&w, &plain, false),
            Some(Err(EditRefusal::Blocked(Blocked::NoKey)))
        ));
        assert!(matches!(
            edit(&w, &e2e, false),
            Some(Err(EditRefusal::Unreadable))
        ));
        assert!(matches!(
            edit(&w, &e2e, true),
            Some(Err(EditRefusal::Unavailable))
        ));
        let mut cut = plain.clone();
        cut.bounded.text_cut = Some(1);
        let mut cut_e2e = e2e.clone();
        cut_e2e.bounded = cut.bounded.clone();
        assert!(too_long_to_edit(&cut) && !too_long_to_edit(&plain));
        assert!(matches!(
            edit(&w, &cut_e2e, true),
            Some(Err(EditRefusal::Bound(_)))
        ));
        // Agreed to: a plaintext message stays plaintext.
        let mut w = ws(Some((false, true)), Encrypted);
        assert!(matches!(
            edit(&w, &plain, false),
            Some(Err(EditRefusal::Blocked(Blocked::Ask(Why::ServerOff))))
        ));
        assert!(w.agree_to_readable("r", Why::ServerOff));
        assert!(edit(&w, &plain, false).is_none());
        assert!(is_encrypted_message(&e2e) && !is_encrypted_message(&plain));
        let envelope_only = Message {
            t: None,
            ..e2e.clone()
        };
        assert!(is_encrypted_message(&envelope_only));
    }

    /// A local HTTP server answering every request with `body` (JSON).
    async fn stub_server(body: String) -> rocketchat::ServerUrl {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap()
    }

    /// A ready manager (cached key matching the server's) holding a room
    /// key for each of the encrypted groups `r` and `other`.
    async fn ready_manager() -> E2eManager {
        use crate::secrets::SecretStore;
        use rocketchat::e2e::{RoomKey, UserPublicKey};
        let path = format!(
            "{}/../rocketchat/tests/fixtures/e2e/keychain_pwdv2web.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let kc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let body = serde_json::json!({"public_key": kc["public_key"], "private_key": kc["persisted"],
            "success": true});
        let server = stub_server(body.to_string()).await;
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let store = std::sync::Arc::new(crate::secrets::MemoryStore::new());
        let sid = crate::ServerId("s-outgoing".into());
        store
            .set(
                &crate::e2e::private_key_secret(&sid, "me"),
                kc["private_key"].as_str().unwrap(),
            )
            .unwrap();
        let mgr = E2eManager::new(
            rocketchat::RestClient::new(server, &tls).unwrap(),
            store,
            &sid,
            "me",
            E2eSettings {
                enabled: true,
                ..Default::default()
            },
            crate::e2e::E2eConfig {
                auto_distribution: false,
                ..Default::default()
            },
        );
        mgr.start().await.unwrap();
        let public = UserPublicKey::from_jwk_str(kc["public_key"].as_str().unwrap()).unwrap();
        for rid in ["r", "other"] {
            let key = RoomKey::generate();
            mgr.update_room(&Room {
                id: rid.into(),
                t: RoomType::Private,
                encrypted: Some(true),
                e2e_key_id: Some(key.kid.clone()),
                ..Default::default()
            })
            .await;
            mgr.update_subscription(&Subscription {
                id: format!("sub-{rid}"),
                rid: rid.into(),
                t: RoomType::Private,
                e2e_key: Some(key.wrap_for(&public).unwrap()),
                ..Default::default()
            })
            .await;
            assert!(mgr.can_encrypt(rid));
        }
        mgr
    }

    /// Whether a file that went as it is may be confirmed: not once the room
    /// encrypts files, asks first or would need a warning, unless the person
    /// agreed to this file. Their yes outlives a stopped manager, but no key
    /// that came and no setting that changed.
    #[tokio::test]
    async fn a_plain_file_is_confirmed_by_the_room_of_that_moment() {
        let mgr = ready_manager().await;
        let told = |w: &Workspace, readable, server| {
            confirms_plain(w, "r", &upload_mode(w, "r"), readable, server)
        };
        let confirms = |w: &Workspace, readable| told(w, readable, None);
        let files = |w: &mut Workspace, encrypted: bool| {
            w.apply_setting(
                Change::Updated,
                Setting {
                    id: "E2E_Enable_Encrypt_Files".into(),
                    value: serde_json::json!(encrypted),
                    ..Default::default()
                },
            );
        };
        let w = ws(Some((true, true)), RoomIs::Plain);
        assert!(confirms(&w, false) && confirms(&w, true));
        // The server says that it is encrypted by now, or that it is not.
        for readable in [false, true] {
            assert!(!told(&w, readable, Some(true)));
            assert!(told(&w, readable, Some(false)));
        }
        for allow in [false, true] {
            for key in [Key::NoManager, Key::Locked, Key::Waiting, Key::Ready] {
                let mut w = ws(Some((true, allow)), RoomIs::Encrypted);
                set_key(&mut w, &mgr, key);
                files(&mut w, true);
                assert!(!confirms(&w, false), "{allow} {key:?}");
                assert!(!confirms(&w, true), "{allow} {key:?}");
                assert!(!told(&w, true, Some(false)), "{allow} {key:?}");
            }
        }
        // The room was encrypted and is not now: the question first.
        let mut w = ws(Some((true, true)), RoomIs::Plain);
        w.encryption_memory_mut().note("r");
        assert!(!confirms(&w, false) && !confirms(&w, true));
        w.encryption_memory_mut().answer("r", Why::RoomOff);
        assert!(confirms(&w, false));
        // The server does not encrypt files: this file needs its own yes.
        for (key, yes) in [
            (Key::Ready, true),
            (Key::NoManager, true),
            (Key::Loading, true),
            (Key::Locked, false),
        ] {
            let mut w = ws(Some((true, true)), RoomIs::Encrypted);
            set_key(&mut w, &mgr, key);
            files(&mut w, false);
            assert!(!confirms(&w, false), "{key:?}");
            assert_eq!(confirms(&w, true), yes, "{key:?}");
            assert_eq!(told(&w, true, Some(true)), yes, "{key:?}");
            assert!(!told(&w, false, Some(false)), "{key:?}");
        }
        // The yes to a missing key.
        for (key, yes) in [
            (Key::Waiting, true),
            (Key::NoManager, true),
            (Key::Ready, false),
        ] {
            let mut w = ws(Some((true, true)), RoomIs::Encrypted);
            set_key(&mut w, &mgr, key);
            files(&mut w, true);
            w.encryption_memory_mut().answer("r", Why::NoKey);
            assert!(!confirms(&w, false), "{key:?}");
            assert_eq!(confirms(&w, true), yes, "{key:?}");
        }
        // The decision is of one moment: that the file goes readable needs
        // the yes also when the manager has changed since the mode was read.
        // Seen red with `mode` read again for it.
        for key in [Key::Loading, Key::Locked, Key::Waiting] {
            let mut w = ws(Some((true, true)), RoomIs::Encrypted);
            set_key(&mut w, &mgr, Key::Ready);
            files(&mut w, false);
            let taken = upload_mode(&w, "r");
            set_key(&mut w, &mgr, key);
            assert!(!confirms_plain(&w, "r", &taken, false, None), "{key:?}");
            assert!(confirms_plain(&w, "r", &taken, true, None), "{key:?}");
        }
    }

    const LEAVES: PlainStep = PlainStep::Leaves;
    const CONFIRM: PlainStep = PlainStep::Confirm;

    /// The question of a file nobody agreed to send readable, while no session
    /// keeps the rooms current.
    fn unseen(
        w: &mut Workspace,
        rid: &str,
        step: PlainStep,
        said: Option<RoomSaid>,
    ) -> Option<PlainNext> {
        let mode = upload_mode(w, rid);
        plain_next(w, rid, &mode, false, step, said, false)
    }

    fn said(encrypted: bool) -> Option<RoomSaid> {
        Some(RoomSaid {
            encrypted,
            asked: Moment::now(),
        })
    }

    /// What the server said of a room lets its next files leave for 10 s from
    /// the start of the request, whoever asked, and refuses them; another room
    /// and a confirm read anew. Seen red without the kept word, with 12 s, with
    /// a confirm that takes it, and with one word for every room.
    #[tokio::test(start_paused = true)]
    async fn the_servers_word_serves_the_next_files_for_ten_seconds() {
        const GO: Option<PlainNext> = Some(PlainNext::Go);
        const READ: Option<PlainNext> = Some(PlainNext::ReadRoom);
        let secs = Duration::from_secs;
        for first in [LEAVES, CONFIRM] {
            let mut w = ws(Some((true, true)), RoomIs::Plain);
            assert_eq!(unseen(&mut w, "r", first, None), READ);
            // Its answer takes 4 s.
            let word = said(false);
            tokio::time::advance(secs(4)).await;
            assert_eq!(unseen(&mut w, "r", first, word), GO);
            assert_eq!(unseen(&mut w, "r", LEAVES, None), GO);
            assert_eq!(unseen(&mut w, "r", CONFIRM, None), READ);
            assert_eq!(unseen(&mut w, "other", LEAVES, None), READ);
            tokio::time::advance(secs(5)).await;
            assert_eq!(unseen(&mut w, "r", LEAVES, None), GO, "at 9 s");
            assert_eq!(unseen(&mut w, "r", CONFIRM, None), READ);
            tokio::time::advance(secs(2)).await;
            assert_eq!(unseen(&mut w, "r", LEAVES, None), READ, "at 11 s");
        }
        let mut w = ws(Some((true, true)), RoomIs::Plain);
        let older = said(false);
        tokio::time::advance(secs(1)).await;
        assert_eq!(unseen(&mut w, "r", CONFIRM, said(true)), None);
        assert_eq!(unseen(&mut w, "r", LEAVES, None), None, "kept");
        assert_eq!(unseen(&mut w, "r", LEAVES, older), None, "the newer word");
        assert_eq!(unseen(&mut w, "r", LEAVES, None), None, "it stays");
        // A live session goes by what it knows.
        let mode = upload_mode(&w, "r");
        let live = plain_next(&mut w, "r", &mode, false, LEAVES, None, true);
        assert_eq!(live, GO);
    }

    /// The kept word ends by either clock: 10 s after the start of its request,
    /// also where one of them stood still since, and with a wall clock that is
    /// before that start. Seen red with each clock alone.
    #[tokio::test(start_paused = true)]
    async fn the_servers_word_ends_by_both_clocks() {
        let start = Moment::now();
        let secs = Duration::from_secs;
        let later = |awake, wall| Moment {
            awake: start.awake + secs(awake),
            wall: start.wall + secs(wall),
        };
        for (awake, wall, holds) in [
            (0, 0, true),
            (9, 9, true),
            (9, 0, true),
            (0, 9, true),
            (0, 10, false),
            (10, 0, false),
            (1, 3600, false),
            (3600, 1, false),
        ] {
            let now = later(awake, wall);
            assert_eq!(start.within(SAID_FOR, now), holds, "{awake} {wall}");
        }
        let set_back = Moment {
            wall: start.wall - secs(1),
            ..start
        };
        assert!(!start.within(SAID_FOR, set_back));
        // The question goes by it: a device that slept an hour, and one whose
        // wall clock was set back by one.
        let hour = secs(3600);
        for wall in [start.wall - hour, start.wall + hour] {
            let mut w = ws(Some((true, true)), RoomIs::Plain);
            let word = RoomSaid {
                encrypted: false,
                asked: Moment { wall, ..start },
            };
            assert_eq!(unseen(&mut w, "r", LEAVES, Some(word)), Some(PlainNext::Go));
            let next = unseen(&mut w, "r", LEAVES, None);
            assert_eq!(next, Some(PlainNext::ReadRoom));
        }
    }

    /// A word that arrives after one asked for later goes by the stricter of
    /// the two, for a confirm too, long after and in the next session; the
    /// later one stays kept. Seen red with either word alone, and with a later
    /// word dropped after its 10 s or at a new session.
    #[tokio::test(start_paused = true)]
    async fn an_older_word_allows_nothing_and_still_refuses() {
        const GO: Option<PlainNext> = Some(PlainNext::Go);
        let cases = [LEAVES, CONFIRM].map(|s| [(s, true), (s, false)]);
        for (step, encrypted) in cases.into_iter().flatten() {
            for (held, next_session) in [(1, false), (30, false), (1, true)] {
                let case = format!("{step:?} {encrypted} {held} {next_session}");
                let mut w = ws(Some((true, true)), RoomIs::Plain);
                let older = said(!encrypted);
                tokio::time::advance(Duration::from_secs(1)).await;
                let end = if encrypted { None } else { GO };
                assert_eq!(unseen(&mut w, "r", CONFIRM, said(encrypted)), end);
                tokio::time::advance(Duration::from_secs(held)).await;
                if next_session {
                    w.session_ready();
                }
                assert_eq!(unseen(&mut w, "r", step, older), None, "{case}");
                if (held, next_session) == (1, false) {
                    assert_eq!(unseen(&mut w, "r", LEAVES, None), end, "{case}: kept");
                }
                assert_eq!(
                    unseen(&mut w, "other", step, older),
                    if encrypted { GO } else { None }
                );
                // A confirm needs a word read for it, whatever is kept.
                let read = Some(PlainNext::ReadRoom);
                assert_eq!(unseen(&mut w, "r", CONFIRM, None), read, "{case}");
            }
        }
    }

    /// A live workspace that no longer knows the room asks the server. Seen red
    /// without that.
    #[test]
    fn an_unknown_room_is_read_on_a_live_connection_too() {
        for (room, next) in [
            (RoomIs::Plain, PlainNext::Go),
            (RoomIs::Absent, PlainNext::ReadRoom),
        ] {
            let mut w = ws(Some((true, true)), room);
            for step in [LEAVES, CONFIRM] {
                let mode = upload_mode(&w, "r");
                let live = plain_next(&mut w, "r", &mode, false, step, None, true);
                assert_eq!(live, Some(next), "{step:?}");
            }
        }
    }

    /// Nothing the server was asked before a new session lets a file leave in
    /// it, whether the answer came before or after.
    #[tokio::test(start_paused = true)]
    async fn the_servers_word_goes_with_its_session() {
        let mut w = ws(Some((true, true)), RoomIs::Plain);
        let word = said(false);
        assert_eq!(unseen(&mut w, "r", LEAVES, word), Some(PlainNext::Go));
        assert_eq!(unseen(&mut w, "r", LEAVES, None), Some(PlainNext::Go));
        tokio::time::advance(Duration::from_secs(1)).await;
        w.session_ready();
        let read = Some(PlainNext::ReadRoom);
        assert_eq!(unseen(&mut w, "r", LEAVES, None), read);
        assert_eq!(unseen(&mut w, "r", LEAVES, word), Some(PlainNext::Go));
        assert_eq!(unseen(&mut w, "r", LEAVES, None), read);
    }

    /// A file nobody lets go without the server's word asks [`ask_plain`] here:
    /// the end, when each read came and when each question (ms), and the word
    /// the last question had. `limits`: the times the server names before it
    /// answers. `end`: what the questions from that moment (ms) on are told.
    #[allow(clippy::type_complexity)]
    async fn asking(
        limits: impl Fn(usize) -> Option<Option<u64>>,
        end: Option<(u128, Result<(), &'static str>)>,
    ) -> (
        rocketchat::Result<()>,
        Vec<u128>,
        Vec<u128>,
        Option<RoomSaid>,
    ) {
        use std::cell::{Cell, RefCell};
        let start = Instant::now();
        let (reads, asks) = (RefCell::new(vec![]), RefCell::new(vec![]));
        let word = Cell::new(None);
        let ask = |said: Option<RoomSaid>| {
            let now = start.elapsed().as_millis();
            asks.borrow_mut().push(now);
            word.set(said);
            std::future::ready(match end {
                Some((at, Ok(()))) if now >= at => Ok(None),
                Some((at, Err(why))) if now >= at => Err(rocketchat::Error::Timeout(why)),
                _ => Ok(said.is_none().then_some(())),
            })
        };
        let read = |()| {
            let n = reads.borrow().len();
            reads.borrow_mut().push(start.elapsed().as_millis());
            std::future::ready(match limits(n) {
                Some(ms) => Err(rocketchat::Error::RateLimited {
                    retry_after: ms.map(Duration::from_millis),
                    message: None,
                }),
                None => Ok(Room {
                    encrypted: Some(true),
                    ..Default::default()
                }),
            })
        };
        let r = ask_plain(ask, read).await;
        (r, reads.into_inner(), asks.into_inner(), word.get())
    }

    /// A read the server limits waits as long as that says, 10 s without a
    /// number, at most 60 s at once and 120 s in all, and then fails as it is;
    /// another failure waits for nothing.
    #[tokio::test(start_paused = true)]
    async fn a_limited_read_waits_within_its_limits() {
        // What the server names before it answers; when each read came (ms).
        for (named, reads) in [
            (vec![], vec![0]),
            (vec![Some(4_000)], vec![0, 4_000]),
            (vec![None, None], vec![0, 10_000, 20_000]),
            (vec![Some(300_000)], vec![0, 60_000]),
            // A time that is over by this clock.
            (vec![Some(0); 3], vec![0, 100, 300, 700]),
        ] {
            let start = Moment::now();
            let (end, times, _, word) = asking(|n| named.get(n).copied(), None).await;
            assert!(end.is_ok());
            assert_eq!(times, reads, "{named:?}");
            let word = word.unwrap();
            assert!(word.encrypted);
            let last = Duration::from_millis(u64::try_from(*reads.last().unwrap()).unwrap());
            let asked = word.asked.awake;
            assert_eq!(asked, start.awake + last, "{named:?}: of the last request");
        }
        for (ms, reads) in [
            (Some(50_000), 4),
            (Some(300_000), 3),
            (None, 13),
            (Some(0), 19),
        ] {
            let start = Instant::now();
            let (end, times, ..) = asking(|_| Some(ms), None).await;
            assert!(matches!(end, Err(rocketchat::Error::RateLimited { .. })));
            let n = times.len();
            assert_eq!((n, start.elapsed().as_secs()), (reads, 120), "{ms:?}");
        }
        let start = Instant::now();
        let end = ask_plain(
            |_| std::future::ready(Ok::<_, rocketchat::Error>(Some(()))),
            |()| std::future::ready(Err(rocketchat::Error::Timeout("test"))),
        )
        .await;
        assert!(matches!(end, Err(rocketchat::Error::Timeout(_))));
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    /// An answer that took an hour (the device slept) is read again, and fails
    /// the question once that has gone on for 120 s. Seen red with an answer
    /// that is taken at any age.
    #[tokio::test(start_paused = true)]
    async fn an_outdated_answer_is_read_again() {
        for slow in [0, 1, 3, usize::MAX] {
            let (reads, words) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
            let end = ask_plain(
                |said: Option<RoomSaid>| {
                    words.set(words.get() + usize::from(said.is_some()));
                    std::future::ready(Ok::<_, rocketchat::Error>(said.is_none().then_some(())))
                },
                |()| {
                    let n = reads.replace(reads.get() + 1);
                    async move {
                        if n < slow {
                            tokio::time::advance(Duration::from_secs(3600)).await;
                        }
                        Ok(Room::default())
                    }
                },
            )
            .await;
            if slow == usize::MAX {
                assert!(matches!(end, Err(rocketchat::Error::Timeout(_))));
                assert_eq!((words.get(), reads.get()), (0, 19));
            } else {
                assert!(end.is_ok());
                assert_eq!((words.get(), reads.get()), (1, slow + 1));
            }
        }
    }

    /// A question that waits for the server's limit is asked again at least
    /// every 2 s and right before each read, and ends by that answer without
    /// another read. Seen red with a wait that asks nobody.
    #[tokio::test(start_paused = true)]
    async fn a_waiting_question_is_asked_again() {
        for ms in [None, Some(0), Some(4_500), Some(300_000)] {
            let (_, reads, asks, _) = asking(|_| Some(ms), None).await;
            let gap = asks.windows(2).map(|w| w[1] - w[0]).max();
            assert!(gap <= Some(2_000), "{ms:?}: {asks:?}");
            assert!(reads.iter().all(|t| asks.contains(t)), "{ms:?}");
        }
        for (answer, at) in [(Ok(()), 3_000), (Err("no"), 3_000), (Ok(()), 60_000)] {
            let (end, reads, asks, _) = asking(|_| Some(Some(60_000)), Some((at, answer))).await;
            match answer {
                Ok(()) => assert!(end.is_ok()),
                Err(_) => assert!(matches!(end, Err(rocketchat::Error::Timeout("no")))),
            }
            assert_eq!(reads, [0], "{answer:?} at {at}");
            let last = *asks.last().unwrap();
            assert!((at..=at + 2_000).contains(&last), "{asks:?}");
        }
    }

    /// The upload modes as the web decides them, refusals as kinds: blocked
    /// rooms say why, files that may not go unencrypted are refused where
    /// this device does not encrypt them, and a ready key encrypts unless the
    /// server keeps files unencrypted.
    #[tokio::test]
    async fn upload_modes_are_kinds() {
        let set = |w: &mut Workspace, id: &str, v: bool| {
            w.apply_setting(
                Change::Updated,
                Setting {
                    id: id.into(),
                    value: serde_json::json!(v),
                    ..Default::default()
                },
            );
        };
        let refusal = |m: UploadMode| match m {
            UploadMode::Refused(r) => Some(r),
            _ => None,
        };
        assert!(matches!(
            upload_mode(&ws(Some((true, true)), RoomIs::Plain), "r"),
            UploadMode::Plain
        ));
        assert_eq!(
            refusal(upload_mode(&ws(None, RoomIs::Encrypted), "r")),
            Some(UploadRefusal::Blocked(Blocked::SettingsUnknown))
        );
        assert_eq!(
            refusal(upload_mode(
                &ws(Some((true, false)), RoomIs::Encrypted),
                "r"
            )),
            Some(UploadRefusal::Blocked(Blocked::NoKey))
        );
        // The key may still come.
        assert_eq!(
            refusal(upload_mode(&ws(Some((true, true)), RoomIs::Encrypted), "r")),
            Some(UploadRefusal::Blocked(Blocked::NoKey))
        );
        // E2E off on the server, files kept from going unencrypted.
        let mut w = ws(Some((false, false)), RoomIs::Encrypted);
        set(&mut w, "E2E_Enable_Encrypt_Files", false);
        assert_eq!(
            refusal(upload_mode(&w, "r")),
            Some(UploadRefusal::Blocked(Blocked::Ask(Why::ServerOff)))
        );
        assert!(w.agree_to_readable("r", Why::ServerOff));
        assert_eq!(
            refusal(upload_mode(&w, "r")),
            Some(UploadRefusal::FilesMustBeEncrypted)
        );
        let mgr = ready_manager().await;
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        w.set_e2e(Some(mgr));
        assert!(matches!(upload_mode(&w, "r"), UploadMode::Encrypt(_)));
        // A stricter mode decided by the caller wins.
        assert_eq!(
            refusal(upload_mode_with(&w, "r", Mode::Blocked)),
            Some(UploadRefusal::Blocked(Blocked::NoKey))
        );
        set(&mut w, "E2E_Enable_Encrypt_Files", false);
        assert_eq!(
            refusal(upload_mode(&w, "r")),
            Some(UploadRefusal::FilesMustBeEncrypted)
        );
        set(&mut w, "E2E_Allow_Unencrypted_Messages", true);
        assert!(matches!(upload_mode(&w, "r"), UploadMode::Readable));
        assert!(file_goes_readable(&w, "r"), "a warning and its own button");
    }

    /// The key an upload took serves only where nothing but a running
    /// manager is missing: not against the settings, the room or a newer key
    /// of the room, nor against a manager that has decided.
    #[tokio::test]
    async fn a_kept_key_serves_only_without_a_manager() {
        use AccountE2eState as A;
        let mgr = ready_manager().await;
        let key = mgr.upload_sealer("r").unwrap();
        let kid = key.key.kid.clone();
        let set = |w: &mut Workspace, id: &str, v: bool| {
            w.apply_setting(
                Change::Updated,
                Setting {
                    id: id.into(),
                    value: serde_json::json!(v),
                    ..Default::default()
                },
            );
        };
        let named = |w: &mut Workspace, room: serde_json::Value| {
            let mut v = serde_json::json!({"_id": "r", "t": "p", "encrypted": true});
            v.as_object_mut()
                .unwrap()
                .extend(room.as_object().unwrap().clone());
            w.apply_room(Change::Updated, serde_json::from_value(v).unwrap());
        };
        let serves = |w: &Workspace| kept_key_serves(w, "r", &key);

        // The settings and the room, without a manager.
        for allow in [false, true] {
            assert!(serves(&ws(Some((true, allow)), RoomIs::Encrypted)));
            assert!(serves(&ws(Some((true, allow)), RoomIs::SubWithKey)));
            assert!(!serves(&ws(Some((false, allow)), RoomIs::Encrypted)));
            for room in [RoomIs::Plain, RoomIs::SubOnly, RoomIs::Absent] {
                assert!(!serves(&ws(Some((true, allow)), room)), "{room:?}");
            }
            let mut w = ws(Some((true, allow)), RoomIs::Encrypted);
            set(&mut w, "E2E_Enable_Encrypt_Files", false);
            assert!(!serves(&w), "files go as they are");
        }
        assert!(!serves(&ws(None, RoomIs::Encrypted)), "settings unknown");

        // The room's key id.
        for (room, want) in [
            (serde_json::json!({"e2eKeyId": kid}), true),
            (serde_json::json!({"e2eKeyId": "another"}), false),
            (
                serde_json::json!({"e2eKeyId": "k".repeat(rocketchat::bound::MAX_KEY_ID + 1)}),
                false,
            ),
            (serde_json::json!({"encrypted": false}), false),
        ] {
            let mut w = ws(Some((true, false)), RoomIs::Encrypted);
            named(&mut w, room.clone());
            assert_eq!(serves(&w), want, "{room}");
        }

        // The manager's states; `r`'s own key counts once the account's do.
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        w.set_e2e(Some(mgr.clone()));
        for (state, want) in [
            (A::Disabled, true),
            (A::LoadingKeys, true),
            (A::DisabledReadOnly, false),
            (A::EnterPassword { failed: false }, false),
            (A::EnterPassword { failed: true }, false),
            (A::Error("x".into()), false),
        ] {
            mgr.set_account_state(state.clone());
            assert_eq!(serves(&w), want, "{state:?}");
        }
        for (room, want) in [
            (RoomE2eState::NotStarted, true),
            (RoomE2eState::Establishing, true),
            (RoomE2eState::CreatingKeys, false),
            (RoomE2eState::WaitingKeys, false),
            (RoomE2eState::KeysReceived, false),
            (RoomE2eState::Disabled, false),
            (RoomE2eState::Error("x".into()), false),
        ] {
            crate::e2e::write(&mgr.inner.summaries)
                .get_mut("r")
                .unwrap()
                .state = room.clone();
            for account in [A::Ready, A::SavePassword] {
                mgr.set_account_state(account);
                assert_eq!(serves(&w), want, "{room:?}");
            }
        }
    }

    /// The key of a confirm: the manager's current one; the held one only
    /// after a suspension and while a manager is missing; none under a key
    /// known to be old, in a room or on a server that no longer encrypts, or
    /// where the manager has decided.
    #[tokio::test]
    async fn the_confirm_takes_the_newest_key() {
        let mgr = ready_manager().await;
        let kid = mgr.upload_sealer("r").unwrap().key.kid;
        let of = |kid: &str| {
            let mut key = rocketchat::e2e::RoomKey::generate();
            key.kid = kid.into();
            UploadSealer { key }
        };
        let key = |w: &Workspace, held: &str, suspended| {
            confirm_key(w, "r", of(held), suspended).map(|k| k.key.kid.clone())
        };
        let named = |w: &mut Workspace, kid: &str| {
            let room =
                serde_json::json!({"_id": "r", "t": "p", "encrypted": true, "e2eKeyId": kid});
            w.apply_room(Change::Updated, serde_json::from_value(room).unwrap());
        };
        for suspended in [false, true] {
            // The manager gives the current key.
            let mut w = ws(Some((true, false)), RoomIs::Encrypted);
            w.set_e2e(Some(mgr.clone()));
            assert_eq!(key(&w, "held", suspended), Some(kid.clone()));
            named(&mut w, &kid);
            assert_eq!(key(&w, "held", suspended), Some(kid.clone()));
            // It has not heard of a reset yet.
            named(&mut w, "newer");
            assert_eq!(key(&w, "held", suspended), None);
            for (settings, room) in [
                (Some((false, false)), RoomIs::Encrypted),
                (Some((true, true)), RoomIs::Plain),
                (Some((true, true)), RoomIs::Absent),
                (None, RoomIs::Encrypted),
            ] {
                let mut w = ws(settings, room);
                w.set_e2e(Some(mgr.clone()));
                assert_eq!(key(&w, "held", suspended), None, "{room:?}");
            }
        }
        // No manager.
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        named(&mut w, "held");
        assert_eq!(key(&w, "held", false), None);
        assert_eq!(key(&w, "held", true), Some("held".into()));
        assert_eq!(key(&w, "older", true), None);
        // One that loads, then one that found the keys locked.
        w.set_e2e(Some(mgr.clone()));
        for (state, want) in [
            (AccountE2eState::LoadingKeys, true),
            (AccountE2eState::EnterPassword { failed: false }, false),
        ] {
            mgr.set_account_state(state);
            assert_eq!(key(&w, "held", true).is_some(), want);
        }
    }

    /// This device reset the room's key and the room's change is still on its
    /// way: the new key is not taken for an old one.
    #[tokio::test]
    async fn an_own_reset_the_workspace_has_not_heard_of_gives_the_new_key() {
        let mgr = ready_manager().await;
        let old = mgr.upload_sealer("r").unwrap().key.kid;
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        let room = serde_json::json!({"_id": "r", "t": "p", "encrypted": true, "e2eKeyId": old});
        w.apply_room(Change::Updated, serde_json::from_value(room).unwrap());
        w.set_e2e(Some(mgr.clone()));
        let held = mgr.upload_sealer("r").unwrap();
        mgr.reset_room_key("r").await.unwrap();
        let new = mgr.upload_sealer("r").unwrap().key.kid;
        assert_ne!(new, old);
        assert_eq!(
            confirm_key(&w, "r", held, false).map(|k| k.key.kid.clone()),
            Some(new)
        );
    }

    /// Only the manager's own current key passes for newer than the one the
    /// workspace names: a key held since before that one does not.
    #[tokio::test]
    async fn a_held_key_older_than_the_rooms_is_known_to_be_old() {
        let mgr = ready_manager().await;
        let held = mgr.upload_sealer("r").unwrap();
        mgr.reset_room_key("r").await.unwrap();
        let named = mgr.upload_sealer("r").unwrap().key.kid;
        mgr.reset_room_key("r").await.unwrap();
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        let room = serde_json::json!({"_id": "r", "t": "p", "encrypted": true, "e2eKeyId": named});
        w.apply_room(Change::Updated, serde_json::from_value(room).unwrap());
        w.set_e2e(Some(mgr.clone()));
        assert!(newer_key_known(&w, "r", &held));
        assert!(!newer_key_known(&w, "r", &mgr.upload_sealer("r").unwrap()));
    }

    /// A message accepted or sent once while its room encrypted never gets a
    /// plaintext form, whatever takes the encryption away; its seal lasts as
    /// long as the message is pending or scheduled.
    #[tokio::test]
    async fn a_sealed_message_has_no_plaintext_form() {
        let mgr = ready_manager().await;
        let set = |w: &mut Workspace, id: &str, v: bool| {
            let value = serde_json::json!(v);
            let id = id.into();
            let setting = Setting {
                id,
                value,
                ..Default::default()
            };
            w.apply_setting(Change::Updated, setting);
        };
        let room = |w: &mut Workspace, encrypted: bool| {
            let room = Room {
                id: "r".into(),
                t: RoomType::Private,
                encrypted: Some(encrypted),
                ..Default::default()
            };
            w.apply_room(Change::Updated, room);
        };
        let encrypting = || {
            let mut w = ws(Some((true, true)), RoomIs::Encrypted);
            w.set_e2e(Some(mgr.clone()));
            w
        };
        let refusal = |w: &Workspace, m: &Message| match prepare_send(w, m) {
            None => "plain",
            Some(Ok(_)) => "encrypted",
            Some(Err(SendRefusal::EncryptionOff)) => "off",
            Some(Err(SendRefusal::Blocked(Blocked::NoKey))) => "no key",
            Some(Err(_)) => "other",
        };
        let m = new("secret");
        let plain = Message {
            id: "p".into(),
            ..new("readable")
        };
        for how in ["accepted", "sent", "scheduled"] {
            let mut w = encrypting();
            match how {
                "accepted" => w.add_pending(m.clone()),
                "sent" => {
                    room(&mut w, false);
                    w.add_pending(m.clone());
                    assert!(!w.is_sealed("n"), "accepted by a plain room");
                    room(&mut w, true);
                    w.mark_pending_sending("r", None, "n");
                }
                _ => w.schedule_message(m.clone(), 1),
            }
            assert_eq!(refusal(&w, &m), "encrypted", "{how}");
            assert!(!held_by_seal(&w, &m));
            // The key went; the server allows plaintext.
            w.set_e2e(None);
            assert_eq!(refusal(&w, &m), "no key", "{how}");
            assert_eq!(held_for(&w, &m), WaitFor::Room(Blocked::NoKey));
            assert_eq!(refusal(&w, &plain), "no key");
            // Off on the server, off in the room: an agreement is for the
            // others, never for this one.
            set(&mut w, "E2E_Enable", false);
            assert_eq!(refusal(&w, &m), "other", "{how}");
            assert!(w.agree_to_readable("r", Why::ServerOff));
            assert_eq!(refusal(&w, &m), "off", "{how}");
            set(&mut w, "E2E_Enable", true);
            room(&mut w, false);
            let ask = WaitFor::Room(Blocked::Ask(Why::RoomOff));
            assert_eq!(held_for(&w, &m), ask);
            assert!(!held_by_seal(&w, &m));
            assert!(w.agree_to_readable("r", Why::RoomOff));
            assert_eq!(refusal(&w, &m), "off", "{how}");
            assert!(held_by_seal(&w, &m) && !held_by_seal(&w, &plain));
            assert_eq!(held_for(&w, &m), WaitFor::Encryption);
            assert_eq!(refusal(&w, &plain), "plain");
        }
        // Due, sent now, back as failed: the seal stays.
        let mut w = encrypting();
        w.schedule_message(m.clone(), 1);
        room(&mut w, false);
        assert!(w.agree_to_readable("r", Why::RoomOff));
        for back in [false, true] {
            if back {
                w.return_failed_scheduled(m.clone(), "refused");
                assert!(w.pending_messages("r").is_empty() && w.is_sealed("n"));
                // The server names its id: the entry is still there.
                w.apply_message(m.clone());
                assert!(w.is_sealed("n"));
                assert!(w.take_scheduled_now("n", 1).is_some());
            } else {
                assert_eq!(w.take_due_scheduled(1, true).send.len(), 1);
            }
            assert!(w.is_sealed("n"));
            w.add_pending(m.clone());
            assert_eq!(refusal(&w, &m), "off");
        }
        // Gone with the message.
        w.discard_pending("r", None, "n");
        assert!(!w.is_sealed("n"));
        let mut w = encrypting();
        w.add_pending(m.clone());
        w.apply_message(m.clone());
        assert!(!w.is_sealed("n"));
        w.schedule_message(m, 1);
        w.remove_scheduled("n");
        assert!(!w.is_sealed("n"));
    }

    /// A new text of a scheduled message is written when it is saved: what the
    /// room asks then stays, and is never weakened by a later edit.
    #[tokio::test]
    async fn a_new_text_of_a_scheduled_message_is_sealed_as_its_room_is() {
        let mgr = ready_manager().await;
        let room = |w: &mut Workspace, encrypted: bool| {
            let room = Room {
                id: "r".into(),
                t: RoomType::Private,
                encrypted: Some(encrypted),
                ..Default::default()
            };
            w.apply_room(Change::Updated, room);
        };
        for (allowed, key, sealed) in [
            (true, true, true),
            (false, true, true),
            (false, false, true),
            (true, false, false),
        ] {
            let at = format!("{allowed} {key}");
            let mut w = ws(Some((true, allowed)), RoomIs::Encrypted);
            room(&mut w, false);
            w.schedule_message(new("plain"), 1);
            room(&mut w, true);
            if key {
                w.set_e2e(Some(mgr.clone()));
            }
            assert!(!w.set_scheduled_text("n", "plain"), "the same text");
            assert!(!w.is_sealed("n") && !w.asks_before_plain("n"), "{at}");
            assert!(w.set_scheduled_text("n", "secret"));
            assert_eq!(w.is_sealed("n"), sealed, "{at}");
            assert_eq!(w.asks_before_plain("n"), !sealed, "{at}");
            room(&mut w, false);
            assert!(w.agree_to_readable("r", Why::RoomOff));
            let m = w.scheduled().get("n").unwrap().message.clone();
            assert!(w.set_scheduled_text("n", "other"));
            assert_eq!(w.is_sealed("n"), sealed, "{at}");
            assert!(held_by_seal(&w, &m), "{at}");
            match message_mode(&w, &m) {
                Mode::Blocked => assert!(sealed, "{at}"),
                Mode::Unencrypted => assert!(!sealed, "{at}"),
                mode => panic!("{at}: {mode:?}"),
            }
        }
        // The room is not known: it may be a plain one.
        let mut w = ws(Some((true, false)), RoomIs::SubOnly);
        w.schedule_message(new("plain"), 1);
        assert!(w.set_scheduled_text("n", "text"));
        assert!(w.asks_before_plain("n"));
    }

    /// A scheduled text that was edited under the open question goes with the
    /// yes to that question, and with no other.
    #[test]
    fn one_yes_covers_a_text_edited_under_the_question() {
        let room = |w: &mut Workspace, id: &str, encrypted: bool| {
            let room = Room {
                id: id.into(),
                t: RoomType::Private,
                encrypted: Some(encrypted),
                ..Default::default()
            };
            w.apply_room(Change::Updated, room);
        };
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        room(&mut w, "r", false);
        w.schedule_message(new("plain"), 1);
        assert!(w.set_scheduled_text("n", "under the question"));
        assert!(w.asks_before_plain("n"), "not written to disk");
        assert!(!w.agree_to_readable("r", Why::ServerOff));
        assert!(w.asks_before_plain("n"));
        assert!(w.agree_to_readable("r", Why::RoomOff));
        assert!(!w.asks_before_plain("n"));
        let m = w.scheduled().get("n").unwrap().message.clone();
        assert!(matches!(message_mode(&w, &m), Mode::Plain));

        // The question of another reason, or of another room.
        room(&mut w, "r", true);
        room(&mut w, "r", false);
        assert!(w.set_scheduled_text("n", "again"));
        room(&mut w, "r", true);
        w.apply_setting(
            Change::Updated,
            Setting {
                id: "E2E_Enable".into(),
                value: serde_json::json!(false),
                ..Default::default()
            },
        );
        assert!(w.agree_to_readable("r", Why::ServerOff));
        assert!(w.asks_before_plain("n"), "asked for another reason");

        // The yes of one room is none for the text of another.
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        w.apply_subscription(Change::Inserted, sub_of("q"));
        room(&mut w, "q", true);
        room(&mut w, "q", false);
        room(&mut w, "r", false);
        w.schedule_message(new("plain"), 1);
        assert!(w.set_scheduled_text("n", "in the first room"));
        assert!(w.agree_to_readable("q", Why::RoomOff));
        assert!(w.waits_for_answer("n"));
    }

    /// A text written without a key after the yes is not covered by a later
    /// question's yes when it is edited under it.
    #[tokio::test]
    async fn an_edit_under_the_question_weakens_no_seal() {
        let mgr = ready_manager().await;
        let mut w = ws(Some((true, true)), RoomIs::Encrypted);
        set_key(&mut w, &mgr, Key::Locked);
        assert!(w.agree_to_readable("r", Why::NoKey));
        w.schedule_message(new("written without a key"), 1);
        assert!(w.asks_before_plain("n"));
        room_is(&mut w, false);
        assert!(w.set_scheduled_text("n", "edited under the question"));
        assert!(w.agree_to_readable("r", Why::RoomOff));
        assert!(w.asks_before_plain("n"));
    }

    /// The settings of a full load and of a delta end the answers given while
    /// encryption was off on the server.
    #[test]
    fn a_load_that_brings_encryption_back_ends_the_answers() {
        for full in [true, false] {
            let mut w = ws(Some((false, false)), RoomIs::Encrypted);
            assert!(w.agree_to_readable("r", Why::ServerOff));
            let on: Vec<Setting> = [
                ("E2E_Enable", true),
                ("E2E_Allow_Unencrypted_Messages", false),
            ]
            .map(|(id, v)| Setting {
                id: id.into(),
                value: serde_json::json!(v),
                ..Default::default()
            })
            .into();
            if full {
                w.apply_initial(crate::sync::InitialData {
                    settings: Some(on),
                    // After what realtime said.
                    started_at: Some(std::time::Instant::now()),
                    ..Default::default()
                });
            } else {
                w.apply_delta(crate::sync::DeltaData {
                    settings: Some(on),
                    started_at: Some(std::time::Instant::now()),
                    ..Default::default()
                });
            }
            assert!(settings(&w).enabled, "{full}");
            let left = w.encryption_memory().answers();
            assert!(left.values().all(|a| !a.given(Why::ServerOff)), "{full}");
        }
    }

    /// With the keys ready: sends and edits are encrypted, a text too large
    /// for the gate is told before, and an edit refuses what it cannot keep.
    #[tokio::test]
    async fn sends_and_edits_with_the_keys() {
        let mgr = ready_manager().await;
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        w.set_e2e(Some(mgr.clone()));
        assert!(mode(&w, "r").manager().is_some());
        let out = match prepare_send(&w, &new("secret word")) {
            Some(Ok(out)) => out,
            other => panic!("not encrypted: {}", other.is_some()),
        };
        assert!(!out.content.to_string().contains("secret"));
        let long = "a".repeat(800_000);
        assert!(too_large(&w, "r", &long));
        assert!(!too_large(&w, "r", "short"));
        assert!(!too_large(
            &ws(Some((false, false)), RoomIs::Encrypted),
            "r",
            &long
        ));
        assert!(matches!(
            prepare_send(&w, &new(&long)),
            Some(Err(SendRefusal::Encrypt(E2eManagerError::TooLarge)))
        ));
        let sent = Message {
            id: "e".into(),
            rid: "r".into(),
            t: Some("e2e".into()),
            content: Some(out.content.clone()),
            ..Default::default()
        };
        let edited = match prepare_edit(&w, "r", &sent, "edited", true) {
            Some(Ok(e)) => e,
            other => panic!("not encrypted: {}", other.is_some()),
        };
        assert_ne!(edited.content, out.content);
        assert!(matches!(
            prepare_edit(&w, "r", &sent, &long, true),
            Some(Err(EditRefusal::Encrypt(E2eManagerError::TooLarge)))
        ));
        // Shown decrypted but the stored envelope does not decrypt.
        let broken = Message {
            content: Some(
                serde_json::json!({"algorithm": "rc.v2.aes-sha2", "kid": "k",
                "iv": "AAAA", "ciphertext": "AAAA"}),
            ),
            id: "b".into(),
            ..sent.clone()
        };
        assert!(matches!(
            prepare_edit(&w, "r", &broken, "x", true),
            Some(Err(EditRefusal::Unreadable))
        ));
        // Another room's copy, though that room is encrypted with a key too.
        w.apply_room(
            Change::Inserted,
            Room {
                id: "other".into(),
                t: RoomType::Private,
                encrypted: Some(true),
                ..Default::default()
            },
        );
        assert!(mode(&w, "other").manager().is_some());
        assert!(matches!(
            prepare_edit(&w, "other", &sent, "x", true),
            Some(Err(EditRefusal::Unavailable))
        ));
        // A plaintext message in a room that must stay encrypted.
        let plain = Message {
            id: "p".into(),
            rid: "r".into(),
            msg: "old".into(),
            ..Default::default()
        };
        assert!(matches!(
            prepare_edit(&w, "r", &plain, "x", false),
            Some(Err(EditRefusal::PlaintextRefused))
        ));
    }
}
