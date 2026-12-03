package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Attachment
import io.github.sokolcloud.rustket.ffi.Author
import io.github.sokolcloud.rustket.ffi.BlockKind
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.EmojiRef
import io.github.sokolcloud.rustket.ffi.ErrorInfo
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

fun rich(vararg blocks: TextBlock) = MessageBody.Rich(RichText(blocks.toList()))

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
    reactions: List<ReactionStub> = emptyList(),
    moreReactions: UInt = 0u,
    ephemeral: Boolean = false,
) = MessageRow(id, revision, ts, author, body, false, null, attachments, reactions, moreReactions, delivery, ephemeral)

fun header(send: SendAvailability = SendAvailability.ALLOWED) =
    RoomHeader("room", RoomKind.Channel, "https://chat.example.com/avatar/room/R", null, send, true, null)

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
) = TimelineSnapshot("R", epoch, 1u, header(send), rows.toList(), more, loading, loaded, error, divider, null, reading, firstUnread)
