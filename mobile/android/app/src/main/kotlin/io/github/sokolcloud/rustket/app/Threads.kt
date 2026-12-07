package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.ThreadMark
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** What a thread screen does once it is open. */
sealed interface ThreadFocus {
    data object None : ThreadFocus

    /** "Reply in thread": the composer takes the focus. */
    data object Composer : ThreadFocus

    /** "Replied in a thread": the list goes to reply [id] if the first page holds it. */
    data class Row(val id: String) : ThreadFocus
}

/**
 * The composer's "Also send to channel" box of a thread: unchecked while the facade's
 * `also_send_default` is null, set from it the first time it is not (unless the user changed the
 * box meanwhile), and again after each send.
 */
class AlsoSendBox {
    private val checkedFlow = MutableStateFlow(false)
    private var touched = false
    private var applied = false

    val checked: StateFlow<Boolean> = checkedFlow.asStateFlow()

    /** The thread's latest `also_send_default`. */
    @Synchronized
    fun observe(default: Boolean?) {
        if (default == null || applied) return
        applied = true
        if (!touched) checkedFlow.value = default
    }

    /** The user ticked or cleared the box. */
    @Synchronized
    fun set(on: Boolean) {
        touched = true
        checkedFlow.value = on
    }

    /** A send returned: the box follows the facade's value again ([now]: the latest). */
    @Synchronized
    fun sent(now: Boolean?) {
        touched = false
        applied = false
        observe(now)
    }
}

/** How a thread is opened: by message [id], as thread [tmid] (its parent's id). */
data class ThreadOpen(val id: String, val tmid: String)

/** The room's "Unread threads" button. */
data class ThreadButton(
    /** The thread a tap opens (the first of `unread_threads`). */
    val first: String,
    val count: ULong,
    val tone: BadgeTone,
)

object ThreadRules {
    /** The button of a room's [header] (never on a thread screen); null while no thread is unread. */
    fun button(header: RoomHeader?): ThreadButton? {
        val ids = header?.unreadThreads.orEmpty()
        val first = ids.firstOrNull() ?: return null
        val indicator = header?.threadsUnread
        val count = indicator?.count?.takeIf { it > 0u } ?: ids.size.toULong()
        return ThreadButton(first, count, RowRules.tone(indicator?.variant))
    }

    /**
     * How the thread of [row] (a parent, or a reply also sent to the room) opens: as the thread
     * it is in, by the row itself once it is sent (the list goes to it), by the parent while it
     * is not (the facade refuses an unsent message's id).
     */
    fun opening(row: MessageRow): ThreadOpen {
        val tmid = row.tmid ?: row.id
        return ThreadOpen(if (row.delivery == Delivery.Sent) row.id else tmid, tmid)
    }

    /**
     * Whether a thread's end [why] is its room's too (the room gone, signed out): both handles
     * end then, and the room's screen says it, once.
     */
    fun roomEnds(why: LocalizedText): Boolean =
        why == text("mobile.room.closed_gone") || why == text("mobile.room.closed_signed_out")

    /** The time of a thread's last reply: the time alone today, with its date on another day. */
    fun lastReplyTime(ms: Long, today: LocalDate, zone: ZoneId, time: (Long) -> String, stamp: (Long) -> String): String =
        if (DayRules.today(ms, zone) == today) time(ms) else stamp(ms)

    /** "Last reply %{time}" ([time]: as the row's own time is shown). */
    fun lastReply(time: String): LocalizedText = text("room_timeline.last_reply", "time" to time)

    /** "Replied in a thread: …" above a reply also sent to the room ([excerpt]: the parent's, may be empty). */
    fun inThread(excerpt: String): LocalizedText =
        if (excerpt.isEmpty()) text("room_timeline.in_thread") else text("room_timeline.in_thread_of", "text" to excerpt)

    /** The label of a filled thread mark; null for an unlabelled dot. */
    fun markLabel(mark: ThreadMark): LocalizedText? {
        if (!mark.filled) return null
        return text(
            when (mark.variant) {
                BadgeVariant.MENTION -> "room_timeline.rc_thread_dot_mention"
                BadgeVariant.GROUP_MENTION -> "room_timeline.rc_thread_dot_all"
                else -> "room_timeline.rc_thread_dot_unread"
            },
        )
    }

    /** "%{count} reply" under a thread's title. */
    fun replies(count: ULong): LocalizedText = text("room_panel.thread_replies", "count" to count.toLong())

    /** The sentence of a thread ended by the facade ("This thread no longer exists."). */
    fun gone(): LocalizedText = text("mobile.thread.closed_gone")
}
