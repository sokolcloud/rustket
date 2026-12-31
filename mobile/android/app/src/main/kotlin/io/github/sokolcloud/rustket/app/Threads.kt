package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.BadgeVariant
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.FollowState
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.Participant
import io.github.sokolcloud.rustket.ffi.RoomKind
import io.github.sokolcloud.rustket.ffi.ThreadInfo
import io.github.sokolcloud.rustket.ffi.ThreadMark
import io.github.sokolcloud.rustket.ffi.ThreadSummary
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
 * box meanwhile), and again after each send, unless the user changed it while that was on its way.
 */
class AlsoSendBox {
    private val checkedFlow = MutableStateFlow(false)
    private var touched = false
    private var applied = false

    /** The user changed the box since the last tap on "Send". */
    private var changed = false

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
        changed = true
        checkedFlow.value = on
    }

    /** The tap on "Send": what goes with its message. A choice made from now on is for the next one. */
    @Synchronized
    fun tap(): Boolean {
        changed = false
        return checkedFlow.value
    }

    /** The send of the last tap returned: the box follows the facade's value again ([now]: the latest), unless the user chose since. */
    @Synchronized
    fun sent(now: Boolean?) {
        if (changed) return
        touched = false
        applied = false
        observe(now)
    }
}

/**
 * A thread's bell: [state] as the latest snapshot says (no change of the app's own), [busy]
 * while a follow or unfollow of the thread has not answered (the bell takes no tap then).
 */
data class Bell(val state: FollowState, val busy: Boolean) {
    /** The state in words (the bell's state description); null for `Unknown`: neither state is drawn. */
    val label: LocalizedText?
        get() = when (state) {
            FollowState.FOLLOWING -> text("room_panel.thread_following")
            FollowState.NOT_FOLLOWING -> text("room_panel.thread_not_following")
            FollowState.UNKNOWN -> null
        }

    /** What a tap may ask (`follow` values): the other state, or both (a menu) when the state is unknown. */
    val choices: List<Boolean>
        get() = when (state) {
            FollowState.FOLLOWING -> listOf(false)
            FollowState.NOT_FOLLOWING -> listOf(true)
            FollowState.UNKNOWN -> listOf(true, false)
        }
}

/** How a thread is opened: by message [id], as thread [tmid] (its parent's id). */
data class ThreadOpen(val id: String, val tmid: String)

object ThreadRules {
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

    /**
     * Whether [thread] no longer exists by its end [why]: the facade ended it as gone, or refused to open it by its
     * own id. Refused by a reply's id, only that reply is known to be gone.
     */
    fun threadGone(thread: OpenThread, why: LocalizedText): Boolean =
        why == gone() || why == text("mobile.refusal.message_gone") && thread.id == thread.tmid

    /** The time of a thread's last reply: the time alone today, with its date on another day. */
    fun lastReplyTime(ms: Long, today: LocalDate, zone: ZoneId, time: (Long) -> String, stamp: (Long) -> String): String =
        if (DayRules.today(ms, zone) == today) time(ms) else stamp(ms)

    /** "Last reply %{time}" ([time]: as the row's own time is shown). */
    fun lastReply(time: String): LocalizedText = text("room_timeline.last_reply", "time" to time)

    /** "Replied in a thread: …" above a reply also sent to the room ([excerpt]: the parent's, may be empty). */
    fun inThread(excerpt: String): LocalizedText =
        if (excerpt.isEmpty()) text("room_timeline.in_thread") else text("room_timeline.in_thread_of", "text" to excerpt)

    /** The label of a thread's mark: a filled one by its kind, a plain dot "Unread". */
    fun markLabel(mark: ThreadMark): LocalizedText = text(
        when (mark.variant.takeIf { mark.filled }) {
            BadgeVariant.MENTION -> "room_timeline.rc_thread_dot_mention"
            BadgeVariant.GROUP_MENTION -> "room_timeline.rc_thread_dot_all"
            else -> "room_timeline.rc_thread_dot_unread"
        },
    )

    /** The faces of a thread's summary: its first participants, at most [FACES] (as the desktop's). */
    fun faces(summary: ThreadSummary): List<Participant> = summary.participants.take(FACES)

    const val FACES = 3

    /** "%{count} reply" under a thread's title. */
    fun replies(count: ULong): LocalizedText = text("room_panel.thread_replies", "count" to count.toLong())

    /**
     * The bell of the thread [info] describes, while the facade offers one (`following` known);
     * [busy]: the threads whose follow call has not answered.
     */
    fun bell(info: ThreadInfo?, busy: Set<String>): Bell? {
        val state = info?.following ?: return null
        return Bell(state, info.tmid in busy)
    }

    /** "Follow thread" ([on]) or "Unfollow thread": the menu's words, also of the bell's menu. */
    fun followAction(on: Boolean): LocalizedText = text(if (on) "room_timeline.act_follow" else "room_timeline.act_unfollow")

    /** "Couldn't change thread following", unless [e] leaves open whether it was changed. */
    fun followFailed(e: Throwable): LocalizedText = WriteRules.said(e, text("room_panel.thread_follow_failed"))

    /** The bell's name for a screen reader ("Thread following"); its state goes with it. */
    fun bellName(): LocalizedText = text("mobile.thread.follow_bell")

    /**
     * What the button to the bottom says about the [count] rows below the view: "New replies:
     * %{count}" in a thread ([thread]), the room's "%{count} new messages" otherwise.
     */
    fun newBelow(count: Int, thread: Boolean): LocalizedText =
        if (thread) text("room_panel.thread_new_replies", "count" to count.toString()) else text("room_timeline.new_messages", "count" to count.toString())

    /** The words of the "Also send to channel" box in a room of [kind] (null: not known yet): a direct chat is no channel. */
    fun alsoSend(kind: RoomKind?): LocalizedText = text(
        when (kind) {
            RoomKind.Direct, RoomKind.GroupDirect -> "mobile.thread.also_send_direct"
            else -> "room_panel.thread_also_send"
        },
    )

    /**
     * Whether a thread's "Also send to channel" box goes beside the field as a toggle rather than
     * on a row of its own: a window lower than [QuoteBars.LOW_WINDOW_DP] with the keyboard up,
     * where the row would take the field's place.
     */
    fun alsoSendInline(windowHeightDp: Int, keyboard: Boolean): Boolean = keyboard && windowHeightDp < QuoteBars.LOW_WINDOW_DP

    /** The sentence of a thread ended by the facade ("This thread no longer exists."). */
    fun gone(): LocalizedText = text("mobile.thread.closed_gone")
}
