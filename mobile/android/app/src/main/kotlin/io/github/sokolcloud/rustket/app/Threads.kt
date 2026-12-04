package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.RoomHeader
import io.github.sokolcloud.rustket.ffi.ThreadMark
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
