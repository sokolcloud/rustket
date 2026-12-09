package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Attachment
import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EmojiRef
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.Indicator
import io.github.sokolcloud.rustket.ffi.MentionRef
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.ReactionStub
import io.github.sokolcloud.rustket.ffi.RichText
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.RoomReading
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TextBlock
import io.github.sokolcloud.rustket.ffi.TextSpan
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import io.github.sokolcloud.rustket.ffi.ThreadSummary
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot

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
) = TextSpan(text, bold, italic, strike, code, spoiler, link, mention, emoji, timestampMs)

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
)

fun header(
    send: SendAvailability = SendAvailability.ALLOWED,
    unreadThreads: List<String> = emptyList(),
    threadsUnread: Indicator? = null,
    threads: Boolean = true,
) = RoomHeader("room", RoomKind.Channel, "https://chat.example.com/avatar/room/R", null, send, true, null, threads, threadsUnread, unreadThreads)

fun timeline(
    vararg rows: MessageRow,
    epoch: ULong = 1u,
    more: Boolean = false,
    loading: Boolean = false,
    error: ErrorInfo? = null,
    divider: String? = null,
    send: SendAvailability = SendAvailability.ALLOWED,
    reading: RoomReading = RoomReading.NOT_WAITING,
    firstUnread: String? = null,
    loaded: Boolean = !loading,
    thread: ThreadInfo? = null,
    unreadThreads: List<String> = emptyList(),
) = TimelineSnapshot("R", epoch, 1u, header(send, unreadThreads), rows.toList(), more, loading, loaded, error, divider, null, reading, firstUnread, thread)
