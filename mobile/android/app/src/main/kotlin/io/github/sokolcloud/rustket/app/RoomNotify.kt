package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.ErrorKind
import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.PhoneAlert
import io.github.sokolcloud.rustket.ffi.RoomDetails
import io.github.sokolcloud.rustket.ffi.RoomNotifications
import io.github.sokolcloud.rustket.ffi.RoomNotificationsChanges
import kotlinx.coroutines.CompletableDeferred

/** A room's notification settings ([RoomDetails.notifications]) as the app shows and changes them. */
object NotifyRules {
    /** What phones can be told of a room, in the desktop's order. */
    val LEVELS = listOf(PhoneAlert.DEFAULT, PhoneAlert.ALL, PhoneAlert.MENTIONS, PhoneAlert.NOTHING)

    /** [n] with [changes] over it. */
    fun over(n: RoomNotifications, changes: RoomNotificationsChanges): RoomNotifications = n.copy(
        on = changes.on ?: n.on,
        phones = changes.phones ?: n.phones,
        muteGroupMentions = changes.muteGroupMentions ?: n.muteGroupMentions,
        showCounter = changes.showCounter ?: n.showCounter,
        showMentions = changes.showMentions ?: n.showMentions,
    )

    /** [first], then [then]: the later value of each field. */
    fun merge(first: RoomNotificationsChanges, then: RoomNotificationsChanges) = RoomNotificationsChanges(
        on = then.on ?: first.on,
        phones = then.phones ?: first.phones,
        muteGroupMentions = then.muteGroupMentions ?: first.muteGroupMentions,
        showCounter = then.showCounter ?: first.showCounter,
        showMentions = then.showMentions ?: first.showMentions,
    )

    /** [changes] without the fields [newer] sets again. */
    fun without(changes: RoomNotificationsChanges, newer: RoomNotificationsChanges) = RoomNotificationsChanges(
        on = changes.on.takeIf { newer.on == null },
        phones = changes.phones.takeIf { newer.phones == null },
        muteGroupMentions = changes.muteGroupMentions.takeIf { newer.muteGroupMentions == null },
        showCounter = changes.showCounter.takeIf { newer.showCounter == null },
        showMentions = changes.showMentions.takeIf { newer.showMentions == null },
    )

    fun isEmpty(changes: RoomNotificationsChanges): Boolean = changes == RoomNotificationsChanges()

    /** The name of [level]. */
    fun level(level: PhoneAlert): LocalizedText = when (level) {
        PhoneAlert.DEFAULT -> text("room_panel.alert_default")
        PhoneAlert.ALL -> text("room_panel.alert_all")
        PhoneAlert.MENTIONS -> text("room_panel.alert_mentions")
        PhoneAlert.NOTHING -> text("room_panel.alert_nothing")
    }

    /**
     * What is set now in a word, under the details' entry: "Off", or what phones are told (of the
     * default what it means now, where that is known); null for a value this version does not know.
     */
    fun word(n: RoomNotifications): LocalizedText? = when {
        !n.on -> text("mobile.room_notify.off")
        n.phones == PhoneAlert.DEFAULT -> level(n.phonesDefault ?: PhoneAlert.DEFAULT)
        else -> n.phones?.let(::level)
    }

    /** The room menu's switch: its label, for what a tap does. */
    fun menuLabel(n: RoomNotifications): LocalizedText = text(if (n.on) "mobile.room_notify.mute" else "mobile.room_notify.unmute")

    /** The change of a tap on it. */
    fun menuChange(n: RoomNotifications) = RoomNotificationsChanges(on = !n.on)

    /**
     * The sentence of a change that failed: as a room action's ([DetailsRules.failure]), of an unknown
     * outcome its own. The rate limit refuses before anything is saved: it says to wait.
     */
    fun failure(e: Exception): LocalizedText {
        val kind = (e as? FfiException)?.let { ErrorText.info(it).kind }
        return when {
            kind is ErrorKind.RateLimited -> ErrorText.rateLimited(kind.retryAfterMs)
            kind == ErrorKind.UnknownRoom -> text("mobile.room.closed_gone")
            DetailsRules.unknownOutcome(e) -> text("mobile.room_notify.unsure")
            else -> DetailsRules.failure(e)
        }
    }
}

/**
 * The changes of rooms' notification settings on their way, whichever screen made them (the
 * details' page, the room list's sheet); they outlive it. Each is shown from the tap on
 * ([pending]) and sent in its turn: one of a room at a time, in the order made, without the
 * fields a later one sets again.
 */
class NotifyGate {
    /** A screen that shows the settings of a room. */
    fun interface Watcher {
        /** The changes on their way are [pending] now; [fresh]: the details read after one was saved. */
        fun changed(pending: RoomNotificationsChanges, fresh: RoomDetails?)
    }

    /** A change on its way: [turn] waits for the ones before it. */
    inner class Ticket internal constructor(internal val room: OpenRoom, internal val changes: RoomNotificationsChanges, private var before: Ticket?) {
        internal val ended = CompletableDeferred<Unit>()

        /** What is left to send at this change's turn, null when later changes set all of it again. */
        suspend fun turn(): RoomNotificationsChanges? {
            before?.ended?.await()
            before = null
            return synchronized(lock) {
                val later = tickets[room].orEmpty().dropWhile { it !== this }.drop(1)
                later.fold(changes) { left, t -> NotifyRules.without(left, t.changes) }.takeUnless(NotifyRules::isEmpty)
            }
        }

        /** The change is over, saved ([fresh]: the details read after it) or not: nothing of it is shown any more but what the room holds. */
        fun end(fresh: RoomDetails?) {
            synchronized(lock) {
                val left = tickets[room].orEmpty().filter { it !== this }
                if (left.isEmpty()) tickets.remove(room) else tickets[room] = left
                tell(room, fresh)
            }
            // One that failed before its turn does not let those behind it overtake those before it.
            val first = before
            if (first == null) ended.complete(Unit) else first.ended.invokeOnCompletion { ended.complete(Unit) }
        }
    }

    private val lock = Any()
    private val tickets = mutableMapOf<OpenRoom, List<Ticket>>()
    private val watchers = mutableMapOf<OpenRoom, List<Watcher>>()

    private fun pending(room: OpenRoom): RoomNotificationsChanges =
        tickets[room].orEmpty().fold(RoomNotificationsChanges()) { all, t -> NotifyRules.merge(all, t.changes) }

    /** Under [lock], so that every screen hears of the changes in their order. */
    private fun tell(room: OpenRoom, fresh: RoomDetails?) = watchers[room].orEmpty().forEach { it.changed(pending(room), fresh) }

    fun watch(room: OpenRoom, watcher: Watcher) = synchronized(lock) {
        watchers[room] = watchers[room].orEmpty() + watcher
        watcher.changed(pending(room), null)
    }

    fun unwatch(room: OpenRoom, watcher: Watcher) = synchronized(lock) {
        val left = watchers[room].orEmpty().filter { it !== watcher }
        if (left.isEmpty()) watchers.remove(room) else watchers[room] = left
    }

    /** Takes [changes] of [room], shown from now on. */
    fun begin(room: OpenRoom, changes: RoomNotificationsChanges): Ticket = synchronized(lock) {
        val ticket = Ticket(room, changes, tickets[room]?.lastOrNull())
        tickets[room] = tickets[room].orEmpty() + ticket
        tell(room, null)
        ticket
    }
}
