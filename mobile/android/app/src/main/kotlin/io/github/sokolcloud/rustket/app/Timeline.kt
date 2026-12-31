package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.Refusal
import io.github.sokolcloud.rustket.ffi.RoomRow
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import io.github.sokolcloud.rustket.ffi.WaitReason
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/** How a day separator is labelled: "Today", "Yesterday", or the date ([TimelineItem.Day.atMs]). */
enum class DayLabel { TODAY, YESTERDAY, DATE }

object DayRules {
    /** The label of [day] on [today] (both in the device's zone), as the desktop's `day_label`. */
    fun label(day: LocalDate, today: LocalDate): DayLabel = when (day) {
        today -> DayLabel.TODAY
        today.minusDays(1) -> DayLabel.YESTERDAY
        else -> DayLabel.DATE
    }

    fun today(nowMs: Long, zone: ZoneId): LocalDate = Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate()
}

object TimelineRules {
    /**
     * The first page is still loading and nothing is to be shown in its place (a spinner): also
     * when a live message came meanwhile, but not while saved rows are shown (they stay on
     * screen until the page replaces them).
     */
    fun loadingFirst(snapshot: TimelineSnapshot): Boolean =
        snapshot.loadingBefore && !snapshot.firstPageLoaded && !snapshot.savedRows

    /**
     * Where line [index] of the list (the newest is 0, at the bottom) stands among the others for a
     * screen reader: the older, the earlier, as they are read.
     */
    fun rowOrder(index: Int): Float = -index.toFloat()
}

/** What the top of the list shows (above the oldest loaded message). */
sealed interface TopState {
    /** Older messages exist and none are loading: reaching here asks for them. */
    data object More : TopState

    data object Loading : TopState

    /** Loading the last older page failed: its sentence and "retry". */
    data class Failed(val error: ErrorInfo) : TopState

    /** The start of the room is loaded: "This is the start of the conversation". */
    data object Start : TopState
}

/** One line of a room's list. [key] is stable across snapshots of one epoch. */
sealed interface TimelineItem {
    val key: String

    /**
     * A message. [grouped]: it continues the previous message's group (no avatar, no name),
     * as the desktop groups them (`timeline::is_sequential`). [model]: its body and attachments
     * as drawn, built off the main thread ([MessageModels]).
     */
    data class Message(val row: MessageRow, val grouped: Boolean, val model: MessageModel = MessageModel.EMPTY) : TimelineItem {
        override val key: String get() = messageKey(row.id)
    }

    /** The separator above the first message of a day ([atMs] is that message's time). */
    data class Day(val day: LocalDate, val atMs: Long, val nth: Int = 0) : TimelineItem {
        // [nth]: a day met again after another (rows out of order) gets a key of its own.
        override val key: String get() = if (nth == 0) "d:$day" else "d:$day/$nth"
    }

    /** "Unread messages" above the row `unread_divider_id` names ([id]: that row, so the key moves with it). */
    data class Divider(val id: String) : TimelineItem {
        override val key: String get() = "unread:$id"
    }

    data class Top(val state: TopState) : TimelineItem {
        override val key: String get() = "top"
    }

    /** A thread's parent while it is not there: loading ([error] null) or failed (its sentence and "Retry"). */
    data class ThreadHead(val error: ErrorInfo?) : TimelineItem {
        override val key: String get() = "thread:head"
    }

    /** The line between a thread's parent and its replies. */
    data object ThreadDivider : TimelineItem {
        override val key: String get() = "thread:divider"
    }

    companion object {
        fun messageKey(id: String) = "m:$id"

        /** The message id of a list key, null for a separator or the top. */
        fun messageId(key: String): String? = key.takeIf { it.startsWith("m:") }?.substring(2)
    }
}

/**
 * A room's list as the screen draws it, computed off the main thread from a snapshot: the
 * items newest first (the list is laid out from the bottom, `reverseLayout`), with the day
 * separators, the unread divider and the grouping.
 */
data class TimelineView(
    val epoch: ULong,
    val items: List<TimelineItem>,
    /** Message rows, newest first. */
    val messages: Int,
    val snapshot: TimelineSnapshot?,
    /** The ids of the rows still being sent (computed once per view, not per scroll frame). */
    val pending: Set<String> = emptySet(),
    /**
     * The unread bar's inputs besides [snapshot] ([UnreadBarRules.bar]), judged against this
     * view's [snapshot] and published with it, so that a frame never reads one state's
     * snapshot with another state's inputs: whether the first unread row is below the rows on
     * screen ([UnreadBarRules.firstBelow]), among them ([UnreadBarRules.firstShown]), and
     * whether the room's short wait lasted or began under a bar on screen ([RoomSession]).
     */
    val firstBelow: Boolean = false,
    val firstShown: Boolean = false,
    val waitedLong: Boolean = false,
) {
    /** The [snapshot]'s viewing, which the reports of the rows drawn from it carry (`Room.message_shown`). */
    val viewing: ULong get() = snapshot?.viewing ?: 0u

    /** The unread bar of this view while the room is [visible] ([UnreadBarRules.bar]). */
    fun bar(row: RoomRow?, visible: Boolean): UnreadBar? =
        UnreadBarRules.bar(row, snapshot, visible, firstBelow, firstShown, waitedLong)

    /** The id of the newest message on the list. */
    val newest: String? get() = (items.firstOrNull { it is TimelineItem.Message } as? TimelineItem.Message)?.row?.id

    /** The id of the oldest message on the list. */
    val oldest: String? get() = (items.lastOrNull { it is TimelineItem.Message } as? TimelineItem.Message)?.row?.id

    /** The key of the oldest message loaded page by page: not a thread's parent, which stands above the replies still to load. */
    val oldestLoaded: String? get() = snapshot?.rows?.firstOrNull()?.let { TimelineItem.messageKey(it.id) }

    /** The list index of message [id], null when it is not loaded. */
    fun indexOf(id: String): Int? = index[TimelineItem.messageKey(id)]

    /** The list index of the line keyed [key], null when there is none. */
    fun indexOfKey(key: String): Int? = index[key]

    private val index: Map<String, Int> by lazy { items.withIndex().associate { (i, item) -> item.key to i } }

    companion object {
        val EMPTY = TimelineView(0u, emptyList(), 0, null)

        /**
         * The view of [snapshot]. [zone] decides the days; [groupingMs] how close two messages of one author must be to share a header (the
         * server's `Message_GroupingPeriod`, 300 s by default, which the facade does not pass); [divider] the row the unread
         * divider is drawn above (the facade's by default); [model] each row's model.
         */
        fun of(
            snapshot: TimelineSnapshot,
            zone: ZoneId,
            groupingMs: Long = GROUPING_MS,
            divider: String? = snapshot.unreadDividerId,
            model: (MessageRow) -> MessageModel = { MessageModels.of(it, null) },
        ): TimelineView {
            val rows = snapshot.rows
            val out = ArrayList<TimelineItem>(rows.size * 2 + 2)
            // Built oldest first, then reversed.
            val thread = snapshot.thread
            if (thread != null) {
                // The parent above the oldest reply, the paging row between them.
                val parent = thread.parent
                when {
                    parent != null -> out += TimelineItem.Message(parent, false, model(parent))
                    thread.parentError != null -> out += TimelineItem.ThreadHead(thread.parentError)
                    // Otherwise the room hides it, or nothing asks for it: no spinner that never ends.
                    thread.parentLoading -> out += TimelineItem.ThreadHead(null)
                }
                out += TimelineItem.ThreadDivider
            }
            val top = top(snapshot)
            if (thread == null || top != TopState.Start) out += TimelineItem.Top(top)
            var previous: MessageRow? = null
            var previousDay: LocalDate? = null
            val days = HashMap<LocalDate, Int>()
            for (row in rows) {
                val day = Instant.ofEpochMilli(row.tsMs).atZone(zone).toLocalDate()
                if (day != previousDay) {
                    val nth = (days[day] ?: 0).also { days[day] = it + 1 }
                    out += TimelineItem.Day(day, row.tsMs, nth)
                }
                val above = row.id == divider
                if (above) out += TimelineItem.Divider(row.id)
                val grouped = !above && previous != null && day == previousDay &&
                    GroupingRules.continues(previous, row, groupingMs)
                out += TimelineItem.Message(row, grouped, model(row))
                previous = row
                previousDay = day
            }
            out.reverse()
            val pending = rows.filter { it.delivery == Delivery.Sending }.mapTo(HashSet()) { it.id }
            return TimelineView(snapshot.epoch, out, rows.size, snapshot, pending)
        }

        fun top(snapshot: TimelineSnapshot): TopState {
            if (snapshot.loadingBefore) return TopState.Loading
            snapshot.historyError?.let { return TopState.Failed(it) }
            return if (snapshot.hasMoreBefore) TopState.More else TopState.Start
        }

        /** Rocket.Chat's default `Message_GroupingPeriod`. */
        const val GROUPING_MS = 300_000L
    }
}

object GroupingRules {
    /**
     * Whether [cur] continues [prev]'s group, as the desktop decides (`is_sequential`): same
     * author (id, shown name, avatar: an integration's alias or avatar starts a new group),
     * less than [groupingMs] apart and not backwards, neither a system message. The same day
     * and the unread divider are checked by the caller.
     */
    fun continues(prev: MessageRow, cur: MessageRow, groupingMs: Long): Boolean {
        if (prev.body is MessageBody.System || cur.body is MessageBody.System) return false
        val a = prev.author
        val b = cur.author
        if (a.userId != b.userId || a.name != b.name || a.avatarUrl != b.avatarUrl) return false
        val diff = cur.tsMs - prev.tsMs
        return diff in 0 until groupingMs
    }
}

/** What a row says besides its body. */
object RowTexts {
    fun replies(count: ULong): LocalizedText = text("room_timeline.replies", "count" to count.toLong())

    /** The placeholder of a body that is not text; null for text and system messages. [words]: what is true of the hidden ones. */
    fun placeholder(body: MessageBody, words: HiddenWords): LocalizedText? = when (body) {
        is MessageBody.Encrypted -> EncryptionRules.placeholder(body.reason, words)
        MessageBody.Removed -> text("room_render.sys.rm")
        is MessageBody.Rich, is MessageBody.System -> null
    }

    /** The note under a body whose text the core kept only the beginning of; null otherwise. */
    fun textCut(body: MessageBody): LocalizedText? =
        if (body is MessageBody.Rich && body.textCut) text("room_render.text_cut") else null

    /** The notes after a row's attachments: attachments the row does not list, then a part too large to show. */
    fun hidden(row: MessageRow): List<LocalizedText> = buildList {
        if (row.moreAttachments > 0u) add(text("room_render.attachments_hidden", "count" to row.moreAttachments.toLong()))
        if (row.partHidden) add(text("room_render.part_hidden"))
    }

    /** A reaction read out: its emoji and count, and whether the user is among them. */
    fun reaction(emoji: String, count: UInt, mine: Boolean): LocalizedText =
        text(if (mine) "mobile.room.reaction_mine" else "mobile.room.reaction", "emoji" to emoji, "count" to count.toString())

    /** "+N" after the reaction chips: the reactions the row does not list. */
    fun moreReactions(more: UInt): LocalizedText? =
        if (more == 0u) null else text("mobile.room.more_reactions", "count" to more.toString())

    /**
     * An unsent row's lines. Of a failed one: "not sent" and why, or that alone when no reason is known, as after a
     * restart ([send]: the room's header now; [encrypts]: what is sent there now goes out encrypted).
     * A message accepted encrypted never goes out otherwise.
     * [maybe] (`MessageRow.maybe_sent`): the server may have it, so it is never said to be not sent.
     * [lost] (`MessageRow.lost_with_app`): one that waits ends with the app.
     */
    fun failed(
        delivery: Delivery,
        send: SendAvailability? = null,
        encrypts: Boolean = true,
        maybe: Boolean = false,
        lost: Boolean = false,
    ): List<LocalizedText> = when (delivery) {
        is Delivery.Failed -> {
            val only = delivery.error.kind == ErrorKind.EncryptionRequired &&
                (send is SendAvailability.AskUnencrypted || send == SendAvailability.Allowed && !encrypts)
            listOfNotNull(
                text(if (maybe) "mobile.room.maybe_sent" else "room_timeline.not_sent"),
                when {
                    only -> text("mobile.e2e.only_encrypted")
                    maybe -> text("mobile.room.maybe_sent_why")
                    (delivery.error.kind as? ErrorKind.Refused)?.refusal == Refusal.NOT_SENT -> null
                    else -> SendText.failure(delivery.error, send)
                },
            )
        }
        // Not an error: it goes out by itself.
        is Delivery.Waiting -> {
            val until = if (lost) text("mobile.composer.kept_until_closed") else null
            when (delivery.reason) {
                WaitReason.CONNECTION -> listOf(text("mobile.room.waiting"), text(if (lost) "mobile.room.waiting_lost" else "mobile.room.waiting_why"))
                WaitReason.EARLIER -> listOfNotNull(text("cache.waiting_earlier"), until)
                WaitReason.NEXT_TRY -> listOfNotNull(text("cache.waiting_retry"), until)
                WaitReason.ENCRYPTION -> listOfNotNull(text("cache.waiting_key"), until)
                WaitReason.ROOM_KEY -> listOfNotNull(text("cache.waiting_key_plain"), until)
            }
        }
        Delivery.Sending, Delivery.Sent -> emptyList()
    }

    /** The button that sends an unsent row now; null: its room takes nothing until its keys are there. */
    fun sendButton(delivery: Delivery): LocalizedText? = when (delivery) {
        is Delivery.Waiting -> text("scheduled.send_now").takeIf { delivery.reason != WaitReason.ENCRYPTION }
        else -> text("room_timeline.retry")
    }
}
