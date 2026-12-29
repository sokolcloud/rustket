package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ArchiveAction
import io.github.sokolcloud.rustket.ffi.Attachment
import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.DiscussionDraft
import io.github.sokolcloud.rustket.ffi.DiscussionRow
import io.github.sokolcloud.rustket.ffi.ParentRoom
import io.github.sokolcloud.rustket.ffi.EmojiRef
import io.github.sokolcloud.rustket.ffi.EncryptionBlock
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.JoinOffer
import io.github.sokolcloud.rustket.ffi.MentionRef
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.PhoneAlert
import io.github.sokolcloud.rustket.ffi.ReactionStub
import io.github.sokolcloud.rustket.ffi.RichText
import io.github.sokolcloud.rustket.ffi.RoomActions
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.RoomEncryption
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.RoomKeyState
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomNotifications
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.RoomSettings
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.SendEncryption
import io.github.sokolcloud.rustket.ffi.SettingLocks
import io.github.sokolcloud.rustket.ffi.TextBlock
import io.github.sokolcloud.rustket.ffi.TextSpan
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import io.github.sokolcloud.rustket.ffi.ThreadSummary
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.ffi.UnencryptedReason
import io.github.sokolcloud.rustket.ffi.UnsentMark
import io.github.sokolcloud.rustket.ffi.UploadAvailability
import io.github.sokolcloud.rustket.ffi.VideoCallCard
import io.github.sokolcloud.rustket.ffi.VideoCallOffer
import java.util.concurrent.atomic.AtomicLong

/** A composer whose clock leaps ahead at every look: each press of its button counts ([ButtonRules]). */
fun restedComposer(): Composer {
    val now = AtomicLong()
    return Composer { now.addAndGet(ButtonRules.REST_MS) }
}

fun span(
    text: String,
    bold: Boolean = false,
    italic: Boolean = false,
    strike: Boolean = false,
    code: Boolean = false,
    spoiler: Boolean = false,
    link: String? = null,
    mention: MentionRef? = null,
    emoji: EmojiRef? = null,
    timestampMs: Long? = null,
    namesHost: Boolean = false,
) = TextSpan(text, bold, italic, strike, code, spoiler, link, mention, emoji, timestampMs, namesHost)

fun block(kind: BlockKind = BlockKind.Paragraph, depth: Int = 0, vararg spans: TextSpan) =
    TextBlock(kind, depth.toUByte(), spans.toList())

fun rich(vararg blocks: TextBlock) = MessageBody.Rich(RichText(blocks.toList()), false)

fun cutRich(vararg blocks: TextBlock) = MessageBody.Rich(RichText(blocks.toList()), true)

fun plain(text: String) = rich(block(BlockKind.Paragraph, 0, span(text)))

fun author(id: String, name: String = id, me: Boolean = false, avatar: String? = "https://chat.example.com/avatar/$id") =
    Author(id, id, name, avatar, me)

fun message(
    id: String,
    ts: Long,
    by: String = "bob",
    me: Boolean = false,
    body: MessageBody = plain("text $id"),
    delivery: Delivery = Delivery.Sent,
    revision: ULong = 1u,
    author: Author = author(by, me = me),
    attachments: List<Attachment> = emptyList(),
    moreAttachments: UInt = 0u,
    partHidden: Boolean = false,
    reactions: List<ReactionStub> = emptyList(),
    moreReactions: UInt = 0u,
    ephemeral: Boolean = false,
    thread: ThreadSummary? = null,
    tmid: String? = null,
    inThread: String? = null,
    call: VideoCallCard? = null,
    maybeSent: Boolean = false,
    threadUnsent: UnsentMark? = null,
) = MessageRow(
    id = id,
    revision = revision,
    tsMs = ts,
    author = author,
    body = body,
    edited = false,
    thread = thread,
    tmid = tmid,
    inThread = inThread,
    attachments = attachments,
    moreAttachments = moreAttachments,
    partHidden = partHidden,
    reactions = reactions,
    moreReactions = moreReactions,
    delivery = delivery,
    ephemeral = ephemeral,
    call = call,
    maybeSent = maybeSent,
    threadUnsent = threadUnsent,
)

fun header(
    send: SendAvailability = SendAvailability.Allowed,
    unreadThreads: List<String> = emptyList(),
    threadsUnread: Indicator? = null,
    threads: Boolean = true,
    upload: UploadAvailability = UploadAvailability.ALLOWED,
    uploadMaxBytes: ULong? = null,
    join: JoinOffer? = null,
    canReact: Boolean = true,
    detailsDigest: ULong = 0u,
    videoCall: VideoCallOffer? = null,
    kind: RoomKind = RoomKind.Channel,
) = RoomHeader(
    "room", kind, "https://chat.example.com/avatar/room/R", null, send, canReact, null, threads, threadsUnread, unreadThreads,
    upload, uploadMaxBytes, join, detailsDigest, RoomEncryption(false, RoomKeyState.OFF, null, SendEncryption.OFF),
    videoCall = videoCall,
)

/** Every way the composer may be blocked or allowed, one value of each. */
val allSendAvailability: List<SendAvailability> = listOf(
    SendAvailability.Allowed,
    SendAvailability.EncryptionRequired(EncryptionBlock.UNAVAILABLE),
    SendAvailability.AskUnencrypted(UnencryptedReason.ROOM_OFF, keyLocked = false),
    SendAvailability.NotJoined,
    SendAvailability.Archived,
    SendAvailability.Muted,
    SendAvailability.ReadOnly,
    SendAvailability.YouBlocked,
    SendAvailability.BlockedByPartner,
)

fun timeline(
    vararg rows: MessageRow,
    epoch: ULong = 1u,
    more: Boolean = false,
    loading: Boolean = false,
    error: ErrorInfo? = null,
    divider: String? = null,
    send: SendAvailability = SendAvailability.Allowed,
    reading: RoomReading = RoomReading.NOT_WAITING,
    firstUnread: String? = null,
    loaded: Boolean = !loading,
    thread: ThreadInfo? = null,
    unreadThreads: List<String> = emptyList(),
    saved: Boolean = false,
    viewing: ULong = 1u,
    from: Long? = null,
) = TimelineSnapshot("R", epoch, 1u, header(send, unreadThreads), rows.toList(), more, loading, loaded, error, divider, null, reading, firstUnread, thread, saved, viewing, from)

/** A room's actions: favourite, hide and leave offered, the administration's actions not unless asked. */
fun roomActions(
    favorite: Boolean = true,
    hide: Boolean = true,
    leave: Boolean = true,
    invite: Boolean = false,
    inviteLink: Boolean = false,
    edit: Boolean = false,
    archive: ArchiveAction = ArchiveAction.NOT_OFFERED,
    delete: Boolean = false,
) = RoomActions(favorite, hide, leave, invite, inviteLink, edit, archive, delete)

fun roomDetails(
    name: String = "room",
    kind: RoomKind = RoomKind.Channel,
    roomName: String = name,
    topic: String? = null,
    announcement: String? = null,
    description: String? = null,
    memberCount: ULong? = 3u,
    readOnly: Boolean = false,
    archived: Boolean = false,
    encrypted: Boolean = false,
    broadcast: Boolean = false,
    joined: Boolean = true,
    favorite: Boolean = false,
    dmUsername: String? = null,
    actions: RoomActions = roomActions(),
    notifications: RoomNotifications? = null,
    discussions: Boolean = false,
    startDiscussion: Boolean = false,
    teamChannels: Boolean = false,
    parent: ParentRoom? = null,
) = RoomDetails(
    "R", name, roomName, kind, "https://chat.example.com/avatar/room/R", topic, announcement, description, memberCount,
    readOnly, archived, encrypted, broadcast, joined, favorite, dmUsername, notifications,
    actions = actions,
    discussions = discussions,
    startDiscussion = startDiscussion,
    teamChannels = teamChannels,
    parent = parent,
)

/** What the form of a new discussion in room "R" starts with. */
fun discussionDraft(name: String = "", encrypted: Boolean = false, firstMessage: Boolean = !encrypted) =
    DiscussionDraft(ParentRoom("R", "general"), name, encrypted, firstMessage)

fun discussionRow(rid: String, name: String = "name $rid", messages: ULong = 1u, lastMs: Long? = 1_000, joined: Boolean = true) =
    DiscussionRow(rid, name, messages, lastMs, joined)

/** A room's notification settings: a room without any of its own, the account's "All messages" for phones. */
fun roomNotifications(
    on: Boolean = true,
    phones: PhoneAlert? = PhoneAlert.DEFAULT,
    default: PhoneAlert? = PhoneAlert.ALL,
    muteGroupMentions: Boolean = false,
    showCounter: Boolean = true,
    showMentions: Boolean = true,
) = RoomNotifications(on, phones, default, muteGroupMentions, showCounter, showMentions)

fun settingLocks(
    name: Boolean = false,
    topic: Boolean = false,
    announcement: Boolean = false,
    description: Boolean = false,
    private: Boolean = false,
    readOnly: Boolean = false,
    reactWhenReadOnly: Boolean = false,
    hideSystemMessages: Boolean = false,
) = SettingLocks(name, topic, announcement, description, private, readOnly, reactWhenReadOnly, hideSystemMessages)

fun roomSettings(
    name: String = "general",
    topic: String = "",
    announcement: String = "",
    description: String = "",
    private: Boolean = false,
    readOnly: Boolean = false,
    reactWhenReadOnly: Boolean = false,
    hideSystemMessages: Boolean = false,
    locks: SettingLocks = settingLocks(),
) = RoomSettings(name, topic, announcement, description, private, readOnly, reactWhenReadOnly, hideSystemMessages, locks)
